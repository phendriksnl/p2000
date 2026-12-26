# scripts/llm: regels voor de soort incident toetsen met een taalmodel

Gereedschap om `crates/p2000-model/src/incident.rs` te verbeteren. Een open taalmodel achter een OpenAI-compatibel
endpoint (bijvoorbeeld vLLM op een gehuurde GPU) deelt unieke meldingsteksten in. Daarna vergelijk je dat met de
regels: waar is het model het oneens, en welke teksten vallen buiten de regels? Het model draait **niet** in de live
keten; het is een zoeklicht voor nieuwe zoekwoorden en fouten.

| Bestand | Wat |
|---|---|
| `soortpy.py` | Python-nabootsing van `soort()`/`is_test()`: leest de lijsten `SOORTEN` en `VANGNET` uit `incident.rs` |
| `labels.py` | stuurt teksten naar het endpoint (gestructureerde JSON-uitvoer: soort, zekerheid, beschadigd, voorstel); hervatbaar |
| `vergelijk.py` | zet regel tegenover model, gewogen met het aantal meldingen per tekst |
| `gouden.py` | gouden set: gelaagde steekproef trekken om met de hand te labelen (`trek`), regels ertegen meten (`meet`) |
| `distilleer.py` | proef: klein lineair model op letter-n-grammen leren van de regels, robuustheid tegen verminking meten |

## Werkwijze

1. **Export** (lokaal, nooit in git): alle meldingen als JSON (`tekst`, `discipline`, `incident`, `locatie.precisie`)
   via de alleen-lezen databasegebruiker. Ontdubbel op tekst, met lange getallen (ritnummers, capcodes) vervangen door
   `#`. Schrijf JSONL met `{"i", "tekst", "discipline", "n", "regel"}`, waarbij `regel` de uitkomst van `soortpy` is.
2. **Endpoint**: bijvoorbeeld een pod met `vllm/vllm-openai` en een kwantiseerd model van rond de 14B
   (`--max-model-len 2048 --enable-prefix-caching`). Gebruik een willekeurige sleutel in `VLLM_API_KEY`, een minimale
   CUDA-versie die past bij de image, en een automatische stoptijd.
3. **Labelen**:

   ```sh
   VLLM_API_KEY=... python3 labels.py --url https://<endpoint>/v1 --model <model> invoer.jsonl uit.jsonl
   ```

   De Runpod-proxy weigert de standaard-User-Agent van urllib (403) en verwerkt maar ongeveer 5 tot 7 verzoeken
   tegelijk. Reken op ongeveer 7 teksten per seconde via de proxy, en kies dus vooral teksten zonder regel-soort plus
   een steekproef van de rest.
4. **Vergelijken**: `python3 vergelijk.py invoer.jsonl uit.jsonl`. Lees de verschillen en zet wat klopt als regel
   in `incident.rs`, met een verzonnen testgeval. Verhoog daarna `KENMERK_VERSIE` in `crates/p2000-web/src/db.rs`.

## Gouden set

```sh
python3 gouden.py trek export.json ~/.local/share/p2000/gouden.csv   # ~400 teksten, kolom 'juist' = regels
# kolom 'juist' met de hand nalopen en verbeteren (leeg = geen soort)
python3 gouden.py meet ~/.local/share/p2000/gouden.csv               # na elke wijziging aan incident.rs
```

Het script weigert een pad binnen de repo. De export is de JSON-uitvoer van
`SELECT tekst, discipline FROM melding` (alleen-lezen gebruiker) of JSONL met die velden.

## Klein model (proef)

`distilleer.py export.json [--paren paren.json]` (scikit-learn, bijv. via
`nix shell --impure --expr 'with import (builtins.getFlake "nixpkgs") {}; python3.withPackages (p: [p.scikit-learn])'`).
Eerste meting (december 2026, 171.000 unieke teksten): op schone tekst 99,8% gelijk aan de regels; bij kunstmatige
verminking houdt het model in 95,7% de juiste soort tegen 70,8% voor de regels, op 174 echte verminkte paren 83,3%
tegen 75,3%. Niet in de live keten: het samenvoegen van verminkte kopieën (`crates/p2000-web/src/samenvoegen.rs`)
houdt daar al de schone tekst, en het model is ongeveer 10 MB.

## Let op

- Geen echte meldingen in git (zie `CLAUDE.md`, regel 3): export, invoer en uitvoer blijven buiten de repo, en
  pod en eventueel volume worden na afloop verwijderd.
- `soortpy.py` leest de Rust-bron met een reguliere expressie. Andere opmaak (een item over meerdere regels) kan dat
  breken; controleer na elke wijziging dat `lijst()` evenveel soorten vindt als er in `incident.rs` staan.
- De repo is niet opgemaakt met de standaardinstellingen van rustfmt: `cargo fmt` over de workspace herschrijft
  tientallen bestanden. Houd de bestaande compacte stijl (regels tot 120 tekens) aan.
