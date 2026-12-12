#!/usr/bin/env python3
"""Compila la app de práctica y empaqueta el APK (arm64), sin Gradle ni Android Studio.

Requisitos: `rustup target add aarch64-linux-android`, y un SDK, un NDK y un JDK. Se buscan en
ANDROID_HOME, ANDROID_NDK_HOME y JAVA_HOME; en Windows, si no están, se usan los que instala Unity.

El APK se firma con una clave propia que se crea la primera vez en ~/.stagedeck/android.keystore.
Guárdala: sin ella, una versión nueva no se puede instalar encima de la anterior.
"""
import glob
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
TARGET = "aarch64-linux-android"
API = 26


def find(env, unity_sub, what):
    if os.environ.get(env):
        return Path(os.environ[env])
    found = sorted(glob.glob(r"C:\Program Files\Unity\Hub\Editor\*\Editor\Data\PlaybackEngines\AndroidPlayer" + "\\" + unity_sub))
    if found:
        return Path(found[-1])
    sys.exit(f"No encuentro {what}: define la variable {env}.")


def newest(folder):
    return sorted(Path(folder).iterdir())[-1]


def run(*args, **kw):
    subprocess.run([str(a) for a in args], check=True, **kw)


def tool(folder, name, ext=".exe"):
    return folder / (name + ext if WINDOWS else name)


def main():
    sdk = find("ANDROID_HOME", "SDK", "el SDK de Android")
    ndk = find("ANDROID_NDK_HOME", "NDK", "el NDK de Android")
    jdk = find("JAVA_HOME", "OpenJDK", "un JDK")
    build_tools = newest(sdk / "build-tools")
    android_jar = sdk / "platforms" / "android-34" / "android.jar"
    llvm = newest(ndk / "toolchains" / "llvm" / "prebuilt")
    env = dict(os.environ)
    env["JAVA_HOME"] = str(jdk)
    env["PATH"] = str(jdk / "bin") + os.pathsep + env["PATH"]
    clang = tool(llvm / "bin", f"{TARGET}{API}-clang", ".cmd")
    env["CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"] = str(clang)
    env["CC_aarch64_linux_android"] = str(clang)
    env["CXX_aarch64_linux_android"] = str(tool(llvm / "bin", f"{TARGET}{API}-clang++", ".cmd"))
    env["AR_aarch64_linux_android"] = str(tool(llvm / "bin", "llvm-ar"))

    # La biblioteca de C++ va dentro (una sola .so) y alineada a 16 KB, que piden los móviles nuevos.
    env["CXXSTDLIB_aarch64_linux_android"] = "c++_static"
    env["CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS"] = "-Clink-arg=-lc++abi -Clink-arg=-Wl,-z,max-page-size=16384"

    print("== Compilando ==", flush=True)
    run("cargo", "build", "--release", "--target", TARGET, "-p", "stagedeck-practice", "--lib", cwd=ROOT, env=env)

    work = ROOT / "target" / "android"
    shutil.rmtree(work, ignore_errors=True)
    lib = work / "apk" / "lib" / "arm64-v8a"
    lib.mkdir(parents=True)
    (work / "classes").mkdir()
    so = ROOT / "target" / TARGET / "release" / "libstagedeck_practice.so"
    run(tool(llvm / "bin", "llvm-strip"), "--strip-debug", "-o", lib / so.name, so)

    print("== Empaquetando ==", flush=True)
    version = next(l.split('"')[1] for l in (ROOT / "Cargo.toml").read_text(encoding="utf-8-sig").splitlines() if l.startswith("version"))
    major, minor, patch = (int(x) for x in version.split("-")[0].split("."))
    code = major * 1_000_000 + minor * 1_000 + patch
    sources = ROOT / "packaging" / "android"
    run(tool(jdk / "bin", "javac"), "--release", "11", "-encoding", "UTF-8", "-classpath", android_jar, "-d", work / "classes",
        *sources.glob("java/**/*.java"), env=env)
    run(tool(build_tools, "d8", ".bat"), "--min-api", API, "--lib", android_jar, "--output", work / "apk",
        *(work / "classes").rglob("*.class"), env=env)
    unsigned = work / "unsigned.apk"
    run(tool(build_tools, "aapt2"), "link", "-I", android_jar, "--manifest", sources / "AndroidManifest.xml",
        "--version-code", code, "--version-name", version, "-o", unsigned)
    with zipfile.ZipFile(unsigned, "a", zipfile.ZIP_DEFLATED) as z:
        for f in sorted((work / "apk").rglob("*")):
            if f.is_file():
                z.write(f, f.relative_to(work / "apk").as_posix())
    aligned = work / "aligned.apk"
    run(tool(build_tools, "zipalign"), "-f", "-p", "4", unsigned, aligned)

    key = Path.home() / ".stagedeck" / "android.keystore"
    if not key.exists():
        key.parent.mkdir(parents=True, exist_ok=True)
        run(tool(jdk / "bin", "keytool"), "-genkeypair", "-keystore", key, "-storepass", "stagedeck", "-keypass", "stagedeck",
            "-alias", "stagedeck", "-keyalg", "RSA", "-keysize", "2048", "-validity", "10000", "-dname", "CN=StageDeck")
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    apk = dist / "StageDeck-practica-android.apk"
    run(tool(build_tools, "apksigner", ".bat"), "sign", "--ks", key, "--ks-pass", "pass:stagedeck", "--out", apk, aligned, env=env)
    run(tool(build_tools, "apksigner", ".bat"), "verify", apk, env=env)
    print(f"Listo: {apk} ({apk.stat().st_size / 1e6:.1f} MB)")


if __name__ == "__main__":
    main()
