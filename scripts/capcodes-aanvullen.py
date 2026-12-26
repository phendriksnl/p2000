#!/usr/bin/env python3
"""Vult crates/p2000-web/src/capcodes.json aan met extra bronnen, zonder bestaande goede
capcode.nl-omschrijvingen te overschrijven.

Ondersteunde bronnen:
  --bommel PAD         CSV van p2000.bommel.net/cap2csv.php (vrij te gebruiken)
  --alarmeringen PAD   JSON (enkele API-response) of JSONL met alarmeringenp2000.nl-meldingen
                       die het veld `units` bevatten (`{capcode, description}`)

Alleen ontbrekende codes of codes met discipline "Onbekend" / lege omschrijving worden aangevuld.
Daarna eventueel opnieuw draaien: python3 -I scripts/posten.py
"""

import argparse
import csv
import json
import re
from pathlib import Path

WORTEL = Path(__file__).resolve().parent.parent
CAPCODES = WORTEL / "crates/p2000-web/src/capcodes.json"


def norm_code(c):
    m = re.fullmatch(r"\s*0*(\d{1,9})\s*", str(c))
    return m.group(1).zfill(7) if m else None


def is_leeg(entry):
    if not entry or len(entry) < 4:
        return True
    return entry[0].strip().lower() in ("", "onbekend") or not entry[3].strip()


def laad_bommel(pad, cur):
    nieuw = verb = 0
    with open(pad, encoding="utf-8", errors="replace") as f:
        for row in csv.reader(f, delimiter=";"):
            if len(row) < 5:
                continue
            code = norm_code(row[0])
            if not code:
                continue
            disc, regio, plaats, oms = [x.strip() for x in row[1:5]]
            if not oms or disc.lower() == "onbekend":
                continue
            if code not in cur:
                cur[code] = [disc, regio, plaats, oms]
                nieuw += 1
            elif is_leeg(cur[code]):
                cur[code] = [
                    disc or cur[code][0],
                    regio or cur[code][1],
                    plaats or cur[code][2],
                    oms,
                ]
                verb += 1
    return nieuw, verb


def iter_meldingen(pad):
    p = Path(pad)
    tekst = p.read_text(encoding="utf-8", errors="replace").strip()
    if not tekst:
        return
    if tekst.startswith("{"):
        d = json.loads(tekst)
        if "data" in d and isinstance(d["data"], list):
            yield from d["data"]
        else:
            yield d
        return
    for regel in tekst.splitlines():
        regel = regel.strip()
        if regel:
            yield json.loads(regel)


def laad_alarmeringen(pad, cur):
    nieuw = verb = 0
    for m in iter_meldingen(pad):
        disc = (m.get("discipline") or "Onbekend").strip()
        regio = (m.get("region") or "").strip()
        loc = m.get("location") or {}
        plaats = (loc.get("city") or "").strip() if isinstance(loc, dict) else ""
        for u in m.get("units") or []:
            code = norm_code(u.get("capcode", ""))
            oms = (u.get("description") or "").strip()
            if not code or not oms or oms.lower() == "onbekend":
                continue
            if code not in cur:
                cur[code] = [disc, regio, plaats, oms]
                nieuw += 1
            elif is_leeg(cur[code]):
                cur[code] = [
                    cur[code][0] if cur[code][0] not in ("", "Onbekend") else disc,
                    cur[code][1] or regio,
                    cur[code][2] or plaats,
                    oms,
                ]
                verb += 1
    return nieuw, verb


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--bommel", help="CSV van p2000.bommel.net/cap2csv.php")
    a.add_argument("--alarmeringen", action="append", default=[], help="JSON/JSONL met `units` van alarmeringenp2000.nl")
    a.add_argument("--droog", action="store_true", help="alleen tellen, niet schrijven")
    o = a.parse_args()

    cur = json.loads(CAPCODES.read_text(encoding="utf-8"))
    start_n = len(cur)
    tot_nieuw = tot_verb = 0

    if o.bommel:
        n, v = laad_bommel(o.bommel, cur)
        print(f"bommel:       +{n} nieuw, {v} verbeterd")
        tot_nieuw += n
        tot_verb += v
    for pad in o.alarmeringen:
        n, v = laad_alarmeringen(pad, cur)
        print(f"alarmeringen: +{n} nieuw, {v} verbeterd ({pad})")
        tot_nieuw += n
        tot_verb += v

    print(f"totaal: {start_n} -> {len(cur)} (+{tot_nieuw} nieuw, {tot_verb} verbeterd)")
    if not o.droog and (tot_nieuw or tot_verb):
        gesorteerd = dict(sorted(cur.items()))
        CAPCODES.write_text(json.dumps(gesorteerd, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
        print(f"geschreven: {CAPCODES}")


if __name__ == "__main__":
    main()
