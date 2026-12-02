//! Actualizaciones desde dentro de la app: aviso de versión nueva, descarga comprobada y reinicio.

use super::*;
use serde_json::Value;
use stagedeck_updater as upd;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_REPO: &str = "alonsoggdev/stagedesk";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

pub struct UpSettings {
    pub repo: String,
    pub token: String,
    pub include_prereleases: bool,
    pub auto_check: bool,
    /// Solo para pruebas: otra dirección de la API.
    pub api_base: Option<String>,
}

impl Default for UpSettings {
    fn default() -> Self {
        Self { repo: DEFAULT_REPO.into(), token: String::new(), include_prereleases: false, auto_check: true, api_base: None }
    }
}

impl UpSettings {
    fn load(path: &Path) -> Self {
        let mut s = UpSettings::default();
        if let Some(v) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            if let Some(r) = v.get("repo").and_then(|x| x.as_str()).filter(|r| !r.is_empty()) {
                s.repo = r.to_string();
            }
            s.token = v.get("token").and_then(|x| x.as_str()).unwrap_or("").to_string();
            s.include_prereleases = v.get("include_prereleases").and_then(|x| x.as_bool()).unwrap_or(false);
            s.auto_check = v.get("auto_check").and_then(|x| x.as_bool()).unwrap_or(true);
            s.api_base = v.get("api_base").and_then(|x| x.as_str()).map(String::from);
        }
        s
    }

    fn save(&self, path: &Path) {
        let v = json!({"repo": self.repo, "token": self.token, "include_prereleases": self.include_prereleases, "auto_check": self.auto_check, "api_base": self.api_base});
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::write(path, serde_json::to_string_pretty(&v).unwrap_or_default()).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                // El token es un secreto: solo lo lee tu usuario.
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }

    fn config(&self) -> upd::Config {
        let mut c = upd::Config::new(&self.repo, Some(self.token.clone()), self.include_prereleases);
        if let Some(b) = &self.api_base {
            c.api_base = b.clone();
        }
        c
    }
}

pub enum UpStatus {
    Idle,
    Checking,
    UpToDate,
    Available(upd::Release),
    Downloading { rel: upd::Release, done: u64, total: u64 },
    Ready { rel: upd::Release, staged: PathBuf },
    Applying,
    Error(String),
}

enum Msg {
    Checked(Result<Option<upd::Release>, String>),
    Progress(u64, u64),
    Downloaded(Result<PathBuf, String>),
}

pub struct Updates {
    file: PathBuf,
    pub settings: UpSettings,
    pub status: UpStatus,
    pub show: bool,
    pub token_edit: String,
    pub install: upd::InstallKind,
    last_check: Option<Instant>,
    started: Instant,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    notified: Option<String>,
}

impl Updates {
    pub fn new() -> Self {
        let file = data_dir().join("actualizaciones.json");
        let settings = UpSettings::load(&file);
        let (tx, rx) = channel();
        // Restos de una actualización anterior.
        let _ = std::fs::remove_dir_all(data_dir().join("descargas"));
        let install = upd::detect_install(&std::env::current_exe().unwrap_or_default());
        Updates {
            token_edit: settings.token.clone(),
            file,
            settings,
            status: UpStatus::Idle,
            show: false,
            install,
            last_check: None,
            started: Instant::now(),
            rx,
            tx,
            notified: None,
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self.status, UpStatus::Checking | UpStatus::Downloading { .. } | UpStatus::Applying)
    }
}

impl App {
    pub(crate) fn upd_start_check(&mut self, ctx: &egui::Context) {
        if self.upd.busy() {
            return;
        }
        self.upd.status = UpStatus::Checking;
        self.upd.last_check = Some(Instant::now());
        let (cfg, tx, ctx) = (self.upd.settings.config(), self.upd.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = upd::check(&cfg, VERSION);
            let _ = tx.send(Msg::Checked(r));
            ctx.request_repaint();
        });
    }

    pub(crate) fn upd_start_download(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let UpStatus::Available(rel) = &self.upd.status else { return Err("No hay ninguna actualización disponible para descargar".into()) };
        let rel = rel.clone();
        let name = upd::platform_asset_name();
        let asset = rel.asset(name).cloned().ok_or_else(|| format!("La versión {} no trae el paquete para este sistema ({name})", rel.version))?;
        self.upd.status = UpStatus::Downloading { rel: rel.clone(), done: 0, total: asset.size };
        let (cfg, tx, ctx) = (self.upd.settings.config(), self.upd.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let run = || -> Result<PathBuf, String> {
                let hash = upd::expected_hash(&cfg, &rel, &asset)?;
                let dir = data_dir().join("descargas");
                let zip = dir.join(&asset.name);
                let (tx2, ctx2) = (tx.clone(), ctx.clone());
                let mut last = Instant::now();
                upd::download(&cfg, &asset, &hash, &zip, &mut |d, t| {
                    if last.elapsed() > Duration::from_millis(150) {
                        last = Instant::now();
                        let _ = tx2.send(Msg::Progress(d, t));
                        ctx2.request_repaint();
                    }
                })?;
                let staged = dir.join("nueva");
                upd::extract_zip(&zip, &staged)?;
                let _ = std::fs::remove_file(&zip);
                Ok(staged)
            };
            let _ = tx.send(Msg::Downloaded(run()));
            ctx.request_repaint();
        });
        Ok(())
    }

    /// ¿Se puede reiniciar ahora para instalar? (no en medio de un directo).
    pub(crate) fn upd_can_apply(&self) -> Result<(), String> {
        if self.mode == Mode::Live {
            return Err("Estás en directo: sal del directo antes de reiniciar para actualizar.".into());
        }
        if let upd::InstallKind::Unsupported(why) = &self.upd.install {
            return Err(format!("Esta copia no se puede actualizar sola: {why}."));
        }
        Ok(())
    }

    pub(crate) fn upd_apply(&mut self) -> Result<(), String> {
        self.upd_can_apply()?;
        let UpStatus::Ready { staged, .. } = &self.upd.status else { return Err("Aún no hay una actualización descargada".into()) };
        let staged = staged.clone();
        self.save();
        let exe_name = std::env::current_exe().ok().and_then(|e| e.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_else(|| "stagedeck".into());
        upd::apply_and_restart(&staged, &self.upd.install, &data_dir(), std::process::id(), &exe_name)?;
        self.upd.status = UpStatus::Applying;
        // El instalador espera a que esta app termine: se cierra ya (guardando antes).
        self.close_ok = true;
        self.control = None;
        if self.headless {
            // Sin ventana no hay quien cierre: se sale un instante después de contestar a quien lo pidió.
            self.pending_exit = Some(Instant::now() + Duration::from_millis(500));
        } else {
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Ok(())
    }

    pub(crate) fn upd_tick(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.upd.rx.try_recv() {
            match m {
                Msg::Checked(Ok(Some(rel))) => {
                    if self.upd.notified.as_deref() != Some(rel.version.as_str()) {
                        self.upd.notified = Some(rel.version.clone());
                        self.notice = Some(format!("Hay una versión nueva de StageDeck: {} (tienes la {VERSION}). Botón «Actualizar» de la barra superior.", rel.version));
                    }
                    self.upd.status = UpStatus::Available(rel);
                }
                Msg::Checked(Ok(None)) => self.upd.status = UpStatus::UpToDate,
                Msg::Checked(Err(e)) => self.upd.status = UpStatus::Error(e),
                Msg::Progress(d, t) => {
                    if let UpStatus::Downloading { done, total, .. } = &mut self.upd.status {
                        *done = d;
                        *total = t;
                    }
                }
                Msg::Downloaded(Ok(staged)) => {
                    if let UpStatus::Downloading { rel, .. } = &self.upd.status {
                        self.upd.status = UpStatus::Ready { rel: rel.clone(), staged };
                    }
                }
                Msg::Downloaded(Err(e)) => self.upd.status = UpStatus::Error(e),
            }
        }
        // Búsqueda automática: poco después de arrancar y cada 6 horas, si hay token y no se está tocando.
        let due = match self.upd.last_check {
            None => self.upd.started.elapsed() > Duration::from_secs(15),
            Some(t) => t.elapsed() > CHECK_EVERY,
        };
        if due && self.upd.settings.auto_check && !self.upd.settings.token.is_empty() && !self.upd.busy() && self.mode != Mode::Live {
            if !matches!(self.upd.status, UpStatus::Available(_) | UpStatus::Ready { .. }) {
                self.upd_start_check(ctx);
            } else {
                self.upd.last_check = Some(Instant::now());
            }
        }
    }

    pub(crate) fn upd_chip(&self) -> Option<(String, Color32)> {
        match &self.upd.status {
            UpStatus::Available(r) => Some((format!("{} Actualizar a {}", crate::icons::ARROW_CIRCLE_UP, r.version), theme::CYAN)),
            UpStatus::Downloading { .. } => Some((format!("{} Descargando…", crate::icons::DOWNLOAD_SIMPLE), theme::CYAN)),
            UpStatus::Ready { rel, .. } => Some((format!("{} {} lista: reiniciar", crate::icons::ARROW_CIRCLE_UP, rel.version), theme::OK)),
            _ => None,
        }
    }

    pub(crate) fn update_window(&mut self, ctx: &egui::Context) {
        let mut open = self.upd.show;
        let mut check = false;
        let mut download = false;
        let mut apply = false;
        let mut save_cfg = false;
        egui::Window::new("Actualizaciones").open(&mut open).collapsible(false).default_width(560.0).show(ctx, |ui| {
            ui.label(RichText::new(format!("Versión instalada: {VERSION}")).strong());
            ui.add_space(4.0);
            match &self.upd.status {
                UpStatus::Idle => {
                    ui.label("Aún no se ha buscado ninguna actualización.");
                }
                UpStatus::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Buscando actualizaciones…");
                    });
                }
                UpStatus::UpToDate => {
                    ui.colored_label(theme::OK, &format!("{} Tienes la última versión.", crate::icons::CHECK));
                }
                UpStatus::Error(e) => {
                    ui.colored_label(theme::AMBER, e);
                }
                UpStatus::Applying => {
                    ui.label("Instalando… la app se reiniciará sola.");
                }
                UpStatus::Available(r) | UpStatus::Ready { rel: r, .. } | UpStatus::Downloading { rel: r, .. } => {
                    ui.colored_label(theme::CYAN, format!("Hay una versión nueva: {}{}", r.version, if r.prerelease { " (de prueba)" } else { "" }));
                    if !r.notes.trim().is_empty() {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            ui.label(RichText::new(&r.notes).small());
                        });
                    }
                }
            }
            ui.add_space(6.0);
            match &self.upd.status {
                UpStatus::Available(_) => {
                    if let upd::InstallKind::Unsupported(why) = &self.upd.install {
                        ui.label(RichText::new(format!("Esta copia no se puede actualizar sola ({why}). Descarga la versión nueva a mano.")).weak());
                    }
                    if ui.button(RichText::new(format!("{} Descargar y preparar", crate::icons::DOWNLOAD_SIMPLE)).strong()).clicked() {
                        download = true;
                    }
                }
                UpStatus::Downloading { done, total, .. } => {
                    let f = if *total > 0 { (*done as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
                    ui.add(egui::ProgressBar::new(f).text(format!("{:.1} / {:.1} MB", *done as f64 / 1e6, *total as f64 / 1e6)));
                }
                UpStatus::Ready { .. } => {
                    ui.label("Descargada y verificada. Al reiniciar se instala y StageDeck se abre sola (se guarda todo antes; la versión anterior queda en ~/StageDeck/version-anterior).");
                    let can = self.upd_can_apply();
                    if ui.add_enabled(can.is_ok(), egui::Button::new(RichText::new(format!("{} Reiniciar e instalar", crate::icons::ARROW_CLOCKWISE)).strong())).clicked() {
                        apply = true;
                    }
                    if let Err(e) = can {
                        ui.label(RichText::new(e).color(theme::AMBER).small());
                    }
                }
                _ => {}
            }
            ui.add_space(4.0);
            if ui.add_enabled(!self.upd.busy(), egui::Button::new("Buscar ahora")).clicked() {
                check = true;
            }
            ui.separator();
            ui.collapsing("Ajustes de actualización", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Repositorio");
                    if ui.add(egui::TextEdit::singleline(&mut self.upd.settings.repo).desired_width(260.0)).changed() {
                        save_cfg = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Token de GitHub (solo lectura)");
                    let r = ui.add(egui::TextEdit::singleline(&mut self.upd.token_edit).password(true).desired_width(260.0));
                    if r.lost_focus() && self.upd.token_edit != self.upd.settings.token {
                        self.upd.settings.token = self.upd.token_edit.trim().to_string();
                        save_cfg = true;
                    }
                });
                ui.label(RichText::new("El repositorio es privado: la app necesita un token con permiso de lectura («Contents: Read-only») sobre él. Se guarda solo en este ordenador, en ~/StageDeck/actualizaciones.json.").weak().small());
                save_cfg |= ui.checkbox(&mut self.upd.settings.auto_check, "Avisarme cuando haya una versión nueva").changed();
                save_cfg |= ui.checkbox(&mut self.upd.settings.include_prereleases, "Incluir versiones de prueba").changed();
            });
        });
        self.upd.show = open;
        if save_cfg {
            self.upd.settings.save(&self.upd.file);
        }
        if check {
            self.upd_start_check(ctx);
        }
        if download {
            if let Err(e) = self.upd_start_download(ctx) {
                self.upd.status = UpStatus::Error(e);
            }
        }
        if apply {
            if let Err(e) = self.upd_apply() {
                self.upd.status = UpStatus::Error(e);
            }
        }
    }
}
