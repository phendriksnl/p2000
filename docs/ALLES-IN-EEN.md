# Alles-in-één static binary (`p2000` voor CoreMP135 + RTL-SDR)

## Werkende eerste versie — 26 december 2026

`crates/p2000` is de lokale webserver. De centrale `p2000-web` met SurrealDB blijft afzonderlijk.
`crates/p2000-lokaal` deelt de USB-ontvangst en SQLite-opslag met de
[zelfstandige TUI](../crates/p2000-tui/README.md). De radio gebruikt `rtlsdr-nusb` en geeft CU8-blokken
rechtstreeks aan de Rust-bibliotheek `flex-decoder`. Geen externe radio- of databaseservice nodig.

```sh
# Eerst dist/web maken met de vereisten uit P2000-WEB.md (inclusief brotli).
scripts/build-web.sh --alleen-ui
scripts/build-lokaal.sh
cp deploy/p2000.toml.example p2000.toml
umask 077
dist/lokaal/x86_64-unknown-linux-musl/p2000 p2000.toml
```

Open `http://127.0.0.1:8080/` of `/app/`. Het voorbeeld bindt alleen lokaal. `rtl = false` maakt
archiefgebruik zonder radio mogelijk. `serieel` kan als alternatief of naast RTL aan. `lcd` activeert
ook touch; `ups` is een NUT-adres voor de LCD-regel. `masten` wijst optioneel naar een JSON-lijst.
Bij een kale `cargo build -p p2000` is alleen de API ingebouwd. De release gebruikt `--features embed-web`:
de server levert Brotli of pakt op verzoek uit voor browsers op HTTP.

- SQLite met WAL, FTS5-trigrammen, bewaartermijn, zoekfilters en tellingen. Gelijke tekst binnen drie
  minuten wordt samengevoegd. Gelijke volledige postcode binnen 15 minuten geeft een vermoedelijke bundel.
  Spoedprioriteit zegt niets met zekerheid over ernst of afloop.
- REST: `/api/meldingen`, `/api/melding/{id}`, `/api/bundel/{id}`, `/api/lopend`, `/api/stats`,
  `/api/nodes`, `/api/masten`; live via `/api/live` en `/api/sse`. Deelroutes verwijzen naar de app.
- `mcp = true` activeert `POST /mcp` voor lokale clients zonder browser-Origin: `zoek_meldingen`,
  `statistiek`, `lopende_incidenten`, `bundel_detail`, `ontvangers_status`. Geen vrije SQL.
- Afwijkingen van het ontwerp hieronder: de lokale opslagtrait heeft één implementatie. Lokale statistieken
  gebruiken SQL-groepering zonder uurcache. Deze editie heeft geen serververrijking met PDOK, externe feeds,
  push, RSS, Query Builder, APK, Zenoh of MQTT. De gedeelde frontend toont ook opties die alleen centraal
  werken. Kaarttegels en externe lagen kunnen een internetverbinding gebruiken.

### Images

De images gebruiken `deploy/p2000-image.toml`: RTL aan, zeven dagen bewaren, geen MCP, luisteren op alle
interfaces op poort 8080 **zonder authenticatie**. Alleen op een afgeschermd LAN. Geen portforwarding.

- `scripts/image-oci.sh` maakt met `umoci` twee OCI-archieven in `dist/lokaal/`, voor amd64 en ARMv7.
  Geef uid/gid 65534 schrijfrechten in een gekoppelde `/data`, toegang tot het gewenste USB-apparaat
  en publiceer poort 8080 alleen op loopback. Een eigen `/p2000.toml` kan als alleen-lezen bestand mee.
- `scripts/image-coremp135.sh <uitgepakt.img>` gebruikt de
  [M5Stack Buildroot-uitgave van 28 juni 2024](https://m5stack.oss-cn-shenzhen.aliyuncs.com/resource/linux/coremp135/M5_CoreMP135_buildroot_20240628.7z).
  Vereist `sfdisk`, `debugfs`, `resize2fs` en `e2fsck`. Het script controleert de SHA256 van de bekende
  invoer en wijzigt uitsluitend een kopie. Uitvoer: `dist/lokaal/coremp135.img` (512 MiB).
  Het vergroot partitie 5, schakelt de fabrieks-SSH-dienst uit en installeert `/opt/p2000`,
  `/etc/p2000.toml`, `mdev`-rechten voor de gangbare RTL-dongles en de BusyBox-startdienst `S99p2000`.
  Controleer voor gebruik de fabrieksinstellingen, klok, DHCP-adres, opslagruimte en USB-rechten.
  Geen gegarandeerde mDNS-naam. Dit oudere fabrieksimage is een proefopstelling; niet publiek aanbieden.

Controle: `cargo test -p p2000 -p p2000-lokaal -p p2000-tui --features embed-web` en
`python3 scripts/test-lokaal.py` (statische x86-64-release met virtuele seriële poort).
Hardware, USB-ontvangst, LCD, touch en daadwerkelijke SD-boot zijn nog niet op het bord getest.

## Oorspronkelijk ontwerp en streefwaarden

Ontwerpplan om van losse diensten (`p2000coremp135`, `p2000-sdr`, `zenohd`, `surrealdb`, `p2000-web`, losse
`dist/web/`-map) toe te groeien naar **één statische binary** (`armv7-unknown-linux-musleabihf` én `x86_64-musl`)
die in een minimaal SD-kaart- of containerimage past. Doel: een gebruiker met een CoreMP135 en RTL-SDR (of T-Echo)
kan alles zelf hosten met één configuratiebestand. **Alleen ontvangen.**

## 1. Architectuur

```text
RTL-SDR (of T-Echo via USB-serieel)
  └─► flex-dsp + flex-decoder (in-process)
        ├─► Opslag (SQLite + FTS5, één bestand; optioneel SurrealDB voor centrale server)
        ├─► Optioneel: LCD/touch (CoreMP135), NUT/UPS, MQTT (HA), Zenoh
        └─► Actix HTTP/WS/SSE/MCP
              └─► Ingebakken frontend (/, /app/, .wasm.br, .js.br, iconen, sw.js)
```

| Onderdeel | Nu (losse diensten) | Straks (1 static binary) |
|---|---|---|
| Radio / decoder | `T-Echo` + `p2000-sdr` (`multimon-ng`) | `flex-dsp` + `flex-decoder` in-process (T-Echo blijft optioneel) |
| Bus | losse `zenohd` | in-process `tokio::sync::broadcast` (Zenoh optioneel via feature) |
| Opslag | losse `surreal`-server | **SQLite (`bundled` + FTS5, WAL)** in één bestand; SurrealDB via feature |
| Frontend | losse map `/usr/local/share/p2000-web/` | ingebakken via `include_bytes!` (~+2,8 MB brotli) |
| AI / API | `/api/*`, `/api/live`, `/api/sse`, `/mcp` | ongewijzigd, standaard ingebouwd |
| Configuratie | CLI-flags + meerdere `.env`-bestanden | één `p2000.toml` (optioneel met env-overrides) |

## 2. Fasen

### Fase 1 — Ingebakken web-assets (`feature = "embed-web"`)
- `site.html` (`/`), `app/index.html` (`/app/`), `p2000-ui_bg.wasm.br`, `p2000-ui.js.br`, `manifest.json`, `sw.js`,
  `icon-*.png` en `android.html` inbouwen met `include_bytes!`.
- Bestaande `statisch_br`-route levert de `.br`-bytes direct met `Content-Encoding: br` en `Cache-Control`.
- Zonder `embed-web` blijft het huidige `P2000WEB_STATIC`-pad gewoon werken.

### Fase 2 — `Opslag`-trait + SQLite-backend (`feature = "sqlite"`)
- De publieke functies in `crates/p2000-web/src/db.rs` (`ingest`, `meldingen`, `melding`, `bundel`, `lopend`,
  `nodes`, `stats`, `opruimen`) achter een kleine trait zetten.
- Tweede implementatie op **SQLite** (`rusqlite` met `bundled` voor probleemloze musl-crosscompile op ARMv7):
  - `WAL`-modus + beperkte schrijffrequentie (vriendelijk voor SD-kaarten).
  - **FTS5 virtual table** op `tekst` (vervangt `melding_tekst_fts` uit SurrealDB; ondersteunt `EN`/`OF`/`NIET`).
  - Zelfde `StatsCache` per klokuur in Rust (zodat statistiek ook op een Cortex-A7 direct reageert).
- SurrealDB blijft beschikbaar achter de bestaande default feature voor grotere centrale servers.

### Fase 3 — In-process ontvangst (`flex-dsp` + `flex-decoder`)
- RTL-SDR-invoer via `rtl_sdr`-pipe of directe `librtlsdr`-binding (alleen ontvangen), gekoppeld aan `flex-dsp` en
  `flex-decoder` in een aparte thread.
- Bestaande seriële T-Echo-lezer (`src/decoder.rs`) als `--serieel`-alternatief of parallelle tweede ontvanger.
- LCD/touch (`--lcd`) en NUT/UPS (`--ups`) blijven optionele modules in dezelfde binary.

### Fase 4 — Eén config + SD-kaart- & containerimage
- Eén voorbeeldconfig `deploy/p2000.toml.example` (ontvanger, gain/ppm, regio, bewaardagen, optioneel `knmi_api_key`,
  optioneel `masten_pad`, optioneel MQTT/Zenoh).
- **Containerimage:** `FROM scratch` met alleen de statische binary + CA-certificaten (voor Open-Meteo/PDOK/ANWB/KNMI).
- **CoreMP135 SD-kaartimage:** minimaal Buildroot- of NixOS-image met kernel, USB/SDR udev-regel en de ene binary als
  systemd-dienst. Eerste keer opstarten: direct bereikbaar op `http://p2000.local/`.

## 3. Verwachte voetafdruk (CoreMP135, ARMv7, 512 MB RAM)

| Grootheid | Richtwaarde |
|---|---|
| Binary-grootte (stripped, incl. web `.br` + SQLite) | ~18–25 MB |
| RAM (idle + live decoder + 30 dagen DB) | ~40–70 MB |
| Opslag per 90 dagen meldingen (SQLite + FTS5) | ~150–300 MB |
| Opstarttijd | < 2 s |

## 4. Randvoorwaarden & keuzes

- **Privacy:** standaard alleen lokaal bereikbaar; publiek openstellen is een bewuste keuze van de beheerder.
- **Alleen ontvangen:** geen zendcode, geen destructieve acties op apparaten.
- **Geen verplichte externe sleutels:** weer, wind, luchtkwaliteit, OpenSeaMap, PDOK en verkeer werken zonder sleutel;
  `KNMI_API_KEY`, VAPID/FCM en `masten.json` blijven optioneel.
- **ML-demodulator (later):** zodra `flex-ml` in Rust klaar is, past het model (~257 KB `model.bin`) moeiteloos
  in dezelfde binary.
