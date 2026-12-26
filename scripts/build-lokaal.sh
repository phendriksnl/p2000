#!/usr/bin/env bash
# Eén statisch programma per toepassing. Bouw eerst de frontend met scripts/build-web.sh --alleen-ui.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -x "$HOME/.local/zig/bin/zig" ]]; then
  export CARGO_ZIGBUILD_ZIG_PATH="${CARGO_ZIGBUILD_ZIG_PATH:-$HOME/.local/zig/bin/zig}"
fi
for arch in x86_64-unknown-linux-musl armv7-unknown-linux-musleabihf; do
  cargo zigbuild --locked --release --target "$arch" -p p2000 -p p2000-tui --features embed-web
  for naam in p2000 p2000-tui; do
    bin="target/$arch/release/$naam"
    file "$bin" | grep 'statically linked'
    install -Dm755 "$bin" "dist/lokaal/$arch/$naam"
  done
done
