//! Detalle de una tira de la mesa: previo, puerta, compresor, ecualizador interactivo, envíos y efectos.
//! Todo lee y escribe directamente los parámetros OSC de la XR18.

use super::*;
use stagedeck_xair::params::{self as xp, StripKind};
use stagedeck_xair::Mixer as XMixer;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StripTab {
    Preamp,
    Gate,
    Dyn,
    Eq,
    Sends,
    Config,
    Fx,
}

impl StripTab {
    fn label(self) -> &'static str {
        match self {
            StripTab::Preamp => "Entrada",
            StripTab::Gate => "Puerta",
            StripTab::Dyn => "Compresor",
            StripTab::Eq => "Ecualizador",
            StripTab::Sends => "Envíos",
            StripTab::Config => "Nombre y ruteo",
            StripTab::Fx => "Efectos",
        }
    }
}

fn tabs_for(kind: StripKind) -> Vec<StripTab> {
    let mut v = Vec::new();
    if kind == StripKind::Channel {
        v.push(StripTab::Preamp);
    }
    if xp::has_gate(kind) {
        v.push(StripTab::Gate);
    }
    if xp::has_dyn(kind) {
        v.push(StripTab::Dyn);
    }
    if xp::has_eq(kind) {
        v.push(StripTab::Eq);
    }
    if xp::send_count(kind) > 0 {
        v.push(StripTab::Sends);
    }
    v.push(StripTab::Config);
    v.push(StripTab::Fx);
    v
}

// ------------------------------------------------------------------ controles sobre direcciones OSC

fn knob(ui: &mut egui::Ui, m: &XMixer, addr: &str, label: &str, to: impl Fn(f32) -> f32, from: impl Fn(f32) -> f32, range: (f32, f32), suffix: &str, speed: f64) {
    let raw = m.get_f32(addr).unwrap_or(0.0);
    let mut v = to(raw).clamp(range.0.min(range.1), range.0.max(range.1));
    ui.horizontal(|ui| {
        ui.label(label);
        let r = ui.add(egui::DragValue::new(&mut v).range(range.0.min(range.1)..=range.0.max(range.1)).speed(speed).suffix(suffix));
        let r = match default_for(addr) {
            Some(d) => {
                let r = r.on_hover_text(format!("{} = {d}{suffix}", crate::xwidgets::RESET_HINT));
                if crate::xwidgets::alt_click(ui, &r) {
                    m.set_f32(addr, from(d));
                    ui.memory_mut(|mem| mem.surrender_focus(r.id)); // que no se quede escribiendo en la casilla
                    return;
                }
                r
            }
            None => r,
        };
        if r.changed() {
            m.set_f32(addr, from(v));
        }
    });
}

/// Valor por defecto (en las unidades que se ven) de los mandos que se pueden resetear con Option/Alt+clic.
/// La ganancia del previo no se resetea a propósito: un salto ahí puede dar un golpe de volumen.
pub fn default_for(addr: &str) -> Option<f32> {
    let tail: Vec<&str> = addr.rsplit('/').take(2).collect(); // [último, penúltimo]
    let (last, prev) = (tail.first().copied().unwrap_or(""), tail.get(1).copied().unwrap_or(""));
    let in_eq = addr.contains("/eq/");
    match (last, prev) {
        ("g", _) if in_eq => Some(0.0),
        ("q", _) if in_eq => Some(2.0),
        ("thr", "dyn") => Some(0.0),
        ("thr", "gate") => Some(-80.0),
        ("mgain", "dyn") => Some(0.0),
        ("mix", "dyn") => Some(100.0),
        ("knee", "dyn") => Some(2.0),
        _ => None,
    }
}

fn lin(ui: &mut egui::Ui, m: &XMixer, addr: &str, label: &str, min: f32, max: f32, suffix: &str, speed: f64) {
    knob(ui, m, addr, label, |x| xp::lin_get(min, max, x), |v| xp::lin_set(min, max, v), (min, max), suffix, speed);
}

fn logk(ui: &mut egui::Ui, m: &XMixer, addr: &str, label: &str, min: f32, max: f32, suffix: &str) {
    knob(
        ui,
        m,
        addr,
        label,
        |x| xp::log_get(min, max, x),
        |v| xp::log_set(min, max, v.clamp(min, max)),
        (min, max),
        suffix,
        (max as f64 - min as f64) / 400.0,
    );
}

fn toggle(ui: &mut egui::Ui, m: &XMixer, addr: &str, label: &str) {
    let mut on = m.get_i32(addr).unwrap_or(0) != 0;
    if ui.checkbox(&mut on, label).changed() {
        m.set_i32(addr, on as i32);
    }
}

fn combo(ui: &mut egui::Ui, m: &XMixer, addr: &str, label: &str, options: &[&str]) {
    let cur = m.get_i32(addr).unwrap_or(0).clamp(0, options.len() as i32 - 1) as usize;
    let mut sel = cur;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(addr).selected_text(options[cur]).show_ui(ui, |ui| {
            for (i, o) in options.iter().enumerate() {
                ui.selectable_value(&mut sel, i, *o);
            }
        });
    });
    if sel != cur {
        m.set_i32(addr, sel as i32);
    }
}

// ------------------------------------------------------------------ ecualizador

#[derive(Clone, Copy, Debug)]
pub struct Band {
    pub kind: i32,
    pub f: f32,
    pub g: f32,
    pub q: f32,
}

/// Respuesta en dB de una banda a la frecuencia `hz` (filtros de «cookbook» RBJ a 48 kHz).
pub fn band_response_db(b: &Band, hz: f32) -> f32 {
    let fs = 48_000.0f32;
    let w0 = std::f32::consts::TAU * b.f.clamp(10.0, 20_000.0) / fs;
    let (sn, cs) = (w0.sin(), w0.cos());
    let q = if matches!(b.kind, 0 | 5) { 0.707 } else { b.q.max(0.1) };
    let alpha = sn / (2.0 * q);
    let a = 10f32.powf(b.g / 40.0);
    let (b0, b1, b2, a0, a1, a2) = match b.kind {
        0 => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
        5 => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
        1 => {
            let t = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cs + t),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                a * ((a + 1.0) - (a - 1.0) * cs - t),
                (a + 1.0) + (a - 1.0) * cs + t,
                -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                (a + 1.0) + (a - 1.0) * cs - t,
            )
        }
        4 => {
            let t = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cs + t),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                a * ((a + 1.0) + (a - 1.0) * cs - t),
                (a + 1.0) - (a - 1.0) * cs + t,
                2.0 * ((a - 1.0) - (a + 1.0) * cs),
                (a + 1.0) - (a - 1.0) * cs - t,
            )
        }
        _ => (1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a),
    };
    let w = std::f32::consts::TAU * hz / fs;
    let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
    let num_re = b0 + b1 * c1 + b2 * c2;
    let num_im = -(b1 * s1 + b2 * s2);
    let den_re = a0 + a1 * c1 + a2 * c2;
    let den_im = -(a1 * s1 + a2 * s2);
    let mag = ((num_re * num_re + num_im * num_im) / (den_re * den_re + den_im * den_im)).sqrt();
    20.0 * mag.max(1e-6).log10()
}

fn eq_ui(ui: &mut egui::Ui, m: &XMixer, base: &str, bands: usize) {
    toggle(ui, m, &format!("{base}/eq/on"), "Ecualizador activado");
    let eq_on = m.get_i32(&format!("{base}/eq/on")).unwrap_or(0) != 0;
    let read = |i: usize| -> Band {
        let p = |s: &str| format!("{base}/eq/{i}/{s}");
        Band {
            kind: m.get_i32(&p("type")).unwrap_or(2).clamp(0, 5),
            f: xp::eq_freq_hz(m.get_f32(&p("f")).unwrap_or(0.5)),
            g: xp::eq_gain_db(m.get_f32(&p("g")).unwrap_or(0.5)),
            q: xp::eq_q(m.get_f32(&p("q")).unwrap_or(0.5)),
        }
    };
    let bs: Vec<Band> = (1..=bands).map(read).collect();

    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().clamp(420.0, 760.0), 200.0), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, theme::BG);
    let x_of = |hz: f32| rect.left() + (hz.max(20.0).ln() - 20f32.ln()) / (20_000f32.ln() - 20f32.ln()) * rect.width();
    let hz_of = |x: f32| (20f32.ln() + ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * (20_000f32.ln() - 20f32.ln())).exp();
    let y_of = |db: f32| rect.center().y - db / 18.0 * (rect.height() / 2.0 - 6.0);
    let db_of = |y: f32| ((rect.center().y - y) / (rect.height() / 2.0 - 6.0) * 18.0).clamp(-15.0, 15.0);
    for hz in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0] {
        let x = x_of(hz);
        p.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(1.0, Color32::from_gray(38)));
        p.text(egui::pos2(x + 2.0, rect.bottom() - 2.0), egui::Align2::LEFT_BOTTOM, if hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") }, egui::FontId::proportional(9.0), Color32::from_gray(110));
    }
    for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
        let y = y_of(db);
        p.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], Stroke::new(1.0, if db == 0.0 { Color32::from_gray(70) } else { Color32::from_gray(38) }));
        p.text(egui::pos2(rect.left() + 2.0, y - 1.0), egui::Align2::LEFT_BOTTOM, format!("{db:+.0}"), egui::FontId::proportional(9.0), Color32::from_gray(110));
    }
    // Curva total
    let n = 240;
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|k| {
            let hz = 20.0 * (1000.0f32).powf(k as f32 / n as f32);
            let db: f32 = bs.iter().map(|b| band_response_db(b, hz)).sum();
            egui::pos2(x_of(hz), y_of(db.clamp(-18.0, 18.0)))
        })
        .collect();
    let curve_col = if eq_on { theme::CYAN } else { Color32::from_gray(100) };
    p.add(egui::Shape::line(pts, Stroke::new(2.0, curve_col)));

    // Puntos arrastrables
    let band_colors = [Color32::from_rgb(240, 110, 100), Color32::from_rgb(240, 200, 80), Color32::from_rgb(110, 220, 120), Color32::from_rgb(110, 170, 250), Color32::from_rgb(210, 120, 240), Color32::from_rgb(120, 230, 230)];
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    let active_id = ui.scope_id().with(("eq_active", base));
    let mut active: Option<usize> = ui.data(|d| d.get_temp(active_id));
    if resp.drag_started() {
        if let Some(pp) = pointer {
            active = bs
                .iter()
                .enumerate()
                .map(|(i, b)| (i, egui::pos2(x_of(b.f), y_of(if matches!(b.kind, 0 | 5) { 0.0 } else { b.g })).distance(pp)))
                .filter(|(_, d)| *d < 18.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
        }
    }
    if resp.drag_stopped() {
        active = None;
    }
    // Option/Alt+clic sobre un punto: su ganancia vuelve a 0 dB.
    if crate::xwidgets::alt_click(ui, &resp) {
        if let Some(pp) = pointer {
            if let Some((i, _)) = bs
                .iter()
                .enumerate()
                .map(|(i, b)| (i, egui::pos2(x_of(b.f), y_of(if matches!(b.kind, 0 | 5) { 0.0 } else { b.g })).distance(pp)))
                .filter(|(_, d)| *d < 18.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
            {
                m.set_f32(&format!("{base}/eq/{}/g", i + 1), xp::eq_gain_to_float(0.0));
            }
        }
    }
    for (i, b) in bs.iter().enumerate() {
        let c = band_colors[i % band_colors.len()];
        let pos = egui::pos2(x_of(b.f), y_of(if matches!(b.kind, 0 | 5) { 0.0 } else { b.g }));
        p.circle_filled(pos, if active == Some(i) { 8.0 } else { 6.0 }, c);
        p.text(pos, egui::Align2::CENTER_CENTER, format!("{}", i + 1), egui::FontId::proportional(9.0), Color32::BLACK);
    }
    if let (Some(i), true, Some(pp)) = (active, resp.dragged(), pointer) {
        let b = bs[i];
        m.set_f32(&format!("{base}/eq/{}/f", i + 1), xp::eq_freq_to_float(hz_of(pp.x)));
        if !matches!(b.kind, 0 | 5) {
            m.set_f32(&format!("{base}/eq/{}/g", i + 1), xp::eq_gain_to_float(db_of(pp.y)));
        }
    }
    if resp.hovered() && scroll != 0.0 {
        if let Some(pp) = pointer {
            // La rueda sobre un punto cambia su Q.
            if let Some((i, _)) = bs
                .iter()
                .enumerate()
                .map(|(i, b)| (i, egui::pos2(x_of(b.f), y_of(if matches!(b.kind, 0 | 5) { 0.0 } else { b.g })).distance(pp)))
                .filter(|(_, d)| *d < 24.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
            {
                let q = (bs[i].q * if scroll > 0.0 { 1.12 } else { 1.0 / 1.12 }).clamp(0.3, 10.0);
                m.set_f32(&format!("{base}/eq/{}/q", i + 1), xp::eq_q_to_float(q));
            }
        }
    }
    ui.data_mut(|d| {
        if let Some(a) = active {
            d.insert_temp(active_id, a);
        } else {
            d.remove::<usize>(active_id);
        }
    });
    ui.label(RichText::new("Arrastra los puntos (frecuencia y ganancia). Rueda del ratón sobre un punto: ancho de banda (Q). Option/Alt+clic en un punto: 0 dB.").weak().small());

    // Valores numéricos por banda
    egui::Grid::new(("eqgrid", base)).num_columns(5).spacing([10.0, 4.0]).show(ui, |ui| {
        for h in ["Banda", "Tipo", "Frecuencia", "Ganancia", "Q"] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for i in 1..=bands {
            ui.label(RichText::new(format!("{i}")).color(band_colors[(i - 1) % band_colors.len()]).strong());
            combo(ui, m, &format!("{base}/eq/{i}/type"), "", &xp::EQ_TYPES);
            logk(ui, m, &format!("{base}/eq/{i}/f"), "", 20.0, 20_000.0, " Hz");
            lin(ui, m, &format!("{base}/eq/{i}/g"), "", -15.0, 15.0, " dB", 0.1);
            knob(ui, m, &format!("{base}/eq/{i}/q"), "", xp::eq_q, xp::eq_q_to_float, (0.3, 10.0), "", 0.02);
            ui.end_row();
        }
    });
}

// ------------------------------------------------------------------ dinámica

fn dyn_ui(ui: &mut egui::Ui, m: &XMixer, base: &str) {
    let d = |s: &str| format!("{base}/dyn/{s}");
    ui.horizontal(|ui| {
        toggle(ui, m, &d("on"), "Compresor activado");
        combo(ui, m, &d("mode"), "Modo", &xp::DYN_MODES);
        combo(ui, m, &d("det"), "Detección", &["Pico", "RMS"]);
        combo(ui, m, &d("env"), "Curva", &["Lineal", "Log"]);
    });
    ui.horizontal_wrapped(|ui| {
        lin(ui, m, &d("thr"), "Umbral", -60.0, 0.0, " dB", 0.2);
        let ri = m.get_i32(&d("ratio")).unwrap_or(3).clamp(0, 11) as usize;
        let mut sel = ri;
        ui.horizontal(|ui| {
            ui.label("Ratio");
            egui::ComboBox::from_id_salt(d("ratio")).selected_text(format!("{}:1", xp::RATIOS[ri])).show_ui(ui, |ui| {
                for (i, r) in xp::RATIOS.iter().enumerate() {
                    ui.selectable_value(&mut sel, i, format!("{r}:1"));
                }
            });
        });
        if sel != ri {
            m.set_i32(&d("ratio"), sel as i32);
        }
        lin(ui, m, &d("knee"), "Codo", 0.0, 5.0, "", 0.05);
        lin(ui, m, &d("mgain"), "Ganancia", 0.0, 24.0, " dB", 0.1);
        lin(ui, m, &d("attack"), "Ataque", 0.0, 120.0, " ms", 0.5);
        logk(ui, m, &d("hold"), "Hold", 0.02, 2000.0, " ms");
        logk(ui, m, &d("release"), "Relajación", 5.0, 4000.0, " ms");
        lin(ui, m, &d("mix"), "Mezcla", 0.0, 100.0, " %", 0.5);
        toggle(ui, m, &d("auto"), "Auto");
    });
    ui.horizontal(|ui| {
        toggle(ui, m, &d("filter/on"), "Filtro del sidechain");
        combo(ui, m, &d("filter/type"), "Tipo", &["LC6", "LC12", "HC6", "HC12", "1.0", "2.0", "3.0", "5.0", "10.0"]);
        logk(ui, m, &d("filter/f"), "Frecuencia", 20.0, 20_000.0, " Hz");
    });
    // Curva de transferencia
    let thr = xp::lin_get(-60.0, 0.0, m.get_f32(&d("thr")).unwrap_or(0.5));
    let ratio = xp::RATIOS[m.get_i32(&d("ratio")).unwrap_or(3).clamp(0, 11) as usize];
    let makeup = xp::lin_get(0.0, 24.0, m.get_f32(&d("mgain")).unwrap_or(0.0));
    let expander = m.get_i32(&d("mode")).unwrap_or(0) == 1;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(180.0, 180.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, theme::BG);
    let to_pt = |i: f32, o: f32| egui::pos2(rect.left() + (i + 60.0) / 60.0 * rect.width(), rect.bottom() - (o + 60.0).clamp(0.0, 72.0) / 60.0 * rect.height());
    p.line_segment([to_pt(-60.0, -60.0), to_pt(0.0, 0.0)], Stroke::new(1.0, Color32::from_gray(60)));
    let out = |i: f32| -> f32 {
        if expander {
            if i >= thr { i } else { thr + (i - thr) * ratio }
        } else if i <= thr {
            i
        } else {
            thr + (i - thr) / ratio
        }
    };
    let pts: Vec<egui::Pos2> = (0..=60).map(|k| {
        let i = -60.0 + k as f32;
        to_pt(i, out(i) + makeup)
    }).collect();
    p.add(egui::Shape::line(pts, Stroke::new(2.0, theme::AMBER)));
    p.text(rect.left_top() + egui::vec2(4.0, 2.0), egui::Align2::LEFT_TOP, "entrada → salida", egui::FontId::proportional(9.0), Color32::from_gray(110));
}

fn gate_ui(ui: &mut egui::Ui, m: &XMixer, base: &str) {
    let g = |s: &str| format!("{base}/gate/{s}");
    ui.horizontal(|ui| {
        toggle(ui, m, &g("on"), "Puerta activada");
        combo(ui, m, &g("mode"), "Modo", &xp::GATE_MODES);
    });
    ui.horizontal_wrapped(|ui| {
        lin(ui, m, &g("thr"), "Umbral", -80.0, 0.0, " dB", 0.2);
        lin(ui, m, &g("range"), "Rango", 3.0, 60.0, " dB", 0.2);
        lin(ui, m, &g("attack"), "Ataque", 0.0, 120.0, " ms", 0.5);
        logk(ui, m, &g("hold"), "Hold", 0.02, 2000.0, " ms");
        logk(ui, m, &g("release"), "Relajación", 5.0, 4000.0, " ms");
    });
    ui.horizontal(|ui| {
        toggle(ui, m, &g("filter/on"), "Filtro del sidechain");
        combo(ui, m, &g("filter/type"), "Tipo", &["LC6", "LC12", "HC6", "HC12", "1.0", "2.0", "3.0", "5.0", "10.0"]);
        logk(ui, m, &g("filter/f"), "Frecuencia", 20.0, 20_000.0, " Hz");
    });
}

// ------------------------------------------------------------------ efectos

/// Nombres de los tipos de efecto. Orden según la documentación de la X AIR; por verificar con la mesa
/// (el número que se envía es siempre el índice, el nombre es solo una ayuda).
pub const FX_TYPES: [&str; 59] = [
    "HALL", "AMBI", "RPLT", "ROOM", "CHAM", "PLAT", "VREV", "VRM", "GATE", "RVRS", "DLY", "3TAP", "4TAP", "CRS", "FLNG", "PHAS",
    "DIMC", "FILT", "ROTA", "PAN", "SUB", "D/RV", "CR/R", "FL/R", "D/CR", "D/FL", "MODD", "GEQ2", "GEQ", "TEQ2", "TEQ", "DES2",
    "DES", "P1A", "P1A2", "PQ5", "PQ5S", "WAVD", "LIM", "CMB", "CMB2", "FAC", "FAC2", "LEC", "LEC2", "ULC", "ULC2", "ENH2", "ENH",
    "EXC2", "EXC", "IMG", "EDI", "SON", "AMP2", "AMP", "DRV", "PIT2", "PIT",
];

pub(crate) fn fx_ui(ui: &mut egui::Ui, m: &XMixer, slot: &mut usize) {
    ui.horizontal(|ui| {
        for f in 1..=xp::NUM_FX {
            ui.selectable_value(slot, f, format!("FX {f}"));
        }
    });
    let f = *slot;
    let tp = m.get_i32(&format!("/fx/{f}/type")).unwrap_or(0).clamp(0, FX_TYPES.len() as i32 - 1) as usize;
    let mut sel = tp;
    ui.horizontal(|ui| {
        ui.label("Tipo");
        egui::ComboBox::from_id_salt(("fxtype", f)).selected_text(FX_TYPES[tp]).show_ui(ui, |ui| {
            for (i, n) in FX_TYPES.iter().enumerate() {
                ui.selectable_value(&mut sel, i, format!("{i:>2}  {n}"));
            }
        });
        ui.label(RichText::new("El efecto usa el envío FX y el retorno del mismo número (pestaña Envíos de cada canal).").weak().small());
    });
    if sel != tp {
        m.set_i32(&format!("/fx/{f}/type"), sel as i32);
    }
    ui.label(RichText::new("Parámetros (cada tipo de efecto los usa de forma distinta; mira el resultado en la mesa)").weak().small());
    egui::Grid::new(("fxpar", f)).num_columns(4).spacing([14.0, 4.0]).show(ui, |ui| {
        for p in 1..=16 {
            let addr = format!("/fx/{f}/par/{p:02}");
            let mut v = m.get_f32(&addr).unwrap_or(0.0);
            ui.horizontal(|ui| {
                ui.label(format!("{p:>2}"));
                ui.spacing_mut().slider_width = 110.0;
                if ui.add(egui::Slider::new(&mut v, 0.0..=1.0).show_value(true)).changed() {
                    m.set_f32(&addr, v);
                }
            });
            if p % 4 == 0 {
                ui.end_row();
            }
        }
    });
}

impl App {
    pub(crate) fn strip_detail(&mut self, ui: &mut egui::Ui) {
        let Some(m) = &self.xair else { return };
        let (kind, n) = self.mix_sel.unwrap_or((StripKind::Channel, 1));
        let base = xp::base(kind, n);
        let tabs = tabs_for(kind);
        let mut tab = if tabs.contains(&self.strip_tab) { self.strip_tab } else { tabs[0] };
        let mut fx_slot = self.fx_slot;

        ui.separator();
        ui.horizontal(|ui| {
            let name = m.get_str(&format!("{base}/config/name")).unwrap_or_default();
            ui.label(RichText::new(format!("{}{}", xp::strip_label(kind, n), if name.is_empty() { String::new() } else { format!(" · {name}") })).strong().size(16.0));
            ui.add_space(12.0);
            theme::segmented(ui, |ui| {
                for t in &tabs {
                    if theme::segment(ui, tab == *t, t.label(), theme::CYAN, theme::ON_CYAN, "") {
                        tab = *t;
                    }
                }
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("strip_detail").show(ui, |ui| match tab {
            StripTab::Preamp => {
                let hn = format!("/headamp/{n:02}");
                ui.horizontal_wrapped(|ui| {
                    lin(ui, m, &format!("{hn}/gain"), "Ganancia del previo", -12.0, 60.0, " dB", 0.2);
                    toggle(ui, m, &format!("{hn}/phantom"), "+48 V");
                });
                ui.label(RichText::new("¡Cuidado con +48 V con micrófonos dinámicos o cintas: baja antes el volumen!").weak().small());
                ui.horizontal(|ui| {
                    toggle(ui, m, &format!("{base}/preamp/hpon"), "Filtro de graves");
                    logk(ui, m, &format!("{base}/preamp/hpf"), "Frecuencia", 20.0, 400.0, " Hz");
                    toggle(ui, m, &format!("{base}/preamp/rtnsw"), "Entrada por USB");
                });
            }
            StripTab::Gate => gate_ui(ui, m, &base),
            StripTab::Dyn => dyn_ui(ui, m, &base),
            StripTab::Eq => eq_ui(ui, m, &base, xp::eq_bands(kind)),
            StripTab::Sends => {
                ui.label(RichText::new("Envíos a buses y a efectos").strong());
                for s in 1..=xp::send_count(kind) {
                    let addr = format!("{base}/mix/{s:02}/level");
                    let mut v = m.get_f32(&addr).unwrap_or(0.0);
                    ui.horizontal(|ui| {
                        let label = if s <= xp::NUM_BUS { format!("Bus {s}") } else { format!("FX {}", s - xp::NUM_BUS) };
                        ui.label(RichText::new(label).monospace());
                        ui.spacing_mut().slider_width = 320.0;
                        let r = ui.add(egui::Slider::new(&mut v, 0.0..=1.0).show_value(false));
                        if r.changed() {
                            m.set_f32(&addr, v);
                        }
                        if r.double_clicked() || crate::xwidgets::alt_click(ui, &r) {
                            m.set_f32(&addr, 0.75);
                        }
                        let db = xp::fader_to_db(v);
                        ui.label(RichText::new(if db <= -89.0 { "-∞".into() } else { format!("{db:+.1} dB") }).monospace());
                    });
                }
            }
            StripTab::Config => {
                let mut name = m.get_str(&format!("{base}/config/name")).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.label("Nombre");
                    if ui.add(egui::TextEdit::singleline(&mut name).char_limit(12).desired_width(140.0)).changed() {
                        m.set_str(&format!("{base}/config/name"), &name);
                    }
                    let cur = m.get_i32(&format!("{base}/config/color")).unwrap_or(0).clamp(0, 15);
                    let mut sel = cur;
                    ui.label("Color");
                    egui::ComboBox::from_id_salt("strip_color").selected_text(format!("{cur}")).width(60.0).show_ui(ui, |ui| {
                        for c in 0..16 {
                            ui.selectable_value(&mut sel, c, RichText::new(format!("{c}  ■■■")).color(mixer_ui::strip_color(c)));
                        }
                    });
                    if sel != cur {
                        m.set_i32(&format!("{base}/config/color"), sel);
                    }
                });
                if kind != StripKind::Bus {
                    toggle(ui, m, &format!("{base}/mix/lr"), "Enviar al principal (L/R)");
                }
                // DCA y grupos de mute: máscara de bits
                let dca = m.get_i32(&format!("{base}/grp/dca")).unwrap_or(0);
                let mg = m.get_i32(&format!("{base}/grp/mute")).unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.label("DCA:");
                    for b in 0..xp::NUM_DCA {
                        let mut on = dca & (1 << b) != 0;
                        if ui.checkbox(&mut on, format!("{}", b + 1)).changed() {
                            m.set_i32(&format!("{base}/grp/dca"), if on { dca | (1 << b) } else { dca & !(1 << b) });
                        }
                    }
                    ui.add_space(16.0);
                    ui.label("Grupos de mute:");
                    for b in 0..4 {
                        let mut on = mg & (1 << b) != 0;
                        if ui.checkbox(&mut on, format!("{}", b + 1)).changed() {
                            m.set_i32(&format!("{base}/grp/mute"), if on { mg | (1 << b) } else { mg & !(1 << b) });
                        }
                    }
                });
            }
            StripTab::Fx => fx_ui(ui, m, &mut fx_slot),
        });
        self.strip_tab = tab;
        self.fx_slot = fx_slot;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_paramétrico_da_su_ganancia_en_el_centro_y_nada_lejos() {
        let b = Band { kind: 2, f: 1000.0, g: 6.0, q: 1.0 };
        assert!((band_response_db(&b, 1000.0) - 6.0).abs() < 0.1);
        assert!(band_response_db(&b, 20.0).abs() < 0.3);
        assert!(band_response_db(&b, 20_000.0).abs() < 0.5);
        let plano = Band { kind: 2, f: 1000.0, g: 0.0, q: 1.0 };
        for hz in [30.0, 200.0, 1000.0, 8000.0] {
            assert!(band_response_db(&plano, hz).abs() < 1e-3);
        }
    }

    #[test]
    fn los_filtros_de_corte_y_los_shelf_se_comportan() {
        let hp = Band { kind: 0, f: 100.0, g: 0.0, q: 0.7 };
        assert!((band_response_db(&hp, 100.0) + 3.0).abs() < 0.5);
        assert!(band_response_db(&hp, 20.0) < -20.0);
        assert!(band_response_db(&hp, 5000.0).abs() < 0.2);
        let lp = Band { kind: 5, f: 5000.0, g: 0.0, q: 0.7 };
        assert!(band_response_db(&lp, 18_000.0) < -15.0);
        let lo = Band { kind: 1, f: 200.0, g: 9.0, q: 0.7 };
        assert!((band_response_db(&lo, 20.0) - 9.0).abs() < 0.6);
        assert!(band_response_db(&lo, 10_000.0).abs() < 0.3);
        let hi = Band { kind: 4, f: 4000.0, g: -6.0, q: 0.7 };
        assert!((band_response_db(&hi, 19_000.0) + 6.0).abs() < 0.8);
    }

    #[test]
    fn valores_por_defecto_del_reseteo() {
        assert_eq!(default_for("/ch/01/eq/2/g"), Some(0.0));
        assert_eq!(default_for("/bus/3/eq/6/q"), Some(2.0));
        assert_eq!(default_for("/ch/05/dyn/thr"), Some(0.0));
        assert_eq!(default_for("/ch/05/gate/thr"), Some(-80.0));
        assert_eq!(default_for("/ch/05/dyn/mix"), Some(100.0));
        assert_eq!(default_for("/headamp/01/gain"), None, "la ganancia del previo no se resetea");
        assert_eq!(default_for("/ch/01/eq/2/f"), None);
    }

    #[test]
    fn cada_pestana_existe_para_su_tipo_de_tira() {
        assert!(tabs_for(StripKind::Channel).contains(&StripTab::Gate));
        assert!(!tabs_for(StripKind::Bus).contains(&StripTab::Gate));
        assert!(tabs_for(StripKind::Bus).contains(&StripTab::Dyn));
        assert!(!tabs_for(StripKind::FxSend).contains(&StripTab::Eq));
        assert!(tabs_for(StripKind::FxReturn).contains(&StripTab::Sends));
        for k in [StripKind::Channel, StripKind::Main, StripKind::AuxReturn] {
            assert!(tabs_for(k).contains(&StripTab::Config));
        }
    }
}
