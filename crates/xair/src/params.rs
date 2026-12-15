//! Direcciones y conversiones de valores de la XR18 (protocolo OSC de las X AIR).
//!
//! Verificado en fuentes públicas: puerto 10024, `/ch/NN/mix/fader|on`, `/headamp/NN/gain|phantom`, la
//! curva del fader, la escala lineal de la ganancia de previo (−12 a +60 dB) y los rangos de puerta,
//! compresor y ecualizador. Por verificar con la mesa real: el sentido del mando Q, los nombres de los
//! tipos de efecto y la numeración exacta de los medidores (ver README).

/// Curva del fader: valor 0..1 de la mesa a decibelios.
pub fn fader_to_db(x: f32) -> f32 {
    if x >= 1.0 {
        10.0
    } else if x >= 0.5 {
        40.0 * x - 30.0
    } else if x >= 0.25 {
        80.0 * x - 50.0
    } else if x >= 0.0625 {
        160.0 * x - 70.0
    } else if x >= 0.0 {
        480.0 * x - 90.0
    } else {
        -90.0
    }
}

/// Inversa de `fader_to_db`.
pub fn db_to_fader(v: f32) -> f32 {
    if v >= 10.0 {
        1.0
    } else if v >= -10.0 {
        (v + 30.0) / 40.0
    } else if v >= -30.0 {
        (v + 50.0) / 80.0
    } else if v >= -60.0 {
        (v + 70.0) / 160.0
    } else if v >= -90.0 {
        (v + 90.0) / 480.0
    } else {
        0.0
    }
}

pub fn lin_get(min: f32, max: f32, x: f32) -> f32 {
    min + (max - min) * x
}

pub fn lin_set(min: f32, max: f32, v: f32) -> f32 {
    ((v - min) / (max - min)).clamp(0.0, 1.0)
}

pub fn log_get(min: f32, max: f32, x: f32) -> f32 {
    min * ((max / min).ln() * x).exp()
}

pub fn log_set(min: f32, max: f32, v: f32) -> f32 {
    ((v / min).ln() / (max / min).ln()).clamp(0.0, 1.0)
}

/// Ganancia del previo en dB (−12 a +60) y su inversa.
pub fn preamp_db(x: f32) -> f32 {
    lin_get(-12.0, 60.0, x)
}
pub fn preamp_to_float(db: f32) -> f32 {
    lin_set(-12.0, 60.0, db)
}

pub fn eq_freq_hz(x: f32) -> f32 {
    log_get(20.0, 20000.0, x)
}
pub fn eq_freq_to_float(hz: f32) -> f32 {
    log_set(20.0, 20000.0, hz.clamp(20.0, 20000.0))
}
pub fn eq_gain_db(x: f32) -> f32 {
    lin_get(-15.0, 15.0, x)
}
pub fn eq_gain_to_float(db: f32) -> f32 {
    lin_set(-15.0, 15.0, db)
}
/// En la mesa el mando Q va de 10 (valor 0) a 0,3 (valor 1).
pub fn eq_q(x: f32) -> f32 {
    log_get(10.0, 0.3, x)
}
pub fn eq_q_to_float(q: f32) -> f32 {
    log_set(10.0, 0.3, q.clamp(0.3, 10.0)).clamp(0.0, 1.0)
}

pub const EQ_TYPES: [&str; 6] = ["Corte graves", "Shelf graves", "Paramétrico", "Paramétrico (V)", "Shelf agudos", "Corte agudos"];
pub const RATIOS: [f32; 12] = [1.1, 1.3, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 7.0, 10.0, 20.0, 100.0];
pub const GATE_MODES: [&str; 5] = ["Puerta", "Exp 2:1", "Exp 3:1", "Exp 4:1", "Duck"];
pub const DYN_MODES: [&str; 2] = ["Compresor", "Expansor"];

/// Medidor de la mesa: entero de 16 bits con signo en pasos de 1/256 dB.
pub fn meter_db(raw: i16) -> f32 {
    raw as f32 / 256.0
}

/// ¿Espera la mesa un entero en esta dirección? (interruptores y enumeraciones; el resto son flotantes)
pub fn expects_int(addr: &str) -> bool {
    const INT_TAILS: [&str; 24] = [
        "/mix/on", "/mix/lr", "/config/color", "/config/icon", "/config/insrc", "/preamp/hpon", "/preamp/rtnsw", "/insert/on",
        "/insert/sel", "/gate/on", "/gate/mode", "/gate/keysrc", "/dyn/on", "/dyn/mode", "/dyn/det", "/dyn/env",
        "/dyn/ratio", "/dyn/pos", "/dyn/keysrc", "/dyn/auto", "/filter/on", "/filter/type", "/eq/on", "/phantom",
    ];
    if INT_TAILS.iter().any(|t| addr.ends_with(t)) {
        return true;
    }
    addr.ends_with("/type") // tipo de banda de EQ y de efecto
        || addr.starts_with("/routing/") // fuentes de las salidas (enumeraciones)
        || is_snap_command(addr)
        || addr == "/-snap/index"
        || addr.starts_with("/config/mute/")
        || addr.ends_with("/grp/dca")
        || addr.ends_with("/grp/mute")
        || (addr.starts_with("/dca/") && addr.ends_with("/on"))
}

// ------------------------------------------------------------------ snapshots y ruteo

/// Huecos de snapshot de la mesa (1..=64).
pub const NUM_SNAPS: usize = 64;

/// Órdenes de snapshot: se envían una sola vez con un entero (el hueco) y nunca se «comprueban»
/// leyéndolas de vuelta, porque no son parámetros sino acciones.
pub fn is_snap_command(addr: &str) -> bool {
    matches!(addr, "/-snap/load" | "/-snap/save" | "/-snap/delete")
}

pub fn snap_name_addr(n: usize) -> String {
    format!("/-snap/{n:02}/name")
}

/// Fuentes posibles de un canal de entrada (`/ch/NN/config/insrc`).
pub fn insrc_label(v: i32) -> String {
    match v {
        0..=15 => format!("In {}", v + 1),
        16 => "Aux L".into(),
        17 => "Aux R".into(),
        18..=35 => format!("USB {}", v - 17),
        _ => format!("? ({v})"),
    }
}
pub const INSRC_COUNT: i32 = 36;

/// Fuentes posibles de una salida USB o auxiliar (`/routing/usb/NN`, `/routing/aux/NN`).
pub fn out_src_label(v: i32) -> String {
    match v {
        0..=15 => format!("In {}", v + 1),
        16 => "Aux L".into(),
        17 => "Aux R".into(),
        18..=25 => format!("FX {}{}", (v - 18) / 2 + 1, if v % 2 == 0 { "L" } else { "R" }),
        26..=31 => format!("Bus {}", v - 25),
        32..=35 => format!("Envío FX {}", v - 31),
        36 => "Main L".into(),
        37 => "Main R".into(),
        _ => format!("? ({v})"),
    }
}
pub const OUT_SRC_COUNT: i32 = 38;

pub const NUM_USB: usize = 18;
pub const NUM_AUX_OUT: usize = 6;

pub fn routing_addresses() -> Vec<String> {
    let mut v: Vec<String> = (1..=NUM_USB).map(|n| format!("/routing/usb/{n:02}")).collect();
    v.extend((1..=NUM_AUX_OUT).map(|n| format!("/routing/aux/{n:02}")));
    v.extend((1..=2).map(|n| format!("/routing/main/{n:02}")));
    v
}

pub fn snap_addresses() -> Vec<String> {
    let mut v = vec!["/-snap/index".to_string(), "/-snap/name".to_string()];
    v.extend((1..=NUM_SNAPS).map(snap_name_addr));
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StripKind {
    Channel,
    AuxReturn,
    FxReturn,
    Bus,
    FxSend,
    Main,
}

pub const NUM_CH: usize = 16;
pub const NUM_BUS: usize = 6;
pub const NUM_FX: usize = 4;
pub const NUM_DCA: usize = 4;

/// Dirección base de una tira. `n` es base 1 (ignorado en aux y principal).
pub fn base(kind: StripKind, n: usize) -> String {
    match kind {
        StripKind::Channel => format!("/ch/{n:02}"),
        StripKind::AuxReturn => "/rtn/aux".into(),
        StripKind::FxReturn => format!("/rtn/{n}"),
        StripKind::Bus => format!("/bus/{n}"),
        StripKind::FxSend => format!("/fxsend/{n}"),
        StripKind::Main => "/lr".into(),
    }
}

pub fn strip_label(kind: StripKind, n: usize) -> String {
    match kind {
        StripKind::Channel => format!("Canal {n}"),
        StripKind::AuxReturn => "Aux L/R".into(),
        StripKind::FxReturn => format!("Retorno FX {n}"),
        StripKind::Bus => format!("Bus {n}"),
        StripKind::FxSend => format!("Envío FX {n}"),
        StripKind::Main => "Principal".into(),
    }
}

/// Todas las tiras de la XR18, en el orden en que se muestran.
pub fn all_strips() -> Vec<(StripKind, usize)> {
    let mut v: Vec<(StripKind, usize)> = (1..=NUM_CH).map(|n| (StripKind::Channel, n)).collect();
    v.push((StripKind::AuxReturn, 1));
    v.extend((1..=NUM_FX).map(|n| (StripKind::FxReturn, n)));
    v.extend((1..=NUM_BUS).map(|n| (StripKind::Bus, n)));
    v.extend((1..=NUM_FX).map(|n| (StripKind::FxSend, n)));
    v.push((StripKind::Main, 1));
    v
}

/// ¿Tiene esta tira puerta y compresor completos? (los canales; los buses y el principal solo compresor)
pub fn has_gate(kind: StripKind) -> bool {
    kind == StripKind::Channel
}

pub fn has_dyn(kind: StripKind) -> bool {
    matches!(kind, StripKind::Channel | StripKind::Bus | StripKind::Main)
}

/// Bandas del ecualizador: 4 en canales y retornos, 6 en buses y principal.
pub fn eq_bands(kind: StripKind) -> usize {
    match kind {
        StripKind::Bus | StripKind::Main | StripKind::FxSend => 6,
        _ => 4,
    }
}

pub fn has_eq(kind: StripKind) -> bool {
    kind != StripKind::FxSend
}

/// Envíos de una tira a buses (1..6) y a envíos de FX (7..10).
pub fn send_count(kind: StripKind) -> usize {
    match kind {
        StripKind::Channel | StripKind::AuxReturn | StripKind::FxReturn => NUM_BUS + NUM_FX,
        _ => 0,
    }
}

/// Todas las direcciones que se consultan para leer el estado completo de la mesa.
pub fn state_addresses() -> Vec<String> {
    let mut v: Vec<String> = Vec::with_capacity(2600);
    for (kind, n) in all_strips() {
        let b = base(kind, n);
        for p in ["config/name", "config/color", "mix/on", "mix/fader"] {
            v.push(format!("{b}/{p}"));
        }
        if kind != StripKind::Main {
            v.push(format!("{b}/mix/pan"));
        }
        if kind != StripKind::Bus {
            v.push(format!("{b}/mix/lr"));
        }
        if kind == StripKind::Channel {
            for p in ["config/icon", "config/insrc", "preamp/rtnsw", "preamp/hpon", "preamp/hpf", "insert/on", "insert/sel"] {
                v.push(format!("{b}/{p}"));
            }
            v.push(format!("/headamp/{n:02}/gain"));
            v.push(format!("/headamp/{n:02}/phantom"));
        }
        if has_gate(kind) {
            for p in ["on", "mode", "thr", "range", "attack", "hold", "release", "keysrc", "filter/on", "filter/type", "filter/f"] {
                v.push(format!("{b}/gate/{p}"));
            }
        }
        if has_dyn(kind) {
            for p in [
                "on", "mode", "det", "env", "thr", "ratio", "knee", "mgain", "attack", "hold", "release", "pos", "mix", "auto",
                "filter/on", "filter/type", "filter/f",
            ] {
                v.push(format!("{b}/dyn/{p}"));
            }
            if kind == StripKind::Channel {
                v.push(format!("{b}/dyn/keysrc"));
            }
        }
        if has_eq(kind) {
            v.push(format!("{b}/eq/on"));
            for band in 1..=eq_bands(kind) {
                for p in ["type", "f", "g", "q"] {
                    v.push(format!("{b}/eq/{band}/{p}"));
                }
            }
        }
        for s in 1..=send_count(kind) {
            v.push(format!("{b}/mix/{s:02}/level"));
        }
        if matches!(kind, StripKind::Channel | StripKind::AuxReturn | StripKind::FxReturn | StripKind::Bus | StripKind::FxSend | StripKind::Main) {
            v.push(format!("{b}/grp/dca"));
            v.push(format!("{b}/grp/mute"));
        }
    }
    for d in 1..=NUM_DCA {
        for p in ["on", "fader", "config/name", "config/color"] {
            v.push(format!("/dca/{d}/{p}"));
        }
    }
    for g in 1..=4 {
        v.push(format!("/config/mute/{g}"));
    }
    for f in 1..=NUM_FX {
        v.push(format!("/fx/{f}/type"));
        for p in 1..=32 {
            v.push(format!("/fx/{f}/par/{p:02}"));
        }
    }
    v.extend(routing_addresses());
    v.extend(snap_addresses());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_curva_del_fader_es_la_de_la_mesa() {
        assert_eq!(fader_to_db(1.0), 10.0);
        assert!((fader_to_db(0.75) - 0.0).abs() < 1e-5); // 0 dB está en 0,75
        assert!((fader_to_db(0.5) + 10.0).abs() < 1e-5);
        assert!((fader_to_db(0.25) + 30.0).abs() < 1e-5);
        assert!((fader_to_db(0.0625) + 60.0).abs() < 1e-4);
        assert_eq!(fader_to_db(0.0), -90.0);
        for db in [-80.0, -45.0, -20.0, -5.0, 0.0, 6.0, 10.0] {
            assert!((fader_to_db(db_to_fader(db)) - db).abs() < 0.01, "{db}");
        }
        // Monótona
        let mut prev = -100.0;
        for k in 0..=1000 {
            let d = fader_to_db(k as f32 / 1000.0);
            assert!(d >= prev);
            prev = d;
        }
    }

    #[test]
    fn previo_ecualizador_y_q() {
        assert_eq!(preamp_db(0.0), -12.0);
        assert_eq!(preamp_db(1.0), 60.0);
        assert!((preamp_to_float(24.0) - 0.5).abs() < 1e-6);
        assert!((eq_freq_hz(0.0) - 20.0).abs() < 1e-3);
        assert!((eq_freq_hz(1.0) - 20000.0).abs() < 1.0);
        assert!((eq_freq_to_float(eq_freq_hz(0.37)) - 0.37).abs() < 1e-4);
        assert_eq!(eq_gain_db(0.5), 0.0);
        assert!((eq_gain_to_float(-15.0)).abs() < 1e-6);
        assert!((eq_q(0.0) - 10.0).abs() < 1e-3);
        assert!((eq_q(1.0) - 0.3).abs() < 1e-3);
        assert!((eq_q_to_float(eq_q(0.6)) - 0.6).abs() < 1e-4);
    }

    #[test]
    fn tipos_enteros_y_flotantes() {
        for a in ["/ch/01/mix/on", "/ch/01/eq/2/type", "/fx/1/type", "/config/mute/2", "/dca/3/on", "/headamp/01/phantom", "/ch/01/gate/filter/on"] {
            assert!(expects_int(a), "{a}");
        }
        for a in ["/ch/01/mix/fader", "/ch/01/eq/2/g", "/headamp/01/gain", "/dca/1/fader", "/fx/1/par/03", "/ch/01/dyn/knee"] {
            assert!(!expects_int(a), "{a}");
        }
    }

    #[test]
    fn ruteo_y_snapshots_van_como_enteros() {
        // Si se mandan como flotantes, la mesa los lee como un entero enorme y los recorta al máximo.
        for a in ["/routing/usb/01", "/routing/aux/06", "/routing/main/02", "/-snap/load", "/-snap/save", "/-snap/delete", "/-snap/index"] {
            assert!(expects_int(a), "{a}");
        }
        assert!(!expects_int("/-snap/03/name"));
        assert!(is_snap_command("/-snap/load") && !is_snap_command("/-snap/01/name"));
    }

    #[test]
    fn etiquetas_de_fuentes() {
        assert_eq!(insrc_label(7), "In 8");
        assert_eq!(insrc_label(18), "USB 1");
        assert_eq!(insrc_label(35), "USB 18");
        assert_eq!(out_src_label(0), "In 1");
        assert_eq!(out_src_label(19), "FX 1R");
        assert_eq!(out_src_label(26), "Bus 1");
        assert_eq!(out_src_label(37), "Main R");
    }

    #[test]
    fn los_medidores_van_en_pasos_de_1_256_db() {
        assert_eq!(meter_db(0), 0.0);
        assert_eq!(meter_db(-256), -1.0);
        assert_eq!(meter_db(-9 * 256), -9.0);
    }

    #[test]
    fn direcciones_de_las_tiras() {
        assert_eq!(base(StripKind::Channel, 3), "/ch/03");
        assert_eq!(base(StripKind::Bus, 2), "/bus/2");
        assert_eq!(base(StripKind::FxReturn, 4), "/rtn/4");
        assert_eq!(base(StripKind::AuxReturn, 1), "/rtn/aux");
        assert_eq!(base(StripKind::Main, 1), "/lr");
        assert_eq!(all_strips().len(), 16 + 1 + 4 + 6 + 4 + 1);
    }

    #[test]
    fn la_lista_de_estado_es_completa_y_sin_repetidos() {
        let v = state_addresses();
        let set: std::collections::HashSet<_> = v.iter().collect();
        assert_eq!(set.len(), v.len(), "hay direcciones repetidas");
        for must in [
            "/ch/01/mix/fader",
            "/ch/16/mix/on",
            "/headamp/05/gain",
            "/headamp/05/phantom",
            "/ch/02/gate/thr",
            "/ch/02/dyn/ratio",
            "/ch/02/eq/4/q",
            "/ch/02/mix/10/level",
            "/bus/6/eq/6/f",
            "/lr/mix/fader",
            "/dca/4/fader",
            "/config/mute/4",
            "/fx/4/par/32",
        ] {
            assert!(v.iter().any(|a| a == must), "falta {must}");
        }
        assert!(v.len() > 1500 && v.len() < 4000, "{}", v.len());
    }
}
