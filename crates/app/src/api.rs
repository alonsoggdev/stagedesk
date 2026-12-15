//! Ejecuta en la app las órdenes que llegan por el servidor de control (herramientas MCP).

use super::*;
use serde_json::{json, Value};
use stagedeck_project::api as papi;
use stagedeck_project::Setlist;
use stagedeck_project::scene::{Group, Scene};
use stagedeck_xair::params as xp;
use stagedeck_xair::Arg;

type R = Result<Value, String>;

fn p_u64(p: &Value, k: &str) -> Result<u64, String> {
    p.get(k).and_then(|v| v.as_u64()).ok_or_else(|| format!("Falta el parámetro numérico «{k}»"))
}

fn p_usize(p: &Value, k: &str) -> Result<usize, String> {
    p_u64(p, k).map(|v| v as usize)
}

fn p_f64(p: &Value, k: &str) -> Result<f64, String> {
    p.get(k).and_then(|v| v.as_f64()).ok_or_else(|| format!("Falta el parámetro numérico «{k}»"))
}

fn p_str<'a>(p: &'a Value, k: &str) -> Result<&'a str, String> {
    p.get(k).and_then(|v| v.as_str()).ok_or_else(|| format!("Falta el parámetro de texto «{k}»"))
}

fn kind_of(s: &str) -> Result<xp::StripKind, String> {
    Ok(match s {
        "channel" => xp::StripKind::Channel,
        "aux_return" => xp::StripKind::AuxReturn,
        "fx_return" => xp::StripKind::FxReturn,
        "bus" => xp::StripKind::Bus,
        "fx_send" => xp::StripKind::FxSend,
        "main" => xp::StripKind::Main,
        other => return Err(format!("Tipo de tira desconocido «{other}». Usa channel, aux_return, fx_return, bus, fx_send o main")),
    })
}

fn strip_max(k: xp::StripKind) -> usize {
    match k {
        xp::StripKind::Channel => xp::NUM_CH,
        xp::StripKind::FxReturn | xp::StripKind::FxSend => xp::NUM_FX,
        xp::StripKind::Bus => xp::NUM_BUS,
        _ => 1,
    }
}

fn arg_json(a: &Arg) -> Value {
    match a {
        Arg::F(v) => json!(v),
        Arg::I(v) => json!(v),
        Arg::S(v) => json!(v),
        Arg::B(b) => json!(format!("<{} bytes>", b.len())),
    }
}

impl App {
    /// Atiende las peticiones pendientes del servidor de control.
    pub(crate) fn api_poll(&mut self) {
        let mut reqs = Vec::new();
        if let Some(c) = &self.control {
            while let Ok(r) = c.rx.try_recv() {
                reqs.push(r);
                if reqs.len() >= 16 {
                    break;
                }
            }
        }
        for r in reqs {
            let res = self.api_call(&r.method, &r.params);
            let _ = r.reply.send(res);
        }
    }

    fn need_edit(&self) -> Result<(), String> {
        if self.locked {
            Err("La edición está bloqueada (candado 🔒 de StageDeck). Pide al usuario que la desbloquee.".into())
        } else {
            Ok(())
        }
    }

    fn song_changed(&mut self, id: u64) {
        self.touch();
        if self.selected == Some(id) && self.mode == Mode::Edit {
            self.need_sync = Some(true);
        }
    }

    fn track_lens(&self, song: &Song) -> Vec<f64> {
        let base = self.base_dir();
        song.tracks
            .iter()
            .map(|t| {
                wavio::probe(&resolve_path(&t.path, &base)).map(|i| i.frames as f64 / i.sample_rate.max(1) as f64 * song.bpm / 60.0).unwrap_or(0.0)
            })
            .collect()
    }

    fn set_playing(&mut self, play: bool) {
        if let Some(e) = &self.engine {
            if play {
                if e.shared.total_frames.load(Relaxed) == 0 {
                    return;
                }
                if e.shared.finished.swap(false, Relaxed) {
                    e.shared.seek.store(0, Relaxed);
                }
            }
            e.shared.playing.store(play, Relaxed);
        }
    }

    fn live_json(&self) -> Value {
        let Some(live) = &self.live else { return Value::Null };
        let Some(set) = self.lib.setlist(live.set_id) else { return Value::Null };
        let slot = self.live_slot(live, set);
        let cur = live.win_first + slot;
        let name = |i: usize| set.items.get(i).map(|it| it.title(&self.lib));
        json!({
            "setlist_id": set.id,
            "setlist": set.name,
            "loaded": live.loaded,
            "loading": live.want.is_some(),
            "waiting_for_signal": self.live_waiting(live, set),
            "current_index": cur,
            "current": name(cur),
            "next": name(cur + 1),
            "after_song": set.items.get(cur).map(|i| i.after_song.label()),
            "scene": live.scene_msg,
        })
    }

    fn status_json(&self) -> Value {
        let eng = self.engine.as_ref().map(|e| {
            let sh = &e.shared;
            json!({
                "device": e.info.device, "channels": e.info.channels, "sample_rate": e.info.sample_rate,
                "playing": sh.playing.load(Relaxed),
                "position_s": self.pos_secs(), "duration_s": self.total_secs(),
                "callbacks": sh.callbacks.load(Relaxed), "max_callback_us": sh.max_cb_us.load(Relaxed),
                "late": sh.late.load(Relaxed), "over_budget": sh.over_budget.load(Relaxed), "errors": sh.errors.load(Relaxed),
            })
        });
        let (xs, info) = match &self.xair {
            Some(m) => (format!("{:?}", m.status()), m.with_state(|s| s.info.clone()).flatten()),
            None => ("Off".into(), None),
        };
        json!({
            "app_version": env!("CARGO_PKG_VERSION"),
            "mode": match self.mode { Mode::Edit => "edit", Mode::Live => "live", Mode::Mixer => "mixer" },
            "locked": self.locked,
            "library": { "path": self.lib_path.display().to_string(), "unsaved_changes": self.dirty, "songs": self.lib.songs.len(), "setlists": self.lib.setlists.len() },
            "selected_song": self.selected,
            "audio": eng, "audio_error": self.engine_err,
            "live": self.live_json(),
            "xr18": { "status": xs, "model": info.as_ref().map(|i| i.model.clone()), "name": info.as_ref().map(|i| i.name.clone()), "ip": info.as_ref().map(|i| i.ip.clone()) },
            "midi": { "enabled": self.lib.midi.enabled, "connected": self.midi.as_ref().map(|m| m.status().connected).unwrap_or_default() },
            "notice": self.notice,
        })
    }

    pub(crate) fn api_call(&mut self, method: &str, p: &Value) -> R {
        match method {
            // ------------------------------------------------------------ estado
            "get_status" => Ok(self.status_json()),
            "save_library" => {
                self.save();
                if self.dirty {
                    Err(self.notice.clone().unwrap_or_else(|| "No se pudo guardar".into()))
                } else {
                    Ok(json!({"saved": self.lib_path.display().to_string()}))
                }
            }
            "set_lock" => {
                self.locked = p.get("locked").and_then(|v| v.as_bool()).ok_or("Falta «locked» (true/false)")?;
                Ok(json!({"locked": self.locked}))
            }
            "set_mode" => {
                match p_str(p, "mode")? {
                    "edit" => {
                        if self.in_live() {
                            self.exit_live();
                        }
                        self.mode = Mode::Edit;
                        self.need_sync = Some(true);
                    }
                    "mixer" => {
                        // El directo sigue sonando: la mesa se maneja sin pararlo.
                        self.mode = Mode::Mixer;
                    }
                    "live" => return Err("Para entrar en directo usa live_start con una setlist".into()),
                    o => return Err(format!("Modo desconocido «{o}». Usa edit o mixer")),
                }
                Ok(self.status_json())
            }

            // ------------------------------------------------------------ actualizaciones
            "update_status" => {
                let (state, version, detail) = match &self.upd.status {
                    UpStatus::Idle => ("idle", None, Value::Null),
                    UpStatus::Checking => ("checking", None, Value::Null),
                    UpStatus::UpToDate => ("up_to_date", None, Value::Null),
                    UpStatus::Available(r) => ("available", Some(r.version.clone()), json!(r.notes)),
                    UpStatus::Downloading { rel, done, total } => ("downloading", Some(rel.version.clone()), json!({"downloaded": done, "total": total})),
                    UpStatus::Ready { rel, .. } => ("ready_to_install", Some(rel.version.clone()), Value::Null),
                    UpStatus::Applying => ("installing", None, Value::Null),
                    UpStatus::Error(e) => ("error", None, json!(e)),
                };
                Ok(json!({"installed_version": update_ui::VERSION, "state": state, "new_version": version, "detail": detail,
                          "can_install_here": self.upd_can_apply().is_ok(), "token_configured": !self.upd.settings.token.is_empty()}))
            }
            "update_check" => {
                let ctx = self.egui_ctx.clone();
                self.upd_start_check(&ctx);
                Ok(json!({"started": true}))
            }
            "update_download" => {
                let ctx = self.egui_ctx.clone();
                self.upd_start_download(&ctx)?;
                Ok(json!({"started": true}))
            }
            "update_apply" => {
                if self.in_live() {
                    return Err("Se está en directo: no se reinicia para actualizar".into());
                }
                self.upd_apply()?;
                Ok(json!({"restarting": true}))
            }

            // ------------------------------------------------------------ canciones
            "list_songs" => Ok(json!(self.lib.songs.iter().map(papi::song_summary).collect::<Vec<_>>())),
            "get_song" => {
                let s = self.lib.song(p_u64(p, "id")?).ok_or("No existe esa canción")?;
                serde_json::to_value(s).map_err(|e| e.to_string())
            }
            "create_song" => {
                self.need_edit()?;
                let mut s = Song::default();
                if let Some(n) = p.get("name").and_then(|v| v.as_str()) {
                    s.name = n.to_string();
                }
                if let Some(b) = p.get("bpm").and_then(|v| v.as_f64()) {
                    s.bpm = b;
                }
                if let Some(b) = p.get("beats_per_bar").and_then(|v| v.as_u64()) {
                    s.beats_per_bar = b as u32;
                }
                papi::patch_song(&s, &json!({}))?;
                let id = self.lib.add_song(s);
                self.touch();
                Ok(json!({"id": id}))
            }
            "update_song" => {
                self.need_edit()?;
                let id = p_u64(p, "id")?;
                let cur = self.lib.song(id).ok_or("No existe esa canción")?.clone();
                let new = papi::patch_song(&cur, p.get("patch").ok_or("Falta «patch»")?)?;
                *self.lib.song_mut(id).unwrap() = new;
                self.song_changed(id);
                Ok(papi::song_summary(self.lib.song(id).unwrap()))
            }
            "delete_song" => {
                self.need_edit()?;
                let id = p_u64(p, "id")?;
                if self.lib.song(id).is_none() {
                    return Err("No existe esa canción".into());
                }
                if self.in_live() {
                    return Err("No se pueden borrar canciones mientras se toca en directo".into());
                }
                self.lib.remove_song(id);
                if self.selected == Some(id) {
                    let next = self.lib.songs.first().map(|s| s.id);
                    self.selected = None;
                    self.select(next);
                }
                self.touch();
                Ok(json!({"deleted": id}))
            }
            "duplicate_song" => {
                self.need_edit()?;
                let id = self.lib.duplicate_song(p_u64(p, "id")?).ok_or("No existe esa canción")?;
                self.touch();
                Ok(json!({"id": id}))
            }
            "select_song" => {
                let id = p_u64(p, "id")?;
                if self.lib.song(id).is_none() {
                    return Err("No existe esa canción".into());
                }
                self.select(Some(id));
                self.bank_tab = BankTab::Songs;
                Ok(json!({"selected": id}))
            }
            "add_stems" => {
                self.need_edit()?;
                let id = p_u64(p, "song_id")?;
                let paths = p.get("paths").and_then(|v| v.as_array()).ok_or("Falta «paths» (lista de rutas absolutas de WAV)")?;
                let base = self.base_dir();
                let mut staged = Vec::new();
                for v in paths {
                    let s = v.as_str().ok_or("«paths» debe ser una lista de textos")?;
                    let f = PathBuf::from(s);
                    if !f.is_absolute() {
                        return Err(format!("«{s}» no es una ruta absoluta"));
                    }
                    if !f.extension().map(|e| e.eq_ignore_ascii_case("wav")).unwrap_or(false) {
                        return Err(format!("«{s}» no es un .wav"));
                    }
                    let info = wavio::probe(&f).map_err(|e| format!("{e:#}"))?;
                    staged.push((store_path(&f, &base), info.channels));
                }
                let song = self.lib.song_mut(id).ok_or("No existe esa canción")?;
                for (path, ch) in staged {
                    song.add_track(path, ch);
                }
                let n = song.tracks.len();
                self.song_changed(id);
                Ok(json!({"tracks": n}))
            }
            "edit_clips" => {
                self.need_edit()?;
                let id = p_u64(p, "song_id")?;
                let op: papi::ClipOp = serde_json::from_value(p.clone()).map_err(|e| format!("Operación de clips no válida: {e}"))?;
                let mut song = self.lib.song(id).ok_or("No existe esa canción")?.clone();
                let lens = self.track_lens(&song);
                papi::apply_clip_op(&mut song, &op, &lens)?;
                *self.lib.song_mut(id).unwrap() = song;
                self.song_changed(id);
                Ok(json!({"ok": true}))
            }

            // ------------------------------------------------------------ setlists
            "list_setlists" => Ok(json!(self.lib.setlists.iter().map(|s| papi::setlist_summary(s, &self.lib)).collect::<Vec<_>>())),
            "get_setlist" => {
                let s = self.lib.setlist(p_u64(p, "id")?).ok_or("No existe esa setlist")?;
                serde_json::to_value(s).map_err(|e| e.to_string())
            }
            "create_setlist" => {
                self.need_edit()?;
                let mut sl = Setlist::default();
                if let Some(n) = p.get("name").and_then(|v| v.as_str()) {
                    sl.name = n.to_string();
                }
                if let Some(items) = p.get("items") {
                    sl = papi::patch_setlist(&sl, &json!({"items": items}), &self.lib)?;
                }
                let id = self.lib.add_setlist(sl);
                self.touch();
                Ok(json!({"id": id}))
            }
            "update_setlist" => {
                self.need_edit()?;
                let id = p_u64(p, "id")?;
                let cur = self.lib.setlist(id).ok_or("No existe esa setlist")?.clone();
                let new = papi::patch_setlist(&cur, p.get("patch").ok_or("Falta «patch»")?, &self.lib)?;
                *self.lib.setlist_mut(id).unwrap() = new;
                self.touch();
                Ok(papi::setlist_summary(self.lib.setlist(id).unwrap(), &self.lib))
            }
            "delete_setlist" => {
                self.need_edit()?;
                let id = p_u64(p, "id")?;
                if self.lib.setlist(id).is_none() {
                    return Err("No existe esa setlist".into());
                }
                if self.live.as_ref().map(|l| l.set_id) == Some(id) {
                    return Err("Esa setlist está sonando en directo".into());
                }
                self.lib.remove_setlist(id);
                self.touch();
                Ok(json!({"deleted": id}))
            }

            // ------------------------------------------------------------ reproducción (edición)
            "transport" => {
                if self.in_live() {
                    return Err("Se está en directo: usa live_control".into());
                }
                match p_str(p, "action")? {
                    "play" => self.set_playing(true),
                    "pause" => self.set_playing(false),
                    "toggle" => self.toggle_play(),
                    "restart" => self.seek_secs(0.0),
                    "seek" => self.seek_secs(p_f64(p, "seconds")?),
                    "loop" => self.looping = p.get("value").and_then(|v| v.as_bool()).ok_or("Falta «value» (true/false)")?,
                    "click" => {
                        let v = p.get("value").and_then(|v| v.as_bool()).ok_or("Falta «value» (true/false)")?;
                        if let Some(id) = self.selected {
                            if let Some(s) = self.lib.song_mut(id) {
                                s.click_on = v;
                            }
                            self.touch();
                        }
                    }
                    o => return Err(format!("Acción desconocida «{o}»")),
                }
                Ok(self.status_json())
            }

            // ------------------------------------------------------------ directo
            "live_start" => {
                let id = p_u64(p, "setlist_id")?;
                let set = self.lib.setlist(id).ok_or("No existe esa setlist")?;
                if set.items.is_empty() {
                    return Err("La setlist está vacía".into());
                }
                let idx = p.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                if idx >= set.items.len() {
                    return Err(format!("La setlist tiene {} canciones", set.items.len()));
                }
                let play = p.get("play").and_then(|v| v.as_bool()).unwrap_or(false);
                let test = p.get("test_end").and_then(|v| v.as_bool()).unwrap_or(false);
                if self.engine.is_none() {
                    return Err("No hay dispositivo de audio abierto".into());
                }
                self.enter_live(id, idx, play || test, if test { Some(8.0) } else { None });
                Ok(self.status_json())
            }
            "live_control" => {
                if !self.in_live() {
                    return Err("No se está en directo (usa live_start)".into());
                }
                match p_str(p, "action")? {
                    "play" | "pause" | "play_pause" => {
                        let want = match p_str(p, "action")? {
                            "play" => Some(true),
                            "pause" => Some(false),
                            _ => None,
                        };
                        if want.map(|w| w != self.is_playing()).unwrap_or(true) {
                            self.live_play_pause();
                        }
                    }
                    "next" => self.live_next(),
                    "prev" => self.live_prev(),
                    "restart" => self.live_restart(),
                    "next_section" => self.live_section(1),
                    "prev_section" => self.live_section(-1),
                    "goto" => {
                        let i = p_usize(p, "index")?;
                        let play = p.get("play").and_then(|v| v.as_bool()).unwrap_or(false);
                        let n = self.live.as_ref().and_then(|l| self.lib.setlist(l.set_id)).map(|s| s.items.len()).unwrap_or(0);
                        if i >= n {
                            return Err(format!("La setlist tiene {n} canciones"));
                        }
                        self.live_goto(i, play);
                    }
                    "click" => self.live_click_on = p.get("value").and_then(|v| v.as_bool()).ok_or("Falta «value» (true/false)")?,
                    o => return Err(format!("Acción desconocida «{o}»")),
                }
                Ok(self.live_json())
            }
            "live_stop" => {
                if self.in_live() {
                    self.exit_live();
                }
                Ok(self.status_json())
            }

            // ------------------------------------------------------------ audio y MIDI
            "list_audio_devices" => {
                self.device_names = devices::output_names(None);
                Ok(json!({"devices": self.device_names, "current": self.lib.audio.device, "rate": self.lib.audio.rate, "buffer": self.lib.audio.buffer, "click_out": self.lib.audio.click_out, "click_gain": self.lib.audio.click_gain}))
            }
            "set_audio" => {
                self.need_edit()?;
                if self.in_live() {
                    return Err("No se cambia el audio mientras se toca en directo".into());
                }
                let a = &mut self.lib.audio;
                if let Some(d) = p.get("device").and_then(|v| v.as_str()) {
                    a.device = d.to_string();
                }
                if let Some(r) = p.get("rate").and_then(|v| v.as_u64()) {
                    a.rate = r as u32;
                }
                if let Some(b) = p.get("buffer").and_then(|v| v.as_u64()) {
                    a.buffer = b as u32;
                }
                if let Some(c) = p.get("click_out").and_then(|v| v.as_u64()) {
                    a.click_out = (c as usize).clamp(1, 128);
                }
                if let Some(g) = p.get("click_gain").and_then(|v| v.as_f64()) {
                    a.click_gain = (g as f32).clamp(0.0, 1.0);
                }
                self.touch();
                self.open_engine();
                self.need_sync = Some(false);
                Ok(json!({"audio_open": self.engine.is_some(), "error": self.engine_err}))
            }
            "get_midi" => {
                let st = self.midi.as_ref().map(|m| m.status());
                Ok(json!({"settings": serde_json::to_value(&self.lib.midi).map_err(|e| e.to_string())?, "available": st.as_ref().map(|s| s.available.clone()), "connected": st.as_ref().map(|s| s.connected.clone())}))
            }
            "set_midi" => {
                self.need_edit()?;
                let patch = p.get("patch").ok_or("Falta «patch»")?;
                let mut v = serde_json::to_value(&self.lib.midi).map_err(|e| e.to_string())?;
                papi::merge_patch(&mut v, patch);
                self.lib.midi = serde_json::from_value(v).map_err(|e| format!("Ajustes MIDI no válidos: {e}"))?;
                self.touch();
                self.midi_apply();
                Ok(json!({"ok": true}))
            }

            // ------------------------------------------------------------ mesa XR18
            "xr18_status" => {
                let m = self.xair.as_ref().ok_or("La mesa no está iniciada")?;
                let s = m.state();
                Ok(json!({
                    "status": format!("{:?}", s.status), "ip": s.target.map(|t| t.ip().to_string()),
                    "info": s.info.map(|i| json!({"model": i.model, "name": i.name, "firmware": i.firmware})),
                    "parameters_known": s.params.len(), "reads_pending": s.sync_left, "reconnections": s.reconnects,
                    "resends": s.resends, "error": s.error,
                }))
            }
            "xr18_connect" => {
                self.need_edit()?;
                if let Some(ip) = p.get("ip").and_then(|v| v.as_str()) {
                    self.lib.xr18.ip = ip.to_string();
                }
                if let Some(e) = p.get("enabled").and_then(|v| v.as_bool()) {
                    self.lib.xr18.enabled = e;
                }
                self.touch();
                self.xr_apply();
                Ok(json!({"enabled": self.lib.xr18.enabled, "ip": self.lib.xr18.ip}))
            }
            "xr18_get" => {
                let m = self.xair.as_ref().ok_or("La mesa no está iniciada")?;
                let addrs = p.get("addresses").and_then(|v| v.as_array()).ok_or("Falta «addresses»")?;
                let mut out = serde_json::Map::new();
                let mut ask = Vec::new();
                for a in addrs {
                    let a = a.as_str().ok_or("«addresses» debe ser una lista de textos")?;
                    match m.get(a) {
                        Some(v) => {
                            out.insert(a.to_string(), arg_json(&v));
                        }
                        None => {
                            out.insert(a.to_string(), Value::Null);
                            ask.push(a.to_string());
                        }
                    }
                }
                if !ask.is_empty() {
                    m.query(ask);
                }
                Ok(Value::Object(out))
            }
            "xr18_strip" => {
                let m = self.xair.as_ref().ok_or("La mesa no está iniciada")?;
                let kind = kind_of(p_str(p, "kind")?)?;
                let n = p.get("n").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                if n == 0 || n > strip_max(kind) {
                    return Err(format!("n debe estar entre 1 y {}", strip_max(kind)));
                }
                let b = xp::base(kind, n);
                let f = |s: &str| m.get_f32(&format!("{b}/{s}"));
                let i = |s: &str| m.get_i32(&format!("{b}/{s}"));
                let sends: Vec<Value> = (1..=xp::send_count(kind))
                    .map(|s| json!({"to": if s <= xp::NUM_BUS { format!("bus {s}") } else { format!("fx {}", s - xp::NUM_BUS) }, "level_db": f(&format!("mix/{s:02}/level")).map(xp::fader_to_db)}))
                    .collect();
                Ok(json!({
                    "label": xp::strip_label(kind, n),
                    "name": m.get_str(&format!("{b}/config/name")),
                    "color": i("config/color"),
                    "muted": i("mix/on").map(|v| v == 0),
                    "fader_db": f("mix/fader").map(xp::fader_to_db),
                    "pan": f("mix/pan").map(|v| (v - 0.5) * 200.0),
                    "to_main": i("mix/lr").map(|v| v != 0),
                    "preamp_gain_db": if kind == xp::StripKind::Channel { m.get_f32(&format!("/headamp/{n:02}/gain")).map(xp::preamp_db) } else { None },
                    "phantom": if kind == xp::StripKind::Channel { m.get_i32(&format!("/headamp/{n:02}/phantom")).map(|v| v != 0) } else { None },
                    "eq_on": i("eq/on").map(|v| v != 0),
                    "gate_on": i("gate/on").map(|v| v != 0),
                    "comp_on": i("dyn/on").map(|v| v != 0),
                    "sends": sends,
                }))
            }
            "xr18_set" => {
                if !self.lib.mcp.allow_mixer_writes {
                    return Err("El control de la mesa por MCP está desactivado en los ajustes de StageDeck".into());
                }
                let changes = p.get("changes").and_then(|v| v.as_array()).ok_or("Falta «changes» (lista de {address, value})")?;
                if changes.len() > 400 {
                    return Err("Demasiados cambios de una vez (máximo 400)".into());
                }
                let mut items: Vec<(String, Arg)> = Vec::new();
                for c in changes {
                    let a = c.get("address").and_then(|v| v.as_str()).ok_or("Cada cambio necesita «address»")?;
                    if !a.starts_with('/') || a.contains(' ') {
                        return Err(format!("Dirección no válida «{a}»"));
                    }
                    if a.ends_with("/phantom") && !self.lib.mcp.allow_phantom {
                        return Err("Cambiar la alimentación fantasma +48 V por MCP está bloqueado (puede dañar micros de cinta). \
                            El usuario puede permitirlo en la ventana «Claude (MCP)»."
                            .into());
                    }
                    if xp::is_snap_command(a) {
                        return Err("Para cargar, guardar o borrar snapshots usa la herramienta xr18_snapshot".into());
                    }
                    let v = c.get("value").ok_or("Cada cambio necesita «value»")?;
                    let arg = match v {
                        Value::String(s) => Arg::S(s.clone()),
                        Value::Bool(b) => Arg::I(*b as i32),
                        Value::Number(n) => {
                            let x = n.as_f64().unwrap_or(0.0);
                            if xp::expects_int(a) {
                                Arg::I(x.round() as i32)
                            } else {
                                Arg::F(x as f32)
                            }
                        }
                        _ => return Err(format!("Valor no válido para {a}")),
                    };
                    items.push((a.to_string(), arg));
                }
                let m = self.xair.as_ref().ok_or("La mesa no está iniciada")?;
                if m.status() != stagedeck_xair::Status::Connected {
                    return Err("La mesa no está conectada".into());
                }
                let n = items.len();
                if n == 1 {
                    let (a, v) = items.remove(0);
                    m.set(&a, v);
                } else {
                    m.apply(items);
                }
                Ok(json!({"sent": n}))
            }
            "xr18_snapshot" => {
                let m = self.xair.as_ref().ok_or("La mesa no está iniciada")?;
                let action = p_str(p, "action")?;
                let slot = |p: &Value| -> Result<usize, String> {
                    let n = p.get("slot").and_then(|v| v.as_u64()).ok_or("Falta «slot» (1-64)")? as usize;
                    if n == 0 || n > xp::NUM_SNAPS {
                        return Err(format!("slot debe estar entre 1 y {}", xp::NUM_SNAPS));
                    }
                    Ok(n)
                };
                if action == "list" {
                    let list: Vec<Value> = (1..=xp::NUM_SNAPS)
                        .filter_map(|n| {
                            let name = m.get_str(&xp::snap_name_addr(n)).unwrap_or_default();
                            (!name.is_empty()).then(|| json!({"slot": n, "name": name}))
                        })
                        .collect();
                    return Ok(json!({"current": m.get_i32("/-snap/index"), "snapshots": list}));
                }
                if !self.lib.mcp.allow_mixer_writes {
                    return Err("El control de la mesa por MCP está desactivado en los ajustes de StageDeck".into());
                }
                if m.status() != stagedeck_xair::Status::Connected {
                    return Err("La mesa no está conectada".into());
                }
                let n = slot(p)?;
                match action {
                    "load" => {
                        if self.in_live() && self.is_playing() {
                            return Err("No se cargan snapshots mientras suena el directo".into());
                        }
                        m.snap_load(n);
                    }
                    "save" => {
                        let name = match p.get("name").and_then(|v| v.as_str()) {
                            Some(s) => s.to_string(),
                            None => m.get_str(&xp::snap_name_addr(n)).filter(|s| !s.is_empty()).unwrap_or(format!("Snapshot {n}")),
                        };
                        m.snap_save(n, &name);
                    }
                    "rename" => m.snap_rename(n, p_str(p, "name")?),
                    "delete" => m.snap_delete(n),
                    o => return Err(format!("Acción desconocida «{o}». Usa list, load, save, rename o delete")),
                }
                Ok(json!({"ok": true, "action": action, "slot": n}))
            }
            "xr18_set_fader" | "xr18_mute" | "xr18_pan" => {
                if !self.lib.mcp.allow_mixer_writes {
                    return Err("El control de la mesa por MCP está desactivado en los ajustes de StageDeck".into());
                }
                let kind = kind_of(p_str(p, "kind")?)?;
                let n = p.get("n").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                if n == 0 || n > strip_max(kind) {
                    return Err(format!("n debe estar entre 1 y {}", strip_max(kind)));
                }
                let b = xp::base(kind, n);
                let m = self.xair.as_ref().ok_or("La mesa no está iniciada")?;
                if m.status() != stagedeck_xair::Status::Connected {
                    return Err("La mesa no está conectada".into());
                }
                match method {
                    "xr18_set_fader" => {
                        let db = p_f64(p, "db")?;
                        if !(-90.0..=10.0).contains(&db) {
                            return Err("db debe estar entre -90 y +10".into());
                        }
                        m.set_f32(&format!("{b}/mix/fader"), xp::db_to_fader(db as f32));
                    }
                    "xr18_mute" => {
                        let muted = p.get("muted").and_then(|v| v.as_bool()).ok_or("Falta «muted» (true/false)")?;
                        m.set_i32(&format!("{b}/mix/on"), if muted { 0 } else { 1 });
                    }
                    _ => {
                        let pan = p_f64(p, "pan")?;
                        if !(-100.0..=100.0).contains(&pan) {
                            return Err("pan debe estar entre -100 (izquierda) y +100 (derecha)".into());
                        }
                        m.set_f32(&format!("{b}/mix/pan"), (pan as f32 + 100.0) / 200.0);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "xr18_scene" => {
                let id = p_u64(p, "song_id")?;
                let action = p_str(p, "action")?;
                let (connected, snap) = self.xr_snapshot();
                match action {
                    "capture" => {
                        self.need_edit()?;
                        if !connected {
                            return Err("La mesa no está conectada".into());
                        }
                        let groups: Option<Vec<Group>> = match p.get("groups") {
                            Some(g) => Some(serde_json::from_value(g.clone()).map_err(|e| format!("«groups» no válido: {e}"))?),
                            None => None,
                        };
                        let allow_ph = self.lib.mcp.allow_phantom;
                        let song = self.lib.song_mut(id).ok_or("No existe esa canción")?;
                        let mut sc = song.scene.take().unwrap_or_else(|| Scene { name: song.name.clone(), ..Default::default() });
                        if let Some(g) = groups {
                            sc.groups = g;
                        }
                        if sc.includes(Group::Phantom) && !allow_ph {
                            sc.set_group(Group::Phantom, false);
                        }
                        if let Some(snap) = &snap {
                            sc.capture(snap.iter().map(|(a, v)| (a.clone(), v.clone())));
                        }
                        let n = sc.values.len();
                        song.scene = Some(sc);
                        self.touch();
                        Ok(json!({"captured_values": n}))
                    }
                    "send" => {
                        if !self.lib.mcp.allow_mixer_writes {
                            return Err("El control de la mesa por MCP está desactivado en los ajustes de StageDeck".into());
                        }
                        if !self.lib.mcp.allow_phantom {
                            if self.lib.song(id).and_then(|s| s.scene.as_ref()).map(|s| s.includes(Group::Phantom)).unwrap_or(false) {
                                return Err("La escena incluye el +48 V y su envío por MCP está bloqueado".into());
                            }
                        }
                        let n = self.send_scene(id)?;
                        Ok(json!({"sent_values": n}))
                    }
                    "diff" => {
                        let song = self.lib.song(id).ok_or("No existe esa canción")?;
                        let sc = song.scene.as_ref().ok_or("Esa canción no tiene escena")?;
                        let snap = snap.ok_or("La mesa no está iniciada")?;
                        let d = sc.diff(|a| snap.get(a).cloned());
                        Ok(json!({"differences": d.len(), "first": d.iter().take(30).map(|x| json!({"address": x.addr, "scene": format!("{:?}", x.scene), "mixer": x.current.as_ref().map(|c| format!("{c:?}"))})).collect::<Vec<_>>()}))
                    }
                    "clear" => {
                        self.need_edit()?;
                        self.lib.song_mut(id).ok_or("No existe esa canción")?.scene = None;
                        self.touch();
                        Ok(json!({"ok": true}))
                    }
                    o => Err(format!("Acción desconocida «{o}». Usa capture, send, diff o clear")),
                }
            }
            other => Err(format!("Método desconocido «{other}»")),
        }
    }
}
