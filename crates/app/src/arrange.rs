//! Vista de arreglo: carriles con los clips de cada pista, regla con selección de rango,
//! y las operaciones de edición (dividir, duplicar, copiar, pegar, borrar, recortar, mover).

use crate::loader::{Wav, ENV_BINS};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use stagedeck_project::clips::{self, Clipboard};
use stagedeck_project::{ClipDef, Song};
use std::collections::BTreeSet;

const LANE_H: f32 = 120.0;
const RULER_H: f32 = 24.0;
const EDGE: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Snap {
    Free,
    Quarter,
    Half,
    Beat,
    Bar,
}

impl Snap {
    pub fn label(self) -> &'static str {
        match self {
            Snap::Free => "Libre",
            Snap::Quarter => "1/4 de tiempo",
            Snap::Half => "1/2 tiempo",
            Snap::Beat => "1 tiempo",
            Snap::Bar => "1 compás",
        }
    }

    fn apply(self, v: f64, bpb: f64) -> f64 {
        let step = match self {
            Snap::Free => return v,
            Snap::Quarter => 0.25,
            Snap::Half => 0.5,
            Snap::Beat => 1.0,
            Snap::Bar => bpb.max(1.0),
        };
        (v / step).round() * step
    }
}

#[derive(Clone, Copy, PartialEq)]
enum DragKind {
    Move,
    TrimLeft,
    TrimRight,
}

pub struct ArrState {
    pub sel: BTreeSet<(usize, usize)>,
    pub range: Option<(f64, f64)>,
    pub clipboard: Option<Clipboard>,
    pub snap: Snap,
    pub ppb: f32,
    drag: Option<(usize, usize, DragKind, ClipDef, f32)>,
    ruler_anchor: Option<f64>,
}

impl Default for ArrState {
    fn default() -> Self {
        Self {
            sel: BTreeSet::new(),
            range: None,
            clipboard: None,
            snap: Snap::Beat,
            ppb: 14.0,
            drag: None,
            ruler_anchor: None,
        }
    }
}

pub struct ArrCtx<'a> {
    pub waves: Vec<Option<&'a Wav>>,
    pub bpb: f64,
    pub pos_beat: f64,
}

#[derive(Default)]
pub struct ArrOut {
    pub seek_beat: Option<f64>,
    pub undo: bool,
    pub redo: bool,
}

fn track_color(i: usize) -> Color32 {
    let h = (i as f32 * 0.137 + 0.55).fract();
    let c = egui::ecolor::Hsva::new(h, 0.45, 0.62, 1.0);
    Color32::from(c)
}

fn full_len_beats(w: Option<&Wav>, bpm0: f64) -> f64 {
    w.map(|w| w.secs() * bpm0 / 60.0).unwrap_or(0.0)
}

pub fn arrangement(ui: &mut egui::Ui, s: &mut Song, st: &mut ArrState, cx: &ArrCtx) -> ArrOut {
    let mut out = ArrOut::default();
    let bpm0 = s.bpm;
    let full: Vec<f64> = cx.waves.iter().map(|w| full_len_beats(*w, bpm0)).collect();
    clips::materialize(s, &full);

    toolbar(ui, s, st, cx, &full, &mut out);
    ui.add_space(4.0);

    if s.tracks.is_empty() {
        ui.label(RichText::new("Añade pistas para poder editar su arreglo.").weak());
        return out;
    }

    // Tamaño del lienzo.
    let end_beat = s
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(|c| c.end()))
        .fold(64.0f64, f64::max)
        .min(100_000.0)
        + 16.0;
    let ppb = st.ppb;
    let width = (end_beat as f32 * ppb).max(ui.available_width() - 200.0).min(200_000.0);
    let height = RULER_H + LANE_H * s.tracks.len() as f32;

    ui.horizontal_top(|ui| {
        // Nombres de pista (fijos a la izquierda).
        ui.vertical(|ui| {
            ui.set_width(170.0);
            ui.add_space(RULER_H);
            for (i, t) in s.tracks.iter_mut().enumerate() {
                let (r, _) = ui.allocate_exact_size(Vec2::new(170.0, LANE_H), Sense::hover());
                let p = ui.painter_at(r);
                p.rect_filled(r.shrink2(Vec2::new(0.0, 1.0)), 2.0, Color32::from_gray(30));
                p.rect_filled(Rect::from_min_size(r.min, Vec2::new(4.0, r.height())), 0.0, track_color(i));
                p.text(
                    Pos2::new(r.left() + 10.0, r.center().y - 14.0),
                    egui::Align2::LEFT_CENTER,
                    &t.name,
                    egui::FontId::proportional(12.0),
                    if t.muted { Color32::from_gray(110) } else { Color32::from_gray(210) },
                );
                let _ = ();
                let vr = Rect::from_min_size(Pos2::new(r.left() + 10.0, r.center().y + 10.0), Vec2::new(r.width() - 20.0, 22.0));
                ui.put(vr, |ui: &mut egui::Ui| {
                    ui.spacing_mut().slider_width = vr.width() - 64.0;
                    ui.add(egui::Slider::new(&mut t.gain_db, -60.0..=12.0).suffix(" dB").show_value(true).clamping(egui::SliderClamping::Always))
                        .on_hover_text("Volumen de la pista en esta canción (doble clic: 0 dB)")
                });
                let _ = vr;
            }
        });
        egui::ScrollArea::horizontal().id_salt("arr_scroll").show(ui, |ui| {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
            canvas(ui, rect, resp, s, st, cx, &full, end_beat, &mut out);
        });
    });
    out
}

/// Botón de icono de la barra de herramientas; la descripción sale al pasar el ratón.
fn tool(ui: &mut egui::Ui, enabled: bool, glyph: &str, tip: &str) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| crate::theme::icon_button(ui, glyph, false, crate::theme::AMBER, tip)).inner
}

/// Grupo de herramientas: caja con borde, como en el diseño.
fn tool_group<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(crate::theme::PANEL)
        .stroke(Stroke::new(1.0, crate::theme::LINE))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.horizontal(add).inner
        })
        .inner
}

fn toolbar(ui: &mut egui::Ui, s: &mut Song, st: &mut ArrState, cx: &ArrCtx, full: &[f64], out: &mut ArrOut) {
    let keys_ok = !ui.ctx().egui_wants_keyboard_input();
    let (undo_k, redo_k, copy_k, cut_k, paste_k, del_k, dup_k, split_k) = if keys_ok {
        ui.input(|i| {
            let cmd = i.modifiers.command;
            (
                cmd && !i.modifiers.shift && i.key_pressed(egui::Key::Z),
                (cmd && i.key_pressed(egui::Key::Y)) || (cmd && i.modifiers.shift && i.key_pressed(egui::Key::Z)),
                cmd && i.key_pressed(egui::Key::C),
                cmd && i.key_pressed(egui::Key::X),
                cmd && i.key_pressed(egui::Key::V),
                i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                cmd && i.key_pressed(egui::Key::D),
                i.key_pressed(egui::Key::S) && !cmd,
            )
        })
    } else {
        (false, false, false, false, false, false, false, false)
    };

    let have_range = st.range.map(|(a, b)| (b - a).abs() > 1e-6).unwrap_or(false);
    ui.horizontal_wrapped(|ui| {
        let (mut split, mut dup, mut copy, mut cut, mut paste) = (false, false, false, false, false);
        let can_paste = st.clipboard.is_some();
        tool_group(ui, |ui| {
            split = tool(ui, true, crate::icons::SCISSORS, "Dividir en el cabezal (S). Si hay clips seleccionados, solo en sus pistas.").clicked();
        });
        tool_group(ui, |ui| {
            dup = tool(ui, have_range, crate::icons::STACK_PLUS, "Duplicar rango: inserta una copia justo después (Ctrl+D). Elige el rango arrastrando sobre la regla.").clicked();
            copy = tool(ui, have_range, crate::icons::COPY_SIMPLE, "Copiar el rango (Ctrl+C)").clicked();
            cut = tool(ui, have_range, crate::icons::ARROWS_IN_LINE_HORIZONTAL, "Cortar: copia el rango y lo borra cerrando el hueco (Ctrl+X)").clicked();
            paste = tool(ui, can_paste, crate::icons::CLIPBOARD_TEXT, "Pegar en el cabezal: inserta lo copiado y desplaza el resto (Ctrl+V)").clicked();
        });
        if split || split_k {
            let tracks: Vec<usize> = st.sel.iter().map(|(t, _)| *t).collect();
            let only = if tracks.is_empty() { None } else { Some(tracks.as_slice()) };
            clips::split_at(s, cx.pos_beat, only);
            st.sel.clear();
        }
        if dup || (dup_k && have_range) {
            let (a, b) = st.range.unwrap();
            let (a, b) = (a.min(b), a.max(b));
            clips::duplicate_range(s, a, b);
            st.range = Some((b, b + (b - a)));
            st.sel.clear();
        }
        if copy || (copy_k && have_range) {
            let (a, b) = st.range.unwrap();
            st.clipboard = Some(clips::copy_range(s, a, b));
        }
        if cut || (cut_k && have_range) {
            let (a, b) = st.range.unwrap();
            st.clipboard = Some(clips::copy_range(s, a, b));
            clips::delete_range(s, a, b, true);
            st.range = None;
            st.sel.clear();
        }
        if paste || (paste_k && can_paste) {
            if let Some(cb) = st.clipboard.clone() {
                let at = st.snap.apply(cx.pos_beat, cx.bpb);
                clips::insert_at(s, at, &cb);
                st.range = Some((at, at + cb.len));
                st.sel.clear();
            }
        }
        let any_sel = !st.sel.is_empty();
        let (mut del_range, mut empty_range, mut del_clips) = (false, false, false);
        tool_group(ui, |ui| {
            del_range = tool(ui, have_range, crate::icons::TRASH, "Borrar rango: lo borra y cierra el hueco").clicked();
            empty_range = tool(ui, have_range, crate::icons::ERASER, "Vaciar rango: lo borra dejando el hueco").clicked();
            del_clips = tool(ui, any_sel, crate::icons::X, "Borrar los clips seleccionados (Supr)").clicked();
        });
        if del_range || (del_k && have_range && st.sel.is_empty()) {
            let (a, b) = st.range.unwrap();
            clips::delete_range(s, a, b, true);
            st.range = None;
            st.sel.clear();
        }
        if empty_range {
            let (a, b) = st.range.unwrap();
            clips::delete_range(s, a, b, false);
        }
        if del_clips || (del_k && any_sel) {
            let mut by_track: Vec<Vec<usize>> = vec![vec![]; s.tracks.len()];
            for (t, c) in &st.sel {
                if *t < by_track.len() {
                    by_track[*t].push(*c);
                }
            }
            for (ti, idxs) in by_track.into_iter().enumerate() {
                let mut idxs = idxs;
                idxs.sort_unstable_by(|a, b| b.cmp(a));
                for ci in idxs {
                    if ci < s.tracks[ti].clips.len() {
                        s.tracks[ti].clips.remove(ci);
                    }
                }
            }
            st.sel.clear();
        }
        let (mut undo, mut redo) = (false, false);
        tool_group(ui, |ui| {
            undo = tool(ui, true, crate::icons::UNDO, "Deshacer (Ctrl+Z)").clicked();
            redo = tool(ui, true, crate::icons::REDO, "Rehacer (Ctrl+Y)").clicked();
        });
        if undo || undo_k {
            out.undo = true;
        }
        if redo || redo_k {
            out.redo = true;
        }
        tool_group(ui, |ui| {
            ui.label(RichText::new(crate::icons::MAGNET).size(16.0).color(crate::theme::CYAN)).on_hover_text("Imán: lo que arrastras se ajusta a la rejilla");
            egui::ComboBox::from_id_salt("snap").selected_text(st.snap.label()).width(110.0).show_ui(ui, |ui| {
                for sn in [Snap::Free, Snap::Quarter, Snap::Half, Snap::Beat, Snap::Bar] {
                    ui.selectable_value(&mut st.snap, sn, sn.label());
                }
            });
            if tool(ui, true, crate::icons::MINUS, "Alejar el zoom").clicked() {
                st.ppb = (st.ppb / 1.25).max(2.0);
            }
            if tool(ui, true, crate::icons::PLUS, "Acercar el zoom").clicked() {
                st.ppb = (st.ppb * 1.25).min(120.0);
            }
        });
        ui.label(RichText::new("Arrastra sobre la regla para elegir un rango").size(12.0).color(crate::theme::MUTED));
    });
    let _ = full;
}

#[allow(clippy::too_many_arguments)]
fn canvas(
    ui: &mut egui::Ui,
    rect: Rect,
    resp: egui::Response,
    s: &mut Song,
    st: &mut ArrState,
    cx: &ArrCtx,
    full: &[f64],
    end_beat: f64,
    out: &mut ArrOut,
) {
    let ppb = st.ppb;
    let painter = ui.painter_at(rect);
    let x_of = |beat: f64| rect.left() + beat as f32 * ppb;
    let beat_of = |x: f32| ((x - rect.left()) / ppb) as f64;
    let bpb = cx.bpb;

    painter.rect_filled(rect, 0.0, crate::theme::BG);

    // Carriles
    for i in 0..s.tracks.len() {
        let y = rect.top() + RULER_H + i as f32 * LANE_H;
        let lane = Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), LANE_H));
        painter.rect_filled(lane.shrink2(Vec2::new(0.0, 1.0)), 0.0, if i % 2 == 0 { Color32::from_gray(26) } else { Color32::from_gray(23) });
    }

    // Regla: compases y tiempos
    let ruler = Rect::from_min_size(rect.min, Vec2::new(rect.width(), RULER_H));
    painter.rect_filled(ruler, 0.0, Color32::from_gray(34));
    let bars = (end_beat / bpb) as usize + 1;
    let bar_px = ppb * bpb as f32;
    let label_step = [1usize, 2, 4, 8, 16, 32, 64, 128].into_iter().find(|n| bar_px * *n as f32 >= 44.0).unwrap_or(256);
    for b in 0..=bars {
        let beat = b as f64 * bpb;
        let x = x_of(beat);
        painter.line_segment(
            [Pos2::new(x, rect.top() + RULER_H * 0.45), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0, Color32::from_gray(52)),
        );
        if b % label_step == 0 {
            painter.text(Pos2::new(x + 3.0, rect.top() + 2.0), egui::Align2::LEFT_TOP, format!("{}", b + 1), egui::FontId::proportional(11.0), Color32::from_gray(170));
        }
        if ppb >= 12.0 {
            for k in 1..(bpb as usize) {
                let xb = x_of(beat + k as f64);
                painter.line_segment(
                    [Pos2::new(xb, rect.top() + RULER_H * 0.75), Pos2::new(xb, rect.top() + RULER_H)],
                    Stroke::new(1.0, Color32::from_gray(70)),
                );
            }
        }
    }

    // Secciones
    for sec in &s.sections {
        let x = x_of(sec.beat);
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, Color32::from_rgb(190, 140, 50)));
        painter.text(Pos2::new(x + 3.0, rect.top() + 11.0), egui::Align2::LEFT_TOP, &sec.name, egui::FontId::proportional(10.0), Color32::from_rgb(240, 200, 120));
    }

    // Clips
    let mut hit_clip = false;
    let mut new_drag: Option<(usize, usize, DragKind, ClipDef, f32)> = None;
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let press = ui.input(|i| i.pointer.press_origin());
    let hit_pos = if resp.drag_started() { press.or(pointer) } else { pointer };
    let shift = ui.input(|i| i.modifiers.shift || i.modifiers.command);
    for (ti, t) in s.tracks.iter().enumerate() {
        let y = rect.top() + RULER_H + ti as f32 * LANE_H;
        let col = track_color(ti);
        for (ci, c) in t.clips.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x_of(c.pos_beat), y + 3.0), Vec2::new((c.len_beats as f32 * ppb).max(2.0), LANE_H - 6.0));
            let selected = st.sel.contains(&(ti, ci));
            painter.rect_filled(r, 3.0, col.gamma_multiply(if t.muted { 0.35 } else { 0.8 }));
            // Onda
            if let Some(w) = cx.waves.get(ti).copied().flatten() {
                let secs = w.secs().max(1e-9);
                let mid = r.center().y;
                let half = r.height() * 0.45;
                let mut px = 0.0f32;
                let wmax = r.width().min(8192.0);
                while px < wmax {
                    let beat_in_clip = (px / ppb) as f64;
                    let src_secs = (c.src_beat + beat_in_clip) * 60.0 / s.bpm;
                    let idx = ((src_secs / secs) * ENV_BINS as f64) as usize;
                    if idx < ENV_BINS {
                        let h = w.env[idx].min(1.0).sqrt() * half;
                        painter.line_segment(
                            [Pos2::new(r.left() + px, mid - h), Pos2::new(r.left() + px, mid + h)],
                            Stroke::new(1.5, Color32::from_black_alpha(110)),
                        );
                    }
                    px += 2.0;
                }
            }
            painter.rect_stroke(
                r,
                3.0,
                Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { Color32::WHITE } else { Color32::from_black_alpha(140) }),
                egui::StrokeKind::Inside,
            );
            // Asas de recorte visibles en los bordes.
            let edge = EDGE.min(r.width() / 3.0);
            if r.width() > 8.0 {
                let h = Color32::from_white_alpha(if selected { 170 } else { 70 });
                painter.rect_filled(Rect::from_min_size(r.min, Vec2::new(3.0, r.height())), 2.0, h);
                painter.rect_filled(Rect::from_min_size(Pos2::new(r.right() - 3.0, r.top()), Vec2::new(3.0, r.height())), 2.0, h);
            }
            if let Some(p) = hit_pos {
                if r.contains(p) && (resp.hovered() || resp.drag_started()) {
                    hit_clip = true;
                    let kind = if p.x - r.left() < edge {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        DragKind::TrimLeft
                    } else if r.right() - p.x < edge {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        DragKind::TrimRight
                    } else {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                        DragKind::Move
                    };
                    if resp.drag_started() || resp.clicked() {
                        if !shift && !st.sel.contains(&(ti, ci)) {
                            st.sel.clear();
                        }
                        if shift && st.sel.contains(&(ti, ci)) && resp.clicked() {
                            st.sel.remove(&(ti, ci));
                        } else {
                            st.sel.insert((ti, ci));
                        }
                    }
                    if resp.drag_started() {
                        new_drag = Some((ti, ci, kind, c.clone(), p.x));
                    }
                }
            }
        }
    }
    if let Some(d) = new_drag {
        st.drag = Some(d);
    }

    // Arrastre de un clip (mover o recortar)
    if let Some((ti, ci, kind, orig, x0)) = st.drag.clone() {
        if resp.dragged() {
            ui.ctx().set_cursor_icon(if kind == DragKind::Move { egui::CursorIcon::Grabbing } else { egui::CursorIcon::ResizeHorizontal });
            if let Some(p) = pointer {
                let dx = ((p.x - x0) / ppb) as f64;
                let full_len = full.get(ti).copied().unwrap_or(0.0);
                if let Some(c) = s.tracks.get_mut(ti).and_then(|t| t.clips.get_mut(ci)) {
                    *c = orig.clone();
                    match kind {
                        DragKind::Move => {
                            c.pos_beat = st.snap.apply(orig.pos_beat + dx, bpb).max(0.0);
                        }
                        DragKind::TrimLeft => {
                            let new_pos = st.snap.apply(orig.pos_beat + dx, bpb).max(0.0);
                            let d = (new_pos - orig.pos_beat).clamp(-orig.src_beat, orig.len_beats - 0.0625);
                            c.pos_beat = orig.pos_beat + d;
                            c.src_beat = orig.src_beat + d;
                            c.len_beats = orig.len_beats - d;
                        }
                        DragKind::TrimRight => {
                            let new_end = st.snap.apply(orig.end() + dx, bpb);
                            c.len_beats = (new_end - orig.pos_beat).max(0.0625);
                            clips::clamp_clip(c, full_len);
                        }
                    }
                }
            }
        }
        if resp.drag_stopped() {
            st.drag = None;
            for t in &mut s.tracks {
                t.clips.sort_by(|a, b| a.pos_beat.total_cmp(&b.pos_beat));
            }
            st.sel.clear();
        }
    }

    // Rango seleccionado
    if let Some((a, b)) = st.range {
        let (a, b) = (a.min(b), a.max(b));
        let r = Rect::from_min_max(Pos2::new(x_of(a), rect.top()), Pos2::new(x_of(b), rect.bottom()));
        painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(80, 140, 255, 40));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_rgb(100, 160, 255)), egui::StrokeKind::Inside);
    }

    // Regla: seek con clic, rango con arrastre
    if st.drag.is_none() {
        if let Some(p) = pointer {
            let in_ruler = p.y < rect.top() + RULER_H && rect.contains(p);
            if resp.drag_started() && in_ruler {
                st.ruler_anchor = Some(st.snap.apply(beat_of(p.x).max(0.0), bpb));
            }
            if let Some(a) = st.ruler_anchor {
                if resp.dragged() {
                    let b = st.snap.apply(beat_of(p.x).max(0.0), bpb);
                    st.range = Some((a, b));
                }
            }
            if resp.clicked() && in_ruler {
                out.seek_beat = Some(beat_of(p.x).max(0.0));
                st.range = None;
            } else if resp.clicked() && !hit_clip && p.y >= rect.top() + RULER_H {
                // Clic en vacío: quita la selección y mueve el cabezal.
                st.sel.clear();
                out.seek_beat = Some(beat_of(p.x).max(0.0));
            }
        }
        if resp.drag_stopped() {
            st.ruler_anchor = None;
        }
    }

    // Cabezal
    let hx = x_of(cx.pos_beat);
    painter.line_segment([Pos2::new(hx, rect.top()), Pos2::new(hx, rect.bottom())], Stroke::new(2.0, Color32::from_rgb(240, 80, 80)));

    // Cambios de tempo
    for tp in &s.tempo {
        let x = x_of(tp.beat);
        painter.text(Pos2::new(x + 3.0, rect.bottom() - 2.0), egui::Align2::LEFT_BOTTOM, format!("♩={:.0}", tp.bpm), egui::FontId::proportional(10.0), Color32::from_rgb(130, 200, 230));
    }
}
