#!/usr/bin/env python3
"""Haalt exacte locaties van Nederlandse brandweerkazernes en ziekenhuizen/SEH op uit OpenStreetMap
via de Overpass API (ODbL, © OpenStreetMap-bijdragers).

Schrijft compacte lijsten (alleen punten binnen Nederland, met naam en coördinaten):
  crates/p2000-web/src/kazernes.json      -> [[lat, lon, naam], ...]
  crates/p2000-web/src/ziekenhuizen.json  -> [[lat, lon, naam, seh_bool], ...]
  crates/p2000-web/src/politie.json       -> [[lat, lon, naam], ...]
  crates/p2000-web/src/redding.json       -> [[lat, lon, naam], ...]

Gebruik: python3 -I scripts/osm-hulpdiensten.py
"""

import json
import urllib.parse
import urllib.request
from pathlib import Path

WORTEL = Path(__file__).resolve().parent.parent
OVERPASS = "https://overpass-api.de/api/interpreter"
UA = "p2000-homelab osm-hulpdiensten/1.0 (eenmalige import)"


def overpass(query):
    data = urllib.parse.urlencode({"data": query}).encode()
    req = urllib.request.Request(OVERPASS, data=data, headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=180) as r:
        return json.load(r)["elements"]


def punt(el):
    if "lat" in el and "lon" in el:
        return round(el["lat"], 5), round(el["lon"], 5)
    c = el.get("center")
    if c:
        return round(c["lat"], 5), round(c["lon"], 5)
    return None


def main():
    q = """
    [out:json][timeout:120];
    area["ISO3166-1"="NL"][admin_level=2]->.nl;
    (
      nwr["amenity"="fire_station"](area.nl);
      nwr["amenity"="hospital"](area.nl);
      nwr["amenity"="police"](area.nl);
      nwr["amenity"="rescue_station"](area.nl);
      nwr["emergency"="marine_rescue"](area.nl);
      nwr["seamark:type"="rescue_station"](area.nl);
    );
    out center tags;
    """
    els = overpass(q)
    kazernes, ziekenhuizen, politie, redding = [], [], [], []
    gezien_k, gezien_z, gezien_p, gezien_r = set(), set(), set(), set()
    for el in els:
        p = punt(el)
        if not p:
            continue
        lat, lon = p
        if not (50.6 <= lat <= 53.7 and 3.2 <= lon <= 7.4):
            continue
        tags = el.get("tags") or {}
        naam = (tags.get("name") or "").strip()
        soort = tags.get("amenity")
        sleutel = (naam.lower(), round(lat, 3), round(lon, 3))
        if soort == "fire_station":
            if sleutel not in gezien_k:
                gezien_k.add(sleutel)
                kazernes.append([lat, lon, naam or "Brandweerkazerne"])
        elif soort == "hospital":
            if sleutel not in gezien_z:
                gezien_z.add(sleutel)
                seh = tags.get("emergency", "").lower() in ("yes", "designated")
                ziekenhuizen.append([lat, lon, naam or "Ziekenhuis", seh])
        elif soort == "police":
            if sleutel not in gezien_p:
                gezien_p.add(sleutel)
                politie.append([lat, lon, naam or "Politiebureau"])
        elif (
            soort == "rescue_station"
            or tags.get("emergency") == "marine_rescue"
            or tags.get("seamark:type") == "rescue_station"
        ):
            if sleutel not in gezien_r:
                gezien_r.add(sleutel)
                redding.append([lat, lon, naam or "Reddingsstation"])

    for lst in (kazernes, ziekenhuizen, politie, redding):
        lst.sort(key=lambda x: (x[2], x[0], x[1]))

    pk = WORTEL / "crates/p2000-web/src/kazernes.json"
    pz = WORTEL / "crates/p2000-web/src/ziekenhuizen.json"
    pp = WORTEL / "crates/p2000-web/src/politie.json"
    pr = WORTEL / "crates/p2000-web/src/redding.json"
    for pad, data in ((pk, kazernes), (pz, ziekenhuizen), (pp, politie), (pr, redding)):
        pad.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
    print(f"kazernes:     {len(kazernes)} -> {pk}")
    print(f"ziekenhuizen: {len(ziekenhuizen)} ({sum(1 for z in ziekenhuizen if z[3])} met SEH) -> {pz}")
    print(f"politie:      {len(politie)} -> {pp}")
    print(f"redding:      {len(redding)} -> {pr}")


if __name__ == "__main__":
    main()
