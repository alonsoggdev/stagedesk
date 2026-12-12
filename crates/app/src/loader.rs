//! Carga de WAV en un hilo aparte, para que la interfaz nunca se quede esperando al disco.

use stagedeck_engine::wav;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;

pub const ENV_BINS: usize = 2000;

pub struct Wav {
    pub rate: u32,
    pub channels: u16,
    pub frames: usize,
    pub data: Arc<Vec<f32>>,
    /// Pico por tramo (ENV_BINS tramos repartidos por toda la duración), para dibujar la onda.
    pub env: Vec<f32>,
}

impl Wav {
    pub fn secs(&self) -> f64 {
        self.frames as f64 / self.rate.max(1) as f64
    }
}

pub struct Done {
    pub path: PathBuf,
    pub result: Result<Wav, String>,
}

pub fn spawn(paths: Vec<PathBuf>, rate: u32, tx: Sender<Done>, ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        for path in paths {
            let result = load_one(&path, rate);
            if tx.send(Done { path, result }).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
}

fn load_one(path: &PathBuf, rate: u32) -> Result<Wav, String> {
    let mut l = wav::load(path).map_err(|e| format!("{e:#}"))?;
    let ch = l.channels.max(1) as usize;
    // Se convierte en memoria a la frecuencia del audio; el archivo original no se toca.
    if l.sample_rate != rate {
        l.data = wav::resample(&l.data, ch, l.sample_rate, rate);
        l.sample_rate = rate;
    }
    let frames = l.data.len() / ch;
    let mut env = vec![0f32; ENV_BINS];
    if frames > 0 {
        for (i, fr) in l.data.chunks_exact(ch).enumerate() {
            let bin = (i * ENV_BINS / frames).min(ENV_BINS - 1);
            let pk = fr.iter().fold(0f32, |m, s| m.max(s.abs()));
            if pk > env[bin] {
                env[bin] = pk;
            }
        }
    }
    Ok(Wav { rate: l.sample_rate, channels: l.channels, frames, data: Arc::new(l.data), env })
}
