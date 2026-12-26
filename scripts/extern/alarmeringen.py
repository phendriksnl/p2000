#!/usr/bin/env python3
"""Meldingen van de P2000 API van alarmeringenp2000.nl als JSON-regels voor p2000/<node>/msg.

Doel: ons eigen archief repareren en aanvullen met terugwerkende kracht (gaten als de eigen ontvangers uit stonden,
verminkte meldingen). p2000-web voegt ze samen met wat onze ontvangers al hadden (crates/p2000-web/src/samenvoegen.rs).
De node heet standaard `alarmeringenp2000.nl`, zodat de bron bij elke melding zichtbaar is.

    export ALARMERINGEN_P2000_API_KEY=p2k_live_...      # niet in git
    scripts/extern/alarmeringen.py --van 2026-12-22 --tot 2026-12-25 > extern.jsonl
    flex-decoder --invoer json --zenoh tcp/<router>:7447 < extern.jsonl

API: GET /v1/messages met fromDate/toDate, limit ≤ 100, offset ≤ 5000; 120 verzoeken per minuut. Er wordt per uur
opgehaald (oudste eerst uitgevoerd, zoals live). Alleen standaardbibliotheek.
"""

import argparse
import datetime as dt
import json
import os
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

BASIS = "https://alarmeringenp2000.nl/v1/messages"
AGENT = "p2000-archief-import/1.0"


def haal(params, sleutel, pauze):
    url = f"{BASIS}?{urllib.parse.urlencode(params)}"
    while True:
        req = urllib.request.Request(url, headers={"x-api-key": sleutel, "Accept": "application/json", "User-Agent": AGENT})
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                d = json.load(r)
            time.sleep(pauze)
            return d.get("data") or []
        except urllib.error.HTTPError as e:
            if e.code == 429:
                code = ""
                try:
                    code = json.loads(e.read()).get("code", "")
                except Exception:
                    pass
                if code == "quota_exceeded":
                    raise SystemExit("maandquotum op (quota_exceeded)")
                print("429: 60 s wachten", file=sys.stderr)
                time.sleep(60)
                continue
            raise SystemExit(f"HTTP {e.code}: {e.read()[:300]!r}")
        except (urllib.error.URLError, TimeoutError) as e:
            print(f"netwerkfout ({e}); 30 s wachten", file=sys.stderr)
            time.sleep(30)


def capcode(c):
    m = re.fullmatch(r"\s*0*(\d{1,9})\s*", str(c))
    return int(m.group(1)) if m else None


def regel(m, node):
    t = dt.datetime.fromisoformat(m["receivedAt"].replace("Z", "+00:00")).astimezone(dt.timezone.utc)
    return {
        "v": 1,
        "node": node,
        "received_at": t.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "msg": (m.get("rawMessage") or "").strip(),
        "capcodes": [c for c in (capcode(x) for x in m.get("capcodes") or []) if c is not None],
        "type": "ALN",
        "bron": "alarmeringenp2000.nl",
        "bron_id": m.get("id"),
    }


def uur_ophalen(begin, sleutel, pauze):
    """Alle meldingen in [begin, begin + 1 uur)."""
    eind = begin + dt.timedelta(hours=1) - dt.timedelta(milliseconds=1)
    rijen, offset = [], 0
    while True:
        p = {"fromDate": begin.isoformat(), "toDate": eind.isoformat(timespec="milliseconds"), "limit": 100, "offset": offset}
        d = haal(p, sleutel, pauze)
        rijen += d
        if len(d) < 100:
            return rijen
        offset += 100
        if offset > 5000:
            raise SystemExit(f"meer dan 5000 meldingen in het uur vanaf {begin}")


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--van", required=True, help="eerste dag (UTC, JJJJ-MM-DD)")
    a.add_argument("--tot", required=True, help="laatste dag (UTC, inclusief)")
    a.add_argument("--node", default="alarmeringenp2000.nl")
    a.add_argument("--pauze", type=float, default=0.6, help="seconden tussen verzoeken (limiet 120/min)")
    o = a.parse_args()
    sleutel = os.environ.get("ALARMERINGEN_P2000_API_KEY")
    if not sleutel:
        raise SystemExit("zet ALARMERINGEN_P2000_API_KEY")
    t = dt.datetime.combine(dt.date.fromisoformat(o.van), dt.time(), dt.timezone.utc)
    eind = dt.datetime.combine(dt.date.fromisoformat(o.tot) + dt.timedelta(days=1), dt.time(), dt.timezone.utc)
    eind = min(eind, dt.datetime.now(dt.timezone.utc))
    totaal, dag_n = 0, 0
    while t < eind:
        rijen = [r for r in uur_ophalen(t, sleutel, o.pauze) if r.get("receivedAt") and r.get("rawMessage")]
        gezien = set()
        rijen = [r for r in rijen if not (r.get("id") in gezien or gezien.add(r.get("id")))]
        rijen.sort(key=lambda r: r["receivedAt"])
        for r in rijen:
            print(json.dumps(regel(r, o.node), ensure_ascii=False))
        sys.stdout.flush()
        totaal += len(rijen)
        dag_n += len(rijen)
        t += dt.timedelta(hours=1)
        if t.hour == 0 or t >= eind:
            print(f"{(t - dt.timedelta(hours=1)).date()}: {dag_n} meldingen", file=sys.stderr)
            dag_n = 0
    print(f"totaal {totaal} meldingen", file=sys.stderr)


if __name__ == "__main__":
    main()
