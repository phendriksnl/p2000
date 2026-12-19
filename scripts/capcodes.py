#!/usr/bin/env python3
"""Haalt alle capcodes op van capcode.nl (https://www.capcode.nl/capsite/index.php) en schrijft
crates/p2000-web/src/capcodes.json: {capcode: [discipline, regio, plaats, omschrijving]}.

De site heeft geen API en geeft zonder filter niets terug, dus per regio één formulierverzoek, met een pauze ertussen
om de site niet te belasten. Opnieuw draaien (bijv. per kwartaal): python3 -I scripts/capcodes.py
Gegevens van capcode.nl (community); alleen voor eigen gebruik in de P2000-webapp.
"""
import html
import json
import re
import sys
import time
import urllib.parse
import urllib.request
from pathlib import Path

URL = "https://www.capcode.nl/capsite/index.php"
DOEL = Path(__file__).resolve().parent.parent / "crates/p2000-web/src/capcodes.json"
UA = "Mozilla/5.0 (p2000-homelab capcode-import; eenmalig per regio)"
PAUZE_S = 3


def haal(velden):
    data = urllib.parse.urlencode(velden).encode()
    req = urllib.request.Request(URL, data=data, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read().decode("utf-8", errors="replace")


def tekst(c):
    return re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", "", c))).strip()


def main():
    start = haal({})
    keuze = re.search(r'(?s)<select name="regio">(.*?)</select>', start)
    regios = [tekst(o) for o in re.findall(r"(?s)<option[^>]*>(.*?)</option>", keuze.group(1))] if keuze else []
    regios = [r for r in regios if r and "Selecteer" not in r]
    if len(regios) < 20:
        sys.exit(f"regiolijst niet gevonden ({regios})")
    alles = {}
    for i, regio in enumerate(regios):
        s = haal({"action": "search", "capcode": "", "discipline": "", "regio": regio})
        n = 0
        for rij in re.findall(r"(?s)<tr[^>]*>(.*?)</tr>", s):
            c = [tekst(x) for x in re.findall(r"(?s)<td[^>]*>(.*?)</td>", rij)]
            if len(c) == 5 and re.fullmatch(r"\d{6,7}", c[0]):
                code = c[0].zfill(7)
                plaats = "" if c[3] == "Onbekend" else c[3]
                alles[code] = [c[1], c[2], plaats, c[4]]
                n += 1
        print(f"{i + 1:2}/{len(regios)} {regio}: {n}", flush=True)
        time.sleep(PAUZE_S)
    DOEL.write_text(json.dumps(dict(sorted(alles.items())), ensure_ascii=False, separators=(",", ":")) + "\n")
    print(f"{DOEL}: {len(alles)} capcodes, {DOEL.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
