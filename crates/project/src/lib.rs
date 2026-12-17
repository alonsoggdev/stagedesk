//! Modelo de datos de StageDeck (biblioteca de canciones) y su guardado en disco.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub mod api;
pub mod clips;
pub mod midi;
pub mod scene;
pub mod setlist;
pub mod tempo;
pub use clips::ClipDef;
pub use scene::{Scene, SceneValue};
pub mod bundle;
pub use setlist::{AfterSong, Guide, SetItem, Setlist};
pub use tempo::{TempoMap, TempoPoint};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AudioSettings {
    /// Parte del nombre del dispositivo de salida. Vacío = el del sistema.
    pub device: String,
    pub rate: u32,
    /// Tamaño de búfer en fotogramas. 0 = el del sistema.
    pub buffer: u32,
    /// Canal de salida del clic, base 1.
    pub click_out: usize,
    pub click_gain: f32,
    /// Entrada de audio con la que grabar el directo. Vacío = la que corresponde a `device`.
    pub record_device: String,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { device: String::new(), rate: 48_000, buffer: 0, click_out: 17, click_gain: 0.5, record_device: String::new() }
    }
}

/// Control de la app desde fuera (Claude por MCP).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct McpSettings {
    pub enabled: bool,
    /// Permitir que se cambien parámetros de la mesa XR18.
    pub allow_mixer_writes: bool,
    /// Permitir conectar o quitar la alimentación fantasma +48 V (puede dañar micros de cinta).
    pub allow_phantom: bool,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self { enabled: true, allow_mixer_writes: true, allow_phantom: false }
    }
}

/// Cómo encontrar la mesa XR18.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Xr18Settings {
    pub enabled: bool,
    /// Vacío = buscarla por la red.
    pub ip: String,
    pub port: u16,
}

impl Default for Xr18Settings {
    fn default() -> Self {
        Self { enabled: true, ip: String::new(), port: 10024 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TrackDef {
    pub name: String,
    /// Ruta del WAV: relativa a la carpeta del proyecto si está dentro de ella, y con `/`.
    pub path: String,
    /// Primera salida (base 1). Un estéreo ocupa esa y la siguiente.
    pub out: usize,
    /// Cuántas salidas consecutivas usa (1 o 2).
    pub out_count: usize,
    pub gain_db: f32,
    pub muted: bool,
    /// Si es `false`, la pista suena a su velocidad original aunque la canción cambie de tempo.
    pub follow_tempo: bool,
    /// Trozos de audio de la pista. Vacío = el archivo entero desde el principio.
    pub clips: Vec<ClipDef>,
}

impl Default for TrackDef {
    fn default() -> Self {
        Self {
            name: String::new(),
            path: String::new(),
            out: 1,
            out_count: 1,
            gain_db: 0.0,
            muted: false,
            follow_tempo: true,
            clips: vec![],
        }
    }
}

impl TrackDef {
    pub fn gain_linear(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            10f32.powf(self.gain_db / 20.0)
        }
    }

    /// Salidas base 0 que usa la pista.
    pub fn outs(&self) -> Vec<usize> {
        let first = self.out.max(1) - 1;
        (0..self.out_count.clamp(1, 2)).map(|k| first + k).collect()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Section {
    pub name: String,
    /// Posición en tiempos de la rejilla original (no cambia al cambiar el tempo).
    pub beat: f64,
    /// Solo para leer bibliotecas de la fase 2 (segundos); `Library::normalize` lo convierte.
    #[serde(skip_serializing_if = "is_zero")]
    pub start_s: f64,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Song {
    pub id: u64,
    pub name: String,
    pub bpm: f64,
    pub beats_per_bar: u32,
    pub click_on: bool,
    pub tracks: Vec<TrackDef>,
    pub sections: Vec<Section>,
    /// Cambios de tempo respecto a `bpm` (el tempo original de los stems).
    pub tempo: Vec<TempoPoint>,
    /// Estado de la mesa que se envía al cargar la canción en directo.
    pub scene: Option<Scene>,
    /// Enviar la escena automáticamente al empezar la canción en directo.
    pub scene_auto: bool,
    pub notes: String,
    /// Compases de silencio antes de que empiece el audio.
    pub lead_bars: u32,
    /// Compases de silencio después de que acabe.
    pub tail_bars: u32,
}

impl Default for Song {
    fn default() -> Self {
        Self {
            id: 0,
            name: "Canción nueva".into(),
            bpm: 120.0,
            beats_per_bar: 4,
            click_on: true,
            tracks: vec![],
            sections: vec![],
            tempo: vec![],
            scene: None,
            scene_auto: true,
            notes: String::new(),
            lead_bars: 0,
            tail_bars: 0,
        }
    }
}

impl Song {
    pub fn tempo_map(&self) -> TempoMap {
        TempoMap::new(self.bpm, &self.tempo).with_lead(self.lead_bars, self.beats_per_bar)
    }

    /// Primera salida libre tras las que ya usan las pistas (base 1).
    pub fn next_free_out(&self) -> usize {
        self.tracks.iter().map(|t| t.out + t.out_count.clamp(1, 2) - 1).max().unwrap_or(0) + 1
    }

    /// Añade un stem a la siguiente salida libre. `path` ya debe venir normalizado.
    pub fn add_track(&mut self, path: String, channels: u16) {
        let stem = Path::new(&path)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let count = if channels >= 2 { 2 } else { 1 };
        let out = self.next_free_out();
        self.tracks.push(TrackDef { name: stem, path, out, out_count: count, ..Default::default() });
    }

    pub fn sorted_sections(&self) -> Vec<&Section> {
        let mut v: Vec<&Section> = self.sections.iter().collect();
        v.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        v
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Library {
    pub version: u32,
    pub audio: AudioSettings,
    pub midi: midi::MidiSettings,
    pub xr18: Xr18Settings,
    pub mcp: McpSettings,
    pub songs: Vec<Song>,
    pub setlists: Vec<Setlist>,
    next_id: u64,
    next_set_id: u64,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            audio: AudioSettings::default(),
            midi: midi::MidiSettings::default(),
            xr18: Xr18Settings::default(),
            mcp: McpSettings::default(),
            songs: vec![],
            setlists: vec![],
            next_id: 1,
            next_set_id: 1,
        }
    }
}

impl Library {
    pub fn add_song(&mut self, mut song: Song) -> u64 {
        let id = self.next_id.max(self.songs.iter().map(|s| s.id + 1).max().unwrap_or(1));
        self.next_id = id + 1;
        song.id = id;
        self.songs.push(song);
        id
    }

    pub fn duplicate_song(&mut self, id: u64) -> Option<u64> {
        let mut copy = self.songs.iter().find(|s| s.id == id)?.clone();
        copy.name = format!("{} (copia)", copy.name);
        Some(self.add_song(copy))
    }

    pub fn song(&self, id: u64) -> Option<&Song> {
        self.songs.iter().find(|s| s.id == id)
    }

    pub fn song_mut(&mut self, id: u64) -> Option<&mut Song> {
        self.songs.iter_mut().find(|s| s.id == id)
    }

    pub fn remove_song(&mut self, id: u64) {
        self.songs.retain(|s| s.id != id);
        for sl in &mut self.setlists {
            sl.items.retain(|i| i.song_id != id);
        }
    }

    pub fn add_setlist(&mut self, mut sl: Setlist) -> u64 {
        let id = self.next_set_id.max(self.setlists.iter().map(|s| s.id + 1).max().unwrap_or(1));
        self.next_set_id = id + 1;
        sl.id = id;
        self.setlists.push(sl);
        id
    }

    pub fn setlist(&self, id: u64) -> Option<&Setlist> {
        self.setlists.iter().find(|s| s.id == id)
    }

    pub fn setlist_mut(&mut self, id: u64) -> Option<&mut Setlist> {
        self.setlists.iter_mut().find(|s| s.id == id)
    }

    pub fn remove_setlist(&mut self, id: u64) {
        self.setlists.retain(|s| s.id != id);
    }

    /// Guarda de forma atómica y deja una copia `.bak` de la versión anterior.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).with_context(|| format!("No se pudo crear {}", dir.display()))?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).with_context(|| format!("No se pudo escribir {}", tmp.display()))?;
        if path.exists() {
            let _ = std::fs::copy(path, path.with_extension("json.bak"));
        }
        std::fs::rename(&tmp, path).with_context(|| format!("No se pudo guardar {}", path.display()))?;
        Ok(())
    }

    /// Ajustes tras leer de disco (formatos antiguos).
    pub fn normalize(&mut self) {
        for song in &mut self.songs {
            for sec in &mut song.sections {
                if sec.start_s > 0.0 && sec.beat == 0.0 {
                    sec.beat = sec.start_s * song.bpm / 60.0;
                }
                sec.start_s = 0.0;
            }
        }
    }

    pub fn load(path: &Path) -> Result<Library> {
        let text = std::fs::read_to_string(path).with_context(|| format!("No se pudo leer {}", path.display()))?;
        let mut lib: Library = serde_json::from_str(&text)
            .with_context(|| format!("{} no es una biblioteca de StageDeck válida", path.display()))?;
        lib.normalize();
        if lib.version > FORMAT_VERSION {
            bail!(
                "{} es de una versión más nueva de StageDeck (formato {}, esta app entiende hasta el {}). Actualiza la app.",
                path.display(),
                lib.version,
                FORMAT_VERSION
            );
        }
        Ok(lib)
    }
}

/// Ruta para guardar en el proyecto: relativa a `base` si el archivo está dentro, con `/`.
pub fn store_path(file: &Path, base: &Path) -> String {
    let p = file.strip_prefix(base).unwrap_or(file);
    p.to_string_lossy().replace('\\', "/")
}

/// Ruta real de un stem guardado.
pub fn resolve_path(stored: &str, base: &Path) -> PathBuf {
    let p = Path::new(stored);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(stored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("stagedeck-proj-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn guardar_y_recuperar_conserva_todo() {
        let dir = tmp("roundtrip");
        let file = dir.join("lib.json");
        let mut lib = Library::default();
        lib.audio.device = "XR18".into();
        let mut s = Song { name: "Tema 1".into(), bpm: 97.5, ..Default::default() };
        s.add_track("stems/1-bombo.wav".into(), 1);
        s.add_track("stems/4-sintes.wav".into(), 2);
        s.sections.push(Section { name: "Estribillo".into(), beat: 62.5, ..Default::default() });
        let id = lib.add_song(s);
        lib.add_song(Song { name: "Tema 2".into(), ..Default::default() });
        lib.save(&file).unwrap();

        let back = Library::load(&file).unwrap();
        assert_eq!(back, lib);
        let s = back.song(id).unwrap();
        assert_eq!(s.tracks[1].out, 2);
        assert_eq!(s.tracks[1].out_count, 2);
        assert_eq!(s.tracks[1].outs(), vec![1, 2]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn segundo_guardado_deja_copia_bak() {
        let dir = tmp("bak");
        let file = dir.join("lib.json");
        let mut lib = Library::default();
        lib.save(&file).unwrap();
        lib.add_song(Song::default());
        lib.save(&file).unwrap();
        assert!(file.with_extension("json.bak").exists());
        assert_eq!(Library::load(&file).unwrap().songs.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn archivo_corrupto_o_futuro_da_error_claro() {
        let dir = tmp("bad");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.json");
        std::fs::write(&f, "esto no es json").unwrap();
        assert!(Library::load(&f).unwrap_err().to_string().contains("no es una biblioteca"));
        std::fs::write(&f, r#"{"version": 99}"#).unwrap();
        assert!(Library::load(&f).unwrap_err().to_string().contains("más nueva"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn campos_nuevos_ausentes_toman_valores_por_defecto() {
        let lib: Library = serde_json::from_str(r#"{"version":1,"songs":[{"id":3,"name":"A"}]}"#).unwrap();
        assert_eq!(lib.songs[0].bpm, 120.0);
        assert_eq!(lib.audio.click_out, 17);
    }

    #[test]
    fn secciones_de_la_fase_2_se_convierten_a_tiempos() {
        let mut lib: Library = serde_json::from_str(
            r#"{"version":1,"songs":[{"id":1,"name":"A","bpm":120,"sections":[{"name":"X","start_s":10.0}]}]}"#,
        )
        .unwrap();
        lib.normalize();
        assert_eq!(lib.songs[0].sections[0].beat, 20.0);
        assert_eq!(lib.songs[0].sections[0].start_s, 0.0);
    }

    #[test]
    fn mapa_de_tempo_desde_la_cancion() {
        let mut s = Song { bpm: 100.0, ..Default::default() };
        assert!(s.tempo_map().is_identity());
        s.tempo.push(TempoPoint { beat: 8.0, bpm: 120.0, ramp: false });
        assert!(!s.tempo_map().is_identity());
    }

    #[test]
    fn ids_no_se_repiten_ni_tras_borrar() {
        let mut lib = Library::default();
        let a = lib.add_song(Song::default());
        let b = lib.add_song(Song::default());
        lib.remove_song(b);
        let c = lib.add_song(Song::default());
        assert!(a != b && b != c && a != c);
    }

    #[test]
    fn rutas_relativas_y_ganancia() {
        let base = Path::new("D:/musica");
        assert_eq!(store_path(Path::new("D:/musica/t1/bombo.wav"), base), "t1/bombo.wav");
        assert_eq!(store_path(Path::new("E:/otro/x.wav"), base), "E:/otro/x.wav");
        assert_eq!(resolve_path("t1/bombo.wav", base), base.join("t1/bombo.wav"));
        let mut t = TrackDef::default();
        assert!((t.gain_linear() - 1.0).abs() < 1e-6);
        t.gain_db = -6.0;
        assert!((t.gain_linear() - 0.501).abs() < 0.01);
        t.muted = true;
        assert_eq!(t.gain_linear(), 0.0);
    }

    #[test]
    fn siguiente_salida_libre_cuenta_estereos() {
        let mut s = Song::default();
        s.add_track("a.wav".into(), 1);
        s.add_track("b.wav".into(), 2);
        s.add_track("c.wav".into(), 1);
        let outs: Vec<_> = s.tracks.iter().map(|t| t.out).collect();
        assert_eq!(outs, vec![1, 2, 4]);
    }
}
