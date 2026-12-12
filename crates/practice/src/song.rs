//! Prepara una canción para practicar: todo a estéreo, con la velocidad elegida.

use stagedeck_engine::{wav, Click, Clip, Song as EngineSong, Track};
use stagedeck_project::{resolve_path, Song, TempoMap, TempoPoint};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Audio {
    pub data: Arc<Vec<f32>>,
    pub channels: usize,
    pub rate: u32,
}

pub type Cache = HashMap<PathBuf, Arc<Audio>>;

pub struct Part {
    pub name: String,
    pub channels: usize,
    pub clips: Vec<Clip>,
    pub gain: f32,
    pub muted: bool,
    pub solo: bool,
    pub volume: f32,
}

pub struct Ready {
    pub song: Song,
    pub map: TempoMap,
    pub rate: u32,
    pub parts: Vec<Part>,
    pub click: Option<Click>,
    /// Fotogramas totales, con el silencio del final.
    pub end: u64,
    pub cache: Cache,
    pub warnings: Vec<String>,
}

/// El mapa de tempo de la canción a `speed` veces su velocidad, sin cambiar el tono.
pub fn map_at(song: &Song, speed: f64) -> TempoMap {
    if (speed - 1.0).abs() < 1e-3 {
        return song.tempo_map();
    }
    let mut points = vec![TempoPoint { beat: 0.0, bpm: song.bpm * speed, ramp: false }];
    points.extend(song.tempo.iter().map(|p| TempoPoint { bpm: p.bpm * speed, ..p.clone() }));
    TempoMap::new(song.bpm, &points).with_lead(song.lead_bars, song.beats_per_bar)
}

pub fn build(song: Song, base: &Path, speed: f64, mut cache: Cache) -> Result<Ready, String> {
    let map = map_at(&song, speed);
    let changed = (speed - 1.0).abs() >= 1e-3;
    let mut warnings = Vec::new();
    let mut rate = 0;
    let mut parts = Vec::new();
    for t in &song.tracks {
        let path = resolve_path(&t.path, base);
        let audio = match cache.get(&path) {
            Some(a) => a.clone(),
            None => match wav::load(&path) {
                Ok(l) => {
                    let a = Arc::new(Audio { data: Arc::new(l.data), channels: l.channels.max(1) as usize, rate: l.sample_rate });
                    cache.insert(path.clone(), a.clone());
                    a
                }
                Err(e) => {
                    warnings.push(format!("«{}»: {e:#}", t.name));
                    continue;
                }
            },
        };
        if rate == 0 {
            rate = audio.rate;
        }
        let audio = if audio.rate == rate {
            audio
        } else {
            let data = wav::resample(&audio.data, audio.channels, audio.rate, rate);
            let a = Arc::new(Audio { data: Arc::new(data), channels: audio.channels, rate });
            cache.insert(path.clone(), a.clone());
            a
        };
        // Al cambiar la velocidad se estiran todas, también las que en la mesa no siguen el tempo.
        let mut track = t.clone();
        track.follow_tempo |= changed;
        let clips = stagedeck_render::track_clips(&track, song.bpm, &map, &audio.data, audio.channels, audio.rate, |run| {
            Some(Arc::new(stagedeck_render::warp_run(&audio.data, audio.channels, audio.rate, run, &map)))
        });
        parts.push(Part {
            name: t.name.clone(),
            channels: audio.channels,
            clips,
            gain: t.gain_linear(),
            muted: t.muted,
            solo: false,
            volume: 1.0,
        });
    }
    if rate == 0 {
        rate = 48_000;
    }
    // El final y el clic se calculan sobre las pistas tal como van a sonar.
    let mut probe = EngineSong::default();
    for p in &parts {
        probe.tracks.push(Track::with_clips("", rate, p.channels, p.clips.clone(), &[], 1.0));
    }
    stagedeck_render::finish_song(&mut probe, &song, &map, rate, 0, 0.5);
    let end = probe.total_frames();
    Ok(Ready { click: probe.click, end, song, map, rate, parts, cache, warnings })
}

impl Ready {
    /// Lo que se entrega al motor, con los silenciados, solos y volúmenes actuales.
    pub fn engine_song(&self, master: f32) -> EngineSong {
        let any_solo = self.parts.iter().any(|p| p.solo);
        let mut tracks: Vec<Track> = self
            .parts
            .iter()
            .map(|p| {
                let audible = if any_solo { p.solo } else { !p.muted };
                let gain = if audible { p.gain * p.volume * master } else { 0.0 };
                Track::with_clips(p.name.clone(), self.rate, p.channels, p.clips.clone(), &[0, 1], gain)
            })
            .collect();
        if self.end > 0 {
            // Marca el final aunque no haya audio hasta allí.
            let clip = Clip::new(self.end - 1, Arc::new(vec![0.0]), 0, 0);
            tracks.push(Track::with_clips("", self.rate, 1, vec![clip], &[], 1.0));
        }
        EngineSong::new(tracks, self.click.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_media_velocidad_todo_dura_el_doble() {
        let song = Song { bpm: 120.0, lead_bars: 1, ..Default::default() };
        let normal = map_at(&song, 1.0);
        let slow = map_at(&song, 0.5);
        assert!((slow.time_at_beat(8.0) - 2.0 * normal.time_at_beat(8.0)).abs() < 1e-9);
    }
}
