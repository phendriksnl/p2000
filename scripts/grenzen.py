#!/usr/bin/env python3
"""Genereert crates/p2000-model/src/grenzen_data.rs: vereenvoudigde grenzen van veiligheidsregio's en provincies
voor de kaart, uit de CBS-gebiedsindelingen bij PDOK (WFS, geen sleutel nodig).
Veiligheidsregio's uit 2025 (de 2026-dienst heeft ze niet), provincies uit 2026.
Opnieuw draaien: python3 -I scripts/grenzen.py
"""
import json
import urllib.request
from pathlib import Path

WFS = "https://service.pdok.nl/cbs/gebiedsindelingen/{jaar}/wfs/v1_0?request=GetFeature&service=WFS&version=2.0.0" \
      "&typeNames=gebiedsindelingen:{laag}&outputFormat=application/json&srsName=EPSG:4326"
DOEL = Path(__file__).resolve().parent.parent / "crates/p2000-model/src/grenzen_data.rs"
TOLERANTIE = 0.002  # graden, ~150-200 m: ruim genoeg voor een overzichtskaart


def haal(jaar, laag):
    with urllib.request.urlopen(WFS.format(jaar=jaar, laag=laag), timeout=120) as r:
        return json.load(r)["features"]


def dp(punten, tol):
    """Douglas-Peucker; eerste en laatste punt blijven."""
    if len(punten) < 3:
        return punten
    (x1, y1), (x2, y2) = punten[0], punten[-1]
    dx, dy = x2 - x1, y2 - y1
    lengte = (dx * dx + dy * dy) ** 0.5
    verst, idx = -1.0, 0
    for i in range(1, len(punten) - 1):
        px, py = punten[i]
        d = abs(dy * px - dx * py + x2 * y1 - y2 * x1) / lengte if lengte else ((px - x1) ** 2 + (py - y1) ** 2) ** 0.5
        if d > verst:
            verst, idx = d, i
    if verst <= tol:
        return [punten[0], punten[-1]]
    return dp(punten[: idx + 1], tol)[:-1] + dp(punten[idx:], tol)


def snijdt_zichzelf(r):
    """Kruisen twee niet-aangrenzende zijden van de ring elkaar? (Dan kan het vullen niet goed.)"""
    def kr(a, b, c):
        return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    n = len(r)
    for i in range(n):
        a, b = r[i], r[(i + 1) % n]
        for j in range(i + 2, n):
            if i == 0 and j == n - 1:
                continue
            c, d = r[j], r[(j + 1) % n]
            if kr(a, b, c) * kr(a, b, d) < 0 and kr(c, d, a) * kr(c, d, b) < 0:
                return True
    return False


def ring(r):
    # Gesloten ring: in tweeën vereenvoudigen zodat begin/eind niet het enige vaste punt is. Snijdt het
    # resultaat zichzelf, dan met een kleinere tolerantie opnieuw.
    h, tol = len(r) // 2, TOLERANTIE
    while True:
        v = dp(r[: h + 1], tol)[:-1] + dp(r[h:], tol)
        v = v[:-1] if v[0] == v[-1] else v
        if tol < 1e-5 or not snijdt_zichzelf(v):
            return v
        tol /= 2


def vlakken(geom):
    polys = geom["coordinates"] if geom["type"] == "MultiPolygon" else [geom["coordinates"]]
    uit = []
    for p in polys:
        ringen = [ring(r) for r in p]
        if len(ringen[0]) >= 3:
            uit.append([r for r in ringen if len(r) >= 3])
    return uit


def rust(naam, features, labels, nummer):
    lab = {f["properties"]["statcode"]: f["geometry"]["coordinates"] for f in labels}
    regels, punten = [f"pub const {naam}: &[Gebied] = &["], 0
    for f in sorted(features, key=lambda f: nummer(f["properties"]["statcode"])):
        p = f["properties"]
        lx, ly = lab[p["statcode"]][:2]
        vl = vlakken(f["geometry"])
        punten += sum(len(r) for v in vl for r in v)
        rs = ", ".join(
            "&[" + ", ".join("&[" + ", ".join(f"[{x:.4f}, {y:.4f}]" for x, y in r) + "]" for r in v) + "]" for v in vl
        )
        regels.append(f"    Gebied {{ nummer: {nummer(p['statcode'])}, naam: {json.dumps(p['statnaam'], ensure_ascii=False)}, "
                      f"label: [{lx:.4f}, {ly:.4f}], vlakken: &[{rs}] }},")
    regels.append("];")
    return regels, punten


def main():
    vr, vr_lab = haal(2025, "veiligheidsregio_gegeneraliseerd"), haal(2025, "veiligheidsregio_labelpoint")
    pv, pv_lab = haal(2026, "provincie_gegeneraliseerd"), haal(2026, "provincie_labelpoint")
    assert len(vr) == 25 and len(pv) == 12, (len(vr), len(pv))
    r_regels, r_n = rust("REGIOS", vr, vr_lab, lambda c: int(c[2:]))
    # provincies op volgorde van de PV-code
    p_regels, p_n = rust("PROVINCIES", pv, pv_lab, lambda c: int(c[2:]))
    kop = [
        "// Gegenereerd door scripts/grenzen.py uit de CBS-gebiedsindelingen (PDOK WFS; veiligheidsregio's 2025,",
        f"// provincies 2026), vereenvoudigd met Douglas-Peucker ({TOLERANTIE}°). Niet met de hand wijzigen.",
        "",
        "/// Een gebied: vlakken (eerste ring buitengrens, overige gaten) als [lon, lat], plus een labelpunt.",
        "pub struct Gebied {",
        "    /// Regionummer 1-25, of de CBS-provinciecode (20-31).",
        "    pub nummer: u8,",
        "    pub naam: &'static str,",
        "    pub label: [f64; 2],",
        "    pub vlakken: &'static [&'static [&'static [[f64; 2]]]],",
        "}",
        "",
    ]
    DOEL.write_text("\n".join(kop + r_regels + [""] + p_regels + [""]))
    print(f"{DOEL}: regio's {r_n} punten, provincies {p_n} punten, {DOEL.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
