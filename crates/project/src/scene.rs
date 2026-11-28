//! Escenas de mesa: una foto de los parámetros de la XR18 que se guarda con la canción
//! y se envía a la mesa al cargarla.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum SceneValue {
    F(f32),
    I(i32),
    S(String),
}

impl SceneValue {
    pub fn same(&self, other: &SceneValue) -> bool {
        match (self, other) {
            (SceneValue::F(a), SceneValue::F(b)) => (a - b).abs() < 0.01,
            (SceneValue::I(a), SceneValue::I(b)) => a == b,
            (SceneValue::S(a), SceneValue::S(b)) => a == b,
            (SceneValue::F(a), SceneValue::I(b)) | (SceneValue::I(b), SceneValue::F(a)) => (a - *b as f32).abs() < 0.01,
            _ => false,
        }
    }
}

/// Familias de parámetros que se pueden incluir o no en una escena.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Levels,
    Sends,
    Eq,
    Gate,
    Dyn,
    Names,
    Input,
    PreampGain,
    Phantom,
    Dca,
    Fx,
}

impl Group {
    pub const ALL: [Group; 11] = [
        Group::Levels,
        Group::Sends,
        Group::Eq,
        Group::Gate,
        Group::Dyn,
        Group::Names,
        Group::Input,
        Group::PreampGain,
        Group::Phantom,
        Group::Dca,
        Group::Fx,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Levels => "Faders, mutes y panorama",
            Group::Sends => "Envíos a buses y FX",
            Group::Eq => "Ecualizador",
            Group::Gate => "Puertas",
            Group::Dyn => "Compresores",
            Group::Names => "Nombres y colores",
            Group::Input => "Filtro de graves y entradas",
            Group::PreampGain => "Ganancia de los previos",
            Group::Phantom => "Alimentación fantasma +48 V",
            Group::Dca => "DCA y grupos de mute",
            Group::Fx => "Efectos",
        }
    }

    /// Lo que conviene que esté activado de entrada. Ganancia de previos y +48 V se dejan fuera:
    /// cambiarlos al cargar una canción puede dar sustos (o dañar un micro de cinta).
    pub fn default_on(self) -> bool {
        !matches!(self, Group::PreampGain | Group::Phantom)
    }
}

/// A qué familia pertenece una dirección OSC de la mesa.
pub fn group_of(addr: &str) -> Option<Group> {
    let tail = addr.rsplit('/').next().unwrap_or("");
    if addr.starts_with("/headamp/") {
        return Some(if tail == "phantom" { Group::Phantom } else { Group::PreampGain });
    }
    if addr.starts_with("/fx/") {
        return Some(Group::Fx);
    }
    if addr.starts_with("/dca/") || addr.starts_with("/config/mute/") || addr.contains("/grp/") {
        return Some(Group::Dca);
    }
    if addr.contains("/eq/") {
        return Some(Group::Eq);
    }
    if addr.contains("/gate/") {
        return Some(Group::Gate);
    }
    if addr.contains("/dyn/") {
        return Some(Group::Dyn);
    }
    if addr.contains("/config/name") || addr.contains("/config/color") || addr.contains("/config/icon") {
        return Some(Group::Names);
    }
    if addr.contains("/preamp/") || addr.contains("/insert/") || addr.contains("/config/insrc") {
        return Some(Group::Input);
    }
    if addr.contains("/mix/") {
        // /ch/01/mix/03/level es un envío; /ch/01/mix/fader|on|pan|lr son niveles.
        let parts: Vec<&str> = addr.split('/').collect();
        let is_send = parts.windows(2).any(|w| w[0] == "mix" && w[1].len() == 2 && w[1].chars().all(|c| c.is_ascii_digit()));
        return Some(if is_send { Group::Sends } else { Group::Levels });
    }
    None
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Scene {
    pub name: String,
    /// Familias incluidas.
    pub groups: Vec<Group>,
    pub values: BTreeMap<String, SceneValue>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            name: "Escena".into(),
            groups: Group::ALL.iter().copied().filter(|g| g.default_on()).collect(),
            values: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diff {
    pub addr: String,
    pub scene: SceneValue,
    pub current: Option<SceneValue>,
}

impl Scene {
    pub fn includes(&self, g: Group) -> bool {
        self.groups.contains(&g)
    }

    pub fn set_group(&mut self, g: Group, on: bool) {
        self.groups.retain(|x| *x != g);
        if on {
            self.groups.push(g);
            self.groups.sort();
        }
    }

    /// Guarda los valores actuales de la mesa, sin lo que quede fuera de las familias elegidas.
    pub fn capture(&mut self, current: impl Iterator<Item = (String, SceneValue)>) {
        self.values.clear();
        for (addr, v) in current {
            if let Some(g) = group_of(&addr) {
                if self.includes(g) {
                    self.values.insert(addr, v);
                }
            }
        }
    }

    /// Lo que hay que enviar a la mesa al cargar la escena (solo las familias incluidas).
    pub fn to_send(&self) -> Vec<(String, SceneValue)> {
        self.values
            .iter()
            .filter(|(a, _)| group_of(a).map(|g| self.includes(g)).unwrap_or(false))
            .map(|(a, v)| (a.clone(), v.clone()))
            .collect()
    }

    /// Diferencias entre la escena y el estado actual de la mesa.
    pub fn diff(&self, current: impl Fn(&str) -> Option<SceneValue>) -> Vec<Diff> {
        self.to_send()
            .into_iter()
            .filter_map(|(addr, v)| {
                let cur = current(&addr);
                match &cur {
                    Some(c) if c.same(&v) => None,
                    _ => Some(Diff { addr, scene: v, current: cur }),
                }
            })
            .collect()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Scene, String> {
        serde_json::from_str(text).map_err(|e| format!("No es una escena válida: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer_state() -> Vec<(String, SceneValue)> {
        vec![
            ("/ch/01/mix/fader".into(), SceneValue::F(0.75)),
            ("/ch/01/mix/on".into(), SceneValue::I(1)),
            ("/ch/01/mix/03/level".into(), SceneValue::F(0.5)),
            ("/ch/01/eq/2/g".into(), SceneValue::F(0.6)),
            ("/ch/01/gate/thr".into(), SceneValue::F(0.2)),
            ("/ch/01/dyn/ratio".into(), SceneValue::I(4)),
            ("/ch/01/config/name".into(), SceneValue::S("Bombo".into())),
            ("/headamp/01/gain".into(), SceneValue::F(0.4)),
            ("/headamp/01/phantom".into(), SceneValue::I(1)),
            ("/dca/1/fader".into(), SceneValue::F(0.7)),
            ("/config/mute/2".into(), SceneValue::I(0)),
            ("/fx/1/par/03".into(), SceneValue::F(0.3)),
            ("/lr/mix/fader".into(), SceneValue::F(0.8)),
            ("/xinfo".into(), SceneValue::S("x".into())),
        ]
    }

    #[test]
    fn cada_direccion_va_a_su_familia() {
        assert_eq!(group_of("/ch/01/mix/fader"), Some(Group::Levels));
        assert_eq!(group_of("/ch/01/mix/on"), Some(Group::Levels));
        assert_eq!(group_of("/lr/mix/fader"), Some(Group::Levels));
        assert_eq!(group_of("/ch/01/mix/03/level"), Some(Group::Sends));
        assert_eq!(group_of("/bus/2/eq/1/f"), Some(Group::Eq));
        assert_eq!(group_of("/ch/09/gate/thr"), Some(Group::Gate));
        assert_eq!(group_of("/ch/09/dyn/ratio"), Some(Group::Dyn));
        assert_eq!(group_of("/ch/09/config/name"), Some(Group::Names));
        assert_eq!(group_of("/ch/09/preamp/hpf"), Some(Group::Input));
        assert_eq!(group_of("/headamp/09/gain"), Some(Group::PreampGain));
        assert_eq!(group_of("/headamp/09/phantom"), Some(Group::Phantom));
        assert_eq!(group_of("/dca/3/on"), Some(Group::Dca));
        assert_eq!(group_of("/config/mute/1"), Some(Group::Dca));
        assert_eq!(group_of("/ch/01/grp/dca"), Some(Group::Dca));
        assert_eq!(group_of("/fx/2/type"), Some(Group::Fx));
        assert_eq!(group_of("/xinfo"), None);
    }

    #[test]
    fn por_defecto_no_se_incluyen_previos_ni_fantasma() {
        let mut s = Scene::default();
        s.capture(mixer_state().into_iter());
        assert!(!s.values.contains_key("/headamp/01/phantom"));
        assert!(!s.values.contains_key("/headamp/01/gain"));
        assert!(s.values.contains_key("/ch/01/mix/fader"));
        assert!(!s.values.contains_key("/xinfo"));
        assert_eq!(s.values.len(), 11);
        // Activando la ganancia se incluye
        let mut s2 = Scene::default();
        s2.set_group(Group::PreampGain, true);
        s2.capture(mixer_state().into_iter());
        assert!(s2.values.contains_key("/headamp/01/gain"));
        assert!(!s2.values.contains_key("/headamp/01/phantom"));
    }

    #[test]
    fn lo_que_se_envia_respeta_las_familias_aunque_se_cambien_despues() {
        let mut s = Scene::default();
        s.set_group(Group::PreampGain, true);
        s.set_group(Group::Phantom, true);
        s.capture(mixer_state().into_iter());
        assert!(s.to_send().iter().any(|(a, _)| a == "/headamp/01/phantom"));
        s.set_group(Group::Phantom, false);
        assert!(!s.to_send().iter().any(|(a, _)| a == "/headamp/01/phantom"));
    }

    #[test]
    fn diferencias_con_el_estado_actual() {
        let mut s = Scene::default();
        s.capture(mixer_state().into_iter());
        let state: BTreeMap<String, SceneValue> = mixer_state().into_iter().collect();
        // Igual que al capturar: sin diferencias.
        assert!(s.diff(|a| state.get(a).cloned()).is_empty());
        let mut changed = state.clone();
        changed.insert("/ch/01/mix/fader".into(), SceneValue::F(0.5));
        changed.insert("/ch/01/mix/on".into(), SceneValue::I(0));
        changed.insert("/ch/01/mix/03/level".into(), SceneValue::F(0.503)); // dentro de la tolerancia
        changed.remove("/dca/1/fader"); // aún sin leer
        let d = s.diff(|a| changed.get(a).cloned());
        let addrs: Vec<&str> = d.iter().map(|x| x.addr.as_str()).collect();
        assert_eq!(addrs.len(), 3);
        assert!(addrs.contains(&"/ch/01/mix/fader") && addrs.contains(&"/ch/01/mix/on") && addrs.contains(&"/dca/1/fader"));
        assert_eq!(d.iter().find(|x| x.addr == "/dca/1/fader").unwrap().current, None);
    }

    #[test]
    fn ida_y_vuelta_json() {
        let mut s = Scene { name: "Tema 1".into(), ..Default::default() };
        s.capture(mixer_state().into_iter());
        let back = Scene::from_json(&s.to_json()).unwrap();
        assert_eq!(back, s);
        assert!(Scene::from_json("hola").is_err());
        // Un JSON mínimo toma los valores por defecto.
        let m = Scene::from_json(r#"{"name":"X"}"#).unwrap();
        assert!(m.values.is_empty() && m.includes(Group::Levels) && !m.includes(Group::Phantom));
    }
}
