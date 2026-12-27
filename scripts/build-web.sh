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
# Kleiner en vooraf gecomprimeerd (als binaryen en brotli op PATH staan): wasm-opt -Oz 12,5 -> 9,3 MB (minder te
# compileren op een telefoon), brotli 2,7 MB over de lijn; p2000-web levert de .br als de browser br accepteert.
W=dist/web/p2000-ui_bg.wasm
if command -v wasm-opt >/dev/null; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals \
    --enable-reference-types --enable-multivalue "$W" -o "$W.opt" && mv "$W.opt" "$W"
else
  echo "let op: geen wasm-opt (nix shell nixpkgs#binaryen), wasm blijft groter" >&2
fi
if command -v brotli >/dev/null; then
  brotli -q 11 -f -o "$W.br" "$W"
  brotli -q 11 -f -o "dist/web/p2000-ui.js.br" "dist/web/p2000-ui.js"
else
  echo "let op: geen brotli, geen vooraf gecomprimeerde wasm/js" >&2
fi
cp crates/p2000-ui/web/site.html dist/web/index.html
mkdir -p dist/web/app
cp crates/p2000-ui/web/index.html dist/web/app/index.html
cp crates/p2000-ui/web/manifest.json crates/p2000-ui/web/sw.js \
   crates/p2000-ui/web/icon.svg crates/p2000-ui/web/icon-192.png crates/p2000-ui/web/icon-512.png \
   crates/p2000-ui/web/apple-touch-icon.png crates/p2000-ui/web/android.html crates/p2000-ui/web/site.html \
   crates/p2000-ui/web/og.png dist/web/
ls -la dist/web

if [ "${1:-}" != "--alleen-ui" ]; then
  export PATH="$HOME/.local/zig/bin:$PATH"
  export CARGO_ZIGBUILD_ZIG_PATH="$HOME/.local/zig/bin/zig"
  cargo zigbuild --release -p p2000-web --target armv7-unknown-linux-musleabihf
  ls -la target/armv7-unknown-linux-musleabihf/release/p2000-web
fi
