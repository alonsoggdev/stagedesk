//! Operaciones de biblioteca pensadas para controlar la app desde fuera (MCP): todo en JSON,
//! con validación, y sin tocar nada de audio ni de interfaz.

use crate::clips::{self, ClipDef};
use crate::{Library, Setlist, Song, TrackDef};
use serde::Deserialize;
use serde_json::{json, Value};

/// Fusión de JSON al estilo RFC 7386: los objetos se fusionan, `null` borra una clave y todo lo demás
/// (incluidas las listas) se sustituye entero.
pub fn merge_patch(target: &mut Value, patch: &Value) {
    match patch {
        Value::Object(p) => {
            if !target.is_object() {
                *target = json!({});
            }
            let t = target.as_object_mut().unwrap();
            for (k, v) in p {
                if v.is_null() {
                    t.remove(k);
                } else {
                    merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
                }
            }
        }
        other => *target = other.clone(),
    }
}

fn patched<T: serde::Serialize + for<'de> Deserialize<'de>>(orig: &T, patch: &Value) -> Result<T, String> {
    let mut v = serde_json::to_value(orig).map_err(|e| e.to_string())?;
    merge_patch(&mut v, patch);
    serde_json::from_value(v).map_err(|e| format!("Los cambios no son válidos: {e}"))
}

pub fn patch_song(song: &Song, patch: &Value) -> Result<Song, String> {
    let mut s: Song = patched(song, patch)?;
    s.id = song.id; // el identificador no se cambia
    validate_song(&s)?;
    Ok(s)
}

pub fn patch_setlist(sl: &Setlist, patch: &Value, lib: &Library) -> Result<Setlist, String> {
    let mut n: Setlist = patched(sl, patch)?;
    n.id = sl.id;
    for it in &n.items {
        if !it.is_guide() && lib.song(it.song_id).is_none() {
            return Err(format!("La canción {} no existe", it.song_id));
        }
    }
    Ok(n)
}

pub fn patch_track(t: &TrackDef, patch: &Value) -> Result<TrackDef, String> {
    patched(t, patch)
}

fn validate_song(s: &Song) -> Result<(), String> {
    if !(20.0..=300.0).contains(&s.bpm) {
        return Err(format!("El tempo original debe estar entre 20 y 300 bpm (es {})", s.bpm));
    }
    if s.lead_bars > 64 || s.tail_bars > 64 {
        return Err("El silencio al principio y al final debe ser de 64 compases como mucho".into());
    }
    if s.beats_per_bar == 0 || s.beats_per_bar > 16 {
        return Err("Los tiempos por compás deben estar entre 1 y 16".into());
    }
    for (i, t) in s.tracks.iter().enumerate() {
        if t.out == 0 || t.out > 128 {
            return Err(format!("Pista {}: la salida debe estar entre 1 y 128", i + 1));
        }
        if !(1..=2).contains(&t.out_count) {
            return Err(format!("Pista {}: out_count debe ser 1 o 2", i + 1));
        }
        if !(-60.0..=12.0).contains(&t.gain_db) {
            return Err(format!("Pista {}: la ganancia debe estar entre -60 y +12 dB", i + 1));
        }
        for c in &t.clips {
            if c.len_beats <= 0.0 || c.pos_beat < 0.0 || c.src_beat < 0.0 {
                return Err(format!("Pista {}: clip con valores no válidos", i + 1));
            }
        }
    }
    for p in &s.tempo {
        if !(20.0..=300.0).contains(&p.bpm) || p.beat < 0.0 {
            return Err("Cambio de tempo no válido (bpm entre 20 y 300, posición ≥ 0)".into());
        }
    }
    for sec in &s.sections {
        if sec.beat < 0.0 {
            return Err("Una sección tiene posición negativa".into());
        }
    }
    Ok(())
}

pub fn song_summary(s: &Song) -> Value {
    json!({
        "id": s.id,
        "name": s.name,
        "bpm": s.bpm,
        "beats_per_bar": s.beats_per_bar,
        "tracks": s.tracks.len(),
        "sections": s.sections.len(),
        "tempo_changes": s.tempo.len(),
        "has_scene": s.scene.is_some(),
    })
}

pub fn setlist_summary(sl: &Setlist, lib: &Library) -> Value {
    json!({
        "id": sl.id,
        "name": sl.name,
        "songs": sl.items.iter().map(|i| json!({
            "song_id": i.song_id,
            "name": i.title(lib),
            "guide": i.is_guide(),
            "after_song": i.after_song.label(),
        })).collect::<Vec<_>>(),
    })
}

/// Operaciones de edición de clips sobre todas las pistas.
#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ClipOp {
    /// Divide en `beat` (en todas las pistas, o solo en `tracks`, índices base 0).
    Split { beat: f64, tracks: Option<Vec<usize>> },
    /// Inserta una copia del rango justo después, desplazando el resto.
    DuplicateRange { from: f64, to: f64 },
    /// Borra el rango; con `ripple` (por defecto) cierra el hueco.
    DeleteRange { from: f64, to: f64, ripple: Option<bool> },
    /// Mueve el rango a `dest` (posición en la canción antes de empezar la operación).
    MoveRange { from: f64, to: f64, dest: f64 },
}

/// Aplica una operación. `full_lens[i]` es la duración en tiempos del archivo de la pista `i`.
pub fn apply_clip_op(song: &mut Song, op: &ClipOp, full_lens: &[f64]) -> Result<(), String> {
    clips::materialize(song, full_lens);
    if song.tracks.iter().any(|t| t.clips.is_empty()) {
        return Err("Hay pistas cuyo audio no se pudo leer; no se pueden editar sus clips".into());
    }
    let ordered = |a: f64, b: f64| if a <= b { (a, b) } else { (b, a) };
    match op {
        ClipOp::Split { beat, tracks } => clips::split_at(song, beat.max(0.0), tracks.as_deref()),
        ClipOp::DuplicateRange { from, to } => {
            let (a, b) = ordered(*from, *to);
            if b - a < 1e-6 {
                return Err("El rango está vacío".into());
            }
            clips::duplicate_range(song, a, b);
        }
        ClipOp::DeleteRange { from, to, ripple } => {
            let (a, b) = ordered(*from, *to);
            if b - a < 1e-6 {
                return Err("El rango está vacío".into());
            }
            clips::delete_range(song, a, b, ripple.unwrap_or(true));
        }
        ClipOp::MoveRange { from, to, dest } => {
            let (a, b) = ordered(*from, *to);
            if b - a < 1e-6 {
                return Err("El rango está vacío".into());
            }
            if *dest > a && *dest < b {
                return Err("El destino cae dentro del propio rango".into());
            }
            let cb = clips::copy_range(song, a, b);
            clips::delete_range(song, a, b, true);
            let d = if *dest >= b { dest - (b - a) } else { *dest };
            clips::insert_at(song, d.max(0.0), &cb);
        }
    }
    for t in &mut song.tracks {
        t.clips.retain(|c: &ClipDef| c.len_beats > 1e-6);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clips::merge_contiguous;
    use crate::{Section, Song, TrackDef};

    #[test]
    fn fusion_rfc7386() {
        let mut t = json!({"a": 1, "b": {"c": 2, "d": 3}, "l": [1, 2]});
        merge_patch(&mut t, &json!({"b": {"c": 9, "d": null}, "l": [7], "n": {"x": 1}}));
        assert_eq!(t, json!({"a": 1, "b": {"c": 9}, "l": [7], "n": {"x": 1}}));
        merge_patch(&mut t, &json!(5));
        assert_eq!(t, json!(5));
    }

    #[test]
    fn cambiar_una_cancion_valida_y_conserva_el_id() {
        let s = Song { id: 7, name: "A".into(), ..Default::default() };
        let n = patch_song(&s, &json!({"name": "B", "bpm": 98.5, "id": 99, "sections": [{"name": "Estribillo", "beat": 16.0}]})).unwrap();
        assert_eq!((n.id, n.name.as_str(), n.bpm), (7, "B", 98.5));
        assert_eq!(n.sections[0].name, "Estribillo");
        assert!(patch_song(&s, &json!({"bpm": 5})).unwrap_err().contains("entre 20 y 300"));
        assert!(patch_song(&s, &json!({"beats_per_bar": 0})).is_err());
        assert!(patch_song(&s, &json!({"bpm": "rápido"})).unwrap_err().contains("no son válidos"));
        assert!(patch_song(&s, &json!({"tracks": [{"name": "x", "out": 0}]})).is_err());
        assert!(patch_song(&s, &json!({"tracks": [{"name": "x", "gain_db": 40}]})).is_err());
    }

    #[test]
    fn setlist_solo_admite_canciones_que_existen() {
        let mut lib = Library::default();
        let a = lib.add_song(Song::default());
        let sl = Setlist::default();
        let ok = patch_setlist(&sl, &json!({"items": [{"song_id": a, "after_song": "Continue"}]}), &lib).unwrap();
        assert_eq!(ok.items[0].song_id, a);
        assert_eq!(ok.items[0].after_song, crate::AfterSong::Continue);
        assert!(patch_setlist(&sl, &json!({"items": [{"song_id": 999}]}), &lib).unwrap_err().contains("no existe"));
        assert!(patch_setlist(&sl, &json!({"items": [{"song_id": a, "after_song": "Inventada"}]}), &lib).is_err());
    }

    fn song(lens: &[f64]) -> Song {
        let mut s = Song { bpm: 120.0, ..Default::default() };
        for i in 0..lens.len() {
            s.tracks.push(TrackDef { name: format!("t{i}"), ..Default::default() });
        }
        s
    }

    #[test]
    fn operaciones_de_clips_desde_json() {
        let op: ClipOp = serde_json::from_value(json!({"op": "duplicate_range", "from": 16.0, "to": 32.0})).unwrap();
        let mut s = song(&[64.0]);
        s.sections.push(Section { name: "F".into(), beat: 48.0, ..Default::default() });
        apply_clip_op(&mut s, &op, &[64.0]).unwrap();
        assert_eq!(s.sections[0].beat, 64.0);
        assert_eq!(merge_contiguous(&s.tracks[0].clips).iter().map(|c| c.pos_beat + c.len_beats).fold(0.0, f64::max), 80.0);

        let mut s = song(&[48.0]);
        let mv: ClipOp = serde_json::from_value(json!({"op": "move_range", "from": 16.0, "to": 32.0, "dest": 48.0})).unwrap();
        apply_clip_op(&mut s, &mv, &[48.0]).unwrap();
        // A C B
        let m = merge_contiguous(&s.tracks[0].clips);
        assert_eq!(
            m.iter().map(|c| (c.src_beat, c.len_beats, c.pos_beat)).collect::<Vec<_>>(),
            vec![(0.0, 16.0, 0.0), (32.0, 16.0, 16.0), (16.0, 16.0, 32.0)]
        );

        let mut s = song(&[48.0]);
        let bad: ClipOp = serde_json::from_value(json!({"op": "move_range", "from": 16.0, "to": 32.0, "dest": 20.0})).unwrap();
        assert!(apply_clip_op(&mut s, &bad, &[48.0]).is_err());
        let empty: ClipOp = serde_json::from_value(json!({"op": "delete_range", "from": 5.0, "to": 5.0})).unwrap();
        assert!(apply_clip_op(&mut s, &empty, &[48.0]).is_err());
        // Sin conocer la duración de una pista, no se edita.
        let mut s = song(&[48.0]);
        let split: ClipOp = serde_json::from_value(json!({"op": "split", "beat": 8.0})).unwrap();
        assert!(apply_clip_op(&mut s, &split, &[0.0]).is_err());
        assert!(serde_json::from_value::<ClipOp>(json!({"op": "explotar"})).is_err());
    }

    #[test]
    fn resumenes() {
        let mut lib = Library::default();
        let a = lib.add_song(Song { name: "Uno".into(), ..Default::default() });
        let sl = lib.add_setlist(Setlist { name: "Set".into(), items: vec![crate::SetItem::new(a)], ..Default::default() });
        assert_eq!(song_summary(lib.song(a).unwrap())["name"], "Uno");
        let r = setlist_summary(lib.setlist(sl).unwrap(), &lib);
        assert_eq!(r["songs"][0]["name"], "Uno");
    }
}
