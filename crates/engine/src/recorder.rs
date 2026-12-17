//! Grabador multipista del directo.
//!
//! Graba cada canal de entrada del dispositivo (en la XR18, los canales USB) en un WAV mono de 24 bits
//! aparte, dentro de una carpeta con el nombre de la setlist.
//!
//! Regla de oro: **lo que le pase al grabador no puede afectar a la reproducción**. Por eso:
//! - Tiene su propio flujo de entrada (cpal) y su propio hilo. No comparte con el reproductor ni
//!   un solo bloqueo ni una sola variable.
//! - La función de audio solo copia a un búfer circular sin bloqueos (sin reservar memoria ni esperar al disco).
//! - Todo lo que puede fallar (disco lleno, dispositivo que se desenchufa, un pánico) se queda dentro del
//!   hilo del grabador y se cuenta en [`RecStatus`]; nadie más se entera.
//! - Un archivo que falla no detiene a los demás; un dispositivo que se cae se reintenta solo, y el hueco
//!   se rellena con silencio para que todas las pistas sigan alineadas.
//! - Las cabeceras de los WAV se actualizan cada pocos segundos: si el programa o el ordenador se caen,
//!   lo grabado hasta ese momento se puede abrir.

use crate::devices;
use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use std::any::Any;
use std::io::{BufWriter, Seek, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Máximo de canales que se graban.
pub const MAX_CHANNELS: usize = 64;
const BITS: u16 = 24;
const I24_MAX: f32 = 8_388_607.0;
/// Un WAV no pasa de 4 GiB. Con 24 bits mono a 48 kHz son unas 8 horas; se para antes de corromperlo.
const MAX_FILE_FRAMES: u64 = (u32::MAX as u64 - 4096) / 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Abriendo el dispositivo.
    Starting,
    Recording,
    /// El dispositivo se cayó; se reintenta solo. Lo que falta se rellena con silencio.
    Reconnecting,
    /// Se ha pedido parar y se están cerrando los archivos.
    Stopping,
    Stopped,
    /// No se pudo grabar (el motivo está en [`RecStatus::message`]).
    Failed,
}

impl State {
    fn from_u8(v: u8) -> State {
        match v {
            0 => State::Starting,
            1 => State::Recording,
            2 => State::Reconnecting,
            3 => State::Stopping,
            4 => State::Stopped,
            _ => State::Failed,
        }
    }
}

/// Estado compartido entre el hilo de audio, el hilo del grabador y la interfaz. Todo son contadores atómicos.
pub struct RecStatus {
    state: AtomicU8,
    /// Fotogramas por canal ya escritos (incluye el silencio de relleno).
    pub frames: AtomicU64,
    /// Fotogramas que no cupieron en el búfer (el disco iba demasiado lento) y se rellenaron con silencio.
    pub lost_frames: AtomicU64,
    /// Fotogramas de silencio escritos mientras el dispositivo estaba caído.
    pub gap_frames: AtomicU64,
    /// Canales cuyo archivo falló (el resto sigue grabando).
    pub dead_channels: AtomicU32,
    pub channels: AtomicU32,
    pub rate: AtomicU32,
    pub bytes: AtomicU64,
    /// Veces que el dispositivo se ha caído y se ha recuperado.
    pub reconnects: AtomicU32,
    /// Avisos del dispositivo que no obligan a reabrir la entrada (por ejemplo, un xrun).
    pub soft_errors: AtomicU32,
    stream_error: AtomicBool,
    peaks: Vec<AtomicU32>,
    text: Mutex<Texts>,
}

#[derive(Default)]
struct Texts {
    message: String,
    device: String,
    dir: PathBuf,
}

impl RecStatus {
    pub fn new() -> Arc<RecStatus> {
        Arc::new(RecStatus {
            state: AtomicU8::new(0),
            frames: AtomicU64::new(0),
            lost_frames: AtomicU64::new(0),
            gap_frames: AtomicU64::new(0),
            dead_channels: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            rate: AtomicU32::new(0),
            bytes: AtomicU64::new(0),
            reconnects: AtomicU32::new(0),
            soft_errors: AtomicU32::new(0),
            stream_error: AtomicBool::new(false),
            peaks: (0..MAX_CHANNELS).map(|_| AtomicU32::new(0)).collect(),
            text: Mutex::new(Texts::default()),
        })
    }

    pub fn state(&self) -> State {
        State::from_u8(self.state.load(Relaxed))
    }

    fn set_state(&self, s: State) {
        self.state.store(s as u8, Relaxed);
    }

    /// Último aviso o error, para enseñarlo (vacío si todo va bien).
    pub fn message(&self) -> String {
        self.text.lock().map(|t| t.message.clone()).unwrap_or_default()
    }

    fn set_message(&self, m: impl Into<String>) {
        if let Ok(mut t) = self.text.lock() {
            t.message = m.into();
        }
    }

    pub fn device(&self) -> String {
        self.text.lock().map(|t| t.device.clone()).unwrap_or_default()
    }

    /// Carpeta donde se está grabando (vacía hasta que se crea).
    pub fn dir(&self) -> PathBuf {
        self.text.lock().map(|t| t.dir.clone()).unwrap_or_default()
    }

    /// Segundos grabados.
    pub fn seconds(&self) -> f64 {
        let r = self.rate.load(Relaxed);
        if r == 0 {
            0.0
        } else {
            self.frames.load(Relaxed) as f64 / r as f64
        }
    }

    /// Pico (0..1) del canal desde la última vez que se preguntó. Para los medidores.
    pub fn take_peak(&self, ch: usize) -> f32 {
        self.peaks.get(ch).map(|p| f32::from_bits(p.swap(0, Relaxed))).unwrap_or(0.0)
    }

    /// ¿Hay un problema que el usuario deba ver? (pérdidas, canales caídos, dispositivo caído).
    pub fn has_problem(&self) -> bool {
        self.lost_frames.load(Relaxed) > 0
            || self.gap_frames.load(Relaxed) > 0
            || self.dead_channels.load(Relaxed) > 0
            || matches!(self.state(), State::Reconnecting | State::Failed)
    }
}

// ------------------------------------------------------------------ búfer entre el hilo de audio y el de disco

/// Lado del hilo de audio. `push` no reserva memoria, no espera y no puede fallar.
pub struct CaptureTx {
    prod: rtrb::Producer<f32>,
    nch: usize,
    status: Arc<RecStatus>,
    /// Fotogramas perdidos que aún hay que rellenar con ceros antes del siguiente bloque bueno.
    pending_gap: usize,
}

pub struct CaptureRx {
    cons: rtrb::Consumer<f32>,
    nch: usize,
}

/// Búfer de `secs` segundos para `nch` canales. La capacidad es múltiplo de `nch` para que los fotogramas nunca se partan.
pub fn capture_ring(nch: usize, rate: u32, secs: f32, status: Arc<RecStatus>) -> (CaptureTx, CaptureRx) {
    let nch = nch.clamp(1, MAX_CHANNELS);
    let frames = ((rate as f32 * secs) as usize).max(1);
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(frames * nch);
    (CaptureTx { prod, nch, status, pending_gap: 0 }, CaptureRx { cons, nch })
}

impl CaptureTx {
    /// Copia un bloque entrelazado al búfer. Si no cabe, se pierde el bloque entero, se anota, y el hueco se
    /// rellena con silencio en cuanto haya sitio (así todas las pistas siguen alineadas).
    pub fn push(&mut self, data: &[f32]) {
        let nch = self.nch;
        let data = &data[..data.len() / nch * nch];
        if data.is_empty() {
            return;
        }
        let mut pk = [0f32; MAX_CHANNELS];
        for frame in data.chunks_exact(nch) {
            for (c, &s) in frame.iter().enumerate() {
                let a = s.abs();
                if a > pk[c] {
                    pk[c] = a;
                }
            }
        }
        for c in 0..nch {
            if pk[c] > 0.0 {
                self.status.peaks[c].fetch_max(pk[c].to_bits(), Relaxed);
            }
        }
        let frames = data.len() / nch;
        if self.pending_gap > 0 {
            self.fill_gap();
        }
        if self.pending_gap > 0 {
            self.lose(frames);
            return;
        }
        match self.prod.write_chunk_uninit(data.len()) {
            Ok(chunk) => {
                chunk.fill_from_iter(data.iter().copied());
            }
            Err(_) => self.lose(frames),
        }
    }

    fn lose(&mut self, frames: usize) {
        self.pending_gap += frames;
        self.status.lost_frames.fetch_add(frames as u64, Relaxed);
    }

    fn fill_gap(&mut self) {
        let nch = self.nch;
        while self.pending_gap > 0 {
            let frames = self.pending_gap.min(4096 / nch).max(1);
            let n = frames * nch;
            match self.prod.write_chunk_uninit(n) {
                Ok(chunk) => {
                    chunk.fill_from_iter(std::iter::repeat_n(0.0f32, n));
                    self.pending_gap -= frames;
                }
                Err(_) => break,
            }
        }
    }

    pub fn channels(&self) -> usize {
        self.nch
    }
}

// ------------------------------------------------------------------ archivos WAV

/// Cualquier cosa donde se pueda escribir un WAV (un archivo; en las pruebas, memoria o algo que falla).
pub trait SinkIo: Write + Seek + Send {}
impl<T: Write + Seek + Send> SinkIo for T {}

/// Un WAV mono de 24 bits por canal. Un canal que falla se da de baja y los demás siguen.
pub struct WavSet {
    writers: Vec<Option<hound::WavWriter<Box<dyn SinkIo>>>>,
    errors: Vec<Option<String>>,
    frames: u64,
    max_frames: u64,
}

fn spec(rate: u32) -> hound::WavSpec {
    hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: BITS, sample_format: hound::SampleFormat::Int }
}

fn to_i24(s: f32) -> i32 {
    (s.clamp(-1.0, 1.0) * I24_MAX).round() as i32
}

impl WavSet {
    /// Crea los archivos `paths[i]`. Si uno no se puede crear, ese canal queda dado de baja y los demás siguen.
    pub fn create_files(paths: &[PathBuf], rate: u32) -> Result<WavSet> {
        let mut sinks: Vec<Result<Box<dyn SinkIo>>> = Vec::new();
        for p in paths {
            sinks.push(
                std::fs::File::create(p)
                    .map(|f| Box::new(BufWriter::with_capacity(256 * 1024, f)) as Box<dyn SinkIo>)
                    .map_err(|e| anyhow!("{}: {e}", p.display())),
            );
        }
        WavSet::from_sinks(sinks, rate)
    }

    pub fn from_sinks(sinks: Vec<Result<Box<dyn SinkIo>>>, rate: u32) -> Result<WavSet> {
        let mut writers = Vec::new();
        let mut errors = Vec::new();
        for s in sinks {
            match s.and_then(|s| hound::WavWriter::new(s, spec(rate)).map_err(|e| anyhow!("{e}"))) {
                Ok(w) => {
                    writers.push(Some(w));
                    errors.push(None);
                }
                Err(e) => {
                    writers.push(None);
                    errors.push(Some(format!("{e:#}")));
                }
            }
        }
        let set = WavSet { writers, errors, frames: 0, max_frames: MAX_FILE_FRAMES };
        if set.alive() == 0 {
            bail!("No se pudo crear ningún archivo de audio: {}", set.errors.iter().flatten().next().cloned().unwrap_or_default());
        }
        Ok(set)
    }

    pub fn alive(&self) -> usize {
        self.writers.iter().filter(|w| w.is_some()).count()
    }

    pub fn dead(&self) -> usize {
        self.writers.len() - self.alive()
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn first_error(&self) -> Option<String> {
        self.errors.iter().flatten().next().cloned()
    }

    fn kill(&mut self, i: usize, why: String) {
        if let Some(w) = self.writers[i].take() {
            // Se intenta dejar el archivo cerrado y legible; si también falla, no pasa nada.
            let _ = w.finalize();
        }
        if self.errors[i].is_none() {
            self.errors[i] = Some(why);
        }
    }

    /// Escribe un bloque entrelazado de `nch` canales (los canales de más se ignoran).
    pub fn write_frames(&mut self, data: &[f32], nch: usize) {
        let n = data.len() / nch.max(1);
        if n == 0 {
            return;
        }
        if self.frames + n as u64 > self.max_frames {
            for i in 0..self.writers.len() {
                self.kill(i, "se alcanzó el tamaño máximo de un archivo WAV (4 GB)".into());
            }
            return;
        }
        for c in 0..self.writers.len().min(nch) {
            let Some(w) = self.writers[c].as_mut() else { continue };
            let mut err = None;
            for f in 0..n {
                if let Err(e) = w.write_sample(to_i24(data[f * nch + c])) {
                    err = Some(format!("canal {}: {e}", c + 1));
                    break;
                }
            }
            if let Some(e) = err {
                self.kill(c, e);
            }
        }
        self.frames += n as u64;
    }

    /// Escribe `frames` fotogramas de silencio en todos los canales vivos.
    pub fn write_silence(&mut self, frames: u64) {
        if frames == 0 {
            return;
        }
        if self.frames + frames > self.max_frames {
            for i in 0..self.writers.len() {
                self.kill(i, "se alcanzó el tamaño máximo de un archivo WAV (4 GB)".into());
            }
            return;
        }
        for c in 0..self.writers.len() {
            let Some(w) = self.writers[c].as_mut() else { continue };
            let mut err = None;
            for _ in 0..frames {
                if let Err(e) = w.write_sample(0i32) {
                    err = Some(format!("canal {}: {e}", c + 1));
                    break;
                }
            }
            if let Some(e) = err {
                self.kill(c, e);
            }
        }
        self.frames += frames;
    }

    /// Actualiza la cabecera de cada archivo y vuelca a disco. Deja los archivos legibles aunque el programa muera.
    pub fn flush(&mut self) {
        for c in 0..self.writers.len() {
            let Some(w) = self.writers[c].as_mut() else { continue };
            if let Err(e) = w.flush() {
                self.kill(c, format!("canal {}: {e}", c + 1));
            }
        }
    }

    /// Cierra los archivos. Devuelve cuántos quedaron bien.
    pub fn finish(mut self) -> usize {
        let mut ok = 0;
        for w in self.writers.drain(..).flatten() {
            if w.finalize().is_ok() {
                ok += 1;
            }
        }
        ok
    }

    #[cfg(test)]
    fn set_max_frames(&mut self, m: u64) {
        self.max_frames = m;
    }
}

// ------------------------------------------------------------------ carpetas y nombres

/// Convierte un nombre cualquiera en uno válido como carpeta en Windows, macOS y Linux.
pub fn sanitize_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    s = s.trim_matches(|c: char| c == ' ' || c == '.').to_string();
    if s.chars().count() > 80 {
        s = s.chars().take(80).collect::<String>().trim_end().to_string();
    }
    let upper = s.to_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    let reserved = matches!(stem, "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if s.is_empty() {
        "Directo".to_string()
    } else if reserved {
        format!("_{s}")
    } else {
        s
    }
}

/// Crea `root/nombre` (o `root/nombre (2)`… si ya existe: nunca pisa una grabación anterior).
pub fn create_session_dir(root: &Path, name: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(root).with_context(|| format!("No se pudo crear {}", root.display()))?;
    let base = sanitize_name(name);
    for n in 1..1000 {
        let dir = if n == 1 { root.join(&base) } else { root.join(format!("{base} ({n})")) };
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(anyhow!("No se pudo crear la carpeta {}: {e}", dir.display())),
        }
    }
    bail!("Demasiadas grabaciones con el mismo nombre en {}", root.display())
}

pub fn channel_file_names(nch: usize) -> Vec<String> {
    let w = if nch >= 100 { 3 } else { 2 };
    (1..=nch).map(|i| format!("Canal {i:0w$}.wav")).collect()
}

fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, (rem / 3600) as u32, ((rem % 3600) / 60) as u32, (rem % 60) as u32)
}

fn utc_now_text() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

fn fmt_hms(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    format!("{}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
}

// ------------------------------------------------------------------ la sesión de grabación

/// Un flujo de entrada abierto. `guard` mantiene vivo el flujo; al soltarlo se para.
pub struct Opened {
    pub guard: Box<dyn Any>,
    pub channels: u16,
    pub rate: u32,
    pub device: String,
    pub rx: CaptureRx,
}

/// Abre (o reabre) la entrada. Con `Some(n)` tiene que dar exactamente `n` canales.
pub type Opener<'a> = dyn FnMut(&Arc<RecStatus>, Option<u16>) -> Result<Opened> + 'a;
/// Crea los archivos de la sesión: carpeta, número de canales y frecuencia.
pub type MakeFiles<'a> = dyn FnMut(&Path, usize, u32) -> Result<WavSet> + 'a;

pub struct SessionCfg {
    /// Carpeta que contendrá la de la grabación.
    pub root: PathBuf,
    /// Nombre de la carpeta de la grabación (la setlist).
    pub title: String,
    /// Cada cuánto se reintenta abrir un dispositivo caído.
    pub retry: Duration,
    /// Cada cuánto se actualizan las cabeceras de los WAV.
    pub flush_every: Duration,
}

/// Vuelca lo que haya en el búfer a los archivos. Devuelve los fotogramas escritos.
fn drain(rx: &mut CaptureRx, set: &mut WavSet, scratch: &mut Vec<f32>, max_frames: usize) -> usize {
    let nch = rx.nch;
    let n = (rx.cons.slots() / nch).min(max_frames) * nch;
    if n == 0 {
        return 0;
    }
    let Ok(chunk) = rx.cons.read_chunk(n) else { return 0 };
    scratch.clear();
    let (a, b) = chunk.as_slices();
    scratch.extend_from_slice(a);
    scratch.extend_from_slice(b);
    chunk.commit_all();
    set.write_frames(scratch, nch);
    n / nch
}

fn publish(status: &RecStatus, set: &WavSet) {
    status.frames.store(set.frames(), Relaxed);
    status.dead_channels.store(set.dead() as u32, Relaxed);
    status.bytes.store(set.frames() * 3 * set.alive() as u64, Relaxed);
}

fn write_info(dir: &Path, title: &str, device: &str, nch: usize, rate: u32, summary: Option<&str>) {
    let mut t = format!(
        "StageDeck · grabación multipista\r\n\r\nDirecto: {title}\r\nInicio: {}\r\nDispositivo: {device}\r\nCanales: {nch}\r\nFormato: WAV mono 24 bits a {rate} Hz, un archivo por canal.\r\nTodos los archivos empiezan en el mismo instante y duran lo mismo.\r\n",
        utc_now_text()
    );
    if let Some(s) = summary {
        t.push_str("\r\n");
        t.push_str(s);
    }
    let _ = std::fs::write(dir.join("LEEME.txt"), t);
}

/// Toda la grabación, en el hilo del grabador. No devuelve error: lo que falle queda en `status`.
pub fn run_session(cfg: &SessionCfg, status: &Arc<RecStatus>, stop: &AtomicBool, open: &mut Opener, make_files: &mut MakeFiles) {
    status.set_state(State::Starting);
    let cur = match open(status, None) {
        Ok(o) => o,
        Err(e) => {
            status.set_message(format!("No se pudo abrir la entrada de audio: {e:#}"));
            status.set_state(State::Failed);
            return;
        }
    };
    let nch = cur.channels as usize;
    let rate = cur.rate;
    status.channels.store(nch as u32, Relaxed);
    status.rate.store(rate, Relaxed);
    if let Ok(mut t) = status.text.lock() {
        t.device = cur.device.clone();
    }
    if nch == 0 || nch > MAX_CHANNELS {
        status.set_message(format!("El dispositivo ofrece {nch} canales de entrada; se admiten de 1 a {MAX_CHANNELS}."));
        status.set_state(State::Failed);
        return;
    }
    let dir = match create_session_dir(&cfg.root, &cfg.title) {
        Ok(d) => d,
        Err(e) => {
            status.set_message(format!("{e:#}"));
            status.set_state(State::Failed);
            return;
        }
    };
    if let Ok(mut t) = status.text.lock() {
        t.dir = dir.clone();
    }
    let mut set = match make_files(&dir, nch, rate) {
        Ok(s) => s,
        Err(e) => {
            status.set_message(format!("{e:#}"));
            status.set_state(State::Failed);
            return;
        }
    };
    write_info(&dir, &cfg.title, &cur.device, nch, rate, None);
    status.set_state(State::Recording);
    if let Some(e) = set.first_error() {
        status.set_message(format!("Algún canal no se puede grabar: {e}"));
    }

    let mut guard: Option<Box<dyn Any>> = Some(cur.guard);
    let mut rx = cur.rx;
    let mut scratch: Vec<f32> = Vec::with_capacity(nch * rate as usize);
    let mut last_flush = Instant::now();
    let mut failed = false;
    let one_sec = rate as usize;

    'main: loop {
        let stopping = stop.load(Relaxed);
        let got = drain(&mut rx, &mut set, &mut scratch, one_sec);
        publish(status, &set);

        if stopping {
            break;
        }
        if set.alive() == 0 {
            status.set_message(format!("Se dejaron de poder escribir todos los archivos: {}", set.first_error().unwrap_or_default()));
            failed = true;
            break;
        }
        if status.stream_error.swap(false, Relaxed) {
            // El dispositivo se ha caído: se suelta, se recoge lo que quedaba y se reintenta.
            drop(guard.take());
            while drain(&mut rx, &mut set, &mut scratch, one_sec) > 0 {}
            publish(status, &set);
            status.set_state(State::Reconnecting);
            status.set_message("Se perdió la entrada de audio. Reintentando; el hueco se rellena con silencio.");
            let lost_at = Instant::now();
            let mut last_try = Instant::now();
            loop {
                if stop.load(Relaxed) {
                    break 'main;
                }
                if last_flush.elapsed() >= cfg.flush_every {
                    set.flush();
                    last_flush = Instant::now();
                    publish(status, &set);
                }
                if set.alive() == 0 {
                    status.set_message(format!("Se dejaron de poder escribir todos los archivos: {}", set.first_error().unwrap_or_default()));
                    failed = true;
                    break 'main;
                }
                if last_try.elapsed() < cfg.retry {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                last_try = Instant::now();
                match open(status, Some(nch as u16)) {
                    Ok(o) if o.channels as usize == nch && o.rate == rate => {
                        let gap = (lost_at.elapsed().as_secs_f64() * rate as f64) as u64;
                        set.write_silence(gap);
                        status.gap_frames.fetch_add(gap, Relaxed);
                        status.reconnects.fetch_add(1, Relaxed);
                        guard = Some(o.guard);
                        rx = o.rx;
                        status.stream_error.store(false, Relaxed);
                        status.set_state(State::Recording);
                        status.set_message(format!("La entrada se recuperó tras {:.1} s; ese tramo quedó en silencio.", gap as f64 / rate as f64));
                        publish(status, &set);
                        break;
                    }
                    Ok(o) => {
                        drop(o);
                        status.set_message(format!("El dispositivo volvió con otra configuración (esperaba {nch} canales a {rate} Hz). Reintentando."));
                    }
                    Err(e) => status.set_message(format!("Sin entrada de audio, reintentando: {e:#}")),
                }
            }
            continue;
        }
        if last_flush.elapsed() >= cfg.flush_every {
            set.flush();
            last_flush = Instant::now();
            publish(status, &set);
        }
        if got == 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // Cierre: se para la entrada primero (así no llegan más datos), se recoge lo que quedaba y se cierran los archivos.
    status.set_state(if failed { State::Failed } else { State::Stopping });
    drop(guard.take());
    while drain(&mut rx, &mut set, &mut scratch, one_sec) > 0 {}
    publish(status, &set);
    let frames = set.frames();
    let lost = status.lost_frames.load(Relaxed);
    let gap = status.gap_frames.load(Relaxed);
    let dead = set.dead();
    let first_err = set.first_error();
    let ok = set.finish();
    let mut summary = format!("Duración: {}\r\nCanales grabados correctamente: {ok} de {nch}\r\n", fmt_hms(frames as f64 / rate as f64));
    if lost > 0 {
        summary.push_str(&format!("AVISO: {:.2} s perdidos por un disco lento (rellenados con silencio).\r\n", lost as f64 / rate as f64));
    }
    if gap > 0 {
        summary.push_str(&format!("AVISO: {:.1} s sin entrada de audio (rellenados con silencio).\r\n", gap as f64 / rate as f64));
    }
    if dead > 0 {
        summary.push_str(&format!("AVISO: {dead} canales fallaron: {}\r\n", first_err.clone().unwrap_or_default()));
    }
    write_info(&dir, &cfg.title, &status.device(), nch, rate, Some(&summary));
    if !failed {
        if dead > 0 {
            status.set_message(format!("{dead} canales fallaron: {}", first_err.unwrap_or_default()));
        } else if lost == 0 && gap == 0 && status.message().is_empty() {
            // todo bien: sin mensaje
        }
        status.set_state(State::Stopped);
    }
}

// ------------------------------------------------------------------ el grabador (lo que usa la app)

#[derive(Clone, Debug)]
pub struct RecorderOptions {
    pub host: Option<String>,
    /// Parte del nombre del dispositivo de entrada (en la XR18, el mismo que la salida). `None` = el del sistema.
    pub device: Option<String>,
    pub rate: u32,
    /// Carpeta que contendrá la de esta grabación.
    pub root: PathBuf,
    /// Nombre de la grabación (la setlist).
    pub title: String,
}

pub struct Recorder {
    pub status: Arc<RecStatus>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Recorder {
    /// Empieza a grabar. Vuelve enseguida: abrir el dispositivo y crear los archivos ocurre en otro hilo, así que
    /// ni un dispositivo lento ni un disco lento pueden frenar a quien llama. Si algo falla, queda en `status`.
    pub fn start(opts: RecorderOptions) -> Result<Recorder> {
        let status = RecStatus::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (status.clone(), stop.clone());
        let handle = std::thread::Builder::new()
            .name("stagedeck-grabador".into())
            .spawn(move || {
                let cfg = SessionCfg {
                    root: opts.root.clone(),
                    title: opts.title.clone(),
                    retry: Duration::from_secs(2),
                    flush_every: Duration::from_secs(2),
                };
                let o = opts.clone();
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let mut open = |s: &Arc<RecStatus>, want: Option<u16>| open_input(&o, s, want);
                    let mut make = |dir: &Path, nch: usize, rate: u32| {
                        let paths: Vec<PathBuf> = channel_file_names(nch).iter().map(|n| dir.join(n)).collect();
                        WavSet::create_files(&paths, rate)
                    };
                    run_session(&cfg, &st, &sp, &mut open, &mut make);
                }));
                if result.is_err() {
                    st.set_message("Error interno del grabador; lo grabado hasta ahora se conserva.");
                    st.set_state(State::Failed);
                }
            })
            .map_err(|e| anyhow!("No se pudo arrancar el hilo del grabador: {e}"))?;
        Ok(Recorder { status, stop, handle: Some(handle) })
    }

    /// Pide parar. No espera: el cierre de los archivos ocurre en el hilo del grabador.
    pub fn request_stop(&self) {
        self.stop.store(true, Relaxed);
    }

    /// ¿Ha terminado el hilo del grabador (archivos ya cerrados)?
    pub fn is_finished(&self) -> bool {
        self.handle.as_ref().map(|h| h.is_finished()).unwrap_or(true)
    }

    /// Para y espera como mucho `max`. Devuelve si terminó a tiempo. Nunca se queda colgado.
    pub fn stop_and_wait(&mut self, max: Duration) -> bool {
        self.request_stop();
        let t = Instant::now();
        while !self.is_finished() && t.elapsed() < max {
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.is_finished() {
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            true
        } else {
            false
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.request_stop();
        if self.is_finished() {
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
        // Si no termina a tiempo, el hilo sigue en segundo plano hasta cerrar los archivos: no se espera.
    }
}

// ------------------------------------------------------------------ entrada de audio (cpal)

/// Textos con los que buscar la entrada que corresponde a una salida. En Windows la salida se llama
/// «OUT 1-4 (2- BEHRINGER UMC 204HD 192k)» y la entrada «IN 1-2 (2- BEHRINGER UMC 204HD 192k)»: lo que
/// tienen en común es lo de dentro del paréntesis. En macOS el nombre es el mismo.
pub fn input_name_candidates(wanted: &str) -> Vec<String> {
    let w = wanted.trim();
    let mut v = vec![w.to_string()];
    if let (Some(a), Some(b)) = (w.find('('), w.rfind(')')) {
        if a < b {
            let inner = w[a + 1..b].trim();
            if !inner.is_empty() && inner != w {
                v.push(inner.to_string());
            }
        }
    }
    v.retain(|x| !x.is_empty());
    v
}

/// Nombres de las entradas de audio del sistema (para elegirlas en los ajustes).
pub fn input_names(host: Option<&str>) -> Vec<String> {
    let Ok(host) = devices::pick_host(host) else { return vec![] };
    let Ok(devs) = host.input_devices() else { return vec![] };
    let mut v: Vec<String> = devs.filter_map(|d| d.description().ok().map(|x| x.name().to_string())).collect();
    v.sort();
    v.dedup();
    v
}

fn pick_input(host: &cpal::Host, wanted: Option<&str>) -> Result<cpal::Device> {
    match wanted {
        None => host.default_input_device().ok_or_else(|| anyhow!("No hay dispositivo de entrada por defecto")),
        Some(w) => {
            let devs: Vec<cpal::Device> = host.input_devices().map_err(|e| anyhow!("No se pudieron listar las entradas: {e}"))?.collect();
            let named: Vec<(String, cpal::Device)> =
                devs.into_iter().map(|d| (d.description().map(|x| x.name().to_string()).unwrap_or_default(), d)).collect();
            for cand in input_name_candidates(w) {
                let lc = cand.to_lowercase();
                if let Some(i) = named.iter().position(|(n, _)| n.to_lowercase().contains(&lc)) {
                    return Ok(named.into_iter().nth(i).map(|(_, d)| d).expect("índice válido"));
                }
            }
            let names: Vec<&str> = named.iter().map(|(n, _)| n.as_str()).collect();
            bail!("No hay ninguna entrada de audio que corresponda a «{w}». Entradas disponibles: {names:?}. Elige la entrada en Ajustes de audio.")
        }
    }
}

fn format_rank(f: SampleFormat) -> u8 {
    match f {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I16 => 2,
        _ => 9,
    }
}

/// Canales de entrada que ofrece el dispositivo a esa frecuencia (para diagnóstico).
pub fn input_channels(host: Option<&str>, device: Option<&str>, rate: u32) -> Result<u16> {
    let host = devices::pick_host(host)?;
    let dev = pick_input(&host, device)?;
    let cfgs = dev.supported_input_configs().map_err(|e| anyhow!("No se pudieron leer las configuraciones de entrada: {e}"))?;
    cfgs.filter(|c| c.min_sample_rate() <= rate && rate <= c.max_sample_rate())
        .map(|c| c.channels())
        .max()
        .ok_or_else(|| anyhow!("La entrada no admite {rate} Hz"))
}

/// ¿Este error del dispositivo obliga a reabrir la entrada? Un xrun, un cambio de ruta o un aviso de
/// prioridad no: el flujo sigue vivo y reabrirlo solo dejaría un hueco.
fn is_fatal(kind: cpal::ErrorKind) -> bool {
    !matches!(kind, cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied)
}

fn build_in<T>(device: &cpal::Device, cfg: StreamConfig, mut tx: CaptureTx, status: Arc<RecStatus>) -> Result<cpal::Stream>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let mut scratch: Vec<f32> = Vec::with_capacity(1 << 18);
    let st_err = status.clone();
    let st_cb = status;
    device
        .build_input_stream::<T, _, _>(
            cfg,
            move |data: &[T], _| {
                // Un pánico aquí no puede tumbar el hilo de audio: se marca el flujo como caído y ya.
                let r = catch_unwind(AssertUnwindSafe(|| {
                    scratch.clear();
                    scratch.extend(data.iter().map(|&s| f32::from_sample_(s)));
                    tx.push(&scratch);
                }));
                if r.is_err() {
                    st_cb.stream_error.store(true, Relaxed);
                }
            },
            move |e: cpal::Error| {
                if is_fatal(e.kind()) {
                    st_err.stream_error.store(true, Relaxed);
                } else {
                    st_err.soft_errors.fetch_add(1, Relaxed);
                }
                eprintln!("\n[grabador] aviso del dispositivo de entrada: {e}");
            },
            None,
        )
        .map_err(|e| anyhow!("No se pudo abrir el flujo de entrada: {e}"))
}

/// Abre la entrada del dispositivo con todos sus canales (o exactamente `want`).
pub fn open_input(o: &RecorderOptions, status: &Arc<RecStatus>, want: Option<u16>) -> Result<Opened> {
    let host = devices::pick_host(o.host.as_deref())?;
    let device = pick_input(&host, o.device.as_deref())?;
    let dev_name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "?".into());
    let configs: Vec<_> = device
        .supported_input_configs()
        .map_err(|e| anyhow!("No se pudieron leer las configuraciones de entrada de «{dev_name}»: {e}"))?
        .collect();
    let mut cands: Vec<_> = configs
        .iter()
        .filter(|c| c.min_sample_rate() <= o.rate && o.rate <= c.max_sample_rate())
        .filter(|c| format_rank(c.sample_format()) != 9)
        .filter(|c| match want {
            Some(n) => c.channels() == n,
            None => c.channels() as usize <= MAX_CHANNELS,
        })
        .collect();
    // Más canales primero; a igualdad, el mejor formato.
    cands.sort_by_key(|c| (std::cmp::Reverse(c.channels()), format_rank(c.sample_format())));
    let Some(chosen) = cands.first().copied() else {
        bail!("«{dev_name}» no ofrece entrada de audio a {} Hz{}", o.rate, want.map(|n| format!(" con {n} canales")).unwrap_or_default());
    };
    let buffer_size = match chosen.buffer_size() {
        SupportedBufferSize::Range { .. } | SupportedBufferSize::Unknown => BufferSize::Default,
    };
    let cfg = StreamConfig { channels: chosen.channels(), sample_rate: o.rate, buffer_size };
    let nch = cfg.channels as usize;
    let (tx, rx) = capture_ring(nch, o.rate, 20.0, status.clone());
    let st = status.clone();
    let stream = match chosen.sample_format() {
        SampleFormat::F32 => build_in::<f32>(&device, cfg, tx, st),
        SampleFormat::I32 => build_in::<i32>(&device, cfg, tx, st),
        SampleFormat::I16 => build_in::<i16>(&device, cfg, tx, st),
        _ => unreachable!(),
    }
    .with_context(|| format!("Dispositivo «{dev_name}»"))?;
    stream.play().map_err(|e| anyhow!("No se pudo arrancar la entrada: {e}"))?;
    Ok(Opened { guard: Box::new(stream), channels: nch as u16, rate: o.rate, device: dev_name, rx })
}

// ------------------------------------------------------------------ pruebas

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicUsize;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sd-rec-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn read_wav(p: &Path) -> (hound::WavSpec, Vec<i32>) {
        let mut r = hound::WavReader::open(p).unwrap();
        let spec = r.spec();
        (spec, r.samples::<i32>().map(|s| s.unwrap()).collect())
    }

    /// Valor de prueba: depende del fotograma y del canal, así se detecta cualquier desalineación.
    fn val(frame: usize, ch: usize) -> f32 {
        (((frame % 20_000) as f32) / 20_000.0 - 0.5) * 0.8 + ch as f32 * 0.01
    }

    fn block(from: usize, n: usize, nch: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(n * nch);
        for f in from..from + n {
            for c in 0..nch {
                v.push(val(f, c));
            }
        }
        v
    }

    fn cfg(root: &Path, title: &str) -> SessionCfg {
        SessionCfg { root: root.to_path_buf(), title: title.into(), retry: Duration::from_millis(60), flush_every: Duration::from_millis(100) }
    }

    fn files_maker() -> impl FnMut(&Path, usize, u32) -> Result<WavSet> {
        |dir: &Path, nch: usize, rate: u32| {
            let paths: Vec<PathBuf> = channel_file_names(nch).iter().map(|n| dir.join(n)).collect();
            WavSet::create_files(&paths, rate)
        }
    }

    /// Abre una «tarjeta» falsa: un hilo que hace de función de audio empujando bloques de `blk` fotogramas.
    /// `total` fotogramas y `pace` entre bloques. Si `die_after` es Some(n), tras n bloques marca el flujo como caído.
    struct Fake {
        nch: usize,
        rate: u32,
        blk: usize,
        total: usize,
        pace: Duration,
        ring_secs: f32,
    }

    fn fake_stream(f: &Fake, status: &Arc<RecStatus>, die_after: Option<usize>, start_frame: usize) -> Opened {
        let (mut tx, rx) = capture_ring(f.nch, f.rate, f.ring_secs, status.clone());
        let (nch, blk, total, pace) = (f.nch, f.blk, f.total, f.pace);
        let alive = Arc::new(AtomicBool::new(true));
        let a2 = alive.clone();
        let st = status.clone();
        let h = std::thread::spawn(move || {
            let mut pos = start_frame;
            let mut n = 0;
            while pos < total && a2.load(Relaxed) {
                if let Some(d) = die_after {
                    if n >= d {
                        st.stream_error.store(true, Relaxed);
                        return;
                    }
                }
                let b = blk.min(total - pos);
                tx.push(&block(pos, b, nch));
                pos += b;
                n += 1;
                if !pace.is_zero() {
                    std::thread::sleep(pace);
                }
            }
        });
        struct G(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);
        impl Drop for G {
            fn drop(&mut self) {
                self.0.store(false, Relaxed);
                if let Some(h) = self.1.take() {
                    let _ = h.join();
                }
            }
        }
        Opened { guard: Box::new(G(alive, Some(h))), channels: f.nch as u16, rate: f.rate, device: "Dispositivo falso".into(), rx }
    }

    fn run_to_end(c: &SessionCfg, status: &Arc<RecStatus>, stop: &Arc<AtomicBool>, open: &mut Opener, make: &mut MakeFiles, wait_for: impl Fn() -> bool + Send + 'static) {
        let stop2 = stop.clone();
        let waiter = std::thread::spawn(move || {
            let t = Instant::now();
            while !wait_for() && t.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let ok = wait_for();
            stop2.store(true, Relaxed);
            assert!(ok, "la condición de la prueba no se cumplió en 30 s");
        });
        run_session(c, status, stop, open, make);
        waiter.join().expect("la prueba no llegó a su condición");
    }

    // ---- nombres y carpetas

    #[test]
    fn nombres_de_carpeta_validos_en_todos_los_sistemas() {
        assert_eq!(sanitize_name("Concierto 17/12: ¿Sala Apolo?"), "Concierto 17_12_ ¿Sala Apolo_");
        assert_eq!(sanitize_name("  ..Directo..  "), "Directo");
        assert_eq!(sanitize_name(""), "Directo");
        assert_eq!(sanitize_name("   "), "Directo");
        assert_eq!(sanitize_name("CON"), "_CON");
        assert_eq!(sanitize_name("com1"), "_com1");
        assert_eq!(sanitize_name("Lpt9.txt"), "_Lpt9.txt");
        assert_eq!(sanitize_name("COMET"), "COMET");
        assert_eq!(sanitize_name("a\u{0}b\nc"), "a_b_c");
        assert_eq!(sanitize_name("Ñandú ★ 日本").as_str(), "Ñandú ★ 日本");
        let largo = "x".repeat(300);
        assert_eq!(sanitize_name(&largo).chars().count(), 80);
    }

    #[test]
    fn la_carpeta_lleva_el_nombre_de_la_setlist_y_nunca_pisa_otra() {
        let root = tmp("carpetas");
        let a = create_session_dir(&root, "Gira Navidad").unwrap();
        let b = create_session_dir(&root, "Gira Navidad").unwrap();
        let c = create_session_dir(&root, "Gira Navidad").unwrap();
        assert_eq!(a.file_name().unwrap(), "Gira Navidad");
        assert_eq!(b.file_name().unwrap(), "Gira Navidad (2)");
        assert_eq!(c.file_name().unwrap(), "Gira Navidad (3)");
        // El destino puede no existir todavía: se crea.
        let d = create_session_dir(&root.join("a").join("b"), "X").unwrap();
        assert!(d.is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nombres_de_los_archivos_por_canal() {
        let n = channel_file_names(18);
        assert_eq!(n.len(), 18);
        assert_eq!(n[0], "Canal 01.wav");
        assert_eq!(n[17], "Canal 18.wav");
        assert_eq!(channel_file_names(120)[0], "Canal 001.wav");
    }

    #[test]
    fn la_entrada_se_busca_por_la_parte_comun_del_nombre() {
        assert_eq!(input_name_candidates("X18/XR18"), vec!["X18/XR18"]);
        assert_eq!(
            input_name_candidates("OUT 1-4 (2- BEHRINGER UMC 204HD 192k)"),
            vec!["OUT 1-4 (2- BEHRINGER UMC 204HD 192k)", "2- BEHRINGER UMC 204HD 192k"]
        );
        assert_eq!(input_name_candidates("  Line (X-AIR USB) "), vec!["Line (X-AIR USB)", "X-AIR USB"]);
        assert_eq!(input_name_candidates("()"), vec!["()"]);
        assert_eq!(input_name_candidates(") ("), vec![") ("]);
        assert!(input_name_candidates("").is_empty());
    }

    #[test]
    fn solo_los_errores_graves_obligan_a_reabrir_la_entrada() {
        use cpal::ErrorKind as K;
        for k in [K::DeviceNotAvailable, K::StreamInvalidated, K::HostUnavailable, K::BackendError, K::Other, K::PermissionDenied] {
            assert!(is_fatal(k), "{k:?}");
        }
        for k in [K::Xrun, K::DeviceChanged, K::RealtimeDenied] {
            assert!(!is_fatal(k), "{k:?}");
        }
    }

    #[test]
    fn fecha_utc_conocida() {
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(civil(1_700_000_000), (2023, 11, 14, 22, 13, 20));
        assert_eq!(fmt_hms(3_725.4), "1:02:05");
    }

    // ---- escritura de WAV

    #[test]
    fn cada_canal_va_a_su_archivo_con_el_valor_exacto() {
        let dir = tmp("wav");
        let paths: Vec<PathBuf> = (0..3).map(|i| dir.join(format!("c{i}.wav"))).collect();
        let mut set = WavSet::create_files(&paths, 48_000).unwrap();
        let data = block(0, 1000, 3);
        set.write_frames(&data, 3);
        assert_eq!(set.frames(), 1000);
        assert_eq!(set.finish(), 3);
        for (c, p) in paths.iter().enumerate() {
            let (spec, s) = read_wav(p);
            assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (1, 48_000, 24));
            assert_eq!(s.len(), 1000);
            for f in [0usize, 1, 500, 999] {
                assert_eq!(s[f], to_i24(val(f, c)), "canal {c} fotograma {f}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn los_valores_extremos_no_desbordan() {
        assert_eq!(to_i24(0.0), 0);
        assert_eq!(to_i24(1.0), 8_388_607);
        assert_eq!(to_i24(-1.0), -8_388_607);
        assert_eq!(to_i24(5.0), 8_388_607);
        assert_eq!(to_i24(-5.0), -8_388_607);
        assert_eq!(to_i24(f32::NAN), 0);
        assert_eq!(to_i24(f32::INFINITY), 8_388_607);
        assert_eq!(to_i24(f32::NEG_INFINITY), -8_388_607);
    }

    #[test]
    fn el_archivo_es_legible_mientras_se_graba_y_tras_un_cuelgue() {
        // Simula que el programa muere: se copia el archivo tras un `flush` sin cerrarlo.
        let dir = tmp("crash");
        let p = dir.join("c.wav");
        let mut set = WavSet::create_files(&[p.clone()], 48_000).unwrap();
        set.write_frames(&block(0, 4800, 1), 1);
        set.flush();
        let copia = dir.join("copia.wav");
        std::fs::copy(&p, &copia).unwrap();
        let (_, s) = read_wav(&copia);
        assert_eq!(s.len(), 4800, "tras flush el archivo ya tiene la cabecera con su longitud");
        assert_eq!(s[10], to_i24(val(10, 0)));
        drop(set);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un destino que falla tras cierto número de bytes (disco lleno).
    struct Flaky {
        inner: Cursor<Vec<u8>>,
        left: usize,
    }
    impl Write for Flaky {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.left < b.len() {
                return Err(std::io::Error::other("disco lleno"));
            }
            self.left -= b.len();
            self.inner.write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }
    impl Seek for Flaky {
        fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(p)
        }
    }

    #[test]
    fn un_archivo_que_falla_no_para_a_los_demas() {
        let ok1: Box<dyn SinkIo> = Box::new(Cursor::new(Vec::new()));
        let mal: Box<dyn SinkIo> = Box::new(Flaky { inner: Cursor::new(Vec::new()), left: 200 });
        let ok2: Box<dyn SinkIo> = Box::new(Cursor::new(Vec::new()));
        let mut set = WavSet::from_sinks(vec![Ok(ok1), Ok(mal), Ok(ok2)], 48_000).unwrap();
        // Dos bloques: el canal 2 se rompe en algún punto, los otros dos siguen.
        for i in 0..4 {
            set.write_frames(&block(i * 1000, 1000, 3), 3);
        }
        set.flush();
        assert_eq!(set.alive(), 2);
        assert_eq!(set.dead(), 1);
        assert!(set.first_error().unwrap().contains("canal 2"), "{:?}", set.first_error());
        assert_eq!(set.frames(), 4000);
        assert_eq!(set.finish(), 2);
    }

    #[test]
    fn si_no_se_puede_crear_un_archivo_los_otros_se_graban() {
        let dir = tmp("noarchivo");
        let buenos = [dir.join("a.wav"), dir.join("c.wav")];
        let malo = dir.join("no-existe").join("b.wav");
        let mut set = WavSet::create_files(&[buenos[0].clone(), malo, buenos[1].clone()], 48_000).unwrap();
        assert_eq!(set.alive(), 2);
        set.write_frames(&block(0, 100, 3), 3);
        assert_eq!(set.finish(), 2);
        assert_eq!(read_wav(&buenos[1]).1[5], to_i24(val(5, 2)), "el canal 3 sigue siendo el canal 3");
        // Si no se puede crear ninguno, es un error claro y no un pánico.
        let todo_mal = [dir.join("x").join("1.wav"), dir.join("x").join("2.wav")];
        assert!(WavSet::create_files(&todo_mal, 48_000).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn el_limite_de_4gb_corta_limpio_en_vez_de_corromper() {
        let a: Box<dyn SinkIo> = Box::new(Cursor::new(Vec::new()));
        let mut set = WavSet::from_sinks(vec![Ok(a)], 48_000).unwrap();
        set.set_max_frames(1500);
        set.write_frames(&block(0, 1000, 1), 1);
        assert_eq!(set.alive(), 1);
        set.write_frames(&block(1000, 1000, 1), 1);
        assert_eq!(set.alive(), 0);
        assert_eq!(set.frames(), 1000);
        assert!(set.first_error().unwrap().contains("4 GB"));
    }

    // ---- búfer entre el hilo de audio y el de disco

    #[test]
    fn el_bufer_conserva_el_orden_y_los_canales() {
        let st = RecStatus::new();
        let (mut tx, mut rx) = capture_ring(4, 1000, 1.0, st.clone());
        tx.push(&block(0, 100, 4));
        tx.push(&block(100, 50, 4));
        let dir = tmp("orden");
        let paths: Vec<PathBuf> = (0..4).map(|i| dir.join(format!("{i}.wav"))).collect();
        let mut set = WavSet::create_files(&paths, 1000).unwrap();
        let mut scratch = Vec::new();
        assert_eq!(drain(&mut rx, &mut set, &mut scratch, 10_000), 150);
        assert_eq!(drain(&mut rx, &mut set, &mut scratch, 10_000), 0);
        set.finish();
        for c in 0..4 {
            let (_, s) = read_wav(&paths[c]);
            assert_eq!(s.len(), 150);
            assert_eq!(s[149], to_i24(val(149, c)));
        }
        assert_eq!(st.lost_frames.load(Relaxed), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn un_bloque_que_no_cabe_se_rellena_con_silencio_y_todo_sigue_alineado() {
        // Búfer de 200 fotogramas, 2 canales. Se empuja de más sin vaciar: se pierde un tramo.
        let st = RecStatus::new();
        let (mut tx, mut rx) = capture_ring(2, 1000, 0.2, st.clone());
        let mut pos = 0;
        for _ in 0..3 {
            tx.push(&block(pos, 100, 2)); // 0..100 cabe, 100..200 cabe, 200..300 se pierde
            pos += 100;
        }
        assert_eq!(st.lost_frames.load(Relaxed), 100);
        // El disco se pone al día y llega más audio: antes de él debe ir el silencio del hueco.
        let dir = tmp("hueco");
        let paths: Vec<PathBuf> = (0..2).map(|i| dir.join(format!("{i}.wav"))).collect();
        let mut set = WavSet::create_files(&paths, 1000).unwrap();
        let mut scratch = Vec::new();
        assert_eq!(drain(&mut rx, &mut set, &mut scratch, 10_000), 200);
        tx.push(&block(300, 100, 2));
        assert_eq!(drain(&mut rx, &mut set, &mut scratch, 10_000), 200, "el silencio del hueco y el audio nuevo");
        tx.push(&block(400, 100, 2));
        while drain(&mut rx, &mut set, &mut scratch, 10_000) > 0 {}
        assert_eq!(set.frames(), 500, "100 de silencio + 400 de audio: nada se desplaza");
        set.finish();
        for c in 0..2 {
            let (_, s) = read_wav(&paths[c]);
            assert_eq!(s.len(), 500);
            for f in 0..200 {
                assert_eq!(s[f], to_i24(val(f, c)));
            }
            for f in 200..300 {
                assert_eq!(s[f], 0, "el hueco es silencio");
            }
            for f in 300..500 {
                assert_eq!(s[f], to_i24(val(f, c)), "lo que llega después queda en su sitio (fotograma {f})");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_nunca_entra_en_panico_con_datos_raros() {
        let st = RecStatus::new();
        let (mut tx, _rx) = capture_ring(3, 100, 0.1, st);
        tx.push(&[]);
        tx.push(&[0.1]); // menos de un fotograma
        tx.push(&[0.1, 0.2, 0.3, 0.4]); // un fotograma y sobra una muestra
        tx.push(&vec![f32::NAN; 3000]);
        tx.push(&vec![f32::INFINITY; 3000]);
        tx.push(&vec![0.5; 300_000]); // mucho más que el búfer
    }

    #[test]
    fn los_picos_para_los_medidores() {
        let st = RecStatus::new();
        let (mut tx, _rx) = capture_ring(2, 1000, 1.0, st.clone());
        tx.push(&[0.2, -0.9, -0.5, 0.1]);
        assert!((st.take_peak(0) - 0.5).abs() < 1e-6);
        assert!((st.take_peak(1) - 0.9).abs() < 1e-6);
        assert_eq!(st.take_peak(0), 0.0, "se reinicia al leerlo");
        assert_eq!(st.take_peak(99), 0.0);
    }

    // ---- sesiones completas con una tarjeta falsa

    #[test]
    fn grabacion_completa_18_canales_sin_perder_una_muestra() {
        let root = tmp("completa");
        let st = RecStatus::new();
        let stop = Arc::new(AtomicBool::new(false));
        let f = Fake { nch: 18, rate: 48_000, blk: 256, total: 48_000 * 3, pace: Duration::ZERO, ring_secs: 20.0 };
        let st2 = st.clone();
        let mut open = |s: &Arc<RecStatus>, _w: Option<u16>| Ok(fake_stream(&f, s, None, 0));
        let mut make = files_maker();
        run_to_end(&cfg(&root, "Mi Setlist"), &st, &stop, &mut open, &mut make, move || st2.frames.load(Relaxed) >= 48_000 * 3);
        assert_eq!(st.state(), State::Stopped);
        assert_eq!(st.lost_frames.load(Relaxed), 0);
        assert!(!st.has_problem());
        let dir = root.join("Mi Setlist");
        assert_eq!(st.dir(), dir);
        let wavs: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().extension().map(|x| x == "wav").unwrap_or(false)).collect();
        assert_eq!(wavs.len(), 18);
        for c in 0..18 {
            let (spec, s) = read_wav(&dir.join(format!("Canal {:02}.wav", c + 1)));
            assert_eq!(spec.sample_rate, 48_000);
            assert_eq!(s.len(), 48_000 * 3, "canal {c}");
            for fr in (0..s.len()).step_by(997) {
                assert_eq!(s[fr], to_i24(val(fr, c)), "canal {c} fotograma {fr}");
            }
        }
        let leeme = std::fs::read_to_string(dir.join("LEEME.txt")).unwrap();
        assert!(leeme.contains("Mi Setlist") && leeme.contains("Duración: 0:00:03") && leeme.contains("18 de 18"), "{leeme}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn un_concierto_de_a_ritmo_real_no_pierde_nada() {
        // 12 s a velocidad real (bloques de 480 fotogramas cada 10 ms), 18 canales, escribiendo a disco de verdad.
        let root = tmp("ritmo");
        let st = RecStatus::new();
        let stop = Arc::new(AtomicBool::new(false));
        let f = Fake { nch: 18, rate: 48_000, blk: 480, total: 48_000 * 12, pace: Duration::from_millis(10), ring_secs: 20.0 };
        let st2 = st.clone();
        let mut open = |s: &Arc<RecStatus>, _w: Option<u16>| Ok(fake_stream(&f, s, None, 0));
        let mut make = files_maker();
        let t = Instant::now();
        run_to_end(&cfg(&root, "Ritmo"), &st, &stop, &mut open, &mut make, move || st2.frames.load(Relaxed) >= 48_000 * 12);
        assert!(t.elapsed() >= Duration::from_secs(11), "la prueba va a velocidad real");
        assert_eq!(st.lost_frames.load(Relaxed), 0);
        assert_eq!(st.state(), State::Stopped);
        let (_, s) = read_wav(&root.join("Ritmo").join("Canal 18.wav"));
        assert_eq!(s.len(), 48_000 * 12);
        assert_eq!(s[48_000 * 6 + 3], to_i24(val(48_000 * 6 + 3, 17)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parar_a_mitad_deja_archivos_validos_y_completos() {
        let root = tmp("parar");
        let st = RecStatus::new();
        let stop = Arc::new(AtomicBool::new(false));
        let f = Fake { nch: 4, rate: 48_000, blk: 480, total: usize::MAX, pace: Duration::from_millis(5), ring_secs: 5.0 };
        let st2 = st.clone();
        let mut open = |s: &Arc<RecStatus>, _w: Option<u16>| Ok(fake_stream(&f, s, None, 0));
        let mut make = files_maker();
        run_to_end(&cfg(&root, "Parada"), &st, &stop, &mut open, &mut make, move || st2.frames.load(Relaxed) >= 20_000);
        assert_eq!(st.state(), State::Stopped);
        let n = st.frames.load(Relaxed) as usize;
        assert!(n >= 20_000);
        let lens: Vec<usize> = (1..=4).map(|c| read_wav(&root.join("Parada").join(format!("Canal {c:02}.wav"))).1.len()).collect();
        assert!(lens.iter().all(|&l| l == n), "todos los canales duran lo mismo: {lens:?} vs {n}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn si_el_disco_va_lento_se_pierde_audio_pero_no_se_cuelga_ni_se_desalinea() {
        // Disco lentísimo: cada canal tarda en escribir. El búfer es de 1 s; la fuente produce 6 s sin esperar.
        struct Slow(Cursor<Vec<u8>>);
        impl Write for Slow {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                // Espera activa: `sleep` en Windows tarda ms y haría el disco absurdamente lento.
                let t = Instant::now();
                while t.elapsed() < Duration::from_micros(30) {
                    std::hint::spin_loop();
                }
                self.0.write(b)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl Seek for Slow {
            fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
                self.0.seek(p)
            }
        }
        let root = tmp("lento");
        let st = RecStatus::new();
        let stop = Arc::new(AtomicBool::new(false));
        let f = Fake { nch: 2, rate: 8_000, blk: 100, total: 8_000 * 6, pace: Duration::from_micros(200), ring_secs: 1.0 };
        let mut open = |s: &Arc<RecStatus>, _w: Option<u16>| Ok(fake_stream(&f, s, None, 0));
        let mut make = |_d: &Path, nch: usize, rate: u32| {
            let sinks: Vec<Result<Box<dyn SinkIo>>> = (0..nch).map(|_| Ok(Box::new(BufWriter::with_capacity(16, Slow(Cursor::new(Vec::new())))) as Box<dyn SinkIo>)).collect();
            WavSet::from_sinks(sinks, rate)
        };
        let st2 = st.clone();
        run_to_end(&cfg(&root, "Lento"), &st, &stop, &mut open, &mut make, move || {
            st2.frames.load(Relaxed) + st2.lost_frames.load(Relaxed) >= 8_000 * 6
        });
        assert_eq!(st.state(), State::Stopped);
        assert!(st.lost_frames.load(Relaxed) > 0, "con este disco tiene que perder algo");
        assert!(st.has_problem());
        // Lo escrito (audio + silencio de relleno) cuadra con lo que produjo la fuente: nada se desplazó.
        let total = st.frames.load(Relaxed);
        let perdido = st.lost_frames.load(Relaxed);
        // Lo escrito (audio + relleno) nunca supera lo producido; solo puede faltar el último hueco, que aún no se rellenó.
        assert!(total <= 8_000 * 6, "total {total}");
        assert!(total + perdido >= 8_000 * 6, "total {total} + perdido {perdido}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn si_la_entrada_se_cae_se_reconecta_y_el_hueco_queda_en_silencio() {
        let root = tmp("reconexion");
        let st = RecStatus::new();
        let stop = Arc::new(AtomicBool::new(false));
        let f = Fake { nch: 3, rate: 8_000, blk: 80, total: 8_000 * 4, pace: Duration::from_millis(10), ring_secs: 5.0 };
        let intentos = AtomicUsize::new(0);
        let mut open = |s: &Arc<RecStatus>, want: Option<u16>| {
            let n = intentos.fetch_add(1, Relaxed);
            match n {
                0 => {
                    assert_eq!(want, None);
                    Ok(fake_stream(&f, s, Some(50), 0)) // se cae tras 0,5 s (50 bloques de 10 ms)
                }
                1 | 2 => {
                    assert_eq!(want, Some(3), "al reconectar pide los mismos canales");
                    Err(anyhow!("el USB sigue desenchufado"))
                }
                _ => Ok(fake_stream(&f, s, None, 8_000 * 2)), // vuelve y sigue por el segundo 2
            }
        };
        let mut make = files_maker();
        let st2 = st.clone();
        run_to_end(&cfg(&root, "Reconexion"), &st, &stop, &mut open, &mut make, move || {
            st2.reconnects.load(Relaxed) >= 1 && st2.frames.load(Relaxed) >= 20_000
        });
        assert_eq!(st.reconnects.load(Relaxed), 1);
        assert!(st.gap_frames.load(Relaxed) > 0);
        assert!(st.has_problem());
        assert_eq!(st.state(), State::Stopped);
        let (_, s) = read_wav(&root.join("Reconexion").join("Canal 02.wav"));
        assert_eq!(s.len() as u64, st.frames.load(Relaxed));
        // Antes de la caída hay audio; el hueco es silencio; después vuelve a haber audio.
        assert_eq!(s[1000], to_i24(val(1000, 1)));
        let gap = st.gap_frames.load(Relaxed) as usize;
        let tras_hueco = 8_000 / 2 + gap; // más o menos donde empieza el audio recuperado
        assert!(s[8_000 / 2..8_000 / 2 + gap.min(100)].iter().all(|&v| v == 0), "el principio del hueco es silencio");
        assert!(s.len() > tras_hueco + 100);
        assert!(s[tras_hueco..].iter().any(|&v| v != 0), "tras el hueco vuelve el audio");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn si_el_dispositivo_no_se_abre_es_un_error_limpio() {
        let root = tmp("noabre");
        let st = RecStatus::new();
        let stop = AtomicBool::new(false);
        let mut open = |_: &Arc<RecStatus>, _: Option<u16>| -> Result<Opened> { Err(anyhow!("no hay entrada")) };
        let mut make = files_maker();
        run_session(&cfg(&root, "X"), &st, &stop, &mut open, &mut make);
        assert_eq!(st.state(), State::Failed);
        assert!(st.message().contains("no hay entrada"));
        assert!(!root.join("X").exists(), "no deja carpetas vacías");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn si_no_se_puede_escribir_en_la_carpeta_es_un_error_limpio() {
        let root = tmp("sinpermiso");
        // La «carpeta raíz» es en realidad un archivo: no se puede crear nada dentro.
        let fichero = root.join("soy-un-archivo");
        std::fs::write(&fichero, b"x").unwrap();
        let st = RecStatus::new();
        let stop = AtomicBool::new(false);
        let f = Fake { nch: 2, rate: 8_000, blk: 100, total: 1000, pace: Duration::ZERO, ring_secs: 1.0 };
        let mut open = |s: &Arc<RecStatus>, _w: Option<u16>| Ok(fake_stream(&f, s, None, 0));
        let mut make = files_maker();
        run_session(&cfg(&fichero, "X"), &st, &stop, &mut open, &mut make);
        assert_eq!(st.state(), State::Failed);
        assert!(!st.message().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn si_fallan_todos_los_archivos_acaba_en_fallo_sin_colgarse() {
        let root = tmp("todomal");
        let st = RecStatus::new();
        let stop = Arc::new(AtomicBool::new(false));
        let f = Fake { nch: 2, rate: 8_000, blk: 100, total: usize::MAX, pace: Duration::from_millis(2), ring_secs: 2.0 };
        let mut open = |s: &Arc<RecStatus>, _w: Option<u16>| Ok(fake_stream(&f, s, None, 0));
        let mut make = |_d: &Path, nch: usize, rate: u32| {
            let sinks: Vec<Result<Box<dyn SinkIo>>> = (0..nch).map(|_| Ok(Box::new(Flaky { inner: Cursor::new(Vec::new()), left: 2000 }) as Box<dyn SinkIo>)).collect();
            WavSet::from_sinks(sinks, rate)
        };
        let t = Instant::now();
        run_session(&cfg(&root, "X"), &st, &stop, &mut open, &mut make);
        assert!(t.elapsed() < Duration::from_secs(10));
        assert_eq!(st.state(), State::Failed);
        assert_eq!(st.dead_channels.load(Relaxed), 2);
        assert!(st.message().contains("archivos"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn un_panico_dentro_del_grabador_no_se_propaga() {
        // Igual que en `Recorder::start`: el cuerpo va dentro de `catch_unwind`.
        let st = RecStatus::new();
        let r = catch_unwind(AssertUnwindSafe(|| {
            let stop = AtomicBool::new(false);
            let mut open = |_: &Arc<RecStatus>, _: Option<u16>| -> Result<Opened> { panic!("fallo inesperado") };
            let mut make = files_maker();
            run_session(&cfg(&std::env::temp_dir(), "X"), &st, &stop, &mut open, &mut make);
        }));
        assert!(r.is_err(), "el pánico sale de run_session, y Recorder::start lo recoge");
    }

    // ---- el Recorder entero (hilo, parada, sin dispositivo)

    #[test]
    fn recorder_con_dispositivo_inexistente_falla_sin_bloquear_ni_entrar_en_panico() {
        let root = tmp("rec-inexistente");
        let t = Instant::now();
        let mut r = Recorder::start(RecorderOptions {
            host: None,
            device: Some("no-existe-este-dispositivo-xyz".into()),
            rate: 48_000,
            root: root.clone(),
            title: "X".into(),
        })
        .unwrap();
        assert!(t.elapsed() < Duration::from_millis(500), "start no espera al dispositivo");
        let t = Instant::now();
        while r.status.state() == State::Starting && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(r.status.state(), State::Failed);
        assert!(r.status.message().contains("no-existe-este-dispositivo-xyz"), "{}", r.status.message());
        assert!(r.stop_and_wait(Duration::from_secs(5)));
        assert!(!root.join("X").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parar_dos_veces_o_soltar_el_recorder_es_seguro() {
        let root = tmp("rec-doble");
        let r = Recorder::start(RecorderOptions { host: None, device: Some("no-existe".into()), rate: 48_000, root: root.clone(), title: "X".into() }).unwrap();
        r.request_stop();
        r.request_stop();
        drop(r);
        let _ = std::fs::remove_dir_all(&root);
    }
}
