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
        SetItem { song_id: r.song_id, after_song }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(from = "RawItem")]
pub struct SetItem {
    pub song_id: u64,
    /// Qué hace la reproducción al terminar esta canción.
    pub after_song: AfterSong,
}

impl SetItem {
    pub fn new(song_id: u64) -> Self {
        Self { song_id, after_song: AfterSong::Wait }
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
            items: vec![SetItem { song_id: a, after_song: AfterSong::Continue }, SetItem { song_id: b, after_song: AfterSong::Wait }],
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
