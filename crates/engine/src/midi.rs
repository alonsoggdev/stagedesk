//! Entrada MIDI en un hilo propio, con reconexión automática si el cable se suelta.
//!
//! El hilo revisa cada poco qué entradas existen: conecta las que se quieren usar, y suelta las que
//! han desaparecido para volver a conectarlas cuando reaparezcan. Los mensajes se entregan por un
//! canal, sin tocar nunca el hilo de audio.

use midir::{Ignore, MidiInput, MidiInputConnection};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct RawMsg {
    pub port: String,
    pub bytes: Vec<u8>,
}

#[derive(Default, Clone)]
pub struct HubStatus {
    /// Entradas MIDI que existen ahora.
    pub available: Vec<String>,
    /// Entradas a las que estamos conectados.
    pub connected: Vec<String>,
    /// Último mensaje recibido: cuándo, de qué entrada y qué bytes.
    pub last: Option<(Instant, String, Vec<u8>)>,
    pub error: Option<String>,
}

enum Cmd {
    Ports(Vec<String>),
    Enabled(bool),
    Stop,
}

pub struct MidiHub {
    pub rx: Receiver<RawMsg>,
    pub status: Arc<Mutex<HubStatus>>,
    cmd: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

/// ¿Hay que usar esta entrada? Lista vacía = todas.
pub fn wanted(list: &[String], name: &str) -> bool {
    list.is_empty() || list.iter().any(|p| p == name)
}

impl MidiHub {
    /// `wake` se llama al llegar un mensaje (para despertar la interfaz).
    pub fn start(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = channel::<RawMsg>();
        let (cmd, cmd_rx) = channel::<Cmd>();
        let status = Arc::new(Mutex::new(HubStatus::default()));
        let st = status.clone();
        let thread = std::thread::Builder::new()
            .name("midi-hub".into())
            .spawn(move || run(tx, cmd_rx, st, wake))
            .ok();
        Self { rx, status, cmd, thread }
    }

    pub fn set_ports(&self, ports: Vec<String>) {
        let _ = self.cmd.send(Cmd::Ports(ports));
    }

    pub fn set_enabled(&self, on: bool) {
        let _ = self.cmd.send(Cmd::Enabled(on));
    }

    pub fn status(&self) -> HubStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for MidiHub {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(tx: Sender<RawMsg>, cmd_rx: Receiver<Cmd>, status: Arc<Mutex<HubStatus>>, wake: Arc<dyn Fn() + Send + Sync>) {
    let mut wanted_ports: Vec<String> = vec![];
    let mut enabled = true;
    let mut conns: HashMap<String, MidiInputConnection<()>> = HashMap::new();
    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(800)) {
            Ok(Cmd::Ports(p)) => {
                wanted_ports = p;
                // Se sueltan las que ya no se quieren; las nuevas se conectan en esta misma vuelta.
                conns.retain(|n, _| wanted(&wanted_ports, n));
            }
            Ok(Cmd::Enabled(e)) => {
                enabled = e;
                if !e {
                    conns.clear();
                }
            }
            Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let scan = match MidiInput::new("stagedeck-scan") {
            Ok(s) => s,
            Err(e) => {
                if let Ok(mut s) = status.lock() {
                    s.error = Some(format!("MIDI no disponible: {e}"));
                }
                continue;
            }
        };
        let ports = scan.ports();
        let names: Vec<String> = ports.iter().map(|p| scan.port_name(p).unwrap_or_default()).collect();

        // Las entradas que han desaparecido se sueltan para poder reconectarlas luego.
        conns.retain(|n, _| names.contains(n));

        let mut error = None;
        if enabled {
            for (port, name) in ports.iter().zip(names.iter()) {
                if conns.contains_key(name) || !wanted(&wanted_ports, name) {
                    continue;
                }
                let mut input = match MidiInput::new("stagedeck-in") {
                    Ok(i) => i,
                    Err(e) => {
                        error = Some(format!("{e}"));
                        continue;
                    }
                };
                input.ignore(Ignore::SysexAndTime);
                let tx = tx.clone();
                let wake = wake.clone();
                let st = status.clone();
                let port_name = name.clone();
                let res = input.connect(
                    port,
                    "stagedeck-in",
                    move |_, bytes, _| {
                        if let Ok(mut s) = st.lock() {
                            s.last = Some((Instant::now(), port_name.clone(), bytes.to_vec()));
                        }
                        let _ = tx.send(RawMsg { port: port_name.clone(), bytes: bytes.to_vec() });
                        wake();
                    },
                    (),
                );
                match res {
                    Ok(c) => {
                        conns.insert(name.clone(), c);
                    }
                    Err(e) => error = Some(format!("No se pudo abrir «{name}»: {e}")),
                }
            }
        }

        if let Ok(mut s) = status.lock() {
            s.available = names;
            s.connected = {
                let mut v: Vec<String> = conns.keys().cloned().collect();
                v.sort();
                v
            };
            s.error = error;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lista_vacia_significa_todas_las_entradas() {
        assert!(wanted(&[], "Cualquiera"));
        let l = vec!["Pedal".to_string()];
        assert!(wanted(&l, "Pedal"));
        assert!(!wanted(&l, "XR18"));
    }

    #[test]
    fn el_hilo_arranca_y_se_detiene_sin_colgarse() {
        let hub = MidiHub::start(Arc::new(|| {}));
        std::thread::sleep(Duration::from_millis(150));
        let _ = hub.status();
        hub.set_ports(vec!["no-existe".into()]);
        drop(hub); // debe terminar
    }
}
