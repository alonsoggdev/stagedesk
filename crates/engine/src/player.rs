//! Reproductor multipista con enrutado a canales de salida.

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Instant;

use crate::devices;

/// Un trozo de audio colocado en una pista.
#[derive(Clone)]
pub struct Clip {
    /// Fotograma de la canción en el que empieza.
    pub start: u64,
    /// Muestras entrelazadas, con los canales de la pista.
    pub data: Arc<Vec<f32>>,
    /// Fundidos de entrada y salida en fotogramas (evitan chasquidos en los cortes).
    pub fade_in: u32,
    pub fade_out: u32,
}

impl Clip {
    pub fn new(start: u64, data: Arc<Vec<f32>>, fade_in: u32, fade_out: u32) -> Self {
        Self { start, data, fade_in, fade_out }
    }
}

/// Pista en memoria (f32 entrelazado) con su enrutado.
#[derive(Clone)]
pub struct Track {
    pub name: String,
    pub sample_rate: u32,
    pub channels: usize,
    pub clips: Vec<Clip>,
    /// (canal de salida, canal origen A, canal origen B). Si A != B se hace la media.
    routes: Vec<(usize, usize, usize)>,
    pub gain: f32,
}

impl Track {
    /// `outs` son canales de salida con índice base 0.
    pub fn new(
        name: impl Into<String>,
        sample_rate: u32,
        channels: usize,
        data: Vec<f32>,
        outs: &[usize],
        gain: f32,
    ) -> Self {
        Self::from_arc(name, sample_rate, channels, Arc::new(data), outs, gain)
    }

    /// Una pista con un solo clip desde el principio, compartiendo los datos.
    pub fn from_arc(
        name: impl Into<String>,
        sample_rate: u32,
        channels: usize,
        data: Arc<Vec<f32>>,
        outs: &[usize],
        gain: f32,
    ) -> Self {
        Self::with_clips(name, sample_rate, channels, vec![Clip::new(0, data, 0, 0)], outs, gain)
    }

    pub fn with_clips(
        name: impl Into<String>,
        sample_rate: u32,
        channels: usize,
        clips: Vec<Clip>,
        outs: &[usize],
        gain: f32,
    ) -> Self {
        let channels = channels.max(1);
        let mut routes = Vec::with_capacity(outs.len());
        for (k, &o) in outs.iter().enumerate() {
            if outs.len() == 1 && channels == 2 {
                routes.push((o, 0, 1)); // estéreo a un solo canal: mezcla a mono
            } else {
                let c = k.min(channels - 1);
                routes.push((o, c, c));
            }
        }
        Self { name: name.into(), sample_rate, channels, clips, routes, gain }
    }

    pub fn frames(&self) -> usize {
        self.clips
            .iter()
            .map(|c| c.start as usize + c.data.len() / self.channels)
            .max()
            .unwrap_or(0)
    }

    pub fn max_out(&self) -> usize {
        self.routes.iter().map(|r| r.0).max().unwrap_or(0)
    }

    /// Canales de salida (base 0) por los que suena la pista.
    pub fn out_channels(&self) -> Vec<usize> {
        self.routes.iter().map(|r| r.0).collect()
    }

    /// Descarta las salidas que no existen en un dispositivo de `nch` canales.
    pub fn retain_outs(&mut self, nch: usize) {
        self.routes.retain(|r| r.0 < nch);
    }
}

/// Lo que suena de una canción: pistas y clic.
#[derive(Clone, Default)]
pub struct Song {
    pub tracks: Vec<Track>,
    pub click: Option<Click>,
}

impl Song {
    pub fn new(tracks: Vec<Track>, click: Option<Click>) -> Self {
        Self { tracks, click }
    }

    pub fn total_frames(&self) -> u64 {
        self.tracks.iter().map(|t| t.frames() as u64).max().unwrap_or(0)
    }
}

/// Una canción colocada en la línea de tiempo del programa.
#[derive(Clone, Default)]
pub struct Item {
    pub song: Song,
    /// Fotograma del programa en el que empieza.
    pub start: u64,
    /// Volumen a lo largo del programa: puntos (fotograma del programa, ganancia), con
    /// interpolación lineal. Vacío = ganancia 1.
    pub env: Arc<Vec<(u64, f32)>>,
}

/// Todo lo que suena de principio a fin: una canción suelta o una setlist entera.
#[derive(Clone, Default)]
pub struct Program {
    pub items: Vec<Item>,
    /// Fotogramas del programa donde la reproducción se detiene sola y espera a «play».
    pub stops: Vec<u64>,
}

pub const MAX_ITEMS: usize = 256;

impl Program {
    pub fn single(song: Song) -> Self {
        Self { items: vec![Item { song, start: 0, env: Arc::new(vec![]) }], stops: vec![] }
    }

    pub fn total_frames(&self) -> u64 {
        self.items.iter().map(|i| i.start + i.song.total_frames()).max().unwrap_or(0)
    }
}

/// Qué hacer con la posición al cambiar de programa.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PosMode {
    /// Vuelve al principio. `play` dice si empieza a sonar o se queda en pausa.
    Reset { play: bool },
    /// Sigue en el mismo punto (recortado a la nueva duración).
    Keep,
    /// Resta `frames` a la posición actual, en el propio hilo de audio, sin salto: sirve para
    /// «correr» la ventana de una setlist cuando el programa nuevo empieza `frames` más tarde.
    Rebase(u64),
}

struct Swap {
    program: Program,
    mode: PosMode,
}

/// Metrónomo generado en el propio motor.
#[derive(Clone)]
pub struct Click {
    /// Tempo fijo, usado si no hay `beats`.
    pub bpm: f64,
    /// Canal de salida, base 0.
    pub out: usize,
    pub gain: f32,
    pub beats_per_bar: u32,
    /// Fotogramas (desde el inicio de la canción) de cada tiempo, para seguir un mapa de tempo.
    pub beats: Option<Arc<Vec<u64>>>,
}

/// Estado compartido entre el hilo de audio y el resto. Todo atómico.
pub struct Shared {
    pub playing: AtomicBool,
    pub looping: AtomicBool,
    pub click_on: AtomicBool,
    /// Saca el clic también por el canal siguiente (para oírlo en los dos auriculares).
    pub click_both: AtomicBool,
    /// Posición pedida en fotogramas, o -1 si no hay petición.
    pub seek: AtomicI64,
    pub pos: AtomicU64,
    pub finished: AtomicBool,
    pub callbacks: AtomicU64,
    pub max_cb_us: AtomicU32,
    /// Callbacks que usaron más del 70 % del tiempo disponible.
    pub over_budget: AtomicU32,
    /// Callbacks que llegaron con más de 2,5 periodos de retraso.
    pub late: AtomicU32,
    pub errors: AtomicU32,
    pub last_frames: AtomicU32,
    /// Pico por canal desde la última lectura (bits de f32, no negativos).
    pub peaks: Vec<AtomicU32>,
    /// Duración de la canción cargada, en fotogramas.
    pub total_frames: AtomicU64,
    /// Sube cada vez que el motor adopta una canción nueva.
    pub song_gen: AtomicU64,
    pub sample_rate: u32,
    pub channels: usize,
}

impl Shared {
    fn new(nch: usize, rate: u32, total: u64, playing: bool, looping: bool) -> Self {
        Shared {
            playing: AtomicBool::new(playing),
            looping: AtomicBool::new(looping),
            click_on: AtomicBool::new(true),
            click_both: AtomicBool::new(false),
            seek: AtomicI64::new(-1),
            pos: AtomicU64::new(0),
            finished: AtomicBool::new(false),
            callbacks: AtomicU64::new(0),
            max_cb_us: AtomicU32::new(0),
            over_budget: AtomicU32::new(0),
            late: AtomicU32::new(0),
            errors: AtomicU32::new(0),
            last_frames: AtomicU32::new(0),
            peaks: (0..nch).map(|_| AtomicU32::new(0)).collect(),
            total_frames: AtomicU64::new(total),
            song_gen: AtomicU64::new(0),
            sample_rate: rate,
            channels: nch,
        }
    }

    pub fn take_peak(&self, ch: usize) -> f32 {
        f32::from_bits(self.peaks[ch].swap(0, Relaxed))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Nombre (o parte del nombre) del host de audio. Por defecto el del sistema.
    pub host: Option<String>,
    /// Nombre (o parte del nombre) del dispositivo de salida. Por defecto el del sistema.
    pub device: Option<String>,
    pub rate: Option<u32>,
    /// Canales exactos que se piden. Por defecto el mínimo que cubra el enrutado.
    pub channels: Option<u16>,
    /// Tamaño de búfer en fotogramas.
    pub buffer: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub host: String,
    pub device: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub format: String,
    pub buffer_requested: Option<u32>,
    pub buffer_range: String,
}

pub struct Player {
    _stream: cpal::Stream,
    pub shared: Arc<Shared>,
    pub info: StreamInfo,
    tx: std::sync::Mutex<rtrb::Producer<Swap>>,
    garbage: std::sync::Mutex<rtrb::Consumer<Program>>,
}

struct Mixer {
    /// Segundos por canal para la prueba de tono.
    tone_secs: Option<f64>,
    sh: Arc<Shared>,
    pos: u64,
    total: u64,
    nch: usize,
    sr: f32,
    scratch: Vec<f32>,
    last_start: Option<Instant>,
    tone_phase: f32,
    rx: rtrb::Consumer<Swap>,
    garbage: rtrb::Producer<Program>,
    program: Program,
    /// Último tiempo de clic visto en cada elemento (para no buscarlo desde cero cada fotograma).
    click_idx: Vec<usize>,
    gbuf: Vec<f32>,
}

const CHUNK_FRAMES: usize = 1024;

impl Mixer {
    #[allow(clippy::too_many_arguments)]
    fn new(
        sh: Arc<Shared>,
        program: Program,
        tone_secs: Option<f64>,
        total: u64,
        nch: usize,
        sr: f32,
        rx: rtrb::Consumer<Swap>,
        garbage: rtrb::Producer<Program>,
    ) -> Self {
        let mut click_idx = Vec::with_capacity(MAX_ITEMS);
        click_idx.resize(program.items.len(), 0);
        Mixer {
            tone_secs,
            sh,
            pos: 0,
            total,
            nch,
            sr,
            scratch: vec![0.0; CHUNK_FRAMES * nch],
            last_start: None,
            tone_phase: 0.0,
            rx,
            garbage,
            program,
            click_idx,
            gbuf: vec![1.0; CHUNK_FRAMES],
        }
    }

    fn process<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T]) {
        let t0 = Instant::now();
        let nch = self.nch;
        let frames = data.len() / nch;
        if frames == 0 {
            return;
        }
        self.adopt_new_program();
        let budget_us = frames as f64 / self.sr as f64 * 1e6;
        if let Some(prev) = self.last_start {
            let gap = t0.duration_since(prev).as_secs_f64() * 1e6;
            // El primer callback y los siguientes inmediatos pueden llegar en ráfaga.
            if gap > budget_us * 2.5 {
                self.sh.late.fetch_add(1, Relaxed);
            }
        }
        self.last_start = Some(t0);
        self.sh.last_frames.store(frames as u32, Relaxed);

        for chunk in data.chunks_mut(CHUNK_FRAMES * nch) {
            let n = chunk.len() / nch;
            self.render(n);
            for (o, s) in chunk.iter_mut().zip(self.scratch[..n * nch].iter()) {
                *o = T::from_sample(*s);
            }
        }

        let el = t0.elapsed().as_secs_f64() * 1e6;
        self.sh.callbacks.fetch_add(1, Relaxed);
        self.sh.max_cb_us.fetch_max(el as u32, Relaxed);
        if el > budget_us * 0.7 {
            self.sh.over_budget.fetch_add(1, Relaxed);
        }
        self.sh.pos.store(self.pos, Relaxed);
    }

    /// Cambia de programa sin bloquear ni liberar memoria en el hilo de audio.
    fn adopt_new_program(&mut self) {
        while let Ok(sw) = self.rx.pop() {
            let old = std::mem::replace(&mut self.program, sw.program);
            if let Err(rtrb::PushError::Full(old)) = self.garbage.push(old) {
                // Buzón lleno (no debería pasar): mejor fugar memoria que liberar aquí.
                std::mem::forget(old);
            }
            // `load_program` garantiza que cabe en la capacidad reservada: no reserva memoria.
            self.click_idx.clear();
            self.click_idx.resize(self.program.items.len(), 0);
            self.total = self.program.total_frames();
            match sw.mode {
                PosMode::Reset { play } => {
                    self.pos = 0;
                    self.sh.playing.store(play && self.total > 0, Relaxed);
                }
                PosMode::Keep => self.pos = self.pos.min(self.total),
                PosMode::Rebase(r) => self.pos = self.pos.saturating_sub(r).min(self.total),
            }
            self.sh.finished.store(false, Relaxed);
            self.sh.total_frames.store(self.total, Relaxed);
            self.sh.song_gen.fetch_add(1, Relaxed);
        }
    }

    fn render(&mut self, n: usize) {
        let nch = self.nch;
        self.scratch[..n * nch].fill(0.0);

        let seek = self.sh.seek.swap(-1, Relaxed);
        if seek >= 0 {
            self.pos = (seek as u64).min(self.total);
            self.click_idx.fill(0);
        }
        if !self.sh.playing.load(Relaxed) {
            return;
        }
        let looping = self.sh.looping.load(Relaxed);
        let click_on = self.sh.click_on.load(Relaxed);
        let click_both = self.sh.click_both.load(Relaxed);

        let mut done = 0usize;
        while done < n {
            if self.pos >= self.total {
                if looping && self.total > 0 {
                    self.pos = 0;
                    self.click_idx.fill(0);
                } else {
                    self.sh.finished.store(true, Relaxed);
                    self.sh.playing.store(false, Relaxed);
                    break;
                }
            }
            let mut seg = (n - done).min((self.total - self.pos) as usize);
            let next_stop = self.program.stops.iter().copied().find(|&s| s > self.pos);
            if let Some(s) = next_stop {
                seg = seg.min((s - self.pos) as usize);
            }
            let out = &mut self.scratch[done * nch..(done + seg) * nch];
            mix_segment(
                &self.program,
                &mut self.click_idx,
                &mut self.gbuf,
                out,
                nch,
                self.sr,
                self.pos,
                seg,
                click_on,
                click_both,
            );
            if let Some(secs) = self.tone_secs {
                for f in 0..seg {
                    let p = self.pos + f as u64;
                    let ch = (p as f64 / (secs * self.sr as f64)) as usize % nch;
                    self.tone_phase += TAU * 440.0 / self.sr;
                    if self.tone_phase > TAU {
                        self.tone_phase -= TAU;
                    }
                    out[f * nch + ch] += self.tone_phase.sin() * 0.2;
                }
            }
            self.pos += seg as u64;
            done += seg;
            if next_stop == Some(self.pos) {
                // Parada programada: se detiene aquí y «play» continúa.
                self.sh.playing.store(false, Relaxed);
                break;
            }
        }

        let out = &self.scratch[..n * nch];
        for ch in 0..nch {
            let mut pk = 0.0f32;
            for f in 0..n {
                pk = pk.max(out[f * nch + ch].abs());
            }
            self.sh.peaks[ch].fetch_max(pk.to_bits(), Relaxed);
        }
    }
}

fn fill_env(env: &[(u64, f32)], lo: u64, hi: u64, out: &mut [f32]) {
    let mut k = env.partition_point(|e| e.0 <= lo);
    for (i, g) in (lo..hi).enumerate() {
        while k < env.len() && env[k].0 <= g {
            k += 1;
        }
        out[i] = if k == 0 {
            env[0].1
        } else if k == env.len() {
            env[k - 1].1
        } else {
            let (f0, v0) = env[k - 1];
            let (f1, v1) = env[k];
            v0 + (v1 - v0) * ((g - f0) as f32 / (f1 - f0) as f32)
        };
    }
}

#[inline]
fn click_value(sr: f32, c: &Click, local: u64, idx: &mut usize) -> f32 {
    let (k, off) = match &c.beats {
        Some(beats) if !beats.is_empty() => {
            if *idx >= beats.len() || beats[*idx] > local {
                *idx = beats.partition_point(|&b| b <= local).saturating_sub(1);
            }
            while *idx + 1 < beats.len() && beats[*idx + 1] <= local {
                *idx += 1;
            }
            if beats[*idx] > local {
                return 0.0;
            }
            (*idx as u64, (local - beats[*idx]) as f32)
        }
        _ => {
            let interval = 60.0 / c.bpm * sr as f64;
            let k = (local as f64 / interval).floor();
            let start = (k * interval).round() as u64;
            (k as u64, local.saturating_sub(start) as f32)
        }
    };
    if off > sr * 0.08 {
        return 0.0;
    }
    let env = (-off / (sr * 0.012)).exp();
    let freq = if k % c.beats_per_bar.max(1) as u64 == 0 { 1600.0 } else { 1000.0 };
    (TAU * freq * off / sr).sin() * env * c.gain
}

/// Mezcla `len` fotogramas del programa desde `p0` sobre `out`.
#[allow(clippy::too_many_arguments)]
fn mix_segment(
    program: &Program,
    click_idx: &mut [usize],
    gbuf: &mut [f32],
    out: &mut [f32],
    nch: usize,
    sr: f32,
    p0: u64,
    len: usize,
    click_on: bool,
    click_both: bool,
) {
    let end = p0 + len as u64;
    for (ii, item) in program.items.iter().enumerate() {
        let it_total = item.song.total_frames();
        let lo = p0.max(item.start);
        let hi = end.min(item.start + it_total);
        if lo >= hi {
            continue;
        }
        let has_env = !item.env.is_empty();
        if has_env {
            fill_env(&item.env, lo, hi, &mut gbuf[..(hi - lo) as usize]);
        }
        for tr in &item.song.tracks {
            let ch = tr.channels;
            for clip in &tr.clips {
                let cs = item.start + clip.start;
                let frames = (clip.data.len() / ch) as u64;
                let ce = cs + frames;
                let a = lo.max(cs);
                let b = hi.min(ce);
                if a >= b {
                    continue;
                }
                for g in a..b {
                    let idx = (g - cs) as usize;
                    let mut gain = tr.gain;
                    if clip.fade_in > 0 && idx < clip.fade_in as usize {
                        gain *= idx as f32 / clip.fade_in as f32;
                    }
                    let rem = (ce - g) as usize;
                    if clip.fade_out > 0 && rem <= clip.fade_out as usize {
                        gain *= rem as f32 / clip.fade_out as f32;
                    }
                    if has_env {
                        gain *= gbuf[(g - lo) as usize];
                    }
                    let frame = &mut out[(g - p0) as usize * nch..(g - p0 + 1) as usize * nch];
                    let base = idx * ch;
                    for &(o, ca, cb) in &tr.routes {
                        let s = if ca == cb {
                            clip.data[base + ca]
                        } else {
                            (clip.data[base + ca] + clip.data[base + cb]) * 0.5
                        };
                        frame[o] += s * gain;
                    }
                }
            }
        }
        if let (Some(c), true) = (&item.song.click, click_on) {
            if c.out < nch {
                for g in lo..hi {
                    let mut v = click_value(sr, c, g - item.start, &mut click_idx[ii]);
                    if has_env {
                        v *= gbuf[(g - lo) as usize];
                    }
                    out[(g - p0) as usize * nch + c.out] += v;
                    if click_both && c.out + 1 < nch {
                        out[(g - p0) as usize * nch + c.out + 1] += v;
                    }
                }
            }
        }
    }
}

fn format_name(f: SampleFormat) -> String {
    format!("{f:?}")
}

fn format_rank(f: SampleFormat) -> u8 {
    match f {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I16 => 2,
        _ => 9,
    }
}

fn build<T: SizedSample + FromSample<f32> + Send + 'static>(
    device: &cpal::Device,
    cfg: StreamConfig,
    mut mixer: Mixer,
    errors: Arc<Shared>,
) -> Result<cpal::Stream> {
    device
        .build_output_stream::<T, _, _>(
            cfg,
            move |data: &mut [T], _| mixer.process(data),
            move |e| {
                errors.errors.fetch_add(1, Relaxed);
                eprintln!("\n[audio] error del dispositivo: {e}");
            },
            None,
        )
        .map_err(|e| anyhow!("No se pudo abrir el flujo de audio: {e}"))
}

/// Duración inicial del programa. Sin pistas: una pasada del tono de prueba, o «sin fin» solo si hay un
/// clic suelto (modo de pruebas por línea de comandos). Sin nada de eso, 0: una app que abre el dispositivo
/// sin canción no debe creer que hay horas de música (la interfaz dibuja la línea de tiempo con ese dato).
pub fn initial_total(tracks_total: u64, tone_secs: Option<f64>, click_only: bool, rate: u32, nch: usize) -> u64 {
    match (tracks_total, tone_secs) {
        (0, Some(secs)) => (secs * rate as f64) as u64 * nch as u64,
        (0, None) if click_only => u64::MAX / 4,
        (0, None) => 0,
        (t, _) => t,
    }
}

impl Player {
    /// Abre el dispositivo y arranca la reproducción (en pausa si `start_paused`).
    pub fn start(
        opts: &Options,
        tracks: Vec<Track>,
        click: Option<Click>,
        tone_secs: Option<f64>,
        looping: bool,
        min_channels: usize,
        start_paused: bool,
    ) -> Result<Player> {
        let host = devices::pick_host(opts.host.as_deref())?;
        let host_name = host.id().name().to_string();
        let device = devices::pick_output(&host, opts.device.as_deref())?;
        let dev_name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_else(|_| "?".into());

        let rate = opts.rate.unwrap_or(48_000);
        let mut needed = min_channels;
        for t in &tracks {
            needed = needed.max(t.max_out() + 1);
        }
        if let Some(c) = &click {
            needed = needed.max(c.out + 1);
        }
        for t in &tracks {
            if t.sample_rate != rate {
                bail!(
                    "«{}» está a {} Hz y el dispositivo se abre a {} Hz. \
                     Convierte el archivo o usa --rate {}.",
                    t.name,
                    t.sample_rate,
                    rate,
                    t.sample_rate
                );
            }
        }

        let configs: Vec<_> = device
            .supported_output_configs()
            .map_err(|e| anyhow!("No se pudieron leer las configuraciones: {e}"))?
            .collect();
        let mut candidates: Vec<_> = configs
            .iter()
            .filter(|c| c.min_sample_rate() <= rate && rate <= c.max_sample_rate())
            .filter(|c| match opts.channels {
                Some(n) => c.channels() == n,
                None => c.channels() as usize >= needed,
            })
            .collect();
        candidates.sort_by_key(|c| (c.channels(), format_rank(c.sample_format())));
        let Some(chosen) = candidates.first().copied() else {
            let mut at_rate: Vec<u16> = configs
                .iter()
                .filter(|c| c.min_sample_rate() <= rate && rate <= c.max_sample_rate())
                .map(|c| c.channels())
                .collect();
            at_rate.sort_unstable();
            at_rate.dedup();
            bail!(
                "«{dev_name}» no ofrece {} canales de salida a {rate} Hz. \
                 A esa frecuencia ofrece: {} canales. \
                 Revisa los números de canal del enrutado (--click-out incluido) o usa --rate. \
                 Con «devices» ves todo lo que ofrece cada dispositivo.",
                opts.channels.map(|n| n as usize).unwrap_or(needed),
                if at_rate.is_empty() {
                    "ninguno".to_string()
                } else {
                    at_rate.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ")
                }
            );
        };
        if format_rank(chosen.sample_format()) == 9 {
            bail!(
                "Formato de muestra {:?} aún no soportado por el prototipo.",
                chosen.sample_format()
            );
        }

        let (buffer_size, range_txt) = match chosen.buffer_size() {
            SupportedBufferSize::Range { min, max } => (
                opts.buffer
                    .map(|b| BufferSize::Fixed(b.clamp(*min, *max)))
                    .unwrap_or(BufferSize::Default),
                format!("{min}-{max}"),
            ),
            SupportedBufferSize::Unknown => (
                opts.buffer.map(BufferSize::Fixed).unwrap_or(BufferSize::Default),
                "desconocido".to_string(),
            ),
        };
        let cfg = StreamConfig {
            channels: chosen.channels(),
            sample_rate: rate,
            buffer_size,
        };
        let nch = cfg.channels as usize;

        let total = tracks.iter().map(|t| t.frames() as u64).max().unwrap_or(0);
        let total = initial_total(total, tone_secs, click.is_some(), rate, nch);
        let shared = Arc::new(Shared::new(nch, rate, total, !start_paused, looping));
        let (tx, rx) = rtrb::RingBuffer::<Swap>::new(8);
        let (garbage_tx, garbage_rx) = rtrb::RingBuffer::<Program>::new(16);
        let mixer = Mixer::new(
            shared.clone(),
            Program::single(Song::new(tracks, click)),
            tone_secs,
            total,
            nch,
            rate as f32,
            rx,
            garbage_tx,
        );

        let fmt = chosen.sample_format();
        let stream = match fmt {
            SampleFormat::F32 => build::<f32>(&device, cfg, mixer, shared.clone()),
            SampleFormat::I32 => build::<i32>(&device, cfg, mixer, shared.clone()),
            SampleFormat::I16 => build::<i16>(&device, cfg, mixer, shared.clone()),
            _ => unreachable!(),
        }
        .with_context(|| format!("Dispositivo «{dev_name}»"))?;
        stream
            .play()
            .map_err(|e| anyhow!("No se pudo arrancar el flujo: {e}"))?;

        Ok(Player {
            _stream: stream,
            shared,
            info: StreamInfo {
                host: host_name,
                device: dev_name,
                channels: nch as u16,
                sample_rate: rate,
                format: format_name(fmt),
                buffer_requested: opts.buffer,
                buffer_range: range_txt,
            },
            tx: std::sync::Mutex::new(tx),
            garbage: std::sync::Mutex::new(garbage_rx),
        })
    }

    /// Abre el dispositivo en pausa y sin canción, listo para `load_song`.
    pub fn open(opts: &Options, min_channels: usize) -> Result<Player> {
        Player::start(opts, vec![], None, None, false, min_channels, true)
    }

    /// Cambia la canción en caliente. Con `keep_pos` sigue sonando desde el mismo punto;
    /// si no, vuelve al principio y se pausa. Las salidas que el dispositivo no tiene se descartan.
    pub fn load_song(&self, song: Song, keep_pos: bool) -> Result<()> {
        self.load_program(Program::single(song), keep_pos)
    }

    /// Cambia en caliente todo lo que suena (una canción o una setlist con sus transiciones).
    pub fn load_program(&self, program: Program, keep_pos: bool) -> Result<()> {
        self.load_program_with(program, if keep_pos { PosMode::Keep } else { PosMode::Reset { play: false } })
    }

    pub fn load_program_with(&self, mut program: Program, mode: PosMode) -> Result<()> {
        if program.items.len() > MAX_ITEMS {
            bail!("Un programa admite como máximo {MAX_ITEMS} canciones");
        }
        let nch = self.shared.channels;
        for item in &mut program.items {
            for t in &mut item.song.tracks {
                t.retain_outs(nch);
            }
            if let Some(c) = item.song.click.as_mut() {
                if c.out >= nch {
                    item.song.click = None;
                }
            }
        }
        program.stops.sort_unstable();
        // Libera aquí (no en el hilo de audio) lo que el motor ya ha soltado.
        if let Ok(mut g) = self.garbage.lock() {
            while g.pop().is_ok() {}
        }
        self.tx
            .lock()
            .map_err(|_| anyhow!("Cola de audio bloqueada"))?
            .push(Swap { program, mode })
            .map_err(|_| anyhow!("El motor de audio no está respondiendo"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer(nch: usize) -> (Mixer, rtrb::Producer<Swap>, rtrb::Consumer<Program>) {
        let sh = Arc::new(Shared::new(nch, 48_000, 0, true, false));
        let (tx, rx) = rtrb::RingBuffer::<Swap>::new(8);
        let (gtx, grx) = rtrb::RingBuffer::<Program>::new(16);
        let m = Mixer::new(sh, Program::default(), None, 0, nch, 48_000.0, rx, gtx);
        (m, tx, grx)
    }

    fn song_of(frames: usize, out: usize, value: f32) -> Song {
        Song::new(vec![Track::new("t", 48_000, 1, vec![value; frames], &[out], 1.0)], None)
    }

    fn swap(song: Song, keep_pos: bool) -> Swap {
        Swap { program: Program::single(song), mode: if keep_pos { PosMode::Keep } else { PosMode::Reset { play: false } } }
    }

    #[test]
    fn cambiar_de_cancion_en_caliente() {
        let (mut m, mut tx, mut garbage) = mixer(4);
        let mut out = vec![0f32; 100 * 4];
        tx.push(swap(song_of(1000, 2, 0.5), false)).ok().unwrap();
        m.process(&mut out);
        assert_eq!(m.total, 1000);
        assert_eq!(m.sh.total_frames.load(Relaxed), 1000);
        assert_eq!(m.sh.song_gen.load(Relaxed), 1);
        // Tras cargar con keep_pos=false se queda en pausa y al principio: silencio.
        assert!(!m.sh.playing.load(Relaxed));
        assert!(out.iter().all(|s| *s == 0.0));

        m.sh.playing.store(true, Relaxed);
        m.process(&mut out);
        assert_eq!(out[2], 0.5); // primer fotograma, canal 2
        assert_eq!(out[0], 0.0);
        assert_eq!(m.pos, 100);

        // Cambio conservando la posición: sigue sonando donde estaba, con otro enrutado.
        tx.push(swap(song_of(1000, 3, 0.25), true)).ok().unwrap();
        m.process(&mut out);
        assert!(m.sh.playing.load(Relaxed));
        assert_eq!(out[3], 0.25);
        assert_eq!(out[2], 0.0);
        assert_eq!(m.pos, 200);
        assert_eq!(m.sh.song_gen.load(Relaxed), 2);

        // Los programas sustituidos vuelven por el buzón, para soltarlos fuera del hilo de audio.
        assert_eq!(garbage.slots(), 2);
        assert!(garbage.pop().is_ok());
    }

    #[test]
    fn cancion_mas_corta_recoloca_la_posicion_y_cancion_vacia_no_suena() {
        let (mut m, mut tx, _g) = mixer(2);
        tx.push(swap(song_of(10_000, 0, 0.5), false)).ok().unwrap();
        let mut out = vec![0f32; 64 * 2];
        m.process(&mut out);
        m.sh.playing.store(true, Relaxed);
        m.sh.seek.store(9000, Relaxed);
        m.process(&mut out);
        tx.push(swap(song_of(500, 0, 0.5), true)).ok().unwrap();
        m.process(&mut out);
        assert!(m.pos <= 500);
        tx.push(swap(Song::default(), false)).ok().unwrap();
        m.sh.playing.store(true, Relaxed);
        m.process(&mut out);
        assert!(out.iter().all(|s| *s == 0.0));
        assert!(!m.sh.playing.load(Relaxed) || m.sh.finished.load(Relaxed));
    }

    #[test]
    fn salida_fuera_de_rango_no_rompe_el_mezclador() {
        let (mut m, mut tx, _g) = mixer(2);
        let mut song = song_of(100, 5, 0.5);
        song.click = Some(Click { bpm: 120.0, out: 9, gain: 1.0, beats_per_bar: 4, beats: None });
        for t in &mut song.tracks {
            t.retain_outs(2);
        }
        tx.push(swap(song, false)).ok().unwrap();
        let mut out = vec![0f32; 64 * 2];
        m.process(&mut out);
        m.sh.playing.store(true, Relaxed);
        m.process(&mut out);
        assert!(out.iter().all(|s| *s == 0.0));
    }

    fn run(m: &mut Mixer, frames: usize) -> Vec<f32> {
        let nch = m.nch;
        let mut all = Vec::new();
        let mut left = frames;
        while left > 0 {
            let n = left.min(128);
            let mut out = vec![0f32; n * nch];
            m.process(&mut out);
            all.extend(out);
            left -= n;
        }
        all
    }

    #[test]
    fn clips_se_colocan_donde_toca_y_dejan_silencio_entre_medias() {
        let (mut m, mut tx, _g) = mixer(1);
        let a = Arc::new(vec![1.0f32; 100]);
        let tr = Track::with_clips(
            "t",
            48_000,
            1,
            vec![Clip::new(0, a.clone(), 0, 0), Clip::new(300, a, 0, 0)],
            &[0],
            1.0,
        );
        tx.push(swap(Song::new(vec![tr], None), false)).ok().unwrap();
        run(&mut m, 128);
        m.sh.playing.store(true, Relaxed);
        let out = run(&mut m, 400);
        assert_eq!(out[0], 1.0);
        assert_eq!(out[99], 1.0);
        assert_eq!(out[100], 0.0);
        assert_eq!(out[299], 0.0);
        assert_eq!(out[300], 1.0);
        assert_eq!(out[399], 1.0);
    }

    #[test]
    fn fundidos_de_clip_evitan_saltos() {
        let (mut m, mut tx, _g) = mixer(1);
        let tr = Track::with_clips("t", 48_000, 1, vec![Clip::new(0, Arc::new(vec![1.0f32; 200]), 50, 50)], &[0], 1.0);
        tx.push(swap(Song::new(vec![tr], None), false)).ok().unwrap();
        run(&mut m, 128);
        m.sh.playing.store(true, Relaxed);
        let out = run(&mut m, 200);
        assert_eq!(out[0], 0.0);
        assert!((out[25] - 0.5).abs() < 1e-6);
        assert_eq!(out[100], 1.0);
        assert!((out[175] - 0.5).abs() < 1e-6);
        assert!(out[199] < 0.05);
    }

    #[test]
    fn cada_cancion_del_programa_empieza_en_su_sitio_con_su_volumen() {
        let (mut m, mut tx, _g) = mixer(2);
        let a = Item {
            song: song_of(1000, 0, 1.0),
            start: 0,
            // Fundido de salida de 500 a 1000.
            env: Arc::new(vec![(500, 1.0), (1000, 0.0)]),
        };
        let b = Item {
            song: song_of(1000, 1, 1.0),
            start: 500,
            env: Arc::new(vec![(500, 0.0), (1000, 1.0)]),
        };
        let prog = Program { items: vec![a, b], stops: vec![] };
        tx.push(Swap { program: prog, mode: PosMode::Reset { play: false } }).ok().unwrap();
        run(&mut m, 128);
        m.sh.playing.store(true, Relaxed);
        let out = run(&mut m, 1500);
        let at = |f: usize, ch: usize| out[f * 2 + ch];
        assert_eq!(at(100, 0), 1.0);
        assert_eq!(at(100, 1), 0.0);
        assert!((at(750, 0) - 0.5).abs() < 1e-3);
        assert!((at(750, 1) - 0.5).abs() < 1e-3);
        assert_eq!(at(1200, 0), 0.0);
        assert_eq!(at(1200, 1), 1.0);
        assert_eq!(m.total, 1500);
    }

    #[test]
    fn parada_programada_pausa_y_play_continua() {
        let (mut m, mut tx, _g) = mixer(1);
        let prog = Program { items: Program::single(song_of(1000, 0, 0.5)).items, stops: vec![300] };
        tx.push(Swap { program: prog, mode: PosMode::Reset { play: false } }).ok().unwrap();
        run(&mut m, 128);
        m.sh.playing.store(true, Relaxed);
        let out = run(&mut m, 600);
        assert_eq!(m.pos, 300);
        assert!(!m.sh.playing.load(Relaxed));
        assert_eq!(out[299], 0.5);
        assert_eq!(out[300], 0.0);
        m.sh.playing.store(true, Relaxed);
        let out = run(&mut m, 200);
        assert_eq!(out[0], 0.5);
        assert_eq!(m.pos, 500);
        assert!(m.sh.playing.load(Relaxed));
    }

    #[test]
    fn clic_sigue_el_mapa_de_tiempos() {
        let (mut m, mut tx, _g) = mixer(1);
        // Tiempos en 0, 1000, 3000: cada uno debe empezar justo ahí.
        let click = Click { bpm: 120.0, out: 0, gain: 1.0, beats_per_bar: 4, beats: Some(Arc::new(vec![0, 1000, 3000])) };
        let silent = Track::new("s", 48_000, 1, vec![0.0; 4000], &[0], 1.0);
        tx.push(swap(Song::new(vec![silent], Some(click)), false)).ok().unwrap();
        run(&mut m, 128);
        m.sh.playing.store(true, Relaxed);
        let out = run(&mut m, 4000);
        let onset = |from: usize| (from..from + 200).find(|&i| out[i].abs() > 0.05);
        assert!(onset(0).is_some());
        let second = onset(1000).unwrap();
        assert!(second <= 1010, "segundo tiempo en {second}");
        let third = onset(3000).unwrap();
        assert!(third <= 3010, "tercer tiempo en {third}");
        // Entre medias, el clic del 2.º tiempo se va apagando.
        let peak = |a: usize, b: usize| out[a..b].iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak(1000, 1200) > peak(2000, 2200) * 3.0);
        // Tras buscar atrás, el clic sigue sonando bien.
        m.sh.seek.store(1000, Relaxed);
        let again = run(&mut m, 200);
        assert!(again.iter().any(|s| s.abs() > 0.05));
    }

    #[test]
    fn reubicar_la_ventana_no_produce_saltos_y_reiniciar_puede_empezar_sonando() {
        let (mut m, mut tx, _g) = mixer(1);
        // Un programa con una canción que empieza en 1000 y suena un valor distinto en cada fotograma.
        let ramp: Vec<f32> = (0..2000).map(|i| i as f32 / 10_000.0).collect();
        let item = Item { song: Song::new(vec![Track::new("t", 48_000, 1, ramp.clone(), &[0], 1.0)], None), start: 1000, env: Arc::new(vec![]) };
        tx.push(Swap { program: Program { items: vec![item], stops: vec![] }, mode: PosMode::Reset { play: false } }).ok().unwrap();
        run(&mut m, 128);
        m.sh.seek.store(1500, Relaxed);
        m.sh.playing.store(true, Relaxed);
        let before = run(&mut m, 128); // suena 1500..1628 -> muestras 500..628
        assert!((before[0] - 0.05).abs() < 1e-6);
        assert_eq!(m.pos, 1628);
        // Programa nuevo que empieza en 0 (la canción se corre 1000 fotogramas hacia atrás).
        let item = Item { song: Song::new(vec![Track::new("t", 48_000, 1, ramp, &[0], 1.0)], None), start: 0, env: Arc::new(vec![]) };
        tx.push(Swap { program: Program { items: vec![item], stops: vec![] }, mode: PosMode::Rebase(1000) }).ok().unwrap();
        let after = run(&mut m, 64); // debe seguir justo donde iba: muestra 628
        assert!((after[0] - 0.0628).abs() < 1e-6, "{}", after[0]);
        assert!(m.sh.playing.load(Relaxed));
        // Reiniciar empezando a sonar.
        let item = Item { song: song_of(500, 0, 0.5), start: 0, env: Arc::new(vec![]) };
        tx.push(Swap { program: Program { items: vec![item], stops: vec![] }, mode: PosMode::Reset { play: true } }).ok().unwrap();
        let out = run(&mut m, 10);
        assert_eq!(out[0], 0.5);
    }

    #[test]
    fn mezclar_una_banda_entera_cuesta_una_fraccion_del_tiempo_disponible() {
        let (mut m, mut tx, _g) = mixer(18);
        // 20 pistas estéreo con 6 clips de 10 s, salidas repartidas, clic con mapa y una canción
        // entrando con fundido por encima de otra: la peor situación realista de directo.
        let data = Arc::new(vec![0.05f32; 2 * 480_000]);
        let song = |shift: usize| {
            let tracks: Vec<Track> = (0..20)
                .map(|t| {
                    let clips: Vec<Clip> = (0..6).map(|k| Clip::new(k * 480_000, data.clone(), 32, 32)).collect();
                    Track::with_clips("t", 48_000, 2, clips, &[(t + shift) % 18, (t + shift + 1) % 18], 0.5)
                })
                .collect();
            let beats: Vec<u64> = (0..200).map(|b| b * 24_000).collect();
            let click = Click { bpm: 120.0, out: 17, gain: 0.5, beats_per_bar: 4, beats: Some(Arc::new(beats)) };
            Song::new(tracks, Some(click))
        };
        let a = Item { song: song(0), start: 0, env: Arc::new(vec![(0, 1.0), (2_000_000, 0.0)]) };
        let b = Item { song: song(3), start: 500_000, env: Arc::new(vec![(500_000, 0.0), (2_000_000, 1.0)]) };
        tx.push(Swap { program: Program { items: vec![a, b], stops: vec![] }, mode: PosMode::Reset { play: false } }).ok().unwrap();
        run(&mut m, 128);
        m.sh.playing.store(true, Relaxed);
        let t = Instant::now();
        let blocks = 2000;
        let mut out = vec![0f32; 480 * 18];
        for _ in 0..blocks {
            m.process(&mut out);
        }
        let per_block_us = t.elapsed().as_secs_f64() * 1e6 / blocks as f64;
        println!("coste medio por bloque de 10 ms: {per_block_us:.0} µs");
        // En compilación de pruebas sin optimizar no se exige nada; en release debe usar menos del 30 %.
        #[cfg(not(debug_assertions))]
        assert!(per_block_us < 3_000.0, "{per_block_us} µs por bloque de 10 ms");
        let _ = per_block_us;
    }

    #[test]
    fn un_motor_abierto_sin_cancion_tiene_duracion_cero() {
        // Regresión: antes valía u64::MAX/4 y la interfaz intentaba dibujar billones de compases.
        assert_eq!(initial_total(0, None, false, 48_000, 18), 0);
        assert_eq!(initial_total(0, None, true, 48_000, 2), u64::MAX / 4); // clic suelto (audiotest)
        assert_eq!(initial_total(0, Some(2.0), false, 48_000, 18), 2 * 48_000 * 18); // prueba de tono
        assert_eq!(initial_total(123_456, None, false, 48_000, 2), 123_456);
    }
}
