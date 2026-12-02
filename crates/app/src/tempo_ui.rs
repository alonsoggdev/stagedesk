//! Editor de la automatización de tempo de una canción.

use crate::theme;
use eframe::egui::{self, RichText};
use stagedeck_project::{Song, TempoPoint};

/// «compás 12 · tiempo 3» para una posición en tiempos.
pub fn bar_label(beat: f64, beats_per_bar: f64) -> String {
    let bpb = beats_per_bar.max(1.0);
    let bar = (beat / bpb).floor();
    let b = beat - bar * bpb;
    format!("compás {} · tiempo {:.2}", bar as i64 + 1, b + 1.0)
}

/// «128→134 bpm» o «140 bpm»: el tempo de inicio y, si cambia, el del final.
pub fn bpm_range(s: &Song) -> String {
    match s.tempo.last() {
        Some(last) if (last.bpm - s.bpm).abs() >= 0.5 => format!("{:.0}→{:.0} bpm", s.bpm, last.bpm),
        _ => format!("{:.0} bpm", s.bpm),
    }
}

pub fn tempo_editor(ui: &mut egui::Ui, s: &mut Song, pos_beat: f64) {
    let bpb = s.beats_per_bar.max(1) as f64;
    ui.horizontal(|ui| {
        theme::caps(ui, "Tempo");
        if theme::primary(ui, "+ Cambio aquí").on_hover_text("En el tiempo más cercano al cabezal").clicked() {
            let beat = pos_beat.round().max(1.0);
            let map = s.tempo_map();
            let bpm = map.bpm_at_beat(beat);
            s.tempo.push(TempoPoint { beat, bpm: bpm.round(), ramp: false });
            s.tempo.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        }
        if !s.tempo.is_empty() && theme::ghost(ui, "Volver al tempo original").clicked() {
            s.tempo.clear();
        }
    });
    if s.tempo.is_empty() {
        ui.label(
            RichText::new(format!(
                "La canción suena a {:.1} bpm, sin cambios. Pon el cabezal donde quieras cambiar y pulsa «Cambio de tempo aquí».",
                s.bpm
            ))
            .weak(),
        );
        return;
    }
    let mut rm = None;
    egui::Grid::new("tempo").num_columns(5).spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
        for h in ["Desde", "", "Tempo", "Rampa", ""] {
            ui.label(RichText::new(h.to_uppercase()).size(10.0).strong().color(theme::MUTED));
        }
        ui.end_row();
        for (i, p) in s.tempo.iter_mut().enumerate() {
            ui.add(egui::DragValue::new(&mut p.beat).range(0.0..=100000.0).speed(0.25).suffix(" tiempos"));
            ui.label(RichText::new(bar_label(p.beat, bpb)).weak());
            ui.add(egui::DragValue::new(&mut p.bpm).range(20.0..=300.0).speed(0.1).suffix(" bpm"));
            theme::switch(ui, &mut p.ramp).on_hover_text(
                "Activada: el tempo cambia poco a poco desde el punto anterior hasta este. Desactivada: cambia de golpe.",
            );
            if theme::icon_button(ui, crate::icons::X, false, theme::DANGER, "Quitar este cambio de tempo").clicked() {
                rm = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = rm {
        s.tempo.remove(i);
    }
    ui.label(
        RichText::new(
            "Las pistas con «Sigue tempo» se estiran sin cambiar el tono (el cálculo tarda unos segundos al cambiar). El clic siempre sigue el tempo.",
        )
        .weak()
        .small(),
    );
}
