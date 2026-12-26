#!/usr/bin/env python3
"""Gouden set: een paar honderd unieke meldingteksten, met de hand gelabeld, als vaste meetlat voor de regels.

  gouden.py trek <export.json> <gouden.csv> [--n 400] [--zaad 1]
      Gelaagde steekproef van unieke teksten (per soort volgens de huidige regels, plus "geen soort"), met de
      regelsoort alvast ingevuld in kolom `juist`. Loop de kolom na en verbeter wat fout is (leeg = geen soort).
  gouden.py meet <gouden.csv> [--incident pad/naar/incident.rs]
      Hoeveel procent van de gouden set de regels goed hebben, per soort, en welke teksten verschuiven.

De export is de JSON van SurrealDB (`SELECT tekst, discipline FROM melding`, zie README.md) of JSONL met die velden.
Echte meldingen: de CSV hoort NIET in de repo (het script weigert een pad binnen de repo) en niet op een blijvende
externe plek.
"""
import argparse, collections, csv, json, os, random, sys

HIER = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HIER))
sys.path.insert(0, HIER)
from soortpy import is_test, laad  # noqa: E402

STANDAARD_RS = os.path.join(REPO, "crates/p2000-model/src/incident.rs")


def lees_export(pad):
    with open(pad) as f:
        begin = f.read(1)
        f.seek(0)
        if begin == "[":
            data = json.load(f)
            return data[0]["result"] if data and isinstance(data[0], dict) and "result" in data[0] else data
        return [json.loads(r) for r in f if r.strip()]


def buiten_repo(pad):
    p = os.path.realpath(pad)
    if p == REPO or p.startswith(REPO + os.sep):
        sys.exit(f"weiger: {pad} ligt in de repo; de gouden set bevat echte meldingen en blijft daarbuiten")


def trek(a):
    buiten_repo(a.uit)
    soort = laad(a.incident)
    uniek = {}
    for r in lees_export(a.export):
        t = (r.get("tekst") or "").strip()
        if t and not is_test(t):
            uniek.setdefault(t, r.get("discipline", ""))
    per = collections.defaultdict(list)
    for t, d in uniek.items():
        per[soort(t) or ""].append((t, d))
    rnd = random.Random(a.zaad)
    # Elke soort minstens een paar, de rest naar verhouding van de wortel van het aantal (grote soorten niet te dominant)
    gewicht = {k: len(v) ** 0.5 for k, v in per.items()}
    tot = sum(gewicht.values())
    rijen = []
    for k, v in sorted(per.items()):
        n = min(len(v), max(3, round(a.n * gewicht[k] / tot)))
        rijen += [(t, d, k) for t, d in rnd.sample(v, n)]
    rnd.shuffle(rijen)
    with open(a.uit, "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["tekst", "discipline", "regels", "juist"])
        for t, d, k in rijen:
            w.writerow([t, d, k, k])
    os.chmod(a.uit, 0o600)
    print(f"{len(rijen)} teksten uit {len(uniek)} unieke, {len(per)} soorten -> {a.uit} (kolom 'juist' nalopen)")


def meet(a):
    soort = laad(a.incident)
    with open(a.gouden, newline="") as f:
        rijen = list(csv.DictReader(f))
    goed = collections.Counter()
    tot = collections.Counter()
    fout = []
    for r in rijen:
        juist = r["juist"].strip()
        nu = soort(r["tekst"]) or ""
        tot[juist] += 1
        if nu == juist:
            goed[juist] += 1
        else:
            fout.append((juist or "-", nu or "-", r["tekst"]))
    n = sum(tot.values())
    print(f"goed: {sum(goed.values())}/{n} = {100 * sum(goed.values()) / max(n, 1):.1f}%")
    for k in sorted(tot, key=lambda k: -tot[k]):
        print(f"  {k or '(geen)':<16} {goed[k]:>4}/{tot[k]:<4} {100 * goed[k] / tot[k]:5.1f}%")
    if fout:
        print("verschillen (juist -> regels):")
        for j, nu, t in sorted(fout):
            print(f"  {j:<14} -> {nu:<14} {t[:90]}")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    t = sub.add_parser("trek")
    t.add_argument("export")
    t.add_argument("uit")
    t.add_argument("--n", type=int, default=400)
    t.add_argument("--zaad", type=int, default=1)
    t.add_argument("--incident", default=STANDAARD_RS)
    m = sub.add_parser("meet")
    m.add_argument("gouden")
    m.add_argument("--incident", default=STANDAARD_RS)
    a = p.parse_args()
    trek(a) if a.cmd == "trek" else meet(a)


if __name__ == "__main__":
    main()
