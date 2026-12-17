//! Listado y selección de hosts y dispositivos de audio y MIDI.

use anyhow::{anyhow, bail, Result};
use cpal::traits::{DeviceTrait, HostTrait};

fn matches(name: &str, wanted: &str) -> bool {
    name.to_lowercase().contains(&wanted.to_lowercase())
}

pub fn pick_host(wanted: Option<&str>) -> Result<cpal::Host> {
    match wanted {
        None => Ok(cpal::default_host()),
        Some(w) => {
            for id in cpal::available_hosts() {
                if matches(id.name(), w) {
                    return cpal::host_from_id(id)
                        .map_err(|e| anyhow!("No se pudo abrir el host {}: {e}", id.name()));
                }
            }
            let names: Vec<_> = cpal::available_hosts().iter().map(|h| h.name()).collect();
            bail!("No hay un host de audio llamado «{w}». Disponibles: {names:?}")
        }
    }
}

pub fn pick_output(host: &cpal::Host, wanted: Option<&str>) -> Result<cpal::Device> {
    match wanted {
        None => host
            .default_output_device()
            .ok_or_else(|| anyhow!("No hay dispositivo de salida por defecto")),
        Some(w) => {
            let devs = host
                .output_devices()
                .map_err(|e| anyhow!("No se pudieron listar los dispositivos: {e}"))?;
            let mut names = Vec::new();
            for d in devs {
                let name = d.description().map(|x| x.name().to_string()).unwrap_or_default();
                if matches(&name, w) {
                    return Ok(d);
                }
                names.push(name);
            }
            bail!("No hay ningún dispositivo de salida que contenga «{w}». Disponibles: {names:?}")
        }
    }
}

/// Nombres de los dispositivos de salida del host (sin repetidos).
pub fn output_names(host: Option<&str>) -> Vec<String> {
    let Ok(host) = pick_host(host) else { return vec![] };
    let Ok(devs) = host.output_devices() else { return vec![] };
    let mut v: Vec<String> = devs.filter_map(|d| d.description().ok().map(|x| x.name().to_string())).collect();
    v.sort();
    v.dedup();
    v
}

/// Mayor número de canales de salida que el dispositivo admite a esa frecuencia.
pub fn max_channels(host: Option<&str>, device: Option<&str>, rate: u32) -> Result<u16> {
    let host = pick_host(host)?;
    let dev = pick_output(&host, device)?;
    let cfgs = dev
        .supported_output_configs()
        .map_err(|e| anyhow!("No se pudieron leer las configuraciones: {e}"))?;
    cfgs.filter(|c| c.min_sample_rate() <= rate && rate <= c.max_sample_rate())
        .map(|c| c.channels())
        .max()
        .ok_or_else(|| anyhow!("El dispositivo no admite {rate} Hz"))
}

/// Imprime hosts, dispositivos de salida con sus configuraciones, y entradas MIDI.
pub fn print_all() {
    let default_host = cpal::default_host().id();
    for id in cpal::available_hosts() {
        let Ok(host) = cpal::host_from_id(id) else { continue };
        println!(
            "\nHost de audio: {}{}",
            id.name(),
            if id == default_host { "  (por defecto)" } else { "" }
        );
        let default_name = host
            .default_output_device()
            .and_then(|d| d.description().ok().map(|x| x.name().to_string()));
        let Ok(devs) = host.output_devices() else {
            println!("  (no se pudieron listar los dispositivos)");
            continue;
        };
        for d in devs {
            let name = d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "?".into());
            let mark = if Some(&name) == default_name.as_ref() { "  (por defecto)" } else { "" };
            println!("  Salida: {name}{mark}");
            match d.supported_output_configs() {
                Ok(cfgs) => {
                    use std::collections::{BTreeMap, BTreeSet};
                    // canales -> (frecuencias, formatos, búfer mínimo y máximo)
                    let mut by: BTreeMap<u16, (BTreeSet<(u32, u32)>, BTreeSet<String>, u32, u32)> = BTreeMap::new();
                    for c in cfgs {
                        let e = by
                            .entry(c.channels())
                            .or_insert((BTreeSet::new(), BTreeSet::new(), u32::MAX, 0));
                        e.0.insert((c.min_sample_rate(), c.max_sample_rate()));
                        e.1.insert(format!("{:?}", c.sample_format()));
                        if let cpal::SupportedBufferSize::Range { min, max } = c.buffer_size() {
                            e.2 = e.2.min(*min);
                            e.3 = e.3.max(*max);
                        }
                    }
                    for (ch, (rates, fmts, bmin, bmax)) in by {
                        let r: Vec<String> = rates
                            .iter()
                            .map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") })
                            .collect();
                        let buf = if bmax == 0 { "búfer ?".to_string() } else { format!("búfer {bmin}-{bmax}") };
                        println!(
                            "     {:>2} canales · {} Hz · {} · {}",
                            ch,
                            r.join(", "),
                            fmts.into_iter().collect::<Vec<_>>().join("/"),
                            buf
                        );
                    }
                }
                Err(e) => println!("     (sin configuraciones: {e})"),
            }
        }
        // Entradas (lo que usa el grabador del directo).
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                let name = d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "?".into());
                let chans = d
                    .supported_input_configs()
                    .map(|c| c.map(|c| c.channels()).max().unwrap_or(0))
                    .map(|n| format!("hasta {n} canales"))
                    .unwrap_or_else(|e| format!("sin configuraciones: {e}"));
                println!("  Entrada: {name} · {chans}");
            }
        }
    }

    #[cfg(not(target_os = "android"))]
    print_midi();
}

#[cfg(not(target_os = "android"))]
fn print_midi() {
    println!("\nEntradas MIDI:");
    match midir::MidiInput::new("stagedeck-list") {
        Ok(input) => {
            let ports = input.ports();
            if ports.is_empty() {
                println!("  (ninguna conectada)");
            }
            for p in ports {
                println!("  {}", input.port_name(&p).unwrap_or_else(|_| "?".into()));
            }
        }
        Err(e) => println!("  (no se pudo iniciar MIDI: {e})"),
    }
}
