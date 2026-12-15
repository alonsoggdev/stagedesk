//! Pantalla de la mesa XR18: conexión, faders, mutes, panorama, medidores, DCA y grupos de mute.

use super::*;
use stagedeck_xair::params::{self as xp, StripKind};
use stagedeck_xair::{Config as XConfig, Mixer as XMixer, Status as XStatus, Timing};

use crate::xwidgets as xw;

pub const STRIP_W: f32 = 74.0;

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
        self.mixer_topbar(ui);
        ui.add_space(4.0);
        // Páginas, como las pestañas de arriba de X AIR Edit.
        ui.horizontal(|ui| {
            theme::segmented(ui, |ui| {
                for pg in MixPage::ALL {
                    if theme::segment(ui, self.mixui.page == pg, pg.label(), theme::CYAN, theme::ON_CYAN, pg.help()) {
                        self.mixui.page = pg;
                    }
                }
            });
        });
        ui.add_space(6.0);
        match self.mixui.page {
            MixPage::Mixer => self.mixer_page(ui),
            MixPage::Channel => self.channel_page(ui),
            MixPage::Routing => self.routing_page(ui),
            MixPage::Fx => {
                if let Some(m) = &self.xair {
                    let mut slot = self.fx_slot;
                    egui::ScrollArea::vertical().id_salt("fx_page").show(ui, |ui| theme::card(ui, |ui| strip_ui::fx_ui(ui, m, &mut slot)));
                    self.fx_slot = slot;
                }
            }
            MixPage::Snapshots => self.snapshots_page(ui),
        }
        let ctx = ui.ctx().clone();
        self.mix_confirm_dialog(&ctx);
    }

    /// Barra de arriba: conexión, estado y snapshot cargado.
    fn mixer_topbar(&mut self, ui: &mut egui::Ui) {
        let (chip, col) = self.xr_chip();
        let mut changed = false;
        let mut goto_snaps = false;
        egui::Frame::new()
            .fill(theme::PANEL)
            .stroke(Stroke::new(1.0, theme::LINE))
            .corner_radius(egui::CornerRadius::same(theme::R_FIELD))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    theme::status_dot(ui, &chip, col);
                    ui.add_space(8.0);
                    changed |= ui.checkbox(&mut self.lib.xr18.enabled, "Conectar").changed();
                    let r = ui.add(egui::TextEdit::singleline(&mut self.lib.xr18.ip).desired_width(120.0).hint_text("IP automática"));
                    if r.lost_focus() && r.changed() {
                        changed = true;
                    }
                    if ui.small_button("Buscar").on_hover_text("Vacío = buscarla sola por la red").clicked() {
                        changed = true;
                    }
                    if let Some(m) = &self.xair {
                        if let Some((left, total, bulk, resends, reconnects)) = m.with_state(|s| (s.sync_left, s.sync_total, s.bulk_left, s.resends, s.reconnects)) {
                            if left > 0 && total > 0 {
                                ui.spinner();
                                ui.label(RichText::new(format!("Leyendo la mesa… {}%", 100 - left * 100 / total)).small());
                            } else if bulk > 0 {
                                ui.spinner();
                                ui.label(RichText::new(format!("Enviando… quedan {bulk}")).small());
                            }
                            ui.label(RichText::new(format!("reenvíos {resends} · reconexiones {reconnects}")).monospace().size(10.5).color(theme::MUTED));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let idx = m.get_i32("/-snap/index").filter(|i| (1..=xp::NUM_SNAPS as i32).contains(i));
                            let txt = match idx {
                                Some(i) => {
                                    let name = m.get_str(&xp::snap_name_addr(i as usize)).unwrap_or_default();
                                    format!("Snapshot {i:02} · {}", if name.is_empty() { "(sin nombre)" } else { &name })
                                }
                                None => "Snapshot: —".into(),
                            };
                            if ui
                                .add(egui::Button::new(RichText::new(txt).color(theme::TEXT)).fill(theme::ELEVATED).stroke(Stroke::new(1.0, theme::LINE)))
                                .on_hover_text("Último snapshot cargado o guardado en la mesa. Pulsa para gestionarlos.")
                                .clicked()
                            {
                                goto_snaps = true;
                            }
                        });
                    }
                });
            });
        if changed {
            self.touch();
            self.xr_apply();
        }
        if goto_snaps {
            self.mixui.page = MixPage::Snapshots;
        }
        if self.xr_status() != XStatus::Connected {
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
    }

    // ------------------------------------------------------------------ MEZCLA

    fn mixer_page(&mut self, ui: &mut egui::Ui) {
        let all_views = self.strip_views();
        // Qué tiras se ven
        ui.horizontal(|ui| {
            theme::caps(ui, "Vista");
            theme::segmented(ui, |ui| {
                for v in MixView::ALL {
                    if theme::segment(ui, self.mix_view == v, v.label(), theme::CYAN, theme::ON_CYAN, v.help()) {
                        self.mix_view = v;
                    }
                }
            });
        });
        ui.add_space(4.0);

        let view = self.mix_view;
        let sends = self.mix_sends;
        let mut views: Vec<&StripView> = all_views
            .iter()
            .filter(|s| s.kind != StripKind::Main)
            .filter(|s| match sends {
                Some(sn) => xp::send_count(s.kind) >= sn,
                None => view.shows(s.kind),
            })
            .collect();
        if view == MixView::Dca && sends.is_none() {
            views.clear();
        }
        let main = all_views.iter().find(|s| s.kind == StripKind::Main);

        // Alto disponible para las tiras: lo que queda menos la barra de envíos y los DCA.
        let reserve = 60.0 + if self.mix_view.shows_dca() { 120.0 } else { 0.0 };
        let strip_h = (ui.available_height() - reserve).clamp(300.0, 640.0);
        let fader_h = strip_h - 170.0;

        let mut out = StripOut::default();
        let sel = self.mix_sel;
        let main_w = STRIP_W + 12.0;
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - main_w - 8.0).max(STRIP_W);
            ui.allocate_ui(egui::vec2(w, strip_h + 6.0), |ui| {
                egui::ScrollArea::horizontal().id_salt("mix_strips").auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        let mut prev: Option<StripKind> = None;
                        for v in &views {
                            if prev.is_some_and(|p| p != v.kind && !(p == StripKind::FxReturn && v.kind == StripKind::FxReturn)) {
                                ui.add_space(8.0);
                            }
                            prev = Some(v.kind);
                            draw_strip(ui, v, sends, sel == Some((v.kind, v.n)), strip_h, fader_h, &mut out);
                        }
                        if views.is_empty() {
                            ui.label(RichText::new("Esta vista solo tiene los DCA (abajo).").color(theme::MUTED));
                        }
                    });
                });
            });
            if let Some(mv) = main {
                // El principal siempre a la vista, a la derecha, como en X AIR Edit.
                let shown = if sends.is_some() { None } else { Some(mv) };
                match shown {
                    Some(mv) => draw_strip(ui, mv, None, sel == Some((mv.kind, mv.n)), strip_h, fader_h, &mut out),
                    None => {
                        ui.allocate_ui(egui::vec2(main_w, strip_h), |ui| {
                            ui.label(RichText::new("Con envíos en los faders, el principal se oculta.").small().color(theme::MUTED));
                        });
                    }
                }
            }
        });
        if let Some(m) = &self.xair {
            for (a, v) in out.sets {
                m.set_f32(&a, v);
            }
            for (a, v) in out.ints {
                m.set_i32(&a, v);
            }
        }
        if let Some(s) = out.select {
            self.mix_sel = Some(s);
        }
        if let Some(s) = out.open {
            self.mix_sel = Some(s);
            self.mixui.page = MixPage::Channel;
        }

        // Barra de «envíos en los faders», como la fila de abajo de X AIR Edit.
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            theme::caps(ui, "Faders de");
            theme::segmented(ui, |ui| {
                if theme::segment(ui, self.mix_sends.is_none(), "Main LR", theme::AMBER, theme::ON_AMBER, "Los faders mueven el volumen de cada tira a la salida principal") {
                    self.mix_sends = None;
                }
                for sn in 1..=(xp::NUM_BUS + xp::NUM_FX) {
                    let (kind, n) = if sn <= xp::NUM_BUS { (StripKind::Bus, sn) } else { (StripKind::FxSend, sn - xp::NUM_BUS) };
                    let txt = if sn <= xp::NUM_BUS { format!("Bus {sn}") } else { format!("FX {}", sn - xp::NUM_BUS) };
                    let tip = format!("Los faders mueven lo que manda cada canal a {txt} (envíos en los faders)");
                    let custom = all_views.iter().find(|v| v.kind == kind && v.n == n).map(|v| v.name.trim().to_string()).filter(|n| !n.is_empty());
                    let shown = match &custom {
                        Some(name) => format!("{name} · {txt}"),
                        None => txt.clone(),
                    };
                    let clicked = theme::segment(ui, self.mix_sends == Some(sn), &shown, theme::VIOLET, theme::ON_CYAN, &tip);
                    if clicked {
                        self.mix_sends = Some(sn);
                    }
                }
            });
        });
        if self.mix_view.shows_dca() {
            ui.add_space(4.0);
            self.dca_row(ui);
        }
    }

    // ------------------------------------------------------------------ CANAL

    fn channel_page(&mut self, ui: &mut egui::Ui) {
        let names: Vec<(StripKind, usize, String)> = self.strip_views().into_iter().map(|v| (v.kind, v.n, if v.name.is_empty() { v.label } else { v.name })).collect();
        let sel = self.mix_sel.unwrap_or((StripKind::Channel, 1));
        egui::ScrollArea::horizontal().id_salt("chan_pick").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (k, n, name) in &names {
                    let on = sel == (*k, *n);
                    let short = match k {
                        StripKind::Channel => format!("{n:02}"),
                        StripKind::AuxReturn => "Aux".into(),
                        StripKind::FxReturn => format!("Rtn{n}"),
                        StripKind::Bus => format!("Bus{n}"),
                        StripKind::FxSend => format!("FX{n}"),
                        StripKind::Main => "LR".into(),
                    };
                    let b = egui::Button::new(RichText::new(&short).size(11.0).strong().color(if on { theme::ON_CYAN } else { theme::TEXT }))
                        .fill(if on { theme::CYAN } else { theme::ELEVATED })
                        .min_size(egui::vec2(38.0, 26.0));
                    if ui.add(b).on_hover_text(name).clicked() {
                        self.mix_sel = Some((*k, *n));
                    }
                }
            });
        });
        ui.add_space(4.0);
        self.strip_detail(ui);
    }

    // ------------------------------------------------------------------ RUTEO

    fn routing_page(&mut self, ui: &mut egui::Ui) {
        let Some(m) = &self.xair else { return };
        let connected = m.status() == XStatus::Connected;
        let mut ask_copy = false;
        egui::ScrollArea::vertical().id_salt("routing").show(ui, |ui| {
            ui.label(
                RichText::new("Qué llega a cada canal de la mesa y qué sale por cada salida. Los cambios van directos a la mesa.")
                    .color(theme::MUTED),
            );
            ui.add_space(4.0);
            ui.horizontal_top(|ui| {
                theme::card(ui, |ui| ui.vertical(|ui| {
                    theme::caps(ui, "Entrada de cada canal");
                    egui::Grid::new("insrc").num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
                        for n in 1..=xp::NUM_CH {
                            let name = m.get_str(&format!("/ch/{n:02}/config/name")).unwrap_or_default();
                            ui.label(RichText::new(format!("Ch {n:02}")).monospace());
                            ui.label(RichText::new(name).color(theme::MUTED));
                            src_combo(ui, m, &format!("/ch/{n:02}/config/insrc"), xp::INSRC_COUNT, xp::insrc_label);
                            ui.end_row();
                        }
                    });
                }));
                theme::card(ui, |ui| ui.vertical(|ui| {
                    theme::caps(ui, "Salidas USB (al ordenador)");
                    egui::Grid::new("usbsrc").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                        for n in 1..=xp::NUM_USB {
                            ui.label(RichText::new(format!("USB {n:02}")).monospace());
                            src_combo(ui, m, &format!("/routing/usb/{n:02}"), xp::OUT_SRC_COUNT, xp::out_src_label);
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    if ui
                        .add_enabled(connected, egui::Button::new("USB 1–16 = entradas de los canales 1–16"))
                        .on_hover_text("Cada salida USB N lleva la misma entrada física que el canal N. Útil si tienes el cableado cruzado: así lo que grabas sale en el mismo orden que los canales.")
                        .clicked()
                    {
                        ask_copy = true;
                    }
                }));
                theme::card(ui, |ui| ui.vertical(|ui| {
                    theme::caps(ui, "Salidas Aux (traseras)");
                    egui::Grid::new("auxsrc").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                        for n in 1..=xp::NUM_AUX_OUT {
                            ui.label(RichText::new(format!("Aux {n}")).monospace());
                            src_combo(ui, m, &format!("/routing/aux/{n:02}"), xp::OUT_SRC_COUNT, xp::out_src_label);
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.set_max_width(240.0);
                    ui.label(
                        RichText::new("Las listas de fuentes siguen el protocolo de las X AIR. Si algo no coincide con X AIR Edit, fíate de X AIR Edit y avísame.")
                            .small()
                            .color(theme::MUTED),
                    );
                }));
            });
        });
        if ask_copy {
            self.mixui.confirm = Some(MixConfirm::UsbFromInputs);
        }
    }

    // ------------------------------------------------------------------ SNAPSHOTS

    fn snapshots_page(&mut self, ui: &mut egui::Ui) {
        let Some(m) = &self.xair else { return };
        let connected = m.status() == XStatus::Connected;
        let names: Vec<String> = (1..=xp::NUM_SNAPS).map(|n| m.get_str(&xp::snap_name_addr(n)).unwrap_or_default()).collect();
        let current = m.get_i32("/-snap/index").filter(|i| (1..=xp::NUM_SNAPS as i32).contains(i)).map(|i| i as usize);
        let live_playing = self.in_live() && self.is_playing();
        let mut ask: Option<MixConfirm> = None;
        let mut rename: Option<(usize, String)> = None;
        let mut refresh = false;
        let sel = self.mixui.snap_sel.clamp(1, xp::NUM_SNAPS);
        if self.mixui.name_for != sel {
            self.mixui.name_for = sel;
            self.mixui.name_buf = names[sel - 1].clone();
        }

        ui.horizontal_top(|ui| {
            // Lista de huecos
            theme::card(ui, |ui| ui.vertical(|ui| {
                ui.set_width(340.0);
                ui.horizontal(|ui| {
                    theme::caps(ui, "Snapshots de la mesa");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(format!("{} Releer", crate::icons::ARROW_CLOCKWISE)).on_hover_text("Vuelve a leer los nombres de la mesa").clicked() {
                            refresh = true;
                        }
                    });
                });
                let used = names.iter().filter(|n| !n.is_empty()).count();
                ui.label(RichText::new(format!("{used} guardados de {}", xp::NUM_SNAPS)).small().color(theme::MUTED));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().id_salt("snaps").max_height(ui.available_height() - 10.0).show(ui, |ui| {
                    for n in 1..=xp::NUM_SNAPS {
                        let name = &names[n - 1];
                        let is_sel = sel == n;
                        let is_cur = current == Some(n);
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
                        let p = ui.painter();
                        if is_sel {
                            p.rect_filled(rect, 4.0, theme::ELEVATED);
                            p.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())), 1.0, theme::CYAN);
                        } else if resp.hovered() {
                            p.rect_filled(rect, 4.0, theme::ELEVATED.gamma_multiply(0.6));
                        }
                        let y = rect.center().y;
                        p.text(egui::pos2(rect.left() + 10.0, y), egui::Align2::LEFT_CENTER, format!("{n:02}"), egui::FontId::monospace(12.0), theme::MUTED);
                        let (txt, col) = if name.is_empty() { ("— vacío —".to_string(), theme::LINE) } else { (name.clone(), theme::TEXT) };
                        p.text(egui::pos2(rect.left() + 42.0, y), egui::Align2::LEFT_CENTER, txt, egui::FontId::proportional(13.0), col);
                        if is_cur {
                            p.text(egui::pos2(rect.right() - 8.0, y), egui::Align2::RIGHT_CENTER, "● cargado", egui::FontId::proportional(11.0), theme::OK);
                        }
                        if resp.clicked() {
                            self.mixui.snap_sel = n;
                        }
                        if resp.double_clicked() && !name.is_empty() && connected && !live_playing {
                            ask = Some(MixConfirm::Load(n));
                        }
                    }
                });
            }));

            // Acciones del hueco elegido
            theme::card(ui, |ui| ui.vertical(|ui| {
                ui.set_min_width(380.0);
                let name = &names[sel - 1];
                let empty = name.is_empty();
                ui.label(theme::display_text(format!("Hueco {sel:02}"), 20.0));
                ui.label(RichText::new(if empty { "Vacío".to_string() } else { format!("«{name}»") }).color(theme::MUTED));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("Nombre");
                    ui.add(egui::TextEdit::singleline(&mut self.mixui.name_buf).char_limit(32).desired_width(220.0).hint_text(format!("Snapshot {sel}")));
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let r = ui.add_enabled(connected && !empty && !live_playing, egui::Button::new(RichText::new("Cargar").strong()).min_size(egui::vec2(90.0, 30.0)));
                    let r = if live_playing { r.on_disabled_hover_text("No se cargan snapshots mientras suena el directo") } else { r };
                    if r.on_hover_text("Pone toda la mesa como está guardado en este snapshot").clicked() {
                        ask = Some(MixConfirm::Load(sel));
                    }
                    let save_txt = if empty { "Guardar aquí el estado actual" } else { "Sobrescribir con el estado actual" };
                    if ui
                        .add_enabled(connected, egui::Button::new(RichText::new(save_txt).color(theme::ON_AMBER).strong()).fill(theme::AMBER).min_size(egui::vec2(0.0, 30.0)))
                        .clicked()
                    {
                        let nm = if self.mixui.name_buf.trim().is_empty() { format!("Snapshot {sel}") } else { self.mixui.name_buf.trim().to_string() };
                        if empty {
                            // Hueco vacío: no se pierde nada, no hace falta preguntar.
                            m.snap_save(sel, &nm);
                        } else {
                            ask = Some(MixConfirm::Save(sel, nm));
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let new_name = self.mixui.name_buf.trim().to_string();
                    if ui.add_enabled(connected && !empty && !new_name.is_empty() && new_name != *name, egui::Button::new("Renombrar")).clicked() {
                        rename = Some((sel, new_name));
                    }
                    if ui.add_enabled(connected && !empty, egui::Button::new(RichText::new("Borrar").color(theme::DANGER))).clicked() {
                        ask = Some(MixConfirm::Delete(sel));
                    }
                    if let Some(free) = names.iter().position(|n| n.is_empty()).map(|i| i + 1) {
                        if ui
                            .add_enabled(connected, egui::Button::new(format!("Guardar como nuevo (hueco {free:02})")))
                            .on_hover_text("Guarda el estado actual en el primer hueco libre, sin tocar los demás")
                            .clicked()
                        {
                            // El nombre escrito, si es nuevo; si no, uno por defecto.
                            let typed = self.mixui.name_buf.trim();
                            let nm = if !typed.is_empty() && typed != name.as_str() { typed.to_string() } else { format!("Snapshot {free}") };
                            m.snap_save(free, &nm);
                            self.mixui.snap_sel = free;
                        }
                    }
                });
                ui.add_space(10.0);
                ui.label(
                    RichText::new(
                        "Un snapshot guarda toda la mesa: faders, mutes, ecualización, dinámica, efectos y ruteo. \
                         Cargar uno cambia todo lo que está sonando. Doble clic en la lista = cargar.",
                    )
                    .small()
                    .color(theme::MUTED),
                );
                if !connected {
                    ui.colored_label(theme::AMBER, "La mesa no está conectada.");
                }
            }));
        });
        if refresh {
            m.query(xp::snap_addresses());
        }
        if let Some((n, nm)) = rename {
            m.snap_rename(n, &nm);
        }
        if ask.is_some() {
            self.mixui.confirm = ask;
        }
    }

    /// Ventana de confirmación de lo que no se puede deshacer en la mesa.
    fn mix_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = self.mixui.confirm.clone() else { return };
        let Some(m) = &self.xair else {
            self.mixui.confirm = None;
            return;
        };
        let snap_name = |n: usize| m.get_str(&xp::snap_name_addr(n)).unwrap_or_default();
        let (title, body, ok) = match &c {
            MixConfirm::Load(n) => (
                "Cargar snapshot".to_string(),
                format!("¿Cargar el snapshot {n:02} «{}»? Toda la mesa pasará a como está guardado (faders, ruteo, efectos…).", snap_name(*n)),
                "Cargar",
            ),
            MixConfirm::Save(n, nm) => (
                "Sobrescribir snapshot".to_string(),
                format!("¿Sobrescribir el snapshot {n:02} «{}» con el estado actual de la mesa (se llamará «{nm}»)? Lo que tenía guardado se pierde.", snap_name(*n)),
                "Sobrescribir",
            ),
            MixConfirm::Delete(n) => ("Borrar snapshot".to_string(), format!("¿Borrar el snapshot {n:02} «{}»? No se puede deshacer.", snap_name(*n)), "Borrar"),
            MixConfirm::UsbFromInputs => (
                "Ruteo USB".to_string(),
                "Las salidas USB 1–16 pasarán a llevar la misma entrada física que los canales 1–16. Las USB 17 y 18 no cambian.".to_string(),
                "Cambiar",
            ),
        };
        let mut close = false;
        let mut accept = false;
        egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(body);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new(ok).strong().color(theme::AMBER)).clicked() {
                    accept = true;
                }
                if ui.button("Cancelar").clicked() {
                    close = true;
                }
            });
        });
        if accept {
            match c {
                MixConfirm::Load(n) => m.snap_load(n),
                MixConfirm::Save(n, nm) => m.snap_save(n, &nm),
                MixConfirm::Delete(n) => m.snap_delete(n),
                MixConfirm::UsbFromInputs => {
                    let items: Vec<(String, stagedeck_xair::Arg)> = (1..=xp::NUM_CH)
                        .filter_map(|n| {
                            let src = m.get_i32(&format!("/ch/{n:02}/config/insrc"))?;
                            // Entradas analógicas y Aux tienen el mismo número en las dos listas; una fuente USB no se puede mandar al USB.
                            (0..=17).contains(&src).then(|| (format!("/routing/usb/{n:02}"), stagedeck_xair::Arg::I(src)))
                        })
                        .collect();
                    m.apply(items);
                }
            }
            close = true;
        }
        if close {
            self.mixui.confirm = None;
        }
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
                        if r.double_clicked() || xw::alt_click(ui, &r) {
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

// ------------------------------------------------------------------ páginas y estado de la pestaña

/// Páginas de la pestaña Mesa (como las pestañas de arriba de X AIR Edit).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MixPage {
    Mixer,
    Channel,
    Routing,
    Fx,
    Snapshots,
}

impl MixPage {
    pub const ALL: [MixPage; 5] = [MixPage::Mixer, MixPage::Channel, MixPage::Routing, MixPage::Fx, MixPage::Snapshots];

    pub fn label(self) -> &'static str {
        match self {
            MixPage::Mixer => "Mezcla",
            MixPage::Channel => "Canal",
            MixPage::Routing => "Ruteo",
            MixPage::Fx => "Efectos",
            MixPage::Snapshots => "Snapshots",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            MixPage::Mixer => "Todas las tiras con sus faders, mutes y medidores",
            MixPage::Channel => "Una tira en detalle: previo, puerta, ecualizador, compresor, envíos…",
            MixPage::Routing => "Qué entra en cada canal y qué sale por USB y por las salidas Aux",
            MixPage::Fx => "Los cuatro procesadores de efectos",
            MixPage::Snapshots => "Cargar, guardar, renombrar y borrar los snapshots de la mesa",
        }
    }
}

/// Acciones de la mesa que se confirman antes.
#[derive(Clone, Debug, PartialEq)]
pub enum MixConfirm {
    Load(usize),
    Save(usize, String),
    Delete(usize),
    UsbFromInputs,
}

pub struct MixUi {
    pub page: MixPage,
    pub snap_sel: usize,
    pub name_buf: String,
    /// Hueco al que corresponde `name_buf` (para rellenarlo al cambiar de hueco).
    pub name_for: usize,
    pub confirm: Option<MixConfirm>,
}

impl Default for MixUi {
    fn default() -> Self {
        Self { page: MixPage::Mixer, snap_sel: 1, name_buf: String::new(), name_for: 0, confirm: None }
    }
}

/// Lo que piden las tiras en este fotograma (se aplica después, fuera del préstamo del estado).
#[derive(Default)]
struct StripOut {
    sets: Vec<(String, f32)>,
    ints: Vec<(String, i32)>,
    select: Option<(StripKind, usize)>,
    open: Option<(StripKind, usize)>,
}

/// Una tira de la mezcla al estilo de X AIR Edit: número, panorama, MUTE, fader con medidor, dB y
/// el nombre en su color abajo.
fn draw_strip(ui: &mut egui::Ui, v: &StripView, sends: Option<usize>, selected: bool, h: f32, fader_h: f32, out: &mut StripOut) {
    let b = xp::base(v.kind, v.n);
    let is_main = v.kind == StripKind::Main;
    let accent = match sends {
        Some(_) => theme::VIOLET,
        None if is_main => theme::AMBER,
        None => theme::CYAN,
    };
    let frame = egui::Frame::new()
        .fill(if selected { xw::STRIP_SEL } else { xw::STRIP_BG })
        .stroke(Stroke::new(1.0, if selected { theme::CYAN } else if is_main { theme::AMBER.gamma_multiply(0.4) } else { Color32::from_gray(38) }))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(4, 6));
    // Sin zona de clic encima de la tira: taparía el MUTE y el mando (se elige con el nombre de abajo).
    frame.show(ui, |ui| {
        ui.set_width(STRIP_W - 8.0);
        ui.set_height(h - 12.0);
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.vertical_centered(|ui| {
            let num = match v.kind {
                StripKind::Channel => format!("{:02}", v.n),
                StripKind::AuxReturn => "AUX".into(),
                StripKind::FxReturn => format!("FX{} RTN", v.n),
                StripKind::Bus => format!("BUS {}", v.n),
                StripKind::FxSend => format!("FX{} SND", v.n),
                StripKind::Main => "MAIN LR".into(),
            };
            ui.label(RichText::new(num).monospace().size(10.5).color(theme::MUTED));
            // Panorama
            match v.pan.or((!is_main).then_some(0.5)) {
                Some(p) => {
                    let mut pv = p;
                    if xw::knob(ui, &mut pv, 34.0, true, 0.5, accent).on_hover_text(format!("{} · {} = centro", pan_text(pv), xw::RESET_HINT)).changed() {
                        out.sets.push((format!("{b}/mix/pan"), pv));
                    }
                    ui.label(RichText::new(pan_text(pv)).monospace().size(9.0).color(theme::MUTED));
                }
                None => {
                    ui.allocate_exact_size(egui::vec2(34.0, 34.0 + 5.0 + 14.0), Sense::hover());
                }
            }
            // Mute
            let muted = !v.on;
            if xw::mix_button(ui, "MUTE", muted, xw::MUTE_ON, STRIP_W - 16.0).clicked() {
                out.ints.push((format!("{b}/mix/on"), if muted { 1 } else { 0 }));
            }
            // Fader y medidor
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let mut fv = v.fader;
                let r = xw::fader(ui, &mut fv, egui::vec2(STRIP_W - 24.0, fader_h), accent);
                if r.changed() {
                    let fa = match sends {
                        Some(sn) => format!("{b}/mix/{sn:02}/level"),
                        None => format!("{b}/mix/fader"),
                    };
                    out.sets.push((fa, fv));
                }
                xw::meter(ui, v.meter_db, egui::vec2(7.0, fader_h - 20.0));
            });
            ui.label(RichText::new(xw::db_text(v.fader)).monospace().size(11.0).color(if sends.is_some() { theme::VIOLET } else { theme::TEXT }));
            let r = xw::scribble(ui, STRIP_W - 10.0, &v.name, &v.label, scribble_color(v), selected)
                .on_hover_text("Clic: elegir · doble clic: abrir en «Canal»");
            if r.clicked() {
                out.select = Some((v.kind, v.n));
            }
            if r.double_clicked() {
                out.open = Some((v.kind, v.n));
            }
        });
    });
}

fn scribble_color(v: &StripView) -> Color32 {
    if v.color == 0 && v.kind == StripKind::Bus {
        theme::VIOLET
    } else {
        strip_color(v.color)
    }
}

fn pan_text(p: f32) -> String {
    let x = ((p - 0.5) * 200.0).round() as i32;
    match x {
        0 => "C".into(),
        x if x < 0 => format!("L{}", -x),
        x => format!("R{x}"),
    }
}

/// Desplegable de una fuente (enumeración entera) que escribe directamente en la mesa.
fn src_combo(ui: &mut egui::Ui, m: &XMixer, addr: &str, count: i32, label: fn(i32) -> String) {
    let cur = m.get_i32(addr);
    let mut sel = cur.unwrap_or(-1);
    let text = match cur {
        Some(v) => label(v),
        None => "…".into(),
    };
    egui::ComboBox::from_id_salt(addr).selected_text(text).width(120.0).height(400.0).show_ui(ui, |ui| {
        for i in 0..count {
            ui.selectable_value(&mut sel, i, label(i));
        }
    });
    if Some(sel) != cur && sel >= 0 {
        m.set_i32(addr, sel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_del_panorama() {
        assert_eq!(pan_text(0.5), "C");
        assert_eq!(pan_text(0.0), "L100");
        assert_eq!(pan_text(1.0), "R100");
        assert_eq!(pan_text(0.75), "R50");
    }
}
