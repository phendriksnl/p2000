#!/usr/bin/env python3
"""Posten (kazernes/standplaatsen) bij capcodes: plaats van de post afleiden uit capcodes.json en die plaats één keer
opzoeken bij PDOK (woonplaats-centrum). Schrijft crates/p2000-web/src/posten.json: {capcode: [lat, lon, plaats]}.

Post-plaats: de omschrijving vóór "(" of " -" ("Buitenpost (Blusgroep)", "Leeuwarden- Polkewiersbrug") als dat een
CBS-woonplaats is, anders het plaatsveld van capcode.nl als dat een woonplaats is. Benadering: het centrum van de
woonplaats, niet het adres van de kazerne. Opnieuw draaien na scripts/capcodes.py: python3 -I scripts/posten.py
"""
import json
import re
import time
import urllib.parse
import urllib.request
from pathlib import Path

WORTEL = Path(__file__).resolve().parent.parent
CAPCODES = WORTEL / "crates/p2000-web/src/capcodes.json"
WOONPLAATSEN = WORTEL / "crates/p2000-model/src/regio_data.rs"
DOEL = WORTEL / "crates/p2000-web/src/posten.json"
PAUZE_S = 0.3


def woonplaatsen():
    s = WOONPLAATSEN.read_text()
    return set(re.findall(r'\("([^"]+)", &\[', s))


# Geen post: codes voor de hele regio of personen (bijv. 0108999 "Monitorcode" met plaats Badhoevedorp)
GEEN_POST = re.compile(r"(?i)monitor|lichtkrant|test|persoonlijk|onbekend|persinfo|code tbv|centralist|regio|korpsalarm|officier|ovd|bvd|piket")
WEL_POST = re.compile(r"(?i)blus|post|kazerne|bevelvoerder|chauffeur|commandant|groep|ploeg|tankautospuit|ts\b|hv\b")


def post_plaats(disc, plaats, oms, bekend):
    if disc not in ("Brandweer", "Ambulance", "KNRM", "Reddingsbrigade") or GEEN_POST.search(oms):
        return None
    kandidaat = re.split(r"\s*\(|\s+-|-\s", oms)[0].strip()
    if kandidaat and kandidaat.lower() in bekend:
        return kandidaat
    # Plaatsveld van capcode.nl alleen als de omschrijving duidelijk over een post gaat
    if WEL_POST.search(oms) and plaats and plaats.lower() in bekend:
        return plaats
    return None


def pdok(plaats):
    q = urllib.parse.urlencode({"q": plaats, "fq": "type:woonplaats", "rows": 1, "fl": "weergavenaam,centroide_ll"})
    with urllib.request.urlopen(f"https://api.pdok.nl/bzk/locatieserver/search/v3_1/free?{q}", timeout=30) as r:
        docs = json.load(r)["response"]["docs"]
    if not docs or not docs[0]["weergavenaam"].lower().startswith(plaats.lower()):
        return None
    lon, lat = map(float, docs[0]["centroide_ll"][6:-1].split())
    return round(lat, 5), round(lon, 5)


def main():
    bekend = woonplaatsen()
    caps = json.loads(CAPCODES.read_text())
    per_capcode = {c: p for c, (d, _r, pl, o) in caps.items() if (p := post_plaats(d, pl, o, bekend))}
    plaatsen = sorted(set(per_capcode.values()))
    print(f"{len(per_capcode)} capcodes met een post, {len(plaatsen)} unieke plaatsen")
    punt = {}
    for i, p in enumerate(plaatsen):
        try:
            if (r := pdok(p)):
                punt[p] = r
        except Exception as e:  # noqa: BLE001 - één plaats overslaan is prima
            print("  fout bij", p, e)
        if i % 100 == 0:
            print(f"  {i}/{len(plaatsen)}", flush=True)
        time.sleep(PAUZE_S)
    uit = {c: [*punt[p], p] for c, p in sorted(per_capcode.items()) if p in punt}
    DOEL.write_text(json.dumps(uit, ensure_ascii=False, separators=(",", ":")) + "\n")
    print(f"{DOEL}: {len(uit)} capcodes, {len(punt)} plaatsen gevonden")


if __name__ == "__main__":
    main()
