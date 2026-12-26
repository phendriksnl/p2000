# flex-decoder

Een eigen FLEX/P2000-decoder in Rust, als **één binary**: RTL-SDR → demodulatie → FLEX-frames →
JSON → Zenoh (en optioneel AMQP/RabbitMQ). Zonder `rtl_fm | multimon-ng | script`-keten.
Twee crates: [`flex`](../flex) (protocol, BCH(31,21), multimon-ng-parser, ontdubbelen; zonder
afhankelijkheden, later `no_std`) en deze binary.

**Status: werkende eerste eigen decoder (2026-12-26).** De keten IQ → symboolklok (`flex_dsp::framesync`) →
FLEX-framelaag (`flex::frame`: FIW, BIW, de-interleaving, BCH 1-/2-bit, korte adressen, ALN/NUM/TON) → JSON/Zenoh
werkt via `flex-decoder --invoer cs16|cu8` en draait live naast `multimon-ng` als referentie. `--invoer json` speelt
eerdere JSON-regels opnieuw uit. De `multimon-ng`-invoer via stdin blijft bruikbaar als terugvaloptie. Nog gepland:
`rtl_tcp`-client, zachte BCH (Chase-II), AMQP-uitvoer en de ML-demodulator.
De DSP-voorkant staat in [`flex-dsp`](../flex-dsp), met `flex-opname` voor doorlopende opnames
([OPNAMES.md](../../docs/flex-decoder/OPNAMES.md)). De ML-demodulator is uitgewerkt in
[ML-DEMODULATOR.md](../../docs/flex-decoder/ML-DEMODULATOR.md).
Ontwerp: [docs/flex-decoder/ONTWERP.md](../../docs/flex-decoder/ONTWERP.md), plan per fase:
[docs/flex-decoder/BOUWPLAN.md](../../docs/flex-decoder/BOUWPLAN.md).

(Tot december 2026 een aparte repo; samengevoegd in p2000.)

## Waarom

- De keten bestaat nu uit losse stukken: `rtl_fm` en `multimon-ng` met een script erachter, of de
  T-Echo-decoder van `p2000coremp135`. Eén binary is makkelijker uit te rollen op een SBC
  (CoreMP135, Pi, Milk-V Duo S).
- Een pure Rust-FLEX-decoder bestaat (nog) niet als bruikbare crate.
- Leren: de DSP zelf begrijpen (IQ, FM-demodulatie, klokherstel), niet alleen gebruiken.
- Meerdere ontvangers naast elkaar (redundantie, vergelijken), met **ontdubbeling** bij de afnemer.

## Kernideeën

1. **Lagen**: SDR-bron → DSP (FM-discriminator, filter, symbool-/klokherstel) → FLEX-framelaag
   (sync, BCH(31,21), de-interleaving, adressen, tekst) → bericht → uitvoer (Zenoh/AMQP/stdout).
2. **multimon-ng als referentie**: op dezelfde opname moeten eigen decoder en multimon-ng dezelfde
   berichten geven. De multimon-ng-parser blijft bruikbaar als terugvaloptie.
3. **Zelfde payload als nu**: publiceert op `p2000/<node>/msg` met de velden die `p2000-web` al leest
   (`msg`, `capcodes`, `received_at`, `type`, `frag`, `cycle`, `frame`, …). flex-decoder is een
   **extra, onafhankelijke ontvanger** naast `p2000coremp135` (`p2000/core/**`), met een eigen node-naam.
4. **Ontdubbelen bij de consument** op gesorteerde capcodes + tekst in een kort venster.
5. **Later klein**: `flex` kan `no_std` worden voor een microcontroller met een FSK-ontvanger.

## Afspraken

1. **Alleen ontvangen.** Geen code of commando's die een SDR of radio laten zenden (bijv.
   `hackrf_transfer -t`, `rpitx`), ook niet "om te testen".
2. **Geen echte meldingen in git.** Testdata is verzonnen. Opnames (`*.cu8`, `*.raw`, `*.wav`,
   `testdata/opnames/`) blijven lokaal (staat in `.gitignore`). P2000 is onversleuteld, maar gaat over
   mensen in nood: publiceer niets breder dan de bestaande pijplijn.
3. **Geen geheimen** (AMQP-wachtwoorden, Zenoh-gegevens) in de repo of in voorbeelden.
4. `flex` blijft zonder afhankelijkheden; nieuwe afhankelijkheden alleen in de binary, achter een
   feature (`zenoh`, `amqp`, `sdr`).
5. Geen destructieve acties op apparaten (flashen, `rtl_eeprom -w`): alleen het commando tonen.
6. Aannames over het FLEX-protocol blijven "te verifiëren" tot een opname ze bevestigt.

## Bouwen en testen

Vanuit de root van de p2000-repo (een gewone `cargo build` bouwt alleen de service, dus geef `-p` mee):

```bash
cargo test -p flex -p flex-decoder
cargo build --release -p flex-decoder        # target/release/flex-decoder
cargo run -q -p flex-decoder -- --node sdr-test --dedup 30 < crates/flex-decoder/testdata/voorbeeld-multimon.txt
```

## Gebruiken: multimon-ng → JSON

Met een RTL-SDR aan de machine (alleen ontvangen):

```bash
rtl_test -t                                   # dongle gevonden?
rtl_fm -f 169.65M -M fm -s 22050 -g 40 -p 0 - \
  | multimon-ng -a FLEX -t raw - \
  | cargo run -q -p flex-decoder -- --node sdr-test --dedup 30
```

- `-p` is de ppm-correctie van je dongle (bepaal met `rtl_test -p` of `kal`).
- Via het netwerk: `rtl_tcp -a 0.0.0.0 -f 169650000 -s 1024000` op de host; aan de andere kant een
  client die IQ leest (fase 2), of tijdelijk `rtl_fm` lokaal houden.

## Opnames maken

Doorlopend, als dienst: zie [OPNAMES.md](../../docs/flex-decoder/OPNAMES.md) (`scripts/deploy-sdr.sh`). Handmatig,
60 s, met IQ en referentie-uitvoer van hetzelfde signaal:

```bash
cargo build --release -p flex-dsp -p flex-decoder
mkdir -p opnames
rtl_sdr -f 169.625M -s 1024000 -g 40 -n $((1024000*60)) - \
  | target/release/flex-opname --fs 1024000 --verschuiving 25000 --map opnames/iq --audio - \
  | multimon-ng -q -a FLEX -t raw - | tee opnames/p2000-60s.multimon.txt
```

De eigen DSP (fase 2-3) moet op die IQ hetzelfde opleveren als multimon-ng op de audio ervan
(plan: een `cargo test --ignored`-test die alleen lokaal draait). `opnames/` staat in `.gitignore`.

## Cross-compileren

```bash
cargo zigbuild --release -p flex-decoder --target aarch64-unknown-linux-musl       # Pi 4/5, arm64
cargo zigbuild --release -p flex-decoder --target armv7-unknown-linux-musleabihf   # CoreMP135
cargo zigbuild --release -p flex-decoder --target riscv64gc-unknown-linux-gnu      # Milk-V Duo S
```

Zolang de binary geen libusb linkt (bron = stdin of `rtl_tcp`), is musl statisch het makkelijkst.
Met de feature `sdr` (later) liever via Nix (`pkgsCross`) of op het doelapparaat bouwen.

## Zenoh en AMQP

- Feature `zenoh` (**standaard aan**): `--zenoh tcp/<router>:7447` publiceert op `p2000/<node>/msg` en (live)
  `p2000/<node>/status`; testen met een lokale `zenohd` en `z_sub -k 'p2000/**'` of met `examples/p2000_sub` uit
  deze repo.
- Feature `amqp` (`lapin`, gepland): dezelfde JSON naar een exchange; gegevens via omgeving of bestand buiten git.
