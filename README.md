# p2000

P2000-ontvanger en -webapp in Rust. Een LilyGO **P2000 T-Echo** (FLEX-decoder) hangt via USB aan een
**M5Stack CoreMP135**; de service `p2000coremp135` leest de meldingen, publiceert ze via **Zenoh** en MQTT, toont ze
op het LCD van de CoreMP135 en geeft ze door aan Home Assistant. De webapp **p2000-web** slaat alles op in SurrealDB,
verrijkt de meldingen (eenheden, locatie, soort incident, weer, helikopters) en serveert een egui/WASM-frontend.
Live: **[p2000.barfu.nl](https://p2000.barfu.nl)** (publiek, zonder login).

Persoonlijk project, afgestemd op de eigen hardware; geen product en geen ondersteuning.

**Zelf ontvangen:** [statische webserver en CoreMP135-image](docs/ALLES-IN-EEN.md) of de
[zelfstandige terminalontvanger met tabel, zoeken en optionele UDP-broadcast](crates/p2000-tui/README.md).
Beide lezen een RTL-SDR via USB en delen hetzelfde lokale SQLite-formaat.

![P2000-webapp: lijst met live meldingen, filters en kaart van Nederland](docs/img/p2000-web.jpg)

## Functies

**Decoderservice (`p2000coremp135`, op de CoreMP135)**
- leest de T-Echo via USB-serieel (`/dev/p2000`): JSON-berichten en `#`-debugregels, herverbindt automatisch;
- publiceert berichten, status en historie op Zenoh (`p2000/<node>/…`), ook per capcode;
- MQTT voor Home Assistant en Node-RED via de MQTT-plugin van `zenohd`, met HA-discovery;
- 320×240 **LCD** met het laatste bericht, historie, UPS-regel en decoderstatus; **touchscreen**-statuspagina met
  netwerk, diensten en bereikbaarheid;
- status van een **APC Back-UPS** (via NUT) op `ups/core/**`, met events voor op accu / stroom terug;
- ongeveer 10 MB RAM en < 1% CPU.

| Normaal | UPS op accu | Statuspagina |
|---|---|---|
| ![LCD met P2000-meldingen](docs/lcd_screenshot.png) | ![LCD met UPS op accu](docs/lcd_ups_op_accu.png) | ![Statuspagina op het touchscreen](docs/lcd_status.png) |

**Webapp (`p2000-web` + `p2000-ui`)**
- live-lijst met filters op discipline, prio, veiligheidsregio, soort incident en tekst (EN/OF/NIET);
- kaart (PDOK) met iconen per soort incident, clusters per discipline, regio's/provincies, posten, helikopters (ADS-B), replay van een dag, warmtekaart;
- tabbladen of vrije vensters (`#vensters,tabel,kaart`), tabel als live query, Query Builder en vrije SurrealQL
  (alleen lezen), statistiek (per klokuur gecachet);
- REST-API, WebSocket, SSE en RSS; deelbare links met OpenGraph-voorvertoning en kaartje;
- PWA met Web Push (puur Rust, RFC 8291), plus een native Android-app (Android 7.0+, download op `/android.html`) uit dezelfde egui-code.

![Vensterweergave met tabel en kaart](docs/img/p2000-vensters.jpg)

## Architectuur

```mermaid
flowchart LR
  techo["LilyGO T-Echo<br/>(FLEX-decoder)"] -- USB-serieel --> svc
  ups["APC Back-UPS"] -- USB --> nut["NUT upsd"] --> svc
  subgraph core["M5Stack CoreMP135"]
    svc["p2000coremp135"] --> lcd["LCD + touchscreen"]
    svc -- Zenoh --> zenohd["zenohd<br/>router + MQTT-plugin"]
  end
  zenohd -- "MQTT :1883" --> ha["Home Assistant / Node-RED"]
  zenohd -- "Zenoh :7447" --> peers["andere nodes / Zenoh-clients"]
  zenohd -- "p2000/*/msg" --> web
  subgraph server["Webserver (container)"]
    web["p2000-web (actix)"] <--> db[("SurrealDB")]
  end
  ext["PDOK · Open-Meteo · adsb.lol"] --> web
  web -- "HTTP / WebSocket" --> ui["p2000-ui (egui/WASM, PWA)<br/>Android-app"]
  web -- "Web Push" --> phone["telefoons"]
  web -. "p2000/verrijkt" .-> zenohd
```

## Projectstructuur

| Pad | Inhoud |
|---|---|
| `src/` | decoderservice `p2000coremp135`: `main.rs` (args, seriële thread, Zenoh), `decoder.rs` (parser, classificatie, tests), `display.rs` (LCD-indeling, preview-test), `fb.rs` (RGB565-framebuffer), `touch.rs` + `sysstatus.rs` (statuspagina), `ups.rs` (NUT-client), `homeassistant.rs` (MQTT-discovery) |
| `examples/p2000_sub.rs` | Zenoh-testclient om mee te kijken |
| `crates/p2000-model` | gedeelde typen en logica (meldingen, regio's, grenzen, soort incident, zoeken, Query Builder); compileert ook naar WASM en wordt gebruikt door [ledblok](https://github.com/phendriksnl/ledblok) en [ditisnl](https://github.com/phendriksnl/ditisnl) |
| `crates/p2000-web` | actix-server: opslag in SurrealDB, verrijking, API, WebSocket, push, deelpagina's |
| `crates/p2000-ui` | egui-frontend (WASM/PWA in `web/`, Android-app in `android/`) |
| `crates/flex`, `crates/flex-dsp`, `crates/flex-decoder` | eigen FLEX-decoder (RTL-SDR-IQ → symboolklok → FLEX-framelaag → JSON op `p2000/<node>/msg` via Zenoh), plus `flex-opname` en `multimon-ng`-referentie, zie [crates/flex-decoder](crates/flex-decoder/README.md) |
| `scripts/` | bouwen, uitrollen, iconen, gegevens verversen (capcodes, posten, grenzen, regio's), regeltoetsing (`llm/`) en archiefherstel (`extern/`) |
| `deploy/` | systemd-units, udev-regel, `zenohd.json5`, NUT-config, firewall vriendennetwerk, voorbeeldinstellingen |
| `nix/android-sdk.nix` | Android-SDK voor `scripts/build-android.sh` |
| `docs/` | documentatie en LCD-voorbeelden |

## Bouwen, testen en uitrollen

De service wordt gecross-compileerd: statisch musl voor armv7 (Cortex-A7), met `cargo-zigbuild`.
`cargo build` zonder `-p` bouwt alleen de service (`default-members`).

```bash
scripts/build.sh                       # -> target/armv7-unknown-linux-musleabihf/release/p2000coremp135
cargo test                             # parser-tests + LCD-preview naar target/preview.png
cargo test preview                     # ook target/preview_status.png (statuspagina)
HOST=root@<coremp135> scripts/deploy.sh   # bouwt service + webapp, installeert binaries/udev/services/zenohd/NUT, herstart
```

`scripts/deploy.sh` synchroniseert het project naar `/root/p2000coremp135`, installeert de binaries, udev-regel,
systemd-units, `zenohd`-config, NUT en de firewall, en maakt ontbrekende MQTT-gebruikers aan. Wachtwoorden komen
nooit uit de repo.

Toolchain: rustup met target `armv7-unknown-linux-musleabihf`, `cargo-zigbuild` en zig als schrijfbare kopie in
`~/.local/zig` (cargo-zigbuild moet in de zig-libmap kunnen schrijven; zie `scripts/build.sh`).

**Webapp**
```bash
nix shell nixpkgs#wasm-bindgen-cli_0_2_129 -c scripts/build-web.sh --alleen-ui     # frontend -> dist/web (PWA)
cargo zigbuild --release -p p2000-web --target x86_64-unknown-linux-musl            # server (x86_64-musl)
cargo test -p p2000-model -p p2000-web                                             # unit-tests (incl. RFC 8291)
scripts/deploy-p2000.sh root@<webserver>                                            # binary + frontend uitrollen
```
`scripts/build-web.sh` zonder `--alleen-ui` bouwt ook `p2000-web` voor de CoreMP135 (armv7).

**Android-app**: `scripts/build-android.sh` (cargo-ndk + Gradle, vereist de SDK uit `nix/android-sdk.nix` en een
eigen `google-services.json`; zie de kop van het script). `scripts/deploy-p2000.sh` biedt een gebouwde APK aan op
`https://p2000.barfu.nl/android.html` (Android 7.0+, niet in de SW-cache).

## Documentatie

- [docs/DECODER.md](docs/DECODER.md): Zenoh-topics, MQTT, Home Assistant, Node-RED, UPS, ZeroTier/vriendennetwerk,
  paden en instellingen op het apparaat
- [docs/P2000-WEB.md](docs/P2000-WEB.md): de webapp: opbouw, verrijking, API, zoeken, Query Builder, push, valkuilen
- [docs/flex-decoder/](docs/flex-decoder/ONTWERP.md): ontwerp en bouwplan van de eigen FLEX-decoder
- [docs/ANTENNE-GROUNDPLANE.md](docs/ANTENNE-GROUNDPLANE.md): groundplane-antenne voor 169,650 MHz bouwen en stap voor stap afregelen met een NanoVNA-H4 (DipStick)
- Gerelateerd: [ledblok](https://github.com/phendriksnl/ledblok) (pixeldisplay in het rack, toont ook P2000) en
  [meshbrug](https://github.com/phendriksnl/meshbrug) (Meshtastic ↔ MQTT op dezelfde CoreMP135)

## Licentie

MIT, zie [LICENSE](LICENSE). Brongegevens: PDOK/CBS, capcode.nl, Open-Meteo en adsb.lol (ODbL) volgens hun eigen
voorwaarden.
