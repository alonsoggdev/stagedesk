//! Escena de mesa de cada canción: capturar, comparar, enviar, importar y exportar.

use super::*;
use crate::theme;
use stagedeck_project::scene::{Group, Scene, SceneValue};
use stagedeck_xair::Arg;

pub fn to_value(a: &Arg) -> Option<SceneValue> {
    match a {
        Arg::F(v) => Some(SceneValue::F(*v)),
        Arg::I(v) => Some(SceneValue::I(*v)),
        Arg::S(v) => Some(SceneValue::S(v.clone())),
        Arg::B(_) => None,
    }
}

pub fn to_arg(v: &SceneValue) -> Arg {
    match v {
        SceneValue::F(x) => Arg::F(*x),
        SceneValue::I(x) => Arg::I(*x),
        SceneValue::S(x) => Arg::S(x.clone()),
    }
}

pub type Snapshot = HashMap<String, SceneValue>;

#[derive(Default)]
pub struct SceneAct {
    pub send: bool,
}

/// Sección «Escena de la mesa» del editor de canción.
pub fn scene_editor(ui: &mut egui::Ui, s: &mut Song, connected: bool, snap: Option<&Snapshot>, notice: &mut Option<String>) -> SceneAct {
    let mut act = SceneAct::default();
    ui.horizontal(|ui| {
        theme::caps(ui, "Escena de la mesa");
        ui.label(RichText::new("el estado de la XR18 para esta canción").size(12.0).color(theme::MUTED));
    });
    let capture = |sc: &mut Scene| {
        if let Some(snap) = snap {
            sc.capture(snap.iter().map(|(a, v)| (a.clone(), v.clone())));
        }
    };
    let mut remove_scene = false;
    match s.scene.as_mut() {
        None => {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(connected, egui::Button::new("Capturar la escena desde la mesa"))
                    .on_hover_text("Guarda con esta canción cómo está la mesa ahora mismo")
                    .clicked()
                {
                    let mut sc = Scene { name: s.name.clone(), ..Default::default() };
                    capture(&mut sc);
                    s.scene = Some(sc);
                }
                if ui.button("Importar escena…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Escena StageDeck", &["json"]).pick_file() {
                        match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| Scene::from_json(&t)) {
                            Ok(sc) => s.scene = Some(sc),
                            Err(e) => *notice = Some(e),
                        }
                    }
                }
            });
            if !connected {
                ui.label(RichText::new("Conecta la mesa (botón «Mesa XR18») para poder capturar su estado.").weak().small());
            }
        }
        Some(sc) => {
            ui.horizontal(|ui| {
                ui.label("Nombre");
                ui.add(egui::TextEdit::singleline(&mut sc.name).desired_width(200.0));
                ui.label(RichText::new(format!("{} valores guardados", sc.values.len())).weak());
            });
            ui.checkbox(&mut s.scene_auto, "Enviar automáticamente a la mesa al empezar esta canción en directo");
            ui.collapsing("Qué incluye la escena", |ui| {
                for g in Group::ALL {
                    let mut on = sc.includes(g);
                    if ui.checkbox(&mut on, g.label()).changed() {
                        sc.set_group(g, on);
                    }
                }
                ui.label(RichText::new("Los cambios de familias se aplican al capturar de nuevo.").weak().small());
            });
            let mut do_capture = false;
            let mut remove = false;
            ui.horizontal(|ui| {
                if ui.add_enabled(connected, egui::Button::new("Actualizar desde la mesa")).on_hover_text("Vuelve a capturar el estado actual").clicked() {
                    do_capture = true;
                }
                if ui.add_enabled(connected, egui::Button::new("Enviar a la mesa ahora")).clicked() {
                    act.send = true;
                }
                if ui.button("Exportar…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Escena StageDeck", &["json"]).set_file_name(format!("{}.json", sc.name)).save_file() {
                        if let Err(e) = std::fs::write(&p, sc.to_json()) {
                            *notice = Some(format!("No se pudo exportar: {e}"));
                        }
                    }
                }
                if ui.button("Quitar escena").clicked() {
                    remove = true;
                }
            });
            if do_capture {
                capture(sc);
            }
            if let (true, Some(snap)) = (connected, snap) {
                let diffs = sc.diff(|a| snap.get(a).cloned());
                if diffs.is_empty() {
                    ui.label(RichText::new(format!("{} La mesa está igual que la escena.", crate::icons::CHECK)).color(theme::OK));
                } else {
                    ui.collapsing(format!("{} diferencias con la mesa ahora", diffs.len()), |ui| {
                        for d in diffs.iter().take(40) {
                            let cur = d.current.as_ref().map(|c| format!("{c:?}")).unwrap_or("sin leer".into());
                            ui.label(RichText::new(format!("{}   escena {:?}   mesa {}", d.addr, d.scene, cur)).monospace().size(10.0));
                        }
                        if diffs.len() > 40 {
                            ui.label(format!("… y {} más", diffs.len() - 40));
                        }
                    });
                }
            }
            if remove {
                remove_scene = true;
            }
        }
    }
    if remove_scene {
        s.scene = None;
    }
    act
}

impl App {
    /// Envía a la mesa la escena de la canción. Devuelve cuántos valores se mandan.
    pub(crate) fn send_scene(&mut self, song_id: u64) -> Result<usize, String> {
        let Some(m) = &self.xair else { return Err("La mesa no está activada".into()) };
        if m.status() != stagedeck_xair::Status::Connected {
            return Err("La mesa no está conectada".into());
        }
        let Some(sc) = self.lib.song(song_id).and_then(|s| s.scene.as_ref()) else { return Err("Esta canción no tiene escena".into()) };
        let items: Vec<(String, Arg)> = sc.to_send().into_iter().map(|(a, v)| (a, to_arg(&v))).collect();
        let n = items.len();
        m.apply(items);
        Ok(n)
    }

    pub(crate) fn xr_snapshot(&self) -> (bool, Option<Snapshot>) {
        let Some(m) = &self.xair else { return (false, None) };
        let connected = m.status() == stagedeck_xair::Status::Connected;
        let snap = m.with_state(|st| st.params.iter().filter_map(|(a, v)| to_value(v).map(|x| (a.clone(), x))).collect::<Snapshot>());
        (connected, snap)
    }
}
