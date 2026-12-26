# ML-demodulator voor FLEX (P2000)

Status: **ontwerp + opnameopstelling draait** (26-12-2026). Doel: een decoder die naast of in plaats van
multimon-ng en de T-Echo (`p2000coremp135`) op `p2000/<node>/msg` publiceert, met een getraind netwerk als
demodulator, en die vooral bij **zwak signaal** meer meldingen haalt. Alleen ontvangen; zie de afspraken in
[`crates/flex-decoder/README.md`](../../crates/flex-decoder/README.md).

## 1. Waar ML zit (en waar niet)

```mermaid
flowchart LR
  sdr[RTL-SDR] -->|cu8| dsp[flex-dsp<br/>mixen, decimeren<br/>IQ 25,6 kS/s]
  dsp --> sync[sync zoeken<br/>marker + A-woord]
  dsp --> nn[ML-demodulator<br/>CNN op complexe IQ<br/>→ zachte bits LLR]
  sync -->|symboolraster| nn
  nn --> bch[zachte BCH<br/>Chase-II]
  bch --> frame[framelaag<br/>FIW, BIW, adressen, tekst]
  frame --> uit[p2000/&lt;node&gt;/msg]
  dsp -.->|FM-audio| mm[multimon-ng<br/>referentie]
```

De klassieke keten is: discriminator, klokherstel, harde slicer, BCH met 1–2 bitcorrectie. Die verliest op vier
plekken:

1. **Drempeleffect van de FM-discriminator.** Onder ±10 dB CNR geeft de discriminator klikken. Een netwerk op de
   complexe IQ kijkt over meerdere symbolen tegelijk (bijna coherent) en heeft daar geen last van.
2. **Harde beslissingen.** De slicer gooit weg hoe zeker een bit is. Met zachte waarden (LLR's) kan BCH(31,21)+pariteit
   via Chase-II meer corrigeren: vuistregel ±2 dB winst.
3. **Simulcast.** P2000 zendt vanuit veel masten tegelijk. Waar twee masten even sterk binnenkomen, geeft het
   verschil in looptijd intersymboolinterferentie. Een CNN leert dat te egaliseren; een slicer niet.
4. **Frequentiefout en drift.** Het netwerk wordt getraind met ±2 kHz verschuiving.

De **framelaag blijft klassiek**: sync, FIW, de-interleaving, BCH en tekst. Die is exact en hoeft niet geleerd te
worden. ML vervangt alleen "IQ → bits", en levert zachte bits in plaats van harde.

**Wat dit niet is:** een netwerk op de T-Echo zelf. De SX1262 in de T-Echo geeft geen ruwe IQ. De ML-decoder draait
op de machine met de RTL-SDR en is daar een alternatief voor de T-Echo en voor multimon-ng.

## 2. Wat de eerste opname al liet zien (26-12-2026)

Opname van 5 minuten met de keten uit [OPNAMES.md](OPNAMES.md) (RTL-SDR, gain 40, buitenantenne). Alleen
signaalstatistiek; geen inhoud bekeken.

| Meting | Uitkomst |
|---|---|
| Spectrum na de discriminator | tweetoppig op **±4,8 kHz**: 2-FSK, 1600 bd, zoals verwacht |
| Markeerwoord `0xA6C6AAAA` (uit de multimon-ng-bron) | gevonden, steeds **3000 symbolen** uit elkaar (= 1,875 s, één frame) |
| A-woord | **`0x870C`** (1600/2) in 46 van de 48 syncs; complement klopt. Bevestigt `SYNC_CODES[0]` |
| Polariteit | **omgekeerd**: hogere frequentie = bit 0. De slicer moet `< 0 → 1` zijn |
| Uitgezonden frames | ±39 % van de frames heeft signaal; de rest is alleen ruis |
| Niveau | ±−11 tot −14 dBFS bij uitzending, ruisvloer −39,5 dBFS: **±27 dB SNR** |
| multimon-ng op de audio van `flex-opname` | 18 meldingen in 5 min; de T-Echo kreeg er in dezelfde periode 16 |

Wat dat betekent:

- Op deze plek is het signaal sterk. Een klassieke decoder haalt daar al vrijwel alles. De winst van ML zit bij zwak
  signaal: een binnenantenne, de meterkast, een goedkope dongle, simulcast-randgebieden of een vriendennode.
  **Verwachting: daar +3 tot 6 dB, op deze plek nauwelijks verschil.**
- Juist het sterke signaal levert de **schone labels** (zie §3). Het zwakke signaal maken we kunstmatig na, en
  later meten we het echt op een tweede plek.

## 3. Labels: zonder handwerk

Het lastige bij ML voor demodulatie is betrouwbare labels per symbool. FLEX levert die zelf:

1. **Zelf-labelen via BCH (hoofdbron).** Op sterke frames gaat het zo:
   - klassieke demodulatie, dan de sync (die geeft het exacte symboolraster), de-interleaving en BCH per codewoord;
   - een codewoord met syndroom 0 en een kloppende pariteit is op 32 bits na zeker goed;
   - die bits gaan via de interleaving terug naar hun plek in de IQ, en dat is het label;
   - sync, A-woord en FIW zijn vaste of gecontroleerde patronen en dus ook labels.

   Schatting: 2816 symbolen per frame × 39 % uitgezonden × 1920 frames per uur ≈ **2 miljoen gelabelde symbolen
   per uur**.
2. **Verslechteren (augmentatie).** Op die schone, echte IQ leggen we:
   - ruis (SNR −5 tot 20 dB);
   - frequentiefout (±2 kHz);
   - Rayleigh/Rice-fading;
   - simulcast-nabootsing: 2–3 vertraagde kopieën, 0–¼ symbool, met wisselende sterkte;
   - een buurkanaal, u8-kwantisatie en oversturing.

   De labels blijven geldig. Zo krijgen we zwak-signaaldata met de echte zendereigenschappen (zwaai, filters,
   simulcast).
3. **Twee plekken (later).** Met een tweede RTL-SDR op een andere locatie gaat het zo:
   - frames zijn te koppelen via (uur, cyclus, frame) uit het FIW;
   - een frame dat de sterke plek schoon decodeert, labelt dezelfde frame op de zwakke plek;
   - dat geeft echte zwak-signaaldata met echte storingen.

   **Te verifiëren:** of alle masten landelijk exact dezelfde frames zenden.
4. **Op berichtniveau** (alleen voor evaluatie): de JSON-regels van multimon-ng (`meldingen/<dag>.jsonl`) en wat de
   T-Echo in dezelfde periode publiceerde (`p2000/core/msg`, in de database van p2000-web).

## 4. Model

| | Keuze |
|---|---|
| Invoer | complexe IQ op 25,6 kS/s (16 samples/symbool), per frame genormaliseerd op RMS; kanalen I, Q en (optioneel) de discriminator |
| Venster | ±8 symbolen rond het symbool (272 samples); volledig convolutioneel, dus een heel frame in één keer |
| Netwerk | 1D-CNN, 6–8 lagen met residuen en dilatie, 32–64 kanalen, **20–60 k parameters** |
| Uitvoer | per symbool één logit (2-FSK) → LLR. Later 4 klassen voor 4-FSK (1600/4, 3200/4); het A-woord vertelt welke |
| Klok | het symboolraster komt van de sync, niet van het netwerk. Drift binnen een frame is verwaarloosbaar (0,5 ppm × 2816 symbolen ≈ 0,001 symbool). Training met willekeurige deelsymboolverschuiving maakt het netwerk robuust voor een halve sample fout |
| Verlies | binary cross-entropy op vertrouwde bits (masker), gewogen naar SNR-bin |
| Rekenwerk | 1600 symbolen/s × ±50 k MAC ≈ 0,1 GFLOP/s: verwaarloosbaar op x86, haalbaar op de CoreMP135 (Cortex-A7) |

**Inferentie in Rust zonder afhankelijkheden:** een eigen conv1d/ReLU/residu-implementatie van ±150 regels in een
nieuwe crate `flex-ml`. De gewichten komen uit een bestand (`model.bin` + `model.json`). Een gouden test vergelijkt
de uitvoer met PyTorch op vaste vectoren. ONNX alleen als uitwisselformaat om te controleren. Zo blijft de decoder
één statische musl-binary en kan hij later naar arm/riscv.

**Zachte BCH:** `flex::bch` krijgt Chase-II. Dat werkt zo:

1. neem de *p* (±4) minst betrouwbare bits;
2. probeer alle 2^p omkeringen en decodeer elke variant algebraïsch (2-bitcorrectie);
3. kies het geldige codewoord met de kleinste afstand in LLR's.

Dat blijft zonder afhankelijkheden en werkt ook met de klassieke demodulator: zachte waarde = discriminatoruitslag.

## 5. Evaluatie

- **Splitsing op tijd**, niet willekeurig: trainen op dagen A, testen op dag B. Anders lekken herhaalde meldingen en
  idle-patronen door.
- **Curves** van symboolfout en codewoordfout (na BCH) tegen SNR. Vergeleken worden drie varianten op dezelfde
  verslechterde testset:
  1. klassiek met harde BCH;
  2. klassiek met Chase;
  3. ML met Chase.
- **Eind-tot-eind:** meldingen per uur op dezelfde IQ. multimon-ng krijgt de audio uit `flex-opname`, de eigen decoder
  de IQ. Daarnaast wat de T-Echo zag.
- **Doel:**
  - geen achteruitgang bij sterk signaal (≥ multimon-ng);
  - **≥ 3 dB winst** bij een codewoordfout van 1 % ten opzichte van klassiek met harde BCH.
- **Live A/B:** de ML-decoder als eigen node (bijv. `sdr-<plek>-ml`) naast de multimon-node en `core`. Vergelijken met
  `flex::dedup::sleutel` over een week: wie mist wat.

## 6. Rekenkracht (RunPod) en privacy

- **Data voorbereiden lokaal (CPU):** labelen en uitsnijden in Rust, op de machine waar de opnames staan.
  Alleen uitgezonden frames, als int8-IQ: ±1,7 GB per dag. Een paar dagen = 5–10 GB.
- **Trainen:** het model is klein. Het kan op een CPU (8 cores: ±1 uur per epoch op 50 M symbolen), maar een **RTX 4090**
  maakt van een run minuten, en dat loont bij het zoeken naar architectuur en augmentatie.
- **Schatting:** 5–10 runs van 0,5–1 uur = **5–10 GPU-uren, ±$5–9** bij $0,89/u. Daarna af en toe hertrainen met
  nieuwe opnames: <1 u.
- **Privacy:**
  - de IQ bevat echte P2000-meldingen, dus niet in git en niet delen;
  - naar een pod alleen de voorbereide dataset, in een EU-datacenter, met `stopAt`;
  - pod en eventueel volume daarna weg, dataset niet op een blijvend volume laten staan;
  - het getrainde model bevat geen meldingen en mag wel in de repo (klein, enkele honderden kB).
- Werkwijze en kosten in het homelab: `GPU-HUUR` (homelab-docs).

### Synthetische rooktest op RTX 4090 (26-12-2026)

`FlexDemodNet` (65.841 parameters, 257 KB float32) getraind met `augmentatie.py` op 25,6 kS/s 2-FSK frames
(300 stappen × 32 × 256 bits) + SNR-evaluatie (51.200 bits/punt), **klaar in 6,1 s** op 1× `NVIDIA GeForce RTX 4090`
(`EU-RO-1`, pod direct na afloop verwijderd):

| Kanaal | SNR | Klassieke discriminator BER | `FlexDemodNet` BER |
|---|---|---|---|
| AWGN + freq-offset (±1,5 kHz) | −4 dB | 18,89 % | **5,78 %** |
| AWGN + freq-offset (±1,5 kHz) | 0 dB | 3,75 % | **0,29 %** |
| AWGN + freq-offset (±1,5 kHz) | +2 dB | 0,86 % | **0,03 %** |
| Simulcast + freq-offset | 0 dB | 9,05 % | **1,40 %** |
| Simulcast + freq-offset | +4 dB | 3,98 % | **0,40 %** |
| Simulcast + freq-offset | +8 dB | 1,65 % | **0,11 %** |
| Simulcast + freq-offset | +14 dB | 0,41 % | **0,01 %** |

*Let op: gemeten op synthetische IQ; de werkelijke winst op echte `p2000-sdr`-opnames volgt zodra `flex-label` de
`.npz`-dataset levert.*

## 7. Plan

Uitgewerkt als fase 1, 3 en ML-1 t/m ML-4 in [BOUWPLAN.md](BOUWPLAN.md). In het kort:

1. **Opnames (klaar).** `flex-dsp` + `flex-opname` + dienst `p2000-sdr`: IQ per uur en multimon-ng als referentie.
2. **Klassieke framelaag** (fase 3): sync, FIW, de-interleaving, BCH 2-bit, tekst, met een regressie tegen multimon-ng.
   Nodig als labelbron en als terugval.
3. **Labeler** (`flex-label`): uurbestanden → dataset (IQ per frame, symboolraster, bits, masker, SNR-schatting).
4. **Training** (`scripts/ml/demod/`, PyTorch): eerste startpakket staat klaar — `augmentatie.py` (zuiver NumPy:
   simulcast, fading, freq-offset, AWGN, u8-kwantisatie) en `train.py` (1D-CNN met residu-blokken en dilatie,
   export naar `model.bin` + `model.json`, `--droog` voor controle zonder GPU/dataset). Evaluatierapport volgt na
   labelen met `flex-label`.
5. **Inferentie + Chase** in Rust; `flex-decoder --demod ml`; live A/B; daarna de tweede locatie en de CoreMP135.

## 8. Open vragen

- Zenden alle P2000-masten landelijk exact dezelfde frames (simulcast), of verschilt de inhoud per regio?
- Komen 3200 bps of 4-FSK op P2000 voor? Tot nu toe alleen 1600/2 gezien (46 van 48 syncs; de 2 afwijkende hadden
  bitfouten in het A-woord).
- Waarom heeft maar ±39 % van de frames signaal: worden lege frames niet uitgezonden, of zijn sommige masten hier
  onder de ruis? Nagaan op de tweede locatie.
- Is het verschil met de T-Echo (18 tegen 16 in 5 min) structureel? Volgt uit een week `meldingen/*.jsonl` naast de
  database.
