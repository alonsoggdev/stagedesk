//! Forma de onda de lo que suena en una canción (sus stems ya colocados y estirados, sin el metrónomo),
//! calculada en un hilo aparte para la línea de tiempo del directo.

use eframe::egui;
use stagedeck_engine::Song as EngineSong;
use std::sync::{Arc, OnceLock};

/// Tramos en que se reparte la canción.
pub const BINS: usize = 1200;

/// Una onda que se rellena sola en segundo plano.
pub type Wave = Arc<OnceLock<Vec<f32>>>;

/// ¿Es una pista de metrónomo o de guía hablada? No se dibuja.
pub fn is_click_track(name: &str, outs: &[usize], click_out: usize) -> bool {
    let n = name.to_lowercase();
    let by_name = ["click", "clic", "metr", "cue", "guia", "guía", "count"].iter().any(|k| n.contains(k));
    by_name || (!outs.is_empty() && outs.iter().all(|&o| o == click_out))
}

/// Calcula la onda en un hilo y avisa a la interfaz al terminar.
pub fn spawn(song: EngineSong, click_out: usize, ctx: &egui::Context) -> Wave {
    let w: Wave = Arc::new(OnceLock::new());
    let (out, ctx) = (w.clone(), ctx.clone());
    let _ = std::thread::Builder::new().name("onda".into()).spawn(move || {
        let _ = out.set(compute(&song, click_out));
        ctx.request_repaint();
    });
    w
}

/// Energía (RMS) de la mezcla por tramo, normalizada a 0..1. Las pistas se suman en potencia.
pub fn compute(song: &EngineSong, click_out: usize) -> Vec<f32> {
    let total = song.total_frames() as usize;
    let mut pow = vec![0f64; BINS];
    let mut cnt = vec![0u32; BINS];
    if total == 0 {
        return vec![0.0; BINS];
    }
    // Basta con mirar unas cientos de muestras por tramo.
    let step = (total / (BINS * 512)).max(1);
    for t in &song.tracks {
        if t.gain <= 0.0 || is_click_track(&t.name, &t.out_channels(), click_out) || t.out_channels().is_empty() {
            continue;
        }
        let ch = t.channels.max(1);
        let g = (t.gain * t.gain) as f64;
        for c in &t.clips {
            let frames = c.data.len() / ch;
            let mut f = 0;
            while f < frames {
                let at = c.start as usize + f;
                if at >= total {
                    break;
                }
                let bin = at * BINS / total;
                let mut s = 0f64;
                for k in 0..ch {
                    let v = c.data[f * ch + k] as f64;
                    s += v * v;
                }
                pow[bin] += g * s / ch as f64;
                f += step;
            }
        }
    }
    // Número de muestras miradas por tramo (igual para todas las pistas).
    for (i, n) in cnt.iter_mut().enumerate() {
        let a = i * total / BINS;
        let b = ((i + 1) * total / BINS).max(a + 1);
        *n = ((b - a).div_ceil(step)).max(1) as u32;
    }
    let mut env: Vec<f32> = pow.iter().zip(&cnt).map(|(p, n)| (p / *n as f64).sqrt() as f32).collect();
    let max = env.iter().cloned().fold(0f32, f32::max);
    if max > 0.0 {
        for v in &mut env {
            *v /= max;
        }
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use stagedeck_engine::{Clip, Track};

    #[test]
    fn la_onda_sigue_a_los_stems_y_no_al_clic() {
        // 1000 fotogramas: la primera mitad callada, la segunda con señal.
        let mut d = vec![0f32; 1000];
        for v in &mut d[500..] {
            *v = 0.5;
        }
        let stem = Track::with_clips("Cellos", 1000, 1, vec![Clip::new(0, Arc::new(d), 0, 0)], &[0], 1.0);
        let click = Track::with_clips("Click", 1000, 1, vec![Clip::new(0, Arc::new(vec![1.0; 1000]), 0, 0)], &[0], 1.0);
        let env = compute(&EngineSong::new(vec![stem, click], None), 15);
        assert!(env[BINS / 4] < 0.01, "la parte callada queda abajo aunque el clic suene");
        assert!(env[3 * BINS / 4] > 0.99);
        assert!(is_click_track("Metrónomo", &[3], 15));
        assert!(is_click_track("Bajo", &[15], 15), "lo que va solo por la salida del clic tampoco");
        assert!(!is_click_track("Violines", &[16], 15));
    }
}
