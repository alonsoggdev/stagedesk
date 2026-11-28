//! stagedeck-mcp: servidor MCP (stdio) que deja a Claude manejar la app StageDeck abierta.
//!
//! No hace nada por sí mismo: traduce cada herramienta a una orden para el servidor de control local
//! de la app (127.0.0.1, con el token de `~/StageDeck/mcp.json`).

mod protocol;
mod tools;

use protocol::{Backend, Server};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

struct AppClient {
    dir: PathBuf,
}

impl AppClient {
    fn new() -> Self {
        let dir = std::env::var_os("STAGEDECK_DIR").map(PathBuf::from).unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|h| PathBuf::from(h).join("StageDeck"))
                .unwrap_or_else(|| PathBuf::from("StageDeck"))
        });
        Self { dir }
    }

    fn not_running(&self, why: &str) -> String {
        format!(
            "StageDeck no está abierta o no admite el control desde Claude ({why}). Pide al usuario que abra la app y \
             compruebe en la ventana «Claude» que «Permitir el control desde Claude» está marcado."
        )
    }
}

impl Backend for AppClient {
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let file = self.dir.join("mcp.json");
        let text = std::fs::read_to_string(&file).map_err(|_| self.not_running(&format!("no existe {}", file.display())))?;
        let info: Value = serde_json::from_str(&text).map_err(|_| self.not_running("mcp.json ilegible"))?;
        let port = info.get("port").and_then(|p| p.as_u64()).ok_or_else(|| self.not_running("mcp.json sin puerto"))? as u16;
        let token = info.get("token").and_then(|t| t.as_str()).ok_or_else(|| self.not_running("mcp.json sin token"))?;
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let conn = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| self.not_running(&format!("sin conexión: {e}")))?;
        let _ = conn.set_read_timeout(Some(Duration::from_secs(40)));
        let mut w = conn.try_clone().map_err(|e| e.to_string())?;
        let req = json!({"id": 1, "token": token, "method": method, "params": params});
        writeln!(w, "{req}").map_err(|e| format!("No se pudo enviar a StageDeck: {e}"))?;
        let mut line = String::new();
        BufReader::new(conn).read_line(&mut line).map_err(|e| format!("StageDeck no contestó: {e}"))?;
        let resp: Value = serde_json::from_str(&line).map_err(|_| "Respuesta no válida de StageDeck".to_string())?;
        if resp.get("ok").and_then(|o| o.as_bool()) == Some(true) {
            Ok(resp.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(resp.get("error").and_then(|e| e.as_str()).unwrap_or("Error desconocido").to_string())
        }
    }
}

fn main() {
    let mut server = Server::new(AppClient::new());
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = server.handle(&line) {
            let mut out = stdout.lock();
            if writeln!(out, "{resp}").is_err() || out.flush().is_err() {
                break;
            }
        }
    }
}
