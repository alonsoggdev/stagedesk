//! Ajustes de MIDI y aplicación de las acciones del pedal.

use super::*;
use stagedeck_project::midi::{self, Action, Binding, MidiMsg, MidiSettings, Trigger, TriggerKind};

impl App {
    pub(crate) fn midi_apply(&mut self) {
        if let Some(h) = &self.midi {
            h.set_ports(self.lib.midi.ports.clone());
            h.set_enabled(self.lib.midi.enabled);
        }
    }

    /// Procesa lo que haya llegado por MIDI y lo que dependa del tiempo (mantener, doble pulsación).
    pub(crate) fn midi_poll(&mut self) {
        let mut msgs: Vec<MidiMsg> = Vec::new();
        if let Some(hub) = &self.midi {
            while let Ok(raw) = hub.rx.try_recv() {
                if let Some(m) = midi::parse(&raw.bytes) {
                    msgs.push(m);
                }
            }
        }
        let now = Instant::now();
        let mut actions: Vec<Action> = Vec::new();
        let mut program: Option<u8> = None;
        for m in msgs {
            self.midi_log.push_back(m.describe());
            while self.midi_log.len() > 6 {
                self.midi_log.pop_front();
            }
            if let Some(i) = self.midi_learn {
                if m.is_down() {
                    if let Some(b) = self.lib.midi.bindings.get_mut(i) {
                        b.trigger = Trigger::from_msg(&m);
                    }
                    self.midi_learn = None;
                    self.touch();
                }
                continue;
            }
            if !self.lib.midi.enabled {
                continue;
            }
            actions.extend(self.pedal.event(&self.lib.midi, &m, now));
            if m.kind == midi::MsgKind::Program && self.lib.midi.program_change_goto {
                program = Some(m.number);
            }
        }
        if self.lib.midi.enabled && self.midi_learn.is_none() {
            actions.extend(self.pedal.tick(&self.lib.midi, now));
        }
        for a in actions {
            self.apply_action(a);
        }
        if let (Some(n), Mode::Live) = (program, self.mode) {
            self.live_goto(n as usize, false);
        }
    }

    pub(crate) fn apply_action(&mut self, a: Action) {
        if self.mode == Mode::Live {
            match a {
                Action::PlayPause => self.live_play_pause(),
                Action::Next => self.live_next(),
                Action::Prev => self.live_prev(),
                Action::Restart => self.live_restart(),
                Action::NextSection => self.live_section(1),
                Action::PrevSection => self.live_section(-1),
                Action::ClickToggle => self.live_click_on = !self.live_click_on,
            }
            return;
        }
        match a {
            Action::PlayPause => self.toggle_play(),
            Action::Restart => self.seek_secs(0.0),
            Action::Next | Action::Prev => {
                let ids: Vec<u64> = self.lib.songs.iter().map(|s| s.id).collect();
                if let Some(i) = self.selected.and_then(|s| ids.iter().position(|x| *x == s)) {
                    let j = if a == Action::Next { i + 1 } else { i.wrapping_sub(1) };
                    if let Some(id) = ids.get(j) {
                        self.select(Some(*id));
                    }
                }
            }
            Action::NextSection | Action::PrevSection => {
                let Some(song) = self.selected.and_then(|id| self.lib.song(id)) else { return };
                let map = song.tempo_map();
                let pos = self.pos_secs();
                let times: Vec<f64> = song.sorted_sections().iter().map(|s| map.time_at_beat(s.beat)).collect();
                let target = if a == Action::NextSection {
                    times.iter().copied().find(|t| *t > pos + 0.25)
                } else {
                    times.iter().rev().copied().find(|t| *t + 1.0 <= pos).or(Some(0.0))
                };
                if let Some(t) = target {
                    self.seek_secs(t);
                }
            }
            Action::ClickToggle => {
                if let Some(id) = self.selected {
                    if let Some(s) = self.lib.song_mut(id) {
                        s.click_on = !s.click_on;
                    }
                    self.touch();
                }
            }
        }
    }

    pub(crate) fn midi_chip(&self) -> (String, Color32) {
        let Some(h) = &self.midi else { return ("MIDI: no disponible".into(), Color32::from_gray(140)) };
        let st = h.status();
        if !self.lib.midi.enabled {
            return ("MIDI desactivado".into(), Color32::from_gray(140));
        }
        let used: Vec<&String> = st.connected.iter().collect();
        if used.is_empty() {
            if self.lib.midi.ports.is_empty() {
                ("MIDI: ninguna entrada".into(), Color32::from_rgb(200, 170, 90))
            } else {
                (format!("MIDI: esperando «{}»", self.lib.midi.ports.join(", ")), Color32::from_rgb(230, 130, 90))
            }
        } else {
            (format!("MIDI ● {}", used.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")), Color32::from_rgb(110, 190, 120))
        }
    }

    pub(crate) fn midi_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_midi;
        let status = self.midi.as_ref().map(|h| h.status()).unwrap_or_default();
        let mut changed = false;
        let mut apply = false;
        let mut learn: Option<usize> = None;
        let mut remove: Option<usize> = None;
        egui::Window::new("MIDI y pedal").open(&mut open).collapsible(false).default_width(760.0).show(ctx, |ui| {
            let m = &mut self.lib.midi;
            changed |= ui.checkbox(&mut m.enabled, "Activar control MIDI").changed();
            apply |= changed;
            ui.add_space(6.0);
            ui.label(RichText::new("Entradas MIDI").strong());
            ui.label(RichText::new("Sin ninguna marcada se usan todas. Si se suelta el cable, se reconecta solo al volver.").weak().small());
            for name in &status.available {
                let connected = status.connected.contains(name);
                let mut on = m.ports.contains(name);
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut on, name).changed() {
                        if on {
                            m.ports.push(name.clone());
                        } else {
                            m.ports.retain(|p| p != name);
                        }
                        changed = true;
                        apply = true;
                    }
                    if connected {
                        ui.label(RichText::new("● conectada").color(Color32::from_rgb(110, 190, 120)));
                    }
                });
            }
            // Entradas elegidas que ahora no están enchufadas
            for name in m.ports.clone() {
                if !status.available.contains(&name) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("○ {name} (desconectada, se reconectará sola)")).color(Color32::from_rgb(230, 130, 90)));
                        if ui.small_button("Quitar").clicked() {
                            m.ports.retain(|p| *p != name);
                            changed = true;
                            apply = true;
                        }
                    });
                }
            }
            if status.available.is_empty() {
                ui.label(RichText::new("No hay entradas MIDI. Conecta el pedal.").weak());
            }
            if let Some(e) = &status.error {
                ui.colored_label(Color32::from_rgb(235, 140, 90), e);
            }
            ui.add_space(6.0);
            ui.label(RichText::new("Última señal").strong());
            if let Some((t, port, bytes)) = &status.last {
                let txt = midi::parse(bytes).map(|m| m.describe()).unwrap_or_else(|| format!("{bytes:?}"));
                ui.label(format!("{txt} · {port} · hace {:.1} s", t.elapsed().as_secs_f32()));
            } else {
                ui.label(RichText::new("Aún no ha llegado nada: pulsa un botón del pedal.").weak());
            }
            ui.separator();

            ui.horizontal(|ui| {
                ui.label(RichText::new("Botones").strong());
                if ui.button("＋ Añadir botón").clicked() {
                    m.bindings.push(Binding {
                        trigger: Trigger { kind: TriggerKind::Note, channel: 0, number: 60 },
                        press: Some(Action::PlayPause),
                        hold: None,
                        double: None,
                    });
                    learn = Some(m.bindings.len() - 1);
                    changed = true;
                }
                if ui.button("Plantilla: pedal de 4 botones (notas 60 a 63)").clicked() {
                    m.bindings = MidiSettings::example_pedal();
                    changed = true;
                }
            });
            if let Some(i) = self.midi_learn {
                ui.colored_label(Color32::from_rgb(240, 190, 60), format!("Pulsa ahora el botón del pedal para el botón {}…", i + 1));
            }
            if m.bindings.is_empty() {
                ui.label(RichText::new("Sin botones. Añade uno y pulsa el botón del pedal para asignarlo.").weak());
            }
            let act_combo = |ui: &mut egui::Ui, id: (&str, usize), val: &mut Option<Action>, allow_none: bool| -> bool {
                let before = *val;
                egui::ComboBox::from_id_salt(id)
                    .selected_text(val.map(|a| a.label()).unwrap_or("—"))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        if allow_none {
                            ui.selectable_value(val, None, "—");
                        }
                        for a in Action::ALL {
                            ui.selectable_value(val, Some(a), a.label());
                        }
                    });
                before != *val
            };
            egui::Grid::new("bindings").num_columns(6).spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
                for h in ["", "Botón", "Pulsar", "Mantener", "Doble pulsación", ""] {
                    ui.label(RichText::new(h).weak());
                }
                ui.end_row();
                for (i, b) in m.bindings.iter_mut().enumerate() {
                    if ui.button("Aprender").on_hover_text("Pulsa luego el botón del pedal").clicked() {
                        learn = Some(i);
                    }
                    ui.label(b.trigger.describe());
                    changed |= act_combo(ui, ("press", i), &mut b.press, true);
                    changed |= act_combo(ui, ("hold", i), &mut b.hold, true);
                    changed |= act_combo(ui, ("dbl", i), &mut b.double, true);
                    if ui.button("✖").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Mantener a partir de");
                changed |= ui.add(egui::DragValue::new(&mut m.hold_ms).range(200..=2000).speed(10.0).suffix(" ms")).changed();
                ui.label("· espera de doble pulsación");
                changed |= ui.add(egui::DragValue::new(&mut m.double_ms).range(150..=800).speed(10.0).suffix(" ms")).changed();
            });
            changed |= ui
                .checkbox(&mut m.program_change_goto, "Un cambio de programa N salta a la canción N+1 de la setlist en directo")
                .changed();
            ui.add_space(4.0);
            ui.label(RichText::new("Con «Doble pulsación» o «Mantener» configurados, la pulsación simple actúa un instante más tarde (al soltar o al acabar la espera).").weak().small());
            if !self.midi_log.is_empty() {
                ui.separator();
                for l in self.midi_log.iter().rev() {
                    ui.label(RichText::new(l).weak().small());
                }
            }
        });
        self.show_midi = open;
        if let Some(i) = remove {
            if i < self.lib.midi.bindings.len() {
                self.lib.midi.bindings.remove(i);
            }
            self.midi_learn = None;
            changed = true;
        }
        if let Some(i) = learn {
            self.midi_learn = Some(i);
        }
        if !open {
            self.midi_learn = None;
        }
        if changed {
            self.touch();
        }
        if apply {
            self.midi_apply();
        }
    }
}
