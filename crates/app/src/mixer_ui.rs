//! Pantalla de la mesa XR18: conexión, faders, mutes, panorama, medidores, DCA y grupos de mute.

use super::*;
use stagedeck_xair::params::{self as xp, StripKind};
use stagedeck_xair::{Config as XConfig, Mixer as XMixer, Status as XStatus, Timing};

pub const STRIP_W: f32 = 78.0;
pub const FADER_H: f32 = 160.0;

/// Color de la tira según el valor `config/color` de la mesa (0 = sin color).
pub fn strip_color(c: i32) -> Color32 {
    let base = [
        Color32::from_gray(90),
        Color32::from_rgb(220, 70, 70),
        Color32::from_rgb(80, 190, 90),
        Color32::from_rgb(225, 200, 70),
        Color32::from_rgb(80, 120, 230),
        Color32::from_rgb(200, 90, 210),
        Color32::from_rgb(80, 200, 210),
        Color32::from_gray(225),
    ];
    let i = c.clamp(0, 15) as usize;
    let col = base[i % 8];
    if i >= 8 {
        col.gamma_multiply(0.55)
    } else {
        col
    }
}

/// Qué parte de la mesa se ve: todas las tiras o un grupo (como el selector de vista del diseño).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MixView {
    All,
    Channels,
    Aux,
    Fx,
    Buses,
    Dca,
    Master,
}

impl MixView {
    pub const ALL: [MixView; 7] = [MixView::All, MixView::Channels, MixView::Aux, MixView::Fx, MixView::Buses, MixView::Dca, MixView::Master];

    pub fn label(self) -> &'static str {
        match self {
            MixView::All => "Todo",
            MixView::Channels => "Canales",
            MixView::Aux => "Auxiliares",
            MixView::Fx => "FX",
            MixView::Buses => "Buses",
            MixView::Dca => "DCA",
            MixView::Master => "Master",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            MixView::All => "Todas las tiras a la vez",
            MixView::Channels => "Canales de entrada 1–16",
            MixView::Aux => "Retorno auxiliar (Aux L/R)",
            MixView::Fx => "Retornos y envíos de efectos 1–4",
            MixView::Buses => "Buses de monitor y salidas 1–6",
            MixView::Dca => "Faders de grupo y grupos de mute",
            MixView::Master => "Salida principal L/R",
        }
    }

    pub fn shows(self, kind: StripKind) -> bool {
        match self {
            MixView::All => true,
            MixView::Channels => kind == StripKind::Channel,
            MixView::Aux => kind == StripKind::AuxReturn,
            MixView::Fx => matches!(kind, StripKind::FxReturn | StripKind::FxSend),
            MixView::Buses => kind == StripKind::Bus,
            MixView::Dca => false,
            MixView::Master => kind == StripKind::Main,
        }
    }

    pub fn shows_dca(self) -> bool {
        matches!(self, MixView::All | MixView::Dca)
    }
}

pub struct StripView {
    pub kind: StripKind,
    pub n: usize,
    pub label: String,
    pub name: String,
    pub color: i32,
    pub on: bool,
    pub fader: f32,
    pub pan: Option<f32>,
    pub meter_db: Option<f32>,
}

impl App {
    pub(crate) fn xr_config(&self) -> XConfig {
        let x = &self.lib.xr18;
        XConfig { enabled: x.enabled, ip: x.ip.clone(), port: x.port }
    }

    pub(crate) fn xr_start(&mut self, ctx: &egui::Context) {
        let c = ctx.clone();
        self.xair = Some(XMixer::start(self.xr_config(), Timing::default(), xp::state_addresses(), Arc::new(move || c.request_repaint())));
    }

    pub(crate) fn xr_apply(&mut self) {
        if let Some(m) = &self.xair {
            m.configure(self.xr_config());
        }
    }

    pub(crate) fn xr_status(&self) -> XStatus {
        self.xair.as_ref().map(|m| m.status()).unwrap_or(XStatus::Off)
    }

    pub(crate) fn xr_chip(&self) -> (String, Color32) {
        match self.xr_status() {
            XStatus::Connected => {
                let name = self.xair.as_ref().and_then(|m| m.with_state(|s| s.info.clone()).flatten());
                let txt = match name {
                    Some(i) if !i.model.is_empty() => format!("Mesa ● {} ({})", i.model, i.name),
                    _ => "Mesa ● conectada".to_string(),
                };
                (txt, theme::OK)
            }
            XStatus::Searching => ("Mesa: buscando…".into(), Color32::from_rgb(230, 150, 90)),
            XStatus::Off => ("Mesa: desactivada".into(), theme::MUTED),
        }
    }

    fn strip_views(&self) -> Vec<StripView> {
        let Some(m) = &self.xair else { return vec![] };
        m.with_state(|st| {
            let f = |a: &str| st.params.get(a).and_then(|v| v.as_f32());
            let i = |a: &str| st.params.get(a).and_then(|v| v.as_i32());
            // En la XR18, /meters/1 trae 40 valores: 16 canales, aux L/R, 4 retornos de efecto L/R,
            // 6 buses, 4 envíos de efecto, principal L/R y monitor L/R.
            let m1 = st.meters.get(&1);
            let at = |i: usize| m1.and_then(|v| v.get(i).copied());
            let pair = |i: usize| match (at(i), at(i + 1)) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            let sends = self.mix_sends;
            xp::all_strips()
                .into_iter()
                .map(|(kind, n)| {
                    let b = xp::base(kind, n);
                    let meter_db = match kind {
                        StripKind::Channel => at(n - 1),
                        StripKind::AuxReturn => pair(16),
                        StripKind::FxReturn => pair(18 + 2 * (n - 1)),
                        StripKind::Bus => at(26 + n - 1),
                        StripKind::FxSend => at(32 + n - 1),
                        StripKind::Main => pair(36),
                    };
                    // Con un envío elegido, el fader de cada tira es su envío a ese bus o efecto.
                    let fader = match sends {
                        Some(sn) if xp::send_count(kind) >= sn => f(&format!("{b}/mix/{sn:02}/level")),
                        _ => f(&format!("{b}/mix/fader")),
                    };
                    StripView {
                        kind,
                        n,
                        label: xp::strip_label(kind, n),
                        name: st.params.get(&format!("{b}/config/name")).and_then(|v| v.as_str().map(String::from)).unwrap_or_default(),
                        color: i(&format!("{b}/config/color")).unwrap_or(0),
                        on: i(&format!("{b}/mix/on")).unwrap_or(1) != 0,
                        fader: fader.unwrap_or(0.0),
                        pan: if kind == StripKind::Main { None } else { f(&format!("{b}/mix/pan")) },
                        meter_db,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
    }

    pub(crate) fn mixer_screen(&mut self, ui: &mut egui::Ui) {
        // --- Conexión
        let (chip, col) = self.xr_chip();
        let mut apply = false;
        let mut changed = false;
        theme::card(ui, |ui| ui.horizontal(|ui| {
            ui.label(RichText::new(chip).color(col).strong());
            ui.add_space(12.0);
            changed |= ui.checkbox(&mut self.lib.xr18.enabled, "Conectar").changed();
            ui.label("IP de la mesa");
            let r = ui.add(egui::TextEdit::singleline(&mut self.lib.xr18.ip).desired_width(130.0).hint_text("automática"));
            if r.lost_focus() && r.changed() {
                changed = true;
            }
            if ui.button("Buscar / conectar").on_hover_text("Vacío = buscarla sola por la red").clicked() {
                changed = true;
            }
            if let Some(m) = &self.xair {
                if let Some((left, total, resends, reconnects, tx, rx)) =
                    m.with_state(|s| (s.sync_left, s.sync_total, s.resends, s.reconnects, s.tx, s.rx))
                {
                    if left > 0 && total > 0 {
                        ui.spinner();
                        ui.label(format!("Leyendo la mesa… {}%", 100 - left * 100 / total));
                    }
                    ui.label(RichText::new(format!("paquetes ↑{tx} ↓{rx} · reenvíos {resends} · reconexiones {reconnects}")).monospace().size(11.0).color(theme::MUTED));
                }
            }
        }));
        if changed {
            self.touch();
            apply = true;
        }
        if self.xr_status() != XStatus::Connected {
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Buscando la XR18… Comprueba que el ordenador y la mesa están en la misma red (el WiFi de la propia XR18 o el mismo router). \
                     Si no la encuentra sola, escribe su IP (la ves en X AIR Edit o en el router).",
                )
                .weak(),
            );
        } else if let Some(e) = self.xair.as_ref().and_then(|m| m.with_state(|s| s.error.clone()).flatten()) {
            ui.colored_label(Color32::from_rgb(235, 150, 90), e);
        }
        if apply {
            self.xr_apply();
        }
        ui.separator();

        // --- Selector de vista
        let all_views = self.strip_views();
        ui.horizontal(|ui| {
            ui.label(RichText::new("VISTA").small().strong().color(theme::MUTED));
            theme::segmented(ui, |ui| {
                for v in MixView::ALL {
                    let n = match v {
                        MixView::All => all_views.len(),
                        MixView::Dca => xp::NUM_DCA,
                        _ => all_views.iter().filter(|s| v.shows(s.kind)).count(),
                    };
                    if theme::segment(ui, self.mix_view == v, &format!("{}  {n}", v.label()), theme::CYAN, theme::ON_CYAN, v.help()) {
                        self.mix_view = v;
                    }
                }
            });
            ui.label(RichText::new(self.mix_view.help()).small().color(theme::MUTED));
        });
        ui.add_space(4.0);

        // --- Faders de: principal o un envío (bus / efecto)
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("FADERS DE").small().strong().color(theme::MUTED));
            theme::segmented(ui, |ui| {
                if theme::segment(ui, self.mix_sends.is_none(), "Principal L/R", theme::CYAN, theme::ON_CYAN, "Los faders mueven el volumen de cada tira a la salida principal") {
                    self.mix_sends = None;
                }
                for sn in 1..=(xp::NUM_BUS + xp::NUM_FX) {
                    let (txt, tip) = if sn <= xp::NUM_BUS {
                        (format!("Bus {sn}"), format!("Los faders mueven el envío de cada canal al bus {sn} (mezcla de monitor)"))
                    } else {
                        (format!("FX {}", sn - xp::NUM_BUS), format!("Los faders mueven el envío de cada canal al efecto {}", sn - xp::NUM_BUS))
                    };
                    // Nombre que tiene el bus o el envío de efecto en la mesa (si lo tiene).
                    let (kind, n) = if sn <= xp::NUM_BUS { (StripKind::Bus, sn) } else { (StripKind::FxSend, sn - xp::NUM_BUS) };
                    let custom = all_views.iter().find(|v| v.kind == kind && v.n == n).map(|v| v.name.trim().to_string()).filter(|n| !n.is_empty());
                    let clicked = match &custom {
                        Some(name) => theme::segment2(ui, self.mix_sends == Some(sn), name, &txt, theme::VIOLET, theme::ON_CYAN, &tip),
                        None => theme::segment(ui, self.mix_sends == Some(sn), &txt, theme::VIOLET, theme::ON_CYAN, &tip),
                    };
                    if clicked {
                        self.mix_sends = Some(sn);
                    }
                }
            });
            if let Some(sn) = self.mix_sends {
                let (kind, n) = if sn <= xp::NUM_BUS { (StripKind::Bus, sn) } else { (StripKind::FxSend, sn - xp::NUM_BUS) };
                let base = if sn <= xp::NUM_BUS { format!("Bus {sn}") } else { format!("FX {}", sn - xp::NUM_BUS) };
                let t = match all_views.iter().find(|v| v.kind == kind && v.n == n).map(|v| v.name.trim()).filter(|n| !n.is_empty()) {
                    Some(name) => format!("{name} ({base})"),
                    None => base,
                };
                ui.label(RichText::new(format!("Editando los envíos a {t}: cada fader es lo que manda ese canal")).small().color(theme::VIOLET));
            }
        });
        ui.add_space(4.0);

        // --- Tiras
        let view = self.mix_view;
        let sends = self.mix_sends;
        let views: Vec<StripView> = all_views
            .into_iter()
            .filter(|s| match sends {
                Some(sn) => xp::send_count(s.kind) >= sn,
                None => view.shows(s.kind),
            })
            .collect();
        let mut select: Option<(StripKind, usize)> = None;
        let mut sets: Vec<(String, f32)> = Vec::new();
        let mut mutes: Vec<(String, bool)> = Vec::new();
        egui::ScrollArea::horizontal().id_salt("mix_strips").show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for v in &views {
                    let b = xp::base(v.kind, v.n);
                    let selected = self.mix_sel == Some((v.kind, v.n));
                    let frame = egui::Frame::group(ui.style())
                        .fill(if selected { theme::ELEVATED } else { theme::PANEL })
                        .stroke(Stroke::new(1.0, if selected { theme::CYAN } else if v.kind == StripKind::Main { theme::AMBER.gamma_multiply(0.35) } else { theme::LINE }))
                        .corner_radius(egui::CornerRadius::same(theme::R_PANEL));
                    frame.show(ui, |ui| {
                        ui.set_width(STRIP_W);
                        ui.vertical_centered(|ui| {
                            let bar = ui.allocate_exact_size(egui::vec2(STRIP_W - 8.0, 5.0), Sense::hover()).0;
                            let bar_col = if v.color == 0 && v.kind == StripKind::Bus { theme::VIOLET } else { strip_color(v.color) };
                            ui.painter().rect_filled(bar, 2.0, bar_col);
                            let title = if v.name.is_empty() { v.label.clone() } else { v.name.clone() };
                            let r = ui.add(egui::Label::new(RichText::new(title).size(12.0).strong()).truncate().sense(Sense::click()));
                            if r.clicked() {
                                select = Some((v.kind, v.n));
                            }
                            if !v.name.is_empty() {
                                ui.label(RichText::new(&v.label).weak().size(9.0));
                            } else {
                                ui.label(RichText::new(" ").size(9.0));
                            }
                            // Mute
                            let muted = !v.on;
                            let mb = egui::Button::new(RichText::new("MUTE").size(11.0).strong().color(if muted { Color32::BLACK } else { Color32::from_gray(200) }))
                                .fill(if muted { theme::DANGER } else { theme::LINE })
                                .min_size(egui::vec2(STRIP_W - 12.0, 22.0));
                            if ui.add(mb).clicked() {
                                mutes.push((format!("{b}/mix/on"), muted)); // si estaba silenciado, vuelve a sonar
                            }
                            // Panorama
                            if let Some(p) = v.pan {
                                let mut pv = p;
                                ui.spacing_mut().slider_width = STRIP_W - 14.0;
                                let r = ui.add(egui::Slider::new(&mut pv, 0.0..=1.0).show_value(false));
                                if r.changed() {
                                    sets.push((format!("{b}/mix/pan"), pv));
                                }
                                if r.double_clicked() {
                                    sets.push((format!("{b}/mix/pan"), 0.5));
                                }
                            } else {
                                ui.add_space(18.0);
                            }
                            // Medidor + fader
                            ui.horizontal(|ui| {
                                let (mr, _) = ui.allocate_exact_size(egui::vec2(10.0, FADER_H), Sense::hover());
                                let pt = ui.painter_at(mr);
                                pt.rect_filled(mr, 4.0, theme::BG);
                                if let Some(db) = v.meter_db {
                                    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                                    let h = mr.height() * frac;
                                    let colr = if db > -3.0 {
                                        theme::DANGER
                                    } else if db > -12.0 {
                                        theme::AMBER
                                    } else {
                                        theme::OK
                                    };
                                    pt.rect_filled(egui::Rect::from_min_max(egui::pos2(mr.left(), mr.bottom() - h), mr.right_bottom()), 1.0, colr);
                                }
                                let mut fv = v.fader;
                                ui.spacing_mut().slider_width = FADER_H;
                                let r = ui.add(egui::Slider::new(&mut fv, 0.0..=1.0).vertical().show_value(false));
                                let fa = match sends {
                                    Some(sn) => format!("{b}/mix/{sn:02}/level"),
                                    None => format!("{b}/mix/fader"),
                                };
                                if r.changed() {
                                    sets.push((fa.clone(), fv));
                                }
                                if r.double_clicked() {
                                    sets.push((fa, 0.75));
                                }
                            });
                            let db = xp::fader_to_db(v.fader);
                            ui.label(RichText::new(if db <= -89.0 { "-∞".to_string() } else { format!("{db:+.1} dB") }).monospace().size(11.0));
                        });
                    });
                }
            });
        });
        for (a, v) in sets {
            if let Some(m) = &self.xair {
                m.set_f32(&a, v);
            }
        }
        for (a, was_muted) in mutes {
            if let Some(m) = &self.xair {
                m.set_i32(&a, if was_muted { 1 } else { 0 });
            }
        }
        if let Some(s) = select {
            self.mix_sel = Some(s);
        }

        ui.add_space(6.0);
        if self.mix_view.shows_dca() {
            self.dca_row(ui);
            ui.add_space(6.0);
        }
        self.strip_detail(ui);
    }

    /// DCA (faders de grupo) y grupos de mute.
    fn dca_row(&mut self, ui: &mut egui::Ui) {
        let Some(m) = &self.xair else { return };
        let mut sets: Vec<(String, f32)> = Vec::new();
        let mut ints: Vec<(String, i32)> = Vec::new();
        theme::card(ui, |ui| ui.horizontal_wrapped(|ui| {
            theme::caps(ui, "DCA y grupos de mute");
            ui.add_space(8.0);
            for d in 1..=xp::NUM_DCA {
                let fader = m.get_f32(&format!("/dca/{d}/fader")).unwrap_or(0.0);
                let on = m.get_i32(&format!("/dca/{d}/on")).unwrap_or(1) != 0;
                let name = m.get_str(&format!("/dca/{d}/config/name")).filter(|s| !s.is_empty()).unwrap_or(format!("DCA {d}"));
                ui.group(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(name).size(11.0));
                        let mut fv = fader;
                        ui.spacing_mut().slider_width = 110.0;
                        let r = ui.add(egui::Slider::new(&mut fv, 0.0..=1.0).show_value(false));
                        if r.changed() {
                            sets.push((format!("/dca/{d}/fader"), fv));
                        }
                        if r.double_clicked() {
                            sets.push((format!("/dca/{d}/fader"), 0.75));
                        }
                        ui.horizontal(|ui| {
                            let mb = egui::Button::new(RichText::new("MUTE").size(10.0).color(if !on { Color32::BLACK } else { Color32::from_gray(200) }))
                                .fill(if !on { theme::DANGER } else { theme::LINE });
                            if ui.add(mb).clicked() {
                                ints.push((format!("/dca/{d}/on"), if on { 0 } else { 1 }));
                            }
                            ui.label(RichText::new(format!("{:+.1} dB", xp::fader_to_db(fader))).monospace().size(10.0));
                        });
                    });
                });
            }
            ui.add_space(16.0);
            ui.label(RichText::new("Grupos de mute").size(12.0).color(theme::MUTED));
            for g in 1..=4 {
                let on = m.get_i32(&format!("/config/mute/{g}")).unwrap_or(0) != 0;
                let b = egui::Button::new(RichText::new(format!("MG{g}")).strong().color(if on { Color32::BLACK } else { Color32::from_gray(200) }))
                    .fill(if on { theme::DANGER } else { theme::LINE })
                    .min_size(egui::vec2(44.0, 30.0));
                if ui.add(b).clicked() {
                    ints.push((format!("/config/mute/{g}"), if on { 0 } else { 1 }));
                }
            }
        }));
        for (a, v) in sets {
            m.set_f32(&a, v);
        }
        for (a, v) in ints {
            m.set_i32(&a, v);
        }
    }
}
