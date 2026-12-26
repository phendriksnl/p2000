#!/usr/bin/env python3
"""Haalt capcodes uit een of meer Scannerforum-topics (bijv. 19578 = Brandweer Fryslân) en vult
crates/p2000-web/src/capcodes.json aan. Bestaande goede capcode.nl-omschrijvingen blijven altijd intact.

Gebruik:
  python3 scripts/capcodes-scannerforum.py 19578 --regio "Fryslân" --discipline Brandweer
  python3 scripts/capcodes-scannerforum.py 19578 --droog
"""

import argparse
import html as h
import json
import re
import urllib.request
from pathlib import Path

WORTEL = Path(__file__).resolve().parent.parent
CAPCODES = WORTEL / "crates/p2000-web/src/capcodes.json"
UA = "p2000-homelab capcode-aanvuller/1.0 (eenmalige import)"


def is_leeg(entry):
    if not entry or len(entry) < 4:
        return True
    return entry[0].strip().lower() in ("", "onbekend") or not entry[3].strip()


def haal_topic(topic_id):
    url = f"https://www.scannerforum.nl/index.php?action=printpage;topic={topic_id}.0"
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    page = urllib.request.urlopen(req, timeout=30).read().decode("cp1252", errors="replace")
    clean = re.sub(r"</t[dh]>", "\t", page)
    clean = re.sub(r"</tr>|<br\s*/?>", "\n", clean)
    clean = h.unescape(re.sub(r"<[^>]+>", "", clean))
    # Pak alleen 7-cijferige P2000-capcodes gevolgd door een omschrijving op dezelfde regel.
    seen = {}
    for line in clean.splitlines():
        m = re.search(r"\b(\d{7})\b\s*\t?\s*([^\t\n]{3,140})", line)
        if not m:
            continue
        code, tekst = m.group(1), re.sub(r"\s+", " ", m.group(2)).strip()
        # Rommel uit forum-UI en onbekende entries overslaan
        if "??" in tekst or tekst.startswith("?") or tekst.startswith("Gepost op"):
            continue
        if re.match(r"^(http|www\.|\[|\d{4}-)", tekst, re.I):
            continue
        tekst = re.sub(r"\[/?[a-z]+=[^\]]*\]|\[/?[a-z]+\]", "", tekst).strip()
        if code not in seen and len(tekst) >= 3:
            seen[code] = tekst
    return seen


def raad_discipline(tekst, standaard):
    t = tekst.lower()
    if any(w in t for w in ("brandweer", "brw", "kazernealarm", "blusgroep", "ovd", "brug", "bevelvoerder")):
        return "Brandweer"
    if any(w in t for w in ("ambu", "mka", "cpa", "rav", "ghor", "mmt", "trauma")):
        return "Ambulance"
    if any(w in t for w in ("politie", "pol ", "kmar")):
        return "Politie"
    if "knrm" in t or "reddingsbrigade" in t:
        return "KNRM"
    return standaard


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("topics", nargs="+", help="Scannerforum topic-nummers (bijv. 19578)")
    a.add_argument("--regio", default="", help="regio-naam voor nieuwe entries")
    a.add_argument("--discipline", default="Onbekend", help="standaarddiscipline voor nieuwe entries")
    a.add_argument("--droog", action="store_true", help="alleen tellen, niet schrijven")
    o = a.parse_args()

    cur = json.loads(CAPCODES.read_text(encoding="utf-8"))
    start_n = len(cur)
    tot_nieuw = tot_verb = 0

    for tid in o.topics:
        seen = haal_topic(tid)
        n = v = 0
        for code, tekst in seen.items():
            disc = raad_discipline(tekst, o.discipline)
            if code not in cur:
                cur[code] = [disc, o.regio, "", tekst]
                n += 1
            elif is_leeg(cur[code]):
                cur[code] = [
                    cur[code][0] if cur[code][0] not in ("", "Onbekend") else disc,
                    cur[code][1] or o.regio,
                    cur[code][2],
                    tekst,
                ]
                v += 1
        print(f"topic {tid}: {len(seen)} codes -> +{n} nieuw, {v} verbeterd")
        tot_nieuw += n
        tot_verb += v

    print(f"totaal: {start_n} -> {len(cur)} (+{tot_nieuw} nieuw, {tot_verb} verbeterd)")
    if not o.droog and (tot_nieuw or tot_verb):
        gesorteerd = dict(sorted(cur.items()))
        CAPCODES.write_text(json.dumps(gesorteerd, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
        print(f"geschreven: {CAPCODES}")


if __name__ == "__main__":
    main()
