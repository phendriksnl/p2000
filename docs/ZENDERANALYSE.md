# Zenderanalyse: simulcast, TDOA en dekkingsprofiel

Verkenning en hulpmiddelen om met meerdere eigen P2000-ontvangers (RTL-SDR en LilyGO T-Echo) beter te begrijpen
hoe het signaal binnenkomt — **alleen ontvangen**, zonder meldingsteksten te bewaren of te publiceren.

## 1. Waarom je een losse P2000-mast niet direct uit de huidige opstelling peilt

1. **Simulcast (gelijkkanaalnetwerk).** P2000 zendt in Nederland op **169,650 MHz** vanaf honderden opstelpunten
   tegelijk. Een ontvanger ziet dus een optelsom van meerdere zenders met kleine looptijdverschillen, geen enkele
   puntbron.
2. **Klok- en tijdsynchronisatiebudget voor TDOA.** Radiogolven leggen in **1 µs ongeveer 300 m** af:

   | Ketenonderdeel | Tijdresolutie | Afstand (c × Δt) |
   |---|---|---|
   | Basisband-IQ (`flex-opname`, 25,6 kS/s) | 39,1 µs/sample | ~11,7 km/sample |
   | Ruwe RTL-SDR-IQ (1,024 MS/s) | 0,98 µs/sample | ~293 m/sample |
   | Gewone RTL-SDR-klok (1–20 ppm drift) | ~1–20 µs per seconde | km's verloop zonder GPSDO |
   | Systeemklok (`start_klok_unix`, NTP) | enkele ms | honderden km's |
   | LilyGO T-Echo (SX1262, alleen tekst + RSSI) | geen IQ / geen µs-tijdstempel | niet geschikt voor TDOA |

   Conclusie: echte TDOA-lokalisatie vereist **minstens 3–4 vast opgestelde SDR's op de ruwe sample-rate met
   GPSDO/1PPS** (of een bekende referentiezender om per frame de klokdrift weg te rekenen), buiten het directe
   overlapgebied van identieke simulcast-masten.

## 2. Wat wél direct werkt: `scripts/zenderanalyse.py`

1. **Multipath-/simulcast-profiel op basisband-IQ (`iq-*.cs16`):** zoekt het FLEX-syncwoord `0xA6C6AAAA`, meet het
   complexe correlatieprofiel en rapporteert secundaire pieken (vertraging in µs en relatieve sterkte in dB). Zo zie
   je of een plek veel last heeft van twee even sterke masten — nuttig voor antennerichting en voor de
   [ML-demodulator](flex-decoder/ML-DEMODULATOR.md).
2. **Dekking & RSSI per ontvanger en veiligheidsregio (`nodes`):** vergelijkt welke nodes een melding oppikken en
   met welke mediane/gemiddelde RSSI. Alleen statistiek; teksten worden genegeerd.

```sh
python3 scripts/zenderanalyse.py zelftest
python3 scripts/zenderanalyse.py iq /srv/p2000-sdr/iq/iq-….cs16 --max-s 120
python3 scripts/zenderanalyse.py nodes https://<webserver>/api/meldingen?limit=1000 --per-regio
```

*(Opnames blijven lokaal; nooit `*.cs16`, `*.cu8` of echte meldingen committen.)*

## 3. Optionele mastenlaag op de kaart (`/api/masten`)

De officiële overheidsbronnen (Antenneregister / RDI) sluiten **C2000- en P2000-opstelpunten bewust uit** om
veiligheidsredenen (Frequentiebesluit 2013). Daarom bevat deze publieke repo geen lijst met vermeende P2000-masten.

De kaart heeft wél een optionele schakelaar **`▲ masten`**, gevoed door `/api/masten`. Wil je eigen metingen of
publieke opstelpunten tonen (bijv. je eigen ontvangers of publieke BGT-masten), geef `p2000-web` dan een lokaal,
niet-getrackt JSON-bestand mee via `--masten-pad` (of env `P2000WEB_MASTEN`):

```json
[
  {
    "naam": "Voorbeeldmast",
    "lat": 52.13,
    "lon": 5.29,
    "soort": "bgt",
    "hoogte_m": 45,
    "notitie": "publieke bron of eigen meting"
  }
]
```

Zonder bestand geeft `/api/masten` een lege lijst (`[]`) terug en toont de kaart onder de schakelaar een korte melding.
