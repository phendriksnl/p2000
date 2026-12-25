#!/usr/bin/env bash
# Bouwt de webapp: frontend (egui -> wasm32 + wasm-bindgen) naar dist/web, en p2000-web voor de CoreMP135.
# wasm-bindgen-cli moet exact dezelfde versie hebben als het wasm-bindgen-crate (zie Cargo.lock); uit nix:
#   nix shell nixpkgs#wasm-bindgen-cli   (of: nix build .#p2000-ui)
set -euo pipefail
cd "$(dirname "$0")/.."
source "$HOME/.cargo/env" 2>/dev/null || true

cargo build --release -p p2000-ui --target wasm32-unknown-unknown
rm -rf dist/web && mkdir -p dist/web
wasm-bindgen --target web --no-typescript --out-dir dist/web \
  target/wasm32-unknown-unknown/release/p2000-ui.wasm
cp crates/p2000-ui/web/index.html crates/p2000-ui/web/manifest.json crates/p2000-ui/web/sw.js \
   crates/p2000-ui/web/icon.svg crates/p2000-ui/web/icon-192.png crates/p2000-ui/web/icon-512.png \
   crates/p2000-ui/web/apple-touch-icon.png crates/p2000-ui/web/android.html dist/web/
ls -la dist/web

if [ "${1:-}" != "--alleen-ui" ]; then
  export PATH="$HOME/.local/zig/bin:$PATH"
  export CARGO_ZIGBUILD_ZIG_PATH="$HOME/.local/zig/bin/zig"
  cargo zigbuild --release -p p2000-web --target armv7-unknown-linux-musleabihf
  ls -la target/armv7-unknown-linux-musleabihf/release/p2000-web
fi
