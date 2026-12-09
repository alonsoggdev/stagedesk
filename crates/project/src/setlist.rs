//! Setlists: el orden de las canciones y, para cada una, qué hace la reproducción al terminarla.

use serde::{Deserialize, Serialize};

/// Qué pasa cuando acaba una canción en directo.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AfterSong {
    /// Todo se detiene hasta que se da a «play» o se pulsa el pedal.
    #[default]
    Wait,
    /// La siguiente canción empieza sola, nada más acabar esta.
    Continue,
}

impl AfterSong {
    pub fn label(self) -> &'static str {
        match self {
            AfterSong::Wait => "Esperar mi señal",
            AfterSong::Continue => "Seguir sola",
        }
    }

    /// Frase para la pantalla de directo.
    pub fn describe(self) -> &'static str {
        match self {
            AfterSong::Wait => "Al terminar esta, esperará tu señal",
            AfterSong::Continue => "Al terminar esta, seguirá sola",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            AfterSong::Wait => AfterSong::Continue,
            AfterSong::Continue => AfterSong::Wait,
        }
    }
}

/// Lo que se lee de disco: acepta también el formato antiguo, con una «transition» por canción.
#[derive(Deserialize)]
struct RawItem {
    song_id: u64,
    after_song: Option<AfterSong>,
    #[serde(default)]
    transition: Option<serde_json::Value>,
    #[serde(default)]
    guide: Option<Guide>,
}

impl From<RawItem> for SetItem {
    fn from(r: RawItem) -> Self {
        let after_song = r.after_song.unwrap_or_else(|| {
            // Antes: «Pausa» esperaba la señal y todas las demás encadenaban solas.
            match r.transition.as_ref().and_then(|t| t.get("kind")).and_then(|k| k.as_str()) {
                Some("Pause") | None => AfterSong::Wait,
                Some(_) => AfterSong::Continue,
            }
        });
        SetItem { song_id: r.song_id, after_song, guide: r.guide }
    }
}

/// Una canción «de guía»: solo un título en la setlist (sin pistas), para saber qué toca después.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Guide {
    pub name: String,
    /// Tempo orientativo; 0 = sin indicar.
    pub bpm: f64,
    pub notes: String,
    /// Duración en compases: durante ese tiempo suena solo el metrónomo al dar a play. 0 = sin duración.
    pub bars: u32,
    /// Tiempos por compás del metrónomo (0 = 4).
    pub beats_per_bar: u32,
}

impl Guide {
    pub fn bpb(&self) -> u32 {
        if self.beats_per_bar == 0 { 4 } else { self.beats_per_bar.min(16) }
    }

    /// Tempo del metrónomo (120 si no se indicó).
    pub fn click_bpm(&self) -> f64 {
        if self.bpm >= 20.0 { self.bpm.min(300.0) } else { 120.0 }
    }

    /// Duración en segundos (0 si no tiene).
    pub fn secs(&self) -> f64 {
        self.bars as f64 * self.bpb() as f64 * 60.0 / self.click_bpm()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "RawItem")]
pub struct SetItem {
    pub song_id: u64,
    /// Qué hace la reproducción al terminar esta canción.
    pub after_song: AfterSong,
    /// Si es una canción de guía, sus datos (y `song_id` no se usa).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<Guide>,
}

impl SetItem {
    pub fn new(song_id: u64) -> Self {
        Self { song_id, after_song: AfterSong::Wait, guide: None }
    }

    pub fn new_guide(name: &str) -> Self {
        Self { song_id: 0, after_song: AfterSong::Wait, guide: Some(Guide { name: name.into(), ..Default::default() }) }
    }

    /// Clave con la que el directo guarda preparada esta guía: las que suenan igual comparten clave.
    pub fn guide_key(&self) -> u64 {
        match &self.guide {
            Some(g) => (1 << 63) | (g.bars as u64 & 0xF_FFFF) << 32 | ((g.click_bpm() * 10.0) as u64 & 0xF_FFFF) << 8 | g.bpb() as u64,
            None => self.song_id,
        }
    }

    pub fn is_guide(&self) -> bool {
        self.guide.is_some()
    }

    /// Al terminar, ¿se detiene a esperar la señal? Una guía siempre espera.
    pub fn waits(&self) -> bool {
        self.is_guide() || self.after_song == AfterSong::Wait
    }

    pub fn title(&self, lib: &crate::Library) -> String {
        match &self.guide {
            Some(g) => g.name.clone(),
            None => lib.song(self.song_id).map(|s| s.name.clone()).unwrap_or_else(|| "(borrada)".into()),
        }
    }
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
        let sl = lib.add_setlist(Setlist { items: vec![SetItem::new(a), SetItem::new(b)], ..Default::default() });
        lib.remove_song(a);
        assert_eq!(lib.setlist(sl).unwrap().items.len(), 1);
        assert_eq!(lib.setlist(sl).unwrap().items[0].song_id, b);
    }

    #[test]
    fn cada_cancion_guarda_su_propia_opcion() {
        let dir = std::env::temp_dir().join(format!("stagedeck-set-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut lib = Library::default();
        let a = lib.add_song(Song::default());
        let b = lib.add_song(Song::default());
        lib.add_setlist(Setlist {
            name: "Concierto".into(),
            items: vec![SetItem { song_id: a, after_song: AfterSong::Continue, guide: None }, SetItem { song_id: b, after_song: AfterSong::Wait, guide: None }],
            ..Default::default()
        });
        let f = dir.join("l.json");
        lib.save(&f).unwrap();
        let back = Library::load(&f).unwrap();
        assert_eq!(back, lib);
        let it = &back.setlists[0].items;
        assert_eq!((it[0].after_song, it[1].after_song), (AfterSong::Continue, AfterSong::Wait));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn el_formato_antiguo_con_transiciones_se_migra() {
        let json = r#"{"version":1,"songs":[{"id":1,"name":"A"},{"id":2,"name":"B"},{"id":3,"name":"C"}],
            "setlists":[{"id":1,"name":"Vieja","items":[
                {"song_id":1,"transition":{"kind":"Crossfade","bars":2.0,"secs":4.0}},
                {"song_id":2,"transition":{"kind":"Pause"}},
                {"song_id":3}]}]}"#;
        let lib: Library = serde_json::from_str(json).unwrap();
        let it = &lib.setlists[0].items;
        assert_eq!(it.iter().map(|i| i.song_id).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(it[0].after_song, AfterSong::Continue); // un solape o un corte encadenaba solo
        assert_eq!(it[1].after_song, AfterSong::Wait); // la pausa esperaba la señal
        assert_eq!(it[2].after_song, AfterSong::Wait);
        // Y si ya trae la opción nueva, manda esa.
        let nuevo: SetItem = serde_json::from_str(r#"{"song_id":9,"after_song":"Continue","transition":{"kind":"Pause"}}"#).unwrap();
        assert_eq!(nuevo.after_song, AfterSong::Continue);
        // Al guardar ya no se escribe la transición.
        let out = serde_json::to_string(&lib).unwrap();
        assert!(!out.contains("transition") && out.contains("after_song"));
    }

    #[test]
    fn opciones_legibles() {
        assert_eq!(AfterSong::Wait.label(), "Esperar mi señal");
        assert!(AfterSong::Continue.describe().contains("seguirá sola"));
        assert_eq!(AfterSong::Wait.toggled(), AfterSong::Continue);
    }
}

#[cfg(test)]
mod guide_tests {
    use super::*;

    #[test]
    fn la_guia_se_guarda_y_se_lee_y_siempre_espera() {
        let mut it = SetItem::new_guide("Bis");
        it.after_song = AfterSong::Continue;
        assert!(it.waits());
        let back: SetItem = serde_json::from_str(&serde_json::to_string(&it).unwrap()).unwrap();
        assert_eq!(back.guide.as_ref().unwrap().name, "Bis");
        let mut g = Guide { bars: 8, bpm: 120.0, ..Default::default() };
        assert!((g.secs() - 16.0).abs() < 1e-9);
        g.bars = 0;
        assert_eq!(g.secs(), 0.0);
        let old: SetItem = serde_json::from_str(r#"{"song_id":3,"after_song":"Continue"}"#).unwrap();
        assert!(!old.is_guide() && !old.waits());
    }
}
