//! Pantalla de directo: pensada para tocar con ella, con botones grandes y poca información.

use super::*;

impl App {
    pub(crate) fn live_screen(&mut self, ui: &mut egui::Ui) {
        let Some(live) = self.live.as_ref() else { return };
        let Some(set) = self.lib.setlist(live.set_id).cloned() else { return };
        let slot = self.live_slot(live, &set);
        let cur = live.win_first + slot;
        let waiting = self.live_waiting(live, &set);
        let loaded = live.loaded;
        let loading_msg = live.want.is_some();
        let rate = self.engine.as_ref().map(|e| e.shared.sample_rate as f64).unwrap_or(48_000.0);
        let pos = self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed)).unwrap_or(0);
        let start = live.starts.get(slot).copied().unwrap_or(0);
        let total = live.totals.get(slot).copied().unwrap_or(0);
        let elapsed = pos.saturating_sub(start) as f64 / rate;
        let dur = total as f64 / rate;
        let cur_name = live.names.get(slot).cloned().unwrap_or_default();
        let finished = self.engine.as_ref().map(|e| e.shared.finished.load(Relaxed)).unwrap_or(false);
        let playing = self.is_playing();
        let is_last = cur + 1 >= set.items.len();
        let used = live.used_outs.clone();
        let scene_msg = live.scene_msg.clone();

        let mut act_next = false;
        let mut act_prev = false;
        let mut act_play = false;
        let mut act_restart = false;
        let mut act_exit = false;
        let mut act_goto: Option<usize> = None;
        let mut act_section: Option<i32> = None;
        let mut act_section_idx: Option<usize> = None;

        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("DIRECTO · {}", set.name)).strong().size(16.0).color(Color32::from_rgb(235, 90, 80)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Salir del directo").clicked() {
                    act_exit = true;
                }
            });
        });
        ui.separator();

        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(format!("{} de {}", cur + 1, set.items.len())).weak());
            ui.label(RichText::new(if cur_name.is_empty() { "…" } else { &cur_name }).size(44.0).strong());
            ui.add_space(6.0);
            let frac = if dur > 0.0 { (elapsed / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
            ui.add(
                egui::ProgressBar::new(frac)
                    .desired_width(ui.available_width().min(900.0))
                    .desired_height(20.0)
                    .text(format!("{}  /  {}   (quedan {})", fmt_time(elapsed), fmt_time(dur), fmt_time((dur - elapsed).max(0.0)))),
            );
            ui.add_space(6.0);
            if !loaded || loading_msg {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Cargando canciones…").size(18.0));
                });
            } else if waiting {
                ui.label(
                    RichText::new("⏸  A LA ESPERA — pulsa Play (o el pedal) para continuar")
                        .size(22.0)
                        .strong()
                        .color(Color32::from_rgb(240, 190, 60)),
                );
            } else if finished && is_last {
                ui.label(RichText::new("Fin de la setlist").size(22.0).weak());
            } else {
                ui.label("");
            }
            if !scene_msg.is_empty() {
                ui.label(RichText::new(format!("🎚 {scene_msg}")).weak().size(13.0));
            }
            if let Some(next) = set.items.get(cur + 1) {
                let nname = self.lib.song(next.song_id).map(|s| s.name.clone()).unwrap_or_default();
                ui.label(
                    RichText::new(format!("Siguiente: {nname}   ·   {}", set.items[cur].after_song.describe()))
                        .size(18.0)
                        .color(Color32::from_rgb(150, 190, 230)),
                );
            } else {
                ui.label(RichText::new("Última canción").size(18.0).weak());
            }
            ui.add_space(12.0);

            let big = egui::vec2(120.0, 70.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() / 2.0 - 280.0).max(0.0));
                if ui.add_sized(big, egui::Button::new(RichText::new("⏮ Anterior").size(18.0))).on_hover_text("Reinicia la canción; con un doble toque, la anterior (P)").clicked() {
                    act_prev = true;
                }
                if ui.add_sized(big, egui::Button::new(RichText::new("↺ Inicio").size(18.0))).on_hover_text("Vuelve al principio de esta canción (Inicio)").clicked() {
                    act_restart = true;
                }
                let lbl = if playing { "⏸ Pausa" } else { "▶ Play" };
                if ui.add_sized(big, egui::Button::new(RichText::new(lbl).size(20.0).strong())).on_hover_text("Espacio").clicked() {
                    act_play = true;
                }
                if ui.add_sized(big, egui::Button::new(RichText::new("Siguiente ⏭").size(18.0))).on_hover_text("Corta y salta a la siguiente canción (N)").clicked() {
                    act_next = true;
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() / 2.0 - 160.0).max(0.0));
                let mut click_on = self.live_click_on;
                if ui.toggle_value(&mut click_on, "Clic").on_hover_text("Metrónomo por su salida (C)").changed() {
                    self.live_click_on = click_on;
                }
                if ui.button("◀ Sección").clicked() {
                    act_section = Some(-1);
                }
                if ui.button("Sección ▶").clicked() {
                    act_section = Some(1);
                }
            });
        });

        // Secciones de la canción en curso
        if let Some(item) = set.items.get(cur) {
            if let Some(song) = self.lib.song(item.song_id) {
                let secs = song.sorted_sections();
                if !secs.is_empty() {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Secciones:").weak());
                        for (i, s) in secs.iter().enumerate() {
                            if ui.button(&s.name).clicked() {
                                act_section_idx = Some(i);
                            }
                        }
                    });
                }
            }
        }

        ui.add_space(10.0);
        ui.separator();
        egui::ScrollArea::vertical().max_height(ui.available_height() - 80.0).show(ui, |ui| {
            for (i, it) in set.items.iter().enumerate() {
                let name = self.lib.song(it.song_id).map(|s| s.name.clone()).unwrap_or_else(|| "(borrada)".into());
                let txt = if i + 1 < set.items.len() {
                    format!("{:>2}.  {}      {}", i + 1, name, if it.after_song == stagedeck_project::AfterSong::Wait { "⏸" } else { "⏭" })
                } else {
                    format!("{:>2}.  {}", i + 1, name)
                };
                let r = ui.selectable_label(i == cur, RichText::new(txt).size(16.0));
                if r.double_clicked() {
                    act_goto = Some(i);
                }
                r.on_hover_text("Doble clic: saltar a esta canción");
            }
        });
        // Medidores de las salidas que se usan
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for ch in used {
                if ch >= self.meters.len() {
                    continue;
                }
                let db = self.meters[ch];
                let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 46.0), Sense::hover());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 2.0, Color32::from_gray(30));
                let h = (rect.height() - 14.0) * frac;
                let col = if db > -3.0 {
                    Color32::from_rgb(230, 70, 60)
                } else if db > -12.0 {
                    Color32::from_rgb(230, 190, 60)
                } else {
                    Color32::from_rgb(90, 190, 110)
                };
                let bar = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 3.0, rect.bottom() - 14.0 - h),
                    egui::pos2(rect.right() - 3.0, rect.bottom() - 14.0),
                );
                p.rect_filled(bar, 1.0, col);
                p.text(
                    egui::pos2(rect.center().x, rect.bottom() - 1.0),
                    egui::Align2::CENTER_BOTTOM,
                    format!("{}", ch + 1),
                    egui::FontId::proportional(10.0),
                    Color32::from_gray(170),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.audio_badge(ui);
            });
        });

        if act_exit {
            self.exit_live();
            return;
        }
        if act_play {
            self.live_play_pause();
        }
        if act_next {
            self.live_next();
        }
        if act_prev {
            self.live_prev();
        }
        if act_restart {
            self.live_restart();
        }
        if let Some(d) = act_section {
            self.live_section(d);
        }
        if let Some(i) = act_section_idx {
            self.live_section_index(i);
        }
        if let Some(i) = act_goto {
            self.live_goto(i, false);
        }
    }

    /// Salta a la sección número `i` (por orden) de la canción en curso.
    pub(crate) fn live_section_index(&mut self, i: usize) {
        let Some(live) = self.live.as_ref() else { return };
        let Some(set) = self.lib.setlist(live.set_id) else { return };
        let slot = self.live_slot(live, set);
        let idx = live.win_first + slot;
        let Some(item) = set.items.get(idx) else { return };
        let Some(song) = self.lib.song(item.song_id) else { return };
        let Some(prep) = self.prepared_for(set, idx) else { return };
        let Some(sec) = song.sorted_sections().get(i).map(|s| s.beat) else { return };
        let rate = self.engine.as_ref().map(|e| e.shared.sample_rate as f64).unwrap_or(48_000.0);
        let f = live.starts[slot] + (prep.map.time_at_beat(sec) * rate).round() as u64;
        if let Some(e) = &self.engine {
            e.shared.seek.store(f as i64, Relaxed);
        }
    }
}
