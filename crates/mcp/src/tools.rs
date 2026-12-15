//! Catálogo de herramientas MCP de StageDeck. Cada herramienta se corresponde con un método del
//! servidor de control de la app (mismo nombre).

use serde_json::{json, Map, Value};

pub struct Tool {
    pub name: &'static str,
    pub description: String,
    pub schema: Value,
    pub read_only: bool,
    pub destructive: bool,
}

fn int(d: &str) -> Value {
    json!({"type": "integer", "description": d})
}
fn num(d: &str) -> Value {
    json!({"type": "number", "description": d})
}
fn text(d: &str) -> Value {
    json!({"type": "string", "description": d})
}
fn boolean(d: &str) -> Value {
    json!({"type": "boolean", "description": d})
}
fn choice(d: &str, options: &[&str]) -> Value {
    json!({"type": "string", "enum": options, "description": d})
}
fn object(d: &str) -> Value {
    json!({"type": "object", "description": d})
}
fn list(d: &str, item: Value) -> Value {
    json!({"type": "array", "items": item, "description": d})
}
fn schema(props: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut p = Map::new();
    for (k, v) in props {
        p.insert(k.to_string(), v);
    }
    json!({"type": "object", "properties": p, "required": required})
}

const KINDS: [&str; 6] = ["channel", "aux_return", "fx_return", "bus", "fx_send", "main"];

fn strip_props() -> Vec<(&'static str, Value)> {
    vec![
        ("kind", choice("Tipo de tira de la XR18", &KINDS)),
        ("n", int("Número base 1: canal 1-16, fx_return 1-4, bus 1-6, fx_send 1-4 (se ignora en aux_return y main)")),
    ]
}

pub const GUIDE: &str = "\
StageDeck es un DAW de directo para tocar con pistas (stems), con setlists, control MIDI y control de una mesa Behringer XR18.\n\
\n\
CONVENCIONES\n\
- Empieza con get_status para ver qué está abierto (modo, audio, directo, mesa).\n\
- Las canciones y setlists tienen un `id` numérico (list_songs / list_setlists).\n\
- Las posiciones musicales (secciones, tempo, clips) se dan en TIEMPOS (negras) desde el principio de la canción, \
sobre la rejilla del audio original grabado a `bpm`. El compás 1 empieza en el tiempo 0; con 4 tiempos por compás, \
el compás N empieza en el tiempo (N-1)*4. Las posiciones en segundos (transport seek) son tiempo real de reproducción.\n\
- Las salidas de audio (`out`) son canales físicos base 1 (en la XR18, 1-18 por USB; el clic va por click_out, por defecto 17).\n\
- Para modificar una canción o setlist usa update_song / update_setlist con un `patch` JSON: se fusiona con lo que hay \
(RFC 7386: los objetos se fusionan, null borra una clave, las LISTAS SE SUSTITUYEN ENTERAS: para añadir un elemento a una \
lista, lee primero con get_song y manda la lista completa).\n\
- Cambiar el tempo o editar clips recalcula el estirado de audio en segundo plano (unos segundos).\n\
\n\
SEGURIDAD\n\
- Estás controlando un equipo que puede estar tocando en directo y una mesa de mezclas real. No cambies nada de la mesa \
ni del directo sin que el usuario lo haya pedido; nunca cambies el +48 V (la app lo bloquea salvo permiso explícito).\n\
- Si la edición está bloqueada (candado), no se pueden modificar canciones ni setlists: díselo al usuario.\n\
- Antes de borrar canciones o setlists, confirma con el usuario.\n\
- Los cambios se guardan solos en la biblioteca; save_library fuerza el guardado.\n\
\n\
MESA XR18\n\
- xr18_strip resume una tira; xr18_set_fader / xr18_mute / xr18_pan usan unidades humanas (dB, true/false, -100..100).\n\
- xr18_get / xr18_set trabajan con direcciones OSC crudas, por ejemplo /ch/01/mix/fader (0..1; 0.75 = 0 dB), \
/ch/01/mix/on (1 = suena, 0 = silenciado), /ch/01/eq/2/g, /bus/1/mix/fader, /dca/1/fader, /config/mute/1.\n\
- Ruteo: /ch/NN/config/insrc (0-15 = entrada 1-16, 16-17 = Aux L/R, 18-35 = USB 1-18) y /routing/usb/NN, /routing/aux/NN \
(0-15 = entrada 1-16, 16-17 Aux, 18-25 FX 1L-4R, 26-31 Bus 1-6, 32-35 envío FX 1-4, 36-37 Main L/R). Van como enteros.\n\
- Los snapshots de la mesa (cargar, guardar, borrar) se manejan SOLO con xr18_snapshot, nunca con xr18_set.";

pub fn all() -> Vec<Tool> {
    let song_doc = "Campos de la canción: name (texto), bpm (tempo original de los stems, 20-300), beats_per_bar (1-16), click_on (bool), lead_bars y tail_bars (compases de silencio al principio y al final, 0-64), \
notes (texto), scene_auto (bool), \
tracks[{name, path (WAV), out (salida base 1), out_count (1 mono / 2 estéreo), gain_db (-60..12), muted, follow_tempo (bool), \
clips[{src_beat, len_beats, pos_beat}] (vacío = archivo entero)}], \
sections[{name, beat}], \
tempo[{beat, bpm, ramp (bool: true = cambio gradual desde el punto anterior hasta este)}] (cambios respecto a bpm).";
    let setlist_doc = "Campos de la setlist: name, items[{song_id, after_song}] o, para una canción de guía sin pistas, {guide:{name,bpm,notes}} (las guías siempre esperan la señal). after_song se elige por canción y dice qué pasa al terminarla: \"Wait\" (por defecto: todo se detiene hasta que se da a play o se pulsa el pedal) o \"Continue\" (la siguiente empieza sola, sin hueco).";

    let t = |name: &'static str, d: &str, schema: Value, ro: bool, destructive: bool| Tool { name, description: d.to_string(), schema, read_only: ro, destructive };
    let id = |d: &str| schema(vec![("id", int(d))], &["id"]);
    vec![
        t("get_status", "Estado general de StageDeck: modo (edit/live/mixer), audio (dispositivo, posición, cortes), directo, mesa XR18, MIDI y biblioteca.", schema(vec![], &[]), true, false),
        t("save_library", "Guarda la biblioteca en disco ahora mismo (también se guarda sola).", schema(vec![], &[]), false, false),
        t("set_lock", "Pone o quita el candado de edición (evita cambios accidentales en canciones y setlists).", schema(vec![("locked", boolean("true = bloquear"))], &["locked"]), false, false),
        t("set_mode", "Cambia de pantalla: edit (editar) o mixer (mesa). Para el directo usa live_start.", schema(vec![("mode", choice("Pantalla", &["edit", "mixer"]))], &["mode"]), false, false),
        t("list_songs", "Lista las canciones del banco con un resumen (id, nombre, tempo, nº de pistas, secciones, si tienen escena de mesa).", schema(vec![], &[]), true, false),
        t("get_song", "Devuelve una canción completa (pistas, secciones, tempo, clips, escena).", id("Id de la canción"), true, false),
        t("create_song", "Crea una canción vacía. Después añade audio con add_stems.", schema(vec![("name", text("Nombre")), ("bpm", num("Tempo original de los stems")), ("beats_per_bar", int("Tiempos por compás"))], &[]), false, false),
        t("update_song", &format!("Modifica una canción fusionando un patch JSON. {song_doc} Recuerda que las listas se sustituyen enteras."), schema(vec![("id", int("Id de la canción")), ("patch", object("Cambios a fusionar"))], &["id", "patch"]), false, false),
        t("delete_song", "Borra una canción de la biblioteca (no borra los WAV). Confirma antes con el usuario.", id("Id de la canción"), false, true),
        t("duplicate_song", "Duplica una canción.", id("Id de la canción"), false, false),
        t("select_song", "Selecciona una canción en la pantalla de edición.", id("Id de la canción"), false, false),
        t("add_stems", "Añade archivos WAV como pistas nuevas de una canción, cada una en la siguiente salida libre (los estéreo ocupan dos). Rutas ABSOLUTAS.", schema(vec![("song_id", int("Id de la canción")), ("paths", list("Rutas absolutas de los .wav", text("Ruta absoluta")))], &["song_id", "paths"]), false, false),
        t("edit_clips", "Edita los clips de TODAS las pistas de una canción: split (divide en `beat`; opcional `tracks` = índices base 0), duplicate_range (inserta una copia del rango [from,to) justo después y desplaza el resto, con secciones y tempo), delete_range (borra [from,to); `ripple` por defecto true cierra el hueco), move_range (mueve [from,to) a `dest`, posición antes de empezar). Todo en tiempos.", schema(vec![
            ("song_id", int("Id de la canción")),
            ("op", choice("Operación", &["split", "duplicate_range", "delete_range", "move_range"])),
            ("beat", num("split: posición en tiempos")),
            ("tracks", list("split: solo estas pistas (índices base 0)", int("Índice de pista"))),
            ("from", num("Inicio del rango en tiempos")),
            ("to", num("Fin del rango en tiempos")),
            ("ripple", boolean("delete_range: cerrar el hueco (por defecto true)")),
            ("dest", num("move_range: destino en tiempos")),
        ], &["song_id", "op"]), false, false),
        t("list_setlists", "Lista las setlists con sus canciones y transiciones.", schema(vec![], &[]), true, false),
        t("get_setlist", "Devuelve una setlist completa.", id("Id de la setlist"), true, false),
        t("create_setlist", &format!("Crea una setlist. {setlist_doc}"), schema(vec![("name", text("Nombre")), ("items", list("Canciones y qué hacer al terminar cada una", object("{song_id, after_song}")))], &[]), false, false),
        t("update_setlist", &format!("Modifica una setlist fusionando un patch JSON (las listas se sustituyen enteras: para cambiar una transición manda `items` completa). {setlist_doc}"), schema(vec![("id", int("Id de la setlist")), ("patch", object("Cambios a fusionar"))], &["id", "patch"]), false, false),
        t("delete_setlist", "Borra una setlist (no borra las canciones). Confirma antes con el usuario.", id("Id de la setlist"), false, true),
        t("transport", "Reproducción de la canción seleccionada en la pantalla de edición: play, pause, toggle, restart, seek (seconds), loop (value), click (value).", schema(vec![
            ("action", choice("Acción", &["play", "pause", "toggle", "restart", "seek", "loop", "click"])),
            ("seconds", num("seek: posición en segundos")),
            ("value", boolean("loop/click: activar o desactivar")),
        ], &["action"]), false, false),
        t("live_start", "Entra en modo directo con una setlist (queda cargada y en pausa, salvo play=true). test_end=true toca el final de la canción `index` y el principio de la siguiente para probar cómo sale (esperar o seguir sola).", schema(vec![
            ("setlist_id", int("Id de la setlist")),
            ("index", int("Canción por la que empezar (base 0, por defecto 0)")),
            ("play", boolean("Empezar a sonar enseguida")),
            ("test_end", boolean("Probar el paso de esa canción a la siguiente")),
        ], &["setlist_id"]), false, false),
        t("live_control", "Controla el directo: play, pause, play_pause, next (corta y salta a la siguiente), prev (reinicia o vuelve a la anterior), restart, next_section, prev_section, goto (index, play), click (value). ¡Suena en directo: hazlo solo si el usuario lo pide!", schema(vec![
            ("action", choice("Acción", &["play", "pause", "play_pause", "next", "prev", "restart", "next_section", "prev_section", "goto", "click"])),
            ("index", int("goto: canción de la setlist (base 0)")),
            ("play", boolean("goto: empezar a sonar")),
            ("value", boolean("click: activar o desactivar")),
        ], &["action"]), false, false),
        t("live_stop", "Sale del modo directo y pausa la reproducción.", schema(vec![], &[]), false, false),
        t("list_audio_devices", "Lista los dispositivos de audio de salida y los ajustes de audio actuales.", schema(vec![], &[]), true, false),
        t("set_audio", "Cambia los ajustes de audio y reabre el dispositivo (no en directo). device = parte del nombre (vacío = el del sistema), rate (Hz), buffer (fotogramas, 0 = sistema), click_out (salida del clic, base 1), click_gain (0-1).", schema(vec![("device", text("Nombre o parte del nombre")), ("rate", int("Hz")), ("buffer", int("Fotogramas")), ("click_out", int("Salida del clic")), ("click_gain", num("Volumen del clic 0-1"))], &[]), false, false),
        t("get_midi", "Ajustes MIDI (botones del pedal y sus acciones) y entradas MIDI disponibles y conectadas.", schema(vec![], &[]), true, false),
        t("set_midi", "Modifica los ajustes MIDI con un patch JSON: enabled, ports, bindings[{trigger{kind: Note|Cc|Program, channel (0 = cualquiera), number}, press/hold/double: PlayPause|Next|Prev|Restart|NextSection|PrevSection|ClickToggle|null}], hold_ms, double_ms, program_change_goto. Las listas se sustituyen enteras.", schema(vec![("patch", object("Cambios a fusionar"))], &["patch"]), false, false),
        t("update_status", "Estado de las actualizaciones de StageDeck: versión instalada, si hay una nueva, si se está descargando o está lista para instalar, y si esta copia puede actualizarse sola.", schema(vec![], &[]), true, false),
        t("update_check", "Busca ahora si hay una versión nueva de StageDeck (se lanza en segundo plano; consulta el resultado con update_status).", schema(vec![], &[]), false, false),
        t("update_download", "Descarga y verifica (SHA-256) la versión nueva disponible, sin instalarla todavía. Consulta el avance con update_status.", schema(vec![], &[]), false, false),
        t("update_apply", "Instala la versión descargada: StageDeck se cierra y se vuelve a abrir sola. ¡Interrumpe lo que esté sonando! Hazlo solo si el usuario lo pide y no está tocando.", schema(vec![], &[]), false, true),
        t("xr18_status", "Estado de la conexión con la mesa XR18 (conectada, modelo, IP, lecturas pendientes, reconexiones).", schema(vec![], &[]), true, false),
        t("xr18_connect", "Configura la conexión con la mesa: ip (vacía = buscarla sola por la red) y enabled.", schema(vec![("ip", text("IP de la mesa o vacío")), ("enabled", boolean("Conectar o desconectar"))], &[]), false, false),
        t("xr18_strip", "Resumen legible de una tira de la mesa: nombre, mute, fader en dB, panorama, ganancia de previo, +48 V, EQ/puerta/compresor activos y envíos.", schema(strip_props(), &["kind"]), true, false),
        t("xr18_get", "Lee parámetros OSC crudos de la mesa por dirección (por ejemplo /ch/01/mix/fader). Los valores aún no leídos salen null y se piden a la mesa.", schema(vec![("addresses", list("Direcciones OSC", text("Dirección OSC")))], &["addresses"]), true, false),
        t("xr18_set", "Cambia parámetros OSC crudos de la mesa: changes=[{address, value}]. Floats 0..1 para faders y mandos (0.75 = 0 dB), enteros para interruptores y enumeraciones, texto para nombres. Máximo 400 cambios. ¡Afecta a una mesa real!", schema(vec![("changes", list("Cambios", object("{address, value}")))], &["changes"]), false, false),
        t("xr18_snapshot", "Snapshots de la propia mesa XR18 (huecos 1-64): list (nombres y el cargado ahora), load (carga uno: cambia TODA la mesa), save (guarda el estado actual en un hueco, sobrescribiendo; name opcional), rename o delete. Confirma con el usuario antes de load, save sobre un hueco ocupado o delete.", schema(vec![
            ("action", choice("Acción", &["list", "load", "save", "rename", "delete"])),
            ("slot", int("Hueco 1-64")),
            ("name", text("Nombre (save / rename)")),
        ], &["action"]), false, false),
        t("xr18_set_fader", "Pone el fader de una tira en dB (-90 a +10; -90 = silencio).", {
            let mut p = strip_props();
            p.push(("db", num("Nivel en dB")));
            schema(p, &["kind", "db"])
        }, false, false),
        t("xr18_mute", "Silencia (muted=true) o activa (false) una tira.", {
            let mut p = strip_props();
            p.push(("muted", boolean("true = silenciar")));
            schema(p, &["kind", "muted"])
        }, false, false),
        t("xr18_pan", "Panorama de una tira, de -100 (izquierda) a +100 (derecha).", {
            let mut p = strip_props();
            p.push(("pan", num("-100..100")));
            schema(p, &["kind", "pan"])
        }, false, false),
        t("xr18_scene", "Escena de mesa de una canción: capture (guarda el estado actual de la mesa con la canción; groups opcional: Levels, Sends, Eq, Gate, Dyn, Names, Input, PreampGain, Phantom, Dca, Fx), send (la envía a la mesa), diff (diferencias con la mesa ahora) o clear (la quita).", schema(vec![
            ("song_id", int("Id de la canción")),
            ("action", choice("Acción", &["capture", "send", "diff", "clear"])),
            ("groups", list("capture: familias incluidas", text("Nombre de familia"))),
        ], &["song_id", "action"]), false, false),
    ]
}

/// Comprobación sencilla de los argumentos contra el esquema (obligatorios, tipos y opciones).
pub fn validate(schema: &Value, args: &Value) -> Result<(), String> {
    let obj = match args {
        Value::Null => &Map::new(),
        Value::Object(o) => o,
        _ => return Err("Los argumentos deben ser un objeto JSON".into()),
    };
    let props = schema.get("properties").and_then(|p| p.as_object());
    if let Some(req) = schema.get("required").and_then(|r| r.as_array()) {
        for r in req.iter().filter_map(|r| r.as_str()) {
            if !obj.contains_key(r) {
                return Err(format!("Falta el argumento obligatorio «{r}»"));
            }
        }
    }
    for (k, v) in obj {
        let Some(ps) = props.and_then(|p| p.get(k)) else {
            return Err(format!("Argumento desconocido «{k}»"));
        };
        let ty = ps.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let ok = match ty {
            "integer" => v.is_i64() || v.is_u64() || v.as_f64().map(|f| f.fract() == 0.0).unwrap_or(false),
            "number" => v.is_number(),
            "string" => v.is_string(),
            "boolean" => v.is_boolean(),
            "array" => v.is_array(),
            "object" => v.is_object(),
            _ => true,
        };
        if !ok {
            return Err(format!("«{k}» debe ser de tipo {ty}"));
        }
        if let Some(opts) = ps.get("enum").and_then(|e| e.as_array()) {
            if !opts.contains(v) {
                let list: Vec<&str> = opts.iter().filter_map(|o| o.as_str()).collect();
                return Err(format!("«{k}» debe ser uno de: {}", list.join(", ")));
            }
        }
    }
    Ok(())
}
