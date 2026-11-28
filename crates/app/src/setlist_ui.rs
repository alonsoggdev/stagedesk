//! Editor de setlists y sus transiciones.

use super::*;
use stagedeck_project::{SetItem, Setlist, TransKind, Transition};

impl App {
    /// Lista de setlists en el panel izquierdo.
    pub(crate) fn sets_bank(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading("Setlists");
        ui.add_space(4.0);
        if ui.button("＋ Nueva setlist").clicked() {
            let id = self.lib.add_setlist(Setlist::default());
            self.selected_set = Some(id);
            self.touch();
        }
        ui.separator();
        let mut clicked = None;
        let mut del = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for sl in &self.lib.setlists {
                let sel = self.selected_set == Some(sl.id);
                let r = ui.selectable_label(sel, format!("{}  ·  {} canciones", sl.name, sl.items.len()));
                if r.clicked() {
                    clicked = Some(sl.id);
                }
                r.context_menu(|ui| {
                    if ui.button("Borrar").clicked() {
                        del = Some(sl.id);
                        ui.close();
                    }
                });
            }
            if self.lib.setlists.is_empty() {
                ui.label(RichText::new("Aún no hay setlists.").weak());
            }
        });
        if let Some(id) = clicked {
            self.selected_set = Some(id);
        }
        if let Some(id) = del {
            self.lib.remove_setlist(id);
            if self.selected_set == Some(id) {
                self.selected_set = self.lib.setlists.first().map(|s| s.id);
            }
            self.touch();
        }
    }

    pub(crate) fn setlist_editor(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.selected_set else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.heading("Crea una setlist en el panel de la izquierda");
            });
            return;
        };
        let Some(orig) = self.lib.setlist(id).cloned() else { return };
        let mut sl = orig.clone();
        let songs: Vec<(u64, String)> = self.lib.songs.iter().map(|s| (s.id, s.name.clone())).collect();
        let mut live_from: Option<(usize, bool)> = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Nombre");
                ui.add(egui::TextEdit::singleline(&mut sl.name).desired_width(280.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let enabled = !sl.items.is_empty();
                    if ui
                        .add_enabled(enabled, egui::Button::new(RichText::new("▶ Tocar en directo").size(16.0)))
                        .on_hover_text("Abre la pantalla de directo con esta setlist")
                        .clicked()
                    {
                        live_from = Some((0, false));
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading("Canciones");
                ui.menu_button("＋ Añadir canción", |ui| {
                    if songs.is_empty() {
                        ui.label("No hay canciones en el banco");
                    }
                    for (sid, name) in &songs {
                        if ui.button(name).clicked() {
                            sl.items.push(SetItem { song_id: *sid, transition: Transition::default() });
                            ui.close();
                        }
                    }
                });
            });
            ui.label(
                RichText::new("La transición de cada fila dice cómo se pasa de esa canción a la siguiente.").weak().small(),
            );
            ui.add_space(4.0);

            let n = sl.items.len();
            let mut remove = None;
            let mut swap: Option<(usize, usize)> = None;
            egui::Grid::new("setitems").num_columns(6).spacing([10.0, 8.0]).striped(true).show(ui, |ui| {
                for h in ["#", "Canción", "Transición a la siguiente", "", "Orden", ""] {
                    ui.label(RichText::new(h).weak());
                }
                ui.end_row();
                for (i, it) in sl.items.iter_mut().enumerate() {
                    ui.label(format!("{}", i + 1));
                    let cur_name = songs.iter().find(|(sid, _)| *sid == it.song_id).map(|x| x.1.clone()).unwrap_or("(borrada)".into());
                    egui::ComboBox::from_id_salt(("song", i)).selected_text(cur_name).width(200.0).show_ui(ui, |ui| {
                        for (sid, name) in &songs {
                            ui.selectable_value(&mut it.song_id, *sid, name);
                        }
                    });
                    if i + 1 < n {
                        let before = it.transition.kind;
                        egui::ComboBox::from_id_salt(("trans", i))
                            .selected_text(it.transition.kind.label())
                            .width(210.0)
                            .show_ui(ui, |ui| {
                                for k in TransKind::ALL {
                                    ui.selectable_value(&mut it.transition.kind, k, k.label());
                                }
                            });
                        if it.transition.kind != before {
                            it.transition = Transition::with_kind(it.transition.kind);
                        }
                        ui.horizontal(|ui| match it.transition.kind {
                            TransKind::Cut => {
                                ui.add(egui::DragValue::new(&mut it.transition.bars).range(-32.0..=32.0).speed(0.25).suffix(" compases"))
                                    .on_hover_text("0 = justo al final. Negativo: la siguiente entra antes y se corta la anterior. Positivo: silencio entre las dos.");
                            }
                            TransKind::Crossfade | TransKind::Tail => {
                                ui.add(egui::DragValue::new(&mut it.transition.bars).range(0.0..=32.0).speed(0.25).suffix(" compases"))
                                    .on_hover_text("Cuántos compases antes del final entra la siguiente");
                            }
                            TransKind::TempoBridge => {
                                ui.add(egui::DragValue::new(&mut it.transition.bars).range(1.0..=32.0).speed(0.25).suffix(" compases"))
                                    .on_hover_text("En cuántos compases finales el tempo se acerca al de la siguiente");
                            }
                            TransKind::Fade => {
                                ui.add(egui::DragValue::new(&mut it.transition.secs).range(0.5..=60.0).speed(0.1).suffix(" s"));
                            }
                            TransKind::Pause => {
                                ui.label(RichText::new("espera play / pedal").weak());
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.button("▲").clicked() && i > 0 {
                                swap = Some((i, i - 1));
                            }
                            if ui.button("▼").clicked() {
                                swap = Some((i, i + 1));
                            }
                        });
                    } else {
                        ui.label(RichText::new("última canción").weak());
                        ui.label("");
                        ui.horizontal(|ui| {
                            if ui.button("▲").clicked() && i > 0 {
                                swap = Some((i, i - 1));
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        if i + 1 < n && ui.button("▶ Probar").on_hover_text("Toca el final de esta canción y el principio de la siguiente").clicked() {
                            live_from = Some((i, true));
                        }
                        if ui.button("✖").on_hover_text("Quitar de la setlist").clicked() {
                            remove = Some(i);
                        }
                    });
                    ui.end_row();
                }
            });
            if let Some((a, b)) = swap {
                if b < sl.items.len() {
                    // Mover una canción lleva consigo su transición.
                    sl.items.swap(a, b);
                }
            }
            if let Some(i) = remove {
                sl.items.remove(i);
            }
            if sl.items.is_empty() {
                ui.label(RichText::new("La setlist está vacía. Usa «Añadir canción».").weak());
            }
        });

        if sl != orig {
            if let Some(slot) = self.lib.setlist_mut(id) {
                *slot = sl;
            }
            self.touch();
        }
        if let Some((idx, test)) = live_from {
            if test {
                self.enter_live(id, idx, true, Some(8.0));
            } else {
                self.enter_live(id, idx, false, None);
            }
        }
    }
}
