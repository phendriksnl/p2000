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
- [ ] Tweede RTL-SDR op een andere locatie (voor §3.3 van ML-DEMODULATOR: labels over twee plekken)

## Fase 2: eigen DSP (IQ → bits)

- [x] Crate `flex-dsp`: u8-IQ → `C32`, mixen, decimeren (2 stappen naar 25,6 kS/s), FM-discriminator (met toestand
      tussen buffers), audio op 22 050 Hz in de schaal van `rtl_fm` (test: synthetische FSK → 0 bitfouten)
- [ ] Klokherstel via de sync (marker `0xA6C6AAAA`), slicer → bits (polariteit: hogere frequentie = 0, gemeten)
- [ ] Gereedschap: bits uit een opname dumpen (eerste versie als Python-proef, zie ML-DEMODULATOR §2)
- [ ] Bron `rtl_tcp` (client) en bestand (`*.cu8`, `*.cs16`)

## Fase 3: eigen FLEX-framelaag

- [ ] Sync zoeken; A-woordcodes en bitvolgorde verifiëren met opnames (`0x870C` = 1600/2 en de marker bevestigd
      op 26-12-2026; de andere codes en de bitvolgorde van codewoorden nog niet)
- [ ] FIW (cyclus/frame), BIW, de-interleaving van blokken
- [ ] Korte adressen → capcode (verifiëren), lange adressen
- [ ] Alfanumerieke berichten, fragmenten samenvoegen
- [ ] BCH twee-bitcorrectie
- [ ] Zachte BCH (Chase-II) op LLR's: werkt met de klassieke én de ML-demodulator
- [ ] Regressietest: eigen decoder vs. multimon-ng op alle lokale opnames (≥ 99 % gelijk)

## Fase 4: één binary in het homelab

- [ ] Feature `zenoh`: publiceren op `p2000/<node>/msg`; `p2000/<node>/status` (voorstel)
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
