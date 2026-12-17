//! Pruebas de la interfaz sin ventana: se dibujan fotogramas de verdad con egui (sin pantalla) por todas
//! las pantallas, para cazar bloqueos, pánicos y consumos de memoria descontrolados.

use super::*;
use std::sync::mpsc;

struct H {
    app: App,
    ctx: egui::Context,
    t: f64,
    size: egui::Vec2,
}

impl H {
    fn new() -> Self {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        eprintln!("[ui] creando la app");
        let app = App::new(ctx.clone());
        eprintln!("[ui] app creada");
        H { app, ctx, t: 0.0, size: egui::vec2(1280.0, 800.0) }
    }

    /// Dibuja `n` fotogramas (con la lógica entre medias) y comprueba que ninguno tarde de más.
    fn frames(&mut self, n: usize, what: &str) {
        eprintln!("[ui] {what} ({n} fotogramas)");
        for _ in 0..n {
            let t0 = Instant::now();
            self.t += 1.0 / 30.0;
            self.app.tick(&self.ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.t),
                ..Default::default()
            };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| app.draw(ui));
            out.textures_delta.clear();
            let ms = t0.elapsed().as_millis();
            assert!(ms < 3000, "un fotograma tardó {ms} ms en «{what}»");
        }
    }

    fn wait_for(&mut self, what: &str, secs: u64, f: impl Fn(&App) -> bool) {
        let t0 = Instant::now();
        while !f(&self.app) {
            assert!(t0.elapsed() < Duration::from_secs(secs), "tiempo agotado esperando: {what}");
            self.frames(1, what);
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

#[test]
fn la_interfaz_se_dibuja_en_todas_las_pantallas_sin_bloquearse() {
    let tmp = std::env::temp_dir().join(format!("sd-uitest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::env::set_var("USERPROFILE", &tmp);
    std::env::set_var("HOME", &tmp);

    let (tx, rx) = mpsc::channel();
    let tmp2 = tmp.clone();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(move || {
            let mut h = H::new();
            // 1. Arranque con la biblioteca vacía, en tres tamaños de ventana.
            h.frames(40, "arranque");
            h.size = egui::vec2(900.0, 560.0);
            h.frames(10, "ventana pequeña");
            h.size = egui::vec2(2560.0, 1440.0);
            h.frames(10, "ventana grande");
            h.size = egui::vec2(1280.0, 800.0);

            // 2. Una canción con audio, tempo y secciones.
            let stems = tmp2.join("stems");
            stagedeck_engine::testgen::generate(&stems, 120.0, 12.0, 48_000).unwrap();
            let id = h.app.lib.add_song(Song { name: "Prueba".into(), bpm: 120.0, ..Default::default() });
            {
                let s = h.app.lib.song_mut(id).unwrap();
                for f in ["1-bombo.wav", "4-sintes.wav"] {
                    let p = stems.join(f);
                    let info = wavio::probe(&p).unwrap();
                    s.add_track(p.display().to_string().replace('\\', "/"), info.channels);
                }
                s.sections.push(Section { name: "Estribillo".into(), beat: 8.0, ..Default::default() });
                s.tempo.push(stagedeck_project::TempoPoint { beat: 8.0, bpm: 100.0, ramp: true });
            }
            h.app.select(Some(id));
            h.app.touch();
            h.frames(5, "canción cargándose");
            if h.app.engine.is_some() {
                h.wait_for("la canción cargada y estirada", 60, |a| a.need_sync.is_none() && a.pending.is_empty() && a.stretch_pending.is_empty());
            }
            h.frames(30, "pestaña pistas con audio");
            h.app.tab = Tab::Arreglo;
            h.frames(30, "pestaña arreglo");
            h.app.arr.ppb = 40.0;
            h.frames(10, "arreglo con zoom");
            h.app.tab = Tab::Pistas;

            // 3. Ventanas auxiliares.
            h.app.show_audio = true;
            h.app.show_midi = true;
            h.app.show_mcp = true;
            h.app.upd.show = true;
            h.frames(20, "ventanas auxiliares");
            h.app.show_audio = false;
            h.app.show_midi = false;
            h.app.show_mcp = false;
            h.app.upd.show = false;

            // 4. Setlists y directo.
            let id2 = h.app.lib.add_song(Song { name: "Segunda".into(), bpm: 120.0, ..Default::default() });
            let sl = h.app.lib.add_setlist(stagedeck_project::Setlist {
                name: "Set".into(),
                items: vec![
                    stagedeck_project::SetItem { song_id: id, after_song: stagedeck_project::AfterSong::Continue, guide: None },
                    { let mut g = stagedeck_project::SetItem::new_guide("Bis"); if let Some(x) = g.guide.as_mut() { x.bars = 2; x.bpm = 120.0; } g },
                    stagedeck_project::SetItem::new(id2),
                ],
                ..Default::default()
            });
            h.app.selected_set = Some(sl);
            h.app.bank_tab = BankTab::Sets;
            h.frames(20, "editor de setlists");
            h.app.bank_tab = BankTab::Songs;
            if h.app.engine.is_some() {
                h.app.enter_live(sl, 0, false, None);
                h.wait_for("el directo cargado", 90, |a| a.live.as_ref().map(|l| l.loaded && l.want.is_none()).unwrap_or(false));
                h.frames(30, "pantalla de directo");

                // Grabar con una entrada que no existe, a mitad de directo: el directo ni se entera.
                h.app.live_play_pause();
                h.frames(10, "directo sonando");
                let (sh, p0, bad0) = {
                    let e = h.app.engine.as_ref().unwrap();
                    (e.shared.clone(), e.shared.pos.load(Relaxed), e.shared.late.load(Relaxed) + e.shared.errors.load(Relaxed) + e.shared.over_budget.load(Relaxed))
                };
                assert!(h.app.is_playing(), "el directo debe estar sonando");
                h.app.lib.audio.record_device = "no-existe-esta-entrada-xyz".into();
                let t_rec = Instant::now();
                h.app.rec_start_in(tmp2.join("grabaciones"), "Set");
                assert!(t_rec.elapsed() < Duration::from_millis(500), "empezar a grabar no puede frenar la interfaz");
                assert!(h.app.rec_active());
                h.wait_for("el grabador falla y se recoge", 20, |a| !a.rec_active());
                let aviso = h.app.notice.clone().unwrap_or_default();
                assert!(aviso.contains("No se pudo grabar") && aviso.contains("el directo sigue") || aviso.contains("El directo sigue"), "aviso: {aviso}");
                h.frames(20, "directo tras el fallo de grabación");
                assert!(h.app.in_live() && h.app.is_playing(), "el directo sigue sonando tras fallar la grabación");
                assert!(sh.pos.load(Relaxed) > p0, "la reproducción avanza");
                let bad1 = sh.late.load(Relaxed) + sh.errors.load(Relaxed) + sh.over_budget.load(Relaxed);
                assert_eq!(bad1, bad0, "la grabación fallida no provoca incidencias de audio");
                // Pedir parar con el diálogo abierto y sin grabación no hace nada raro.
                h.app.rec_confirm = true;
                h.frames(5, "diálogo de parada sin grabación");
                assert!(!h.app.rec_confirm);
                // Con una entrada real (STAGEDECK_TEST_REC_DEVICE=UMC, por ejemplo): se graba de verdad con el directo sonando.
                if let Some(dev) = std::env::var("STAGEDECK_TEST_REC_DEVICE").ok().filter(|d| !d.is_empty()) {
                    h.app.lib.audio.record_device = dev;
                    h.app.notice = None;
                    let bad_a = sh.late.load(Relaxed) + sh.errors.load(Relaxed) + sh.over_budget.load(Relaxed);
                    h.app.rec_start_in(tmp2.join("grabaciones"), "Set");
                    h.wait_for("la grabación empieza", 20, |a| a.rec_view().map(|v| v.state == stagedeck_engine::recorder::State::Recording).unwrap_or(false));
                    let t = Instant::now();
                    while t.elapsed() < Duration::from_secs(4) {
                        h.frames(1, "grabando con el directo");
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    assert!(h.app.rec_view().unwrap().secs > 2.0, "se está grabando");
                    // Salir del directo no corta la grabación.
                    h.app.exit_live();
                    h.frames(5, "fuera del directo, grabando");
                    assert!(h.app.rec_active(), "salir del directo no para la grabación");
                    h.app.rec.as_ref().unwrap().request_stop();
                    h.wait_for("la grabación se cierra", 20, |a| !a.rec_active());
                    let aviso = h.app.notice.clone().unwrap_or_default();
                    assert!(aviso.contains("Grabación guardada"), "aviso: {aviso}");
                    let dir = tmp2.join("grabaciones").join("Set");
                    let wavs: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().extension().map(|x| x == "wav").unwrap_or(false)).collect();
                    assert!(!wavs.is_empty(), "hay archivos WAV en {}", dir.display());
                    let n0 = std::fs::metadata(wavs[0].path()).unwrap().len() / 3; // 24 bits mono
                    assert!(n0 > 48_000 * 3, "dura más de 3 s: {n0}");
                    let bad_b = sh.late.load(Relaxed) + sh.errors.load(Relaxed) + sh.over_budget.load(Relaxed);
                    assert_eq!(bad_a, bad_b, "grabar de verdad no provoca incidencias en la reproducción");
                    eprintln!("[ui] grabación real OK: {} archivos, {} fotogramas", wavs.len(), n0);
                    h.app.enter_live(sl, 0, false, None);
                    h.wait_for("el directo cargado otra vez", 90, |a| a.live.as_ref().map(|l| l.loaded && l.want.is_none()).unwrap_or(false));
                }
                h.app.live_play_pause();
                h.app.lib.audio.record_device.clear();
                h.app.notice = None;
                h.app.exit_live();
                h.frames(10, "salida del directo");
            }

            // 5. Mesa.
            h.app.mode = Mode::Mixer;
            h.frames(20, "pantalla de la mesa");
            for t in [strip_ui::StripTab::Preamp, strip_ui::StripTab::Gate, strip_ui::StripTab::Dyn, strip_ui::StripTab::Eq, strip_ui::StripTab::Sends, strip_ui::StripTab::Config, strip_ui::StripTab::Fx] {
                h.app.strip_tab = t;
                h.frames(8, "detalle de tira");
            }
            h.app.mix_sel = Some((StripKind::Bus, 2));
            h.frames(8, "detalle de bus");
            h.app.mix_sel = Some((StripKind::Main, 1));
            h.frames(8, "detalle del principal");
            for v in mixer_ui::MixView::ALL {
                h.app.mix_view = v;
                h.frames(6, "vista de la mesa");
            }
            h.app.mix_sends = Some(2);
            h.frames(6, "envíos en los faders");
            h.app.mix_sends = None;
            for pg in mixer_ui::MixPage::ALL {
                h.app.mixui.page = pg;
                h.frames(8, "página de la mesa");
            }
            for c in [mixer_ui::MixConfirm::Load(1), mixer_ui::MixConfirm::Save(2, "x".into()), mixer_ui::MixConfirm::Delete(3), mixer_ui::MixConfirm::UsbFromInputs] {
                h.app.mixui.confirm = Some(c);
                h.frames(4, "confirmación de la mesa");
            }
            h.app.mixui.confirm = None;
            h.app.mixui.page = mixer_ui::MixPage::Mixer;
            h.app.mix_view = mixer_ui::MixView::Channels;
            h.app.mode = Mode::Edit;

            // 6. Bloqueo y resto.
            h.app.locked = true;
            h.frames(10, "edición bloqueada");
            h.app.locked = false;
            h.app.looping = true;
            h.frames(5, "final");

            // 7. Regresión: arranque con una biblioteca ya guardada y una canción seleccionada. Antes, los
            //    primeros fotogramas (antes de cargar la canción) intentaban dibujar billones de compases.
            drop(h);
            let tmp3 = tmp2.join("segunda");
            std::fs::create_dir_all(tmp3.join("StageDeck")).unwrap();
            std::env::set_var("USERPROFILE", &tmp3);
            std::env::set_var("HOME", &tmp3);
            let mut lib = Library::default();
            let mut song = Song { name: "Guardada".into(), bpm: 120.0, lead_bars: 1, tail_bars: 2, ..Default::default() };
            for f in ["1-bombo.wav", "4-sintes.wav"] {
                let p = stems.join(f);
                let info = wavio::probe(&p).unwrap();
                song.add_track(p.display().to_string().replace('\\', "/"), info.channels);
            }
            song.tempo.push(stagedeck_project::TempoPoint { beat: 8.0, bpm: 100.0, ramp: false });
            lib.add_song(song);
            lib.save(&tmp3.join("StageDeck").join("biblioteca.json")).unwrap();
            let mut h2 = H::new();
            assert!(h2.app.selected.is_some(), "la canción guardada debe quedar seleccionada");
            if let Some(e) = &h2.app.engine {
                assert_eq!(e.shared.total_frames.load(Relaxed), 0, "el motor sin canción debe tener duración 0");
            }
            h2.frames(12, "primer arranque con biblioteca guardada");
            if h2.app.engine.is_some() {
                h2.wait_for("la canción guardada cargada", 60, |a| a.need_sync.is_none() && a.pending.is_empty() && a.stretch_pending.is_empty());
            }
            h2.frames(10, "canción guardada ya cargada");
            true
        });
        let _ = tx.send(r.map_err(|e| e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "pánico".into())));
    });
    match rx.recv_timeout(Duration::from_secs(75)) {
        Ok(Ok(_)) => {}
        Ok(Err(m)) => panic!("la interfaz falló: {m}"),
        Err(_) => panic!("la interfaz se quedó bloqueada (más de 75 s)"),
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
