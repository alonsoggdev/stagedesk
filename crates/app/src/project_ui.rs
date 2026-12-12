//! Exportar e importar el proyecto completo (menú Archivo). El trabajo va en otro hilo: con muchos
//! audios puede tardar y la interfaz (y la reproducción) no deben pararse.

use super::*;
use stagedeck_project::bundle;
use std::sync::mpsc::Receiver;

pub(crate) enum BundleDone {
    Exported { dest: PathBuf, files: usize },
    Imported(PathBuf),
}

pub(crate) type BundleJob = Receiver<Result<BundleDone, String>>;

impl App {
    fn start_bundle(&mut self, ctx: &egui::Context, what: &str, job: impl FnOnce() -> anyhow::Result<BundleDone> + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(job().map_err(|e| format!("{e:#}")));
            ctx.request_repaint();
        });
        self.bundle_job = Some(rx);
        self.notice = Some(what.to_string());
    }

    pub(crate) fn export_project(&mut self, ctx: &egui::Context) {
        let Some(mut dest) = rfd::FileDialog::new()
            .add_filter("Proyecto StageDeck", &[bundle::EXTENSION])
            .set_file_name("mi-proyecto.stagedeck")
            .save_file()
        else {
            return;
        };
        dest.set_extension(bundle::EXTENSION);
        let (lib, base) = (self.lib.clone(), self.base_dir());
        self.start_bundle(ctx, "Exportando el proyecto… no cierres la app.", move || {
            let files = bundle::export(&lib, &base, &dest)?;
            Ok(BundleDone::Exported { dest, files })
        });
    }

    pub(crate) fn pick_import(&mut self, ctx: &egui::Context) {
        if let Some(p) = rfd::FileDialog::new().add_filter("Proyecto StageDeck", &[bundle::EXTENSION]).pick_file() {
            self.import_project(ctx, p);
        }
    }

    pub(crate) fn import_project(&mut self, ctx: &egui::Context, file: PathBuf) {
        if self.bundle_job.is_some() {
            return;
        }
        if self.live.is_some() {
            self.notice = Some("Sal del directo antes de importar un proyecto.".into());
            return;
        }
        let into = data_dir().join("Proyectos");
        self.start_bundle(ctx, "Importando el proyecto… no cierres la app.", move || {
            Ok(BundleDone::Imported(bundle::import(&file, &into)?))
        });
    }

    pub(crate) fn poll_bundle(&mut self) {
        let Some(rx) = &self.bundle_job else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.bundle_job = None;
        match result {
            Ok(BundleDone::Exported { dest, files }) => {
                self.notice = Some(format!("Proyecto exportado ({files} audios) en {}", dest.display()));
            }
            Ok(BundleDone::Imported(json)) => {
                if self.live.is_some() {
                    self.notice = Some(format!("Proyecto importado; ábrelo al salir del directo: {}", json.display()));
                    return;
                }
                self.open_library(json);
                if self.notice.is_none() {
                    self.notice = Some("Proyecto importado. Si tu tarjeta de sonido es otra, elígela en «Audio».".into());
                }
            }
            Err(e) => self.notice = Some(e),
        }
    }
}
