//! Ventana «Claude (MCP)»: estado del servidor de control, permisos y cómo conectar Claude.

use super::*;

fn mcp_binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = if cfg!(windows) { "stagedeck-mcp.exe" } else { "stagedeck-mcp" };
    dir.join(name)
}

impl App {
    pub(crate) fn mcp_chip(&self) -> (String, Color32) {
        match &self.control {
            Some(_) if self.lib.mcp.enabled => ("Claude ●".into(), Color32::from_rgb(110, 190, 120)),
            Some(_) => ("Claude: desactivado".into(), Color32::from_gray(140)),
            None => ("Claude: no disponible".into(), Color32::from_gray(140)),
        }
    }

    pub(crate) fn mcp_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_mcp;
        let mut changed = false;
        egui::Window::new("Claude (MCP)").open(&mut open).collapsible(false).default_width(640.0).show(ctx, |ui| {
            ui.label("Permite que Claude (Claude Desktop o Claude Code) maneje StageDeck: canciones, tempo, clips, setlists, directo, MIDI y la mesa XR18.");
            ui.add_space(4.0);
            changed |= ui.checkbox(&mut self.lib.mcp.enabled, "Permitir el control desde Claude").changed();
            if let Some(c) = &self.control {
                c.set_enabled(self.lib.mcp.enabled);
                let (port, calls, recent) = c.info.lock().map(|i| (c.port().max(i.port), i.calls, i.recent.clone())).unwrap_or_default();
                ui.label(
                    RichText::new(format!("Escucha solo en este ordenador (127.0.0.1:{port}) con un token secreto distinto en cada arranque · {calls} órdenes recibidas"))
                        .weak()
                        .small(),
                );
                if !recent.is_empty() {
                    ui.label(RichText::new(recent.iter().rev().take(6).cloned().collect::<Vec<_>>().join("   ")).monospace().small());
                }
            } else {
                ui.colored_label(Color32::from_rgb(235, 140, 90), "No se pudo abrir el servidor de control.");
            }
            ui.separator();
            ui.label(RichText::new("Qué puede hacer Claude con la mesa").strong());
            changed |= ui.checkbox(&mut self.lib.mcp.allow_mixer_writes, "Cambiar parámetros de la mesa (faders, mutes, EQ, escenas…)").changed();
            changed |= ui
                .checkbox(&mut self.lib.mcp.allow_phantom, "Permitir conectar o quitar la alimentación fantasma +48 V")
                .on_hover_text("Puede dañar micros de cinta o algunos dinámicos. Déjalo desmarcado salvo que sepas lo que haces.")
                .changed();
            ui.label(RichText::new("Con el candado 🔒 puesto, Claude no puede cambiar canciones ni setlists (sí controlar el directo y la mesa).").weak().small());
            ui.separator();

            let bin = mcp_binary();
            ui.label(RichText::new("Conectar Claude").strong());
            if !bin.exists() {
                ui.colored_label(Color32::from_rgb(235, 140, 90), format!("No encuentro {} junto a la app.", bin.display()));
            }
            let path = bin.display().to_string();
            let desktop = serde_json::to_string_pretty(&json!({"mcpServers": {"stagedeck": {"command": path}}})).unwrap_or_default();
            let code = format!("claude mcp add stagedeck -- \"{path}\"");
            ui.label("Claude Code (terminal):");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut code.clone()).desired_width(480.0).font(egui::TextStyle::Monospace));
                if ui.button("Copiar").clicked() {
                    ui.ctx().copy_text(code.clone());
                }
            });
            ui.label("Claude Desktop (añade esto a claude_desktop_config.json y reinicia Claude):");
            ui.add(egui::TextEdit::multiline(&mut desktop.clone()).desired_rows(5).desired_width(560.0).font(egui::TextStyle::Monospace));
            if ui.button("Copiar configuración").clicked() {
                ui.ctx().copy_text(desktop.clone());
            }
            ui.label(RichText::new("StageDeck debe estar abierta para que Claude pueda manejarla.").weak().small());
        });
        self.show_mcp = open;
        if changed {
            self.touch();
        }
    }
}
