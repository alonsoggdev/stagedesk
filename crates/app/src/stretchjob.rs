//! Estirado de audio en hilos aparte: se calcula al cambiar el tempo o editar clips,
//! nunca mientras suena.

use eframe::egui;
use stagedeck_engine::stretch::render_warped;
use stagedeck_project::{ClipDef, TempoMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::Arc;

/// (archivo, huella del mapa de tempo, inicio en el audio, duración, posición): identifica un trozo estirado.
pub type Key = (PathBuf, u64, u64, u64, u64);

pub fn key(path: &Path, fingerprint: u64, run: &ClipDef) -> Key {
    (
        path.to_path_buf(),
        fingerprint,
        run.src_beat.to_bits(),
        run.len_beats.to_bits(),
        run.pos_beat.to_bits(),
    )
}

pub struct Done {
    pub key: Key,
    pub result: Result<Arc<Vec<f32>>, String>,
}

/// Estira el trozo `run` (en tiempos del audio original) para que cada tiempo caiga donde dice el mapa,
/// partiendo de su posición en la canción.
#[allow(clippy::too_many_arguments)]
pub fn spawn(
    key: Key,
    data: Arc<Vec<f32>>,
    channels: usize,
    rate: u32,
    run: ClipDef,
    map: TempoMap,
    tx: Sender<Done>,
    ctx: egui::Context,
) {
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let bpm0 = map.bpm0();
            let ch = channels.max(1);
            let frames = data.len() / ch;
            let a = ((run.src_beat * 60.0 / bpm0 * rate as f64).round() as usize).min(frames);
            let b = (((run.src_beat + run.len_beats) * 60.0 / bpm0 * rate as f64).round() as usize).min(frames);
            let slice = &data[a * ch..b.max(a) * ch];
            let secs = slice.len() as f64 / ch as f64 / rate as f64;
            if secs <= 0.0 {
                return Arc::new(Vec::new());
            }
            let t0 = map.time_at_beat(run.pos_beat);
            let mut knots: Vec<(f64, f64)> = Vec::new();
            let mut beat = 0.0;
            while beat < run.len_beats {
                let src = beat * 60.0 / bpm0;
                if src < secs - 1e-6 {
                    knots.push((map.time_at_beat(run.pos_beat + beat) - t0, src));
                }
                beat += 0.25;
            }
            knots.push((map.time_at_beat(run.pos_beat + run.len_beats) - t0, secs));
            Arc::new(render_warped(slice, ch, rate, &knots))
        }))
        .map_err(|_| "el estirado falló".to_string());
        let _ = tx.send(Done { key, result });
        ctx.request_repaint();
    });
}
