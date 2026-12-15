//! Piezas de la mesa dibujadas a mano, al estilo de X AIR Edit: fader con escala en dB, medidor de LED,
//! mando giratorio y la «scribble strip» de color con el nombre de la tira.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind};
use stagedeck_xair::params as xp;

pub const STRIP_BG: Color32 = Color32::from_rgb(0x1c, 0x20, 0x26);
pub const STRIP_SEL: Color32 = Color32::from_rgb(0x26, 0x2d, 0x37);
pub const GROOVE: Color32 = Color32::from_rgb(0x08, 0x0a, 0x0d);
pub const SCALE: Color32 = Color32::from_rgb(0x6d, 0x76, 0x83);
pub const MUTE_ON: Color32 = Color32::from_rgb(0xe0, 0x3a, 0x3a);
pub const LED_GREEN: Color32 = Color32::from_rgb(0x3f, 0xd0, 0x6b);
pub const LED_YELLOW: Color32 = Color32::from_rgb(0xf0, 0xc8, 0x3c);
pub const LED_RED: Color32 = Color32::from_rgb(0xff, 0x45, 0x45);

/// ¿Se ha hecho Option+clic (Mac) / Alt+clic (Windows) sobre este control? Vuelve a su valor por defecto.
pub fn alt_click(ui: &egui::Ui, resp: &Response) -> bool {
    resp.clicked() && ui.input(|i| i.modifiers.alt)
}

/// Texto de ayuda común para el reseteo.
#[cfg(target_os = "macos")]
pub const RESET_HINT: &str = "Option+clic";
#[cfg(not(target_os = "macos"))]
pub const RESET_HINT: &str = "Alt+clic";

/// Marcas de la escala del fader, como en la mesa.
const MARKS: [(f32, &str); 9] = [(10.0, "10"), (5.0, "5"), (0.0, "0"), (-5.0, "5"), (-10.0, "10"), (-20.0, "20"), (-30.0, "30"), (-50.0, "50"), (-90.0, "∞")];

/// Fader vertical con escala, ranura y tapa. `value` es el valor 0..1 de la mesa.
/// Arrastra para moverlo (con Mayúsculas, fino), rueda del ratón para pasos de 0,5 dB y doble clic para 0 dB.
pub fn fader(ui: &mut egui::Ui, value: &mut f32, size: egui::Vec2, accent: Color32) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let track_top = rect.top() + 10.0;
    let track_bot = rect.bottom() - 10.0;
    let h = track_bot - track_top;
    let y_of = |v: f32| track_bot - v.clamp(0.0, 1.0) * h;
    let old = *value;
    if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let dy = resp.drag_delta().y;
        *value = (*value - dy / h * if fine { 0.2 } else { 1.0 }).clamp(0.0, 1.0);
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.5 {
            let db = xp::fader_to_db(*value) + scroll.signum() * 0.5;
            *value = xp::db_to_fader(db.clamp(-90.0, 10.0));
        }
    }
    if resp.double_clicked() || alt_click(ui, &resp) {
        *value = 0.75;
    }
    if (*value - old).abs() > f32::EPSILON {
        resp.mark_changed();
    }

    let p = ui.painter_at(rect.expand(2.0));
    let cx = rect.center().x + 6.0;
    // Escala a la izquierda
    for (db, txt) in MARKS {
        let y = y_of(xp::db_to_fader(db));
        let col = if db == 0.0 { Color32::from_gray(200) } else { SCALE };
        p.line_segment([Pos2::new(cx - 13.0, y), Pos2::new(cx - 8.0, y)], Stroke::new(1.0, col));
        p.text(Pos2::new(cx - 15.0, y), Align2::RIGHT_CENTER, txt, FontId::monospace(8.5), col);
    }
    // Ranura
    let groove = Rect::from_min_max(Pos2::new(cx - 2.0, track_top), Pos2::new(cx + 2.0, track_bot));
    p.rect_filled(groove, CornerRadius::same(2), GROOVE);
    // Tramo «encendido» por debajo de la tapa
    let y = y_of(*value);
    p.rect_filled(Rect::from_min_max(Pos2::new(cx - 2.0, y), Pos2::new(cx + 2.0, track_bot)), CornerRadius::same(2), accent.gamma_multiply(0.55));
    // Tapa
    let cap = Rect::from_center_size(Pos2::new(cx, y), egui::vec2(22.0, 30.0));
    let hot = resp.hovered() || resp.dragged();
    p.rect(cap, CornerRadius::same(3), if hot { Color32::from_gray(92) } else { Color32::from_gray(70) }, Stroke::new(1.0, Color32::from_gray(25)), StrokeKind::Inside);
    for k in [-8.0, -4.0, 4.0, 8.0] {
        p.line_segment([Pos2::new(cap.left() + 4.0, y + k), Pos2::new(cap.right() - 4.0, y + k)], Stroke::new(1.0, Color32::from_gray(48)));
    }
    p.line_segment([Pos2::new(cap.left() + 2.0, y), Pos2::new(cap.right() - 2.0, y)], Stroke::new(2.0, Color32::WHITE));
    resp.on_hover_text(format!("Arrastra (Mayús = fino) · rueda = ±0,5 dB · doble clic o {RESET_HINT} = 0 dB"))
}

/// Medidor de LED vertical (de −60 a 0 dBFS) con indicador de pico.
pub fn meter(ui: &mut egui::Ui, db: Option<f32>, size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    paint_meter(ui.painter(), rect, db);
}

pub fn paint_meter(p: &egui::Painter, rect: Rect, db: Option<f32>) {
    p.rect_filled(rect, CornerRadius::same(2), GROOVE);
    let segs = 30usize;
    let gap = 1.0;
    let inner = rect.shrink(1.0);
    let sh = (inner.height() - gap * (segs as f32 - 1.0)) / segs as f32;
    let level = db.map(|d| ((d + 60.0) / 60.0).clamp(0.0, 1.0)).unwrap_or(0.0);
    let lit = (level * segs as f32).round() as usize;
    for k in 0..segs {
        let frac = (k as f32 + 0.5) / segs as f32;
        let seg_db = frac * 60.0 - 60.0;
        let base = if seg_db > -3.0 {
            LED_RED
        } else if seg_db > -12.0 {
            LED_YELLOW
        } else {
            LED_GREEN
        };
        let y1 = inner.bottom() - k as f32 * (sh + gap);
        let r = Rect::from_min_max(Pos2::new(inner.left(), y1 - sh), Pos2::new(inner.right(), y1));
        p.rect_filled(r, CornerRadius::ZERO, if k < lit { base } else { base.gamma_multiply(0.12) });
    }
}

/// Mando giratorio. `value` 0..1; `bipolar` dibuja el arco desde el centro (panorama).
/// Arrastra arriba o abajo para girarlo; doble clic vuelve a `default`.
pub fn knob(ui: &mut egui::Ui, value: &mut f32, diameter: f32, bipolar: bool, default: f32, accent: Color32) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(diameter, diameter), Sense::click_and_drag());
    let old = *value;
    if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let d = resp.drag_delta();
        *value = (*value + (d.x - d.y) / 150.0 * if fine { 0.2 } else { 1.0 }).clamp(0.0, 1.0);
    }
    if resp.double_clicked() || alt_click(ui, &resp) {
        *value = default;
    }
    if (*value - old).abs() > f32::EPSILON {
        resp.mark_changed();
    }
    let p = ui.painter();
    let c = rect.center();
    let r = diameter / 2.0 - 3.0;
    // De −135° a +135° (0° arriba)
    let ang = |v: f32| (-135.0 + 270.0 * v).to_radians();
    let pt = |a: f32, rr: f32| Pos2::new(c.x + rr * a.sin(), c.y - rr * a.cos());
    let arc = |from: f32, to: f32, col: Color32, w: f32| {
        let n = 24;
        let pts: Vec<Pos2> = (0..=n).map(|k| pt(ang(from + (to - from) * k as f32 / n as f32), r)).collect();
        p.add(egui::Shape::line(pts, Stroke::new(w, col)));
    };
    arc(0.0, 1.0, GROOVE, 3.0);
    let (a, b) = if bipolar { (0.5f32.min(*value), 0.5f32.max(*value)) } else { (0.0, *value) };
    if b - a > 0.002 {
        arc(a, b, accent, 3.0);
    }
    p.circle_filled(c, r - 4.0, if resp.hovered() || resp.dragged() { Color32::from_gray(70) } else { Color32::from_gray(55) });
    p.line_segment([c, pt(ang(*value), r - 4.0)], Stroke::new(2.0, Color32::WHITE));
    resp
}

/// «Scribble strip»: rectángulo del color de la tira con el nombre (como la pantalla de la mesa).
pub fn scribble(ui: &mut egui::Ui, width: f32, name: &str, label: &str, color: Color32, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 34.0), Sense::click());
    let p = ui.painter();
    let dark = color == Color32::from_gray(90);
    let fill = if dark { Color32::from_gray(45) } else { color };
    let text = if (fill.r() as u32 + fill.g() as u32 + fill.b() as u32) > 420 { Color32::from_gray(15) } else { Color32::WHITE };
    p.rect(rect, CornerRadius::same(3), fill, if selected { Stroke::new(2.0, Color32::WHITE) } else { Stroke::NONE }, StrokeKind::Inside);
    let clip = ui.painter_at(rect.shrink(2.0));
    let shown = if name.is_empty() { label } else { name };
    clip.text(Pos2::new(rect.center().x, rect.top() + 12.0), Align2::CENTER_CENTER, shown, FontId::proportional(12.0), text);
    clip.text(Pos2::new(rect.center().x, rect.bottom() - 8.0), Align2::CENTER_CENTER, label, FontId::proportional(8.5), text.gamma_multiply(0.75));
    resp
}

/// Botón cuadrado de mesa (MUTE, etc.): encendido = color lleno.
pub fn mix_button(ui: &mut egui::Ui, text: &str, on: bool, on_color: Color32, width: f32) -> Response {
    let (fill, fg) = if on { (on_color, Color32::WHITE) } else { (Color32::from_gray(48), Color32::from_gray(185)) };
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(10.5).strong().color(fg))
            .fill(fill)
            .stroke(Stroke::new(1.0, Color32::from_gray(25)))
            .corner_radius(CornerRadius::same(3))
            .min_size(egui::vec2(width, 22.0)),
    )
}

/// Texto de dB de un fader (−∞ abajo del todo).
pub fn db_text(v: f32) -> String {
    let db = xp::fader_to_db(v);
    if db <= -89.5 {
        "-∞".into()
    } else {
        format!("{db:+.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pulsa y suelta el ratón en el centro del control (con o sin Alt) y devuelve el valor final.
    fn click_on(start: f32, alt: bool, draw: impl Fn(&mut egui::Ui, &mut f32) -> Response) -> f32 {
        let ctx = egui::Context::default();
        let mut v = start;
        let mut center = egui::Pos2::ZERO;
        let mods = egui::Modifiers { alt, ..Default::default() };
        let screen = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 600.0)));
        let frames: Vec<Vec<egui::Event>> = vec![
            vec![egui::Event::ModifiersChanged(mods)],
            vec![egui::Event::PointerMoved(Pos2::ZERO)], // se rellena con el centro
            vec![egui::Event::PointerButton { pos: Pos2::ZERO, button: egui::PointerButton::Primary, pressed: true, modifiers: mods }],
            vec![egui::Event::PointerButton { pos: Pos2::ZERO, button: egui::PointerButton::Primary, pressed: false, modifiers: mods }],
            vec![],
        ];
        for (k, evs) in frames.into_iter().enumerate() {
            let evs: Vec<egui::Event> = evs
                .into_iter()
                .map(|e| match e {
                    egui::Event::PointerMoved(_) => egui::Event::PointerMoved(center),
                    egui::Event::PointerButton { button, pressed, modifiers, .. } => egui::Event::PointerButton { pos: center, button, pressed, modifiers },
                    o => o,
                })
                .collect();
            let input = egui::RawInput { screen_rect: screen, time: Some(k as f64 * 0.05), events: evs, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let r = draw(ui, &mut v);
                    center = r.rect.center();
                });
            });
            out.textures_delta.clear();
        }
        v
    }

    #[test]
    fn option_o_alt_clic_resetea_fader_y_mando() {
        // Fader: vuelve a 0 dB (0,75) desde donde esté; el clic normal no lo cambia.
        let fader_at_center = |ui: &mut egui::Ui, v: &mut f32| fader(ui, v, egui::vec2(60.0, 300.0), Color32::WHITE);
        assert_eq!(click_on(0.2, true, fader_at_center), 0.75);
        assert_eq!(click_on(0.2, false, fader_at_center), 0.2);
        // Panorama: vuelve al centro.
        let pan = |ui: &mut egui::Ui, v: &mut f32| knob(ui, v, 34.0, true, 0.5, Color32::WHITE);
        assert_eq!(click_on(0.9, true, pan), 0.5);
        assert_eq!(click_on(0.9, false, pan), 0.9);
    }

    #[test]
    fn texto_de_db() {
        assert_eq!(db_text(0.0), "-∞");
        assert_eq!(db_text(0.75), "+0.0");
        assert_eq!(db_text(1.0), "+10.0");
    }
}
