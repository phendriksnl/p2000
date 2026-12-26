#!/usr/bin/env python3
"""Laat een OpenAI-compatibel endpoint (vLLM) P2000-teksten indelen: soort, beschadigd, voorstel.

Invoer: JSONL met {"i", "tekst", "discipline", "regel"}; uitvoer: JSONL met {"i", ...antwoord}. Hervatbaar:
regels die al in de uitvoer staan worden overgeslagen. Sleutel uit de omgevingsvariabele VLLM_API_KEY.

    VLLM_API_KEY=... labels.py --url https://<pod>-8000.proxy.runpod.net/v1 --model <model> invoer.jsonl uit.jsonl
"""
import argparse, json, os, sys, threading, time, urllib.request
from concurrent.futures import ThreadPoolExecutor, as_completed

SOORTEN = {
    "traumaheli": "traumaheli / MMT ingezet",
    "reanimatie": "reanimatie / AED",
    "woningbrand": "brand in een woning",
    "voertuigbrand": "brand in auto/vrachtwagen/voertuig",
    "scheepsbrand": "brand aan boord van een schip",
    "gebouwbrand": "brand in gebouw, bedrijf, winkel, stal, school, zorginstelling",
    "buitenbrand": "buitenbrand: natuur, berm, container, afval",
    "brand": "brand, soort onduidelijk",
    "brandmelding": "automatische brandmelding (OMS), handmelder",
    "brandgerucht": "brandgerucht, rook, rookmelder",
    "co": "CO-melder / koolmonoxide",
    "gevaarlijke_stof": "gevaarlijke stof, gaslek, gaslucht, verontreiniging",
    "stank": "stank / hinderlijke lucht",
    "dier": "dier in nood of loslopende dieren",
    "te_water": "persoon/voertuig te water, ongeval op water, schip in nood",
    "ongeval_spoor": "ongeval met trein/tram/metro of op het spoor",
    "ongeval_weg": "verkeersongeval, aanrijding, ongeval materieel",
    "ongeval": "ongeval of letsel, soort onduidelijk",
    "hulpverlening": "technische hulpverlening (THV) aan persoon of object",
    "verkeer": "verkeershinder, stremming, afgevallen lading, pechgeval",
    "geweld": "geweld, schiet- of steekpartij, overval, explosief",
    "openbare_orde": "openbare orde, demonstratie, ordeverstoring",
    "alarm": "inbraak-, overval- of luid/optisch alarm",
    "liftopsluiting": "liftopsluiting",
    "sluiting": "buiten- of binnensluiting, deur openen",
    "wateroverlast": "wateroverlast, storm, weeralarm",
    "nutsvoorziening": "uitval stroom/gas/water",
    "assistentie": "assistentie aan ambulance/politie, afhijsen, tillen",
    "nacontrole": "nacontrole",
    "dienstverlening": "dienstverlening / meting",
    "achtervolging": "achtervolging",
    "verdacht": "verdacht persoon/voertuig/situatie",
    "opschaling": "GRIP-opschaling",
    "brug": "brug vrijhouden voor hulpdiensten",
    "herbezetting": "herbezetting, kazerneren, retour, aflossing, geplande actie",
    "contact": "verzoek om contact met meldkamer/OC, bericht aan eenheid",
    "besteld": "besteld (niet-spoed) ambulancevervoer (B1/B2)",
    "vws": "vooruitgeschoven post / posten (ambulance standby)",
    "oefening": "oefening, test, proefalarm",
    "ambulancerit": "ambulance-spoedrit (A0/A1/A2) zonder omschrijving van de klacht",
    "geen": "geen inhoud te bepalen",
    "anders": "past in geen van deze; geef dan een kort voorstel",
}

SYSTEEM = (
    "Je deelt Nederlandse P2000-pageberichten van hulpdiensten in. Ze staan vol afkortingen van meldkamers "
    "(BR = brand, OMS = automatische melding, THV = technische hulpverlening, MKA/MKB = meldkamer ambulance/brandweer, "
    "OC = operationeel centrum politie, A1/A2/B1/B2 = urgentie ambulance, P 1/P 2 = prioriteit brandweer, "
    "plaatscodes als ROTTDM, SGRAVH). Kies één soort uit de lijst, op basis van wat er echt in de tekst staat; "
    "verzin niets. beschadigd = true als de tekst zichtbaar verminkt is door ontvangstfouten (rare tekens, "
    "afgebroken woorden, ontbrekend begin). voorstel: alleen bij soort 'anders' een kort Nederlands label, "
    "anders een lege string. Soorten:\n" + "\n".join(f"- {k}: {v}" for k, v in SOORTEN.items())
)

SCHEMA = {
    "type": "object",
    "properties": {
        "soort": {"type": "string", "enum": list(SOORTEN)},
        "zeker": {"type": "string", "enum": ["hoog", "middel", "laag"]},
        "beschadigd": {"type": "boolean"},
        "voorstel": {"type": "string", "maxLength": 60},
    },
    "required": ["soort", "zeker", "beschadigd", "voorstel"],
    "additionalProperties": False,
}


def vraag(url, sleutel, model, rij, pogingen=4):
    body = {
        "model": model,
        "messages": [
            {"role": "system", "content": SYSTEEM},
            {"role": "user", "content": f"Discipline (uit capcode): {rij['discipline']}\nTekst: {rij['tekst']}"},
        ],
        "temperature": 0,
        "max_tokens": 80,
        "response_format": {"type": "json_schema", "json_schema": {"name": "label", "schema": SCHEMA, "strict": True}},
        "chat_template_kwargs": {"enable_thinking": False},
    }
    data = json.dumps(body).encode()
    for p in range(pogingen):
        try:
            req = urllib.request.Request(
                url + "/chat/completions", data=data,
                # Eigen User-Agent: de Runpod-proxy weigert die van urllib (403).
                headers={"Content-Type": "application/json", "Authorization": f"Bearer {sleutel}", "User-Agent": "p2000-labels/1"},
            )
            with urllib.request.urlopen(req, timeout=120) as r:
                antw = json.load(r)
            return {"i": rij["i"], **json.loads(antw["choices"][0]["message"]["content"])}
        except Exception as e:  # noqa: BLE001 - opnieuw proberen, daarna als fout vastleggen
            fout = repr(e)
            time.sleep(2 * (p + 1))
    return {"i": rij["i"], "fout": fout}


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--url", required=True)
    a.add_argument("--model", required=True)
    a.add_argument("--parallel", type=int, default=96)
    a.add_argument("--max", type=int, default=0, help="hooguit zoveel nieuwe regels (0 = alles)")
    a.add_argument("invoer")
    a.add_argument("uitvoer")
    arg = a.parse_args()
    if not arg.url.startswith("https://"):
        sys.exit("alleen https")
    sleutel = os.environ["VLLM_API_KEY"]
    klaar = set()
    if os.path.exists(arg.uitvoer):
        for regel in open(arg.uitvoer):
            r = json.loads(regel)
            if "fout" not in r:
                klaar.add(r["i"])
    rijen = [r for r in map(json.loads, open(arg.invoer)) if r["i"] not in klaar]
    if arg.max:
        rijen = rijen[: arg.max]
    print(f"{len(klaar)} al klaar, {len(rijen)} te doen", file=sys.stderr)
    slot = threading.Lock()
    start, n, fouten = time.time(), 0, 0
    with open(arg.uitvoer, "a") as uit, ThreadPoolExecutor(arg.parallel) as pool:
        for f in as_completed([pool.submit(vraag, arg.url, sleutel, arg.model, r) for r in rijen]):
            r = f.result()
            with slot:
                uit.write(json.dumps(r, ensure_ascii=False) + "\n")
                n += 1
                fouten += "fout" in r
                if n % 1000 == 0:
                    uit.flush()
                    print(f"{n}/{len(rijen)}  {n / (time.time() - start):.1f}/s  fouten {fouten}", file=sys.stderr)
    print(f"klaar: {n} in {time.time() - start:.0f} s, fouten {fouten}", file=sys.stderr)


if __name__ == "__main__":
    main()
