#!/usr/bin/env bash
# Bouwt de iconenatlas voor de kaart: crates/p2000-ui/iconen/*.svg (wit, 24x24) -> crates/p2000-ui/src/iconen.png,
# 8 per rij, 64x64 per icoon, alfabetisch (dezelfde volgorde als ICONEN in crates/p2000-ui/src/iconen.rs).
# Vereist resvg en ImageMagick, bijv.: nix shell nixpkgs#resvg nixpkgs#imagemagick -c scripts/iconen.sh
set -euo pipefail
cd "$(dirname "$0")/.."
BRON=crates/p2000-ui/iconen
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
for f in "$BRON"/*.svg; do
  resvg -w 64 -h 64 "$f" "$TMP/$(basename "${f%.svg}").png"
done
magick montage "$TMP"/*.png -background none -tile 8x -geometry 64x64+0+0 PNG32:crates/p2000-ui/src/iconen.png
echo "$(ls "$BRON"/*.svg | wc -l) iconen -> crates/p2000-ui/src/iconen.png ($(magick identify -format '%wx%h' crates/p2000-ui/src/iconen.png))"
