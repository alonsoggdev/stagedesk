//! Medidas contra pérdidas: copias de seguridad, recuperación, reapertura del audio y cierre seguro.

use super::*;

/// Fecha y hora civil (UTC) a partir de segundos desde 1970, sin dependencias.
pub fn civil(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Algoritmo de Howard Hinnant (días desde 1970 a año-mes-día).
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

pub fn backup_name(secs: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(secs);
    format!("biblioteca-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}.json")
}

/// Borra las copias más antiguas dejando las `keep` más recientes (los nombres ordenan por fecha).
pub fn prune_backups(dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name().map(|n| n.to_string_lossy().starts_with("biblioteca-") && n.to_string_lossy().ends_with(".json")).unwrap_or(false)
        })
        .collect();
    files.sort();
    if files.len() > keep {
        for f in &files[..files.len() - keep] {
            let _ = std::fs::remove_file(f);
        }
    }
}

impl App {
    /// Copia con fecha de la biblioteca, como mucho una cada 10 minutos; se conservan las 30 últimas.
    pub(crate) fn maybe_backup(&mut self) {
        if let Some(t) = self.last_backup {
            if t.elapsed() < Duration::from_secs(600) {
                return;
            }
        }
        let dir = data_dir().join("copias");
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if std::fs::copy(&self.lib_path, dir.join(backup_name(secs))).is_ok() {
            self.last_backup = Some(Instant::now());
            prune_backups(&dir, 30);
        }
    }

    /// Si el audio falla (se desenchufa el USB) o no estaba disponible, se reintenta abrirlo cada 3 s
    /// y se recarga lo que estaba sonando, parado al principio de la canción en curso.
    pub(crate) fn watch_audio(&mut self) {
        let lost = self.engine.as_ref().map(|e| e.shared.errors.load(Relaxed) > 0).unwrap_or(false);
        if self.engine.is_some() && !lost {
            return;
        }
        if self.last_engine_try.elapsed() < Duration::from_secs(3) {
            return;
        }
        self.last_engine_try = Instant::now();
        // Dónde estábamos, antes de soltar el dispositivo.
        let live_cur = match (&self.live, self.mode) {
            (Some(l), _) => self.lib.setlist(l.set_id).map(|set| l.win_first + self.live_slot(l, set)),
            _ => None,
        };
        self.open_engine();
        if self.engine.is_none() {
            return;
        }
        self.prepared.clear();
        self.notice = Some("El dispositivo de audio volvió a abrirse. La reproducción quedó parada.".into());
        if let (Some(cur), Some(l)) = (live_cur, self.live.as_mut()) {
            l.loaded = false;
            l.last_scene_cur = None;
            l.want = Some(live::Want { first: cur, mode: stagedeck_engine::PosMode::Reset { play: false }, seek_before_b: None });
        } else {
            self.need_sync = Some(false);
        }
    }

    /// Pregunta antes de cerrar la ventana si se está tocando en directo.
    pub(crate) fn guard_close(&mut self, ctx: &egui::Context) {
        let wants_close = ctx.input(|i| i.viewport().close_requested());
        let playing_live = (self.in_live() && self.is_playing()) || self.rec_active();
        if wants_close && playing_live && !self.close_ok {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        if self.confirm_close {
            egui::Window::new("¿Cerrar StageDeck?")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if self.rec_active() {
                        ui.label("Se está grabando el directo. Si cierras, la grabación se para (lo grabado se conserva).");
                    }
                    if self.in_live() && self.is_playing() {
                        ui.label("Se está tocando en directo. Si cierras ahora, el audio se corta.");
                    }
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new("Cerrar de todos modos").color(Color32::from_rgb(235, 110, 100))).clicked() {
                            self.close_ok = true;
                            self.confirm_close = false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("Seguir tocando").clicked() {
                            self.confirm_close = false;
                        }
                    });
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fechas_civiles_conocidas() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0)); // año bisiesto
        assert_eq!(civil(1_700_000_000), (2023, 11, 14, 22, 13, 20));
        assert_eq!(backup_name(1_700_000_000), "biblioteca-20231114-221320.json");
    }

    #[test]
    fn solo_se_conservan_las_copias_mas_recientes() {
        let dir = std::env::temp_dir().join(format!("sd-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..8u64 {
            std::fs::write(dir.join(backup_name(1_700_000_000 + i * 700)), "x").unwrap();
        }
        std::fs::write(dir.join("otro.txt"), "no tocar").unwrap();
        prune_backups(&dir, 3);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left.len(), 4); // 3 copias + el archivo ajeno
        assert!(left.contains(&"otro.txt".to_string()));
        assert!(left.contains(&backup_name(1_700_000_000 + 7 * 700)));
        assert!(!left.contains(&backup_name(1_700_000_000)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
