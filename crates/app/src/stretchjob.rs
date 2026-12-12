//! Estirado de audio en hilos aparte: se calcula al cambiar el tempo o editar clips,
//! nunca mientras suena.

use eframe::egui;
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
            Arc::new(stagedeck_render::warp_run(&data, channels, rate, &run, &map))
        }))
        .map_err(|_| "el estirado falló".to_string());
        let _ = tx.send(Done { key, result });
        ctx.request_repaint();
    });
}
