//! Modo directo: reproduce una setlist canción a canción. Al terminar cada una, según lo que se haya
//! elegido para esa canción, se detiene a esperar la señal o sigue sola con la siguiente.
//!
//! El motor solo tiene cargadas la canción en curso y la siguiente (una «ventana»): al terminar la
//! primera, la ventana se corre una canción y se carga la siguiente en segundo plano. Así la memoria
//! no crece con el tamaño de la setlist.

use super::*;
use stagedeck_engine::{Item, PosMode, Program};
use stagedeck_project::{Setlist, TempoMap};

/// Una canción lista para sonar.
#[derive(Clone)]
pub struct Prepared {
    pub song: EngineSong,
    pub total: u64,
    pub map: TempoMap,
    /// Forma de onda de los stems (sin el metrónomo), para la línea de tiempo del directo.
    pub wave: crate::wave::Wave,
}

#[derive(Clone)]
pub struct Want {
    pub first: usize,
    pub mode: PosMode,
    /// Tras cargar, colocarse tantos segundos antes de que entre la siguiente canción.
    pub seek_before_b: Option<f64>,
}

pub struct Live {
    pub set_id: u64,
    /// Índice (en la setlist) del primer elemento del programa cargado.
    pub win_first: usize,
    pub starts: Vec<u64>,
    pub totals: Vec<u64>,
    pub names: Vec<String>,
    pub loaded: bool,
    pub want: Option<Want>,
    pub used_outs: Vec<usize>,
    /// Última canción de la que ya se envió (o se descartó) la escena.
    pub last_scene_cur: Option<usize>,
    pub scene_msg: String,
}

impl App {
    /// ¿Están cargados los WAV de la canción? Si no, lanza la carga.
    fn ensure_wavs(&mut self, song: &Song, ctx: &egui::Context) -> bool {
        let base = self.base_dir();
        let now = Instant::now();
        let mut load = Vec::new();
        let mut all = true;
        for t in &song.tracks {
            let p = resolve_path(&t.path, &base);
            self.cache_used.insert(p.clone(), now);
            if !self.cache.contains_key(&p) && !self.errors.contains_key(&p) {
                all = false;
                if !self.pending.contains(&p) && !load.contains(&p) {
                    load.push(p);
                }
            }
        }
        if !load.is_empty() {
            for p in &load {
                self.pending.insert(p.clone());
            }
            loader::spawn(load, self.lib.audio.rate, self.tx.clone(), ctx.clone());
        }
        all
    }

    /// Prepara el elemento `idx` de la setlist. Devuelve `true` cuando ya está listo.
    pub(crate) fn prepare(&mut self, set: &Setlist, idx: usize, ctx: &egui::Context) -> bool {
        let Some(item) = set.items.get(idx) else { return true };
        if item.is_guide() {
            // Una guía es silencio sin salidas (medio segundo, o su duración) con el metrónomo: el programa se para al final.
            let key = item.guide_key();
            if self.prepared.contains_key(&key) {
                return true;
            }
            let g = item.guide.clone().unwrap_or_default();
            let Some(e) = self.engine.as_ref() else { return false };
            let rate = e.shared.sample_rate;
            let secs = if g.bars > 0 { g.secs() } else { 0.5 };
            let n = ((secs * rate as f64).round() as usize).max(1);
            let clip = stagedeck_engine::Clip::new(0, Arc::new(vec![0.0f32; n]), 0, 0);
            let tr = stagedeck_engine::Track::with_clips("guía", rate, 1, vec![clip], &[], 1.0);
            let click = (g.bars > 0).then(|| {
                let bpm = g.click_bpm();
                let beats: Vec<u64> = (0..=((secs * bpm / 60.0).ceil() as usize + 1)).map(|b| (b as f64 * 60.0 / bpm * rate as f64).round() as u64).collect();
                stagedeck_engine::Click {
                    bpm,
                    out: self.lib.audio.click_out.max(1) - 1,
                    gain: self.lib.audio.click_gain,
                    beats_per_bar: g.bpb(),
                    beats: Some(Arc::new(beats)),
                }
            });
            let es = stagedeck_engine::Song::new(vec![tr], click);
            let total = es.total_frames();
            let wave: crate::wave::Wave = Default::default();
            let _ = wave.set(vec![]);
            self.prepared.insert(key, Prepared { song: es, total, map: stagedeck_project::Song::default().tempo_map(), wave });
            return true;
        }
        let Some(song) = self.lib.song(item.song_id).cloned() else { return true };
        if self.prepared.contains_key(&song.id) {
            return true;
        }
        if !self.ensure_wavs(&song, ctx) {
            return false;
        }
        let map = song.tempo_map();
        let Some(es) = self.build_song(&song, &map, ctx) else { return false };
        let total = es.total_frames();
        let wave = crate::wave::spawn(es.clone(), self.lib.audio.click_out.max(1) - 1, ctx);
        self.prepared.insert(song.id, Prepared { song: es, total, map, wave });
        true
    }

    pub(crate) fn prepared_for(&self, set: &Setlist, idx: usize) -> Option<&Prepared> {
        let item = set.items.get(idx)?;
        self.prepared.get(&item.guide_key())
    }


    /// Carga en el motor la ventana que empieza en `want.first`. `true` si ya está hecho.
    fn try_load_window(&mut self, live: &mut Live, set: &Setlist, want: &Want, ctx: &egui::Context) -> bool {
        let n = set.items.len();
        if want.first >= n {
            return true;
        }
        let ready_a = self.prepare(set, want.first, ctx);
        let has_b = want.first + 1 < n;
        let ready_b = !has_b || self.prepare(set, want.first + 1, ctx);
        if !(ready_a && ready_b) {
            return false;
        }
        let rate = self.engine.as_ref().map(|e| e.shared.sample_rate).unwrap_or(48_000);
        let Some(a) = self.prepared_for(set, want.first).cloned() else {
            // La canción ya no existe: se salta.
            live.want = Some(Want { first: want.first + 1, ..want.clone() });
            return false;
        };
        let mut items = vec![Item { song: a.song.clone(), start: 0, env: Arc::new(vec![]) }];
        let mut starts = vec![0u64];
        let mut totals = vec![a.total];
        let mut names = vec![set.items[want.first].title(&self.lib)];
        let mut stops = vec![];
        let mut used: Vec<usize> = a.song.tracks.iter().flat_map(|t| t.out_channels()).collect();
        if has_b {
            if let Some(b) = self.prepared_for(set, want.first + 1).cloned() {
                // La siguiente empieza justo donde acaba esta. Si para esta canción se eligió «esperar», la
                // reproducción se detiene ahí y continúa al dar a «play».
                items.push(Item { song: b.song.clone(), start: a.total, env: Arc::new(vec![]) });
                starts.push(a.total);
                totals.push(b.total);
                names.push(set.items[want.first + 1].title(&self.lib));
                if set.items[want.first].waits() {
                    stops.push(a.total);
                }
                used.extend(b.song.tracks.iter().flat_map(|t| t.out_channels()));
            }
        }
        used.push(self.lib.audio.click_out.max(1) - 1);
        used.sort_unstable();
        used.dedup();
        let Some(engine) = self.engine.as_ref() else { return false };
        if let Err(e) = engine.load_program_with(Program { items, stops }, want.mode) {
            self.notice = Some(format!("{e:#}"));
            return true;
        }
        if let (Some(before), true) = (want.seek_before_b, starts.len() > 1) {
            let f = starts[1].saturating_sub((before * rate as f64) as u64);
            engine.shared.seek.store(f as i64, Relaxed);
        }
        live.win_first = want.first;
        live.starts = starts;
        live.totals = totals;
        live.names = names;
        live.used_outs = used;
        live.loaded = true;
        true
    }

    pub(crate) fn enter_live(&mut self, set_id: u64, start_idx: usize, play: bool, seek_before_b: Option<f64>) {
        if self.engine.is_none() {
            self.notice = Some("Para tocar en directo hace falta un dispositivo de audio (botón Audio).".into());
            return;
        }
        if let Some(e) = &self.engine {
            e.shared.playing.store(false, Relaxed);
        }
        self.prepared.clear();
        self.mode = Mode::Live;
        self.live = Some(Live {
            set_id,
            win_first: start_idx,
            starts: vec![],
            totals: vec![],
            names: vec![],
            loaded: false,
            want: Some(Want { first: start_idx, mode: PosMode::Reset { play }, seek_before_b }),
            used_outs: vec![],
            last_scene_cur: None,
            scene_msg: String::new(),
        });
    }

    /// ¿Hay un directo en marcha? Sigue activo aunque se esté en la vista de la mesa.
    pub(crate) fn in_live(&self) -> bool {
        self.live.is_some()
    }

    pub(crate) fn exit_live(&mut self) {
        if let Some(e) = &self.engine {
            e.shared.playing.store(false, Relaxed);
        }
        self.live = None;
        self.mode = Mode::Edit;
        self.prepared.clear();
        self.need_sync = Some(false);
    }

    pub(crate) fn live_tick(&mut self, ctx: &egui::Context) {
        let Some(mut live) = self.live.take() else { return };
        let Some(set) = self.lib.setlist(live.set_id).cloned() else {
            self.exit_live();
            return;
        };
        let rate = self.engine.as_ref().map(|e| e.shared.sample_rate as u64).unwrap_or(48_000);
        let pos = self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed)).unwrap_or(0);
        if let Some(w) = live.want.clone() {
            if self.try_load_window(&mut live, &set, &w, ctx) && live.want.as_ref().map(|x| x.first) == Some(w.first) {
                live.want = None;
            }
        } else if live.loaded && live.starts.len() >= 2 {
            let a_end = live.starts[0] + live.totals[0];
            let b_start = live.starts[1];
            // Con 90 s de margen se empieza a preparar la canción de después de la siguiente.
            if pos + 90 * rate >= a_end {
                self.prepare(&set, live.win_first + 2, ctx);
            }
            if pos >= a_end + rate / 50 && pos >= b_start {
                live.want = Some(Want { first: live.win_first + 1, mode: PosMode::Rebase(b_start), seek_before_b: None });
            }
        }
        // Escena de mesa: se envía al empezar cada canción (y se reintenta si la mesa aún no estaba).
        if live.loaded && live.want.is_none() {
            let cur = live.win_first + self.live_slot(&live, &set);
            if live.last_scene_cur != Some(cur) {
                if let Some(it) = set.items.get(cur) {
                    let song = if it.is_guide() { None } else { self.lib.song(it.song_id) };
                    let has_scene = song.map(|s| s.scene.is_some() && s.scene_auto).unwrap_or(false);
                    if !has_scene {
                        live.last_scene_cur = Some(cur);
                        live.scene_msg = if it.is_guide() { String::new() } else { "Sin escena de mesa en esta canción".into() };
                    } else {
                        match self.send_scene(it.song_id) {
                            Ok(n) => {
                                live.last_scene_cur = Some(cur);
                                live.scene_msg = format!("Escena enviada a la mesa ({n} valores)");
                            }
                            Err(e) => live.scene_msg = format!("Escena pendiente: {e}"),
                        }
                    }
                }
            }
        }
        // Solo se conservan preparadas las canciones de la ventana y las que se están cargando:
        // si no, la memoria crecería con cada canción tocada.
        let mut keep = HashSet::new();
        let wanted = live.want.as_ref().map(|w| w.first).unwrap_or(live.win_first);
        for first in [live.win_first, wanted] {
            for i in first..first + 3 {
                if let Some(it) = set.items.get(i) {
                    keep.insert(it.guide_key());
                }
            }
        }
        self.prepared.retain(|k, _| keep.contains(k));
        self.live = Some(live);
    }

    /// Índice dentro de la ventana de la canción que se considera «en curso».
    pub(crate) fn live_slot(&self, live: &Live, set: &Setlist) -> usize {
        let pos = self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed)).unwrap_or(0);
        let mut idx = 0;
        for (i, s) in live.starts.iter().enumerate() {
            if pos >= *s {
                idx = i;
            }
        }
        // Parado justo donde acaba una canción que espera la señal: aún se considera esa canción.
        if idx == 1 && !self.is_playing() && pos == live.starts[1] {
            if let Some(it) = set.items.get(live.win_first) {
                if it.waits() {
                    idx = 0;
                }
            }
        }
        idx
    }

    pub(crate) fn live_waiting(&self, live: &Live, set: &Setlist) -> bool {
        live.loaded && self.live_slot(live, set) == 0 && live.starts.len() > 1 && {
            let pos = self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed)).unwrap_or(0);
            !self.is_playing() && pos == live.starts[1] && live.starts[1] > 0
        }
    }

    pub(crate) fn live_play_pause(&mut self) {
        let Some(e) = &self.engine else { return };
        if self.live.as_ref().map(|l| !l.loaded).unwrap_or(true) {
            return;
        }
        let v = !e.shared.playing.load(Relaxed);
        if v && e.shared.finished.swap(false, Relaxed) {
            e.shared.seek.store(0, Relaxed);
        }
        e.shared.playing.store(v, Relaxed);
    }

    pub(crate) fn live_goto(&mut self, idx: usize, play: bool) {
        if let Some(l) = self.live.as_mut() {
            l.want = Some(Want { first: idx, mode: PosMode::Reset { play }, seek_before_b: None });
        }
    }

    pub(crate) fn live_next(&mut self) {
        let Some(live) = self.live.as_ref() else { return };
        let Some(set) = self.lib.setlist(live.set_id) else { return };
        let cur = live.win_first + self.live_slot(live, set);
        if cur + 1 < set.items.len() {
            self.live_goto(cur + 1, true);
        }
    }

    pub(crate) fn live_prev(&mut self) {
        let Some(live) = self.live.as_ref() else { return };
        let Some(set) = self.lib.setlist(live.set_id) else { return };
        let slot = self.live_slot(live, set);
        let cur = live.win_first + slot;
        let rate = self.engine.as_ref().map(|e| e.shared.sample_rate as u64).unwrap_or(48_000);
        let pos = self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed)).unwrap_or(0);
        let start = live.starts.get(slot).copied().unwrap_or(0);
        if pos > start + 2 * rate || cur == 0 {
            self.live_restart();
        } else {
            self.live_goto(cur - 1, true);
        }
    }

    pub(crate) fn live_restart(&mut self) {
        let Some(live) = self.live.as_ref() else { return };
        let Some(set) = self.lib.setlist(live.set_id) else { return };
        let slot = self.live_slot(live, set);
        let start = live.starts.get(slot).copied().unwrap_or(0);
        if let Some(e) = &self.engine {
            e.shared.finished.store(false, Relaxed);
            e.shared.seek.store(start as i64, Relaxed);
        }
    }

    /// Salta a la sección siguiente (`dir` > 0) o anterior (`dir` < 0) de la canción en curso.
    pub(crate) fn live_section(&mut self, dir: i32) {
        let Some(live) = self.live.as_ref() else { return };
        let Some(set) = self.lib.setlist(live.set_id) else { return };
        let slot = self.live_slot(live, set);
        let idx = live.win_first + slot;
        let Some(item) = set.items.get(idx) else { return };
        let Some(song) = self.lib.song(item.song_id) else { return };
        let Some(prep) = self.prepared_for(set, idx) else { return };
        let rate = self.engine.as_ref().map(|e| e.shared.sample_rate as f64).unwrap_or(48_000.0);
        let pos = self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed)).unwrap_or(0);
        let start = live.starts[slot];
        let frames: Vec<u64> = song
            .sorted_sections()
            .iter()
            .map(|s| start + (prep.map.time_at_beat(s.beat) * rate).round() as u64)
            .collect();
        let target = if dir > 0 {
            frames.iter().copied().find(|f| *f > pos + (0.25 * rate) as u64)
        } else {
            frames.iter().rev().copied().find(|f| *f + (1.0 * rate) as u64 <= pos).or(Some(start))
        };
        if let (Some(f), Some(e)) = (target, &self.engine) {
            e.shared.seek.store(f as i64, Relaxed);
        }
    }
}
