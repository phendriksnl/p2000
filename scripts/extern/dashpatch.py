#!/usr/bin/env python3
"""Meldingen van de Dashpatch-API (https://dashpatch.pijlwagen.dev/p2000-api) als JSON-regels voor p2000/<node>/msg.

Doel: ons eigen archief repareren en aanvullen met terugwerkende kracht (gaten als de eigen ontvangers uit stonden,
verminkte meldingen). p2000-web voegt ze samen met wat onze ontvangers al hadden (zie crates/p2000-web/src/samenvoegen.rs);
de node heet standaard `dashpatch.pijlwagen.dev`, zodat de bron bij elke melding zichtbaar is (bronvermelding volgens de
API-voorwaarden). Geen bulkspiegel: alleen voor het eigen archief, binnen de bewaartermijn van p2000-web.

    export DASHPATCH_API_KEY=...            # projectsleutel (Bearer), niet in git
    scripts/extern/dashpatch.py --van 2026-12-22 --tot 2026-12-25 > dashpatch.jsonl
    flex-decoder --invoer json --zenoh tcp/<router>:7447 < dashpatch.jsonl

`--droog` haalt alleen de eerste pagina op en toont de velden (zonder meldteksten), om de koppeling te controleren.
Houdt zich aan de limiet (60 verzoeken per minuut; standaard 1 verzoek per 1,1 s) en volgt `links.next`.
Alleen standaardbibliotheek.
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

BASIS = "https://dashpatch.pijlwagen.dev/api/v1"
AGENT = "p2000-archief-import/1.0"


def haal(url, sleutel, pauze):
    """GET met nette afhandeling van 429; geeft de JSON."""
    while True:
        req = urllib.request.Request(
            url, headers={"Accept": "application/json", "Authorization": f"Bearer {sleutel}", "User-Agent": AGENT}
        )
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                data = json.load(r)
            time.sleep(pauze)
            return data
        except urllib.error.HTTPError as e:
            if e.code == 429:
                wacht = int(e.headers.get("Retry-After") or 60)
                print(f"429: {wacht} s wachten", file=sys.stderr)
                time.sleep(wacht + 1)
                continue
            raise SystemExit(f"HTTP {e.code} bij {url.split('?')[0]}: {e.read()[:300]!r}")


def capcode(c):
    """Capcode-object (of string/getal) -> int; None als er geen te vinden is."""
    if isinstance(c, dict):
        for k in ("capcode", "id", "code", "value", "number"):
            if k in c and c[k] is not None:
                return capcode(c[k])
        return None
    m = re.fullmatch(r"\s*0*(\d{1,9})\s*", str(c))
    return int(m.group(1)) if m else None


def flex_kop(m):
    """`FLEX|datum|1600/2/K/A|07.071|capcodes|ALN|tekst` -> velden, of None."""
    f = m.get("flex_message") or ""
    v = f.split("|", 6)
    return v if f.startswith("FLEX|") and len(v) == 7 else None


def tekst(m, keuze):
    """Meldtekst. `flex` (standaard): de ruwe tekst uit flex_message, gelijk aan wat onze ontvangers zien (gemeten:
    100/100). `message` is de door Dashpatch bewerkte tekst en wijkt meestal af."""
    v = flex_kop(m)
    if keuze == "flex" and v:
        return v[6].strip()
    return (m.get("message") or "").strip()


def utc(s):
    t = dt.datetime.fromisoformat(s.replace("Z", "+00:00"))
    if t.tzinfo is None:
        t = t.replace(tzinfo=dt.timezone.utc)
    return t.astimezone(dt.timezone.utc)


def regel(m, node, keuze):
    caps = [c for c in (capcode(x) for x in m.get("capcodes") or []) if c is not None]
    v = flex_kop(m)
    extra = {}
    if v:
        modus = v[2].split("/")
        cf = re.fullmatch(r"(\d+)\.(\d+)", v[3])
        if cf:
            extra.update(cycle=int(cf.group(1)), frame=int(cf.group(2)))
        if len(modus) >= 3:
            extra["frag"] = modus[2]
        extra["type"] = v[5]
    return extra | {
        "v": 1,
        "node": node,
        "received_at": utc(m["received_at"]).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "msg": tekst(m, keuze),
        "capcodes": caps,
        "type": extra.get("type", "ALN"),
        "bron": "Dashpatch (dashpatch.pijlwagen.dev)",
        "bron_id": m.get("id"),
    }


def dagen(van, tot):
    d = van
    while d <= tot:
        yield d
        d += dt.timedelta(days=1)


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--van", required=True, help="eerste dag (UTC, JJJJ-MM-DD)")
    a.add_argument("--tot", required=True, help="laatste dag (UTC, inclusief)")
    a.add_argument("--node", default="dashpatch.pijlwagen.dev")
    a.add_argument("--tekst", choices=["message", "flex"], default="flex", help="welk tekstveld (standaard flex: ruwe tekst)")
    a.add_argument("--pauze", type=float, default=1.1, help="seconden tussen verzoeken (limiet 60/min)")
    a.add_argument("--droog", action="store_true", help="alleen eerste pagina: velden en aantallen tonen")
    o = a.parse_args()
    sleutel = os.environ.get("DASHPATCH_API_KEY")
    if not sleutel:
        raise SystemExit("zet DASHPATCH_API_KEY (projectsleutel van Dashpatch)")
    van, tot = dt.date.fromisoformat(o.van), dt.date.fromisoformat(o.tot)

    totaal = verzoeken = 0
    for dag in dagen(van, tot):
        q = urllib.parse.urlencode(
            {"from": f"{dag}T00:00:00Z", "to": f"{dag}T23:59:59Z", "per_page": 100}
        )
        url, rijen = f"{BASIS}/messages?{q}", []
        while url:
            data = haal(url, sleutel, o.pauze)
            verzoeken += 1
            if o.droog:
                d = data.get("data") or []
                print("velden:", sorted(d[0]) if d else "-", file=sys.stderr)
                if d:
                    print("capcodes[0]:", d[0].get("capcodes", [None])[:1], file=sys.stderr)
                    print("flex_message gevuld:", sum(1 for m in d if m.get("flex_message")), "van", len(d), file=sys.stderr)
                    print("received_at:", d[0].get("received_at"), file=sys.stderr)
                print("meta:", data.get("meta"), "links:", sorted((data.get("links") or {}).keys()), file=sys.stderr)
                return
            rijen += data.get("data") or []
            url = (data.get("links") or {}).get("next")
        rijen = [r for r in rijen if r.get("received_at") and (r.get("message") or r.get("flex_message"))]
        rijen.sort(key=lambda r: utc(r["received_at"]))  # oudste eerst, zoals live
        for r in rijen:
            print(json.dumps(regel(r, o.node, o.tekst), ensure_ascii=False))
        sys.stdout.flush()
        totaal += len(rijen)
        print(f"{dag}: {len(rijen)} meldingen ({verzoeken} verzoeken tot nu)", file=sys.stderr)
    print(f"totaal {totaal} meldingen, {verzoeken} verzoeken", file=sys.stderr)


if __name__ == "__main__":
    main()
