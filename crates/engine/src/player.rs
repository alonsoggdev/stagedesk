//! Reproductor multipista con enrutado a canales de salida.

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Instant;

use crate::devices;

/// Pista en memoria (f32 entrelazado) con su enrutado.
pub struct Track {
    pub name: String,
    pub sample_rate: u32,
    pub channels: usize,
    pub data: Vec<f32>,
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
        let mut routes = Vec::with_capacity(outs.len());
        for (k, &o) in outs.iter().enumerate() {
            if outs.len() == 1 && channels == 2 {
                routes.push((o, 0, 1)); // estéreo a un solo canal: mezcla a mono
            } else {
                let c = k.min(channels - 1);
                routes.push((o, c, c));
            }
        }
        Self {
            name: name.into(),
            sample_rate,
            channels,
            data,
            routes,
            gain,
        }
    }

    pub fn frames(&self) -> usize {
        self.data.len() / self.channels
    }

    pub fn max_out(&self) -> usize {
        self.routes.iter().map(|r| r.0).max().unwrap_or(0)
    }
}

/// Metrónomo generado en el propio motor.
#[derive(Clone, Copy)]
pub struct Click {
    pub bpm: f64,
    /// Canal de salida, base 0.
    pub out: usize,
    pub gain: f32,
    pub beats_per_bar: u32,
}

/// Estado compartido entre el hilo de audio y el resto. Todo atómico.
pub struct Shared {
    pub playing: AtomicBool,
    pub looping: AtomicBool,
    pub click_on: AtomicBool,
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
    pub total_frames: u64,
    pub sample_rate: u32,
    pub channels: usize,
}

impl Shared {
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
}

struct Mixer {
    tracks: Vec<Track>,
    click: Option<Click>,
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
}

const CHUNK_FRAMES: usize = 1024;
const SILENCE_AFTER_END: bool = true;

impl Mixer {
    fn process<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T]) {
        let t0 = Instant::now();
        let nch = self.nch;
        let frames = data.len() / nch;
        if frames == 0 {
            return;
        }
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

    #[inline]
    fn click_sample(sr: f32, c: &Click, p: u64) -> f32 {
        let interval = 60.0 / c.bpm * sr as f64;
        let k = (p as f64 / interval).floor();
        let start = (k * interval).round() as u64;
        let off = p.saturating_sub(start) as f32;
        if off > sr * 0.08 {
            return 0.0;
        }
        let env = (-off / (sr * 0.012)).exp();
        let freq = if (k as u64) % c.beats_per_bar as u64 == 0 {
            1600.0
        } else {
            1000.0
        };
        (TAU * freq * off / sr).sin() * env * c.gain
    }

    fn render(&mut self, n: usize) {
        let nch = self.nch;
        let out = &mut self.scratch[..n * nch];
        out.fill(0.0);

        let sh = &self.sh;
        let seek = sh.seek.swap(-1, Relaxed);
        if seek >= 0 {
            self.pos = (seek as u64).min(self.total);
        }
        if !sh.playing.load(Relaxed) {
            return;
        }
        let looping = sh.looping.load(Relaxed);
        let click_on = sh.click_on.load(Relaxed);

        for f in 0..n {
            if self.pos >= self.total {
                if looping && self.total > 0 {
                    self.pos = 0;
                } else {
                    sh.finished.store(true, Relaxed);
                    sh.playing.store(false, Relaxed);
                    if SILENCE_AFTER_END {
                        break;
                    }
                }
            }
            let p = self.pos;
            let frame = &mut out[f * nch..(f + 1) * nch];
            for tr in &self.tracks {
                if (p as usize) < tr.frames() {
                    let base = p as usize * tr.channels;
                    for &(o, a, b) in &tr.routes {
                        let s = if a == b {
                            tr.data[base + a]
                        } else {
                            (tr.data[base + a] + tr.data[base + b]) * 0.5
                        };
                        frame[o] += s * tr.gain;
                    }
                }
            }
            if let (Some(c), true) = (self.click, click_on) {
                frame[c.out] += Self::click_sample(self.sr, &c, p);
            }
            if let Some(secs) = self.tone_secs {
                let seg = (p as f64 / (secs * self.sr as f64)) as usize % nch;
                self.tone_phase += TAU * 440.0 / self.sr;
                if self.tone_phase > TAU {
                    self.tone_phase -= TAU;
                }
                frame[seg] += self.tone_phase.sin() * 0.2;
            }
            self.pos += 1;
        }

        for ch in 0..nch {
            let mut pk = 0.0f32;
            for f in 0..n {
                pk = pk.max(out[f * nch + ch].abs());
            }
            sh.peaks[ch].fetch_max(pk.to_bits(), Relaxed);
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
        if let Some(c) = click {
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
        let total = match (total, tone_secs) {
            // Prueba de tono: una sola pasada por todos los canales.
            (0, Some(secs)) => (secs * rate as f64) as u64 * nch as u64,
            (0, None) => u64::MAX / 4,
            (t, _) => t,
        };
        let shared = Arc::new(Shared {
            playing: AtomicBool::new(!start_paused),
            looping: AtomicBool::new(looping),
            click_on: AtomicBool::new(true),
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
            total_frames: total,
            sample_rate: rate,
            channels: nch,
        });
        let mixer = Mixer {
            tracks,
            click,
            tone_secs,
            sh: shared.clone(),
            pos: 0,
            total,
            nch,
            sr: rate as f32,
            scratch: vec![0.0; CHUNK_FRAMES * nch],
            last_start: None,
            tone_phase: 0.0,
        };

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
        })
    }
}
