#!/usr/bin/env python3
"""Proef: een klein model (lineair, op letter-n-grammen) leren van de regels, en kijken of het beter tegen verminkte
tekst kan dan de regels zelf.

  distilleer.py <export.json> [--paren paren.json] [--incident pad/naar/incident.rs]

Traint op unieke teksten met de soort volgens de regels (80%), en meet op de rest:
  1. schoon: hoe vaak model en regels het eens zijn;
  2. kunstmatig verminkt (tekens vervangen door '?', begin of eind eraf): hoe vaak regels en model op de verminkte
     tekst nog de soort van de schone tekst geven;
  3. echte paren (optioneel, `--paren`: JSON-lijst van [verminkte tekst, schone tekst]): idem.
Draait op de processor (scikit-learn), in een minuut. Het model zelf blijft lokaal: het is uit echte meldingen geleerd.
"""
import argparse, collections, json, os, random, sys, time

HIER = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HIER)
from gouden import STANDAARD_RS, lees_export  # noqa: E402
from soortpy import is_test, laad  # noqa: E402


def verminkt(t, rnd):
    t = list(t)
    soort = rnd.random()
    if soort < 0.6:  # 1-3 tekens kapot
        for _ in range(rnd.randint(1, 3)):
            i = rnd.randrange(len(t))
            t[i] = "?"
    elif soort < 0.8:  # begin eraf
        t = t[rnd.randint(3, max(3, len(t) // 3)):]
    else:  # eind eraf
        t = t[: len(t) - rnd.randint(3, max(3, len(t) // 3))]
    return "".join(t)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("export")
    p.add_argument("--paren")
    p.add_argument("--incident", default=STANDAARD_RS)
    p.add_argument("--zaad", type=int, default=1)
    a = p.parse_args()
    from sklearn.feature_extraction.text import TfidfVectorizer
    from sklearn.svm import LinearSVC

    soort = laad(a.incident)
    rnd = random.Random(a.zaad)
    teksten = sorted({(r.get("tekst") or "").strip() for r in lees_export(a.export)} - {""})
    teksten = [t for t in teksten if not is_test(t)]
    gelabeld = [(t, soort(t)) for t in teksten]
    gelabeld = [(t, s) for t, s in gelabeld if s]
    rnd.shuffle(gelabeld)
    k = int(len(gelabeld) * 0.8)
    train, test = gelabeld[:k], gelabeld[k:]
    print(f"{len(teksten)} unieke teksten, {len(gelabeld)} met een soort; train {len(train)}, test {len(test)}")

    t0 = time.time()
    vec = TfidfVectorizer(analyzer="char_wb", ngram_range=(2, 4), lowercase=True, min_df=3, sublinear_tf=True)
    X = vec.fit_transform([t for t, _ in train])
    model = LinearSVC(C=0.5).fit(X, [s for _, s in train])
    print(f"getraind in {time.time() - t0:.0f} s; {X.shape[1]} kenmerken, {len(model.classes_)} soorten, "
          f"gewichten ~{model.coef_.size * 4 / 1e6:.1f} MB als float32 (dun te maken)")

    def voorspel(ts):
        return model.predict(vec.transform(ts))

    pred = voorspel([t for t, _ in test])
    eens = sum(p == s for p, (_, s) in zip(pred, test))
    print(f"1. schoon: model = regels in {eens}/{len(test)} = {100 * eens / len(test):.1f}%")
    fout = collections.Counter((s, p) for p, (_, s) in zip(pred, test) if p != s)
    print("   meest verwisseld (regels -> model):", ", ".join(f"{s}->{p} {n}" for (s, p), n in fout.most_common(6)))

    def robuust(naam, paren):
        if not paren:
            return
        regels = sum(soort(v) == s for v, s in paren)
        mdl = sum(p == s for p, (_, s) in zip(voorspel([v for v, _ in paren]), paren))
        n = len(paren)
        print(f"{naam}: soort van de schone tekst behouden: regels {100 * regels / n:.1f}%, model {100 * mdl / n:.1f}% (n={n})")

    robuust("2. kunstmatig verminkt", [(verminkt(t, rnd), s) for t, s in test])
    if a.paren:
        echt = [(v, soort(s)) for v, s in json.load(open(a.paren))]
        robuust("3. echte verminkte paren", [(v, s) for v, s in echt if s])
        # Waar de regels op de verminkte tekst niets meer vinden, vult het model aan; hoe vaak goed?
        gat = [(v, s) for v, s in echt if s and not soort(v)]
        if gat:
            pg = voorspel([v for v, _ in gat])
            goed = sum(p == s for p, (_, s) in zip(pg, gat))
            print(f"   regels vinden niets op de verminkte tekst: {len(gat)}; model heeft er {goed} goed")


if __name__ == "__main__":
    main()
