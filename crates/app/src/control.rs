//! Servidor de control local: lo usa el programa `stagedeck-mcp` para que Claude maneje la app.
//!
//! Solo escucha en 127.0.0.1 (nunca en la red), en un puerto aleatorio, y cada petición lleva un token
//! secreto que se escribe en `~/StageDeck/mcp.json` al abrir la app y se borra al cerrarla. Las
//! peticiones se ejecutan en el hilo de la interfaz, nunca en el del audio.

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Request {
    pub method: String,
    pub params: Value,
    pub reply: Sender<Result<Value, String>>,
}

#[derive(Default)]
pub struct Info {
    pub port: u16,
    pub calls: u64,
    pub recent: VecDeque<String>,
}

pub struct Server {
    pub rx: Receiver<Request>,
    pub info: Arc<Mutex<Info>>,
    pub token_file: PathBuf,
    enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

fn random_token() -> String {
    let mut b = [0u8; 24];
    if getrandom::fill(&mut b).is_err() {
        // Sin fuente de azar del sistema no se abre el servidor.
        return String::new();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn same(a: &str, b: &str) -> bool {
    // Comparación en tiempo constante.
    if a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Server {
    pub fn start(dir: &Path, enabled: bool, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Server, String> {
        let token = random_token();
        if token.is_empty() {
            return Err("No hay fuente de números aleatorios para crear el token".into());
        }
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("No se pudo abrir el puerto local: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let token_file = dir.join("mcp.json");
        let body = json!({"app": "StageDeck", "version": env!("CARGO_PKG_VERSION"), "port": port, "token": token, "pid": std::process::id()});
        std::fs::write(&token_file, serde_json::to_string_pretty(&body).unwrap_or_default()).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600));
        }

        let (tx, rx) = channel::<Request>();
        let info = Arc::new(Mutex::new(Info { port, ..Default::default() }));
        let enabled = Arc::new(AtomicBool::new(enabled));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (info, enabled, stop) = (info.clone(), enabled.clone(), stop.clone());
            std::thread::Builder::new()
                .name("control".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((conn, _)) => {
                                let (tx, info, enabled, token, wake) = (tx.clone(), info.clone(), enabled.clone(), token.clone(), wake.clone());
                                let _ = std::thread::Builder::new().name("control-conn".into()).spawn(move || handle(conn, tx, info, enabled, token, wake));
                            }
                            Err(_) => std::thread::sleep(Duration::from_millis(25)),
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Server { rx, info, token_file, enabled, stop })
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    #[allow(dead_code)]
    pub fn port(&self) -> u16 {
        self.info.lock().map(|i| i.port).unwrap_or(0)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.token_file);
    }
}

fn handle(conn: TcpStream, tx: Sender<Request>, info: Arc<Mutex<Info>>, enabled: Arc<AtomicBool>, token: String, wake: Arc<dyn Fn() + Send + Sync>) {
    let _ = conn.set_nonblocking(false);
    let _ = conn.set_read_timeout(Some(Duration::from_secs(120)));
    let Ok(mut out) = conn.try_clone() else { return };
    let reader = BufReader::new(conn);
    for line in reader.lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Err(e) => json!({"ok": false, "error": format!("JSON no válido: {e}")}),
            Ok(v) => {
                let id = v.get("id").cloned().unwrap_or(Value::Null);
                let given = v.get("token").and_then(|t| t.as_str()).unwrap_or("");
                let method = v.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
                let r: Result<Value, String> = if !same(given, &token) {
                    Err("Token no válido".into())
                } else if !enabled.load(Ordering::Relaxed) {
                    Err("El control por MCP está desactivado en StageDeck (ventana «Claude (MCP)»)".into())
                } else if method.is_empty() {
                    Err("Falta «method»".into())
                } else {
                    let (rtx, rrx) = channel();
                    let params = v.get("params").cloned().unwrap_or(Value::Null);
                    if tx.send(Request { method: method.clone(), params, reply: rtx }).is_err() {
                        Err("StageDeck se está cerrando".into())
                    } else {
                        wake();
                        match rrx.recv_timeout(Duration::from_secs(25)) {
                            Ok(r) => r,
                            Err(_) => Err("StageDeck no respondió a tiempo".into()),
                        }
                    }
                };
                if let Ok(mut i) = info.lock() {
                    i.calls += 1;
                    let ok = if r.is_ok() { "✔" } else { "✖" };
                    i.recent.push_back(format!("{ok} {method}"));
                    while i.recent.len() > 12 {
                        i.recent.pop_front();
                    }
                }
                match r {
                    Ok(res) => json!({"id": id, "ok": true, "result": res}),
                    Err(e) => json!({"id": id, "ok": false, "error": e}),
                }
            }
        };
        if writeln!(out, "{resp}").is_err() || out.flush().is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(port: u16, line: &str) -> Value {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        writeln!(c, "{line}").unwrap();
        let mut r = BufReader::new(c);
        let mut s = String::new();
        r.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sd-ctl-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn exige_token_y_ejecuta_en_el_hilo_que_recibe() {
        let d = dir("a");
        let srv = Server::start(&d, true, Arc::new(|| {})).unwrap();
        let info: Value = serde_json::from_str(&std::fs::read_to_string(&srv.token_file).unwrap()).unwrap();
        let (port, token) = (info["port"].as_u64().unwrap() as u16, info["token"].as_str().unwrap().to_string());
        assert_eq!(port, srv.port());
        assert_eq!(token.len(), 48);

        // Sin token o con uno falso: rechazado, y nada llega al hilo de la app.
        let r = ask(port, r#"{"id":1,"method":"get_status"}"#);
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("Token"));
        let r = ask(port, &format!(r#"{{"id":2,"token":"{}","method":"x"}}"#, "0".repeat(48)));
        assert_eq!(r["ok"], false);
        assert!(srv.rx.try_recv().is_err());

        // Con el token correcto, la petición llega y la respuesta vuelve.
        let t = token.clone();
        let h = std::thread::spawn(move || ask(port, &format!(r#"{{"id":3,"token":"{t}","method":"eco","params":{{"a":5}}}}"#)));
        let req = srv.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(req.method, "eco");
        assert_eq!(req.params["a"], 5);
        req.reply.send(Ok(json!({"visto": req.params["a"]}))).unwrap();
        let r = h.join().unwrap();
        assert_eq!((r["ok"].clone(), r["id"].clone(), r["result"]["visto"].clone()), (json!(true), json!(3), json!(5)));

        // Un error de la app llega como error.
        let t = token.clone();
        let h = std::thread::spawn(move || ask(port, &format!(r#"{{"id":4,"token":"{t}","method":"falla"}}"#)));
        srv.rx.recv_timeout(Duration::from_secs(5)).unwrap().reply.send(Err("no se puede".into())).unwrap();
        let r = h.join().unwrap();
        assert_eq!((r["ok"].clone(), r["error"].clone()), (json!(false), json!("no se puede")));

        // JSON roto: error claro y la conexión sigue viva.
        let r = ask(port, "esto no es json");
        assert!(r["error"].as_str().unwrap().contains("JSON"));
        assert_eq!(srv.info.lock().unwrap().calls, 4);
        drop(srv);
        assert!(!d.join("mcp.json").exists(), "el token se borra al cerrar");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn desactivado_rechaza_todo_y_se_puede_reactivar() {
        let d = dir("b");
        let srv = Server::start(&d, false, Arc::new(|| {})).unwrap();
        let info: Value = serde_json::from_str(&std::fs::read_to_string(&srv.token_file).unwrap()).unwrap();
        let (port, token) = (info["port"].as_u64().unwrap() as u16, info["token"].as_str().unwrap().to_string());
        let r = ask(port, &format!(r#"{{"id":1,"token":"{token}","method":"get_status"}}"#));
        assert!(r["error"].as_str().unwrap().contains("desactivado"));
        assert!(srv.rx.try_recv().is_err());
        srv.set_enabled(true);
        let t = token.clone();
        let h = std::thread::spawn(move || ask(port, &format!(r#"{{"id":2,"token":"{t}","method":"get_status"}}"#)));
        srv.rx.recv_timeout(Duration::from_secs(5)).unwrap().reply.send(Ok(json!({}))).unwrap();
        assert_eq!(h.join().unwrap()["ok"], true);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dos_servidores_usan_puertos_distintos() {
        let (d1, d2) = (dir("c1"), dir("c2"));
        let a = Server::start(&d1, true, Arc::new(|| {})).unwrap();
        let b = Server::start(&d2, true, Arc::new(|| {})).unwrap();
        assert_ne!(a.port(), b.port());
        let _ = std::fs::remove_dir_all(&d1);
        let _ = std::fs::remove_dir_all(&d2);
    }
}
