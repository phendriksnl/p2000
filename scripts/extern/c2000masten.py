#!/usr/bin/env python3
"""Importeert de publieke community-lijst van C2000-opstelpunten (`c2000masten.nl`) naar JSON voor `/api/masten`.

Let op: dit betreft door vrijwilligers verzamelde **C2000 (TETRA)**-locaties — een deel wordt gedeeld met P2000,
maar het is geen officiële of volledige P2000-lijst. Bewaar de uitvoer lokaal (buiten git) en geef hem aan
`p2000-web` via `--masten-pad` (of env `P2000WEB_MASTEN`).

Gebruik:
  python3 scripts/extern/c2000masten.py -o ~/.local/share/p2000/masten.json
"""

import argparse
import json
import os
import re
import sys
import urllib.request

URL = "https://www.c2000masten.nl/"
MARKER_RE = re.compile(
    r"LatLng|position\s*:\s*\{\s*lat\s*:\s*([0-9.\-]+)\s*,\s*lng\s*:\s*([0-9.\-]+)\s*\}.*?title\s*:\s*'([^']*)'"
)
MARKER_SIMPLE_RE = re.compile(
    r"position:\{lat:([0-9.\-]+),lng:([0-9.\-]+)\},map:map,title:'([^']*)'"
)
DATUM_RE = re.compile(r"\((\d{4}-\d{2}-\d{2})\)")


def parse_markers(html: str):
    """Haalt unieke (lat, lon, datum) uit de Google Maps marker-regels."""
    gezien = set()
    uit = []
    for m in MARKER_SIMPLE_RE.finditer(html):
        lat, lon = float(m.group(1)), float(m.group(2))
        if not (50.5 <= lat <= 53.7 and 3.2 <= lon <= 7.4):
            continue
        sleutel = (round(lat, 5), round(lon, 5))
        if sleutel in gezien:
            continue
        gezien.add(sleutel)
        titel = m.group(3)
        dm = DATUM_RE.search(titel)
        datum = dm.group(1) if dm else ""
        notitie = f"C2000 (TETRA) community-opstelpunt · bron: c2000masten.nl"
        if datum:
            notitie += f" · geregistreerd: {datum}"
        uit.append({
            "naam": f"C2000 {lat:.4f}, {lon:.4f}",
            "lat": lat,
            "lon": lon,
            "soort": "c2000",
            "notitie": notitie,
        })
    return uit


def main():
    p = argparse.ArgumentParser(description="Exporteer c2000masten.nl naar JSON voor /api/masten (lokaal bewaren)")
    p.add_argument("-o", "--uit", default="-", help="Uitvoerpad (standaard stdout)")
    p.add_argument("--bestand", help="Lees lokaal HTML-bestand in plaats van ophalen")
    args = p.parse_args()

    if args.bestand:
        with open(args.bestand, "r", encoding="utf-8", errors="replace") as f:
            html = f.read()
    else:
        req = urllib.request.Request(URL, headers={"User-Agent": "p2000-masten-import/1.0"})
        with urllib.request.urlopen(req, timeout=30) as r:
            html = r.read().decode("utf-8", errors="replace")

    masten = parse_markers(html)
    if not masten:
        sys.exit("Geen markers gevonden (is de opmaak van c2000masten.nl veranderd?).")

    data = json.dumps(masten, indent=2, ensure_ascii=False) + "\n"
    if args.uit == "-":
        sys.stdout.write(data)
    else:
        pad = os.path.expanduser(args.uit)
        os.makedirs(os.path.dirname(os.path.abspath(pad)), exist_ok=True)
        with open(pad, "w", encoding="utf-8") as f:
            f.write(data)
        print(f"{len(masten)} C2000-opstelpunten geschreven naar {pad}", file=sys.stderr)


if __name__ == "__main__":
    main()
