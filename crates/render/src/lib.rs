//! Convierte una canción del proyecto en lo que suena: clips, estirado por tempo, silencios y clic.
//! Lo usan la app de escritorio y la de práctica (Android), para que suenen igual.

use stagedeck_engine::stretch::render_warped;
use stagedeck_engine::{Click, Clip, Song as EngineSong, Track};
use stagedeck_project::clips::merge_contiguous;
use stagedeck_project::{ClipDef, Song, TempoMap, TrackDef};
use std::sync::Arc;

/// Los trozos seguidos de una pista, a partir de la duración de su audio.
pub fn track_runs(t: &TrackDef, bpm0: f64, audio_secs: f64) -> Vec<ClipDef> {
    merge_contiguous(&t.effective_clips(audio_secs * bpm0 / 60.0))
}

/// Estira el trozo `run` (en tiempos del audio original) para que cada tiempo caiga donde dice el mapa,
/// partiendo de su posición en la canción.
pub fn warp_run(data: &[f32], channels: usize, rate: u32, run: &ClipDef, map: &TempoMap) -> Vec<f32> {
    let bpm0 = map.bpm0();
    let ch = channels.max(1);
    let frames = data.len() / ch;
    let a = ((run.src_beat * 60.0 / bpm0 * rate as f64).round() as usize).min(frames);
    let b = (((run.src_beat + run.len_beats) * 60.0 / bpm0 * rate as f64).round() as usize).min(frames);
    let slice = &data[a * ch..b.max(a) * ch];
    let secs = slice.len() as f64 / ch as f64 / rate as f64;
    if secs <= 0.0 {
        return Vec::new();
    }
    let t0 = map.time_at_beat(run.pos_beat);
    let mut knots: Vec<(f64, f64)> = Vec::new();
    let mut beat = 0.0;
    while beat < run.len_beats {
        let src = beat * 60.0 / bpm0;
        if src < secs - 1e-6 {
            knots.push((map.time_at_beat(run.pos_beat + beat) - t0, src));
        }
        beat += 0.25;
    }
    knots.push((map.time_at_beat(run.pos_beat + run.len_beats) - t0, secs));
    render_warped(slice, ch, rate, &knots)
}

/// Los clips de una pista listos para el motor. `stretched` da el audio ya estirado de un trozo;
/// se usa solo si la pista sigue el tempo y el mapa no es el original.
pub fn track_clips(
    t: &TrackDef,
    bpm0: f64,
    map: &TempoMap,
    data: &Arc<Vec<f32>>,
    channels: usize,
    rate: u32,
    stretched: impl Fn(&ClipDef) -> Option<Arc<Vec<f32>>>,
) -> Vec<Clip> {
    let ch = channels.max(1);
    let frames = data.len() / ch;
    let secs = frames as f64 / rate as f64;
    let whole_beats = secs * bpm0 / 60.0;
    let warp = t.follow_tempo && !map.is_identity();
    let mut clips = Vec::new();
    for run in track_runs(t, bpm0, secs) {
        let start = (map.time_at_beat(run.pos_beat) * rate as f64).round() as u64;
        let data = if warp {
            match stretched(&run) {
                Some(d) => d,
                None => continue,
            }
        } else if run.src_beat <= 1e-9 && run.len_beats >= whole_beats - 1e-6 {
            data.clone()
        } else {
            let a = (run.src_beat * 60.0 / bpm0 * rate as f64).round() as usize;
            let b = ((run.src_beat + run.len_beats) * 60.0 / bpm0 * rate as f64).round() as usize;
            let (a, b) = (a.min(frames), b.min(frames));
            Arc::new(data[a * ch..b.max(a) * ch].to_vec())
        };
        clips.push(Clip::new(start, data, 32, 32));
    }
    clips
}

/// Completa la canción: el silencio extra del final y el metrónomo (salida `click_out`, base 0).
pub fn finish_song(out: &mut EngineSong, song: &Song, map: &TempoMap, rate: u32, click_out: usize, click_gain: f32) {
    // Silencio extra al final: una pista muda, sin salidas, que alarga la canción.
    let mut end = out.total_frames();
    if end == 0 {
        end = (map.lead() * rate as f64).round() as u64;
    }
    if song.tail_bars > 0 {
        let last = map.beat_at_time(end as f64 / rate as f64);
        let spb = 60.0 / map.bpm_at_beat(last).max(1.0);
        end += (song.tail_bars as f64 * song.beats_per_bar.max(1) as f64 * spb * rate as f64).round() as u64;
    }
    if end > out.total_frames() {
        let clip = Clip::new(end - 1, Arc::new(vec![0.0f32]), 0, 0);
        out.tracks.push(Track::with_clips("silencio", rate, 1, vec![clip], &[], 1.0));
    }
    let total_secs = out.total_frames() as f64 / rate as f64;
    let last_beat = map.beat_at_time(total_secs).ceil() as usize + 1;
    // El metrónomo también marca los compases de silencio del principio (cuenta de entrada).
    let lead_beats = song.lead_bars as usize * song.beats_per_bar.max(1) as usize;
    let mut beats: Vec<u64> =
        (0..lead_beats).map(|b| (b as f64 * map.lead() / lead_beats as f64 * rate as f64).round() as u64).collect();
    beats.extend((0..=last_beat).map(|b| (map.time_at_beat(b as f64) * rate as f64).round() as u64));
    out.click = Some(Click {
        bpm: song.bpm.max(1.0),
        out: click_out,
        gain: click_gain,
        beats_per_bar: song.beats_per_bar.max(1),
        beats: Some(Arc::new(beats)),
    });
}
