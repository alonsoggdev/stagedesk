//! Control por MIDI: qué botón hace qué, y cómo se distingue pulsar, mantener y doble pulsación.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    PlayPause,
    Next,
    Prev,
    Restart,
    NextSection,
    PrevSection,
    ClickToggle,
}

impl Action {
    pub const ALL: [Action; 7] = [
        Action::PlayPause,
        Action::Next,
        Action::Prev,
        Action::Restart,
        Action::NextSection,
        Action::PrevSection,
        Action::ClickToggle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::PlayPause => "Play / pausa",
            Action::Next => "Canción siguiente",
            Action::Prev => "Canción anterior",
            Action::Restart => "Volver al inicio",
            Action::NextSection => "Sección siguiente",
            Action::PrevSection => "Sección anterior",
            Action::ClickToggle => "Clic on/off",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    NoteOn,
    NoteOff,
    Cc,
    Program,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidiMsg {
    pub kind: MsgKind,
    /// 1 a 16.
    pub channel: u8,
    /// Nota, número de controlador o número de programa.
    pub number: u8,
    pub value: u8,
}

impl MidiMsg {
    /// ¿Es «pulsar»? Nota con velocidad, o controlador con valor alto (pedales de sostenido, etc.).
    pub fn is_down(&self) -> bool {
        match self.kind {
            MsgKind::NoteOn => true,
            MsgKind::Cc => self.value >= 64,
            MsgKind::NoteOff => false,
            MsgKind::Program => true,
        }
    }

    pub fn is_up(&self) -> bool {
        match self.kind {
            MsgKind::NoteOff => true,
            MsgKind::Cc => self.value < 64,
            _ => false,
        }
    }

    pub fn describe(&self) -> String {
        match self.kind {
            MsgKind::NoteOn => format!("Nota {} (canal {}) pulsada", self.number, self.channel),
            MsgKind::NoteOff => format!("Nota {} (canal {}) soltada", self.number, self.channel),
            MsgKind::Cc => format!("Controlador {} = {} (canal {})", self.number, self.value, self.channel),
            MsgKind::Program => format!("Cambio de programa {} (canal {})", self.number, self.channel),
        }
    }
}

/// Interpreta un mensaje MIDI crudo. Ignora lo que no sea nota, controlador o cambio de programa.
pub fn parse(bytes: &[u8]) -> Option<MidiMsg> {
    let st = *bytes.first()?;
    let channel = (st & 0x0F) + 1;
    let b1 = bytes.get(1).copied().unwrap_or(0) & 0x7F;
    let b2 = bytes.get(2).copied().unwrap_or(0) & 0x7F;
    match st & 0xF0 {
        0x90 if bytes.len() >= 3 && b2 == 0 => Some(MidiMsg { kind: MsgKind::NoteOff, channel, number: b1, value: 0 }),
        0x90 if bytes.len() >= 3 => Some(MidiMsg { kind: MsgKind::NoteOn, channel, number: b1, value: b2 }),
        0x80 if bytes.len() >= 3 => Some(MidiMsg { kind: MsgKind::NoteOff, channel, number: b1, value: b2 }),
        0xB0 if bytes.len() >= 3 => Some(MidiMsg { kind: MsgKind::Cc, channel, number: b1, value: b2 }),
        0xC0 if bytes.len() >= 2 => Some(MidiMsg { kind: MsgKind::Program, channel, number: b1, value: 0 }),
        _ => None,
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerKind {
    Note,
    Cc,
    Program,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub kind: TriggerKind,
    /// 0 = cualquier canal.
    pub channel: u8,
    pub number: u8,
}

impl Trigger {
    pub fn from_msg(m: &MidiMsg) -> Self {
        let kind = match m.kind {
            MsgKind::NoteOn | MsgKind::NoteOff => TriggerKind::Note,
            MsgKind::Cc => TriggerKind::Cc,
            MsgKind::Program => TriggerKind::Program,
        };
        Trigger { kind, channel: m.channel, number: m.number }
    }

    pub fn matches(&self, m: &MidiMsg) -> bool {
        let kind_ok = matches!(
            (self.kind, m.kind),
            (TriggerKind::Note, MsgKind::NoteOn | MsgKind::NoteOff)
                | (TriggerKind::Cc, MsgKind::Cc)
                | (TriggerKind::Program, MsgKind::Program)
        );
        kind_ok && (self.channel == 0 || self.channel == m.channel) && self.number == m.number
    }

    pub fn describe(&self) -> String {
        let what = match self.kind {
            TriggerKind::Note => "Nota",
            TriggerKind::Cc => "Controlador",
            TriggerKind::Program => "Programa",
        };
        let ch = if self.channel == 0 { "cualquier canal".to_string() } else { format!("canal {}", self.channel) };
        format!("{what} {} · {ch}", self.number)
    }
}

/// Un botón: qué hace al pulsarlo, al mantenerlo y al pulsarlo dos veces.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Binding {
    pub trigger: Trigger,
    pub press: Option<Action>,
    pub hold: Option<Action>,
    pub double: Option<Action>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct MidiSettings {
    pub enabled: bool,
    /// Entradas MIDI a usar; vacío = todas.
    pub ports: Vec<String>,
    pub bindings: Vec<Binding>,
    pub hold_ms: u64,
    pub double_ms: u64,
    /// Un cambio de programa N salta a la canción N+1 de la setlist en directo.
    pub program_change_goto: bool,
}

impl Default for MidiSettings {
    fn default() -> Self {
        Self { enabled: true, ports: vec![], bindings: vec![], hold_ms: 600, double_ms: 350, program_change_goto: true }
    }
}

impl MidiSettings {
    /// Plantilla para un pedal de cuatro botones que envía las notas 60 a 63.
    pub fn example_pedal() -> Vec<Binding> {
        let b = |n: u8, press: Action, hold: Option<Action>| Binding {
            trigger: Trigger { kind: TriggerKind::Note, channel: 0, number: n },
            press: Some(press),
            hold,
            double: None,
        };
        vec![
            b(60, Action::PlayPause, None),
            b(61, Action::Next, None),
            b(62, Action::Prev, None),
            b(63, Action::Restart, None),
        ]
    }
}

#[derive(Default, Clone)]
struct Rt {
    down_at: Option<Instant>,
    hold_fired: bool,
    pending_single: Option<Instant>,
}

/// Máquina de estados de los botones. No sabe de relojes ni de MIDI real: recibe mensajes y la hora.
#[derive(Default)]
pub struct PedalState {
    rt: Vec<Rt>,
}

impl PedalState {
    fn sync(&mut self, n: usize) {
        if self.rt.len() != n {
            self.rt = vec![Rt::default(); n];
        }
    }

    pub fn event(&mut self, cfg: &MidiSettings, m: &MidiMsg, now: Instant) -> Vec<Action> {
        self.sync(cfg.bindings.len());
        let mut out = Vec::new();
        for (i, b) in cfg.bindings.iter().enumerate() {
            if !b.trigger.matches(m) {
                continue;
            }
            let rt = &mut self.rt[i];
            if m.kind == MsgKind::Program {
                out.extend(b.press);
                continue;
            }
            if m.is_down() {
                if rt.down_at.is_some() {
                    continue; // repetición del mismo botón
                }
                rt.down_at = Some(now);
                rt.hold_fired = false;
                if b.hold.is_none() && b.double.is_none() {
                    out.extend(b.press);
                }
            } else if m.is_up() {
                let Some(_t0) = rt.down_at.take() else { continue };
                if rt.hold_fired {
                    continue;
                }
                if b.double.is_some() {
                    if rt.pending_single.take().is_some() {
                        out.extend(b.double);
                    } else {
                        rt.pending_single = Some(now);
                    }
                } else if b.hold.is_some() {
                    out.extend(b.press);
                }
            }
        }
        out
    }

    /// Dispara lo que dependa del tiempo: mantener y la espera de la doble pulsación.
    pub fn tick(&mut self, cfg: &MidiSettings, now: Instant) -> Vec<Action> {
        self.sync(cfg.bindings.len());
        let mut out = Vec::new();
        for (i, b) in cfg.bindings.iter().enumerate() {
            let rt = &mut self.rt[i];
            if let (Some(t0), Some(h), false) = (rt.down_at, b.hold, rt.hold_fired) {
                if now.duration_since(t0) >= Duration::from_millis(cfg.hold_ms) {
                    rt.hold_fired = true;
                    // Si se mantuvo, no vale como pulsación simple ni como primera de una doble.
                    rt.pending_single = None;
                    out.push(h);
                }
            }
            if let Some(p) = rt.pending_single {
                if now.duration_since(p) >= Duration::from_millis(cfg.double_ms) {
                    rt.pending_single = None;
                    out.extend(b.press);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(n: u8, on: bool) -> MidiMsg {
        MidiMsg { kind: if on { MsgKind::NoteOn } else { MsgKind::NoteOff }, channel: 1, number: n, value: if on { 100 } else { 0 } }
    }

    fn cfg(bindings: Vec<Binding>) -> MidiSettings {
        MidiSettings { bindings, ..Default::default() }
    }

    fn bind(press: Option<Action>, hold: Option<Action>, double: Option<Action>) -> Binding {
        Binding { trigger: Trigger { kind: TriggerKind::Note, channel: 0, number: 60 }, press, hold, double }
    }

    #[test]
    fn interpreta_mensajes_crudos() {
        assert_eq!(parse(&[0x90, 60, 100]), Some(MidiMsg { kind: MsgKind::NoteOn, channel: 1, number: 60, value: 100 }));
        assert_eq!(parse(&[0x90, 60, 0]).unwrap().kind, MsgKind::NoteOff);
        assert_eq!(parse(&[0x83, 61, 0]).unwrap().channel, 4);
        assert_eq!(parse(&[0xB2, 64, 127]).unwrap(), MidiMsg { kind: MsgKind::Cc, channel: 3, number: 64, value: 127 });
        assert_eq!(parse(&[0xC0, 5]).unwrap(), MidiMsg { kind: MsgKind::Program, channel: 1, number: 5, value: 0 });
        assert_eq!(parse(&[0xF8]), None); // reloj
        assert_eq!(parse(&[0x90, 60]), None); // truncado
        assert_eq!(parse(&[]), None);
    }

    #[test]
    fn pulsacion_simple_actua_al_pulsar() {
        let c = cfg(vec![bind(Some(Action::PlayPause), None, None)]);
        let mut p = PedalState::default();
        let t = Instant::now();
        assert_eq!(p.event(&c, &note(60, true), t), vec![Action::PlayPause]);
        assert!(p.event(&c, &note(60, false), t).is_empty());
        // Otra nota no hace nada.
        assert!(p.event(&c, &note(61, true), t).is_empty());
    }

    #[test]
    fn el_pedal_que_repite_la_pulsacion_no_dispara_dos_veces() {
        let c = cfg(vec![bind(Some(Action::Next), None, None)]);
        let mut p = PedalState::default();
        let t = Instant::now();
        assert_eq!(p.event(&c, &note(60, true), t).len(), 1);
        assert!(p.event(&c, &note(60, true), t).is_empty());
        p.event(&c, &note(60, false), t);
        assert_eq!(p.event(&c, &note(60, true), t).len(), 1);
    }

    #[test]
    fn mantener_dispara_la_accion_larga_y_no_la_corta() {
        let c = cfg(vec![bind(Some(Action::Next), Some(Action::Restart), None)]);
        let mut p = PedalState::default();
        let t = Instant::now();
        assert!(p.event(&c, &note(60, true), t).is_empty());
        assert!(p.tick(&c, t + Duration::from_millis(300)).is_empty());
        assert_eq!(p.tick(&c, t + Duration::from_millis(700)), vec![Action::Restart]);
        // No se repite ni al soltar.
        assert!(p.tick(&c, t + Duration::from_millis(900)).is_empty());
        assert!(p.event(&c, &note(60, false), t + Duration::from_millis(950)).is_empty());
    }

    #[test]
    fn pulsacion_corta_con_mantener_configurado_actua_al_soltar() {
        let c = cfg(vec![bind(Some(Action::Next), Some(Action::Restart), None)]);
        let mut p = PedalState::default();
        let t = Instant::now();
        p.event(&c, &note(60, true), t);
        assert_eq!(p.event(&c, &note(60, false), t + Duration::from_millis(120)), vec![Action::Next]);
    }

    #[test]
    fn doble_pulsacion_y_pulsacion_simple_con_espera() {
        let c = cfg(vec![bind(Some(Action::PlayPause), None, Some(Action::Restart))]);
        let mut p = PedalState::default();
        let t = Instant::now();
        // Doble: dos pulsaciones rápidas.
        assert!(p.event(&c, &note(60, true), t).is_empty());
        assert!(p.event(&c, &note(60, false), t + Duration::from_millis(60)).is_empty());
        assert!(p.event(&c, &note(60, true), t + Duration::from_millis(150)).is_empty());
        assert_eq!(p.event(&c, &note(60, false), t + Duration::from_millis(200)), vec![Action::Restart]);
        assert!(p.tick(&c, t + Duration::from_millis(900)).is_empty(), "no debe disparar además la simple");
        // Simple: una sola pulsación; actúa cuando pasa la espera.
        let t2 = t + Duration::from_secs(5);
        p.event(&c, &note(60, true), t2);
        p.event(&c, &note(60, false), t2 + Duration::from_millis(50));
        assert!(p.tick(&c, t2 + Duration::from_millis(200)).is_empty());
        assert_eq!(p.tick(&c, t2 + Duration::from_millis(500)), vec![Action::PlayPause]);
    }

    #[test]
    fn controlador_de_pedal_de_sostenido_y_cambio_de_programa() {
        let c = cfg(vec![
            Binding { trigger: Trigger { kind: TriggerKind::Cc, channel: 0, number: 64 }, press: Some(Action::PlayPause), hold: None, double: None },
            Binding { trigger: Trigger { kind: TriggerKind::Program, channel: 0, number: 3 }, press: Some(Action::Next), hold: None, double: None },
        ]);
        let mut p = PedalState::default();
        let t = Instant::now();
        let on = parse(&[0xB0, 64, 127]).unwrap();
        let off = parse(&[0xB0, 64, 0]).unwrap();
        assert_eq!(p.event(&c, &on, t), vec![Action::PlayPause]);
        assert!(p.event(&c, &off, t).is_empty());
        assert_eq!(p.event(&c, &parse(&[0xC0, 3]).unwrap(), t), vec![Action::Next]);
        assert!(p.event(&c, &parse(&[0xC0, 4]).unwrap(), t).is_empty());
    }

    #[test]
    fn el_canal_concreto_filtra() {
        let t = Trigger { kind: TriggerKind::Note, channel: 2, number: 60 };
        assert!(!t.matches(&note(60, true)));
        let mut m = note(60, true);
        m.channel = 2;
        assert!(t.matches(&m));
        assert_eq!(Trigger::from_msg(&m), t);
    }

    #[test]
    fn la_plantilla_de_ejemplo_y_los_ajustes_se_guardan() {
        let mut c = MidiSettings::default();
        c.bindings = MidiSettings::example_pedal();
        let json = serde_json::to_string(&c).unwrap();
        let back: MidiSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, c);
        assert_eq!(back.bindings.len(), 4);
        let sparse: MidiSettings = serde_json::from_str("{}").unwrap();
        assert!(sparse.enabled && sparse.hold_ms == 600);
    }
}
