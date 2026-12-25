# Bouwplan flex-decoder

Werk fase voor fase. Vink af en noteer in het logboek onderaan.

## Fase 0: opzet (klaar)

- [x] Workspace, flake, toolchain, CLAUDE.md
- [x] `flex`-crate: types, BCH(31,21) met één-bitcorrectie, multimon-ng-parser, ontdubbelsleutel
- [x] `flex-decoder`: stdin (multimon-ng) → JSON-regels, `--node`, `--dedup`
- [x] Unit-tests met verzonnen voorbeeldregels

## Fase 1: tweede ontvanger met de bestaande keten (klein)

- [ ] RTL-SDR testen op een host (`rtl_test`, ppm bepalen)
- [ ] `rtl_fm | multimon-ng | flex-decoder` een uur laten lopen; JSON-regels controleren
- [ ] Vergelijken met wat de meterkast-decoder in dezelfde periode op `p2000/core/msg` zag
      (aantal, ontbrekende, verschillen in tekst)
- [ ] Opnames maken (IQ + audio + multimon-uitvoer) voor de volgende fasen, buiten git

## Fase 2: eigen DSP (IQ → bits)

- [ ] Crate `flex-dsp`: u8-IQ → `Complex32`, mixen, decimeren, FM-discriminator (met toestand tussen buffers)
- [ ] Laagdoorlaat, klokherstel, slicer → bits
- [ ] Gereedschap: bits/audio uit een opname dumpen; audio vergelijken met `rtl_fm`-uitvoer
- [ ] Bron `rtl_tcp` (client) en bestand (`*.cu8`)

## Fase 3: eigen FLEX-framelaag

- [ ] Sync zoeken; A-woordcodes en bitvolgorde verifiëren met opnames
- [ ] FIW (cyclus/frame), BIW, de-interleaving van blokken
- [ ] Korte adressen → capcode (verifiëren), lange adressen
- [ ] Alfanumerieke berichten, fragmenten samenvoegen
- [ ] BCH twee-bitcorrectie
- [ ] Regressietest: eigen decoder vs. multimon-ng op alle lokale opnames (≥ 99 % gelijk)

## Fase 4: één binary in het homelab

- [ ] Feature `zenoh`: publiceren op `p2000/<node>/msg`; `p2000/<node>/status` (voorstel)
- [ ] Feature `amqp` (optioneel)
- [ ] Nix-pakket + NixOS-module (systemd, `DynamicUser`, toegang tot de dongle)
- [ ] Cross-builds aarch64/armv7/riscv64; Forgejo-CI (`nix flake check`, tests)
- [ ] Draaien naast de meterkast-decoder; spil ontdubbelt

## Fase 5: ideeën (pas na fase 4)

- [ ] `no_std`-variant van `flex` voor een MCU met FSK-ontvanger in direct mode
- [ ] Zenoh-Flow-operators (DSP en FLEX als losse stappen)
- [ ] Bandfilter voor 169 MHz meten (met en zonder)

## Logboek

- 2026-12-19: opzet gemaakt (fase 0).
