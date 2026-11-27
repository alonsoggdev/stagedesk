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
