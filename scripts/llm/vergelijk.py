#!/usr/bin/env python3
"""Vergelijkt de regel-soort (incident.rs) met het LLM-label. Gewogen met n (aantal meldingen per unieke tekst).

    vergelijk.py invoer.jsonl uit.jsonl [voorbeelden-per-cel]
"""
import collections, json, sys

inv = {r["i"]: r for r in map(json.loads, open(sys.argv[1]))}
uit = {}
for r in map(json.loads, open(sys.argv[2])):
    if "fout" not in r:
        uit[r["i"]] = r
per = int(sys.argv[3]) if len(sys.argv) > 3 else 4
print(f"{len(uit)} van {len(inv)} gelabeld\n")

cel = collections.Counter()
voorbeeld = collections.defaultdict(list)
besch = collections.Counter()
voorstel = collections.Counter()
for i, l in uit.items():
    r = inv[i]
    regel = r["regel"] or "-"
    cel[(regel, l["soort"])] += r["n"]
    if len(voorbeeld[(regel, l["soort"])]) < per:
        voorbeeld[(regel, l["soort"])].append(f'{r["tekst"][:110]}  [{l["zeker"]}]')
    besch[(r["discipline"], l["beschadigd"])] += r["n"]
    if l["soort"] == "anders" and l["voorstel"]:
        voorstel[l["voorstel"].lower()] += r["n"]

gelijk = sum(n for (a, b), n in cel.items() if a == b)
regel_wel = sum(n for (a, b), n in cel.items() if a != "-")
print(f"regel heeft soort: {regel_wel} meldingen, waarvan LLM het eens: {sum(n for (a, b), n in cel.items() if a == b and a != '-')}")
print(f"overeenstemming totaal (gewogen): {gelijk}/{sum(cel.values())}\n")

print("== regel zegt X, LLM zegt Y (verschillen, gewogen)")
for (a, b), n in cel.most_common():
    if a != b and a != "-":
        print(f"{n:6}  {a} -> {b}")
        for v in voorbeeld[(a, b)]:
            print("          ", v)
print("\n== regel heeft niets, LLM wel")
for (a, b), n in cel.most_common():
    if a == "-" and b not in ("geen",):
        print(f"{n:6}  -> {b}")
        for v in voorbeeld[(a, b)]:
            print("          ", v)
print("\n== beschadigd per discipline (gewogen)")
for k, n in sorted(besch.items()):
    print(f"{n:7}  {k}")
print("\n== voorstellen bij 'anders'")
for k, n in voorstel.most_common(40):
    print(f"{n:6}  {k}")
