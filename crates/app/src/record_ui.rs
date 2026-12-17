//! Grabación multipista del directo: botón, indicador y avisos.
//!
//! El grabador (`stagedeck_engine::recorder`) va por su cuenta: su propio hilo y su propio flujo de entrada.
//! Aquí solo se le dan órdenes (empezar, parar) y se leen sus contadores; nada de esto toca el reproductor,
//! así que un fallo al grabar no puede parar ni estropear el directo.

use super::*;
use stagedeck_engine::recorder::{self, Recorder, RecorderOptions, State};

/// Lo que se ve del grabador en este fotograma.
pub(crate) struct RecView {
    pub state: State,
    pub secs: f64,
    pub channels: u32,
    pub problem: bool,
    pub message: String,
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) enum RecAction {
    None,
    Start,
    AskStop,
}

pub(crate) fn fmt_rec_time(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    format!("{}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
}

/// Entrada con la que grabar: la elegida a mano, o la que corresponde al dispositivo de salida.
pub(crate) fn input_for(audio: &stagedeck_project::AudioSettings) -> Option<String> {
    if !audio.record_device.trim().is_empty() {
        Some(audio.record_device.clone())
    } else if !audio.device.trim().is_empty() {
        Some(audio.device.clone())
    } else {
        None
    }
}

impl App {
    /// ¿Hay una grabación en curso (o cerrándose)?
    pub(crate) fn rec_active(&self) -> bool {
        self.rec.is_some()
    }

    pub(crate) fn rec_view(&self) -> Option<RecView> {
        let r = self.rec.as_ref()?;
        let st = &r.status;
        Some(RecView {
            state: st.state(),
            secs: st.seconds(),
            channels: st.channels.load(Relaxed),
            problem: st.has_problem(),
            message: st.message(),
        })
    }

    pub(crate) fn rec_start(&mut self, title: &str) {
        self.rec_start_in(data_dir().join("Grabaciones"), title);
    }

    pub(crate) fn rec_start_in(&mut self, root: PathBuf, title: &str) {
        if self.rec.is_some() {
            return;
        }
        let opts = RecorderOptions { host: None, device: input_for(&self.lib.audio), rate: self.lib.audio.rate, root, title: title.to_string() };
        match Recorder::start(opts) {
            Ok(r) => self.rec = Some(r),
            Err(e) => self.notice = Some(format!("No se pudo empezar a grabar (el directo sigue igual): {e:#}")),
        }
    }

    /// Se llama en cada paso de la app: recoge la grabación cuando termina y avisa de cómo ha ido.
    pub(crate) fn rec_poll(&mut self) {
        let Some(r) = &self.rec else { return };
        if !r.is_finished() {
            return;
        }
        let Some(mut r) = self.rec.take() else { return };
        r.stop_and_wait(Duration::from_secs(1));
        let st = &r.status;
        let dir = st.dir();
        let msg = st.message();
        let secs = st.seconds();
        self.rec_confirm = false;
        self.notice = Some(match st.state() {
            State::Failed if dir.as_os_str().is_empty() => format!("No se pudo grabar: {msg} El directo sigue igual."),
            State::Failed => format!("La grabación se interrumpió: {msg} Lo grabado hasta ahora está en {}", dir.display()),
            _ => {
                let mut t = format!("Grabación guardada ({}) en {}", fmt_rec_time(secs), dir.display());
                if st.lost_frames.load(Relaxed) > 0 || st.gap_frames.load(Relaxed) > 0 || st.dead_channels.load(Relaxed) > 0 {
                    t.push_str(&format!(". Avisos: {msg}"));
                }
                t
            }
        });
    }

    /// Para la grabación y espera un poco a que cierre los archivos (al cerrar la app). Nunca se cuelga.
    pub(crate) fn rec_shutdown(&mut self) {
        if let Some(mut r) = self.rec.take() {
            r.stop_and_wait(Duration::from_secs(5));
        }
    }

    /// Confirmación de parada (se puede pedir desde el directo o desde la barra superior).
    pub(crate) fn rec_dialogs(&mut self, ctx: &egui::Context) {
        if self.rec.is_none() {
            self.rec_confirm = false;
            return;
        }
        if !self.rec_confirm {
            return;
        }
        let mut stop = false;
        let mut keep = false;
        egui::Window::new("¿Parar la grabación?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("Se cerrarán los archivos con lo grabado hasta ahora. Si vuelves a grabar, se empieza una grabación nueva.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Sí, parar").color(theme::DANGER)).clicked() {
                        stop = true;
                    }
                    if ui.button("Seguir grabando").clicked() {
                        keep = true;
                    }
                });
            });
        if stop {
            if let Some(r) = &self.rec {
                r.request_stop();
            }
            self.rec_confirm = false;
        }
        if keep {
            self.rec_confirm = false;
        }
    }

    /// Botón y estado de la grabación para la cabecera del directo.
    pub(crate) fn rec_controls(&mut self, ui: &mut egui::Ui) -> RecAction {
        let mut act = RecAction::None;
        match self.rec_view() {
            None => {
                if theme::secondary(ui, "● Grabar el directo")
                    .on_hover_text("Graba todos los canales de entrada de la mesa, uno por archivo, en la carpeta Grabaciones/ con el nombre de la setlist")
                    .clicked()
                {
                    act = RecAction::Start;
                }
            }
            Some(v) => {
                ui.ctx().request_repaint_after(Duration::from_millis(500));
                match v.state {
                    State::Starting => {
                        ui.spinner();
                        ui.label(RichText::new("Abriendo la entrada de audio…").color(theme::MUTED));
                    }
                    State::Recording | State::Reconnecting => {
                        let reconnecting = v.state == State::Reconnecting;
                        if ui.add(egui::Button::new(RichText::new("■ Parar").strong().color(Color32::WHITE)).fill(theme::DANGER)).clicked() {
                            act = RecAction::AskStop;
                        }
                        let col = if reconnecting { theme::AMBER } else { theme::DANGER };
                        ui.label(RichText::new(format!("REC {} · {} canales", fmt_rec_time(v.secs), v.channels)).monospace().strong().color(col));
                        if v.problem || reconnecting {
                            // Una sola línea (se recorta si no cabe) para no descuadrar la cabecera del directo.
                            let t = format!("{} {}", crate::icons::WARNING, v.message);
                            ui.add(egui::Label::new(RichText::new(t.clone()).size(12.0).color(theme::AMBER)).truncate()).on_hover_text(t);
                        }
                    }
                    State::Stopping | State::Stopped => {
                        ui.spinner();
                        ui.label(RichText::new("Guardando la grabación…").color(theme::MUTED));
                    }
                    State::Failed => {
                        let t = format!("{} {}", crate::icons::WARNING, v.message);
                        ui.add(egui::Label::new(RichText::new(t.clone()).color(theme::DANGER)).truncate()).on_hover_text(t);
                    }
                }
            }
        }
        act
    }

    /// Indicador fijo en la barra superior mientras se graba (también fuera de la pantalla de directo).
    pub(crate) fn rec_chip(&mut self, ui: &mut egui::Ui) {
        let Some(v) = self.rec_view() else { return };
        if !matches!(v.state, State::Recording | State::Reconnecting) {
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let col = if v.state == State::Reconnecting || v.problem { theme::AMBER } else { theme::DANGER };
        let r = ui
            .add(egui::Label::new(RichText::new(format!("● REC {}", fmt_rec_time(v.secs))).monospace().strong().color(col)).sense(Sense::click()))
            .on_hover_text("Grabando el directo. Clic para parar");
        if r.clicked() {
            self.rec_confirm = true;
        }
    }

    /// Aplica lo que se ha pedido en los botones.
    pub(crate) fn rec_apply(&mut self, act: RecAction, title: &str) {
        match act {
            RecAction::None => {}
            RecAction::Start => self.rec_start(title),
            RecAction::AskStop => self.rec_confirm = true,
        }
    }

    pub(crate) fn refresh_input_names(&mut self) {
        self.input_names = recorder::input_names(None);
    }
}

/// Selector de la entrada de audio con la que grabar (en los ajustes de audio). Devuelve si ha cambiado.
pub(crate) fn input_picker(ui: &mut egui::Ui, record_device: &mut String, names: &[String]) -> bool {
    let current = if record_device.is_empty() { "Automática (la de la mesa)".to_string() } else { record_device.clone() };
    let mut changed = false;
    egui::ComboBox::from_id_salt("rec_dev").selected_text(current).width(260.0).show_ui(ui, |ui| {
        changed |= ui.selectable_value(record_device, String::new(), "Automática (la de la mesa)").changed();
        for n in names {
            changed |= ui.selectable_value(record_device, n.clone(), n).changed();
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use stagedeck_project::AudioSettings;

    #[test]
    fn tiempo_de_grabacion() {
        assert_eq!(fmt_rec_time(0.0), "0:00:00");
        assert_eq!(fmt_rec_time(3_725.9), "1:02:05");
        assert_eq!(fmt_rec_time(-3.0), "0:00:00");
    }

    #[test]
    fn la_entrada_elegida_manda_sobre_la_de_la_mesa() {
        let mut a = AudioSettings::default();
        assert_eq!(input_for(&a), None);
        a.device = "X18/XR18".into();
        assert_eq!(input_for(&a).as_deref(), Some("X18/XR18"));
        a.record_device = "Line (X-AIR USB)".into();
        assert_eq!(input_for(&a).as_deref(), Some("Line (X-AIR USB)"));
        a.record_device = "   ".into();
        assert_eq!(input_for(&a).as_deref(), Some("X18/XR18"));
    }
}
