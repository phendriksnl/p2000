# Bouwplan flex-decoder

Werk fase voor fase. Vink af en noteer in het logboek onderaan.

## Fase 0: opzet (klaar)

- [x] Workspace, flake, toolchain, CLAUDE.md
- [x] `flex`-crate: types, BCH(31,21) met één-bitcorrectie, multimon-ng-parser, ontdubbelsleutel
- [x] `flex-decoder`: stdin (multimon-ng) → JSON-regels, `--node`, `--dedup`
- [x] Unit-tests met verzonnen voorbeeldregels

## Fase 1: tweede ontvanger met de bestaande keten (klein)

- [x] RTL-SDR testen op een host (`rtl_test`; NESDR SMArt v5 met TCXO, ppm 0)
- [x] Keten `rtl_sdr | flex-opname | multimon-ng | flex-decoder` als dienst `p2000-sdr` ([OPNAMES.md](OPNAMES.md));
      `flex-opname` vervangt `rtl_fm` en schrijft tegelijk de IQ weg
- [ ] Een week vergelijken met wat de T-Echo op `p2000/core/msg` zag (aantal, ontbrekende, verschillen in tekst);
      eerste 5 minuten: 18 (SDR) tegen 16 (T-Echo)
- [x] Opnames maken (IQ per uur + multimon-uitvoer per dag), buiten git
- [x] Tweede RTL-SDR op een andere locatie (voor §3.3 van ML-DEMODULATOR: labels over twee plekken)

## Fase 2: eigen DSP (IQ → bits)

- [x] Crate `flex-dsp`: u8-IQ → `C32`, mixen, decimeren (2 stappen naar 25,6 kS/s), FM-discriminator (met toestand
      tussen buffers), audio op 22 050 Hz in de schaal van `rtl_fm` (test: synthetische FSK → 0 bitfouten)
- [x] Klokherstel via de sync (`flex_dsp::framesync`): 16 deelsymboolposities, beste op de sync, matched filter;
      zachte symbolen per frame (polariteit: in de sync lage frequentie = 1, in FIW/data hoge frequentie = 1)
- [ ] Gereedschap: bits uit een opname dumpen (eerste versie als Python-proef, zie ML-DEMODULATOR §2)
- [ ] Bron `rtl_tcp` (client); bestand en stdin (`cu8`, `cs16`) werken: `flex-decoder --invoer cs16|cu8`

## Fase 3: eigen FLEX-framelaag

- [x] Sync zoeken; `0x870C` = 1600/2, marker en bitvolgorde (LSB-eerst) bevestigd met opnames; andere modi worden
      herkend maar niet gedecodeerd (op P2000 niet gezien)
- [x] FIW (cyclus/frame, klopt met de klok), BIW, de-interleaving van blokken (`flex::frame`)
- [x] Korte adressen → capcode (zelfde capcodes als multimon-ng), groepsberichten; lange adressen nog niet gezien
- [x] Alfanumerieke, numerieke en toonberichten; fragmenten worden doorgegeven (F/C/K), samenvoegen nog niet
- [x] BCH twee-bitcorrectie
- [ ] Zachte BCH (Chase-II) op LLR's: werkt met de klassieke én de ML-demodulator
- [x] Regressietest: eigen decoder vs. multimon-ng op de eerste opnames: 175/176 gelijk, plus 8 berichten die
      multimon-ng mist (hij stopt een frame na een leeg blok) en 1 die hij afkapt

## Fase 4: één binary in het homelab

- [x] Feature `zenoh` (standaard aan): `--zenoh tcp/<router>:7447` publiceert op `p2000/<node>/msg` en (live)
      `p2000/<node>/status`; `--invoer json` stuurt eerdere JSON-regels opnieuw uit
- [ ] Feature `amqp` (optioneel)
- [ ] Nix-pakket + NixOS-module (systemd, `DynamicUser`, toegang tot de dongle)
- [ ] Cross-builds aarch64/armv7/riscv64; Forgejo-CI (`nix flake check`, tests)
- [ ] Draaien naast de meterkast-decoder; spil ontdubbelt

## ML-demodulator (naast fase 3-4; ontwerp: [ML-DEMODULATOR.md](ML-DEMODULATOR.md))

- [x] ML-0: opnameopstelling (fase 1) draait; sync, A-woord, polariteit en SNR van de eerste opname gemeten
- [ ] ML-1: labeler `flex-label`: uurbestanden → dataset per uitgezonden frame (IQ int8, symboolraster, bits,
      masker van BCH-gecontroleerde bits, SNR-schatting). Vraagt sync + de-interleaving + BCH uit fase 3
- [ ] ML-2: training in `ml/` (PyTorch): augmentatie (ruis, frequentiefout, fading, simulcast, buurkanaal),
      1D-CNN 20–60 k parameters, splitsing op dagen, rapport met fout-tegen-SNR-curves.
      RunPod RTX 4090: 5–10 GPU-uren (±$5–9); alleen de voorbereide dataset gaat erheen, daarna weg
- [ ] ML-3: crate `flex-ml` (inferentie zonder afhankelijkheden, gouden test tegen PyTorch);
      `flex-decoder --demod klassiek|ml`
- [ ] ML-4: live A/B als eigen node naast de multimon-node en `core`, een week; daarna de tweede locatie en
      de CoreMP135 (Cortex-A7)

## Fase 5: ideeën (pas na fase 4)

- [ ] `no_std`-variant van `flex` voor een MCU met FSK-ontvanger in direct mode
- [ ] Zenoh-Flow-operators (DSP en FLEX als losse stappen)
- [ ] Bandfilter voor 169 MHz meten (met en zonder)

## Logboek

- 2026-12-19: opzet gemaakt (fase 0).
- 2026-12-26: `flex-dsp` + `flex-opname` en de dienst `p2000-sdr` (fase 1, begin fase 2). Eerste opname: 2-FSK op
  ±4,8 kHz, marker `0xA6C6AAAA` elke 3000 symbolen, A-woord `0x870C`, polariteit omgekeerd, ±27 dB SNR, ±39 % van
  de frames uitgezonden. ML-demodulator uitgewerkt (ML-DEMODULATOR.md).
- 2026-12-26 (later): eigen framelaag (`flex::frame`) en symboolklok (`flex_dsp::framesync`); `flex-decoder --invoer
  cs16|cu8`. Op de eerste opnames alle woorden BCH-goed en 175 van 176 multimon-meldingen gelijk, plus meldingen
  die multimon-ng mist. Live naast multimon-ng op beide SDR-hosts (`meldingen-eigen/`) en via Zenoh naar p2000-web,
  dat ze samenvoegt met de T-Echo (tweede host draait met gain 19,7 i.v.m. 9,5 % oversturing bij 40; eerste
  vergelijking over 4 min: beide SDR's 14 meldingen tegen 8 voor de T-Echo; eerste uur na naspelen: 125 van 135
  T-Echo-meldingen ook via SDR, 117 extra meldingen).
