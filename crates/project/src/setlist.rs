//! Setlists: orden de canciones y cómo se encadena cada una con la siguiente.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TransKind {
    /// La siguiente empieza donde acaba la anterior, desplazada ± compases; si se adelanta, la
    /// anterior se corta en seco.
    #[default]
    Cut,
    /// La siguiente entra N compases antes del final mientras la anterior se va apagando.
    Crossfade,
    /// La anterior se apaga durante los últimos N segundos y la siguiente empieza a continuación.
    Fade,
    /// El tempo de la anterior se acerca poco a poco al de la siguiente en sus últimos N compases.
    TempoBridge,
    /// La anterior termina y todo se detiene hasta que des «play» (o pulses el pedal).
    Pause,
    /// La siguiente entra N compases antes del final y la anterior deja sonar su cola entera.
    Tail,
}

impl TransKind {
    pub const ALL: [TransKind; 6] =
        [TransKind::Cut, TransKind::Crossfade, TransKind::Fade, TransKind::TempoBridge, TransKind::Pause, TransKind::Tail];

    pub fn label(self) -> &'static str {
        match self {
            TransKind::Cut => "Corte",
            TransKind::Crossfade => "Solape (fundido cruzado)",
            TransKind::Fade => "Fundido de salida",
            TransKind::TempoBridge => "Puente de tempo",
            TransKind::Pause => "Pausa (esperar señal)",
            TransKind::Tail => "Cola",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct Transition {
    pub kind: TransKind,
    /// Compases: desplazamiento (Corte, ±), solape (Solape, Cola) o duración del puente.
    pub bars: f64,
    /// Segundos del fundido de salida.
    pub secs: f64,
}

impl Default for Transition {
    fn default() -> Self {
        Self { kind: TransKind::Cut, bars: 0.0, secs: 4.0 }
    }
}

impl Transition {
    pub fn describe(&self) -> String {
        match self.kind {
            TransKind::Cut if self.bars == 0.0 => "Corte al final".into(),
            TransKind::Cut => format!("Corte {:+} compases", self.bars),
            TransKind::Crossfade => format!("Solape de {} compases", self.bars),
            TransKind::Fade => format!("Fundido de {} s", self.secs),
            TransKind::TempoBridge => format!("Puente de tempo de {} compases", self.bars),
            TransKind::Pause => "Pausa hasta la señal".into(),
            TransKind::Tail => format!("Cola de {} compases", self.bars),
        }
    }

    /// Valores razonables al cambiar de tipo en la interfaz.
    pub fn with_kind(kind: TransKind) -> Self {
        let bars = match kind {
            TransKind::Cut | TransKind::Pause | TransKind::Fade => 0.0,
            TransKind::Crossfade | TransKind::Tail => 2.0,
            TransKind::TempoBridge => 4.0,
        };
        Self { kind, bars, secs: 4.0 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SetItem {
    pub song_id: u64,
    /// Cómo se pasa de esta canción a la siguiente (se ignora en la última).
    #[serde(default)]
    pub transition: Transition,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Setlist {
    pub id: u64,
    pub name: String,
    pub items: Vec<SetItem>,
}

impl Default for Setlist {
    fn default() -> Self {
        Self { id: 0, name: "Setlist nueva".into(), items: vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Library, Song};

    #[test]
    fn borrar_una_cancion_la_saca_de_las_setlists() {
        let mut lib = Library::default();
        let a = lib.add_song(Song::default());
        let b = lib.add_song(Song::default());
        let sl = lib.add_setlist(Setlist {
            items: vec![
                SetItem { song_id: a, transition: Transition::default() },
                SetItem { song_id: b, transition: Transition::with_kind(TransKind::Crossfade) },
            ],
            ..Default::default()
        });
        lib.remove_song(a);
        assert_eq!(lib.setlist(sl).unwrap().items.len(), 1);
        assert_eq!(lib.setlist(sl).unwrap().items[0].song_id, b);
    }

    #[test]
    fn las_setlists_se_guardan_y_recuperan() {
        let dir = std::env::temp_dir().join(format!("stagedeck-set-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut lib = Library::default();
        let a = lib.add_song(Song::default());
        lib.add_setlist(Setlist {
            name: "Concierto".into(),
            items: vec![SetItem { song_id: a, transition: Transition { kind: TransKind::Pause, bars: 0.0, secs: 4.0 } }],
            ..Default::default()
        });
        let f = dir.join("l.json");
        lib.save(&f).unwrap();
        let back = Library::load(&f).unwrap();
        assert_eq!(back, lib);
        assert_eq!(back.setlists[0].items[0].transition.kind, TransKind::Pause);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn descripciones_legibles() {
        assert_eq!(Transition::default().describe(), "Corte al final");
        assert_eq!(Transition { kind: TransKind::Cut, bars: -2.0, secs: 0.0 }.describe(), "Corte -2 compases");
        assert!(Transition::with_kind(TransKind::TempoBridge).describe().contains("4"));
    }
}
