# Concept: draagbare P2000-ontvanger ("radio-edition")

Een compacte, draagbare P2000-ontvanger in de vorm van een portofoon of tafelradio die:

1. **stand-alone ontvangt** (eigen scherm, batterij, ingebouwde of externe antenne), en
2. **alle services zelf kan hosten** (`flex-decoder`, Zenoh, `p2000-web`, lokale database en webfrontend).

> Alleen ontvangen (169,65 MHz FLEX). Geen zendfunctie, geen zendhardware.

## 1. Waarom?

Nu draaien de ontvanger (LilyGO T-Echo of RTL-SDR), de decoder, Zenoh, SurrealDB en de webapp over meerdere
machines. Een alles-in-één apparaat maakt het project:

- **zelfstandig en mobiel** (bijv. tijdens een oefening, in de auto of bij stroomuitval),
- **eenvoudig te repliceren** (één image, één kastje),
- **uitbreidbaar** als vaste ontvanger op een tweede locatie (plug-and-play in het netwerk).

## 2. Architectuur

```text
  Antenne (SMA, 169 MHz)
        │
        ▼
  ┌──────────────────────────────────────────────────────────┐
  │  Ontvanger (keuze):                                      │
  │   A. RTL-SDR (USB, TCXO) ──► flex-dsp + flex-decoder     │
  │   B. LilyGO T-Echo (USB-serieel) ──► p2000coremp135      │
  │   C. Ingebouwde FSK-chip (direct mode, te verifiëren)    │
  └─────────────────────────┬────────────────────────────────┘
                            │ lokaal Zenoh (127.0.0.1:7447)
                            ▼
  ┌──────────────────────────────────────────────────────────┐
  │  Embedded computer (Linux)                               │
  │   • p2000-web (HTTP/WS + API + verrijking)               │
  │   • Lokale database (SurrealDB; of lichter alternatief)  │
  │   • Lokaal scherm (framebuffer / egui kiosk-weergave)    │
  │   • Wi-Fi client + fallback hotspot voor mobiel/laptop   │
  │   • Optioneel: uplink naar een centrale server (Zenoh)   │
  └──────────────────────────────────────────────────────────┘
        │                        │
        ▼                        ▼
  Eigen LCD + knoppen      Webapp via lokaal netwerk / VPN
  + luidspreker/piep       (of publiek via reverse proxy)
```

## 3. Hardware-opties

| Onderdeel | Optie A: CoreMP135 (snelste start) | Optie B: Pi CM4 / Pi 4 (aanbevolen alles-in-één) |
|---|---|---|
| SoC / RAM | STM32MP135, 512 MB RAM | ARM64, 2–4 GB RAM |
| Scherm | Ingebouwd 2" LCD + touch | 3,5"–5" IPS (DSI of SPI) |
| Opslag | microSD | eMMC of microSD (industrial) |
| Zelf hosten | `p2000coremp135` + Zenoh + lichte UI; SurrealDB is krap in 512 MB | Complete stack incl. SurrealDB + `p2000-web` |
| Voeding | 5 V / DC-in (losse UPS/accu nodig) | 5 V USB-C + Li-ion/LiFePO4 UPS-hat |
| Verbruik (zonder RTL-SDR) | ~1–1,5 W | ~2–3,5 W |

### Ontvanger-opties

1. **Externe RTL-SDR (USB)** — nu al ondersteund door `flex-dsp` + `flex-decoder`. Beste gevoeligheid en ideaal
   om mee te experimenteren (en straks met de ML-demodulator). Nadeel: ~1,5 W extra verbruik en warm.
2. **LilyGO T-Echo (USB-serieel)** — heel zuinig en werkt direct met `p2000coremp135`, maar minder flexibel dan
   een eigen SDR-pijplijn.
3. **Ingebouwde FSK-ontvanger (later)** — een zuinige sub-GHz/VHF-ontvangerchip in direct mode (ontvangst op
   169,65 MHz; exacte bandondersteuning en gevoeligheid eerst op de bank verifiëren) direct op de behuizing met
   SMA-antenne. Ideaal voor lange batterijduur.

## 4. Behuizing & bediening (radio-vormfactor)

- **Bovenkant:** SMA-chassisdeel voor een afschroefbare 169 MHz-antenne (rubberduck of externe magneetvoet) +
  rotary encoder (scrollen door meldingen, volume, menu).
- **Voorkant:** goed afleesbaar scherm (nacht-/donkermodus standaard), 3–4 fysieke knoppen (filter, stil/dempen,
  kaart/lijst, menu), status-LED voor ontvangst/sync/accu en een kleine luidspreker of piezo voor alarmtoon.
- **Zijkant/onderkant:** USB-C (laden/voeding), USB-A (externe RTL-SDR of onderhoud), eventueel Ethernet.
- **Behuizing:** 3D-geprint (PETG/ASA voor buiten/auto) of een compacte aluminium behuizing met frontplaat.

## 5. Stroombudget (ruwe inschatting)

| Configuratie | Verbruik | 5.000 mAh @ 3,7 V (~18,5 Wh) |
|---|---|---|
| CoreMP135 + T-Echo (scherm gedimd) | ~1,5 W | ~10–12 uur |
| Pi CM4/Zero 2 W + zuinige FSK-ontvanger | ~2–2,5 W | ~6–8 uur |
| Pi CM4/4 + RTL-SDR + 4" scherm | ~4–5 W | ~3–4 uur |

Voor langere inzet: 10.000 mAh accupack of vaste 5 V/12 V voeding (auto/bureau).

## 6. Software: offline-first

- **Altijd lokaal:** ontvangen, decoderen, BCH-correctie, capcode-en postenverrijking (`capcodes.json`,
  `posten.json` zitten al in de binary), opslag en schermweergave werken zonder internet.
- **Zodra er wifi is:** PDOK-geocoding, weer (Open-Meteo), kaarttegels en optionele Zenoh-koppeling naar een
  vaste server.
- **Eigen hotspot-modus:** als bekend wifi ontbreekt, start het apparaat een eigen toegangspunt zodat je met een
  telefoon de volledige webapp kunt openen.
- **Database:** SurrealDB draait prima vanaf ~2 GB RAM (met beperkte bewaartermijn, bijv. 14–30 dagen). Op 512 MB
  (CoreMP135) is een lichtere opslag of het koppelen aan een externe server handiger.

## 7. Eigen pagina of subdomein

Voorstel voor een aparte publieke projectpagina (bijv. een subdomein naast de hoofdsite, of `/portable` binnen
de site) met:

- **Overzicht & demo:** wat het apparaat doet, foto's/renders, blokschema.
- **Bouwplan & stuklijst (BOM):** variant CoreMP135 (snel prototype) en variant alles-in-één (CM4/Pi 4).
- **Behuizing & elektronica:** STL/STEP-bestanden, bedradingsschema's, antennekeuze (link naar
  [ANTENNE-GROUNDPLANE.md](ANTENNE-GROUNDPLANE.md)).
- **Software-image:** reproducibele configuratie (bijv. NixOS-SD-image of installatiescript) en koppeling met
  `flex-decoder` en `p2000-web`.
- **Live status (optioneel):** alleen publieke node-statistieken (uptime, sync, batterij), geen privégegevens.

## 8. Fasering

1. **Fase 1 — Bankprototype:** CoreMP135 (of Pi) + RTL-SDR of T-Echo + `flex-decoder` + lokaal LCD-scherm.
2. **Fase 2 — Alles-in-één software:** `p2000-web` + lokale DB + Zenoh op één Linux-image; hotspot-fallback testen.
3. **Fase 3 — Radio-behuizing:** scherm, encoder, knoppen, accu/UPS, SMA-antenne en 3D-geprinte kast.
4. **Fase 4 — Zuinige ingebouwde ontvanger:** VHF/FSK direct-mode-module evalueren op 169,65 MHz.
5. **Fase 5 — Projectpagina / subdomein:** bouwlog, BOM, schema's, STL's en reproduceerbaar image publiceren.
