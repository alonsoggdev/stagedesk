//! StageDeck en el móvil, solo para practicar: abre un proyecto exportado desde el ordenador y reproduce
//! sus canciones por la salida del propio teléfono, con silenciar/solo por pista, velocidad y bucle.

#[path = "../../app/src/icons.rs"]
#[allow(dead_code)]
mod icons;
mod platform;
mod song;
#[path = "../../app/src/theme.rs"]
#[allow(dead_code)]
mod theme;

use eframe::egui::{self, Color32, RichText};
use platform::Platform;
use stagedeck_engine::{Options, Player, PosMode, Program};
use stagedeck_project::{bundle, Library};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// Margen de volumen: en el ordenador cada pista va a su salida; aquí se suman todas en dos.
const MASTER: f32 = 0.7;

struct App {
    platform: Platform,
    library: Option<(Library, PathBuf)>,
    /// Setlist que se está viendo; `None` = todas las canciones.
    set: Option<u64>,
    /// Canciones de la lista desde la que se abrió, y cuál de ellas está abierta.
    queue: Vec<u64>,
    open: Option<usize>,
    ready: Option<song::Ready>,
    loading: Option<Receiver<Result<song::Ready, String>>>,
    /// Posición (en tiempos) y si sonaba, para retomarlas al cambiar la velocidad.
    resume: Option<(f64, bool)>,
    importing: Option<Receiver<Result<PathBuf, String>>>,
    player: Option<Player>,
    speed: f64,
    click: bool,
    looping: bool,
    /// Tramo (segundos) que se está repitiendo.
    loop_range: Option<(f64, f64)>,
    /// Silenciados, solos y volúmenes mientras se vuelve a preparar la canción.
    keep_mix: Option<Vec<(bool, bool, f32)>>,
    message: String,
}

impl App {
    fn new(platform: Platform) -> Self {
        let mut app = App {
            platform,
            library: None,
            set: None,
            queue: vec![],
            open: None,
            ready: None,
            loading: None,
            resume: None,
            importing: None,
            player: None,
            speed: 1.0,
            click: false,
            looping: false,
            loop_range: None,
            keep_mix: None,
            message: String::new(),
        };
        if let Ok(path) = std::fs::read_to_string(app.platform.dir.join("ultimo.txt")) {
            app.load_library(PathBuf::from(path.trim()));
            // Para capturas de la vista previa.
            if let Some(i) = std::env::var("STAGEDECK_PRACTICE_OPEN").ok().and_then(|v| v.parse().ok()) {
                if let Some((lib, _)) = &app.library {
                    app.queue = lib.songs.iter().map(|s| s.id).collect();
                    app.open_song(i);
                }
            }
        }
        app
    }

    fn load_library(&mut self, json: PathBuf) {
        match Library::load(&json) {
            Ok(lib) => {
                self.close_song();
                self.set = lib.setlists.first().map(|s| s.id);
                let base = json.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                self.library = Some((lib, base));
                let _ = std::fs::write(self.platform.dir.join("ultimo.txt"), json.to_string_lossy().as_bytes());
            }
            Err(e) => self.message = format!("{e:#}"),
        }
    }

    /// Si hay un proyecto esperando en la bandeja de entrada, lo importa en otro hilo.
    fn poll_inbox(&mut self) {
        let error = self.platform.dir.join(platform::INBOX_ERROR);
        if let Ok(e) = std::fs::read_to_string(&error) {
            self.message = format!("No se pudo copiar el archivo: {e}");
            let _ = std::fs::remove_file(error);
        }
        if let Some(rx) = &self.importing {
            if let Ok(result) = rx.try_recv() {
                self.importing = None;
                match result {
                    Ok(json) => {
                        // Solo se conserva el último proyecto: en el móvil el espacio es poco.
                        let old = self.library.as_ref().map(|(_, b)| b.clone());
                        self.load_library(json);
                        let new = self.library.as_ref().map(|(_, b)| b.clone());
                        if let (Some(old), true) = (old.clone(), old != new) {
                            if old.starts_with(self.platform.dir.join("Proyectos")) {
                                let _ = std::fs::remove_dir_all(old);
                            }
                        }
                        self.message = "Proyecto importado".into();
                    }
                    Err(e) => self.message = e,
                }
            }
            return;
        }
        let inbox = self.platform.dir.join(platform::INBOX);
        if inbox.is_file() {
            let into = self.platform.dir.join("Proyectos");
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let result = bundle::import(&inbox, &into).map_err(|e| format!("{e:#}"));
                let _ = std::fs::remove_file(&inbox);
                let _ = tx.send(result);
            });
            self.importing = Some(rx);
        }
    }

    fn close_song(&mut self) {
        self.player = None;
        self.ready = None;
        self.loading = None;
        self.resume = None;
        self.keep_mix = None;
        self.loop_range = None;
        self.open = None;
    }

    fn open_song(&mut self, index: usize) {
        self.player = None;
        self.ready = None;
        self.resume = None;
        self.speed = 1.0;
        self.looping = false;
        self.loop_range = None;
        self.keep_mix = None;
        self.open = Some(index);
        self.prepare(Default::default());
    }

    fn prepare(&mut self, cache: song::Cache) {
        let Some((lib, base)) = &self.library else { return };
        let Some(song) = self.open.and_then(|i| self.queue.get(i)).and_then(|id| lib.song(*id)).cloned() else { return };
        let (base, speed) = (base.clone(), self.speed);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| song::build(song, &base, speed, cache))
                .unwrap_or_else(|_| Err("No se pudo preparar la canción (¿falta memoria?)".into()));
            let _ = tx.send(result);
        });
        self.loading = Some(rx);
    }

    fn poll_loading(&mut self) {
        let Some(rx) = &self.loading else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.loading = None;
        match result {
            Ok(mut ready) => {
                if let Some(mix) = self.keep_mix.take() {
                    for (p, (muted, solo, volume)) in ready.parts.iter_mut().zip(mix) {
                        (p.muted, p.solo, p.volume) = (muted, solo, volume);
                    }
                }
                self.loop_range = None;
                self.message = ready.warnings.join("\n");
                if self.player.as_ref().is_none_or(|p| p.shared.sample_rate != ready.rate) {
                    self.player = None;
                    let options = Options { host: None, device: None, rate: Some(ready.rate), channels: Some(2), buffer: None };
                    match Player::open(&options, 0) {
                        Ok(p) => self.player = Some(p),
                        Err(e) => self.message = format!("No se pudo abrir el audio: {e:#}"),
                    }
                }
                self.ready = Some(ready);
                let (beat, play) = self.resume.take().unwrap_or((0.0, false));
                self.send(PosMode::Reset { play });
                if beat > 0.0 {
                    self.seek_beat(beat);
                }
            }
            Err(e) => self.message = e,
        }
    }

    fn send(&mut self, mode: PosMode) {
        let (Some(player), Some(ready)) = (&self.player, &self.ready) else { return };
        player.shared.click_both.store(true, Relaxed);
        if let Err(e) = player.load_program_with(Program::single(ready.engine_song(MASTER)), mode) {
            self.message = format!("{e:#}");
        }
    }

    fn secs(&self) -> (f64, f64) {
        match (&self.player, &self.ready) {
            (Some(p), Some(r)) => (p.shared.pos.load(Relaxed) as f64 / r.rate as f64, r.end as f64 / r.rate as f64),
            _ => (0.0, 0.0),
        }
    }

    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.shared.playing.load(Relaxed))
    }

    fn seek_secs(&mut self, secs: f64) {
        if let (Some(p), Some(r)) = (&self.player, &self.ready) {
            p.shared.seek.store((secs.max(0.0) * r.rate as f64).round() as i64, Relaxed);
        }
    }

    fn seek_beat(&mut self, beat: f64) {
        if let Some(t) = self.ready.as_ref().map(|r| r.map.time_at_beat(beat)) {
            self.seek_secs(t);
        }
    }

    fn play_pause(&mut self) {
        let (pos, total) = self.secs();
        if let Some(p) = &self.player {
            let play = !p.shared.playing.load(Relaxed);
            if play && pos >= total - 0.05 {
                p.shared.seek.store(0, Relaxed);
            }
            p.shared.playing.store(play, Relaxed);
        }
    }

    /// Principio y final (en segundos) de la sección en la que está `secs`.
    fn section_at(&self, secs: f64) -> Option<(usize, f64, f64)> {
        let r = self.ready.as_ref()?;
        let starts: Vec<f64> = r.song.sorted_sections().iter().map(|s| r.map.time_at_beat(s.beat)).collect();
        let i = starts.iter().rposition(|t| *t <= secs + 0.05)?;
        let end = starts.get(i + 1).copied().unwrap_or(r.end as f64 / r.rate as f64);
        Some((i, starts[i], end))
    }

    fn change_speed(&mut self, speed: f64) {
        let Some(ready) = self.ready.take() else { return };
        let pos = self.player.as_ref().map(|p| p.shared.pos.load(Relaxed) as f64 / ready.rate as f64).unwrap_or(0.0);
        let playing = self.playing();
        if let Some(p) = &self.player {
            p.shared.playing.store(false, Relaxed);
        }
        self.resume = Some((ready.map.beat_at_time(pos), playing));
        self.speed = speed;
        self.prepare(ready.cache);
        // Las mezclas elegidas se pierden al volver a preparar: se guardan y se reponen.
        self.keep_mix = Some(ready.parts.iter().map(|p| (p.muted, p.solo, p.volume)).collect());
    }

    // ------------------------------------------------------------------ pantallas

    fn home(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("StageDeck").font(theme::display(28.0)).color(theme::TEXT));
        ui.label(RichText::new("Para practicar en el móvil").color(theme::MUTED));
        ui.add_space(8.0);
        if self.importing.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Importando el proyecto…");
            });
        } else if theme::primary(ui, "Importar proyecto").clicked() {
            if let Err(e) = self.platform.pick_project() {
                self.message = e;
            }
        }
        if !self.message.is_empty() {
            ui.label(RichText::new(&self.message).color(theme::AMBER));
        }
        let Some((lib, _)) = &self.library else {
            ui.add_space(16.0);
            ui.label("Pide el archivo .stagedeck (en el ordenador: Archivo ▸ Exportar proyecto…), pásalo al móvil e impórtalo.");
            return;
        };
        ui.add_space(8.0);
        let mut set = self.set;
        ui.horizontal_wrapped(|ui| {
            for s in &lib.setlists {
                if ui.selectable_label(set == Some(s.id), &s.name).clicked() {
                    set = Some(s.id);
                }
            }
            if ui.selectable_label(set.is_none(), "Todas").clicked() {
                set = None;
            }
        });
        // Cada fila: título, detalle y, si se puede abrir, la canción.
        let rows: Vec<(String, String, Option<u64>)> = match set.and_then(|id| lib.setlist(id)) {
            Some(s) => s
                .items
                .iter()
                .map(|i| match &i.guide {
                    Some(g) => (g.name.clone(), format!("guía, sin pistas · {}", g.notes), None),
                    None => {
                        let song = lib.song(i.song_id);
                        (i.title(lib), song.map(meta).unwrap_or_default(), song.map(|s| s.id))
                    }
                })
                .collect(),
            None => lib.songs.iter().map(|s| (s.name.clone(), meta(s), Some(s.id))).collect(),
        };
        let mut chosen = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (n, (title, meta, id)) in rows.iter().enumerate() {
                if theme::list_row(ui, false, &format!("{}.  {title}", n + 1), meta).clicked() && id.is_some() {
                    chosen = *id;
                }
            }
        });
        self.set = set;
        if let Some(id) = chosen {
            self.queue = rows.iter().filter_map(|r| r.2).collect();
            if let Some(i) = self.queue.iter().position(|x| *x == id) {
                self.open_song(i);
            }
        }
    }

    fn song_screen(&mut self, ui: &mut egui::Ui, index: usize) {
        let name = self
            .library
            .as_ref()
            .and_then(|(lib, _)| lib.song(*self.queue.get(index)?))
            .map(|s| s.name.clone())
            .unwrap_or_default();
        ui.horizontal(|ui| {
            if big(ui, icons::CARET_LEFT, false).clicked() {
                self.close_song();
            }
            ui.vertical(|ui| {
                ui.label(RichText::new(name).font(theme::display(20.0)).color(theme::TEXT));
                ui.label(RichText::new(format!("{} de {}", index + 1, self.queue.len())).color(theme::MUTED).size(12.0));
            });
        });
        if self.open.is_none() {
            return;
        }
        if !self.message.is_empty() {
            ui.label(RichText::new(&self.message).color(theme::AMBER));
        }
        let Some(ready) = &self.ready else {
            if self.loading.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Preparando la canción…");
                });
            }
            return;
        };
        let sections: Vec<(String, f64)> = ready.song.sorted_sections().iter().map(|s| (s.name.clone(), ready.map.time_at_beat(s.beat))).collect();
        let (mut pos, total) = self.secs();
        let current = self.section_at(pos);

        ui.add_space(8.0);
        ui.label(RichText::new(format!("{} / {}", time(pos), time(total))).monospace().size(26.0).color(theme::TEXT));
        ui.spacing_mut().slider_width = ui.available_width() - 8.0;
        if ui.add(egui::Slider::new(&mut pos, 0.0..=total.max(0.1)).show_value(false)).changed() {
            self.seek_secs(pos);
        }
        ui.add_space(4.0);
        let playing = self.playing();
        ui.horizontal(|ui| {
            if big(ui, icons::SKIP_BACK, false).on_hover_text("Canción anterior").clicked() {
                if pos > 2.0 || index == 0 {
                    self.seek_secs(0.0);
                } else {
                    self.open_song(index - 1);
                }
            }
            if big(ui, if playing { icons::PAUSE } else { icons::PLAY }, true).clicked() {
                self.play_pause();
            }
            if big(ui, icons::SKIP_FORWARD, false).on_hover_text("Canción siguiente").clicked() && index + 1 < self.queue.len() {
                self.open_song(index + 1);
            }
            if toggle(ui, icons::REPEAT, self.looping).clicked() {
                self.looping = !self.looping;
            }
            if toggle(ui, icons::METRONOME, self.click).clicked() {
                self.click = !self.click;
            }
        });
        if self.open != Some(index) {
            return;
        }
        if self.looping {
            let what = if sections.is_empty() { "Se repite la canción" } else { "Se repite la sección actual" };
            ui.label(RichText::new(what).size(12.0).color(theme::CYAN));
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if !sections.is_empty() {
                ui.add_space(8.0);
                theme::caps(ui, "Secciones");
                ui.horizontal_wrapped(|ui| {
                    for (i, (name, at)) in sections.iter().enumerate() {
                        if ui.selectable_label(current.map(|c| c.0) == Some(i), name).clicked() {
                            self.seek_secs(*at);
                        }
                    }
                });
            }
            ui.add_space(8.0);
            theme::caps(ui, "Velocidad (sin cambiar el tono)");
            ui.horizontal_wrapped(|ui| {
                for percent in [60, 70, 80, 90, 100, 110] {
                    let s = percent as f64 / 100.0;
                    if ui.selectable_label((self.speed - s).abs() < 1e-3, format!("{percent}%")).clicked() && (self.speed - s).abs() > 1e-3 {
                        self.change_speed(s);
                    }
                }
            });
            ui.add_space(8.0);
            theme::caps(ui, "Pistas");
            let mut changed = false;
            if let Some(ready) = &mut self.ready {
                for part in &mut ready.parts {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if toggle(ui, "M", part.muted).clicked() {
                            part.muted = !part.muted;
                            changed = true;
                        }
                        if toggle(ui, "S", part.solo).clicked() {
                            part.solo = !part.solo;
                            changed = true;
                        }
                        ui.vertical(|ui| {
                            ui.label(&part.name);
                            ui.spacing_mut().slider_width = ui.available_width() - 8.0;
                            changed |= ui.add(egui::Slider::new(&mut part.volume, 0.0..=1.5).show_value(false)).changed();
                        });
                    });
                }
            }
            if changed {
                self.send(PosMode::Keep);
            }
        });
    }
}

fn meta(s: &stagedeck_project::Song) -> String {
    format!("{:.0} bpm · {} pistas", s.bpm, s.tracks.len())
}

fn time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Botón grande, cómodo para el dedo.
fn big(ui: &mut egui::Ui, text: &str, primary: bool) -> egui::Response {
    let (fill, color) = if primary { (theme::AMBER, theme::ON_AMBER) } else { (theme::ELEVATED, theme::TEXT) };
    ui.add(egui::Button::new(RichText::new(text).size(22.0).color(color)).fill(fill).min_size(egui::vec2(if primary { 72.0 } else { 52.0 }, 52.0)))
}

fn toggle(ui: &mut egui::Ui, text: &str, on: bool) -> egui::Response {
    let (fill, color) = if on { (theme::CYAN, theme::ON_CYAN) } else { (theme::ELEVATED, theme::MUTED) };
    ui.add(egui::Button::new(RichText::new(text).size(18.0).strong().color(color)).fill(fill).min_size(egui::vec2(48.0, 48.0)))
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_inbox();
        self.poll_loading();
        if let Some(p) = &self.player {
            p.shared.click_on.store(self.click, Relaxed);
            let sectioned = self.ready.as_ref().is_some_and(|r| !r.song.sections.is_empty());
            p.shared.looping.store(self.looping && !sectioned, Relaxed);
        }
        // Bucle de sección: se recuerda el tramo y, al llegar a su final, se vuelve al principio.
        if !(self.looping && self.playing()) {
            self.loop_range = None;
        } else {
            let (pos, _) = self.secs();
            match self.loop_range {
                Some((start, end)) if pos >= start - 0.2 && pos <= end + 0.5 => {
                    if pos >= end - 0.05 {
                        self.seek_secs(start);
                    }
                }
                // Al empezar, o si se ha saltado a otra parte: se repite la sección de donde está.
                _ => self.loop_range = self.section_at(pos).map(|(_, start, end)| (start, end)),
            }
        }
        let busy = self.playing() || self.loading.is_some() || self.importing.is_some();
        ctx.request_repaint_after(Duration::from_millis(if busy { 16 } else { 400 }));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin { left: 14, right: 14, top: 28, bottom: 12 }).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.spacing_mut().interact_size.y = 38.0;
            ui.spacing_mut().button_padding = egui::vec2(12.0, 8.0);
            match self.open {
                Some(i) => self.song_screen(ui, i),
                None => self.home(ui),
            }
        });
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Color32::from_rgb(14, 17, 22).to_normalized_gamma_f32()
    }
}

fn run(options: eframe::NativeOptions, platform: Platform) -> eframe::Result {
    eframe::run_native(
        "StageDeck práctica",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(App::new(platform)))
        }),
    )
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    let dir = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
    let options = eframe::NativeOptions { android_app: Some(app.clone()), ..Default::default() };
    if let Err(e) = run(options, Platform { dir, app }) {
        eprintln!("{e}");
    }
}

/// Vista previa en el ordenador. `STAGEDECK_PRACTICE_DIR` cambia la carpeta de datos.
#[cfg(not(target_os = "android"))]
pub fn run_desktop() -> eframe::Result {
    let dir = std::env::var_os("STAGEDECK_PRACTICE_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("stagedeck-practice"));
    let _ = std::fs::create_dir_all(&dir);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([400.0, 820.0]).with_title("StageDeck práctica"),
        ..Default::default()
    };
    run(options, Platform { dir })
}
