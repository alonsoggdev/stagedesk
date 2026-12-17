//! stagedeck-audiotest: banco de pruebas del motor de audio (fase 1).
//!
//! Sirve para comprobar, antes de construir nada más, que el motor reproduce
//! varias pistas por las salidas de tu interfaz (por ejemplo una XR18 por USB)
//! sin cortes, con el enrutado y el clic que quieras.

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal;
use stagedeck_engine::{devices, testgen, wav, Clip, Click, Options, Player, PosMode, Program, Song, Track};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "stagedeck-audiotest", version, about = "Banco de pruebas del motor de audio de StageDeck")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Lista hosts, dispositivos de salida con sus canales y frecuencias, y entradas MIDI.
    Devices,
    /// Suena un tono en cada canal de salida, uno tras otro, para comprobar el cableado.
    Tone {
        #[command(flatten)]
        dev: DevArgs,
        /// Segundos que suena cada canal.
        #[arg(long, default_value_t = 2.0)]
        secs: f64,
    },
    /// Genera cinco stems de prueba (bombo, hats, bajo, sintes, voz).
    GenStems {
        /// Carpeta de destino.
        dir: PathBuf,
        #[arg(long, default_value_t = 120.0)]
        bpm: f64,
        #[arg(long, default_value_t = 120.0)]
        seconds: f64,
        #[arg(long, default_value_t = 48000)]
        rate: u32,
    },
    /// Reproduce archivos WAV por los canales que indiques.
    Play(PlayArgs),
    /// Graba todas las entradas del dispositivo (un WAV por canal) durante unos segundos. Con --con-tono suena
    /// a la vez un tono por las salidas, para comprobar que grabar no estropea la reproducción.
    Record {
        #[command(flatten)]
        dev: DevArgs,
        /// Carpeta donde crear la grabación.
        #[arg(long, default_value = "grabaciones-prueba")]
        dir: PathBuf,
        /// Segundos a grabar.
        #[arg(long, default_value_t = 10)]
        secs: u64,
        /// Reproduce un tono por las salidas mientras se graba.
        #[arg(long)]
        con_tono: bool,
    },
    /// Prueba de estrés: cambia de programa en caliente varias veces por segundo mientras suena
    /// (en silencio) y cuenta cortes. Comprueba que cambiar de canción no estropea el audio.
    SwapStress {
        #[command(flatten)]
        dev: DevArgs,
        /// Duración de la prueba en segundos.
        #[arg(long, default_value_t = 60)]
        secs: u64,
        /// Milisegundos entre cambios de programa.
        #[arg(long, default_value_t = 100)]
        every_ms: u64,
    },
}

#[derive(Args, Clone)]
struct DevArgs {
    /// Host de audio (por ejemplo WASAPI, ASIO, CoreAudio). Por defecto el del sistema.
    #[arg(long)]
    host: Option<String>,
    /// Parte del nombre del dispositivo de salida (por ejemplo XR18). Por defecto el del sistema.
    #[arg(long)]
    device: Option<String>,
    /// Frecuencia de muestreo en Hz. Por defecto la del primer archivo, o 48000.
    #[arg(long)]
    rate: Option<u32>,
    /// Número exacto de canales de salida a abrir.
    #[arg(long)]
    channels: Option<u16>,
    /// Tamaño de búfer en fotogramas (cuanto menor, menos latencia y más riesgo de cortes).
    #[arg(long)]
    buffer: Option<u32>,
}

#[derive(Args)]
struct PlayArgs {
    /// Archivos WAV. Cada uno puede llevar su salida: bombo.wav:1  sintes.wav:3,4
    /// Sin salida, se asignan canales consecutivos empezando por el 1. Canales base 1.
    files: Vec<String>,
    #[command(flatten)]
    dev: DevArgs,
    /// Activa un clic a este tempo.
    #[arg(long)]
    click_bpm: Option<f64>,
    /// Canal de salida del clic (base 1).
    #[arg(long, default_value_t = 17)]
    click_out: usize,
    /// Repite al llegar al final.
    #[arg(long = "loop")]
    looping: bool,
    /// Se detiene tras estos segundos (útil para pruebas largas).
    #[arg(long)]
    seconds: Option<f64>,
    /// Guarda una línea por segundo con las estadísticas en este CSV.
    #[arg(long)]
    log: Option<PathBuf>,
    /// Sin teclado interactivo: solo imprime estado. Para pruebas largas.
    #[arg(long)]
    no_ui: bool,
}

fn opts(d: &DevArgs, rate: Option<u32>) -> Options {
    Options {
        host: d.host.clone(),
        device: d.device.clone(),
        rate: d.rate.or(rate),
        channels: d.channels,
        buffer: d.buffer,
    }
}

fn mmss(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn dbfs(p: f32) -> String {
    if p < 1e-5 {
        "-∞".into()
    } else {
        format!("{:.0}", 20.0 * p.log10())
    }
}

fn parse_outs(spec: &str) -> Result<Vec<usize>> {
    spec.split(',')
        .map(|s| {
            let n: usize = s.trim().parse().with_context(|| format!("Canal inválido «{s}»"))?;
            if n == 0 {
                bail!("Los canales empiezan en 1");
            }
            Ok(n - 1)
        })
        .collect()
}

fn load_tracks(files: &[String]) -> Result<(Vec<Track>, Option<u32>)> {
    let mut tracks = Vec::new();
    let mut next_out = 0usize;
    let mut rate = None;
    for spec in files {
        // En Windows las rutas llevan «C:\»: sólo separamos por el último «:» si lo que sigue es una lista de canales.
        let (path, outs) = match spec.rfind(':') {
            Some(i) if spec[i + 1..].chars().all(|c| c.is_ascii_digit() || c == ',') && i > 1 => {
                (&spec[..i], Some(parse_outs(&spec[i + 1..])?))
            }
            _ => (spec.as_str(), None),
        };
        let l = wav::load(std::path::Path::new(path))?;
        if l.channels > 2 {
            bail!("{path}: el prototipo admite pistas mono o estéreo ({} canales)", l.channels);
        }
        rate.get_or_insert(l.sample_rate);
        let outs = outs.unwrap_or_else(|| {
            let o: Vec<usize> = (next_out..next_out + l.channels as usize).collect();
            o
        });
        next_out = next_out.max(outs.iter().max().map(|m| m + 1).unwrap_or(0));
        let name = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string());
        println!(
            "  {name}: {} Hz, {} canal(es), {} -> salida(s) {}",
            l.sample_rate,
            l.channels,
            mmss(l.data.len() as f64 / l.channels as f64 / l.sample_rate as f64),
            outs.iter().map(|o| (o + 1).to_string()).collect::<Vec<_>>().join(",")
        );
        tracks.push(Track::new(name, l.sample_rate, l.channels as usize, l.data, &outs, 1.0));
    }
    Ok((tracks, rate))
}

struct RawGuard(bool);
impl Drop for RawGuard {
    fn drop(&mut self) {
        if self.0 {
            let _ = terminal::disable_raw_mode();
            println!();
        }
    }
}

fn print_info(p: &Player) {
    let i = &p.info;
    println!(
        "\nHost {} · «{}» · {} canales · {} Hz · {} · búfer pedido {} (rango {})",
        i.host,
        i.device,
        i.channels,
        i.sample_rate,
        i.format,
        i.buffer_requested.map(|b| b.to_string()).unwrap_or_else(|| "por defecto".into()),
        i.buffer_range
    );
}

fn run(p: Player, seconds: Option<f64>, log: Option<PathBuf>, ui: bool) -> Result<()> {
    let sh = p.shared.clone();
    let sr = sh.sample_rate as f64;
    let total_s = sh.total_frames.load(Relaxed) as f64 / sr;
    let mut logf = match &log {
        Some(path) => {
            let mut f = std::fs::File::create(path).with_context(|| format!("No se pudo crear {}", path.display()))?;
            writeln!(f, "t_s,pos_s,max_cb_us,over_budget,late,errors,frames_por_callback")?;
            Some(f)
        }
        None => None,
    };
    let guard = RawGuard(ui);
    if ui {
        terminal::enable_raw_mode()?;
        print!("Espacio: pausa · L: bucle · C: clic · ←/→: ±5 s · Inicio: reinicio · Q: salir\r\n");
    }
    let t0 = Instant::now();
    let mut last_tick = Instant::now();
    let mut worst_peak = vec![0f32; sh.channels];
    let mut quit = false;
    while !quit {
        let wait = Duration::from_millis(100);
        if ui && event::poll(wait)? {
            if let Event::Key(k) = event::read()? {
                if k.kind == KeyEventKind::Press {
                    let pos = sh.pos.load(Relaxed) as i64;
                    let five = (5.0 * sr) as i64;
                    match k.code {
                        KeyCode::Char(' ') => {
                            let v = !sh.playing.load(Relaxed);
                            if v && sh.finished.swap(false, Relaxed) {
                                sh.seek.store(0, Relaxed);
                            }
                            sh.playing.store(v, Relaxed)
                        }
                        KeyCode::Char('l') | KeyCode::Char('L') => {
                            sh.looping.fetch_xor(true, Relaxed);
                        }
                        KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => quit = true,
                        KeyCode::Char('c') | KeyCode::Char('C') => {
                            sh.click_on.fetch_xor(true, Relaxed);
                        }
                        KeyCode::Left => sh.seek.store((pos - five).max(0), Relaxed),
                        KeyCode::Right => sh.seek.store(pos + five, Relaxed),
                        KeyCode::Home => sh.seek.store(0, Relaxed),
                        KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => quit = true,
                        _ => {}
                    }
                }
            }
        } else if !ui {
            std::thread::sleep(wait);
        }

        if last_tick.elapsed() >= Duration::from_secs(1) {
            last_tick = Instant::now();
            let pos = sh.pos.load(Relaxed) as f64 / sr;
            let frames = sh.last_frames.load(Relaxed);
            let budget = if frames > 0 { frames as f64 / sr * 1e6 } else { 0.0 };
            let mut peaks = String::new();
            for ch in 0..sh.channels {
                let pk = sh.take_peak(ch);
                worst_peak[ch] = worst_peak[ch].max(pk);
                if pk > 1e-5 {
                    peaks += &format!(" {}:{}", ch + 1, dbfs(pk));
                }
            }
            let line = format!(
                "{} / {} {}{}{} | cb máx {} µs de {:.0} | tardíos {} | >70% {} | errores {} | dBFS{}",
                mmss(pos),
                if total_s > 1e8 { "∞".into() } else { mmss(total_s) },
                if sh.playing.load(Relaxed) { "▶" } else { "⏸" },
                if sh.looping.load(Relaxed) { " ⟲" } else { "" },
                if sh.click_on.load(Relaxed) { "" } else { " (clic off)" },
                sh.max_cb_us.load(Relaxed),
                budget,
                sh.late.load(Relaxed),
                sh.over_budget.load(Relaxed),
                sh.errors.load(Relaxed),
                peaks
            );
            if ui {
                print!("\r{line}\x1b[K");
                std::io::stdout().flush().ok();
            } else {
                println!("{line}");
            }
            if let Some(f) = logf.as_mut() {
                writeln!(
                    f,
                    "{:.0},{:.1},{},{},{},{},{}",
                    t0.elapsed().as_secs_f64(),
                    pos,
                    sh.max_cb_us.load(Relaxed),
                    sh.over_budget.load(Relaxed),
                    sh.late.load(Relaxed),
                    sh.errors.load(Relaxed),
                    frames
                )?;
            }
        }
        if let Some(s) = seconds {
            if t0.elapsed().as_secs_f64() >= s {
                break;
            }
        }
        if sh.finished.load(Relaxed) && !sh.looping.load(Relaxed) && !ui {
            break;
        }
    }
    drop(guard);

    let el = t0.elapsed().as_secs_f64();
    let frames = sh.last_frames.load(Relaxed);
    let budget = if frames > 0 { frames as f64 / sr * 1e6 } else { 0.0 };
    let max = sh.max_cb_us.load(Relaxed) as f64;
    println!("\n── Resumen ──────────────────────────────");
    println!("Duración de la prueba:       {}", mmss(el));
    println!("Callbacks:                   {}", sh.callbacks.load(Relaxed));
    println!("Fotogramas por callback:     {frames}  (periodo {:.0} µs)", budget);
    println!("Callback más lento:          {max:.0} µs ({:.1} % del periodo)", if budget > 0.0 { max / budget * 100.0 } else { 0.0 });
    println!("Callbacks > 70 % del periodo: {}", sh.over_budget.load(Relaxed));
    println!("Callbacks tardíos (>2,5×):   {}", sh.late.load(Relaxed));
    println!("Errores del dispositivo:     {}", sh.errors.load(Relaxed));
    let bad = sh.errors.load(Relaxed) + sh.late.load(Relaxed);
    println!(
        "Resultado: {}",
        if bad == 0 { "SIN CORTES DETECTADOS" } else { "HAY INCIDENCIAS, revisa los contadores" }
    );
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Devices => {
            devices::print_all();
            Ok(())
        }
        Cmd::GenStems { dir, bpm, seconds, rate } => {
            let names = testgen::generate(&dir, bpm, seconds, rate)?;
            println!("Creados en {}:", dir.display());
            for n in &names {
                println!("  {n}");
            }
            println!("\nPrueba: stagedeck-audiotest play {}\\*.wav --click-bpm {bpm}", dir.display());
            Ok(())
        }
        Cmd::Tone { dev, secs } => {
            let rate = dev.rate.unwrap_or(48_000);
            let mut o = opts(&dev, Some(rate));
            if o.channels.is_none() {
                o.channels = Some(devices::max_channels(o.host.as_deref(), o.device.as_deref(), rate)?);
            }
            let p = Player::start(&o, vec![], None, Some(secs), false, 0, false)?;
            print_info(&p);
            println!("Suena un tono de 440 Hz en cada canal, {secs} s cada uno (canal 1 primero). Hace una sola pasada y termina; Q para salir antes.");
            let duration = p.shared.total_frames.load(Relaxed) as f64 / p.shared.sample_rate as f64 + 0.5;
            run(p, Some(duration), None, true)
        }
        Cmd::Record { dev, dir, secs, con_tono } => {
            use stagedeck_engine::recorder::{RecStatus, Recorder, RecorderOptions, State};
            let rate = dev.rate.unwrap_or(48_000);
            let n_in = stagedeck_engine::recorder::input_channels(dev.host.as_deref(), dev.device.as_deref(), rate)?;
            println!("La entrada ofrece {n_in} canales a {rate} Hz.");
            let player = if con_tono {
                let mut o = opts(&dev, Some(rate));
                if o.channels.is_none() {
                    o.channels = Some(devices::max_channels(o.host.as_deref(), o.device.as_deref(), rate)?);
                }
                let p = Player::start(&o, vec![], None, Some(secs as f64 + 5.0), false, 0, false)?;
                print_info(&p);
                Some(p)
            } else {
                None
            };
            let mut rec = Recorder::start(RecorderOptions {
                host: dev.host.clone(),
                device: dev.device.clone(),
                rate,
                root: dir,
                title: "Prueba".into(),
            })?;
            let st: std::sync::Arc<RecStatus> = rec.status.clone();
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(secs) && !matches!(st.state(), State::Failed) {
                std::thread::sleep(Duration::from_secs(1));
                let peaks: Vec<String> = (0..st.channels.load(Relaxed) as usize).map(|c| format!("{:.2}", st.take_peak(c))).collect();
                println!(
                    "{:?} · {:.1} s · {} canales · perdido {} · picos [{}]",
                    st.state(),
                    st.seconds(),
                    st.channels.load(Relaxed),
                    st.lost_frames.load(Relaxed),
                    peaks.join(" ")
                );
            }
            let ok = rec.stop_and_wait(Duration::from_secs(10));
            println!("Parada: {:?} (cerrada a tiempo: {ok}). Carpeta: {}", st.state(), st.dir().display());
            if !st.message().is_empty() {
                println!("Mensaje: {}", st.message());
            }
            if let Some(p) = player {
                let bad = p.shared.late.load(Relaxed) + p.shared.errors.load(Relaxed) + p.shared.over_budget.load(Relaxed);
                println!("Reproducción durante la grabación: {bad} incidencias (0 = grabar no la afectó).");
            }
            Ok(())
        }
        Cmd::SwapStress { dev, secs, every_ms } => {
            let rate = dev.rate.unwrap_or(48_000);
            let mut o = opts(&dev, Some(rate));
            if o.channels.is_none() {
                o.channels = Some(devices::max_channels(o.host.as_deref(), o.device.as_deref(), rate)?);
            }
            let p = Player::open(&o, 0)?;
            print_info(&p);
            let nch = p.shared.channels;
            // Dos programas de 8 pistas estéreo con 3 clips cada una, en silencio, con clic.
            let silent = std::sync::Arc::new(vec![0.0f32; 20 * rate as usize * 2]);
            let make = |shift: usize| -> Program {
                let tracks: Vec<Track> = (0..8)
                    .map(|t| {
                        let clips = (0..3).map(|k| Clip::new(k as u64 * 20 * rate as u64, silent.clone(), 32, 32)).collect();
                        Track::with_clips(format!("t{t}"), rate, 2, clips, &[(t * 2 + shift) % nch, (t * 2 + 1 + shift) % nch], 1.0)
                    })
                    .collect();
                let click = Click { bpm: 120.0, out: 0, gain: 0.0, beats_per_bar: 4, beats: None };
                Program::single(Song::new(tracks, Some(click)))
            };
            let (a, b) = (make(0), make(1));
            p.load_program_with(a.clone(), PosMode::Reset { play: true })?;
            let t0 = Instant::now();
            let mut n = 0u64;
            while t0.elapsed() < Duration::from_secs(secs) {
                std::thread::sleep(Duration::from_millis(every_ms));
                p.load_program_with(if n % 2 == 0 { b.clone() } else { a.clone() }, PosMode::Keep)?;
                n += 1;
                if n % 20 == 0 {
                    println!(
                        "{:>4} s · cambios {} · cb máx {} µs · tardíos {} · >70% {} · errores {}",
                        t0.elapsed().as_secs(),
                        n,
                        p.shared.max_cb_us.load(Relaxed),
                        p.shared.late.load(Relaxed),
                        p.shared.over_budget.load(Relaxed),
                        p.shared.errors.load(Relaxed)
                    );
                }
            }
            let bad = p.shared.late.load(Relaxed) + p.shared.over_budget.load(Relaxed) + p.shared.errors.load(Relaxed);
            println!(
                "
Resumen: {n} cambios de programa, {} callbacks, máximo {} µs. {}",
                p.shared.callbacks.load(Relaxed),
                p.shared.max_cb_us.load(Relaxed),
                if bad == 0 { "SIN CORTES DETECTADOS" } else { "HAY INCIDENCIAS" }
            );
            Ok(())
        }
        Cmd::Play(a) => {
            if a.files.is_empty() && a.click_bpm.is_none() {
                bail!("Indica al menos un archivo WAV, o --click-bpm. Ejemplo: play 1-bombo.wav 2-hats.wav --click-bpm 120");
            }
            // El shell de Windows no expande *.wav: lo hacemos nosotros.
            let mut files = Vec::new();
            for f in &a.files {
                if f.contains('*') {
                    let path = std::path::Path::new(f);
                    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
                    let pat = path.file_name().unwrap().to_string_lossy().to_string();
                    let ext = pat.trim_start_matches('*').to_lowercase();
                    let mut found: Vec<_> = std::fs::read_dir(dir)?
                        .filter_map(|e| e.ok())
                        .map(|e| e.path())
                        .filter(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase().ends_with(&ext)).unwrap_or(false))
                        .collect();
                    found.sort();
                    files.extend(found.into_iter().map(|p| p.to_string_lossy().to_string()));
                } else {
                    files.push(f.clone());
                }
            }
            println!("Cargando {} archivo(s) en memoria…", files.len());
            let (tracks, rate) = load_tracks(&files)?;
            let click = a.click_bpm.map(|bpm| Click {
                bpm,
                out: a.click_out.saturating_sub(1),
                gain: 0.5,
                beats_per_bar: 4,
                beats: None,
            });
            let p = Player::start(&opts(&a.dev, rate), tracks, click, None, a.looping, 0, false)?;
            print_info(&p);
            run(p, a.seconds, a.log, !a.no_ui)
        }
    }
}
