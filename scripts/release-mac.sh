#!/usr/bin/env bash
# Compila StageDeck en este Mac (Apple Silicon), empaqueta y publica la Release en GitHub.
# Uso:  scripts/release-mac.sh [--solo-compilar]
# Requisitos: Rust (rustup), gh (brew install gh && gh auth login), Xcode command line tools.
set -euo pipefail
cd "$(dirname "$0")/.."

V=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
TAG="v$V"
NAME="macos-arm64"
echo "== StageDeck $V =="

if [ "${1:-}" != "--solo-compilar" ]; then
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
(cd dist && shasum -a 256 "StageDeck-$NAME.zip" "StageDeck-$NAME.dmg" > SHA256SUMS.txt && cat SHA256SUMS.txt)

if [ "${1:-}" = "--solo-compilar" ]; then
  echo "Listo en dist/ (sin publicar)."
  exit 0
fi

echo "== Publicando $TAG =="
git tag "$TAG" 2>/dev/null || true
git symbolic-ref -q HEAD >/dev/null && git push origin HEAD || true
git push origin "$TAG"
PRE=""
case "$TAG" in *-*) PRE="--prerelease";; esac
if gh release view "$TAG" >/dev/null 2>&1; then
  gh release upload "$TAG" dist/StageDeck-$NAME.zip dist/StageDeck-$NAME.dmg dist/SHA256SUMS.txt --clobber
else
  gh release create "$TAG" dist/StageDeck-$NAME.zip dist/StageDeck-$NAME.dmg dist/SHA256SUMS.txt \
    --title "StageDeck $V" --generate-notes $PRE
fi
echo "Publicada: $(gh release view "$TAG" --json url -q .url)"
