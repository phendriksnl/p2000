#!/usr/bin/env bash
# Cross-compile voor de CoreMP135 (armv7, statisch musl) met cargo-zigbuild.
set -euo pipefail
cd "$(dirname "$0")/.."
source "$HOME/.cargo/env" 2>/dev/null || true
export PATH="$HOME/.local/zig/bin:$PATH"
# cargo-zigbuild uit nix zet z'n eigen (read-only) zig voorop; forceer de schrijfbare kopie
export CARGO_ZIGBUILD_ZIG_PATH="$HOME/.local/zig/bin/zig"
cargo zigbuild --release --target armv7-unknown-linux-musleabihf
ls -la target/armv7-unknown-linux-musleabihf/release/p2000coremp135
