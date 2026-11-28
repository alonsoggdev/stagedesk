//! Estirado de audio en hilos aparte: se calcula al cambiar el tempo, nunca mientras suena.

use eframe::egui;
use stagedeck_engine::stretch::render_warped;
use stagedeck_project::TempoMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;

pub struct Done {
    pub key: (PathBuf, u64),
    pub result: Result<Arc<Vec<f32>>, String>,
}

#[allow(clippy::too_many_arguments)]
pub fn spawn(
    key: (PathBuf, u64),
    data: Arc<Vec<f32>>,
    channels: usize,
    rate: u32,
    secs: f64,
    map: TempoMap,
    tx: Sender<Done>,
    ctx: egui::Context,
) {
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let total_beats = secs * map.bpm0() / 60.0;
            let mut knots: Vec<(f64, f64)> =
                map.warp_knots(total_beats, 0.25).into_iter().filter(|k| k.1 < secs - 1e-6).collect();
            knots.push((map.time_at_beat(total_beats), secs));
            Arc::new(render_warped(&data, channels, rate, &knots))
        }))
        .map_err(|_| "el estirado falló".to_string());
        let _ = tx.send(Done { key, result });
        ctx.request_repaint();
    });
}
