# CLAUDE.md / AGENTS.md: p2000

Instructies voor AI-agents en mensen die hier werken. `AGENTS.md` is een symlink naar dit bestand.

## In één alinea

P2000-ontvanger en -webapp in Rust. De decoderservice `p2000coremp135` (root-crate) leest een LilyGO T-Echo
(FLEX-decoder) via USB-serieel op een M5Stack CoreMP135, publiceert op Zenoh (`p2000/<node>/…`) en MQTT
(Home Assistant-discovery), tekent het LCD/touchscreen en leest de UPS via NUT. De webapp `p2000-web` (actix)
slaat meldingen op in SurrealDB, verrijkt ze en serveert de egui-frontend `p2000-ui` (WASM/PWA én native
android-app). `crates/flex` + `crates/flex-dsp` + `crates/flex-decoder` vormen een eigen FLEX-decoder
(IQ → symboolklok → FLEX-framelaag → JSON/Zenoh; `multimon-ng` blijft beschikbaar als referentie).
Overzicht: `README.md`; details in `docs/`.

## Taal en stijl

- Docs, commentaar, logregels, UI-teksten en commitberichten in het **Nederlands**; identifiers mogen Engels zijn,
  volg wat er in het bestand staat.
- Edition 2021 voor root, `p2000-model`, `p2000-web`, `p2000-ui`; edition 2024 voor `flex`, `flex-dsp` en `flex-decoder`.
  Geen `rust-toolchain.toml`/flake: rustup-toolchain met de targets uit de scripts.
  Let op: de repo gebruikt niet de standaardopmaak van `rustfmt` (`cargo fmt` over de workspace herschrijft tientallen
  bestanden); volg de bestaande compacte stijl (regels tot 120 tekens).
- Gedeelde dependencies in `[workspace.dependencies]` van de root-`Cargo.toml`.

## Harde regels

1. **Deze repo is publiek.** Geen interne IP-adressen, hostnamen van privé-infrastructuur, containernummers,
   persoonsnamen, e-mailadressen, thuispaden of verwijzingen naar geheimenbestanden in code, docs, voorbeelden of
   commitberichten. Gebruik placeholders (`<coremp135>`, `<webserver>`) of RFC 5737-adressen (`192.0.2.0/24`).
2. **Geen geheimen in git**: geen DB-wachtwoorden, MQTT-gebruikers, VAPID-/FCM-sleutels, `google-services.json`
   (staat in `.gitignore`). Scripts lezen ze van buiten de repo; `deploy/*.example`/`*.default` zonder echte waarden.
3. **Geen echte meldingen in git.** Testdata is verzonnen; SDR-opnames (`*.cu8`, `*.raw`, `*.wav`,
   `testdata/opnames/`) blijven lokaal. P2000 gaat over mensen in nood: publiceer niets breder dan de bestaande pijplijn.
4. **Alleen ontvangen.** Geen code of commando's die een SDR/radio laten zenden; geen destructieve acties op
   apparaten (flashen, `rtl_eeprom -w`): alleen het commando tonen.
5. `crates/flex` en `crates/flex-dsp` blijven zonder afhankelijkheden (later `no_std`); extra's alleen in `flex-decoder`,
   achter een feature. Opnames (`*.cs16`, `*.cu8`) en ML-datasets bevatten echte meldingen: nooit in git of op een
   blijvende externe plek (zie `docs/flex-decoder/ML-DEMODULATOR.md` §6).
   Aannames over FLEX blijven "te verifiëren" tot een opname ze bevestigt.
6. `p2000-model` compileert ook naar WASM en wordt door andere repo's gebruikt (o.a. ledblok): houd de API stabiel
   en geen native-only afhankelijkheden toevoegen.
7. Payload op `p2000/<node>/msg` niet breken: `p2000-web`, ledblok en flex-decoder lezen dezelfde velden.
8. Niet uitrollen (`scripts/deploy*.sh`) zonder expliciete opdracht.

## Kaart

| Pad | Wat |
|---|---|
| `src/` | service `p2000coremp135`: `main.rs` (args, seriële thread, Zenoh), `decoder.rs` (parser + tests), `display.rs`/`fb.rs` (LCD, preview-test), `touch.rs`/`sysstatus.rs` (statuspagina), `ups.rs` (NUT), `homeassistant.rs` |
| `examples/p2000_sub.rs` | Zenoh-testclient om mee te kijken |
| `crates/p2000-model` | gedeelde typen: meldingen, regio's, grenzen, soort incident, zoeken (`zoek.rs`), Query Builder (`vraag.rs`) |
| `crates/p2000-web` | actix-server: `db.rs` (SurrealDB, `StatsCache`, trigram-FTS), verrijking (`capcodes`, `geo`, `helis`), `extern_data.rs` (`/api/verkeer`, `/api/waarschuwingen`), `push.rs` (RFC 8291), `fcm.rs`, `deel.rs`, `feed.rs`, `webhook.rs` |
| `crates/p2000-ui` | egui-frontend: `src/` (app, `stijl.rs`, `wind.rs`, `lagen.rs`, kaartlagen, `iconen.rs` + atlas, tabel, builder, replay), `build.rs` (`P2000_VERSIE`), `iconen/` (56 SVG-bronnen, `scripts/iconen.sh`), `web/` (`site.html` op `/`, `index.html` op `/app/`, `sw.js`, `android.html`), `android/` (Gradle + Kotlin, FCM) |
| `crates/flex`, `crates/flex-decoder` | eigen FLEX-decoder: protocol/BCH(1- en 2-bit)/framelaag (`flex::frame`)/multimon-parser/ontdubbelen + binary (`--invoer cs16\|cu8\|json`, feature `zenoh`); zie `crates/flex-decoder/README.md` |
| `crates/flex-dsp` | DSP zonder afhankelijkheden (RTL-SDR-IQ → basisband 25,6 kS/s + FM-audio, symboolklok `framesync`) en bin `flex-opname` (doorlopende opnames, dienst `p2000-sdr`) |
| `docs/` | `DECODER.md` (topics, MQTT, HA, UPS), `P2000-WEB.md` (webapp, API, valkuilen SurrealDB 3), `ALLES-IN-EEN.md` (ontwerp 1 static binary), `ZENDERANALYSE.md`, `flex-decoder/` (ONTWERP, BOUWPLAN, OPNAMES, ML-DEMODULATOR), `ANTENNE-GROUNDPLANE.md` |
| `scripts/` | `build.sh`, `build-web.sh`, `build-android.sh`, `iconen.sh`, `deploy.sh`, `deploy-p2000.sh`, `deploy-sdr.sh`, Python-scripts voor capcodes/posten/grenzen/regio's, `llm/` (regeltoetsing + gouden set + distillatieproef), `extern/` (`alarmeringen.py`, `dashpatch.py` voor archiefherstel) |
| `deploy/` | systemd-units, udev-regel, `zenohd.json5`, NUT, firewall, voorbeeldinstellingen, `p2000-sdr*` (RTL-SDR-opnameketen) |
| `nix/android-sdk.nix` | Android-SDK voor `scripts/build-android.sh` |
| `dist/` | build-uitvoer (`web/`, `android/`), staat in `.gitignore` |

## Bouwen, testen, uitrollen

`cargo build` zonder `-p` bouwt alleen de service (`default-members = ["."]`); geef voor de rest `-p` mee.

```sh
scripts/build.sh                                  # service, armv7-musl via cargo-zigbuild
cargo test                                        # parser-tests + LCD-preview naar target/preview.png
cargo test -p p2000-model -p p2000-web            # model + webapp (incl. RFC 8291)
cargo test -p flex -p flex-decoder -p flex-dsp    # FLEX-decoder + DSP
nix shell nixpkgs#wasm-bindgen-cli_0_2_129 -c scripts/build-web.sh --alleen-ui   # frontend -> dist/web
cargo zigbuild --release -p p2000-web --target x86_64-unknown-linux-musl         # webserver
```

- `wasm-bindgen-cli` moet exact de versie van het `wasm-bindgen`-crate in `Cargo.lock` hebben.
  Als `binaryen` (`wasm-opt`) en `brotli` op `PATH` staan, verkleint `build-web.sh` de wasm (`-Oz`) en maakt een `.br`.
- Android: zie de kop van `scripts/build-android.sh` (cargo-ndk, Gradle, JDK 17, SDK uit `nix/android-sdk.nix`,
  eigen `google-services.json`). APK (~14 MB, Android 7.0+) komt in `dist/android/` en wordt door `deploy-p2000.sh`
  aangeboden op `/android.html`.
- Uitrollen: `HOST=root@<coremp135> scripts/deploy.sh` (service + webapp op de CoreMP135) en
  `scripts/deploy-p2000.sh root@<webserver>` (webapp + frontend + APK), `scripts/deploy-sdr.sh` (RTL-SDR-opnameketen
  `p2000-sdr`, zie `docs/flex-decoder/OPNAMES.md`). Alleen op verzoek.
  Zonder argument/`HOST` lezen de scripts doelen, wachtwoordbestanden en de vriendennetwerk-interface uit het lokale,
  niet-getrackte `${XDG_CONFIG_HOME:-~/.config}/p2000/deploy.env` (voorbeeld: `deploy/deploy.env.example`). Echte
  waarden horen nooit in de repo; `deploy/zenohd.json5` en `deploy/friends-firewall.sh` bevatten `@VRIENDEN_IF@`.

## Controleren voor je klaar bent

```sh
cargo test
cargo test -p p2000-model -p p2000-web -p flex -p flex-decoder -p flex-dsp
cargo clippy --workspace --all-targets
```

- Frontend gewijzigd? Ook `cargo build -p p2000-ui --target wasm32-unknown-unknown`.
  Tests van de frontend: `cargo test -p p2000-ui --features eframe/x11 --lib` (zonder die feature bouwt winit niet op Linux).
- `git diff` nalopen op interne adressen, namen en geheimen voordat je commit (regel 1 en 2).
- Geen zware builds (zigbuild, Android, wasm) naast elkaar draaien.
