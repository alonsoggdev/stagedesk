//! Tema visual de StageDeck: los valores del tablero «Sistema de diseño» (consola de escenario oscura:
//! ámbar para lo que suena, cian para el clic y la mesa, rojo solo para directo y silencio).

use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const BG: Color32 = Color32::from_rgb(0x0e, 0x11, 0x16);
pub const PANEL: Color32 = Color32::from_rgb(0x15, 0x1a, 0x21);
pub const ELEVATED: Color32 = Color32::from_rgb(0x1b, 0x21, 0x2a);
pub const LINE: Color32 = Color32::from_rgb(0x27, 0x30, 0x3b);
pub const TEXT: Color32 = Color32::from_rgb(0xe7, 0xea, 0xef);
pub const MUTED: Color32 = Color32::from_rgb(0x88, 0x93, 0xa2);
pub const AMBER: Color32 = Color32::from_rgb(0xff, 0xa6, 0x2b);
pub const CYAN: Color32 = Color32::from_rgb(0x4c, 0xc9, 0xf0);
pub const OK: Color32 = Color32::from_rgb(0x4f, 0xd1, 0x8b);
pub const DANGER: Color32 = Color32::from_rgb(0xff, 0x4d, 0x5e);
pub const VIOLET: Color32 = Color32::from_rgb(0xb3, 0x92, 0xf0);
/// Texto sobre fondo ámbar / cian.
pub const ON_AMBER: Color32 = Color32::from_rgb(0x1a, 0x11, 0x00);
pub const ON_CYAN: Color32 = Color32::from_rgb(0x06, 0x22, 0x2b);

/// Esquinas: campo 8, tarjeta 10, panel 12.
pub const R_FIELD: u8 = 8;
pub const R_PANEL: u8 = 12;

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.global_style_mut(|s| {
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = BG;
        v.faint_bg_color = Color32::from_rgb(0x12, 0x16, 0x1c);
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(R_PANEL);
        v.menu_corner_radius = CornerRadius::same(R_FIELD);
        v.selection.bg_fill = Color32::from_rgb(0x5a, 0x3d, 0x10);
        v.selection.stroke = Stroke::new(1.0, AMBER);
        v.hyperlink_color = CYAN;
        v.warn_fg_color = AMBER;
        v.error_fg_color = DANGER;

        let r = CornerRadius::same(R_FIELD);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = PANEL;
        w.noninteractive.weak_bg_fill = PANEL;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = r;
        w.inactive.bg_fill = ELEVATED;
        w.inactive.weak_bg_fill = ELEVATED;
        w.inactive.bg_stroke = Stroke::new(1.0, LINE);
        w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        w.inactive.corner_radius = r;
        w.hovered.bg_fill = Color32::from_rgb(0x24, 0x2c, 0x37);
        w.hovered.weak_bg_fill = Color32::from_rgb(0x24, 0x2c, 0x37);
        w.hovered.bg_stroke = Stroke::new(1.0, MUTED);
        w.hovered.fg_stroke = Stroke::new(1.5, TEXT);
        w.hovered.corner_radius = r;
        w.active.bg_fill = Color32::from_rgb(0x2c, 0x36, 0x43);
        w.active.weak_bg_fill = Color32::from_rgb(0x2c, 0x36, 0x43);
        w.active.bg_stroke = Stroke::new(1.0, AMBER);
        w.active.fg_stroke = Stroke::new(2.0, TEXT);
        w.active.corner_radius = r;
        w.open.bg_fill = ELEVATED;
        w.open.weak_bg_fill = ELEVATED;
        w.open.corner_radius = r;

        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.window_margin = egui::Margin::same(14);
    });
}

/// Pestaña de un selector segmentado (Editar | Mesa | Directo, vistas de la mesa…): `true` si se pulsa.
pub fn segment(ui: &mut egui::Ui, active: bool, text: &str, accent: Color32, on_accent: Color32, tip: &str) -> bool {
    let (fill, color) = if active { (accent, on_accent) } else { (Color32::TRANSPARENT, MUTED) };
    let b = egui::Button::new(egui::RichText::new(text).strong().color(color))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_FIELD));
    let r = ui.add(b);
    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
    r.clicked()
}

/// Caja que agrupa un selector segmentado, como en el diseño.
pub fn segmented<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(BG)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(add).inner
        })
        .inner
}
