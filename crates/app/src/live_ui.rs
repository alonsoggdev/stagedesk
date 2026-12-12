//! Pantalla de directo: pensada para tocar con ella, con botones grandes y poca información.

use super::*;
use crate::theme;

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
            egui::Frame::new()
                .fill(theme::DANGER)
                .corner_radius(egui::CornerRadius::same(99))
                .inner_margin(egui::Margin::symmetric(14, 5))
                .show(ui, |ui| ui.label(RichText::new("DIRECTO").strong().size(12.0).color(Color32::WHITE)));
            ui.label(RichText::new(&set.name).strong().size(15.0).color(theme::MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary(ui, "Salir del directo").clicked() {
                    act_exit = true;
                }
            });
        });
        ui.separator();

        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(format!("Canción {} de {}", cur + 1, set.items.len())).monospace().size(13.0).color(theme::MUTED));
            ui.label(theme::display_text(if cur_name.is_empty() { "…" } else { &cur_name }, 72.0).color(theme::TEXT));
            if let Some(g) = set.items.get(cur).and_then(|i| i.guide.as_ref()) {
                let mut t = String::from("Canción de guía");
                if g.bpm > 0.0 {
                    t.push_str(&format!("   {:.0} bpm", g.bpm));
                }
                if g.bars > 0 {
                    t.push_str(&format!("   {} compases · metrónomo", g.bars));
                }
                ui.label(RichText::new(t).monospace().size(24.0).color(theme::MUTED));
                if !g.notes.is_empty() {
                    ui.label(RichText::new(&g.notes).size(20.0).color(theme::CYAN));
                }
            } else if let Some(song) = set.items.get(cur).and_then(|i| self.lib.song(i.song_id)) {
                ui.label(
                    RichText::new(format!("{}    {} / {}", tempo_ui::bpm_range(song), fmt_time(elapsed), fmt_time(dur)))
                        .monospace()
                        .size(24.0)
                        .color(theme::MUTED),
                );
            }
            ui.add_space(6.0);
            let frac = if dur > 0.0 { (elapsed / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
            ui.add(
                egui::ProgressBar::new(frac)
                    .desired_width(ui.available_width().min(900.0))
                    .desired_height(26.0)
                    .fill(theme::AMBER.gamma_multiply(0.55))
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
                    RichText::new(format!("{}  A LA ESPERA — pulsa Play (o el pedal) para continuar", crate::icons::PAUSE))
                        .size(22.0)
                        .strong()
                        .color(theme::AMBER),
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
                let nname = next.title(&self.lib);
                theme::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Siguiente").color(theme::MUTED));
                        ui.label(RichText::new(nname).strong().size(18.0));
                        let d = if set.items[cur].is_guide() { "Al terminar esta, esperará tu señal" } else { set.items[cur].after_song.describe() };
                        ui.label(RichText::new(d).size(13.0).color(theme::CYAN));
                    });
                });
            } else {
                ui.label(RichText::new("Última canción").size(18.0).weak());
            }
            ui.add_space(12.0);

            let big = egui::vec2(120.0, 84.0);
            let r14 = egui::CornerRadius::same(14);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() / 2.0 - 280.0).max(0.0));
                if ui.add_sized(big, egui::Button::new(RichText::new(format!("{} Anterior", crate::icons::SKIP_BACK)).size(18.0)).corner_radius(r14)).on_hover_text("Reinicia la canción; con un doble toque, la anterior (P)").clicked() {
                    act_prev = true;
                }
                if ui.add_sized(big, egui::Button::new(RichText::new(format!("{} Inicio", crate::icons::ARROW_COUNTER_CLOCKWISE)).size(18.0)).corner_radius(r14)).on_hover_text("Vuelve al principio de esta canción (Inicio)").clicked() {
                    act_restart = true;
                }
                let lbl = if playing { format!("{} Pausa", crate::icons::PAUSE) } else { format!("{} Play", crate::icons::PLAY) };
                let (pf, pc) = if playing { (theme::ELEVATED, theme::TEXT) } else { (theme::AMBER, theme::ON_AMBER) };
                let pb = egui::Button::new(RichText::new(lbl).size(24.0).strong().color(pc)).fill(pf).stroke(Stroke::new(1.0, theme::AMBER)).corner_radius(r14);
                if ui.add_sized([180.0, 84.0], pb).on_hover_text("Espacio").clicked() {
                    act_play = true;
                }
                if ui.add_sized(big, egui::Button::new(RichText::new(format!("Siguiente {}", crate::icons::SKIP_FORWARD)).size(18.0)).corner_radius(r14)).on_hover_text("Corta y salta a la siguiente canción (N)").clicked() {
                    act_next = true;
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() / 2.0 - 160.0).max(0.0));
                let mut click_on = self.live_click_on;
                let cb = egui::Button::new(RichText::new(format!("{} Clic", crate::icons::METRONOME)).color(if click_on { theme::CYAN } else { theme::MUTED }))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, if click_on { theme::CYAN } else { theme::LINE }));
                if ui.add(cb).on_hover_text("Metrónomo por su salida (C)").clicked() {
                    click_on = !click_on;
                    self.live_click_on = click_on;
                }
                if theme::secondary(ui, &format!("{} Sección", crate::icons::CARET_LEFT)).clicked() {
                    act_section = Some(-1);
                }
                if theme::secondary(ui, &format!("Sección {}", crate::icons::CARET_RIGHT)).clicked() {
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
                        theme::caps(ui, "Secciones");
                        for (i, s) in secs.iter().enumerate() {
                            if theme::secondary(ui, &s.name).clicked() {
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
                let name = if it.is_guide() { format!("{} (guía)", it.title(&self.lib)) } else { it.title(&self.lib) };
                let after = if it.waits() { stagedeck_project::AfterSong::Wait } else { stagedeck_project::AfterSong::Continue };
                let meta = match (i + 1 < set.items.len(), after) {
                    (false, _) => "última canción".to_string(),
                    (true, stagedeck_project::AfterSong::Wait) => format!("{} al terminar, espera tu señal", crate::icons::PAUSE),
                    (true, _) => format!("{} al terminar, sigue sola", crate::icons::SKIP_FORWARD),
                };
                let r = theme::list_row(ui, i == cur, &format!("{}.  {}", i + 1, name), &meta);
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
                p.rect_filled(rect, 3.0, theme::PANEL);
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

    /// Barra inferior con el resumen del directo, para cuando se está en otra vista (la mesa).
    pub(crate) fn live_mini_bar(&mut self, ui: &mut egui::Ui) {
        let Some(live) = self.live.as_ref() else { return };
        let Some(set) = self.lib.setlist(live.set_id).cloned() else { return };
        let slot = self.live_slot(live, &set);
        let cur = live.win_first + slot;
        let waiting = self.live_waiting(live, &set);
        let rate = self.engine.as_ref().map(|e| e.shared.sample_rate as f64).unwrap_or(48_000.0);
        let pos = self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed)).unwrap_or(0);
        let start = live.starts.get(slot).copied().unwrap_or(0);
        let total = live.totals.get(slot).copied().unwrap_or(0);
        let elapsed = pos.saturating_sub(start) as f64 / rate;
        let dur = total as f64 / rate;
        let name = live.names.get(slot).cloned().unwrap_or_default();
        let next = set.items.get(cur + 1).map(|i| i.title(&self.lib));
        let playing = self.is_playing();
        let (mut act_prev, mut act_play, mut act_next, mut act_back) = (false, false, false, false);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            egui::Frame::new()
                .fill(theme::DANGER)
                .corner_radius(egui::CornerRadius::same(99))
                .inner_margin(egui::Margin::symmetric(10, 3))
                .show(ui, |ui| ui.label(RichText::new("DIRECTO").strong().size(11.0).color(Color32::WHITE)));
            ui.vertical(|ui| {
                ui.label(theme::display_text(if name.is_empty() { "…" } else { &name }, 18.0).color(theme::TEXT));
                let sub = match &next {
                    Some(n) => format!("Canción {} de {} · Siguiente: {n}", cur + 1, set.items.len()),
                    None => format!("Canción {} de {} · Última canción", cur + 1, set.items.len()),
                };
                ui.label(RichText::new(sub).size(12.0).color(theme::MUTED));
            });
            ui.add_space(12.0);
            let r10 = egui::CornerRadius::same(10);
            if ui.add_sized([40.0, 40.0], egui::Button::new(RichText::new(crate::icons::SKIP_BACK).size(16.0)).corner_radius(r10)).on_hover_text("Anterior (P)").clicked() {
                act_prev = true;
            }
            let (pf, pc) = if playing { (theme::ELEVATED, theme::TEXT) } else { (theme::AMBER, theme::ON_AMBER) };
            let icon = if playing { crate::icons::PAUSE } else { crate::icons::PLAY };
            if ui.add_sized([48.0, 40.0], egui::Button::new(RichText::new(icon).size(18.0).color(pc)).fill(pf).stroke(Stroke::new(1.0, theme::AMBER)).corner_radius(r10)).on_hover_text("Play / pausa (Espacio)").clicked() {
                act_play = true;
            }
            if ui.add_sized([40.0, 40.0], egui::Button::new(RichText::new(crate::icons::SKIP_FORWARD).size(16.0)).corner_radius(r10)).on_hover_text("Siguiente (N)").clicked() {
                act_next = true;
            }
            ui.add_space(8.0);
            ui.label(RichText::new(fmt_time(elapsed)).monospace().size(14.0));
            let frac = if dur > 0.0 { (elapsed / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
            let w = (ui.available_width() - 260.0).max(80.0);
            ui.add(egui::ProgressBar::new(frac).desired_width(w).desired_height(8.0).fill(theme::AMBER));
            ui.label(RichText::new(format!("-{}", fmt_time((dur - elapsed).max(0.0)))).monospace().size(14.0).color(theme::MUTED));
            if waiting {
                ui.label(RichText::new("A LA ESPERA").strong().color(theme::AMBER));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary(ui, "Volver al directo").clicked() {
                    act_back = true;
                }
            });
        });
        ui.add_space(6.0);
        if act_play {
            self.live_play_pause();
        }
        if act_next {
            self.live_next();
        }
        if act_prev {
            self.live_prev();
        }
        if act_back {
            self.mode = Mode::Live;
        }
    }
}
