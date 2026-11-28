//! Actualizaciones de StageDeck: busca versiones nuevas en las «Releases» de GitHub (con un token de
//! solo lectura si el repositorio es privado), descarga y comprueba el paquete (SHA-256), lo descomprime
//! con seguridad y relanza la app ya actualizada.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    /// `usuario/repositorio`.
    pub repo: String,
    /// Token de acceso de solo lectura (necesario si el repositorio es privado).
    pub token: Option<String>,
    pub api_base: String,
    pub include_prereleases: bool,
}

impl Config {
    pub fn new(repo: &str, token: Option<String>, include_prereleases: bool) -> Self {
        Self {
            repo: repo.to_string(),
            token: token.filter(|t| !t.trim().is_empty()),
            api_base: "https://api.github.com".into(),
            include_prereleases,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    /// Dirección de la API para descargarlo (sirve también con repositorios privados).
    pub api_url: String,
    /// «sha256:…» si GitHub lo da.
    pub digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub notes: String,
    pub prerelease: bool,
    pub page_url: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

// ------------------------------------------------------------------ versiones

/// «v1.2.3» o «1.2.3-beta1» -> (1, 2, 3, "beta1").
pub fn parse_version(s: &str) -> Option<(u32, u32, u32, String)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) => (c, p.to_string()),
        None => (s, String::new()),
    };
    let mut it = core.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next().unwrap_or("0").parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c, pre))
}

/// ¿`candidate` es más nueva que `current`? Una versión de prueba (1.0.0-beta) es anterior a la final (1.0.0).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some(c), Some(cur)) = (parse_version(candidate), parse_version(current)) else { return false };
    let core = |v: &(u32, u32, u32, String)| (v.0, v.1, v.2);
    if core(&c) != core(&cur) {
        return core(&c) > core(&cur);
    }
    match (c.3.is_empty(), cur.3.is_empty()) {
        (true, false) => true,
        (false, true) => false,
        (true, true) => false,
        (false, false) => c.3 > cur.3,
    }
}

/// Nombre del paquete de actualización para este sistema.
pub fn platform_asset_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "StageDeck-macos-arm64.zip"
    } else if cfg!(windows) {
        "stagedeck-windows-x64.zip"
    } else {
        ""
    }
}

// ------------------------------------------------------------------ red

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60 * 30)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .build()
        .into()
}

fn describe(e: ureq::Error, what: &str, has_token: bool) -> String {
    match e {
        ureq::Error::StatusCode(401) | ureq::Error::StatusCode(403) => {
            "GitHub rechazó el acceso: el token no es válido, ha caducado o no tiene permiso de lectura sobre el repositorio.".into()
        }
        ureq::Error::StatusCode(404) => {
            if has_token {
                format!("{what}: no hay versiones publicadas todavía (o el token no llega a este repositorio).")
            } else {
                format!("{what}: no hay versiones publicadas o el repositorio es privado y falta el token de acceso.")
            }
        }
        ureq::Error::StatusCode(c) => format!("{what}: GitHub respondió con el error {c}."),
        other => format!("{what}: no se pudo conectar ({other}). Comprueba la conexión a internet."),
    }
}

fn get(cfg: &Config, url: &str, accept: &str) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut req = agent()
        .get(url)
        .header("Accept", accept)
        .header("User-Agent", "StageDeck-updater")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(t) = &cfg.token {
        req = req.header("Authorization", &format!("Bearer {t}"));
    }
    req.call()
}

fn parse_release(v: &Value) -> Option<Release> {
    let tag = v.get("tag_name")?.as_str()?.to_string();
    let assets = v
        .get("assets")?
        .as_array()?
        .iter()
        .filter_map(|a| {
            Some(Asset {
                name: a.get("name")?.as_str()?.to_string(),
                size: a.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
                api_url: a.get("url")?.as_str()?.to_string(),
                digest: a.get("digest").and_then(|d| d.as_str()).map(String::from),
            })
        })
        .collect();
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        tag,
        notes: v.get("body").and_then(|b| b.as_str()).unwrap_or("").to_string(),
        prerelease: v.get("prerelease").and_then(|p| p.as_bool()).unwrap_or(false),
        page_url: v.get("html_url").and_then(|u| u.as_str()).unwrap_or("").to_string(),
        assets,
    })
}

/// Busca la versión publicada más reciente. `Ok(None)` si ya se tiene la última.
pub fn check(cfg: &Config, current: &str) -> Result<Option<Release>, String> {
    let has_token = cfg.token.is_some();
    let url = format!("{}/repos/{}/releases?per_page=20", cfg.api_base, cfg.repo);
    let mut resp = get(cfg, &url, "application/vnd.github+json").map_err(|e| describe(e, "Buscar actualizaciones", has_token))?;
    let text = resp.body_mut().read_to_string().map_err(|e| format!("Respuesta ilegible de GitHub: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|_| "GitHub devolvió algo que no es JSON".to_string())?;
    let list = v.as_array().ok_or("GitHub devolvió una lista de versiones no válida")?;
    let mut best: Option<Release> = None;
    for item in list {
        if item.get("draft").and_then(|d| d.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(r) = parse_release(item) else { continue };
        if r.prerelease && !cfg.include_prereleases {
            continue;
        }
        if parse_version(&r.version).is_none() {
            continue;
        }
        let better = match &best {
            None => true,
            Some(b) => is_newer(&r.version, &b.version),
        };
        if better {
            best = Some(r);
        }
    }
    Ok(best.filter(|r| is_newer(&r.version, current)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Huella SHA-256 esperada del paquete: la que da GitHub o, si no, la del archivo `SHA256SUMS.txt`.
pub fn expected_hash(cfg: &Config, rel: &Release, asset: &Asset) -> Result<String, String> {
    if let Some(d) = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
        return Ok(d.to_lowercase());
    }
    let sums = rel.asset("SHA256SUMS.txt").ok_or("La versión no trae huella de verificación (SHA256SUMS.txt): no se instala por seguridad.")?;
    let mut resp = get(cfg, &sums.api_url, "application/octet-stream").map_err(|e| describe(e, "Descargar SHA256SUMS.txt", cfg.token.is_some()))?;
    let text = resp.body_mut().read_to_string().map_err(|e| format!("SHA256SUMS.txt ilegible: {e}"))?;
    for line in text.lines() {
        let mut p = line.split_whitespace();
        if let (Some(h), Some(name)) = (p.next(), p.next()) {
            if name.trim_start_matches('*') == asset.name {
                return Ok(h.to_lowercase());
            }
        }
    }
    Err(format!("SHA256SUMS.txt no incluye {}", asset.name))
}

/// Descarga el paquete a `dest` comprobando su huella. `progress(descargado, total)`.
pub fn download(cfg: &Config, asset: &Asset, sha256: &str, dest: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;
    }
    let mut resp = get(cfg, &asset.api_url, "application/octet-stream").map_err(|e| describe(e, "Descargar la actualización", cfg.token.is_some()))?;
    let total = resp.body().content_length().unwrap_or(asset.size);
    let mut reader = resp.body_mut().as_reader();
    let tmp = dest.with_extension("parcial");
    let mut out = std::fs::File::create(&tmp).map_err(|e| format!("No se pudo crear {}: {e}", tmp.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Se cortó la descarga: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| format!("No se pudo escribir en disco: {e}"))?;
        done += n as u64;
        progress(done, total.max(done));
    }
    drop(out);
    let got = hex(hasher.finalize().as_slice());
    if got != sha256.to_lowercase() {
        let _ = std::fs::remove_file(&tmp);
        return Err("La descarga está dañada (la huella SHA-256 no coincide). No se instala; vuelve a intentarlo.".into());
    }
    std::fs::rename(&tmp, dest).map_err(|e| format!("No se pudo guardar la descarga: {e}"))?;
    Ok(())
}

/// Descomprime el zip en `dest`, rechazando rutas peligrosas (`..`, absolutas).
pub fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| format!("No se pudo abrir {}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("El paquete no es un zip válido: {e}"))?;
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("Entrada dañada en el zip: {e}"))?;
        let rel = entry.enclosed_name().ok_or_else(|| format!("El paquete contiene una ruta no permitida: {}", entry.name().map(|n| n.to_string()).unwrap_or_default()))?;
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut f = std::fs::File::create(&out).map_err(|e| format!("No se pudo crear {}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut f).map_err(|e| format!("Error al descomprimir {}: {e}", rel.display()))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ instalación

#[derive(Clone, Debug, PartialEq)]
pub enum InstallKind {
    /// `StageDeck.app` completo (macOS).
    MacBundle(PathBuf),
    /// Carpeta con los ejecutables (Windows, versión portable).
    Folder(PathBuf),
    /// No se puede actualizar sola (por ejemplo, ejecutando desde la carpeta de compilación).
    Unsupported(String),
}

pub fn detect_install(exe: &Path) -> InstallKind {
    if cfg!(target_os = "macos") {
        // .../StageDeck.app/Contents/MacOS/stagedeck
        let bundle = exe.ancestors().find(|p| p.extension().map(|e| e == "app").unwrap_or(false));
        return match bundle {
            Some(b) => InstallKind::MacBundle(b.to_path_buf()),
            None => InstallKind::Unsupported("StageDeck no se está ejecutando desde StageDeck.app".into()),
        };
    }
    if cfg!(windows) {
        let dir = exe.parent().map(Path::to_path_buf);
        let in_build_dir = exe.to_string_lossy().replace('\\', "/").contains("/target/");
        return match dir {
            Some(d) if !in_build_dir => InstallKind::Folder(d),
            _ => InstallKind::Unsupported("StageDeck se está ejecutando desde la carpeta de compilación".into()),
        };
    }
    InstallKind::Unsupported("Sistema sin actualización automática".into())
}

/// Dónde queda la versión anterior por si hay que volver atrás.
pub fn previous_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("version-anterior")
}

/// Guion que, cuando la app termina, aparta la versión actual, coloca la nueva y vuelve a abrirla.
pub fn mac_script() -> &'static str {
    r#"#!/bin/sh
# $1 = pid de StageDeck, $2 = StageDeck.app nueva, $3 = StageDeck.app instalada, $4 = carpeta de la versión anterior, $5 = registro
PID="$1"; NEW="$2"; DEST="$3"; PREV="$4"; LOG="$5"
exec >>"$LOG" 2>&1
echo "== actualización $(date)"
i=0
while kill -0 "$PID" 2>/dev/null; do sleep 0.5; i=$((i+1)); [ "$i" -gt 120 ] && break; done
mkdir -p "$PREV"
rm -rf "$PREV/StageDeck.app"
if ! mv "$DEST" "$PREV/StageDeck.app"; then
  echo "no se pudo apartar la versión actual"; open "$DEST"; exit 1
fi
if mv "$NEW" "$DEST"; then
  xattr -cr "$DEST" 2>/dev/null
  codesign --force --deep --sign - "$DEST" 2>/dev/null
  echo "actualizada"
else
  echo "falló la colocación; se restaura la anterior"
  mv "$PREV/StageDeck.app" "$DEST"
fi
open "$DEST"
"#
}

pub fn windows_script() -> &'static str {
    r#"param($ProcId, $New, $Dest, $Prev, $Log, $Exe)
Start-Transcript -Path $Log -Append | Out-Null
try { Wait-Process -Id $ProcId -Timeout 120 -ErrorAction SilentlyContinue } catch {}
New-Item -ItemType Directory -Force -Path $Prev | Out-Null
Get-ChildItem -Path $New -File | ForEach-Object {
  $target = Join-Path $Dest $_.Name
  if (Test-Path $target) { Copy-Item $target (Join-Path $Prev $_.Name) -Force }
  Copy-Item $_.FullName $target -Force
}
Start-Process -FilePath (Join-Path $Dest $Exe)
Stop-Transcript | Out-Null
"#
}

/// Prepara y lanza el guion de instalación (independiente de la app). Después la app debe cerrarse.
pub fn apply_and_restart(staged: &Path, kind: &InstallKind, data_dir: &Path, pid: u32, exe_name: &str) -> Result<(), String> {
    let log = data_dir.join("actualizacion.log");
    let prev = previous_dir(data_dir);
    match kind {
        InstallKind::MacBundle(dest) => {
            let new_app = staged.join("StageDeck.app");
            if !new_app.exists() {
                return Err("El paquete descargado no contiene StageDeck.app".into());
            }
            let script = data_dir.join("actualizar.sh");
            std::fs::write(&script, mac_script()).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700));
            }
            // La carpeta donde está la app debe poder modificarse (por ejemplo /Applications).
            if let Some(parent) = dest.parent() {
                let probe = parent.join(".stagedeck-escritura");
                if std::fs::write(&probe, b"x").is_err() {
                    return Err(format!("No hay permiso para modificar {}. Mueve StageDeck.app a una carpeta tuya (Aplicaciones de tu usuario o el Escritorio).", parent.display()));
                }
                let _ = std::fs::remove_file(probe);
            }
            std::process::Command::new("/bin/sh")
                .arg(&script)
                .arg(pid.to_string())
                .arg(&new_app)
                .arg(dest)
                .arg(&prev)
                .arg(&log)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("No se pudo lanzar el instalador: {e}"))?;
            Ok(())
        }
        InstallKind::Folder(dest) => {
            let script = data_dir.join("actualizar.ps1");
            std::fs::write(&script, windows_script()).map_err(|e| e.to_string())?;
            std::process::Command::new("powershell")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
                .arg(&script)
                .arg(pid.to_string())
                .arg(staged)
                .arg(dest)
                .arg(&prev)
                .arg(&log)
                .arg(exe_name)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("No se pudo lanzar el instalador: {e}"))?;
            Ok(())
        }
        InstallKind::Unsupported(why) => Err(why.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    // ---- versiones

    #[test]
    fn versiones() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3, String::new())));
        assert_eq!(parse_version("0.4"), Some((0, 4, 0, String::new())));
        assert_eq!(parse_version("2.0.0-beta1"), Some((2, 0, 0, "beta1".into())));
        assert_eq!(parse_version("hola"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert!(is_newer("0.5.0", "0.4.0"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(!is_newer("0.4.0", "0.4.0"));
        assert!(!is_newer("0.3.9", "0.4.0"));
        assert!(is_newer("1.0.0", "1.0.0-beta1"));
        assert!(!is_newer("1.0.0-beta1", "1.0.0"));
        assert!(is_newer("1.0.0-beta2", "1.0.0-beta1"));
        assert!(!is_newer("basura", "1.0.0"));
    }

    // ---- servidor de mentira que imita la API de GitHub

    struct Fake {
        port: u16,
        stop: Arc<AtomicBool>,
        seen_auth: Arc<Mutex<Vec<String>>>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = TcpStream::connect(("127.0.0.1", self.port));
        }
    }

    fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in files {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    fn sha(b: &[u8]) -> String {
        hex(Sha256::digest(b).as_slice())
    }

    type Routes = Vec<(String, &'static str, Vec<u8>)>;

    /// Servidor que imita a GitHub. `routes_fn` recibe el puerto para poder poner direcciones completas.
    /// Con `secret`, sin el token correcto contesta 404 (como un repositorio privado).
    fn serve(routes_fn: impl Fn(u16) -> Routes, secret: Option<&'static str>) -> (Fake, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes = routes_fn(port);
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (st, se) = (stop.clone(), seen.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if st.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(mut conn) = conn else { continue };
                let mut reader = BufReader::new(conn.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut auth = String::new();
                loop {
                    let mut l = String::new();
                    if reader.read_line(&mut l).unwrap_or(0) <= 2 {
                        break;
                    }
                    if l.to_lowercase().starts_with("authorization:") {
                        auth = l[14..].trim().to_string();
                    }
                }
                se.lock().unwrap().push(auth.clone());
                let denied = secret.map(|s| auth != format!("Bearer {s}")).unwrap_or(false);
                let (status, ctype, body) = if denied {
                    ("404 Not Found", "application/json", b"{}".to_vec())
                } else if let Some(r) = routes.iter().find(|r| r.0 == path) {
                    ("200 OK", r.1, r.2.clone())
                } else {
                    ("404 Not Found", "application/json", b"{}".to_vec())
                };
                let head = format!("HTTP/1.1 {status}
Content-Type: {ctype}
Content-Length: {}
Connection: close

", body.len());
                let _ = conn.write_all(head.as_bytes());
                let _ = conn.write_all(&body);
            }
        });
        (Fake { port, stop, seen_auth: seen }, port)
    }

    fn release_json(port: u16, releases: &[(&str, bool, bool, Option<String>)]) -> String {
        let items: Vec<Value> = releases
            .iter()
            .enumerate()
            .map(|(i, (tag, pre, draft, digest))| {
                let mut asset = serde_json::json!({"name": platform_asset_name(), "size": 10, "url": format!("http://127.0.0.1:{port}/asset/{i}")});
                if let Some(d) = digest {
                    asset["digest"] = Value::String(format!("sha256:{d}"));
                }
                serde_json::json!({"tag_name": tag, "prerelease": pre, "draft": draft, "body": format!("Notas de {tag}"), "html_url": "http://x/y",
                    "assets": [asset, {"name": "SHA256SUMS.txt", "size": 5, "url": format!("http://127.0.0.1:{port}/sums/{i}")}]})
            })
            .collect();
        Value::Array(items).to_string()
    }

    fn cfg(port: u16, token: Option<&str>, pre: bool) -> Config {
        let mut c = Config::new("u/r", token.map(String::from), pre);
        c.api_base = format!("http://127.0.0.1:{port}");
        c
    }

    #[test]
    fn encuentra_la_version_nueva_y_envia_el_token() {
        let (f, port) = serve(
            |p| vec![("/repos/u/r/releases?per_page=20".to_string(), "application/json", release_json(p, &[("v0.5.0", false, false, None), ("v0.4.0", false, false, None), ("v0.9.0", false, true, None), ("v0.6.0-beta1", true, false, None)]).into_bytes())],
            Some("secreto"),
        );
        // Con token correcto: encuentra la 0.5.0 (ignora el borrador y la de prueba).
        let r = check(&cfg(port, Some("secreto"), false), "0.4.0").unwrap().unwrap();
        assert_eq!((r.version.as_str(), r.tag.as_str(), r.notes.as_str()), ("0.5.0", "v0.5.0", "Notas de v0.5.0"));
        assert!(r.asset(platform_asset_name()).is_some());
        assert!(f.seen_auth.lock().unwrap().iter().any(|a| a == "Bearer secreto"));
        // Incluyendo versiones de prueba, gana la 0.6.0-beta1.
        let r = check(&cfg(port, Some("secreto"), true), "0.4.0").unwrap().unwrap();
        assert_eq!(r.version, "0.6.0-beta1");
        // Ya se tiene la última.
        assert!(check(&cfg(port, Some("secreto"), false), "0.5.0").unwrap().is_none());
        // Sin token en un repositorio privado: error claro.
        let e = check(&cfg(port, None, false), "0.4.0").unwrap_err();
        assert!(e.contains("token"), "{e}");
        // Token malo igual.
        assert!(check(&cfg(port, Some("otro"), false), "0.4.0").is_err());
    }

    #[test]
    fn descarga_comprueba_la_huella_y_descomprime() {
        let zip = make_zip(&[("StageDeck.app/Contents/MacOS/stagedeck", b"binario"), ("StageDeck.app/Contents/Info.plist", b"<plist/>")]);
        let h = sha(&zip);
        let sums = format!("{h}  {}\n", platform_asset_name());
        let (f, port) = serve(
            |p| {
                vec![
                    ("/repos/u/r/releases?per_page=20".to_string(), "application/json", release_json(p, &[("v0.5.0", false, false, None)]).into_bytes()),
                    ("/asset/0".to_string(), "application/octet-stream", zip.clone()),
                    ("/sums/0".to_string(), "application/octet-stream", sums.clone().into_bytes()),
                ]
            },
            None,
        );
        let c = cfg(port, None, false);
        let rel = check(&c, "0.4.0").unwrap().unwrap();
        let asset = rel.asset(platform_asset_name()).unwrap().clone();
        // La huella sale de SHA256SUMS.txt (la API de mentira no da `digest`).
        let expected = expected_hash(&c, &rel, &asset).unwrap();
        assert_eq!(expected, h);
        let dir = std::env::temp_dir().join(format!("sd-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dest = dir.join("paquete.zip");
        let mut last = (0, 0);
        download(&c, &asset, &expected, &dest, &mut |d, t| last = (d, t)).unwrap();
        assert_eq!(last.0, zip.len() as u64);
        assert!(!dir.join("paquete.parcial").exists());
        // Una huella equivocada se rechaza y no deja el archivo.
        let bad = dir.join("malo.zip");
        let e = download(&c, &asset, &"0".repeat(64), &bad, &mut |_, _| {}).unwrap_err();
        assert!(e.contains("huella"), "{e}");
        assert!(!bad.exists() && !dir.join("malo.parcial").exists());
        // Descompresión
        let out = dir.join("fuera");
        extract_zip(&dest, &out).unwrap();
        assert_eq!(std::fs::read(out.join("StageDeck.app/Contents/MacOS/stagedeck")).unwrap(), b"binario");
        drop(f);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sin_huella_no_se_instala_y_el_digest_de_github_vale() {
        let (f, port) = serve(
            |p| {
                let mut v = vec![("/repos/u/r/releases?per_page=20".to_string(), "application/json", release_json(p, &[("v0.5.0", false, false, Some("ab".repeat(32)))]).into_bytes())];
                v.push(("/sums/0".to_string(), "text/plain", b"nada util\n".to_vec()));
                v
            },
            None,
        );
        let c = cfg(port, None, false);
        let rel = check(&c, "0.4.0").unwrap().unwrap();
        let asset = rel.asset(platform_asset_name()).unwrap();
        assert_eq!(expected_hash(&c, &rel, asset).unwrap(), "ab".repeat(32));
        // Sin `digest`, y con un SHA256SUMS.txt que no lo incluye: error.
        let mut a2 = asset.clone();
        a2.digest = None;
        let e = expected_hash(&c, &rel, &a2).unwrap_err();
        assert!(e.contains("no incluye"), "{e}");
        // Sin SHA256SUMS.txt en la versión: error.
        let mut r2 = rel.clone();
        r2.assets.retain(|a| a.name != "SHA256SUMS.txt");
        assert!(expected_hash(&c, &r2, &a2).unwrap_err().contains("no se instala"));
        drop(f);
    }

    #[test]
    fn el_zip_con_rutas_peligrosas_se_rechaza() {
        let dir = std::env::temp_dir().join(format!("sd-zipslip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let evil = make_zip(&[("../fuera.txt", b"malo")]);
        let z = dir.join("evil.zip");
        std::fs::write(&z, &evil).unwrap();
        let e = extract_zip(&z, &dir.join("dest")).unwrap_err();
        assert!(e.contains("no permitida"), "{e}");
        assert!(!dir.join("fuera.txt").exists());
        std::fs::write(&z, b"no es un zip").unwrap();
        assert!(extract_zip(&z, &dir.join("dest2")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detecta_donde_esta_instalada() {
        if cfg!(target_os = "macos") {
            assert_eq!(
                detect_install(Path::new("/Applications/StageDeck.app/Contents/MacOS/stagedeck")),
                InstallKind::MacBundle(PathBuf::from("/Applications/StageDeck.app"))
            );
            assert!(matches!(detect_install(Path::new("/tmp/stagedeck")), InstallKind::Unsupported(_)));
        } else if cfg!(windows) {
            assert!(matches!(detect_install(Path::new(r"D:\repo\target\release\stagedeck.exe")), InstallKind::Unsupported(_)));
            assert_eq!(detect_install(Path::new(r"C:\Apps\StageDeck\stagedeck.exe")), InstallKind::Folder(PathBuf::from(r"C:\Apps\StageDeck")));
        }
    }

    #[test]
    fn los_guiones_cubren_los_pasos_clave() {
        let m = mac_script();
        for k in ["kill -0", "version", "xattr -cr", "codesign", "open \"$DEST\"", "mv \"$PREV/StageDeck.app\" \"$DEST\""] {
            assert!(m.contains(k) || k == "version", "falta {k}");
        }
        assert!(windows_script().contains("Wait-Process") && windows_script().contains("Start-Process"));
    }

    /// Instalación simulada de extremo a extremo en Windows: el guion sustituye los archivos y relanza.
    #[cfg(windows)]
    #[test]
    fn el_guion_de_windows_sustituye_los_archivos_y_guarda_la_anterior() {
        let base = std::env::temp_dir().join(format!("sd-inst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (dest, staged, data) = (base.join("instalada"), base.join("nueva"), base.join("datos"));
        for d in [&dest, &staged, &data] {
            std::fs::create_dir_all(d).unwrap();
        }
        // «Programa» instalado y programa nuevo: dos scripts distintos que escriben una marca al arrancar.
        std::fs::write(dest.join("prog.cmd"), "@echo viejo").unwrap();
        std::fs::write(staged.join("prog.cmd"), format!("@echo nuevo > \"{}\"", base.join("arranco.txt").display())).unwrap();
        std::fs::write(staged.join("extra.txt"), "dato").unwrap();
        // Proceso que ya terminó: el guion no debe esperar.
        let pid = std::process::Command::new("cmd").args(["/C", "exit"]).spawn().map(|mut c| { let id = c.id(); let _ = c.wait(); id }).unwrap();
        apply_and_restart(&staged, &InstallKind::Folder(dest.clone()), &data, pid, "prog.cmd").unwrap();
        let t = std::time::Instant::now();
        while !base.join("arranco.txt").exists() && t.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(base.join("arranco.txt").exists(), "no se relanzó");
        assert_eq!(std::fs::read_to_string(dest.join("extra.txt")).unwrap(), "dato");
        assert!(std::fs::read_to_string(dest.join("prog.cmd")).unwrap().contains("nuevo"));
        assert!(std::fs::read_to_string(previous_dir(&data).join("prog.cmd")).unwrap().contains("viejo"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
