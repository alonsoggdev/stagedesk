#!/usr/bin/env bash
# Compila StageDeck en este Mac (Apple Silicon) para Mac y Windows, empaqueta y publica la Release en GitHub.
# Uso:  scripts/release-mac.sh [--solo-compilar] [--apk ruta/al/archivo.apk]
# --apk sube además la app de Android (se compila aparte con scripts/build-android.py).
# Requisitos: Rust (rustup), gh (brew install gh && gh auth login), Xcode command line tools.
set -euo pipefail
APK="" SOLO=""
while [ $# -gt 0 ]; do
  case "$1" in
    --solo-compilar) SOLO=1 ;;
    --apk) [ -f "${2:-}" ] || { echo "No existe el APK: ${2:-(sin ruta)}"; exit 1; }
           APK="$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"; shift ;;
    *) echo "Opción no reconocida: $1"; exit 1 ;;
  esac
  shift
done
cd "$(dirname "$0")/.."

V=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
TAG="v$V"
NAME="macos-arm64"
echo "== StageDeck $V =="

if [ -z "$SOLO" ]; then
  [ -z "$(git status --porcelain)" ] || { echo "Hay cambios sin commitear: haz commit antes de publicar."; exit 1; }
  if git rev-parse "$TAG" >/dev/null 2>&1; then
    [ "$(git rev-parse "$TAG^{commit}")" = "$(git rev-parse HEAD)" ] || { echo "El tag $TAG ya existe en otro commit."; exit 1; }
  fi
fi

echo "== Tests =="
cargo test --workspace --release

echo "== Compilando =="
cargo build --release --workspace

echo "== Prueba MCP (no bloquea) =="
python3 tests/e2e/mcp_e2e.py target/release || echo "(la prueba MCP falló; revisa antes de publicar)"

echo "== Empaquetando =="
rm -rf dist && mkdir -p dist/pkg/StageDeck.app/Contents/MacOS
cp target/release/stagedeck dist/pkg/StageDeck.app/Contents/MacOS/stagedeck
cp target/release/stagedeck-mcp dist/pkg/StageDeck.app/Contents/MacOS/stagedeck-mcp
cp packaging/macos/Info.plist dist/pkg/StageDeck.app/Contents/Info.plist
plutil -replace CFBundleVersion -string "$V" dist/pkg/StageDeck.app/Contents/Info.plist
plutil -replace CFBundleShortVersionString -string "$V" dist/pkg/StageDeck.app/Contents/Info.plist
mkdir -p dist/pkg/StageDeck.app/Contents/Resources
cp packaging/macos/StageDeck.icns dist/pkg/StageDeck.app/Contents/Resources/StageDeck.icns
cp target/release/stagedeck-audiotest dist/pkg/
cp target/release/stagedeck-mcp dist/pkg/
codesign --force --deep --sign - dist/pkg/StageDeck.app
codesign --force --sign - dist/pkg/stagedeck-audiotest
codesign --force --sign - dist/pkg/stagedeck-mcp
ditto -c -k --keepParent dist/pkg/StageDeck.app "dist/StageDeck-$NAME.zip"
hdiutil create -volname StageDeck -srcfolder dist/pkg/StageDeck.app -ov -format UDZO "dist/StageDeck-$NAME.dmg"
rm -rf dist/pkg
FILES=("StageDeck-$NAME.zip" "StageDeck-$NAME.dmg")
if [ -n "$APK" ]; then
  cp "$APK" dist/StageDeck-practica-android.apk
  FILES+=("StageDeck-practica-android.apk")
fi
echo "== Windows =="
# Compilación cruzada desde el Mac: brew install mingw-w64 makensis && rustup target add x86_64-pc-windows-gnu
WT=x86_64-pc-windows-gnu
CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=true \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-args=-static" \
CXXSTDLIB_x86_64_pc_windows_gnu="static:-bundle=stdc++" \
  cargo build --release --target $WT -p stagedeck -p stagedeck-mcp -p stagedeck-audiotest
WBIN="$PWD/target/$WT/release"
zip -j -q dist/stagedeck-windows-x64.zip "$WBIN/stagedeck.exe" "$WBIN/stagedeck-mcp.exe" "$WBIN/stagedeck-audiotest.exe"
LC_ALL=en_US.UTF-8 makensis -V2 -DVERSION="$V" -DBIN="$WBIN" -DOUT="$PWD/dist/StageDeck-windows-x64-setup.exe" packaging/windows/installer.nsi
FILES+=("stagedeck-windows-x64.zip" "StageDeck-windows-x64-setup.exe")

(cd dist && shasum -a 256 "${FILES[@]}" > SHA256SUMS.txt && cat SHA256SUMS.txt)

if [ -n "$SOLO" ]; then
  echo "Listo en dist/ (sin publicar)."
  exit 0
fi

echo "== Publicando $TAG =="
git tag "$TAG" 2>/dev/null || true
git symbolic-ref -q HEAD >/dev/null && git push origin HEAD || true
git push origin "$TAG"
PRE=""
case "$TAG" in *-*) PRE="--prerelease";; esac
ASSETS=(dist/SHA256SUMS.txt)
for f in "${FILES[@]}"; do ASSETS+=("dist/$f"); done
if gh release view "$TAG" >/dev/null 2>&1; then
  gh release upload "$TAG" "${ASSETS[@]}" --clobber
else
  gh release create "$TAG" "${ASSETS[@]}" --title "StageDeck $V" --generate-notes $PRE
fi
echo "Publicada: $(gh release view "$TAG" --json url -q .url)"
