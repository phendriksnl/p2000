#!/usr/bin/env bash
# Rolt de p2000-web binary (x86_64-musl) en de frontend uit naar de self-contained LXC op bee (nix/hosts.nix: p2000).
# De NixOS-LXC levert OS + SurrealDB + de systemd-unit; dit script zet alleen /usr/local/{bin,share} neer, met back-up.
# Bouwen eerst:  nix shell nixpkgs#wasm-bindgen-cli_0_2_129 -c scripts/build-web.sh --alleen-ui
#                cargo zigbuild --release -p p2000-web --target x86_64-unknown-linux-musl
set -euo pipefail
cd "$(dirname "$0")/.."

HOST="${1:-root@10.10.30.45}"
BIN=target/x86_64-unknown-linux-musl/release/p2000-web
[ -x "$BIN" ] || { echo "bouw eerst $BIN (cargo zigbuild --release -p p2000-web --target x86_64-unknown-linux-musl)"; exit 1; }
[ -f dist/web/index.html ] || { echo "bouw eerst de frontend (scripts/build-web.sh --alleen-ui)"; exit 1; }

echo "== binary -> $HOST"
scp -q "$BIN" "$HOST:/usr/local/bin/p2000-web.new"

echo "== frontend -> $HOST"
tar -C dist/web -cf - . | ssh "$HOST" 'rm -rf /usr/local/share/p2000-web.new && mkdir -p /usr/local/share/p2000-web.new && tar -C /usr/local/share/p2000-web.new -xf -'
# Android-app (downloadpagina /android.html): nieuwe APK uit scripts/build-android.sh, anders de huidige bewaren.
if [ -f dist/android/p2000.apk ]; then
  tar -C dist -cf - android/p2000.apk android/p2000.apk.sha256 | ssh "$HOST" 'tar -C /usr/local/share/p2000-web.new -xf -'
else
  ssh "$HOST" '[ -d /usr/local/share/p2000-web/android ] && cp -a /usr/local/share/p2000-web/android /usr/local/share/p2000-web.new/ || true'
fi

echo "== omwisselen + herstarten"
ssh "$HOST" 'set -e
  cd /usr/local/bin && [ -f p2000-web ] && cp p2000-web p2000-web.vorig || true
  mv -f /usr/local/bin/p2000-web.new /usr/local/bin/p2000-web && chmod +x /usr/local/bin/p2000-web
  cd /usr/local/share && rm -rf p2000-web.vorig && [ -d p2000-web ] && mv p2000-web p2000-web.vorig || true
  mv /usr/local/share/p2000-web.new /usr/local/share/p2000-web
  systemctl restart p2000-web && sleep 2 && systemctl is-active p2000-web'
echo "== klaar"
