//! Editor de setlists y sus transiciones.

use super::*;
use crate::theme;
use stagedeck_project::{AfterSong, SetItem, Setlist};

impl App {
    /// Lista de setlists en el panel izquierdo.
    pub(crate) fn sets_bank(&mut self, ui: &mut egui::Ui) {
        let nb = egui::Button::new(RichText::new("+ Nueva setlist").strong().color(theme::ON_AMBER))
            .fill(theme::AMBER)
            .corner_radius(egui::CornerRadius::same(theme::R_FIELD));
        if ui.add_sized([ui.available_width(), 34.0], nb).clicked() {
            let id = self.lib.add_setlist(Setlist::default());
            self.selected_set = Some(id);
            self.touch();
        }
        ui.add_space(4.0);
        let mut clicked = None;
        let mut del = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for sl in &self.lib.setlists {
                let sel = self.selected_set == Some(sl.id);
                let r = theme::list_row(ui, sel, &sl.name, &format!("{} canciones", sl.items.len()));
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
                ui.add(egui::TextEdit::singleline(&mut sl.name).font(theme::display(28.0)).desired_width(320.0).frame(egui::Frame::NONE).text_color(theme::TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let enabled = !sl.items.is_empty();
                    if ui
                        .add_enabled(enabled, egui::Button::new(RichText::new(format!("{} Tocar en directo", crate::icons::PLAY)).size(15.0).strong().color(Color32::WHITE)).fill(theme::DANGER).corner_radius(egui::CornerRadius::same(10)).min_size(egui::vec2(0.0, 38.0)))
                        .on_hover_text("Abre la pantalla de directo con esta setlist")
                        .clicked()
                    {
                        live_from = Some((0, false));
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                theme::caps(ui, "Canciones");
                ui.menu_button("+ Añadir canción", |ui| {
                    if songs.is_empty() {
                        ui.label("No hay canciones en el banco");
                    }
                    for (sid, name) in &songs {
                        if ui.button(name).clicked() {
                            sl.items.push(SetItem::new(*sid));
                            ui.close();
                        }
                    }
                });
                if theme::secondary(ui, "+ Canción guía").on_hover_text("Una canción sin pistas, solo como guía en el concierto: al llegar a ella, espera tu señal").clicked() {
                    sl.items.push(SetItem::new_guide("Canción guía"));
                }
            });
            ui.label(
                RichText::new("El botón de cada fila elige qué pasa al terminar esa canción: esperar tu señal o seguir sola.").weak().small(),
            );
            ui.add_space(4.0);

            let n = sl.items.len();
            let mut remove = None;
            let mut swap: Option<(usize, usize)> = None;
            egui::Grid::new("setitems").num_columns(6).spacing([10.0, 8.0]).striped(true).show(ui, |ui| {
                for h in ["#", "Canción", "Al terminar", "", "Orden", ""] {
                    ui.label(RichText::new(h).weak());
                }
                ui.end_row();
                for (i, it) in sl.items.iter_mut().enumerate() {
                    ui.label(format!("{}", i + 1));
                    if let Some(g) = it.guide.as_mut() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("GUÍA").small().strong().color(theme::VIOLET)).on_hover_text("Canción de guía: sin pistas, solo un aviso en el concierto");
                            ui.add(egui::TextEdit::singleline(&mut g.name).desired_width(120.0).hint_text("Nombre"));
                            ui.add(egui::DragValue::new(&mut g.bpm).range(0.0..=300.0).speed(0.5).suffix(" bpm")).on_hover_text("Tempo orientativo (0 = sin indicar)");
                            ui.add(egui::DragValue::new(&mut g.bars).range(0..=999).suffix(" compases")).on_hover_text("Duración: al dar a play suena solo el metrónomo ese tiempo (0 = sin duración, solo aviso)");
                            ui.add(egui::DragValue::new(&mut g.beats_per_bar).range(0..=16).custom_formatter(|v, _| if v < 1.0 { "4/4".into() } else { format!("{v:.0}/4") }).speed(0.1)).on_hover_text("Tiempos por compás del metrónomo");
                            if g.bars > 0 {
                                ui.label(RichText::new(format!("{:.0} s", g.secs())).weak());
                            }
                            ui.add(egui::TextEdit::singleline(&mut g.notes).desired_width(120.0).hint_text("Notas"));
                        });
                    } else {
                        let cur_name = songs.iter().find(|(sid, _)| *sid == it.song_id).map(|x| x.1.clone()).unwrap_or("(borrada)".into());
                        egui::ComboBox::from_id_salt(("song", i)).selected_text(cur_name).width(200.0).show_ui(ui, |ui| {
                            for (sid, name) in &songs {
                                ui.selectable_value(&mut it.song_id, *sid, name);
                            }
                        });
                    }
                    let tip = match it.after_song {
                        AfterSong::Wait => "Al acabar esta canción todo se detiene hasta que des a play o pises el pedal. Pulsa para que siga sola.",
                        AfterSong::Continue => "Al acabar esta canción la siguiente empieza sola. Pulsa para que espere tu señal.",
                    };
                    if it.is_guide() && i + 1 < n {
                        ui.label(RichText::new(format!("{} Espera tu señal", crate::icons::PAUSE)).color(theme::CYAN));
                    } else if i + 1 < n {
                        let wait = it.after_song == AfterSong::Wait;
                        let (icon, col) = if wait { (format!("{} ", crate::icons::PAUSE), theme::CYAN) } else { (format!("{} ", crate::icons::SKIP_FORWARD), theme::MUTED) };
                        let pill = egui::Button::new(RichText::new(format!("{icon}{}", it.after_song.label())).strong().color(col))
                            .fill(if wait { theme::CYAN.gamma_multiply(0.15) } else { Color32::TRANSPARENT })
                            .stroke(Stroke::new(1.0, if wait { theme::CYAN } else { theme::LINE }))
                            .corner_radius(egui::CornerRadius::same(99));
                        if ui.add(pill).on_hover_text(tip).clicked() {
                            it.after_song = it.after_song.toggled();
                        }
                    } else {
                        ui.label(RichText::new("última canción").weak());
                    }
                    ui.horizontal(|ui| {
                        if theme::icon_button(ui, crate::icons::CARET_UP, false, theme::AMBER, "Subir una posición").clicked() && i > 0 {
                            swap = Some((i, i - 1));
                        }
                        if i + 1 < n && theme::icon_button(ui, crate::icons::CARET_DOWN, false, theme::AMBER, "Bajar una posición").clicked() {
                            swap = Some((i, i + 1));
                        }
                    });
                    ui.horizontal(|ui| {
                        if i + 1 < n && ui.button(format!("{} Probar", crate::icons::PLAY)).on_hover_text("Toca el final de esta canción y el principio de la siguiente, como saldrá en directo").clicked() {
                            live_from = Some((i, true));
                        }
                        if theme::icon_button(ui, crate::icons::X, false, theme::DANGER, "Quitar de la setlist (no borra la canción)").clicked() {
                            remove = Some(i);
                        }
                    });
                    ui.end_row();
                }
            });
            if let Some((a, b)) = swap {
                if b < sl.items.len() {
                    // Mover una canción lleva consigo su opción.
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
