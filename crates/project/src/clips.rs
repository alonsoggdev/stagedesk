//! Edición de clips: dividir, duplicar, copiar, pegar, recortar y borrar, siempre en tiempos
//! (negras) de la rejilla. Las operaciones de rango «insertan» y desplazan el resto, como
//! cuando reordenas una estrofa o duplicas un estribillo.

use crate::{Section, Song, TempoPoint, TrackDef};
use serde::{Deserialize, Serialize};

const EPS: f64 = 1e-6;

/// Un trozo del audio de una pista colocado en la línea de tiempo.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ClipDef {
    /// Dónde empieza dentro del archivo, en tiempos del audio original.
    pub src_beat: f64,
    pub len_beats: f64,
    /// Dónde está en la línea de tiempo de la canción.
    pub pos_beat: f64,
}

impl ClipDef {
    pub fn end(&self) -> f64 {
        self.pos_beat + self.len_beats
    }
}

impl TrackDef {
    /// Los clips de la pista; sin clips propios, el archivo entero desde el principio.
    pub fn effective_clips(&self, full_len_beats: f64) -> Vec<ClipDef> {
        if self.clips.is_empty() {
            vec![ClipDef { src_beat: 0.0, len_beats: full_len_beats.max(0.0), pos_beat: 0.0 }]
        } else {
            let mut v = self.clips.clone();
            v.sort_by(|a, b| a.pos_beat.total_cmp(&b.pos_beat));
            v
        }
    }
}

/// Une los clips que continúan exactamente donde acaba el anterior (mismo audio seguido, sin hueco):
/// se estiran de una vez y un corte sin mover nada no cambia el sonido.
pub fn merge_contiguous(clips: &[ClipDef]) -> Vec<ClipDef> {
    let mut sorted = clips.to_vec();
    sorted.sort_by(|a, b| a.pos_beat.total_cmp(&b.pos_beat));
    let mut out: Vec<ClipDef> = Vec::new();
    for c in sorted {
        if c.len_beats <= EPS {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if (last.end() - c.pos_beat).abs() < EPS && (last.src_beat + last.len_beats - c.src_beat).abs() < EPS {
                last.len_beats += c.len_beats;
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// Da a todas las pistas clips propios (necesario antes de editarlas). `full_lens[i]` es la duración
/// del archivo de la pista `i` en tiempos; si no se sabe (no cargado) se usa 0 y la pista no se toca.
pub fn materialize(song: &mut Song, full_lens: &[f64]) {
    for (i, t) in song.tracks.iter_mut().enumerate() {
        if t.clips.is_empty() {
            let len = full_lens.get(i).copied().unwrap_or(0.0);
            if len > EPS {
                t.clips = t.effective_clips(len);
            }
        }
    }
}

fn split_track(t: &mut TrackDef, beat: f64) {
    let mut out = Vec::with_capacity(t.clips.len() + 1);
    for c in t.clips.drain(..) {
        if c.pos_beat + EPS < beat && beat < c.end() - EPS {
            let left = beat - c.pos_beat;
            out.push(ClipDef { src_beat: c.src_beat, len_beats: left, pos_beat: c.pos_beat });
            out.push(ClipDef { src_beat: c.src_beat + left, len_beats: c.len_beats - left, pos_beat: beat });
        } else {
            out.push(c);
        }
    }
    t.clips = out;
}

/// Divide en `beat` los clips que lo cruzan. `tracks`: solo esas pistas, o todas si es `None`.
pub fn split_at(song: &mut Song, beat: f64, tracks: Option<&[usize]>) {
    for (i, t) in song.tracks.iter_mut().enumerate() {
        if tracks.map(|ts| ts.contains(&i)).unwrap_or(true) {
            split_track(t, beat);
        }
    }
}

/// Lo copiado de un rango, con posiciones relativas al inicio del rango.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Clipboard {
    pub len: f64,
    pub clips: Vec<(usize, ClipDef)>,
    pub sections: Vec<Section>,
    /// Tempo en vigor al principio del rango y cambios dentro del rango (posiciones relativas).
    pub tempo: Vec<TempoPoint>,
}

/// Copia el rango [a, b) de todas las pistas (las pistas sin clips propios deben estar materializadas).
pub fn copy_range(song: &Song, a: f64, b: f64) -> Clipboard {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let mut clips = Vec::new();
    for (i, t) in song.tracks.iter().enumerate() {
        for c in &t.clips {
            let lo = c.pos_beat.max(a);
            let hi = c.end().min(b);
            if hi - lo > EPS {
                clips.push((
                    i,
                    ClipDef { src_beat: c.src_beat + (lo - c.pos_beat), len_beats: hi - lo, pos_beat: lo - a },
                ));
            }
        }
    }
    let sections = song
        .sections
        .iter()
        .filter(|s| s.beat >= a - EPS && s.beat < b - EPS)
        .map(|s| Section { beat: s.beat - a, ..s.clone() })
        .collect();
    let map = song.tempo_map();
    let mut tempo = vec![TempoPoint { beat: 0.0, bpm: map.bpm_at_beat(a), ramp: false }];
    for p in song.tempo.iter().filter(|p| p.beat > a + EPS && p.beat < b - EPS) {
        tempo.push(TempoPoint { beat: p.beat - a, bpm: p.bpm, ramp: p.ramp });
    }
    Clipboard { len: b - a, clips, sections, tempo }
}

/// Quita los puntos de tempo que no cambian nada (mismo valor que el anterior, sin rampa).
fn simplify_tempo(song: &mut Song) {
    song.tempo.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    let mut cur = song.bpm;
    let mut out: Vec<TempoPoint> = Vec::new();
    for p in song.tempo.drain(..) {
        if !p.ramp && (p.bpm - cur).abs() < 1e-9 {
            continue;
        }
        cur = p.bpm;
        out.push(p);
    }
    song.tempo = out;
}

/// Inserta lo copiado en `at`, desplazando hacia delante todo lo que empieza a partir de ahí
/// (clips, secciones y cambios de tempo). El tempo de alrededor se conserva.
pub fn insert_at(song: &mut Song, at: f64, clip: &Clipboard) {
    let map_before = song.tempo_map();
    let tempo_at = map_before.bpm_at_beat(at);
    split_at(song, at, None);
    for t in &mut song.tracks {
        for c in &mut t.clips {
            if c.pos_beat >= at - EPS {
                c.pos_beat += clip.len;
            }
        }
    }
    for s in &mut song.sections {
        if s.beat >= at - EPS {
            s.beat += clip.len;
        }
    }
    for p in &mut song.tempo {
        if p.beat >= at - EPS {
            p.beat += clip.len;
        }
    }
    for (ti, c) in &clip.clips {
        if let Some(t) = song.tracks.get_mut(*ti) {
            t.clips.push(ClipDef { pos_beat: c.pos_beat + at, ..c.clone() });
        }
    }
    song.sections.extend(clip.sections.iter().map(|s| Section { beat: s.beat + at, ..s.clone() }));
    // El copiado empieza con su tempo y, al terminar, se vuelve al que había.
    for p in &clip.tempo {
        song.tempo.push(TempoPoint { beat: p.beat + at, bpm: p.bpm, ramp: p.ramp });
    }
    song.tempo.push(TempoPoint { beat: at + clip.len, bpm: tempo_at, ramp: false });
    simplify_tempo(song);
    for t in &mut song.tracks {
        t.clips.sort_by(|a, b| a.pos_beat.total_cmp(&b.pos_beat));
    }
    song.sections.sort_by(|a, b| a.beat.total_cmp(&b.beat));
}

/// Borra el rango [a, b) de todas las pistas. Con `ripple` cierra el hueco desplazando lo posterior.
pub fn delete_range(song: &mut Song, a: f64, b: f64, ripple: bool) {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let len = b - a;
    if len <= EPS {
        return;
    }
    let map = song.tempo_map();
    let tempo_at_b = map.bpm_at_beat(b);
    split_at(song, a, None);
    split_at(song, b, None);
    for t in &mut song.tracks {
        t.clips.retain(|c| !(c.pos_beat >= a - EPS && c.end() <= b + EPS));
        if ripple {
            for c in &mut t.clips {
                if c.pos_beat >= b - EPS {
                    c.pos_beat -= len;
                }
            }
        }
    }
    song.sections.retain(|s| !(s.beat >= a - EPS && s.beat < b - EPS));
    song.tempo.retain(|p| !(p.beat >= a - EPS && p.beat < b - EPS));
    if ripple {
        for s in &mut song.sections {
            if s.beat >= b - EPS {
                s.beat -= len;
            }
        }
        for p in &mut song.tempo {
            if p.beat >= b - EPS {
                p.beat -= len;
            }
        }
        // Tras cerrar el hueco manda el tempo que había justo después del rango.
        song.tempo.push(TempoPoint { beat: a, bpm: tempo_at_b, ramp: false });
    }
    simplify_tempo(song);
}

/// Duplica el rango [a, b) insertando la copia justo después.
pub fn duplicate_range(song: &mut Song, a: f64, b: f64) {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    let clip = copy_range(song, a, b);
    insert_at(song, b, &clip);
}

/// Ajusta un clip a límites válidos: dentro del archivo y sin longitud nula.
pub fn clamp_clip(c: &mut ClipDef, full_len: f64) {
    c.pos_beat = c.pos_beat.max(0.0);
    c.src_beat = c.src_beat.clamp(0.0, (full_len - 0.0625).max(0.0));
    c.len_beats = c.len_beats.clamp(0.0625, (full_len - c.src_beat).max(0.0625));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Song, TrackDef};

    fn song(lens: &[f64]) -> Song {
        let mut s = Song { bpm: 120.0, ..Default::default() };
        for (i, _) in lens.iter().enumerate() {
            s.tracks.push(TrackDef { name: format!("t{i}"), ..Default::default() });
        }
        materialize(&mut s, lens);
        s
    }

    fn c(src: f64, len: f64, pos: f64) -> ClipDef {
        ClipDef { src_beat: src, len_beats: len, pos_beat: pos }
    }

    #[test]
    fn sin_clips_propios_se_toca_el_archivo_entero() {
        let t = TrackDef::default();
        assert_eq!(t.effective_clips(64.0), vec![c(0.0, 64.0, 0.0)]);
        let s = song(&[32.0, 48.0]);
        assert_eq!(s.tracks[1].clips, vec![c(0.0, 48.0, 0.0)]);
    }

    #[test]
    fn dividir_y_volver_a_unir_no_cambia_nada() {
        let mut s = song(&[32.0]);
        split_at(&mut s, 12.0, None);
        assert_eq!(s.tracks[0].clips, vec![c(0.0, 12.0, 0.0), c(12.0, 20.0, 12.0)]);
        assert_eq!(merge_contiguous(&s.tracks[0].clips), vec![c(0.0, 32.0, 0.0)]);
        // Dividir fuera o justo en un borde no hace nada.
        split_at(&mut s, 0.0, None);
        split_at(&mut s, 32.0, None);
        split_at(&mut s, 12.0, None);
        assert_eq!(s.tracks[0].clips.len(), 2);
    }

    #[test]
    fn duplicar_un_estribillo_inserta_y_desplaza_lo_demas() {
        let mut s = song(&[64.0, 64.0]);
        s.sections.push(Section { name: "Estribillo".into(), beat: 16.0, ..Default::default() });
        s.sections.push(Section { name: "Final".into(), beat: 48.0, ..Default::default() });
        duplicate_range(&mut s, 16.0, 32.0);
        for t in &s.tracks {
            // La copia (src 16..32) sigue en el audio original justo en 32: queda un solo bloque.
            assert_eq!(merge_contiguous(&t.clips), vec![c(0.0, 32.0, 0.0), c(16.0, 48.0, 32.0)]);
        }
        // La sección copiada y el final desplazado 16 tiempos.
        let beats: Vec<(String, f64)> = s.sections.iter().map(|x| (x.name.clone(), x.beat)).collect();
        assert_eq!(
            beats,
            vec![("Estribillo".to_string(), 16.0), ("Estribillo".to_string(), 32.0), ("Final".to_string(), 64.0)]
        );
    }

    #[test]
    fn borrar_cerrando_el_hueco_y_dejandolo() {
        let mut s = song(&[64.0]);
        delete_range(&mut s, 16.0, 32.0, true);
        assert_eq!(merge_contiguous(&s.tracks[0].clips), vec![c(0.0, 16.0, 0.0), c(32.0, 32.0, 16.0)]);
        let mut s = song(&[64.0]);
        delete_range(&mut s, 16.0, 32.0, false);
        assert_eq!(merge_contiguous(&s.tracks[0].clips), vec![c(0.0, 16.0, 0.0), c(32.0, 32.0, 32.0)]);
    }

    #[test]
    fn mover_una_estrofa_con_cortar_y_pegar() {
        // Estructura A(0-16) B(16-32) C(32-48): llevar B al final.
        let mut s = song(&[48.0]);
        let clip = copy_range(&s, 16.0, 32.0);
        delete_range(&mut s, 16.0, 32.0, true);
        insert_at(&mut s, 32.0, &clip);
        // Ahora suena A C B: A(src0) C(src32) B(src16).
        assert_eq!(
            merge_contiguous(&s.tracks[0].clips),
            vec![c(0.0, 16.0, 0.0), c(32.0, 16.0, 16.0), c(16.0, 16.0, 32.0)]
        );
    }

    #[test]
    fn el_tempo_de_alrededor_se_conserva_al_insertar_y_borrar() {
        let mut s = song(&[64.0]);
        s.tempo = vec![TempoPoint { beat: 32.0, bpm: 90.0, ramp: false }];
        // Duplicar un rango sin cambios de tempo (0-16): todo lo posterior se desplaza.
        duplicate_range(&mut s, 0.0, 16.0);
        assert_eq!(s.tempo, vec![TempoPoint { beat: 48.0, bpm: 90.0, ramp: false }]);
        // Duplicar un rango que contiene el cambio (40-56 incluye el punto en 48): la copia empieza a 120
        // por llevar el tempo que tenía su inicio, y después se vuelve a 90.
        let map = s.tempo_map();
        assert_eq!(map.bpm_at_beat(40.0), 120.0);
        let before_after = s.tempo_map().bpm_at_beat(70.0);
        duplicate_range(&mut s, 40.0, 56.0);
        let m = s.tempo_map();
        assert_eq!(m.bpm_at_beat(40.0), 120.0);
        assert_eq!(m.bpm_at_beat(50.0), 90.0);
        assert_eq!(m.bpm_at_beat(56.0), 120.0); // la copia vuelve a empezar a 120
        assert_eq!(m.bpm_at_beat(62.0), 120.0);
        assert_eq!(m.bpm_at_beat(66.0), 90.0); // y repite su cambio a 90 a mitad
        assert_eq!(m.bpm_at_beat(70.0 + 16.0), before_after);
    }

    #[test]
    fn recorte_se_mantiene_dentro_del_archivo() {
        let mut x = c(30.0, 10.0, -3.0);
        clamp_clip(&mut x, 32.0);
        assert_eq!(x.pos_beat, 0.0);
        assert!(x.src_beat + x.len_beats <= 32.0 + 1e-9);
        let mut y = c(0.0, 0.0, 4.0);
        clamp_clip(&mut y, 32.0);
        assert!(y.len_beats > 0.0);
    }

    #[test]
    fn rango_vacio_o_invertido() {
        let mut s = song(&[16.0]);
        delete_range(&mut s, 8.0, 8.0, true);
        assert_eq!(s.tracks[0].clips.len(), 1);
        let a = copy_range(&s, 12.0, 4.0);
        assert_eq!(a.len, 8.0);
    }
}
