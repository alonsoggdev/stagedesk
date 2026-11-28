//! Protocolo MCP sobre JSON-RPC 2.0 (transporte stdio, un mensaje por línea).

use crate::tools::{self, Tool};
use serde_json::{json, Value};

pub const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// A quién se le pasan las órdenes: la app real o, en las pruebas, un simulador.
pub trait Backend {
    fn call(&self, method: &str, params: Value) -> Result<Value, String>;
}

pub struct Server<B: Backend> {
    backend: B,
    tools: Vec<Tool>,
}

fn ok(id: &Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn err(id: &Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

const MAX_TEXT: usize = 60_000;

impl<B: Backend> Server<B> {
    pub fn new(backend: B) -> Self {
        Self { backend, tools: tools::all() }
    }

    fn tool_list(&self) -> Value {
        json!(self
            .tools
            .iter()
            .map(|t| json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": t.schema,
                "annotations": {"readOnlyHint": t.read_only, "destructiveHint": t.destructive},
            }))
            .collect::<Vec<_>>())
    }

    fn call_tool(&self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params.get("name").and_then(|n| n.as_str()).ok_or((-32602, "Falta el nombre de la herramienta".to_string()))?;
        let tool = self.tools.iter().find(|t| t.name == name).ok_or((-32602, format!("Herramienta desconocida: {name}")))?;
        let args = params.get("arguments").cloned().unwrap_or(Value::Null);
        // Los fallos de uso se devuelven como resultado con isError, para que Claude pueda corregirlos.
        let result = tools::validate(&tool.schema, &args).and_then(|_| self.backend.call(name, if args.is_null() { json!({}) } else { args }));
        Ok(match result {
            Ok(v) => {
                let mut text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string());
                if text.len() > MAX_TEXT {
                    let mut cut = MAX_TEXT;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    text.truncate(cut);
                    text.push_str("\n… (respuesta recortada)");
                }
                json!({"content": [{"type": "text", "text": text}], "isError": false})
            }
            Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
        })
    }

    /// Procesa una línea de entrada. Devuelve la línea de respuesta, o `None` si era una notificación.
    pub fn handle(&mut self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return Some(err(&Value::Null, -32700, "JSON no válido")),
        };
        if msg.is_array() {
            return Some(err(&Value::Null, -32600, "No se admiten lotes de mensajes"));
        }
        let method = msg.get("method").and_then(|m| m.as_str());
        let id = msg.get("id").cloned();
        let (Some(method), Some(id)) = (method, id) else {
            return None; // notificación o respuesta del cliente: no se contesta
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        Some(match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
                let version = if SUPPORTED.contains(&asked) { asked } else { SUPPORTED[0] };
                ok(
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": {"tools": {"listChanged": false}},
                        "serverInfo": {"name": "stagedeck", "title": "StageDeck", "version": env!("CARGO_PKG_VERSION")},
                        "instructions": tools::GUIDE,
                    }),
                )
            }
            "ping" => ok(&id, json!({})),
            "tools/list" => ok(&id, json!({"tools": self.tool_list()})),
            "tools/call" => match self.call_tool(&params) {
                Ok(r) => ok(&id, r),
                Err((code, m)) => err(&id, code, &m),
            },
            _ => err(&id, -32601, &format!("Método no soportado: {method}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Mock {
        calls: RefCell<Vec<(String, Value)>>,
        reply: Result<Value, String>,
    }

    impl Backend for &Mock {
        fn call(&self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.borrow_mut().push((method.to_string(), params));
            self.reply.clone()
        }
    }

    fn mock(reply: Result<Value, String>) -> Mock {
        Mock { calls: RefCell::new(vec![]), reply }
    }

    fn req(s: &mut Server<&Mock>, v: Value) -> Value {
        serde_json::from_str(&s.handle(&v.to_string()).expect("respuesta")).unwrap()
    }

    #[test]
    fn saludo_inicial_y_version() {
        let m = mock(Ok(json!({})));
        let mut s = Server::new(&m);
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}));
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r["result"]["serverInfo"]["name"], "stagedeck");
        assert!(r["result"]["capabilities"]["tools"].is_object());
        assert!(r["result"]["instructions"].as_str().unwrap().contains("TIEMPOS"));
        // Versión desconocida: se propone la más reciente.
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}));
        assert_eq!(r["result"]["protocolVersion"], SUPPORTED[0]);
        // Las notificaciones no se contestan.
        assert!(s.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        assert_eq!(req(&mut s, json!({"jsonrpc":"2.0","id":3,"method":"ping"}))["result"], json!({}));
    }

    #[test]
    fn lista_de_herramientas_completa_y_bien_formada() {
        let m = mock(Ok(json!({})));
        let mut s = Server::new(&m);
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
        let tools = r["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 35, "{}", tools.len());
        let mut names = std::collections::HashSet::new();
        for t in tools {
            let n = t["name"].as_str().unwrap();
            assert!(names.insert(n), "nombre repetido {n}");
            assert!(n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{n}");
            assert!(!t["description"].as_str().unwrap().is_empty());
            let sc = &t["inputSchema"];
            assert_eq!(sc["type"], "object", "{n}");
            let props = sc["properties"].as_object().unwrap();
            for req in sc["required"].as_array().unwrap() {
                assert!(props.contains_key(req.as_str().unwrap()), "{n}: obligatorio inexistente");
            }
            assert!(t["annotations"]["readOnlyHint"].is_boolean());
        }
        for must in ["get_status", "update_song", "edit_clips", "live_control", "xr18_set", "xr18_scene", "set_midi", "add_stems"] {
            assert!(names.contains(must), "falta {must}");
        }
        // Las de solo lectura no pueden ser destructivas.
        for t in tools {
            assert!(!(t["annotations"]["readOnlyHint"] == true && t["annotations"]["destructiveHint"] == true));
        }
    }

    #[test]
    fn llamar_a_una_herramienta_reenvia_a_la_app() {
        let m = mock(Ok(json!({"id": 4})));
        let mut s = Server::new(&m);
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"create_song","arguments":{"name":"Tema","bpm":97.5}}}));
        assert_eq!(r["result"]["isError"], false);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("\"id\": 4"));
        assert_eq!(m.calls.borrow()[0], ("create_song".to_string(), json!({"name":"Tema","bpm":97.5})));
        // Sin argumentos se manda un objeto vacío.
        req(&mut s, json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"get_status"}}));
        assert_eq!(m.calls.borrow()[1], ("get_status".to_string(), json!({})));
    }

    #[test]
    fn errores_de_la_app_y_de_uso_llegan_como_error_de_herramienta() {
        let m = mock(Err("La edición está bloqueada".into()));
        let mut s = Server::new(&m);
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"delete_song","arguments":{"id":3}}}));
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("bloqueada"));
        // Argumentos mal formados: no llegan a la app.
        let before = m.calls.borrow().len();
        for (args, expect) in [
            (json!({}), "obligatorio"),
            (json!({"id": "tres"}), "tipo integer"),
            (json!({"id": 3, "extra": 1}), "desconocido"),
        ] {
            let r = req(&mut s, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"delete_song","arguments":args}}));
            assert_eq!(r["result"]["isError"], true);
            assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains(expect), "{r}");
        }
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"transport","arguments":{"action":"explotar"}}}));
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("uno de"));
        assert_eq!(m.calls.borrow().len(), before);
    }

    #[test]
    fn errores_de_protocolo() {
        let m = mock(Ok(json!({})));
        let mut s = Server::new(&m);
        let r: Value = serde_json::from_str(&s.handle("esto no es json").unwrap()).unwrap();
        assert_eq!(r["error"]["code"], -32700);
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":1,"method":"no/existe"}));
        assert_eq!(r["error"]["code"], -32601);
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"inventada","arguments":{}}}));
        assert_eq!(r["error"]["code"], -32602);
        let r: Value = serde_json::from_str(&s.handle("[]").unwrap()).unwrap();
        assert_eq!(r["error"]["code"], -32600);
        // Una respuesta del cliente (sin method) se ignora.
        assert!(s.handle(r#"{"jsonrpc":"2.0","id":5,"result":{}}"#).is_none());
        // El id puede ser texto.
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":"abc","method":"ping"}));
        assert_eq!(r["id"], "abc");
    }

    #[test]
    fn respuestas_enormes_se_recortan() {
        let big = "ñ".repeat(100_000);
        let m = mock(Ok(json!({"x": big})));
        let mut s = Server::new(&m);
        let r = req(&mut s, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_status"}}));
        let t = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(t.len() < 62_000 && t.ends_with("recortada)"));
    }
}
