//! Generador de stems de prueba, para poder probar sin material propio.

use anyhow::{Context, Result};
use std::f32::consts::TAU;
use std::path::Path;

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    }
}

fn write_wav(path: &Path, rate: u32, channels: u16, data: &[f32]) -> Result<()> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec)
        .with_context(|| format!("No se pudo crear {}", path.display()))?;
    let max = (1i32 << 23) as f32 - 1.0;
    for s in data {
        w.write_sample((s.clamp(-1.0, 1.0) * max) as i32)?;
    }
    w.finalize()?;
    Ok(())
}

/// Crea cinco stems (bombo, hats, bajo, sintes, voz) de la misma duración y tempo.
pub fn generate(dir: &Path, bpm: f64, seconds: f64, rate: u32) -> Result<Vec<String>> {
    std::fs::create_dir_all(dir)?;
    let n = (seconds * rate as f64) as usize;
    let beat = 60.0 / bpm * rate as f64;
    let sr = rate as f32;

    // Bombo: barrido de tono con caída, en cada pulso.
    let mut kick = vec![0.0f32; n];
    // Hats: ruido corto a contratiempo.
    let mut hats = vec![0.0f32; n];
    // Bajo: nota por compás con patrón de cuatro notas.
    let mut bass = vec![0.0f32; n];
    // Sintes: acorde estéreo con paneo lento.
    let mut synth = vec![0.0f32; n * 2];
    // Voz: tono con vibrato, estéreo.
    let mut voice = vec![0.0f32; n * 2];

    let mut rng = Rng(1234);
    let notes = [55.0f32, 65.41, 49.0, 73.42];
    let chord = [220.0f32, 277.18, 329.63];
    let mut ph_b = 0.0f32;
    let mut ph_c = [0.0f32; 3];
    let mut ph_v = 0.0f32;

    for i in 0..n {
        let t = i as f64;
        let k = (t / beat).floor();
        let off = (t - k * beat) as f32;

        let f = 45.0 + 90.0 * (-off / (sr * 0.03)).exp();
        kick[i] = (TAU * f * off / sr).sin() * (-off / (sr * 0.18)).exp() * 0.9;

        let half = beat * 0.5;
        let hk = ((t - half) / beat).floor();
        let hoff = (t - half - hk * beat).max(0.0) as f32;
        if t >= half {
            hats[i] = rng.next() * (-hoff / (sr * 0.02)).exp() * 0.25;
        }

        let bar = (t / (beat * 4.0)).floor() as usize;
        let f_b = notes[bar % notes.len()];
        ph_b += TAU * f_b / sr;
        if ph_b > TAU {
            ph_b -= TAU;
        }
        let boff = (t - (t / beat).floor() * beat) as f32;
        bass[i] = ph_b.sin() * (1.0 - (boff / (beat as f32)).min(1.0) * 0.4) * 0.6;

        let mut c = 0.0;
        for (j, f) in chord.iter().enumerate() {
            ph_c[j] += TAU * f / sr;
            if ph_c[j] > TAU {
                ph_c[j] -= TAU;
            }
            c += ph_c[j].sin();
        }
        let pan = (TAU * i as f32 / (sr * 8.0)).sin() * 0.5 + 0.5;
        synth[i * 2] = c * 0.12 * (1.0 - pan);
        synth[i * 2 + 1] = c * 0.12 * pan;

        let vib = 1.0 + 0.01 * (TAU * 5.5 * i as f32 / sr).sin();
        ph_v += TAU * 440.0 * vib / sr;
        if ph_v > TAU {
            ph_v -= TAU;
        }
        let gate = if (t / (beat * 2.0)).floor() as usize % 2 == 0 { 1.0 } else { 0.0 };
        let v = ph_v.sin() * 0.2 * gate;
        voice[i * 2] = v;
        voice[i * 2 + 1] = v;
    }

    let files: [(&str, u16, &Vec<f32>); 5] = [
        ("1-bombo.wav", 1, &kick),
        ("2-hats.wav", 1, &hats),
        ("3-bajo.wav", 1, &bass),
        ("4-sintes.wav", 2, &synth),
        ("5-voz.wav", 2, &voice),
    ];
    let mut names = Vec::new();
    for (name, ch, data) in files {
        write_wav(&dir.join(name), rate, ch, data)?;
        names.push(name.to_string());
    }
    Ok(names)
}
