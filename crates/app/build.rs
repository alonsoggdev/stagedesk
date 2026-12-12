//! En Windows (GNU) mete el icono dentro del .exe.
use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=../../packaging/windows/StageDeck.rc");
    println!("cargo::rerun-if-changed=../../packaging/windows/StageDeck.ico");
    let var = |n: &str| env::var(n).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" || var("CARGO_CFG_TARGET_ENV") != "gnu" {
        return;
    }
    let obj = PathBuf::from(var("OUT_DIR")).join("icon.o");
    let ok = Command::new("x86_64-w64-mingw32-windres")
        .current_dir("../../packaging/windows")
        .args(["StageDeck.rc", "-O", "coff", "-o"])
        .arg(&obj)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok, "no se pudo compilar el icono con windres");
    println!("cargo::rustc-link-arg-bins={}", obj.display());
}
