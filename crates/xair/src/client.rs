//! Cliente de la mesa: conexión por UDP, suscripción a cambios, lectura del estado completo,
//! medidores y reconexión automática.

use crate::osc::{decode, encode, Arg, Msg};
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 10024;
/// Medidores a los que se suscribe. La numeración exacta se comprueba con la mesa real.
pub const METER_IDS: [u32; 3] = [0, 1, 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    Searching,
    Connected,
}

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub ip: String,
    pub name: String,
    pub model: String,
    pub firmware: String,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub enabled: bool,
    /// Vacío = buscar la mesa por la red.
    pub ip: String,
    pub port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self { enabled: true, ip: String::new(), port: DEFAULT_PORT }
    }
}

/// Tiempos del protocolo; en las pruebas se acortan.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Cada cuánto se renueva `/xremote` (la mesa lo olvida a los 10 s).
    pub xremote_every: Duration,
    /// Cada cuánto se pregunta `/xinfo` para saber que la mesa sigue ahí.
    pub ping_every: Duration,
    /// Sin ninguna respuesta durante este tiempo se da la conexión por perdida.
    pub link_timeout: Duration,
    /// Sin datos de medidores durante este tiempo se prueba otra forma de pedirlos.
    pub meter_retry: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            xremote_every: Duration::from_secs(3),
            ping_every: Duration::from_secs(2),
            link_timeout: Duration::from_secs(6),
            meter_retry: Duration::from_secs(5),
        }
    }
}

#[derive(Clone, Debug)]
pub struct State {
    pub status: Status,
    pub target: Option<SocketAddr>,
    pub info: Option<Info>,
    pub params: HashMap<String, Arg>,
    /// Último bloque de medidores por identificador, en dB.
    pub meters: HashMap<u32, Vec<f32>>,
    pub last_rx: Option<Instant>,
    pub rx: u64,
    pub tx: u64,
    /// Consultas del estado completo que faltan por enviar.
    pub sync_left: usize,
    pub sync_total: usize,
    pub reconnects: u32,
    /// Cambios de una carga masiva (escena) que faltan por enviar.
    pub bulk_left: usize,
    pub bulk_total: usize,
    pub error: Option<String>,
    /// Forma de pedir los medidores que está en uso (0 o 1).
    pub meter_variant: u8,
    /// Sube con cada cambio de un parámetro (para que la interfaz sepa que hay novedades).
    pub generation: u64,
    /// Cambios que hubo que reenviar porque la mesa no los tenía (UDP puede perder paquetes).
    pub resends: u64,
}

impl State {
    fn new() -> Self {
        State {
            status: Status::Off,
            target: None,
            info: None,
            params: HashMap::new(),
            meters: HashMap::new(),
            last_rx: None,
            rx: 0,
            tx: 0,
            sync_left: 0,
            sync_total: 0,
            reconnects: 0,
            bulk_left: 0,
            bulk_total: 0,
            error: None,
            meter_variant: 0,
            generation: 0,
            resends: 0,
        }
    }
}

/// Cambio enviado que aún no se ha comprobado en la mesa.
struct Pending {
    addr: String,
    arg: Arg,
    verify_at: Instant,
    eval_at: Option<Instant>,
    /// Lo que la mesa contestó a la comprobación.
    reply: Option<Arg>,
    tries: u8,
}

const VERIFY_AFTER: Duration = Duration::from_millis(200);
const VERIFY_WAIT: Duration = Duration::from_millis(250);
const MAX_TRIES: u8 = 3;

fn same_value(a: &Arg, b: &Arg) -> bool {
    match (a, b) {
        (Arg::F(x), Arg::F(y)) => (x - y).abs() < 0.01,
        (Arg::I(x), Arg::I(y)) => x == y,
        (Arg::S(x), Arg::S(y)) => x == y,
        (Arg::F(x), Arg::I(y)) | (Arg::I(y), Arg::F(x)) => (x - *y as f32).abs() < 0.01,
        _ => false,
    }
}

enum Cmd {
    Set(String, Arg),
    /// Muchos cambios seguidos (cargar una escena): se envían a ritmo moderado y se comprueban.
    Bulk(Vec<(String, Arg)>),
    Query(Vec<String>),
    /// Orden (cargar, guardar o borrar snapshot): se envía una sola vez, sin guardarla en el estado ni
    /// comprobarla. `resync` = después hay que volver a leer toda la mesa (al cargar un snapshot).
    Command(String, Arg, bool),
    Config(Config),
    Stop,
}

pub struct Mixer {
    shared: Arc<Mutex<State>>,
    cmd: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

impl Mixer {
    /// `sync_list`: direcciones que se consultan al conectar para leer el estado completo.
    pub fn start(cfg: Config, timing: Timing, sync_list: Vec<String>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shared = Arc::new(Mutex::new(State::new()));
        let (cmd, rx) = channel();
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("xair".into())
            .spawn(move || run(cfg, timing, sync_list, rx, sh, wake))
            .ok();
        Self { shared, cmd, thread }
    }

    pub fn configure(&self, cfg: Config) {
        let _ = self.cmd.send(Cmd::Config(cfg));
    }

    /// Cambia un parámetro: se refleja al instante en el estado local y se envía a la mesa.
    pub fn set(&self, addr: &str, arg: Arg) {
        if crate::params::is_snap_command(addr) {
            // Una orden no es un parámetro: no se guarda ni se reenvía.
            self.command(addr, arg);
            return;
        }
        if let Ok(mut s) = self.shared.lock() {
            s.params.insert(addr.to_string(), arg.clone());
            s.generation += 1;
        }
        let _ = self.cmd.send(Cmd::Set(addr.to_string(), arg));
    }

    pub fn set_f32(&self, addr: &str, v: f32) {
        self.set(addr, Arg::F(v));
    }

    pub fn set_i32(&self, addr: &str, v: i32) {
        self.set(addr, Arg::I(v));
    }

    pub fn set_str(&self, addr: &str, v: &str) {
        self.set(addr, Arg::S(v.to_string()));
    }

    /// Envía muchos cambios de golpe (una escena). Se reflejan al instante en el estado local, se envían
    /// poco a poco y cada uno se comprueba y se reenvía si la mesa no lo tiene.
    pub fn apply(&self, items: Vec<(String, Arg)>) {
        if let Ok(mut s) = self.shared.lock() {
            for (a, v) in &items {
                s.params.insert(a.clone(), v.clone());
            }
            s.generation += 1;
            s.bulk_total = items.len();
            s.bulk_left = items.len();
        }
        let _ = self.cmd.send(Cmd::Bulk(items));
    }

    /// Envía una orden una sola vez (sin comprobarla ni reenviarla). Para cargar un snapshot usa
    /// `snap_load`, que además vuelve a leer la mesa.
    pub fn command(&self, addr: &str, arg: Arg) {
        let resync = addr == "/-snap/load";
        let _ = self.cmd.send(Cmd::Command(addr.to_string(), arg, resync));
    }

    /// Carga el snapshot `n` (1..=64) y vuelve a leer toda la mesa.
    pub fn snap_load(&self, n: usize) {
        self.command("/-snap/load", Arg::I(n as i32));
    }

    /// Guarda el estado actual de la mesa en el hueco `n` (1..=64) con este nombre.
    pub fn snap_save(&self, n: usize, name: &str) {
        self.command("/-snap/save", Arg::I(n as i32));
        // El nombre se pone después de guardar (y se comprueba como cualquier parámetro).
        self.set_str(&crate::params::snap_name_addr(n), name);
        self.query(vec!["/-snap/index".into(), "/-snap/name".into()]);
    }

    /// Borra el snapshot `n`.
    pub fn snap_delete(&self, n: usize) {
        self.command("/-snap/delete", Arg::I(n as i32));
        if let Ok(mut s) = self.shared.lock() {
            s.params.insert(crate::params::snap_name_addr(n), Arg::S(String::new()));
            s.generation += 1;
        }
        self.query(vec![crate::params::snap_name_addr(n), "/-snap/index".into()]);
    }

    /// Cambia el nombre del snapshot `n` sin tocar su contenido.
    pub fn snap_rename(&self, n: usize, name: &str) {
        self.set_str(&crate::params::snap_name_addr(n), name);
    }

    /// Pide a la mesa el valor de estas direcciones (la respuesta llega sola al estado).
    pub fn query(&self, addrs: Vec<String>) {
        let _ = self.cmd.send(Cmd::Query(addrs));
    }

    pub fn state(&self) -> State {
        self.shared.lock().map(|s| s.clone()).unwrap_or_else(|_| State::new())
    }

    pub fn with_state<R>(&self, f: impl FnOnce(&State) -> R) -> Option<R> {
        self.shared.lock().ok().map(|s| f(&s))
    }

    pub fn get(&self, addr: &str) -> Option<Arg> {
        self.with_state(|s| s.params.get(addr).cloned()).flatten()
    }

    pub fn get_f32(&self, addr: &str) -> Option<f32> {
        self.get(addr).and_then(|a| a.as_f32())
    }

    pub fn get_i32(&self, addr: &str) -> Option<i32> {
        self.get(addr).and_then(|a| a.as_i32())
    }

    pub fn get_str(&self, addr: &str) -> Option<String> {
        self.get(addr).and_then(|a| a.as_str().map(|s| s.to_string()))
    }

    pub fn status(&self) -> Status {
        self.with_state(|s| s.status).unwrap_or(Status::Off)
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Interpreta un bloque de medidores: longitud (int32) y valores int16 pequeños-extremo en 1/256 dB.
/// Si la longitud no cuadra se prueba con el otro orden de bytes y, si tampoco, se toma todo como valores.
pub fn parse_meter_blob(b: &[u8]) -> Option<Vec<f32>> {
    if b.len() < 2 {
        return None;
    }
    let values = |bytes: &[u8]| -> Vec<f32> {
        bytes.chunks_exact(2).map(|c| crate::params::meter_db(i16::from_le_bytes([c[0], c[1]]))).collect()
    };
    if b.len() >= 4 {
        let payload = &b[4..];
        let le = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let be = i32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        for n in [le, be] {
            if n >= 0 && payload.len() == n as usize * 2 {
                return Some(values(payload));
            }
        }
    }
    Some(values(b))
}

/// Direcciones de difusión de cada red IPv4 del ordenador (cable, WiFi…), sin repetir.
/// `255.255.255.255` solo sale por la red principal: si la mesa está en otra (p. ej. la principal es el
/// WiFi y la mesa va por cable), hay que difundir en la de cada interfaz.
pub fn broadcast_addrs(port: u16) -> Vec<SocketAddr> {
    let mut v = vec![SocketAddr::from(([255, 255, 255, 255], port))];
    for (ip, mask) in local_ipv4() {
        let b = std::net::Ipv4Addr::from(u32::from(ip) | !u32::from(mask));
        let a = SocketAddr::from((b, port));
        if !ip.is_loopback() && !ip.is_link_local() && u32::from(mask) != u32::MAX && !v.contains(&a) {
            v.push(a);
        }
    }
    v
}

/// Direcciones IPv4 y máscaras de las interfaces activas.
#[cfg(unix)]
fn local_ipv4() -> Vec<(std::net::Ipv4Addr, std::net::Ipv4Addr)> {
    let mut out = Vec::new();
    // SAFETY: getifaddrs devuelve una lista enlazada que se recorre solo para leer y se libera al final.
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            let up = ifa.ifa_flags & (libc::IFF_UP as u32) != 0;
            if up && !ifa.ifa_addr.is_null() && !ifa.ifa_netmask.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let m = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                out.push((std::net::Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)), std::net::Ipv4Addr::from(u32::from_be(m.sin_addr.s_addr))));
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(head);
    }
    out
}

/// En Windows de momento solo la difusión general (escribe la IP si la mesa está en otra red).
#[cfg(not(unix))]
fn local_ipv4() -> Vec<(std::net::Ipv4Addr, std::net::Ipv4Addr)> {
    Vec::new()
}

fn resolve(ip: &str, port: u16) -> Option<SocketAddr> {
    if ip.trim().is_empty() {
        return None;
    }
    let ip = ip.trim();
    if let Ok(a) = ip.parse::<SocketAddr>() {
        return Some(a);
    }
    (ip, port).to_socket_addrs().ok()?.find(|a| a.is_ipv4())
}

fn run(
    mut cfg: Config,
    timing: Timing,
    sync_list: Vec<String>,
    rx: Receiver<Cmd>,
    shared: Arc<Mutex<State>>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(e) => {
            if let Ok(mut s) = shared.lock() {
                s.error = Some(format!("No se pudo abrir la red: {e}"));
            }
            return;
        }
    };
    // Sin tiempo límite de lectura: en Windows, un `recv` con límite pierde de vez en cuando un
    // datagrama que llega justo cuando vence. Se lee sin bloquear y se espera un poco si no hay nada.
    let _ = socket.set_nonblocking(true);
    let _ = socket.set_broadcast(true);

    let mut target: Option<SocketAddr> = resolve(&cfg.ip, cfg.port);
    let mut status = if cfg.enabled { Status::Searching } else { Status::Off };
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut last_ping = Instant::now() - Duration::from_secs(60);
    let mut last_xremote = Instant::now() - Duration::from_secs(60);
    let mut last_meter_req = Instant::now() - Duration::from_secs(60);
    let mut last_meter_rx: Option<Instant> = None;
    let mut meter_variant = 0u8;
    let mut meter_miss = 0u32;
    let mut last_rx: Option<Instant> = None;
    let mut last_wake = Instant::now();
    let mut buf = [0u8; 8192];
    let mut pending: Vec<Pending> = Vec::new();
    let mut bulk: VecDeque<(String, Arg)> = VecDeque::new();
    let mut sync_cursor = 0usize;
    let mut last_bg = Instant::now();
    // Tras cargar un snapshot: cuándo volver a leer toda la mesa.
    let mut resync_at: Option<Instant> = None;

    macro_rules! send_to {
        ($addr:expr, $msg:expr) => {{
            if let Some(a) = $addr {
                let bytes = encode(&$msg);
                let mut res = socket.send_to(&bytes, a);
                if res.is_err() {
                    // Un error pasajero de red (p. ej. un aviso ICMP anterior) no debe perder el mensaje.
                    res = socket.send_to(&bytes, a);
                }
                match res {
                    Ok(_) => {
                        if let Ok(mut s) = shared.lock() {
                            s.tx += 1;
                        }
                    }
                    Err(e) => {
                        if let Ok(mut s) = shared.lock() {
                            s.error = Some(format!("Error de red al enviar: {e}"));
                        }
                    }
                }
            }
        }};
    }

    let publish = |status: Status, target: Option<SocketAddr>, variant: u8, shared: &Arc<Mutex<State>>| {
        if let Ok(mut s) = shared.lock() {
            s.status = status;
            s.target = target;
            s.meter_variant = variant;
        }
    };
    publish(status, target, meter_variant, &shared);

    loop {
        // Órdenes
        loop {
            match rx.try_recv() {
                Ok(Cmd::Set(addr, arg)) => {
                    if status != Status::Off {
                        send_to!(target, Msg::new(addr.clone(), vec![arg.clone()]));
                        pending.retain(|p| p.addr != addr);
                        pending.push(Pending { addr, arg, verify_at: Instant::now() + VERIFY_AFTER, eval_at: None, reply: None, tries: 0 });
                    }
                }
                Ok(Cmd::Bulk(items)) => {
                    if status != Status::Off {
                        bulk.extend(items);
                    }
                }
                Ok(Cmd::Query(v)) => queue.extend(v),
                Ok(Cmd::Command(addr, arg, resync)) => {
                    if status == Status::Connected {
                        send_to!(target, Msg::new(addr, vec![arg]));
                        if resync {
                            // Lo que quedara por comprobar o por enviar ya no vale: manda el snapshot.
                            pending.clear();
                            bulk.clear();
                            if let Ok(mut s) = shared.lock() {
                                s.bulk_left = 0;
                            }
                            resync_at = Some(Instant::now() + Duration::from_millis(500));
                        }
                    }
                }
                Ok(Cmd::Config(c)) => {
                    cfg = c;
                    target = resolve(&cfg.ip, cfg.port);
                    queue.clear();
                    pending.clear();
                    bulk.clear();
                    last_rx = None;
                    status = if cfg.enabled { Status::Searching } else { Status::Off };
                    if let Ok(mut s) = shared.lock() {
                        s.info = None;
                        s.sync_left = 0;
                        s.error = None;
                    }
                    last_ping = Instant::now() - Duration::from_secs(60);
                    publish(status, target, meter_variant, &shared);
                }
                Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => break,
            }
        }

        let now = Instant::now();

        // Recepción
        if status != Status::Off {
            match socket.recv_from(&mut buf) {
                Ok((n, from)) => {
                    let accept = match target {
                        Some(t) => from.ip() == t.ip(),
                        None => true,
                    };
                    if accept {
                        if let Some(msg) = decode(&buf[..n]) {
                            if target.is_none() {
                                // Descubierta por difusión: se fija la dirección de quien contesta.
                                target = Some(from);
                            }
                            last_rx = Some(now);
                            let mut changed = false;
                            if let Ok(mut s) = shared.lock() {
                                s.rx += 1;
                                s.last_rx = Some(now);
                                match msg.addr.as_str() {
                                    "/xinfo" | "/info" => {
                                        let t = |i: usize| msg.args.get(i).and_then(|a| a.as_str()).unwrap_or("").to_string();
                                        s.info = Some(Info { ip: t(0), name: t(1), model: t(2), firmware: t(3) });
                                    }
                                    a if a.starts_with("/meters/") => {
                                        if let (Ok(id), Some(Arg::B(blob))) = (a[8..].parse::<u32>(), msg.args.first()) {
                                            if let Some(v) = parse_meter_blob(blob) {
                                                s.meters.insert(id, v);
                                                last_meter_rx = Some(now);
                                            }
                                        }
                                    }
                                    "/xremote" | "/status" => {}
                                    _ => {
                                        if let Some(a) = msg.args.first() {
                                            for p in pending.iter_mut().filter(|p| p.addr == msg.addr && p.eval_at.is_some()) {
                                                p.reply = Some(a.clone());
                                            }
                                            if s.params.get(&msg.addr) != Some(a) {
                                                s.params.insert(msg.addr.clone(), a.clone());
                                                s.generation += 1;
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            }
                            if status != Status::Connected {
                                status = Status::Connected;
                                // Conexión nueva o recuperada: se lee todo de nuevo.
                                queue = sync_list.iter().cloned().collect();
                                if let Ok(mut s) = shared.lock() {
                                    s.sync_total = queue.len();
                                    s.sync_left = queue.len();
                                    s.error = None;
                                }
                                last_xremote = now - Duration::from_secs(60);
                                last_meter_req = now - Duration::from_secs(60);
                                publish(status, target, meter_variant, &shared);
                                wake();
                            } else if changed && now.duration_since(last_wake) > Duration::from_millis(30) {
                                last_wake = now;
                                wake();
                            }
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(2)),
                Err(_) => std::thread::sleep(Duration::from_millis(2)), // error de red pasajero
            }
        } else {
            std::thread::sleep(Duration::from_millis(15));
        }

        let now = Instant::now();
        if status == Status::Off {
            continue;
        }

        // Pérdida de conexión
        if status == Status::Connected {
            if let Some(t) = last_rx {
                if now.duration_since(t) > timing.link_timeout {
                    status = Status::Searching;
                    queue.clear();
                    pending.clear();
                    bulk.clear();
                    if let Ok(mut s) = shared.lock() {
                        s.bulk_left = 0;
                        s.reconnects += 1;
                        s.sync_left = 0;
                        s.error = Some("Se perdió la conexión con la mesa; reconectando…".into());
                    }
                    // Si la dirección se había descubierto, se vuelve a buscar por si ha cambiado.
                    if resolve(&cfg.ip, cfg.port).is_none() {
                        target = None;
                    }
                    publish(status, target, meter_variant, &shared);
                    wake();
                }
            }
        }

        // Búsqueda y latido
        let ping_every = if status == Status::Connected { timing.ping_every } else { Duration::from_millis(1000) };
        if now.duration_since(last_ping) >= ping_every {
            last_ping = now;
            match target {
                Some(t) => send_to!(Some(t), Msg::new("/xinfo", vec![])),
                None => {
                    // Se pregunta en todas las redes; la primera mesa que conteste queda fijada.
                    for b in broadcast_addrs(cfg.port) {
                        send_to!(Some(b), Msg::new("/xinfo", vec![]));
                    }
                }
            }
        }

        if status == Status::Connected {
            if now.duration_since(last_xremote) >= timing.xremote_every {
                last_xremote = now;
                send_to!(target, Msg::new("/xremote", vec![]));
            }
            if now.duration_since(last_meter_req) >= timing.xremote_every {
                last_meter_req = now;
                // Si dos peticiones seguidas no traen datos, se prueba la otra forma de pedirlos.
                let silent = last_meter_rx.map(|t| now.duration_since(t) > timing.meter_retry).unwrap_or(true);
                if silent {
                    meter_miss += 1;
                    if meter_miss >= 2 {
                        meter_variant = 1 - meter_variant;
                        meter_miss = 0;
                    }
                } else {
                    meter_miss = 0;
                }
                for id in METER_IDS {
                    let name = format!("/meters/{id}");
                    let args = if meter_variant == 0 {
                        vec![Arg::S(name)]
                    } else {
                        vec![Arg::S(name), Arg::I(0), Arg::I(0), Arg::I(1)]
                    };
                    send_to!(target, Msg::new("/meters", args));
                }
                publish(status, target, meter_variant, &shared);
            }
            if resync_at.is_some_and(|t| now >= t) {
                resync_at = None;
                queue = sync_list.iter().cloned().collect();
                if let Ok(mut s) = shared.lock() {
                    s.sync_total = queue.len();
                    s.sync_left = queue.len();
                }
            }
            // Comprobación de los cambios enviados: se lee el valor de vuelta y se reenvía si no coincide.
            // Carga masiva (escena): se envía a ritmo moderado y cada cambio entra en la comprobación.
            for _ in 0..24 {
                let Some((a, v)) = bulk.pop_front() else { break };
                send_to!(target, Msg::new(a.clone(), vec![v.clone()]));
                pending.retain(|p| p.addr != a);
                pending.push(Pending { addr: a, arg: v, verify_at: now + Duration::from_millis(300), eval_at: None, reply: None, tries: 0 });
            }
            if let Ok(mut s) = shared.lock() {
                s.bulk_left = bulk.len();
            }
            let mut budget = 24usize;
            let mut i = 0;
            while i < pending.len() {
                let p = &mut pending[i];
                let mut remove = false;
                if p.eval_at.is_none() && now >= p.verify_at {
                    if budget > 0 {
                        budget -= 1;
                        let addr = p.addr.clone();
                        p.eval_at = Some(now + VERIFY_WAIT);
                        send_to!(target, Msg::new(addr, vec![]));
                    }
                } else if let Some(e) = p.eval_at {
                    if now >= e {
                        match p.reply.clone() {
                            Some(r) if same_value(&r, &p.arg) => remove = true,
                            _ if p.tries >= MAX_TRIES => remove = true,
                            Some(_) if budget == 0 => {} // se reenviará en la siguiente vuelta
                            Some(_) => {
                                budget -= 1;
                                // La mesa no tiene lo que se envió: se reenvía.
                                p.tries += 1;
                                p.verify_at = now + VERIFY_AFTER;
                                p.eval_at = None;
                                p.reply = None;
                                let (a, v) = (p.addr.clone(), p.arg.clone());
                                send_to!(target, Msg::new(a, vec![v]));
                                if let Ok(mut s) = shared.lock() {
                                    s.resends += 1;
                                    // El valor local había vuelto a lo que dijo la mesa: se restablece lo pedido.
                                    s.params.insert(p.addr.clone(), p.arg.clone());
                                }
                            }
                            None => {
                                // Sin respuesta (se perdió la pregunta o la respuesta): se vuelve a preguntar.
                                p.tries += 1;
                                p.verify_at = now;
                                p.eval_at = None;
                            }
                        }
                    }
                }
                if remove {
                    pending.remove(i);
                } else {
                    i += 1;
                }
            }
            // Con la cola vacía se vuelve a leer el estado poco a poco: si algún aviso de la mesa se
            // perdió por el camino, la app acaba enterándose.
            if queue.is_empty() && !sync_list.is_empty() && now.duration_since(last_bg) >= Duration::from_millis(100) {
                last_bg = now;
                for _ in 0..8 {
                    sync_cursor = (sync_cursor + 1) % sync_list.len();
                    send_to!(target, Msg::new(sync_list[sync_cursor].clone(), vec![]));
                }
            }
            // Consultas pendientes, a ritmo moderado para no saturar la mesa.
            for _ in 0..24 {
                let Some(a) = queue.pop_front() else { break };
                send_to!(target, Msg::new(a, vec![]));
            }
            if let Ok(mut s) = shared.lock() {
                s.sync_left = queue.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Una mesa de mentira: contesta como una X AIR en una dirección local.
    struct FakeMixer {
        addr: SocketAddr,
        params: Arc<Mutex<HashMap<String, Arg>>>,
        silent: Arc<AtomicBool>,
        got: Arc<Mutex<Vec<Msg>>>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
        client: Arc<Mutex<Option<SocketAddr>>>,
        sock: Arc<UdpSocket>,
        /// Cuántos mensajes de cambio descartar (simula paquetes perdidos).
        drop_sets: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl FakeMixer {
        fn start() -> Self {
            let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
            sock.set_nonblocking(true).unwrap();
            let addr = sock.local_addr().unwrap();
            let params: Arc<Mutex<HashMap<String, Arg>>> = Arc::new(Mutex::new(HashMap::new()));
            let silent = Arc::new(AtomicBool::new(false));
            let got = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let client: Arc<Mutex<Option<SocketAddr>>> = Arc::new(Mutex::new(None));
            let drop_sets = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let d2 = drop_sets.clone();
            let (s2, p2, si2, g2, st2, c2) = (sock.clone(), params.clone(), silent.clone(), got.clone(), stop.clone(), client.clone());
            let thread = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let mut subscribed = false;
                let mut last_meter = Instant::now();
                while !st2.load(Ordering::Relaxed) {
                    let r = s2.recv_from(&mut buf);
                    if r.is_err() {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    if let Ok((n, from)) = r {
                        if si2.load(Ordering::Relaxed) {
                            continue;
                        }
                        if let Some(m) = decode(&buf[..n]) {
                            g2.lock().unwrap().push(m.clone());
                            *c2.lock().unwrap() = Some(from);
                            match (m.addr.as_str(), m.args.len()) {
                                ("/xinfo", 0) => {
                                    let r = Msg::new(
                                        "/xinfo",
                                        vec![Arg::S("127.0.0.1".into()), Arg::S("XR18-test".into()), Arg::S("XR18".into()), Arg::S("1.18".into())],
                                    );
                                    s2.send_to(&encode(&r), from).unwrap();
                                }
                                ("/xremote", _) => {}
                                ("/meters", _) => subscribed = true,
                                (a, 0) => {
                                    let v = p2.lock().unwrap().get(a).cloned().unwrap_or(Arg::F(0.0));
                                    s2.send_to(&encode(&Msg::new(a, vec![v])), from).unwrap();
                                }
                                (a, _) => {
                                    let left = d2.load(Ordering::Relaxed);
                                    if left > 0 {
                                        d2.store(left - 1, Ordering::Relaxed); // «se pierde» en el camino
                                    } else {
                                        p2.lock().unwrap().insert(a.to_string(), m.args[0].clone());
                                    }
                                }
                            }
                        }
                    }
                    if subscribed && !si2.load(Ordering::Relaxed) && last_meter.elapsed() > Duration::from_millis(50) {
                        last_meter = Instant::now();
                        if let Some(c) = *c2.lock().unwrap() {
                            // 3 valores: 0 dB, -6 dB, -60 dB
                            let mut blob = (3i32).to_le_bytes().to_vec();
                            for v in [0i16, -6 * 256, -60 * 256] {
                                blob.extend_from_slice(&v.to_le_bytes());
                            }
                            s2.send_to(&encode(&Msg::new("/meters/0", vec![Arg::B(blob)])), c).unwrap();
                        }
                    }
                }
            });
            Self { addr, params, silent, got, stop, thread: Some(thread), client, sock, drop_sets }
        }

        fn set(&self, a: &str, v: Arg) {
            self.params.lock().unwrap().insert(a.to_string(), v);
        }

        /// Cambio hecho en la propia mesa: se avisa a quien se haya suscrito.
        fn knob(&self, a: &str, v: Arg) {
            self.set(a, v.clone());
            if let Some(c) = *self.client.lock().unwrap() {
                let _ = self.sock.send_to(&encode(&Msg::new(a, vec![v])), c);
            }
        }

        fn received(&self, addr: &str) -> usize {
            self.got.lock().unwrap().iter().filter(|m| m.addr == addr).count()
        }
    }

    impl Drop for FakeMixer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn fast() -> Timing {
        Timing {
            xremote_every: Duration::from_millis(150),
            ping_every: Duration::from_millis(100),
            link_timeout: Duration::from_millis(700),
            meter_retry: Duration::from_millis(400),
        }
    }

    fn wait(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("tiempo agotado esperando: {what}");
    }

    fn client(fake: &FakeMixer, list: Vec<String>) -> Mixer {
        let cfg = Config { enabled: true, ip: fake.addr.ip().to_string(), port: fake.addr.port() };
        Mixer::start(cfg, fast(), list, Arc::new(|| {}))
    }

    #[test]
    fn conecta_lee_el_estado_y_recibe_la_informacion() {
        let fake = FakeMixer::start();
        fake.set("/ch/01/mix/fader", Arg::F(0.75));
        fake.set("/ch/01/config/name", Arg::S("Bombo".into()));
        let mix = client(&fake, vec!["/ch/01/mix/fader".into(), "/ch/01/config/name".into()]);
        wait("conexión", || mix.status() == Status::Connected);
        wait("estado leído", || mix.get_str("/ch/01/config/name").is_some());
        assert_eq!(mix.get_f32("/ch/01/mix/fader"), Some(0.75));
        assert_eq!(mix.get_str("/ch/01/config/name").as_deref(), Some("Bombo"));
        let info = mix.state().info.unwrap();
        assert_eq!(info.model, "XR18");
        assert_eq!(info.name, "XR18-test");
        wait("lectura terminada", || mix.state().sync_left == 0);
    }

    #[test]
    fn mover_un_fader_en_la_app_llega_a_la_mesa_y_al_reves() {
        let fake = FakeMixer::start();
        let mix = client(&fake, vec![]);
        wait("conexión", || mix.status() == Status::Connected);
        mix.set_f32("/ch/02/mix/fader", 0.5);
        // La app lo ve al instante...
        assert_eq!(mix.get_f32("/ch/02/mix/fader"), Some(0.5));
        // ...y la mesa lo recibe.
        wait("la mesa recibe", || fake.params.lock().unwrap().get("/ch/02/mix/fader") == Some(&Arg::F(0.5)));
        // Un mando girado en la mesa llega a la app (la mesa ya tiene la dirección de la app).
        fake.knob("/ch/02/mix/fader", Arg::F(0.9));
        wait("la app se entera", || mix.get_f32("/ch/02/mix/fader") == Some(0.9));
    }

    #[test]
    fn reenvia_un_cambio_que_se_perdio_por_el_camino() {
        let fake = FakeMixer::start();
        let mix = client(&fake, vec![]);
        wait("conexión", || mix.status() == Status::Connected);
        fake.drop_sets.store(2, Ordering::Relaxed); // se pierden los dos primeros envíos
        mix.set_f32("/ch/05/mix/fader", 0.6);
        wait("la mesa acaba recibiéndolo", || fake.params.lock().unwrap().get("/ch/05/mix/fader") == Some(&Arg::F(0.6)));
        wait("la app lo ve confirmado", || mix.get_f32("/ch/05/mix/fader") == Some(0.6));
        assert!(mix.state().resends >= 2);
    }

    #[test]
    fn una_escena_entera_llega_a_la_mesa_aunque_se_pierdan_paquetes() {
        let fake = FakeMixer::start();
        let mix = client(&fake, vec![]);
        wait("conexión", || mix.status() == Status::Connected);
        fake.drop_sets.store(5, Ordering::Relaxed); // se pierden 5 cambios por el camino
        let items: Vec<(String, Arg)> = (0..200).map(|i| (format!("/ch/01/test/{i}"), Arg::F(0.3 + i as f32 / 400.0))).collect();
        mix.apply(items.clone());
        // El estado local ya lo refleja al instante.
        assert_eq!(mix.get_f32("/ch/01/test/199"), Some(0.3 + 199.0 / 400.0));
        let t0 = Instant::now();
        loop {
            let missing: Vec<String> = {
                let p = fake.params.lock().unwrap();
                items.iter().filter(|(a, v)| p.get(a) != Some(v)).map(|(a, _)| a.clone()).collect()
            };
            if missing.is_empty() {
                break;
            }
            if t0.elapsed() > Duration::from_secs(4) {
                panic!("faltan {} de {}; ejemplo {:?}; estado {:?}", missing.len(), items.len(), &missing[..missing.len().min(3)], {
                    let st = mix.state();
                    (st.bulk_left, st.resends, st.tx, st.rx)
                });
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        wait("termina el envío", || mix.state().bulk_left == 0);
        assert!(mix.state().resends >= 1, "debió reenviar lo perdido");
    }

    #[test]
    fn las_ordenes_de_snapshot_van_una_vez_como_entero_y_se_relee_la_mesa() {
        let fake = FakeMixer::start();
        fake.set("/ch/01/mix/fader", Arg::F(0.2));
        let mix = client(&fake, vec!["/ch/01/mix/fader".into()]);
        wait("conexión", || mix.status() == Status::Connected);
        wait("estado", || mix.get_f32("/ch/01/mix/fader") == Some(0.2));
        // La «mesa» cambia al cargar el snapshot.
        fake.set("/ch/01/mix/fader", Arg::F(0.6));
        mix.snap_load(3);
        wait("relee tras cargar", || mix.get_f32("/ch/01/mix/fader") == Some(0.6));
        std::thread::sleep(Duration::from_millis(900));
        let loads: Vec<Msg> = fake.got.lock().unwrap().iter().filter(|m| m.addr == "/-snap/load").cloned().collect();
        assert_eq!(loads.len(), 1, "la orden se manda una sola vez: {loads:?}");
        assert_eq!(loads[0].args, vec![Arg::I(3)], "y como entero");
        assert_eq!(mix.get("/-snap/load"), None, "una orden no se guarda como parámetro");
        // Por la vía de los parámetros también se trata como orden.
        mix.set("/-snap/save", Arg::I(5));
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(fake.received("/-snap/save"), 1);
    }

    #[test]
    fn mantiene_la_suscripcion_y_el_latido() {
        let fake = FakeMixer::start();
        let mix = client(&fake, vec![]);
        wait("conexión", || mix.status() == Status::Connected);
        wait("se renueva /xremote", || fake.received("/xremote") >= 3);
        wait("latidos", || fake.received("/xinfo") >= 4);
        wait("suscripción a medidores", || fake.received("/meters") >= 3);
    }

    #[test]
    fn recibe_medidores_en_db() {
        let fake = FakeMixer::start();
        let mix = client(&fake, vec![]);
        wait("medidores", || mix.state().meters.contains_key(&0));
        let m = mix.state().meters[&0].clone();
        assert_eq!(m, vec![0.0, -6.0, -60.0]);
    }

    #[test]
    fn se_recupera_tras_quitar_el_cable_y_vuelve_a_leer_todo() {
        let fake = FakeMixer::start();
        fake.set("/ch/03/mix/on", Arg::I(1));
        let mix = client(&fake, vec!["/ch/03/mix/on".into()]);
        wait("conexión", || mix.status() == Status::Connected);
        wait("estado", || mix.get_i32("/ch/03/mix/on") == Some(1));
        // Se «quita el cable» y, mientras tanto, alguien silencia el canal en la mesa.
        fake.silent.store(true, Ordering::Relaxed);
        fake.set("/ch/03/mix/on", Arg::I(0));
        wait("detecta la pérdida", || mix.status() == Status::Searching);
        assert!(mix.state().error.is_some());
        // Vuelve el cable.
        fake.silent.store(false, Ordering::Relaxed);
        wait("reconecta", || mix.status() == Status::Connected);
        wait("relee el estado", || mix.get_i32("/ch/03/mix/on") == Some(0));
        assert!(mix.state().reconnects >= 1);
    }

    #[test]
    fn mesa_inexistente_no_cuelga_y_se_puede_cambiar_de_direccion() {
        let fake = FakeMixer::start();
        let cfg = Config { enabled: true, ip: "127.0.0.1".into(), port: 9 }; // nadie escucha
        let mix = Mixer::start(cfg, fast(), vec![], Arc::new(|| {}));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(mix.status(), Status::Searching);
        mix.configure(Config { enabled: true, ip: fake.addr.ip().to_string(), port: fake.addr.port() });
        wait("conexión tras corregir la dirección", || mix.status() == Status::Connected);
        mix.configure(Config { enabled: false, ..Config::default() });
        wait("apagado", || mix.status() == Status::Off);
    }

    #[test]
    fn busca_en_la_difusion_de_cada_red() {
        let v = broadcast_addrs(10024);
        assert_eq!(v[0], SocketAddr::from(([255, 255, 255, 255], 10024)));
        let set: std::collections::HashSet<_> = v.iter().collect();
        assert_eq!(set.len(), v.len(), "sin repetidos");
        assert!(v.iter().all(|a| a.port() == 10024 && !a.ip().is_loopback()));
        #[cfg(unix)]
        {
            // Con alguna red activa con máscara, aparece su dirección de difusión (p. ej. 192.168.1.255).
            let nets: Vec<_> = local_ipv4().into_iter().filter(|(ip, m)| !ip.is_loopback() && !ip.is_link_local() && u32::from(*m) != u32::MAX).collect();
            if let Some((ip, m)) = nets.first() {
                let b = std::net::Ipv4Addr::from(u32::from(*ip) | !u32::from(*m));
                assert!(v.contains(&SocketAddr::from((b, 10024))), "{v:?}");
            }
        }
    }

    #[test]
    fn bloques_de_medidores_con_distintas_cabeceras() {
        let mut le = (2i32).to_le_bytes().to_vec();
        le.extend_from_slice(&(-256i16).to_le_bytes());
        le.extend_from_slice(&(256i16).to_le_bytes());
        assert_eq!(parse_meter_blob(&le), Some(vec![-1.0, 1.0]));
        let mut be = (2i32).to_be_bytes().to_vec();
        be.extend_from_slice(&(-256i16).to_le_bytes());
        be.extend_from_slice(&(256i16).to_le_bytes());
        assert_eq!(parse_meter_blob(&be), Some(vec![-1.0, 1.0]));
        // Sin cabecera válida: todo son valores.
        let raw: Vec<u8> = [(-256i16), 0, 256].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(parse_meter_blob(&raw), Some(vec![-1.0, 0.0, 1.0]));
        assert_eq!(parse_meter_blob(&[1]), None);
    }
}
