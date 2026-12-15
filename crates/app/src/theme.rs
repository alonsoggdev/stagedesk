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

/// Fuente de títulos (Space Grotesk Bold).
pub fn display(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("display".into()))
}

/// Texto de título con la fuente de títulos.
pub fn display_text(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text.into()).font(display(size))
}

/// Carga las tres fuentes del diseño: Inter (texto), Space Grotesk (títulos) y JetBrains Mono (cifras).
fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    use std::sync::Arc;
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add("inter", include_bytes!("../assets/fonts/Inter-Regular.otf"));
    add("space-grotesk", include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf"));
    add("jetbrains-mono", include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"));
    add("phosphor", include_bytes!("../assets/fonts/Phosphor.ttf"));
    // Las tipografías nuevas van primero; las de egui quedan detrás para los símbolos y emojis.
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".into());
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "jetbrains-mono".into());
    let mut display = vec!["space-grotesk".to_owned()];
    display.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default().into_iter().filter(|n| n != "space-grotesk"));
    fonts.families.insert(FontFamily::Name("display".into()), display);
    // Los iconos (Phosphor) van como respaldo de todas las familias: están en la zona privada de Unicode.
    for fam in [FontFamily::Proportional, FontFamily::Monospace, FontFamily::Name("display".into())] {
        let list = fonts.families.entry(fam).or_default();
        // Primero: solo tiene iconos (zona privada de Unicode), así no pisa ninguna letra.
        list.insert(0, "phosphor".into());
    }
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.global_style_mut(|s| {
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.interact_cursor = Some(egui::CursorIcon::PointingHand);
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
        .corner_radius(CornerRadius::same(R_FIELD))
        .min_size(egui::vec2(0.0, 30.0));
    let r = ui.add(b);
    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
    r.clicked()
}

/// Pestaña de dos líneas: nombre grande y, debajo y en pequeño, la etiqueta fija (p. ej. «Bus 1»).
#[allow(dead_code)]
pub fn segment2(ui: &mut egui::Ui, active: bool, name: &str, label: &str, accent: Color32, on_accent: Color32, tip: &str) -> bool {
    let (fill, color, small) = if active { (accent, on_accent, on_accent) } else { (Color32::TRANSPARENT, TEXT, MUTED) };
    let mut job = egui::text::LayoutJob::default();
    job.halign = egui::Align::Center;
    job.append(name, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(13.0), color, ..Default::default() });
    job.append(&format!("\n{label}"), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(9.5), color: small, ..Default::default() });
    let b = egui::Button::new(job)
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_FIELD))
        .min_size(egui::vec2(0.0, 30.0));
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
            ui.spacing_mut().button_padding = egui::vec2(14.0, 6.0);
            ui.horizontal(add).inner
        })
        .inner
}

// ---------------------------------------------------------------------------------------------
// Piezas pequeñas del diseño (botones, chips, tarjetas, filas, interruptores…)
// ---------------------------------------------------------------------------------------------

use eframe::egui::{FontId, Rect, Response, RichText, Sense};

/// Encabezado de sección: MAYÚSCULAS pequeñas y atenuadas.
pub fn caps(ui: &mut egui::Ui, text: &str) -> Response {
    ui.label(RichText::new(text.to_uppercase()).size(11.0).strong().color(MUTED))
}

/// Título grande de pantalla (28 px, negrita).
pub fn title(ui: &mut egui::Ui, text: &str) -> Response {
    ui.label(display_text(text, 28.0).color(TEXT))
}

/// Texto de datos (tiempos, cifras): monoespaciado y atenuado.
pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).monospace().size(13.0).color(MUTED)
}

/// Tarjeta del diseño: panel con borde y esquinas de 12.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(R_PANEL))
        .inner_margin(egui::Margin::symmetric(16, 14))
        .show(ui, add)
        .inner
}

fn button_with(ui: &mut egui::Ui, text: RichText, fill: Color32, stroke: Stroke) -> Response {
    ui.add(egui::Button::new(text).fill(fill).stroke(stroke).corner_radius(CornerRadius::same(R_FIELD)))
}

/// Botón principal: ámbar.
pub fn primary(ui: &mut egui::Ui, text: &str) -> Response {
    button_with(ui, RichText::new(text).strong().color(ON_AMBER), AMBER, Stroke::NONE)
}

/// Botón secundario: elevado con borde.
pub fn secondary(ui: &mut egui::Ui, text: &str) -> Response {
    button_with(ui, RichText::new(text).color(TEXT), ELEVATED, Stroke::new(1.0, LINE))
}

/// Botón discreto: solo borde, texto atenuado.
pub fn ghost(ui: &mut egui::Ui, text: &str) -> Response {
    button_with(ui, RichText::new(text).color(MUTED), Color32::TRANSPARENT, Stroke::new(1.0, LINE))
}

/// Botón de peligro: borde rojo.
pub fn danger(ui: &mut egui::Ui, text: &str) -> Response {
    button_with(ui, RichText::new(text).color(DANGER), Color32::TRANSPARENT, Stroke::new(1.0, DANGER.gamma_multiply(0.4)))
}

/// Botón sólido rojo (Directo).
pub fn live_button(ui: &mut egui::Ui, text: &str) -> Response {
    button_with(ui, RichText::new(text).strong().color(Color32::WHITE), DANGER, Stroke::NONE)
}

/// Botón cuadrado de icono (para barras de herramientas); con `on` queda resaltado en `accent`.
pub fn icon_button(ui: &mut egui::Ui, glyph: &str, on: bool, accent: Color32, tip: &str) -> Response {
    let (fill, fg, stroke) = if on {
        (accent.gamma_multiply(0.18), accent, Stroke::new(1.0, accent))
    } else {
        (Color32::TRANSPARENT, MUTED, Stroke::new(1.0, LINE))
    };
    let b = egui::Button::new(RichText::new(glyph).size(15.0).color(fg))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(R_FIELD))
        .min_size(egui::vec2(34.0, 34.0));
    ui.add(b).on_hover_text(tip)
}

/// Chip redondeado (estado): borde y texto del mismo color.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> Response {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(egui::Margin::symmetric(10, 2))
        .show(ui, |ui| ui.label(RichText::new(text).size(11.0).color(color)))
        .response
}

/// Punto de estado + texto (barra superior).
pub fn status_dot(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, color);
        let clean = text.replace('●', "");
        ui.label(RichText::new(clean.trim()).size(12.0).color(MUTED));
    });
}

/// Interruptor de 34×18, como el del diseño.
pub fn switch(ui: &mut egui::Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(34.0, 18.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let bg = if *on { CYAN } else { LINE };
    ui.painter().rect_filled(rect, CornerRadius::same(9), bg);
    let x = egui::lerp(rect.left() + 9.0..=rect.right() - 9.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 7.0, Color32::WHITE);
    resp
}

/// Fila de lista con barra ámbar a la izquierda cuando está seleccionada (canciones, setlists…).
pub fn list_row(ui: &mut egui::Ui, selected: bool, title: &str, meta: &str) -> Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 54.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect(rect, CornerRadius::same(10), ELEVATED, Stroke::new(1.0, AMBER.gamma_multiply(0.4)), egui::StrokeKind::Inside);
        let bar = Rect::from_min_max(rect.left_top() + egui::vec2(0.0, 8.0), egui::pos2(rect.left() + 3.0, rect.bottom() - 8.0));
        p.rect_filled(bar, CornerRadius::same(2), AMBER);
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(10), ELEVATED.gamma_multiply(0.6));
    }
    let galley = |text: &str, font: FontId, color: Color32| p.layout_no_wrap(text.to_string(), font, color);
    let g1 = galley(title, display(16.0), TEXT);
    let g2 = galley(meta, FontId::monospace(12.0), MUTED);
    let x = rect.left() + 14.0;
    let clip = ui.painter_at(Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(rect.right() - 6.0, rect.bottom())));
    clip.galley(egui::pos2(x, rect.top() + 9.0), g1, TEXT);
    clip.galley(egui::pos2(x, rect.top() + 29.0), g2, MUTED);
    resp
}

/// Pestaña con subrayado ámbar (Pistas / Arreglo).
pub fn tab_underline(ui: &mut egui::Ui, active: bool, text: &str) -> bool {
    let color = if active { TEXT } else { MUTED };
    let r = ui.add(egui::Label::new(RichText::new(text).strong().color(color)).sense(Sense::click()));
    if active {
        let y = r.rect.bottom() + 4.0;
        ui.painter().line_segment([egui::pos2(r.rect.left(), y), egui::pos2(r.rect.right(), y)], Stroke::new(2.0, AMBER));
    }
    r.clicked()
}

/// Pastilla de pestañas de dos botones (Canciones | Setlists).
pub fn pill_tabs<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, items: &[(T, &str)]) {
    ui.columns(items.len(), |cols| {
        for (col, (v, text)) in cols.iter_mut().zip(items) {
            let active = *value == *v;
            let (fill, fg, stroke) = if active { (ELEVATED, TEXT, Stroke::new(1.0, LINE)) } else { (Color32::TRANSPARENT, MUTED, Stroke::NONE) };
            let b = egui::Button::new(RichText::new(*text).strong().color(fg))
                .fill(fill)
                .stroke(stroke)
                .corner_radius(CornerRadius::same(R_FIELD))
                .min_size(egui::vec2(col.available_width(), 30.0));
            if col.add(b).clicked() {
                *value = *v;
            }
        }
    });
}

/// Casilla de silenciar: cuadrado de 22 px; rojo con un altavoz tachado cuando está silenciada.
pub fn mute_toggle(ui: &mut egui::Ui, muted: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
    if resp.clicked() {
        *muted = !*muted;
        resp.mark_changed();
    }
    let (fill, fg, stroke) = if *muted { (DANGER, Color32::WHITE, Stroke::NONE) } else { (ELEVATED, MUTED, Stroke::new(1.0, LINE)) };
    ui.painter().rect(rect, CornerRadius::same(6), fill, stroke, egui::StrokeKind::Inside);
    let glyph = if *muted { crate::icons::SPEAKER_SLASH } else { crate::icons::SPEAKER_HIGH };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), fg);
    resp.on_hover_text(if *muted { "Silenciada: pulsa para que suene" } else { "Pulsa para silenciar esta pista" })
}
