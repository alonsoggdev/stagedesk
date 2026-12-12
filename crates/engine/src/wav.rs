//! Carga de archivos WAV a memoria como f32 entrelazado.

use anyhow::{bail, Context, Result};
use std::path::Path;

pub struct Loaded {
    pub sample_rate: u32,
    pub channels: u16,
    /// Muestras entrelazadas, rango nominal -1.0..1.0.
    pub data: Vec<f32>,
}

pub fn load(path: &Path) -> Result<Loaded> {
    let mut reader = hound::WavReader::open(path)
        .with_context(|| format!("No se pudo abrir {}", path.display()))?;
    let spec = reader.spec();
    let data: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .collect::<std::result::Result<_, _>>()
            .with_context(|| format!("Error leyendo {}", path.display()))?,
        (hound::SampleFormat::Int, bits @ 8..=32) => {
            let scale = 1.0 / (1u64 << (bits - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<std::result::Result<_, _>>()
                .with_context(|| format!("Error leyendo {}", path.display()))?
        }
        (fmt, bits) => bail!(
            "{}: formato WAV no soportado ({:?}, {} bits)",
            path.display(),
            fmt,
            bits
        ),
    };
    Ok(Loaded {
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        data,
    })
}

/// Datos de cabecera de un WAV, sin leer las muestras.
pub struct Info {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
}

pub fn probe(path: &Path) -> Result<Info> {
    let reader = hound::WavReader::open(path)
        .with_context(|| format!("No se pudo abrir {}", path.display()))?;
    let spec = reader.spec();
    Ok(Info {
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        frames: reader.duration() as u64,
    })
}

/// Convierte audio entrelazado de `from` Hz a `to` Hz con un filtro sinc enventanado (Blackman, 32
/// muestras a cada lado). Si se baja la frecuencia, filtra antes para que no haya solapamiento.
pub fn resample(data: &[f32], channels: usize, from: u32, to: u32) -> Vec<f32> {
    const HALF: usize = 32;
    const PHASES: usize = 512;
    let ch = channels.max(1);
    let frames = data.len() / ch;
    if from == to || from == 0 || to == 0 || frames == 0 {
        return data.to_vec();
    }
    let cutoff = (to as f64 / from as f64).min(1.0) * 0.97;
    // Tabla del filtro: un juego de coeficientes por fase, con ganancia unidad en continua.
    let table: Vec<[f32; HALF * 2]> = (0..=PHASES)
        .map(|p| {
            let frac = p as f64 / PHASES as f64;
            let mut c = [0f64; HALF * 2];
            for (k, v) in c.iter_mut().enumerate() {
                let x = k as f64 - (HALF as f64 - 1.0) - frac;
                let a = std::f64::consts::PI * x * cutoff;
                let sinc = if a.abs() < 1e-9 { 1.0 } else { a.sin() / a };
                let w = std::f64::consts::PI * x / HALF as f64;
                *v = sinc * (0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos());
            }
            let sum: f64 = c.iter().sum();
            c.map(|v| (v / sum) as f32)
        })
        .collect();
    let out_frames = ((frames as u64 * to as u64 + from as u64 / 2) / from as u64) as usize;
    let mut out = vec![0f32; out_frames * ch];
    for (n, frame) in out.chunks_exact_mut(ch).enumerate() {
        let pos = n as u64 * from as u64;
        let i = (pos / to as u64) as isize;
        let phase = (pos % to as u64) as f64 / to as f64 * PHASES as f64;
        let (p, t) = (phase as usize, phase.fract() as f32);
        for k in 0..HALF * 2 {
            let j = i + k as isize - (HALF as isize - 1);
            if j < 0 || j as usize >= frames {
                continue;
            }
            let coef = table[p][k] + (table[p + 1][k] - table[p][k]) * t;
            for (c, o) in frame.iter_mut().enumerate() {
                *o += data[j as usize * ch + c] * coef;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::resample;

    #[test]
    fn convierte_la_frecuencia_sin_cambiar_tono_ni_nivel() {
        for (from, to) in [(44_100u32, 48_000u32), (48_000, 44_100)] {
            let tone: Vec<f32> = (0..from)
                .map(|i| (std::f64::consts::TAU * 1000.0 * i as f64 / from as f64).sin() as f32)
                .collect();
            let out = resample(&tone, 1, from, to);
            assert_eq!(out.len(), to as usize);
            for (i, v) in out.iter().enumerate().take(to as usize - 100).skip(100) {
                let want = (std::f64::consts::TAU * 1000.0 * i as f64 / to as f64).sin() as f32;
                assert!((v - want).abs() < 0.01, "{from}->{to} en {i}: {v} != {want}");
            }
        }
    }
}
