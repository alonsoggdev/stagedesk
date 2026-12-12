//! Proyecto portátil (`.stagedeck`): un zip con la biblioteca entera (canciones, setlists y ajustes) y
//! todos los audios, para pasarlo a otro ordenador y dejarlo exactamente igual.

use crate::{resolve_path, Library};
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const EXTENSION: &str = "stagedeck";
const LIBRARY: &str = "biblioteca.json";
const AUDIO: &str = "audio";

/// Escribe el proyecto en `dest`. Las rutas de `lib` son relativas a `base`.
/// Si falta algún audio no se exporta nada: el proyecto llegaría incompleto.
pub fn export(lib: &Library, base: &Path, dest: &Path) -> Result<usize> {
    let mut lib = lib.clone();
    let mut names: HashMap<PathBuf, String> = HashMap::new();
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for track in lib.songs.iter_mut().flat_map(|s| s.tracks.iter_mut()) {
        let src = resolve_path(&track.path, base);
        if !src.is_file() {
            missing.push(src.display().to_string());
            continue;
        }
        let name = names.entry(src.clone()).or_insert_with(|| {
            let file = src.file_name().map(|n| n.to_string_lossy().replace('\\', "_")).unwrap_or_else(|| "audio.wav".into());
            // El número delante evita choques entre archivos que se llaman igual en carpetas distintas.
            let name = format!("{AUDIO}/{:04}-{file}", files.len() + 1);
            files.push((src.clone(), name.clone()));
            name
        });
        track.path = name.clone();
    }
    if !missing.is_empty() {
        missing.sort();
        missing.dedup();
        bail!("Faltan {} archivos de audio; no se ha exportado. El primero: {}", missing.len(), missing[0]);
    }

    let tmp = dest.with_extension("stagedeck.tmp");
    let result = write_zip(&lib, &files, &tmp).and_then(|_| {
        std::fs::rename(&tmp, dest).with_context(|| format!("No se pudo guardar {}", dest.display()))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map(|_| files.len())
}

fn write_zip(lib: &Library, files: &[(PathBuf, String)], path: &Path) -> Result<()> {
    let file = File::create(path).with_context(|| format!("No se pudo crear {}", path.display()))?;
    let mut zip = ZipWriter::new(file);
    // Sin comprimir (el audio apenas encoge y así es rápido); zip64 por si pasa de 4 GB.
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored).large_file(true);
    zip.start_file(LIBRARY, opts)?;
    serde_json::to_writer_pretty(&mut zip, lib)?;
    for (src, name) in files {
        let mut input = File::open(src).with_context(|| format!("No se pudo leer {}", src.display()))?;
        zip.start_file(name.as_str(), opts)?;
        std::io::copy(&mut input, &mut zip)?;
    }
    zip.finish()?;
    Ok(())
}

/// Descomprime el proyecto en una carpeta nueva dentro de `into` y devuelve la ruta de su biblioteca.
/// Nunca pisa nada que ya exista.
pub fn import(bundle: &Path, into: &Path) -> Result<PathBuf> {
    let file = File::open(bundle).with_context(|| format!("No se pudo abrir {}", bundle.display()))?;
    let mut zip = ZipArchive::new(file).context("El archivo no es un proyecto de StageDeck válido")?;
    let stem = bundle.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "proyecto".into());
    std::fs::create_dir_all(into).with_context(|| format!("No se pudo crear {}", into.display()))?;
    let mut dir = into.join(&stem);
    let mut n = 2;
    while dir.exists() {
        dir = into.join(format!("{stem} ({n})"));
        n += 1;
    }
    let tmp = into.join(format!(".importando-{}", std::process::id()));
    let result = extract(&mut zip, &tmp).and_then(|_| {
        Library::load(&tmp.join(LIBRARY))?;
        std::fs::rename(&tmp, &dir).with_context(|| format!("No se pudo crear {}", dir.display()))
    });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    result.map(|_| dir.join(LIBRARY))
}

fn extract(zip: &mut ZipArchive<File>, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir.join(AUDIO))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        // Solo la biblioteca y archivos sueltos dentro de «audio»: nada que pueda escribir fuera.
        let ok = name == LIBRARY
            || name
                .strip_prefix("audio/")
                .is_some_and(|f| !f.is_empty() && f != ".." && f != "." && !f.contains(['/', '\\', ':']));
        if !ok {
            bail!("El proyecto contiene un archivo no esperado: {name}");
        }
        let mut out = File::create(dir.join(&name))?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SetItem, Setlist, Song, TrackDef};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("stagedeck-bundle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn exportar_e_importar_lo_deja_todo_igual() {
        let d = tmp("ida");
        for sub in ["a", "b"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
            std::fs::write(d.join(sub).join("bombo.wav"), sub).unwrap();
        }
        let mut lib = Library::default();
        lib.audio.click_out = 3;
        let tr = |p: &str| TrackDef { path: p.into(), ..Default::default() };
        let id = lib.add_song(Song { name: "Una".into(), tracks: vec![tr("a/bombo.wav"), tr("b/bombo.wav")], ..Default::default() });
        lib.add_setlist(Setlist { items: vec![SetItem::new(id), SetItem::new_guide("Bis")], ..Default::default() });

        let out = d.join("bolo.stagedeck");
        assert_eq!(export(&lib, &d, &out).unwrap(), 2);
        let json = import(&out, &d.join("destino")).unwrap();
        let got = Library::load(&json).unwrap();
        assert_eq!(got.audio, lib.audio);
        assert_eq!(got.setlists, lib.setlists);
        let base = json.parent().unwrap();
        for (t, expected) in got.songs[0].tracks.iter().zip(["a", "b"]) {
            assert_eq!(std::fs::read_to_string(resolve_path(&t.path, base)).unwrap(), expected);
        }
        // Importar otra vez no pisa lo anterior.
        assert_ne!(import(&out, &d.join("destino")).unwrap(), json);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn si_falta_un_audio_no_se_exporta() {
        let d = tmp("falta");
        let mut lib = Library::default();
        lib.add_song(Song { tracks: vec![TrackDef { path: "no-esta.wav".into(), ..Default::default() }], ..Default::default() });
        let out = d.join("x.stagedeck");
        assert!(export(&lib, &d, &out).is_err());
        assert!(!out.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rechaza_rutas_peligrosas() {
        let d = tmp("malo");
        let out = d.join("malo.stagedeck");
        let mut z = ZipWriter::new(File::create(&out).unwrap());
        z.start_file("audio/../../fuera.txt", SimpleFileOptions::default().compression_method(CompressionMethod::Stored)).unwrap();
        z.finish().unwrap();
        assert!(import(&out, &d.join("destino")).is_err());
        assert!(!d.join("fuera.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
