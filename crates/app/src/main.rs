//! StageDeck — fase 2: banco de canciones y reproducción.

mod api;
mod arrange;
mod control;
mod live;
mod mcp_ui;
mod live_ui;
mod loader;
mod midi_ui;
mod mixer_ui;
mod safety;
mod scene_ui;
mod setlist_ui;
mod strip_ui;
mod icons;
mod theme;
mod update_ui;
mod stretchjob;
mod tempo_ui;
mod project_ui;

use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use serde_json::json;
use update_ui::{UpStatus, Updates};
use loader::Wav;
use stagedeck_engine::midi::MidiHub;
use stagedeck_xair::params::StripKind;
use stagedeck_engine::{devices, wav as wavio, Click, Options, Player, Song as EngineSong, Track};
use std::sync::Arc;
use stagedeck_project::clips::merge_contiguous;
use stagedeck_project::midi::PedalState;
use stagedeck_project::{resolve_path, store_path, ClipDef, Library, Section, Song, TrackDef};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const AUTOSAVE_AFTER: Duration = Duration::from_millis(1200);

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn data_dir() -> PathBuf {
    home_dir().join("StageDeck")
}

fn fmt_time(secs: f64) -> String {
    let secs = secs.max(0.0);
    let m = (secs / 60.0) as u64;
    format!("{}:{:04.1}", m, secs - m as f64 * 60.0)
}

fn main() -> eframe::Result {
    // Los errores graves se anotan en ~/StageDeck/errores.log (además de salir por la terminal).
    std::panic::set_hook(Box::new(|info| {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let line = format!("[{}] v{} {}
", safety::backup_name(secs).trim_start_matches("biblioteca-").trim_end_matches(".json"), env!("CARGO_PKG_VERSION"), info);
        eprint!("{line}");
        let _ = std::fs::create_dir_all(data_dir());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(data_dir().join("errores.log")) {
            use std::io::Write;
            let _ = f.write_all(line.as_bytes());
        }
    }));
    // Modo sin ventana: la lógica de la app y el servidor de control, sin interfaz (para pruebas).
    if std::env::args().any(|a| a == "--headless") {
        let ctx = egui::Context::default();
        let mut app = App::new(ctx.clone());
        eprintln!("StageDeck sin ventana (modo de pruebas)");
        loop {
            app.tick(&ctx);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 560.0])
            .with_title("StageDeck"),
        ..Default::default()
    };
    eframe::run_native(
        "StageDeck",
        opts,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(App::new(cc.egui_ctx.clone())))
        }),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Edit,
    Live,
    Mixer,
}

#[derive(Clone, Copy, PartialEq)]
enum BankTab {
    Songs,
    Sets,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Pistas,
    Arreglo,
}

enum TrackState {
    Ok,
    Loading,
    Error(String),
}

struct App {
    lib: Library,
    lib_path: PathBuf,
    /// Si la biblioteca no se pudo leer, no se guarda encima hasta que el usuario elija un archivo.
    save_blocked: bool,
    dirty: bool,
    last_change: Instant,
    selected: Option<u64>,
    confirm_delete: Option<u64>,

    engine: Option<Player>,
    engine_err: Option<String>,
    show_audio: bool,
    device_names: Vec<String>,

    cache: HashMap<PathBuf, Wav>,
    errors: HashMap<PathBuf, String>,
    pending: HashSet<PathBuf>,
    tx: Sender<loader::Done>,
    rx: Receiver<loader::Done>,
    /// Audio ya estirado: (archivo, huella del mapa de tempo) -> datos.
    stretched: HashMap<stretchjob::Key, Arc<Vec<f32>>>,
    stretch_pending: HashSet<stretchjob::Key>,
    cache_used: HashMap<PathBuf, Instant>,
    stretch_used: HashMap<stretchjob::Key, Instant>,
    last_gc: Instant,
    stx: Sender<stretchjob::Done>,
    srx: Receiver<stretchjob::Done>,
    /// Hay que reconstruir lo que suena; el valor dice si se conserva la posición.
    need_sync: Option<bool>,
    bundle_job: Option<project_ui::BundleJob>,

    upd: Updates,
    pending_exit: Option<Instant>,
    egui_ctx: egui::Context,
    headless: bool,
    control: Option<control::Server>,
    show_mcp: bool,
    last_backup: Option<Instant>,
    last_engine_try: Instant,
    locked: bool,
    confirm_close: bool,
    close_ok: bool,
    xair: Option<stagedeck_xair::Mixer>,
    mix_sel: Option<(StripKind, usize)>,
    mix_view: mixer_ui::MixView,
    /// Envío que muestran los faders de la mesa (1-6 buses, 7-10 efectos); `None` = principal.
    mix_sends: Option<usize>,
    strip_tab: strip_ui::StripTab,
    fx_slot: usize,
    midi: Option<MidiHub>,
    pedal: PedalState,
    show_midi: bool,
    midi_learn: Option<usize>,
    midi_log: std::collections::VecDeque<String>,
    mode: Mode,
    bank_tab: BankTab,
    selected_set: Option<u64>,
    live: Option<live::Live>,
    live_click_on: bool,
    prepared: HashMap<u64, live::Prepared>,
    tab: Tab,
    arr: arrange::ArrState,
    undo: Vec<Song>,
    redo: Vec<Song>,
    last_undo: Instant,

    looping: bool,
    meters: Vec<f32>,
    last_frame: Instant,
    overview: Option<(u64, Vec<f32>)>,
    notice: Option<String>,
}

impl App {
    fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        let (stx, srx) = channel();
        let default_path = data_dir().join("biblioteca.json");
        let lib_path = std::fs::read_to_string(data_dir().join("ultima.txt"))
            .ok()
            .map(|t| PathBuf::from(t.trim()))
            .filter(|p| p.exists())
            .unwrap_or(default_path);
        let mut notice = None;
        let mut save_blocked = false;
        let lib = if lib_path.exists() {
            match Library::load(&lib_path) {
                Ok(l) => l,
                Err(e) => {
                    let broken = lib_path.with_extension("json.corrupto");
                    let _ = std::fs::copy(&lib_path, &broken);
                    match Library::load(&lib_path.with_extension("json.bak")) {
                        Ok(l) => {
                            notice = Some(format!(
                                "La biblioteca estaba dañada ({e:#}); se ha recuperado la copia anterior. \
                                 La dañada se guardó en {}.",
                                broken.display()
                            ));
                            l
                        }
                        Err(_) => {
                            notice = Some(format!(
                                "No se pudo abrir la biblioteca: {e:#}. Se ha copiado a {} y no se tocará el original. \
                                 Usa Archivo ▸ Abrir… o Guardar como… para continuar.",
                                broken.display()
                            ));
                            save_blocked = true;
                            Library::default()
                        }
                    }
                }
            }
        } else {
            Library::default()
        };
        let selected = lib.songs.first().map(|s| s.id);
        let mut app = App {
            lib,
            lib_path,
            save_blocked,
            dirty: false,
            last_change: Instant::now(),
            selected,
            confirm_delete: None,
            engine: None,
            engine_err: None,
            show_audio: false,
            device_names: devices::output_names(None),
            cache: HashMap::new(),
            errors: HashMap::new(),
            pending: HashSet::new(),
            tx,
            rx,
            stretched: HashMap::new(),
            stretch_pending: HashSet::new(),
            cache_used: HashMap::new(),
            stretch_used: HashMap::new(),
            last_gc: Instant::now(),
            stx,
            srx,
            need_sync: None,
            bundle_job: None,
            upd: Updates::new(),
            pending_exit: None,
            egui_ctx: ctx.clone(),
            headless: std::env::args().any(|a| a == "--headless"),
            control: None,
            show_mcp: false,
            last_backup: None,
            last_engine_try: Instant::now(),
            locked: false,
            confirm_close: false,
            close_ok: false,
            xair: None,
            mix_sel: None,
            mix_sends: None,
            mix_view: mixer_ui::MixView::Channels,
            strip_tab: strip_ui::StripTab::Dyn,
            fx_slot: 1,
            midi: None,
            pedal: PedalState::default(),
            show_midi: false,
            midi_learn: None,
            midi_log: std::collections::VecDeque::new(),
            mode: Mode::Edit,
            bank_tab: BankTab::Songs,
            selected_set: None,
            live: None,
            live_click_on: true,
            prepared: HashMap::new(),
            tab: Tab::Pistas,
            arr: arrange::ArrState::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            last_undo: Instant::now(),
            looping: false,
            meters: vec![],
            last_frame: Instant::now(),
            overview: None,
            notice,
        };
        app.open_engine();
        app.need_sync = Some(false);
        let wake_ctx = ctx.clone();
        app.midi = Some(MidiHub::start(Arc::new(move || wake_ctx.request_repaint())));
        app.midi_apply();
        app.xr_start(&ctx);
        // Para revisar el aspecto sin tocar la ventana: STAGEDECK_VIEW = mixer | arreglo | setlists.
        match std::env::var("STAGEDECK_VIEW").as_deref() {
            Ok("mixer") => app.mode = Mode::Mixer,
            Ok("arreglo") => {
                app.tab = Tab::Arreglo;
                let first = app.lib.songs.first().map(|s| s.id);
                app.select(first);
            }
            Ok("setlists") => {
                app.bank_tab = BankTab::Sets;
                app.selected_set = app.lib.setlists.first().map(|s| s.id);
            }
            _ => {}
        }
        let wake = ctx.clone();
        match control::Server::start(&data_dir(), app.lib.mcp.enabled, Arc::new(move || wake.request_repaint())) {
            Ok(s) => app.control = Some(s),
            Err(e) => {
                eprintln!("control: {e}");
                app.notice = Some(format!("Control por Claude no disponible: {e}"))
            }
        }
        app
    }

    fn base_dir(&self) -> PathBuf {
        self.lib_path.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    fn touch(&mut self) {
        self.dirty = true;
        self.last_change = Instant::now();
    }

    fn open_engine(&mut self) {
        self.engine = None; // libera el dispositivo antes de reabrirlo
        if std::env::var_os("STAGEDECK_NO_AUDIO").is_some() {
            // Para pruebas en máquinas sin tarjeta de sonido (por ejemplo el CI).
            self.engine_err = Some("Modo sin audio (STAGEDECK_NO_AUDIO)".into());
            return;
        }
        self.overview = None;
        let a = self.lib.audio.clone();
        let device = (!a.device.is_empty()).then(|| a.device.clone());
        let channels = match devices::max_channels(None, device.as_deref(), a.rate) {
            Ok(c) => c,
            Err(e) => {
                self.engine_err = Some(format!("{e:#}"));
                return;
            }
        };
        let o = Options {
            host: None,
            device,
            rate: Some(a.rate),
            channels: Some(channels),
            buffer: (a.buffer > 0).then_some(a.buffer),
        };
        match Player::open(&o, 0) {
            Ok(p) => {
                self.meters = vec![-90.0; p.shared.channels];
                self.engine = Some(p);
                self.engine_err = None;
                self.need_sync = Some(false);
            }
            Err(e) => self.engine_err = Some(format!("{e:#}")),
        }
    }

    fn save(&mut self) {
        if self.save_blocked {
            return;
        }
        match self.lib.save(&self.lib_path) {
            Ok(()) => {
                self.dirty = false;
                let _ = std::fs::create_dir_all(data_dir());
                let _ = std::fs::write(data_dir().join("ultima.txt"), self.lib_path.to_string_lossy().as_bytes());
                self.maybe_backup();
            }
            Err(e) => self.notice = Some(format!("No se pudo guardar: {e:#}")),
        }
    }

    fn open_library(&mut self, path: PathBuf) {
        match Library::load(&path) {
            Ok(l) => {
                self.save();
                self.lib = l;
                self.lib_path = path;
                self.save_blocked = false;
                self.dirty = false;
                self.selected = self.lib.songs.first().map(|s| s.id);
                self.cache.clear();
                self.errors.clear();
                self.stretched.clear();
                self.notice = None;
                let _ = std::fs::create_dir_all(data_dir());
                let _ = std::fs::write(data_dir().join("ultima.txt"), self.lib_path.to_string_lossy().as_bytes());
                self.open_engine();
                self.need_sync = Some(false);
                self.midi_apply();
                self.xr_apply();
            }
            Err(e) => self.notice = Some(format!("{e:#}")),
        }
    }

    fn save_as(&mut self, path: PathBuf) {
        self.lib_path = path;
        self.save_blocked = false;
        self.save();
        // Las rutas relativas dependían de la carpeta anterior: hay que recargar los stems.
        self.cache.clear();
        self.errors.clear();
        self.stretched.clear();
        self.need_sync = Some(true);
    }

    fn track_path(&self, stored: &str) -> PathBuf {
        resolve_path(stored, &self.base_dir())
    }

    fn track_state(&self, stored: &str) -> TrackState {
        let p = self.track_path(stored);
        if let Some(w) = self.cache.get(&p) {
            let rate = self.engine.as_ref().map(|e| e.shared.sample_rate).unwrap_or(self.lib.audio.rate);
            if w.rate != rate {
                return TrackState::Error(format!(
                    "Está a {} Hz y el motor va a {} Hz. Convierte el archivo (la conversión automática llegará con el estirado de audio).",
                    w.rate, rate
                ));
            }
            TrackState::Ok
        } else if let Some(e) = self.errors.get(&p) {
            TrackState::Error(e.clone())
        } else {
            TrackState::Loading
        }
    }

    fn poll_loader(&mut self) {
        while let Ok(done) = self.rx.try_recv() {
            self.pending.remove(&done.path);
            match done.result {
                Ok(w) => {
                    self.cache.insert(done.path, w);
                }
                Err(e) => {
                    self.errors.insert(done.path, e);
                }
            }
        }
    }

    fn poll_stretch(&mut self) {
        while let Ok(done) = self.srx.try_recv() {
            self.stretch_pending.remove(&done.key);
            match done.result {
                Ok(d) => {
                    self.stretched.insert(done.key, d);
                }
                Err(e) => self.notice = Some(format!("Estirado: {e}")),
            }
        }
    }

    /// Trozos continuos de una pista ya cargada, en tiempos del audio original.
    fn track_runs(&self, t: &TrackDef, bpm0: f64, w: &Wav) -> Vec<ClipDef> {
        merge_contiguous(&t.effective_clips(w.secs() * bpm0 / 60.0))
    }

    /// Construye lo que suena de `song` con el mapa de tempo `map`. Si falta cargar o estirar algo,
    /// lo lanza en segundo plano y devuelve `None` (se vuelve a llamar en el siguiente fotograma).
    fn build_song(&mut self, song: &Song, map: &stagedeck_project::TempoMap, ctx: &egui::Context) -> Option<EngineSong> {
        let rate = self.engine.as_ref()?.shared.sample_rate;
        let identity = map.is_identity();
        let fp = map.fingerprint();
        let bpm0 = song.bpm;
        let now = Instant::now();
        let base = self.base_dir();
        let mut missing = false;

        // 1. Cargar los WAV que falten.
        let mut load = Vec::new();
        for t in &song.tracks {
            let p = resolve_path(&t.path, &base);
            self.cache_used.insert(p.clone(), now);
            if !self.cache.contains_key(&p) && !self.errors.contains_key(&p) {
                missing = true;
                if !self.pending.contains(&p) && !load.contains(&p) {
                    load.push(p);
                }
            }
        }
        if !load.is_empty() {
            for p in &load {
                self.pending.insert(p.clone());
            }
            loader::spawn(load, self.tx.clone(), ctx.clone());
        }
        if missing {
            return None;
        }

        // 2. Estirar lo que siga el tempo.
        let mut jobs = Vec::new();
        for t in song.tracks.iter().filter(|t| t.follow_tempo && !identity) {
            let p = resolve_path(&t.path, &base);
            let Some(w) = self.cache.get(&p) else { continue };
            if w.rate != rate {
                continue;
            }
            for run in self.track_runs(t, bpm0, w) {
                let key = stretchjob::key(&p, fp, &run);
                self.stretch_used.insert(key.clone(), now);
                if !self.stretched.contains_key(&key) {
                    missing = true;
                    if !self.stretch_pending.contains(&key) {
                        jobs.push((key, w.data.clone(), w.channels as usize, w.rate, run));
                    }
                }
            }
        }
        for (key, data, channels, rate, run) in jobs {
            self.stretch_pending.insert(key.clone());
            stretchjob::spawn(key, data, channels, rate, run, map.clone(), self.stx.clone(), ctx.clone());
        }
        if missing {
            return None;
        }

        // 3. Montar las pistas.
        let mut out = EngineSong::default();
        for t in &song.tracks {
            let p = resolve_path(&t.path, &base);
            let Some(w) = self.cache.get(&p) else { continue };
            if w.rate != rate {
                continue;
            }
            let whole_beats = w.secs() * bpm0 / 60.0;
            let mut clips = Vec::new();
            for run in self.track_runs(t, bpm0, w) {
                let start = (map.time_at_beat(run.pos_beat) * rate as f64).round() as u64;
                let data: Arc<Vec<f32>> = if t.follow_tempo && !identity {
                    match self.stretched.get(&stretchjob::key(&p, fp, &run)) {
                        Some(d) => d.clone(),
                        None => continue,
                    }
                } else if run.src_beat <= 1e-9 && run.len_beats >= whole_beats - 1e-6 {
                    w.data.clone()
                } else {
                    let ch = w.channels as usize;
                    let a = (run.src_beat * 60.0 / bpm0 * rate as f64).round() as usize;
                    let b = ((run.src_beat + run.len_beats) * 60.0 / bpm0 * rate as f64).round() as usize;
                    let (a, b) = (a.min(w.frames), b.min(w.frames));
                    Arc::new(w.data[a * ch..b.max(a) * ch].to_vec())
                };
                clips.push(stagedeck_engine::Clip::new(start, data, 32, 32));
            }
            if clips.is_empty() {
                continue;
            }
            out.tracks.push(Track::with_clips(
                t.name.clone(),
                w.rate,
                w.channels as usize,
                clips,
                &t.outs(),
                t.gain_linear(),
            ));
        }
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
            let clip = stagedeck_engine::Clip::new(end - 1, Arc::new(vec![0.0f32]), 0, 0);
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
            out: self.lib.audio.click_out.max(1) - 1,
            gain: self.lib.audio.click_gain,
            beats_per_bar: song.beats_per_bar.max(1),
            beats: Some(Arc::new(beats)),
        });
        Some(out)
    }

    /// Entrega al motor la canción seleccionada en el editor.
    fn sync_engine(&mut self, ctx: &egui::Context) {
        let Some(keep_pos) = self.need_sync else { return };
        if self.engine.is_none() {
            return;
        }
        let song = match self.selected.and_then(|id| self.lib.song(id)).cloned() {
            Some(s) => s,
            None => {
                self.need_sync = None;
                if let Some(e) = &self.engine {
                    let _ = e.load_song(EngineSong::default(), keep_pos);
                }
                return;
            }
        };
        let map = song.tempo_map();
        let Some(es) = self.build_song(&song, &map, ctx) else { return };
        self.need_sync = None;
        if let Some(e) = &self.engine {
            if let Err(err) = e.load_song(es, keep_pos) {
                self.notice = Some(format!("{err:#}"));
            }
        }
    }

    /// Libera audio que lleva tiempo sin usarse (el motor conserva lo que está sonando).
    fn gc_cache(&mut self) {
        let now = Instant::now();
        let base = self.base_dir();
        if let Some(song) = self.selected.and_then(|id| self.lib.song(id)) {
            for t in &song.tracks {
                self.cache_used.insert(resolve_path(&t.path, &base), now);
            }
        }
        let old = Duration::from_secs(90);
        let used = &self.cache_used;
        self.cache.retain(|p, _| used.get(p).map(|t| now.duration_since(*t) < old).unwrap_or(false));
        let used = &self.stretch_used;
        self.stretched.retain(|k, _| used.get(k).map(|t| now.duration_since(*t) < old).unwrap_or(false));
    }

    fn select(&mut self, id: Option<u64>) {
        if self.selected == id {
            return;
        }
        if let Some(e) = &self.engine {
            e.shared.playing.store(false, Relaxed);
        }
        self.selected = id;
        self.undo.clear();
        self.redo.clear();
        self.arr.sel.clear();
        self.arr.range = None;
        self.need_sync = Some(false);
    }

    fn undo_edit(&mut self) {
        let Some(prev) = self.undo.pop() else { return };
        if Some(prev.id) != self.selected {
            return;
        }
        if let Some(cur) = self.lib.song(prev.id).cloned() {
            self.redo.push(cur);
        }
        if let Some(slot) = self.lib.song_mut(prev.id) {
            *slot = prev;
        }
        self.arr.sel.clear();
        self.touch();
        self.need_sync = Some(true);
    }

    fn redo_edit(&mut self) {
        let Some(next) = self.redo.pop() else { return };
        if Some(next.id) != self.selected {
            return;
        }
        if let Some(cur) = self.lib.song(next.id).cloned() {
            self.undo.push(cur);
        }
        if let Some(slot) = self.lib.song_mut(next.id) {
            *slot = next;
        }
        self.arr.sel.clear();
        self.touch();
        self.need_sync = Some(true);
    }

    fn add_files(&mut self, files: Vec<PathBuf>) {
        let mut files: Vec<PathBuf> = files
            .into_iter()
            .filter(|f| f.extension().map(|e| e.eq_ignore_ascii_case("wav")).unwrap_or(false))
            .collect();
        if files.is_empty() {
            self.notice = Some("Solo se pueden añadir archivos .wav".into());
            return;
        }
        files.sort();
        let id = match self.selected {
            Some(id) if self.lib.song(id).is_some() => id,
            _ => {
                let name = files[0]
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Canción nueva".into());
                let id = self.lib.add_song(Song { name, ..Default::default() });
                self.select(Some(id));
                id
            }
        };
        let base = self.base_dir();
        let mut msgs = Vec::new();
        let mut added = Vec::new();
        for f in files {
            match wavio::probe(&f) {
                Ok(info) => added.push((store_path(&f, &base), info.channels)),
                Err(e) => msgs.push(format!("{e:#}")),
            }
        }
        if let Some(song) = self.lib.song_mut(id) {
            for (path, ch) in added {
                song.add_track(path, ch);
            }
        }
        if !msgs.is_empty() {
            self.notice = Some(msgs.join(" · "));
        }
        self.touch();
        self.need_sync = Some(true);
    }

    fn pick_files(&mut self) {
        if let Some(files) = rfd::FileDialog::new().add_filter("Audio WAV", &["wav"]).pick_files() {
            self.add_files(files);
        }
    }

    fn seek_secs(&self, secs: f64) {
        if let Some(e) = &self.engine {
            let f = (secs.max(0.0) * e.shared.sample_rate as f64) as i64;
            e.shared.seek.store(f, Relaxed);
        }
    }

    fn pos_secs(&self) -> f64 {
        self.engine.as_ref().map(|e| e.shared.pos.load(Relaxed) as f64 / e.shared.sample_rate as f64).unwrap_or(0.0)
    }

    fn total_secs(&self) -> f64 {
        self.engine
            .as_ref()
            .map(|e| e.shared.total_frames.load(Relaxed) as f64 / e.shared.sample_rate as f64)
            .unwrap_or(0.0)
    }

    fn toggle_play(&mut self) {
        let Some(e) = &self.engine else { return };
        if e.shared.total_frames.load(Relaxed) == 0 {
            return;
        }
        let v = !e.shared.playing.load(Relaxed);
        if v && e.shared.finished.swap(false, Relaxed) {
            e.shared.seek.store(0, Relaxed);
        }
        e.shared.playing.store(v, Relaxed);
    }

    fn is_playing(&self) -> bool {
        self.engine.as_ref().map(|e| e.shared.playing.load(Relaxed)).unwrap_or(false)
    }

    fn update_overview(&mut self) {
        let Some(e) = &self.engine else { return };
        let gen = e.shared.song_gen.load(Relaxed);
        if self.overview.as_ref().map(|o| o.0) == Some(gen) {
            return;
        }
        let total = self.total_secs();
        let mut env = vec![0f32; loader::ENV_BINS];
        if total > 0.0 {
            if let Some(s) = self.selected.and_then(|id| self.lib.song(id)) {
                let map = s.tempo_map();
                for t in s.tracks.iter().filter(|t| !t.muted) {
                    let Some(w) = self.cache.get(&self.track_path(&t.path)) else { continue };
                    let len = w.secs();
                    if len <= 0.0 {
                        continue;
                    }
                    let clips = t.effective_clips(len * s.bpm / 60.0);
                    for (i, slot) in env.iter_mut().enumerate() {
                        let time = i as f64 / loader::ENV_BINS as f64 * total;
                        if time < map.lead() {
                            continue;
                        }
                        // Segundo del audio original que suena en ese instante (respetando los clips).
                        let src_time = if t.follow_tempo {
                            let beat = map.beat_at_time(time);
                            let Some(c) = clips.iter().find(|c| beat >= c.pos_beat && beat < c.end()) else { continue };
                            (c.src_beat + beat - c.pos_beat) * 60.0 / map.bpm0()
                        } else {
                            time - map.lead()
                        };
                        let idx = (src_time / len * loader::ENV_BINS as f64) as usize;
                        if idx < loader::ENV_BINS {
                            *slot = slot.max(w.env[idx]);
                        }
                    }
                }
            }
        }
        self.overview = Some((gen, env));
    }

    fn update_meters(&mut self, dt: f32) {
        let Some(e) = &self.engine else { return };
        if self.meters.len() != e.shared.channels {
            self.meters = vec![-90.0; e.shared.channels];
        }
        for (ch, m) in self.meters.iter_mut().enumerate() {
            let pk = e.shared.take_peak(ch);
            let db = if pk > 1e-5 { 20.0 * pk.log10() } else { -90.0 };
            *m = if db > *m { db } else { (*m - 24.0 * dt).max(db) };
        }
    }

    // ---------------------------------------------------------------- interfaz

    fn menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(RichText::new("StageDeck").strong().size(18.0).color(theme::TEXT));
            ui.add_space(4.0);
            ui.menu_button("Archivo", |ui| {
                if ui.button("Abrir biblioteca…").clicked() {
                    ui.close();
                    if let Some(p) = rfd::FileDialog::new().add_filter("Biblioteca StageDeck", &["json"]).pick_file() {
                        self.open_library(p);
                    }
                }
                if ui.button("Guardar").clicked() {
                    ui.close();
                    self.save();
                }
                if ui.button("Guardar como…").clicked() {
                    ui.close();
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Biblioteca StageDeck", &["json"])
                        .set_file_name("biblioteca.json")
                        .save_file()
                    {
                        self.save_as(p);
                    }
                }
                ui.separator();
                let idle = self.bundle_job.is_none();
                if ui.add_enabled(idle, egui::Button::new("Exportar proyecto…"))
                    .on_hover_text("Un solo archivo con todas las canciones, setlists, ajustes y audios, para pasarlo a otro ordenador")
                    .clicked()
                {
                    ui.close();
                    self.export_project(ui.ctx());
                }
                if ui.add_enabled(idle && self.live.is_none(), egui::Button::new("Importar proyecto…"))
                    .on_hover_text("Abre un proyecto exportado. Tu biblioteca actual no se borra")
                    .clicked()
                {
                    ui.close();
                    self.pick_import(ui.ctx());
                }
                ui.separator();
                ui.label(RichText::new(self.lib_path.display().to_string()).small().weak());
            });
            ui.add_space(8.0);
            let mode = self.mode;
            let (mut go_edit, mut go_mix, mut go_live) = (false, false, false);
            theme::segmented(ui, |ui| {
                go_edit = theme::segment(ui, mode == Mode::Edit, "Editar", theme::AMBER, theme::ON_AMBER, "Canciones, setlists y arreglo de clips");
                go_mix = theme::segment(ui, mode == Mode::Mixer, "Mesa XR18", theme::CYAN, theme::ON_CYAN, "Controlar la mesa de mezclas");
                go_live = theme::segment(ui, mode == Mode::Live, "● Directo", theme::DANGER, Color32::WHITE, "Tocar una setlist");
            });
            if go_edit && mode != Mode::Edit {
                if self.live.is_some() {
                    self.exit_live();
                }
                self.mode = Mode::Edit;
                self.need_sync = Some(true);
            }
            if go_mix && mode != Mode::Mixer {
                // El directo sigue sonando mientras se maneja la mesa.
                self.mode = Mode::Mixer;
            }
            if go_live && mode != Mode::Live && self.live.is_some() {
                // Volver al directo que sigue en marcha, tal cual estaba.
                self.mode = Mode::Live;
            } else if go_live && mode != Mode::Live {
                match self.selected_set.or(self.lib.setlists.first().map(|s| s.id)) {
                    Some(id) if self.lib.setlist(id).map(|s| !s.items.is_empty()).unwrap_or(false) => {
                        self.enter_live(id, 0, false, None)
                    }
                    _ => self.notice = Some("Crea primero una setlist con canciones (pestaña Setlists).".into()),
                }
            }
            ui.add_space(8.0);
            let lk = self.locked;
            let lock_btn = egui::Button::new(RichText::new(if lk { crate::icons::LOCK } else { crate::icons::LOCK_OPEN }).size(16.0).color(if lk { theme::AMBER } else { theme::MUTED }))
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0, if lk { theme::AMBER } else { theme::LINE }));
            if ui
                .add(lock_btn)
                .on_hover_text(if lk {
                    "Edición bloqueada: pulsa para desbloquear. Evita cambios accidentales (el directo, la mesa y el pedal siguen funcionando)"
                } else {
                    "Bloquear edición: evita cambios accidentales en canciones y setlists"
                })
                .clicked()
            {
                self.locked = !lk;
            }
            if let Some((txt, col)) = self.upd_chip() {
                if ui.button(RichText::new(txt).color(col).strong()).on_hover_text("Hay una versión nueva de StageDeck").clicked() {
                    self.upd.show = true;
                }
            } else if theme::icon_button(ui, crate::icons::ARROW_CLOCKWISE, false, theme::AMBER, "Buscar versiones nuevas de StageDeck").clicked() {
                self.upd.show = true;
            }
            if theme::secondary(ui, "Claude").on_hover_text("Controlar StageDeck desde Claude (MCP)").clicked() {
                self.show_mcp = !self.show_mcp;
            }
            if theme::secondary(ui, "MIDI").on_hover_text("Pedal y control por MIDI").clicked() {
                self.show_midi = !self.show_midi;
            }
            if theme::secondary(ui, "Audio").clicked() {
                self.show_audio = !self.show_audio;
                self.device_names = devices::output_names(None);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (txt, col) = if self.save_blocked {
                    (format!("{} sin guardar (archivo no válido)", crate::icons::WARNING), theme::AMBER)
                } else if self.dirty {
                    ("● guardando…".to_string(), Color32::from_rgb(200, 200, 120))
                } else {
                    (format!("{} guardado", crate::icons::CHECK), theme::OK)
                };
                ui.label(RichText::new(txt).size(12.0).color(col));
                let (chip, ccol) = self.midi_chip();
                theme::status_dot(ui, &chip, ccol);
                let (xchip, xcol) = self.xr_chip();
                theme::status_dot(ui, &xchip, xcol);
                let (cchip, ccol) = self.mcp_chip();
                theme::status_dot(ui, &cchip, ccol);
            });
        });
    }

    fn bank(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let mut tab = self.bank_tab;
        theme::pill_tabs(ui, &mut tab, &[(BankTab::Songs, "Canciones"), (BankTab::Sets, "Setlists")]);
        self.bank_tab = tab;
        ui.add_space(6.0);
        match self.bank_tab {
            BankTab::Songs => self.songs_bank(ui),
            BankTab::Sets => self.sets_bank(ui),
        }
    }

    fn songs_bank(&mut self, ui: &mut egui::Ui) {
        let new_btn = egui::Button::new(RichText::new("+ Nueva canción").strong().color(theme::ON_AMBER))
            .fill(theme::AMBER)
            .corner_radius(egui::CornerRadius::same(theme::R_FIELD));
        if ui.add_sized([ui.available_width(), 34.0], new_btn).clicked() {
            let id = self.lib.add_song(Song::default());
            self.select(Some(id));
            self.touch();
        }
        ui.add_space(4.0);
        let mut clicked = None;
        let mut dup = None;
        let mut del = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for s in &self.lib.songs {
                let sel = self.selected == Some(s.id);
                let meta = format!("{} · {} pistas", tempo_ui::bpm_range(s), s.tracks.len());
                let r = theme::list_row(ui, sel, &s.name, &meta);
                if r.clicked() {
                    clicked = Some(s.id);
                }
                r.context_menu(|ui| {
                    if ui.button("Duplicar").clicked() {
                        dup = Some(s.id);
                        ui.close();
                    }
                    if ui.button("Borrar…").clicked() {
                        del = Some(s.id);
                        ui.close();
                    }
                });
            }
            if self.lib.songs.is_empty() {
                ui.label(RichText::new("Aún no hay canciones.\nArrastra aquí tus WAV o pulsa «Nueva canción».").weak());
            }
            ui.add_space(8.0);
            egui::Frame::new()
                .stroke(Stroke::new(1.0, theme::LINE))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Arrastra aquí tus WAV").strong().color(theme::TEXT));
                        ui.label(RichText::new("y se crea la canción con una pista por archivo").size(12.0).color(theme::MUTED));
                    });
                });
        });
        if let Some(id) = clicked {
            self.select(Some(id));
        }
        if let Some(id) = dup {
            if let Some(n) = self.lib.duplicate_song(id) {
                self.select(Some(n));
                self.touch();
            }
        }
        if del.is_some() {
            self.confirm_delete = del;
        }
    }

    fn song_editor(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.selected else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.heading("Arrastra aquí los stems (WAV) de una canción");
                ui.label("o crea una canción en el banco de la izquierda.");
            });
            return;
        };
        let Some(original) = self.lib.song(id).cloned() else { return };
        let mut s = original.clone();
        let channels = self.engine.as_ref().map(|e| e.shared.channels).unwrap_or(0);
        let mut seek: Option<f64> = None;
        let mut add_stems = false;
        let mut delete = false;
        let mut duplicate = false;
        let pos = self.pos_secs();
        let map = original.tempo_map();
        let pos_beat = map.beat_at_time(pos);
        let mut tab = self.tab;
        let (xr_connected, xr_snap) = if tab == Tab::Pistas { self.xr_snapshot() } else { (false, None) };
        let mut scene_send = false;
        let mut scene_notice: Option<String> = None;
        let mut arr = std::mem::take(&mut self.arr);
        let mut arr_out = arrange::ArrOut::default();
        let meters = self.meters.clone();

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut s.name).font(theme::display(28.0)).desired_width(300.0).frame(egui::Frame::NONE).text_color(theme::TEXT));
                ui.add_space(12.0);
                ui.label(theme::mono("Tempo original"));
                ui.add(egui::DragValue::new(&mut s.bpm).range(20.0..=300.0).speed(0.1).suffix(" bpm"))
                    .on_hover_text("El tempo al que se grabaron los stems");
                ui.label(theme::mono("Compás"));
                ui.add(egui::DragValue::new(&mut s.beats_per_bar).range(1..=16).suffix(" tiempos"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::danger(ui, "Borrar").on_hover_text("Borrar canción").clicked() {
                        delete = true;
                    }
                    if theme::ghost(ui, "Duplicar").on_hover_text("Crea una copia de esta canción").clicked() {
                        duplicate = true;
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                if theme::tab_underline(ui, tab == Tab::Pistas, "Pistas, tempo y secciones") {
                    tab = Tab::Pistas;
                }
                if theme::tab_underline(ui, tab == Tab::Arreglo, "Arreglo (editar clips)") {
                    tab = Tab::Arreglo;
                }
            });
            ui.add_space(6.0);
            ui.separator();
            if tab == Tab::Arreglo {
                let waves: Vec<Option<&Wav>> =
                    s.tracks.iter().map(|t| self.cache.get(&self.track_path(&t.path))).collect();
                let cx = arrange::ArrCtx { waves, bpb: s.beats_per_bar.max(1) as f64, pos_beat };
                arr_out = arrange::arrangement(ui, &mut s, &mut arr, &cx);
                return;
            }
            ui.add_space(2.0);

            ui.horizontal(|ui| {
                theme::caps(ui, "Pistas");
                ui.label(RichText::new("arrastra más WAV a la ventana para añadirlas").size(12.0).color(theme::MUTED));
                if theme::secondary(ui, "+ Añadir stems…").clicked() {
                    add_stems = true;
                }
            });
            let mut remove = None;
            theme::card(ui, |ui| egui::Grid::new("tracks").num_columns(8).spacing([10.0, 8.0]).show(ui, |ui| {
                for h in ["Mute", "Nombre", "Archivo", "Salida", "Canales", "Ganancia", "Sigue tempo", ""] {
                    ui.label(RichText::new(h.to_uppercase()).size(10.0).strong().color(theme::MUTED));
                }
                ui.end_row();
                for (i, t) in s.tracks.iter_mut().enumerate() {
                    theme::mute_toggle(ui, &mut t.muted);
                    ui.add_sized([150.0, 26.0], egui::TextEdit::singleline(&mut t.name));
                    let file = Path::new(&t.path).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                    match self.track_state(&t.path) {
                        TrackState::Ok => {
                            ui.label(RichText::new(format!("{} {file}", crate::icons::CHECK)).color(theme::OK))
                                .on_hover_text(&t.path);
                        }
                        TrackState::Loading => {
                            ui.label(RichText::new(format!("… {file}")).weak());
                        }
                        TrackState::Error(e) => {
                            ui.label(RichText::new(format!("{} {file}", crate::icons::WARNING)).color(theme::DANGER))
                                .on_hover_text(e);
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut t.out).range(1..=128));
                        let last = t.out + t.out_count.clamp(1, 2) - 1;
                        if channels > 0 && last > channels {
                            ui.label(RichText::new(crate::icons::WARNING).color(theme::DANGER))
                                .on_hover_text(format!("El dispositivo solo tiene {channels} salidas"));
                        }
                    });
                    egui::ComboBox::from_id_salt(("cnt", i))
                        .selected_text(if t.out_count >= 2 { "Estéreo" } else { "Mono" })
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut t.out_count, 1, "Mono");
                            ui.selectable_value(&mut t.out_count, 2, "Estéreo");
                        });
                    ui.add(egui::DragValue::new(&mut t.gain_db).range(-60.0..=12.0).speed(0.1).suffix(" dB"));
                    ui.horizontal(|ui| {
                        theme::switch(ui, &mut t.follow_tempo)
                            .on_hover_text("Si se apaga, esta pista suena a su velocidad original aunque cambie el tempo");
                        ui.label(RichText::new(if t.follow_tempo { "Sigue" } else { "Fijo" }).size(12.0).color(if t.follow_tempo { theme::CYAN } else { theme::MUTED }));
                    });
                    if theme::icon_button(ui, crate::icons::X, false, theme::DANGER, "Quitar pista").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            }));
            if let Some(i) = remove {
                s.tracks.remove(i);
            }
            if s.tracks.is_empty() {
                ui.label(RichText::new("Esta canción no tiene pistas todavía.").weak());
            }

            if !s.tracks.is_empty() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    theme::caps(ui, "Mezcla de pistas");
                    ui.label(RichText::new("volumen de cada pista en esta canción · doble clic: 0 dB").size(12.0).color(theme::MUTED));
                });
                track_faders(ui, &mut s, &meters);
            }

            ui.add_space(12.0);
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    theme::caps(ui, "Silencio extra");
                    ui.label(theme::mono("Al principio"));
                    ui.add(egui::DragValue::new(&mut s.lead_bars).range(0..=64).speed(0.1).suffix(" compases"))
                        .on_hover_text("Compases antes de que empiece el audio; con el clic activado sirven de cuenta de entrada");
                    ui.add_space(12.0);
                    ui.label(theme::mono("Al final"));
                    ui.add(egui::DragValue::new(&mut s.tail_bars).range(0..=64).speed(0.1).suffix(" compases"))
                        .on_hover_text("Compases de silencio después de que acabe el audio");
                });
            });

            ui.add_space(12.0);
            theme::card(ui, |ui| tempo_ui::tempo_editor(ui, &mut s, pos_beat));

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                theme::caps(ui, "Secciones");
                if theme::secondary(ui, "+ En el cursor").on_hover_text("Añade una sección en la posición actual").clicked() {
                    let n = s.sections.len() + 1;
                    s.sections.push(Section {
                        name: format!("Sección {n}"),
                        beat: (pos_beat / s.beats_per_bar.max(1) as f64).round() * s.beats_per_bar.max(1) as f64,
                        ..Default::default()
                    });
                }
            });
            let mut rm = None;
            let bpb = s.beats_per_bar.max(1) as f64;
            egui::Grid::new("sections").num_columns(5).spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
                for (i, sec) in s.sections.iter_mut().enumerate() {
                    ui.add(egui::TextEdit::singleline(&mut sec.name).desired_width(160.0).text_color(theme::AMBER));
                    ui.add(egui::DragValue::new(&mut sec.beat).range(0.0..=100000.0).speed(0.25).suffix(" tiempos"));
                    ui.label(RichText::new(tempo_ui::bar_label(sec.beat, bpb)).weak());
                    ui.horizontal(|ui| {
                        if ui.button(format!("{} Ir", crate::icons::PLAY)).clicked() {
                            seek = Some(map.time_at_beat(sec.beat));
                        }
                        if ui.button(format!("{} al compás", crate::icons::MAGNET)).on_hover_text("Ajusta al compás más cercano").clicked() {
                            sec.beat = (sec.beat / bpb).round() * bpb;
                        }
                    });
                    if theme::icon_button(ui, crate::icons::X, false, theme::DANGER, "Quitar sección").clicked() {
                        rm = Some(i);
                    }
                    ui.end_row();
                }
            });
            if let Some(i) = rm {
                s.sections.remove(i);
            }
            ui.add_space(12.0);
            let act = theme::card(ui, |ui| scene_ui::scene_editor(ui, &mut s, xr_connected, xr_snap.as_ref(), &mut scene_notice));
            scene_send |= act.send;
            ui.add_space(12.0);
            theme::caps(ui, "Notas");
            ui.add(egui::TextEdit::multiline(&mut s.notes).desired_rows(3).desired_width(f32::INFINITY));
        });

        self.tab = tab;
        self.arr = arr;
        if let Some(n) = scene_notice {
            self.notice = Some(n);
        }
        if scene_send {
            match self.send_scene(id) {
                Ok(n) => self.notice = Some(format!("Escena enviada a la mesa ({n} valores).")),
                Err(e) => self.notice = Some(e),
            }
        }
        if arr_out.undo {
            self.undo_edit();
            return;
        }
        if arr_out.redo {
            self.redo_edit();
            return;
        }
        if let Some(b) = arr_out.seek_beat {
            self.seek_secs(map.time_at_beat(b));
        }
        if s != original {
            if self.last_undo.elapsed() > Duration::from_millis(700) {
                self.undo.push(original.clone());
                if self.undo.len() > 100 {
                    self.undo.remove(0);
                }
            }
            self.last_undo = Instant::now();
            self.redo.clear();
            let resync = s.tracks != original.tracks
                || s.bpm != original.bpm
                || s.beats_per_bar != original.beats_per_bar
                || s.lead_bars != original.lead_bars
                || s.tail_bars != original.tail_bars
                || s.tempo != original.tempo;
            if let Some(slot) = self.lib.song_mut(id) {
                *slot = s;
            }
            self.touch();
            if resync {
                self.need_sync = Some(true);
            }
        }
        if let Some(t) = seek {
            self.seek_secs(t);
        }
        if add_stems {
            self.pick_files();
        }
        if delete {
            self.confirm_delete = Some(id);
        }
        if duplicate {
            if let Some(n) = self.lib.duplicate_song(id) {
                self.select(Some(n));
                self.touch();
            }
        }
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        // Tope de seguridad: ninguna canción dura más de 24 h; un dato absurdo no debe poder colgar el dibujo.
        let total = self.total_secs().min(24.0 * 3600.0);
        let pos = self.pos_secs();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 74.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect(rect, 10.0, theme::BG, Stroke::new(1.0, theme::LINE), egui::StrokeKind::Inside);
        if total <= 0.0 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Sin canción cargada",
                egui::FontId::proportional(14.0),
                Color32::from_gray(120),
            );
            return;
        }
        let x_of = |t: f64| rect.left() + (t / total) as f32 * rect.width();

        // Onda
        if let Some((_, env)) = &self.overview {
            let mid = rect.center().y;
            let half = rect.height() * 0.46;
            let n = env.len();
            let wpx = (rect.width().min(8192.0)) as usize;
            for px in 0..wpx {
                let a = px * n / wpx.max(1);
                let b = (((px + 1) * n / wpx.max(1)).max(a + 1)).min(n);
                let pk = env[a..b].iter().fold(0f32, |m, v| m.max(*v)).min(1.0);
                let h = pk.sqrt() * half;
                let x = rect.left() + px as f32;
                painter.line_segment([egui::pos2(x, mid - h), egui::pos2(x, mid + h)], Stroke::new(1.0, Color32::from_rgb(0x4c, 0x78, 0xa0)));
            }
        }
        // Compases
        if let Some(s) = self.selected.and_then(|id| self.lib.song(id)) {
            let map = s.tempo_map();
            let bpb = s.beats_per_bar.max(1) as f64;
            let bars = ((map.beat_at_time(total) / bpb) as usize + 1).min(50_000);
            let max_marks = (rect.width().clamp(1.0, 8192.0) / 28.0).max(1.0) as usize;
            let step = bars.div_ceil(max_marks).max(1).next_power_of_two();
            for b in (0..bars).step_by(step) {
                let x = x_of(map.time_at_beat(b as f64 * bpb));
                painter.line_segment([egui::pos2(x, rect.bottom() - 10.0), egui::pos2(x, rect.bottom())], Stroke::new(1.0, Color32::from_gray(110)));
                painter.text(
                    egui::pos2(x + 2.0, rect.bottom() - 11.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{}", b + 1),
                    egui::FontId::proportional(9.0),
                    Color32::from_gray(130),
                );
            }
            // Secciones
            for tp in &s.tempo {
                let x = x_of(map.time_at_beat(tp.beat));
                painter.text(
                    egui::pos2(x + 3.0, rect.bottom() - 24.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("♩={:.0}", tp.bpm),
                    egui::FontId::proportional(10.0),
                    Color32::from_rgb(130, 200, 230),
                );
            }
            for sec in &s.sections {
                let x = x_of(map.time_at_beat(sec.beat));
                painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(1.0, theme::AMBER.gamma_multiply(0.55)));
                painter.text(
                    egui::pos2(x + 3.0, rect.top() + 2.0),
                    egui::Align2::LEFT_TOP,
                    &sec.name,
                    egui::FontId::proportional(11.0),
                    theme::AMBER,
                );
            }
        }
        // Cabezal
        let x = x_of(pos.min(total));
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(2.0, Color32::from_rgb(0xff, 0x5a, 0x5a)));

        if resp.clicked() || resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let t = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * total;
                self.seek_secs(t);
            }
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        self.timeline(ui);
        ui.add_space(6.0);
        let total = self.total_secs();
        let pos = self.pos_secs();
        ui.horizontal(|ui| {
            let r10 = egui::CornerRadius::same(10);
            if ui.add_sized([44.0, 44.0], egui::Button::new(RichText::new(crate::icons::SKIP_BACK).size(18.0)).fill(theme::ELEVATED).corner_radius(r10)).on_hover_text("Al principio (Inicio)").clicked() {
                self.seek_secs(0.0);
            }
            let label = if self.is_playing() { crate::icons::PAUSE } else { crate::icons::PLAY };
            let play = egui::Button::new(RichText::new(label).size(18.0).color(theme::ON_AMBER)).fill(theme::AMBER).corner_radius(r10);
            if ui.add_sized([64.0, 44.0], play).on_hover_text("Reproducir / pausa (Espacio)").clicked() {
                self.toggle_play();
            }
            let lp = self.looping;
            let lb = egui::Button::new(RichText::new(format!("{} Bucle", crate::icons::REPEAT)).color(if lp { theme::AMBER } else { theme::TEXT }))
                .fill(theme::ELEVATED)
                .stroke(Stroke::new(1.0, if lp { theme::AMBER } else { theme::LINE }))
                .corner_radius(r10)
                .min_size(egui::vec2(0.0, 44.0));
            if ui.add(lb).on_hover_text("Repetir la canción (L)").clicked() {
                self.looping = !lp;
            }
            if let Some(s) = self.selected.and_then(|id| self.lib.song(id)).cloned() {
                let mut on = s.click_on;
                let clic = egui::Button::new(RichText::new(format!("{} Clic", crate::icons::METRONOME)).color(if on { theme::CYAN } else { theme::MUTED }))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, if on { theme::CYAN } else { theme::LINE }))
                    .corner_radius(egui::CornerRadius::same(10))
                    .min_size(egui::vec2(0.0, 44.0));
                if ui.add(clic).on_hover_text("Metrónomo por su salida (C)").clicked() {
                    on = !on;
                    if let Some(sm) = self.lib.song_mut(s.id) {
                        sm.click_on = on;
                    }
                    self.touch();
                }
                let bpb = s.beats_per_bar.max(1) as f64;
                let beat_index = s.tempo_map().beat_at_time(pos) as u64;
                ui.label(RichText::new(fmt_time(pos)).monospace().strong().size(24.0).color(theme::TEXT));
                ui.label(
                    RichText::new(format!(
                        "/ {} · compás {} · tiempo {} · {:.0} bpm",
                        fmt_time(total),
                        (beat_index as f64 / bpb) as u64 + 1,
                        (beat_index as f64 % bpb) as u64 + 1,
                        s.tempo_map().bpm_at_beat(beat_index as f64)
                    ))
                    .monospace()
                    .size(14.0)
                    .color(theme::MUTED),
                );
            }
            if !self.stretch_pending.is_empty() {
                ui.spinner();
                ui.label(format!("Calculando estirado de {} pistas…", self.stretch_pending.len()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.audio_badge(ui);
            });
        });
        ui.add_space(6.0);
        self.meters_ui(ui);
    }

    fn audio_badge(&mut self, ui: &mut egui::Ui) {
        match &self.engine {
            Some(e) => {
                let sh = &e.shared;
                let bad = sh.late.load(Relaxed) + sh.errors.load(Relaxed) + sh.over_budget.load(Relaxed);
                let col = if bad == 0 { theme::OK } else { theme::DANGER };
                let txt = format!(
                    "● {} · {} canales · {} Hz{}",
                    e.info.device,
                    e.info.channels,
                    e.info.sample_rate,
                    if bad == 0 { String::new() } else { format!(" · {bad} incidencias") }
                );
                if ui.add(egui::Label::new(RichText::new(txt).color(col)).sense(Sense::click())).on_hover_text("Clic: ajustes de audio").clicked() {
                    self.show_audio = true;
                }
            }
            None => {
                if ui.button(RichText::new(format!("{} Sin audio — configurar", crate::icons::WARNING)).color(theme::DANGER)).clicked() {
                    self.show_audio = true;
                }
            }
        }
    }

    fn meters_ui(&mut self, ui: &mut egui::Ui) {
        let mut used: Vec<usize> = Vec::new();
        if let Some(s) = self.selected.and_then(|id| self.lib.song(id)) {
            for t in &s.tracks {
                used.extend(t.outs());
            }
        }
        used.push(self.lib.audio.click_out.max(1) - 1);
        used.sort_unstable();
        used.dedup();
        used.retain(|c| *c < self.meters.len());
        ui.horizontal(|ui| {
            for ch in used {
                let db = self.meters[ch];
                let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 46.0), Sense::hover());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 2.0, Color32::from_gray(30));
                let h = (rect.height() - 14.0) * frac;
                let col = if db > -3.0 {
                    Color32::from_rgb(230, 70, 60)
                } else if db > -12.0 {
                    Color32::from_rgb(230, 190, 60)
                } else {
                    Color32::from_rgb(90, 190, 110)
                };
                let bar = egui::Rect::from_min_max(egui::pos2(rect.left() + 3.0, rect.bottom() - 14.0 - h), egui::pos2(rect.right() - 3.0, rect.bottom() - 14.0));
                p.rect_filled(bar, 1.0, col);
                p.text(egui::pos2(rect.center().x, rect.bottom() - 1.0), egui::Align2::CENTER_BOTTOM, format!("{}", ch + 1), egui::FontId::proportional(10.0), Color32::from_gray(170));
            }
        });
    }

    fn audio_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_audio;
        let mut apply = false;
        egui::Window::new("Ajustes de audio").open(&mut open).collapsible(false).default_width(420.0).show(ctx, |ui| {
            let a = &mut self.lib.audio;
            let mut changed = false;
            egui::Grid::new("audio").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Dispositivo");
                let current = if a.device.is_empty() { "Predeterminado del sistema".to_string() } else { a.device.clone() };
                egui::ComboBox::from_id_salt("dev").selected_text(current).width(260.0).show_ui(ui, |ui| {
                    changed |= ui.selectable_value(&mut a.device, String::new(), "Predeterminado del sistema").changed();
                    for n in &self.device_names {
                        changed |= ui.selectable_value(&mut a.device, n.clone(), n).changed();
                    }
                });
                ui.end_row();
                ui.label("Frecuencia");
                egui::ComboBox::from_id_salt("rate").selected_text(format!("{} Hz", a.rate)).show_ui(ui, |ui| {
                    for r in [44_100u32, 48_000, 88_200, 96_000] {
                        changed |= ui.selectable_value(&mut a.rate, r, format!("{r} Hz")).changed();
                    }
                });
                ui.end_row();
                ui.label("Búfer (0 = sistema)");
                changed |= ui.add(egui::DragValue::new(&mut a.buffer).range(0..=4096).speed(8.0).suffix(" fotogramas")).changed();
                ui.end_row();
                ui.label("Salida del clic");
                changed |= ui.add(egui::DragValue::new(&mut a.click_out).range(1..=128)).changed();
                ui.end_row();
                ui.label("Volumen del clic");
                changed |= ui.add(egui::Slider::new(&mut a.click_gain, 0.0..=1.0)).changed();
                ui.end_row();
            });
            if changed {
                apply = true;
            }
            ui.add_space(6.0);
            if ui.button("Reabrir dispositivo").clicked() {
                apply = true;
            }
            ui.separator();
            if let Some(e) = &self.engine_err {
                ui.colored_label(theme::DANGER, e);
            }
            if let Some(e) = &self.engine {
                let sh = &e.shared;
                ui.label(format!(
                    "{} · {} · {} canales · {} Hz · {} · búfer pedido {} (rango {})",
                    e.info.host,
                    e.info.device,
                    e.info.channels,
                    e.info.sample_rate,
                    e.info.format,
                    e.info.buffer_requested.map(|b| b.to_string()).unwrap_or_else(|| "sistema".into()),
                    e.info.buffer_range
                ));
                let budget = sh.last_frames.load(Relaxed) as f64 / sh.sample_rate as f64 * 1e6;
                ui.label(format!(
                    "Callback máx {} µs de {:.0} µs · tardíos {} · >70 % {} · errores {}",
                    sh.max_cb_us.load(Relaxed),
                    budget,
                    sh.late.load(Relaxed),
                    sh.over_budget.load(Relaxed),
                    sh.errors.load(Relaxed)
                ));
                if ui.button("Poner contadores a cero").clicked() {
                    sh.max_cb_us.store(0, Relaxed);
                    sh.late.store(0, Relaxed);
                    sh.over_budget.store(0, Relaxed);
                    sh.errors.store(0, Relaxed);
                }
            }
        });
        self.show_audio = open;
        if apply {
            self.touch();
            self.open_engine();
            self.need_sync = Some(false);
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.confirm_delete else { return };
        let name = self.lib.song(id).map(|s| s.name.clone()).unwrap_or_default();
        let mut close = false;
        egui::Window::new("Borrar canción").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label(format!("¿Borrar «{name}» de la biblioteca?"));
            ui.label(RichText::new("Los archivos WAV no se tocan.").weak());
            ui.horizontal(|ui| {
                if ui.button("Borrar").clicked() {
                    self.lib.remove_song(id);
                    if self.selected == Some(id) {
                        let next = self.lib.songs.first().map(|s| s.id);
                        self.selected = None;
                        self.select(next);
                        self.need_sync = Some(false);
                    }
                    self.touch();
                    close = true;
                }
                if ui.button("Cancelar").clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.confirm_delete = None;
        }
    }
}

impl App {
    /// Un paso de la lógica de la app (se llama desde la interfaz, o en bucle en modo sin ventana).
    pub(crate) fn tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;

        if self.pending_exit.map(|t| Instant::now() >= t).unwrap_or(false) {
            std::process::exit(0);
        }
        self.watch_audio();
        self.upd_tick(ctx);
        self.api_poll();
        self.poll_loader();
        self.poll_bundle();
        self.poll_stretch();
        self.midi_poll();
        // Mientras se arrastra o se escribe no se recalcula nada: se espera a que pare la edición.
        if self.mode == Mode::Edit && self.last_change.elapsed() >= Duration::from_millis(350) {
            self.sync_engine(ctx);
        }
        if self.in_live() {
            self.live_tick(ctx);
        }
        if self.last_gc.elapsed() >= Duration::from_secs(5) {
            self.last_gc = Instant::now();
            self.gc_cache();
        }
        self.update_overview();
        self.update_meters(dt);

        if let Some(e) = &self.engine {
            e.shared.looping.store(self.looping, Relaxed);
            let click_on = if self.in_live() {
                self.live_click_on
            } else {
                self.selected.and_then(|id| self.lib.song(id)).map(|s| s.click_on).unwrap_or(true)
            };
            e.shared.click_on.store(click_on, Relaxed);
        }
        if self.dirty && self.last_change.elapsed() >= AUTOSAVE_AFTER {
            self.save();
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

impl App {
    /// Dibuja un fotograma de toda la interfaz.
    pub(crate) fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();

        self.guard_close(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() && self.mode == Mode::Edit && !self.locked {
            let project = dropped.iter().find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(stagedeck_project::bundle::EXTENSION)));
            match project.cloned() {
                Some(p) => self.import_project(&ctx, p),
                None => self.add_files(dropped),
            }
        }

        if self.in_live() {
            if !ctx.egui_wants_keyboard_input() {
                let (space, n, p, home, c) = ctx.input(|i| {
                    (
                        i.key_pressed(egui::Key::Space),
                        i.key_pressed(egui::Key::N),
                        i.key_pressed(egui::Key::P),
                        i.key_pressed(egui::Key::Home),
                        i.key_pressed(egui::Key::C),
                    )
                });
                if space {
                    self.live_play_pause();
                }
                if n {
                    self.live_next();
                }
                if p {
                    self.live_prev();
                }
                if home {
                    self.live_restart();
                }
                if c {
                    self.live_click_on = !self.live_click_on;
                }
            }
        } else if !ctx.egui_wants_keyboard_input() {
            let (space, home, l, c, left, right) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::Home),
                    i.key_pressed(egui::Key::L),
                    i.key_pressed(egui::Key::C),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                )
            });
            if space {
                self.toggle_play();
            }
            if home {
                self.seek_secs(0.0);
            }
            if l {
                self.looping = !self.looping;
            }
            if c {
                if let Some(id) = self.selected {
                    if let Some(s) = self.lib.song_mut(id) {
                        s.click_on = !s.click_on;
                    }
                    self.touch();
                }
            }
            if left {
                self.seek_secs(self.pos_secs() - 5.0);
            }
            if right {
                self.seek_secs(self.pos_secs() + 5.0);
            }
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu(ui));

        let banner = self.engine_err.clone().map(|e| format!("Audio: {e}")).or_else(|| self.notice.clone());
        if let Some(msg) = banner {
            egui::Panel::top("banner").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(theme::AMBER, format!("{} {msg}", crate::icons::WARNING));
                    if self.engine_err.is_none() && ui.small_button("Cerrar").clicked() {
                        self.notice = None;
                    }
                });
            });
        }

        if self.mode == Mode::Mixer {
            if self.live.is_some() {
                egui::Panel::bottom("live_bar").show(ui, |ui| self.live_mini_bar(ui));
            }
            egui::CentralPanel::default().show(ui, |ui| self.mixer_screen(ui));
            self.audio_window(&ctx);
            self.midi_window(&ctx);
            self.mcp_window(&ctx);
            self.update_window(&ctx);
            return;
        }

        if self.mode == Mode::Live {
            egui::CentralPanel::default().show(ui, |ui| self.live_screen(ui));
            self.audio_window(&ctx);
            self.midi_window(&ctx);
            self.mcp_window(&ctx);
            self.update_window(&ctx);
            return;
        }

        egui::Panel::bottom("transport").show(ui, |ui| {
            ui.add_space(6.0);
            self.transport(ui);
            ui.add_space(6.0);
        });
        let locked = self.locked;
        egui::Panel::left("bank").default_size(280.0).min_size(200.0).show(ui, |ui| {
            ui.add_enabled_ui(!locked, |ui| self.bank(ui));
        });
        egui::CentralPanel::default().show(ui, |ui| {
            if locked {
                ui.label(RichText::new(format!("{} Edición bloqueada: desbloquea en la barra superior para modificar.", crate::icons::LOCK)).color(Color32::from_rgb(230, 170, 80)));
            }
            ui.add_enabled_ui(!locked, |ui| match self.bank_tab {
                BankTab::Songs => self.song_editor(ui),
                BankTab::Sets => self.setlist_editor(ui),
            });
        });

        self.audio_window(&ctx);
        self.midi_window(&ctx);
        self.mcp_window(&ctx);
        self.update_window(&ctx);
        self.delete_dialog(&ctx);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tick(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self) {
        self.control = None; // borra el token
        if self.dirty {
            self.save();
        }
    }
}

#[cfg(test)]
mod uitest;

/// Faders verticales independientes, uno por pista, con su medidor (la salida de la pista) y su mute.
fn track_faders(ui: &mut egui::Ui, s: &mut Song, meters: &[f32]) {
    const H: f32 = 170.0;
    theme::card(ui, |ui| {
        egui::ScrollArea::horizontal().id_salt("track_faders").show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for (i, t) in s.tracks.iter_mut().enumerate() {
                    egui::Frame::new()
                        .fill(theme::ELEVATED)
                        .stroke(Stroke::new(1.0, theme::LINE))
                        .corner_radius(egui::CornerRadius::same(theme::R_FIELD))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_width(70.0);
                            ui.vertical_centered(|ui| {
                                let name = if t.name.is_empty() { format!("Pista {}", i + 1) } else { t.name.clone() };
                                ui.add(egui::Label::new(RichText::new(name).size(12.0).strong()).truncate());
                                ui.label(RichText::new(format!("sal. {}", if t.out_count >= 2 { format!("{}-{}", t.out, t.out + 1) } else { t.out.to_string() })).size(10.0).color(theme::MUTED));
                                let mb = egui::Button::new(RichText::new("M").size(11.0).strong().color(if t.muted { Color32::BLACK } else { theme::MUTED }))
                                    .fill(if t.muted { theme::DANGER } else { theme::LINE })
                                    .min_size(egui::vec2(52.0, 20.0));
                                if ui.add(mb).on_hover_text("Silenciar pista").clicked() {
                                    t.muted = !t.muted;
                                }
                                ui.horizontal(|ui| {
                                    let (mr, _) = ui.allocate_exact_size(egui::vec2(8.0, H), Sense::hover());
                                    let p = ui.painter_at(mr);
                                    p.rect_filled(mr, 3.0, theme::BG);
                                    let db = meters.get(t.out.saturating_sub(1)).copied().unwrap_or(-90.0);
                                    let frac = if t.muted { 0.0 } else { ((db + 60.0) / 60.0).clamp(0.0, 1.0) };
                                    let col = if db > -3.0 { theme::DANGER } else if db > -12.0 { theme::AMBER } else { theme::OK };
                                    p.rect_filled(egui::Rect::from_min_max(egui::pos2(mr.left(), mr.bottom() - mr.height() * frac), mr.right_bottom()), 1.0, col);
                                    ui.spacing_mut().slider_width = H;
                                    let r = ui.add(egui::Slider::new(&mut t.gain_db, -60.0..=12.0).vertical().show_value(false).clamping(egui::SliderClamping::Always));
                                    if r.double_clicked() {
                                        t.gain_db = 0.0;
                                    }
                                });
                                let txt = if t.gain_db <= -59.9 { "-∞".to_string() } else { format!("{:+.1} dB", t.gain_db) };
                                ui.label(RichText::new(txt).monospace().size(11.0));
                            });
                        });
                }
            });
        });
    });
}
