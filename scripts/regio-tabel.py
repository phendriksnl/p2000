#!/usr/bin/env python3
"""Genereert crates/p2000-model/src/regio_data.rs uit CBS-opendata (geen sleutel nodig):
woonplaats -> veiligheidsregio(s), via woonplaats -> gemeente (86312NED, 2026) en gemeente -> veiligheidsregio (86247NED, 2026).
Opnieuw draaien als er een nieuw jaar is (tabel-ID's hieronder aanpassen): python3 -I scripts/regio-tabel.py
"""
import json
import sys
import urllib.request
from collections import defaultdict
from pathlib import Path

WOONPLAATSEN = "86312NED"
GEBIEDEN = "86247NED"
CBS = "https://opendata.cbs.nl/ODataApi/odata"
DOEL = Path(__file__).resolve().parent.parent / "crates/p2000-model/src/regio_data.rs"


def haal(url):
    rijen = []
    while url:
        with urllib.request.urlopen(url, timeout=60) as r:
            d = json.load(r)
        rijen += d["value"]
        url = d.get("odata.nextLink")
    return rijen


def kolom(tabel, prefix):
    """Key van de kolom waarvan de waarden met `prefix` beginnen (GM = gemeente, VR = veiligheidsregio)."""
    rij = haal(f"{CBS}/{tabel}/TypedDataSet?$format=json&$top=1")[0]
    for k, v in rij.items():
        if isinstance(v, str) and v.startswith(prefix) and k != "RegioS":
            return k
    sys.exit(f"geen kolom met {prefix}-codes in {tabel}")


def main():
    # woonplaatscode -> naam
    namen = {w["Key"].strip(): w["Title"].strip() for w in haal(f"{CBS}/{WOONPLAATSEN}/Woonplaatsen?$format=json")}
    gm_kol = kolom(WOONPLAATSEN, "GM")
    wp = haal(f"{CBS}/{WOONPLAATSEN}/TypedDataSet?$format=json&$select=Woonplaatsen,{gm_kol}")

    vr_kol = kolom(GEBIEDEN, "VR")
    vr_naam = f"Naam_{int(vr_kol.split('_')[1]) - 1}"
    geb = haal(f"{CBS}/{GEBIEDEN}/TypedDataSet?$format=json&$select=RegioS,{vr_kol},{vr_naam}")
    gm_vr, regios = {}, {}
    for g in geb:
        code, vr = g["RegioS"].strip(), (g[vr_kol] or "").strip()
        if code.startswith("GM") and vr.startswith("VR"):
            n = int(vr[2:])
            gm_vr[code] = n
            regios[n] = g[vr_naam].strip()

    plaats = defaultdict(set)
    for w in wp:
        n, gm = namen.get(w["Woonplaatsen"].strip()), (w[gm_kol] or "").strip()
        if n and gm in gm_vr:
            plaats[n.lower()].add(gm_vr[gm])
    if len(regios) != 25 or len(plaats) < 2000:
        sys.exit(f"onverwacht: {len(regios)} regio's, {len(plaats)} woonplaatsen")

    uit = [
        "// Gegenereerd door scripts/regio-tabel.py uit CBS-opendata "
        f"({WOONPLAATSEN} woonplaatsen, {GEBIEDEN} gebieden). Niet met de hand wijzigen.",
        "",
        "/// Veiligheidsregio's (nummer, naam volgens het CBS).",
        "pub const REGIOS: [(u8, &str); 25] = [",
        *[f"    ({n}, {json.dumps(regios[n], ensure_ascii=False)})," for n in sorted(regios)],
        "];",
        "",
        "/// Woonplaats (kleine letters) -> veiligheidsregio('s); meer dan één bij dubbele plaatsnamen. Gesorteerd.",
        f"pub const WOONPLAATSEN: [(&str, &[u8]); {len(plaats)}] = [",
        *[f"    ({json.dumps(p, ensure_ascii=False)}, &{sorted(plaats[p])})," for p in sorted(plaats)],
        "];",
        "",
    ]
    DOEL.write_text("\n".join(uit))
    print(f"{DOEL}: {len(regios)} regio's, {len(plaats)} woonplaatsen, "
          f"{sum(len(v) > 1 for v in plaats.values())} in meer regio's")


if __name__ == "__main__":
    main()
