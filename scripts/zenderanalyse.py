#!/usr/bin/env python3
"""Zender- en dekkingsanalyse voor P2000 (alleen ontvangen, alleen signaalstatistiek — geen meldteksten).

Subcommando's:
  iq <pad.cs16> [--fs 25600] [--max-s 120]   Multipath/simulcast-echo's meten rond FLEX-syncwoord 0xA6C6AAAA
  nodes <pad.jsonl|json|http...>             Ontvangstdekking en RSSI per node en veiligheidsregio vergelijken
  zelftest                                   Controle op synthetische data (geen echte meldingen)
"""

import argparse
import json
import math
import statistics
import sys
import urllib.request
from collections import defaultdict

SYNC_WOORD = 0xA6C6AAAA
BAUD = 1600
ZWAai_HZ = 4800.0


def _laad_numpy():
    try:
        import numpy as np
        return np
    except ImportError:
        sys.exit("numpy is vereist voor IQ-analyse (bijv. nix shell nixpkgs#python3Packages.numpy).")


def maak_sync_sjabloon(np, fs: int):
    """Complexe referentiegolfvorm voor het 32-bit FLEX-syncwoord `0xA6C6AAAA` (hogere freq = bit 0)."""
    sps = fs / BAUD
    bits = np.array([(SYNC_WOORD >> (31 - i)) & 1 for i in range(32)], dtype=np.float32)
    # Polariteit uit OPNAMES.md / ML-DEMODULATOR.md: bit 0 = +4800 Hz, bit 1 = -4800 Hz.
    freq = np.where(bits == 0, ZWAai_HZ, -ZWAai_HZ)
    samples = np.repeat(freq, int(round(sps)))
    fase = np.cumsum(2.0 * np.pi * samples / fs, dtype=np.float64)
    ref = np.exp(1j * fase).astype(np.complex64)
    return ref / (np.linalg.norm(ref) + 1e-12)


def vind_echos(np, z, fs: int, drempel: float = 0.35, venster_samples: int = 16):
    """Zoekt sterke sync-pieken en meet secundaire pieken (simulcast/multipath) in [-venster, +venster]."""
    ref = maak_sync_sjabloon(np, fs)
    n_ref = len(ref)
    if len(z) < n_ref + 2 * venster_samples:
        return []
    # Genormaliseerde correlatie in stukken (beperkt geheugen bij lange opnames)
    stap = max(n_ref * 4, 65536)
    overlap = n_ref + 2 * venster_samples
    energie_ref = float(np.sum(np.abs(ref) ** 2))
    treffers = []
    pos = 0
    while pos + n_ref < len(z):
        einde = min(len(z), pos + stap + overlap)
        blok = z[pos:einde]
        if len(blok) < n_ref:
            break
        # FFT-correlatie voor snelheid
        m = 1 << (len(blok) + n_ref - 1).bit_length()
        corr = np.fft.ifft(np.fft.fft(blok, m) * np.conj(np.fft.fft(ref, m)))[: len(blok) - n_ref + 1]
        # Lokale energie via cumulatieve som
        p2 = np.concatenate(([0.0], np.cumsum(np.abs(blok) ** 2)))
        e_blok = np.maximum(p2[n_ref:] - p2[:-n_ref], 1e-12)
        mag = np.abs(corr) / np.sqrt(e_blok * energie_ref)
        # Zoek pieken minstens 1 frame (3000 symbooltijden ~1,875 s) of 1000 samples uit elkaar
        min_afstand = max(int(fs * 0.5), n_ref)
        idx = 0
        while idx < len(mag):
            if mag[idx] >= drempel:
                sub_e = min(len(mag), idx + min_afstand)
                piek = idx + int(np.argmax(mag[idx:sub_e]))
                if piek >= venster_samples and piek + venster_samples < len(mag):
                    hoofd = float(mag[piek])
                    # CLEAN-stap (1 iteratie): trek de complexe hoofdpiek × autocorrelatie van `ref` af uit het
                    # lokale venster, zodat ook een simulcast-echo binnen één symbool (< 16 samples) zichtbaar wordt.
                    echos = []
                    sub = blok[piek - venster_samples : piek + n_ref + venster_samples]
                    if len(sub) == n_ref + 2 * venster_samples:
                        # Complexe kruiscorrelatie op offsets [-venster .. +venster]
                        c_loc = np.array([
                            np.vdot(ref, sub[k : k + n_ref]) for k in range(2 * venster_samples + 1)
                        ], dtype=np.complex64)
                        a0 = c_loc[venster_samples]
                        # Autocorrelatie van `ref` met dezelfde tekenconventie als `c_loc`:
                        # voor sub[v:] == ref is c_loc[v + off] = <ref, ref[off:]> (off > 0).
                        auto = np.array([
                            np.vdot(ref, ref) if off == 0 else (
                                np.vdot(ref[:-off], ref[off:]) if off > 0 else np.vdot(ref[-off:], ref[:off])
                            )
                            for off in range(-venster_samples, venster_samples + 1)
                        ], dtype=np.complex64)
                        gain = a0 / (np.vdot(ref, ref) + 1e-12)
                        res = np.abs(c_loc - gain * auto)
                        res_norm = res / (abs(a0) + 1e-12)
                        for off in range(-venster_samples, venster_samples + 1):
                            if abs(off) < 2:
                                continue
                            k = off + venster_samples
                            v = float(res_norm[k])
                            links = res_norm[k - 1] if k > 0 else 0.0
                            rechts = res_norm[k + 1] if k + 1 < len(res_norm) else 0.0
                            if v >= links and v >= rechts and v >= 0.2:
                                db = 20.0 * math.log10(max(v, 1e-6))
                                echos.append({"offset_samples": off, "offset_us": round(off * 1e6 / fs, 1), "rel_db": round(db, 1)})
                        echos.sort(key=lambda e: -e["rel_db"])
                    treffers.append({
                        "sample": int(pos + piek),
                        "t_s": round((pos + piek) / fs, 3),
                        "correlatie": round(hoofd, 3),
                        "echos": echos[:5],
                    })
                idx = sub_e
            else:
                idx += 1
        pos += stap
    return treffers


def cmd_iq(args):
    np = _laad_numpy()
    max_samples = int(args.max_s * args.fs)
    raw = np.fromfile(args.pad, dtype="<i2", count=max_samples * 2)
    if raw.size < 2:
        sys.exit("Leeg of te kort IQ-bestand.")
    iq = raw.astype(np.float32).reshape(-1, 2)
    z = (iq[:, 0] + 1j * iq[:, 1]) / 16384.0
    # DC-offset verwijderen
    z -= np.mean(z)
    treffers = vind_echos(np, z, args.fs, drempel=args.drempel, venster_samples=args.venster)
    print(f"Bestand: {args.pad} ({len(z)/args.fs:.1f} s @ {args.fs} S/s, 1 sample = {1e6/args.fs:.1f} us)")
    print(f"Gevonden syncs (>= {args.drempel:.2f}): {len(treffers)}")
    met_echo = [t for t in treffers if t["echos"]]
    if treffers:
        print(f"Syncs met duidelijke secundaire piek (echo/simulcast): {len(met_echo)} ({100*len(met_echo)/len(treffers):.0f} %)")
        if met_echo:
            offsets = [e["offset_us"] for t in met_echo for e in t["echos"]]
            print(f"Echo-vertraging mediaan: {statistics.median(offsets):+.1f} us (bereik {min(offsets):+.1f} .. {max(offsets):+.1f} us)")
        for t in treffers[:10]:
            echo_txt = ", ".join(f"{e['offset_us']:+.0f} us ({e['rel_db']:.1f} dB)" for e in t["echos"]) or "geen"
            print(f"  t={t['t_s']:7.3f}s  corr={t['correlatie']:.3f}  echo's: {echo_txt}")


def analyseer_nodes(records):
    """Per node en per (regio, node): aantallen, overlap en RSSI-statistiek (geen meldingsteksten)."""
    totaal = len(records)
    per_node = defaultdict(list)
    per_regio_totaal = defaultdict(int)
    per_regio_node = defaultdict(lambda: defaultdict(int))
    for r in records:
        nodes = r.get("nodes") or ([r["node"]] if r.get("node") else [])
        rssi = r.get("rssi")
        regio = r.get("regio")
        rg_key = str(regio) if regio is not None else "onbekend"
        per_regio_totaal[rg_key] += 1
        for n in set(nodes):
            per_node[n].append(rssi if isinstance(rssi, (int, float)) else None)
            per_regio_node[rg_key][n] += 1
    out_nodes = {}
    for n, rssis in sorted(per_node.items()):
        geldig = [x for x in rssis if x is not None]
        out_nodes[n] = {
            "aantal": len(rssis),
            "dekking_pct": round(100.0 * len(rssis) / totaal, 1) if totaal else 0.0,
            "rssi_mediaan": round(statistics.median(geldig), 1) if geldig else None,
            "rssi_gem": round(statistics.mean(geldig), 1) if geldig else None,
        }
    return {"totaal": totaal, "nodes": out_nodes, "regios": {k: {"totaal": per_regio_totaal[k], "nodes": dict(v)} for k, v in sorted(per_regio_node.items())}}


def _laad_records(bron: str):
    if bron.startswith("http://") or bron.startswith("https://"):
        with urllib.request.urlopen(bron, timeout=30) as r:
            data = r.read().decode("utf-8")
    else:
        with open(bron, "r", encoding="utf-8") as f:
            data = f.read()
    s = data.strip()
    if s.startswith("["):
        return json.loads(s)
    return [json.loads(line) for line in s.splitlines() if line.strip()]


def cmd_nodes(args):
    records = _laad_records(args.bron)
    res = analyseer_nodes(records)
    print(f"Meldingen geanalyseerd: {res['totaal']}")
    for n, d in res["nodes"].items():
        rssi_txt = f"RSSI med {d['rssi_mediaan']} dBm / gem {d['rssi_gem']} dBm" if d["rssi_mediaan"] is not None else "RSSI onbekend"
        print(f"  {n:16s} {d['aantal']:6d} ({d['dekking_pct']:5.1f} %)  {rssi_txt}")
    if args.per_regio:
        print("Per regio:")
        for rg, info in res["regios"].items():
            t = info["totaal"]
            if t < args.min_regio:
                continue
            delen = ", ".join(f"{n}:{100*c/t:.0f}%" for n, c in sorted(info["nodes"].items(), key=lambda kv: -kv[1]))
            print(f"  regio {rg:8s} (n={t:4d}): {delen}")


def cmd_zelftest(_args):
    np = _laad_numpy()
    fs = 25600
    ref = maak_sync_sjabloon(np, fs)
    n = fs * 3
    rng = np.random.default_rng(7)
    z = (rng.normal(0, 0.01, n) + 1j * rng.normal(0, 0.01, n)).astype(np.complex64)
    start = fs
    z[start : start + len(ref)] += ref
    # Voeg een synthetische simulcast-echo toe: +6 samples (+234,4 us), half zo sterk (-6 dB)
    z[start + 6 : start + 6 + len(ref)] += 0.5 * ref * np.exp(1j * 0.4)
    treffers = vind_echos(np, z, fs, drempel=0.35, venster_samples=16)
    assert len(treffers) == 1, f"verwacht 1 sync, kreeg {len(treffers)}"
    assert treffers[0]["echos"], f"geen echo gevonden: {treffers}"
    e = treffers[0]["echos"][0]
    assert abs(e["offset_samples"] - 6) <= 1, f"echo-offset klopt niet: {e}"
    # Node/RSSI-test (volledig verzonnen records)
    res = analyseer_nodes([
        {"nodes": ["node-a", "node-b"], "rssi": -80, "regio": 1},
        {"nodes": ["node-a"], "rssi": -84, "regio": 1},
        {"nodes": ["node-b"], "rssi": -90, "regio": 2},
    ])
    assert res["totaal"] == 3 and res["nodes"]["node-a"]["aantal"] == 2 and res["nodes"]["node-b"]["rssi_mediaan"] == -85.0
    print(f"zelftest OK: echo op {e['offset_samples']} samples ({e['offset_us']} us, {e['rel_db']} dB), node-statistiek klopt")


def main():
    p = argparse.ArgumentParser(description="Zender- en dekkingsanalyse voor P2000 (alleen signaalstatistiek)")
    sub = p.add_subparsers(dest="cmd", required=True)
    pi = sub.add_parser("iq", help="Multipath/simulcast-profiel uit een basisband-IQ-bestand (.cs16)")
    pi.add_argument("pad")
    pi.add_argument("--fs", type=int, default=25600)
    pi.add_argument("--max-s", type=float, default=120.0)
    pi.add_argument("--drempel", type=float, default=0.35)
    pi.add_argument("--venster", type=int, default=16)
    pi.set_defaults(func=cmd_iq)

    pn = sub.add_parser("nodes", help="Dekking en RSSI per node en regio (JSONL, JSON-array of API-URL)")
    pn.add_argument("bron")
    pn.add_argument("--per-regio", action="store_true")
    pn.add_argument("--min-regio", type=int, default=10)
    pn.set_defaults(func=cmd_nodes)

    pt = sub.add_parser("zelftest", help="Controle met synthetische IQ en verzonnen node-data")
    pt.set_defaults(func=cmd_zelftest)

    args = p.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
