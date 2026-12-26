# Ontwerp flex-decoder

Status: **werkende eigen decoder** (2026-12-26; `rtl_tcp`, Chase-II, AMQP en ML-demodulator nog gepland). Gemarkeerd met **(voorstel)** is een eigen aanvulling die niet uit de gesprekken komt.

## 1. Keten

```mermaid
flowchart LR
  ant[Antenne 169,65 MHz<br/>+ bandfilter] --> sdr[RTL-SDR<br/>of rtl_tcp]
  sdr -->|IQ u8| dsp[DSP<br/>mix, decimeer, FM-discriminator,<br/>laagdoorlaat, klokherstel]
  dsp -->|bits| flex[FLEX-framelaag<br/>sync, FIW, BCH, de-interleave,<br/>adres/vector/bericht]
  flex -->|Bericht| uit[Uitvoer]
  uit --> z[(Zenoh<br/>p2000/&lt;node&gt;/msg)]
  uit --> a[(AMQP / RabbitMQ<br/>optioneel)]
  uit --> o[stdout JSON-regels]
  mm[multimon-ng -a FLEX] -.referentie / fase 1.-> flex2[multimon-parser] --> uit
```

Alles zit in één binary `flex-decoder`; onderdelen zijn crates zodat ze los te testen zijn.

| Crate | Rol | Status |
|---|---|---|
| `flex` | types (`Bericht`, `Capcode`, …), BCH(31,21) (1- en 2-bitcorrectie), multimon-ng-parser, ontdubbelen, framelaag (`flex::frame`) | werkt (175/176 gelijk aan multimon-ng + extra meldingen) |
| `flex-decoder` | binary: bron kiezen (`stdin`, `cs16`, `cu8`, `json`), uitvoer naar stdout/Zenoh/AMQP | werkt (stdout + Zenoh; AMQP en `rtl_tcp` gepland) |
| `flex-dsp` | IQ → basisband-IQ (25,6 kS/s) + FM-audio; symboolklok (`framesync`); bin `flex-opname` (opnames, zie [OPNAMES.md](OPNAMES.md)) | werkt |
| `flex-ml` | ML-demodulator: CNN-inferentie zonder afhankelijkheden, zie [ML-DEMODULATOR.md](ML-DEMODULATOR.md) | ontwerp |

## 2. Signaal en protocol (P2000)

- Frequentie **169,650 MHz**, Motorola **FLEX**. In de eigen logs steeds `1600/2`: 1600 bps, 2-FSK,
  zwaai ±4,8 kHz. 3200 bps en 4-FSK bestaan in FLEX; de decoder moet die herkennen (A-woord), maar
  ze hoeven pas later gedecodeerd te worden.
- Frame: 1,875 s, 128 frames per cyclus, 15 cycli per uur (cyclus 0-14, frame 0-127; multimon-ng
  toont `07.127`).
- Codewoorden van 32 bits: 21 data + 10 BCH + 1 pariteit. BCH(31,21) met
  g(x) = x¹⁰+x⁹+x⁸+x⁶+x⁵+x³+1 (geïmplementeerd in `flex::bch`, 1- en 2-bitcorrectie).
- Berichttypes in multimon-ng-uitvoer: `ALN` = **alfanumeriek** (niet "ambulance", zoals in een
  gesprek werd gesuggereerd), `NUM`, `TON`. Andere codes bewaren als `Onbekend`.
- Fragmentvlag `K` (compleet), `F` (fragment), `C` (vervolg); fase `A`-`D`.

Bevestigd met eigen opnames (26-12-2026, [ML-DEMODULATOR.md](ML-DEMODULATOR.md) §2 en [BOUWPLAN.md](BOUWPLAN.md)):
sync-marker `0xA6C6AAAA` tussen A-woord en zijn complement, één sync per 3000 symbolen (1,875 s), A-woord `0x870C` =
1600/2, de **polariteit** (in de sync lage frequentie = 1, in FIW/data hoge frequentie = 1), LSB-eerst bitvolgorde
per codewoord en korte adressen → dezelfde capcodes als `multimon-ng`.

Nog te verifiëren: de andere A-woordcodes in `flex::decoder::SYNC_CODES` (overgenomen uit de publieke
multimon-ng-bron; op P2000 nog niet gezien) en lange adressen (nog niet gezien in de opnames).

## 3. DSP (zoals uitgewerkt in het DSP-gesprek)

Gekozen route: **quadrature-demodulatie**, niet Goertzel. Goertzel kan, maar bij 625 µs per symbool
is de frequentieresolutie krap.

1. **IQ inlezen**: RTL-SDR levert u8-paren; omzetten naar `Complex32` met `(x - 127,5) / 127,5`.
2. **Mixen en decimeren**: afstemmen iets naast 169,65 MHz (DC-piek vermijden; `flex-opname`: 25 kHz eronder),
   digitaal terugschuiven, laagdoorlaat + decimeren naar **25,6 kS/s** (16 samples per symbool; gebouwd in `flex-dsp`).
3. **FM-discriminator**: Δθ = arg(s[k] · conj(s[k-1])). Toestand (vorige sample) bewaren tussen buffers.
4. **Laagdoorlaat** op het basisband-signaal.
5. **Symbool- en klokherstel**: gebouwd in `flex_dsp::framesync` (16 deelsymboolposities, beste op de sync, matched
   filter, zachte symbolen per frame).
6. Zachte symbolen naar de framelaag (`flex::frame`).

Crates: `num-complex`, eventueel `rustfft`; SDR via `rtlsdr`-bindings of een `rtl_tcp`-client
(**voorstel**: begin met `rtl_tcp`, dan hoeft de binary geen libusb te linken en past het bij de
bestaande opzet met `rtl_tcp` in een container).

## 4. Uitvoer en topics

Aansluiten op wat er in het homelab al draait (niet wijzigen):

| Key / queue | Payload | Status |
|---|---|---|
| `p2000/<node>/msg` | JSON, zie hieronder | werkt (stdout, Zenoh via `--zenoh`) |
| `p2000/<node>/status` | `{node, uptime_s, syncs, frames, berichten, bch_fouten, rssi_dbfs}` | werkt live (Zenoh via `--zenoh`) |
| AMQP exchange `p2000` | dezelfde JSON | optioneel, fase 4 |

`<node>`: **voorstel** `sdr-<host>` (bijv. `sdr-thuis`), zodat hij niet botst met `core`.

```json
{"v":1,"node":"sdr-test","received_at":"2026-12-19T14:00:00Z","source_time":"2025-12-14 17:32:01",
 "msg":"A2 Teststad 654321","capcodes":[2029592,120112],"type":"ALN","frag":"K",
 "cycle":8,"frame":10,"bps":1600,"decoder":"flex-decoder"}
```

`v`, `node`, `received_at`, `msg`, `capcodes`, `type`, `frag`, `cycle`, `frame` komen overeen met de
bestaande payloads; `source_time`, `bps` en `decoder` zijn extra en worden door spil genegeerd.
`discipline`, `prio` en `regio` vult deze decoder niet in.

## 5. Ontdubbelen

- Meerdere ontvangers publiceren elk; de **consument** ontdubbelt (spil doet dat al met
  `sha256(msg|capcodes)`).
- `flex::dedup::sleutel` geeft exact die genormaliseerde vorm; `--dedup N` ontdubbelt lokaal binnen
  één ontvanger (handig bij herhalingen).
- Venster kort houden (10-60 s): een nieuwe melding met dezelfde tekst uren later moet door.
- Half gedecodeerde berichten geven een andere sleutel. Mogelijke uitbreiding uit het gesprek:
  ontdubbelen op minuut + hoofdcapcode + eerste 20 tekens. Nog niet gedaan.

## 6. Varianten

| Variant | Idee | Status |
|---|---|---|
| Homelab (eigen servers) | binary als systemd-dienst op NixOS, SDR via USB of `rtl_tcp` | fase 2-4 |
| Milk-V Duo S / CoreMP135 | zelfde binary, cross-gecompileerd (riscv64 / armv7) | fase 4 |
| Zenoh-Flow / WASM | DSP- en FLEX-stappen als operators, gedistribueerd | idee, niet gepland |
| Microcontroller | FSK-ontvanger (SX1276/Si4463) in **direct/continuous mode**, bits via interrupt naar MCU, `flex`-crate `no_std` | idee; packet mode werkt niet voor FLEX |
| C2000 | zie open vragen | alleen genoemd |

## 7. Besluiten

| Besluit | Reden |
|---|---|
| Rust, niet Go | rest van de stack is Rust; Go was alleen aantrekkelijk om bestaande P2000-code |
| Eén binary met features | eenvoudig uitrollen (Patricks eis); Zenoh/AMQP/SDR als cargo-features |
| multimon-ng-uitvoer als eerste bron | direct bruikbaar en later de referentie voor tests |
| Quadrature-demodulatie | beter dan Goertzel bij 1600 bd |
| Payload gelijk aan `p2000/*/msg` | spil en p2000-web werken dan zonder wijziging |

## 8. Open vragen

- **C2000**: in de opdracht genoemd. C2000 is TETRA en versleuteld; ontvangen of decoderen van
  inhoud is niet de bedoeling. Alleen iets als "is er activiteit" zou kunnen. Eerst met Patrick bespreken.
- Waar komt classificatie (`discipline`, `prio`, `regio`)? In de decoder, of blijft dat stroomafwaarts
  (p2000-web heeft al een capcode-tabel)? Voorkeur: stroomafwaarts, één plek.
- Tijd: `received_at` is nu de systeemklok (UTC). FLEX zendt zelf tijdinformatie mee; is die bruikbaar?
- Twee-bitcorrectie BCH: inmiddels geïmplementeerd in `flex::bch`; de volgende stap is zachte BCH (Chase-II).
- RTL-SDR direct (libusb) of `rtl_tcp`? Bij een eerdere opzet in een container liep USB-doorgifte vast; `rtl_tcp`
  werkte. Voorlopig: `rtl_sdr` op de host zelf, in een pipe naar `flex-opname` (dienst `p2000-sdr`).
- Waar komt ML? Alleen in de demodulatie (IQ → zachte bits); de framelaag blijft klassiek. Zie [ML-DEMODULATOR.md](ML-DEMODULATOR.md).
- Bandfilter voor 169 MHz vóór de dongle (besproken): welk filter, en helpt het in de meterkast?
