# Decoderservice `p2000coremp135`: topics, koppelingen en beheer

Operationele details van de service op de CoreMP135. Overzicht en bouwen: [README](../README.md).
De webapp staat apart beschreven in [P2000-WEB.md](P2000-WEB.md).

In de voorbeelden is `<coremp135>` het adres van je CoreMP135 (LAN of VPN).

## LCD en touchscreen

| Normaal | UPS op accu | Statuspagina |
|---|---|---|
| ![LCD](lcd_screenshot.png) | ![LCD UPS op accu](lcd_ups_op_accu.png) | ![Statuspagina](lcd_status.png) |

Het LCD (320×240, `/dev/fb1`) toont het laatste bericht groot (kleur naar prioriteit), daaronder de historie, een
**UPS-regel** (groen = netstroom met accu %, looptijd, vermogen en spanning; **rood** = op accu / accu bijna leeg met
resterende looptijd; grijs = geen gegevens, na 90 s zonder update) en de decoderstatus.

**Statuspagina (touchscreen):** tik ergens op het scherm voor een overzicht van de IP-adressen (LAN en de
ZeroTier-netwerken met naam en status), de diensten (zenohd, p2000, p2000-web, NUT, ZeroTier, Bluetooth, firewall) en
de bereikbaarheid (Zenoh/MQTT/upsd/web lokaal, Home Assistant, SLZB (Zigbee/Thread-coördinator), router, internet, DNS,
HA-Mosquitto-bridge, decoder-USB); groen = ok, rood = probleem, de voetregel telt de problemen. Nog een tik, of
2 minuten niets doen, en je bent terug bij P2000. De status wordt alleen verzameld (elke 5 s) zolang de pagina open
is. Code: `src/touch.rs` (`EP0110M09`, `/dev/input/event0`), `src/sysstatus.rs`, `display::render_status`.
Voorbeeld: `cargo test preview` → `target/preview_status.png`.

## Zenoh-topics

`<prefix>` = `p2000`, `<node>` = hostname (hier `core`).

| Key expression | Inhoud |
|---|---|
| `p2000/<node>/msg` | verrijkt bericht (JSON): decodervelden + `node`, `received_at`, `discipline`, `prio` |
| `p2000/<node>/capcode/<capcode>` | zelfde bericht, per capcode (7 cijfers), bijv. `p2000/*/capcode/0620999` |
| `p2000/<node>/raw` | JSON-regel exact zoals van de decoder |
| `p2000/<node>/debug` | `#`-regels als tekst |
| `p2000/<node>/status` | decoderstatus (alive), laatste sync, seriële verbinding, peers (bij elke alive, ~30 s) |
| `p2000/<node>/history` | **queryable**: laatste 100 berichten als JSON-array |
| `p2000/<node>` | liveliness-token zolang de service draait |

`discipline` (ambulance/brandweer/politie/knrm/onbekend) en `prio` (high/medium/low/unknown) zijn een
**heuristiek** op de berichttekst (A1/A2/B, P 1/P 2/P 3, AMBU, ...); zie `src/decoder.rs`.

### Meekijken vanaf een andere machine
```bash
cargo run --example p2000_sub -- 'p2000/**' tcp/<coremp135>:7447
cargo run --example p2000_sub -- 'p2000/*/msg'                     # LAN, via multicast-scouting
cargo run --example p2000_sub -- history tcp/<coremp135>:7447
```

Voor andere Zenoh-programma's:
```json5
{ mode: "peer", connect: { endpoints: ["tcp/<coremp135>:7447"] } }
```

Een tweede P2000-node: zet `P2000_CONNECT=tcp/<coremp135>:7447` in `/etc/default/p2000coremp135`.

## MQTT (Home Assistant, Node-RED)

`zenohd` op de CoreMP135 draait de MQTT-plugin (`zenoh-plugin-mqtt`) en gedraagt zich als **MQTT-broker op
poort 1883**, **met login**. De gebruikers `homeassistant` en `nodered` staan met hun wachtwoord in
`/etc/zenohd/mqtt-users` op het apparaat (0600, niet in git; `scripts/deploy.sh` maakt het bestand aan als het
ontbreekt; voorbeeld: [`deploy/mqtt-users.example`](../deploy/mqtt-users.example)):

```bash
ssh root@<coremp135> cat /etc/zenohd/mqtt-users     # gebruiker:wachtwoord
```

De plugin kent geen rechten per gebruiker: met een login kun je lezen én publiceren. MQTT-topics zijn gelijk aan de
Zenoh-keys, dus `p2000/core/msg`, `p2000/core/capcode/0620999` enzovoort; abonneer op `p2000/#` voor alles.

- Broker: `<coremp135>:1883`, MQTT 3.1.1/5
- Payloads: JSON zoals hierboven (`debug` is platte tekst)
- **Geen retained messages:** na een herstart van HA/Node-RED is een sensor leeg tot het volgende bericht.
  Zenoh-clients kunnen de laatste 100 berichten wel ophalen via `p2000/core/history`.
- Wat MQTT-clients publiceren, gaat ook de Zenoh-mesh in. Een geldig bericht op `p2000/<andere-node>/msg`
  verschijnt dus op het LCD. Topics beperken kan met `allow` in [`deploy/zenohd.json5`](../deploy/zenohd.json5).

```bash
mosquitto_sub -h <coremp135> -u nodered -P '<wachtwoord>' -t 'p2000/#' -v
```

### Home Assistant
Instellingen → Integraties → **MQTT** → broker `<coremp135>`, poort `1883`, gebruiker `homeassistant` (discovery aan,
prefix `homeassistant`, standaard). Het apparaat **P2000 core** verschijnt dan vanzelf via MQTT-discovery:

| Entiteit | Type | Inhoud |
|---|---|---|
| `sensor.p2000_core_laatste_melding` | sensor | tekst (max. 255 tekens); attributen: volledige `msg`, capcodes, prio, discipline, rssi, ts ... |
| `event.p2000_core_melding` | event | gaat af bij elke melding; `event_type` = `high`/`medium`/`low`/`unknown`, attributen msg, capcodes, discipline, rssi |
| `sensor.p2000_core_berichten` | sensor | teller ontvangen berichten (sinds start service) |
| `binary_sensor.p2000_core_decoder_verbonden` | diagnostiek | USB-verbinding met de T-Echo |
| `sensor.p2000_core_decoder_accu` | diagnostiek | accuspanning T-Echo (V) |
| `sensor.p2000_core_rssi` | diagnostiek | RSSI laatste FLEX-sync (dBm) |
| `sensor.p2000_core_ontvangen_pages` | diagnostiek | pages volgens de decoder |
| `sensor.p2000_core_zenoh_peers` | diagnostiek | aantal Zenoh-peers |

Zo werkt de discovery zonder MQTT-retain: de service publiceert de configs zodra Home Assistant zijn
birth-bericht (`homeassistant/status` = `online`) stuurt, en daarnaast elke 5 minuten. Status-entiteiten hebben
`expire_after: 120` en worden dus *unavailable* als de service stopt; de status wordt elke 30 s gepubliceerd.
De laatste melding wordt bij een HA-herstart bewust niet opnieuw gestuurd, zodat automatiseringen niet
dubbel afgaan; de sensor vult zich bij het volgende bericht. Uitzetten kan met `P2000_HA_DISCOVERY=false`.

Automatiseringen:
```yaml
automation:
  - alias: "P2000: spoedmelding"
    trigger:
      - platform: state
        entity_id: event.p2000_core_melding
    condition:
      - "{{ trigger.to_state.attributes.event_type == 'high' }}"
      - "{{ 'Spijkenisse' in trigger.to_state.attributes.msg }}"
    action:
      - service: notify.notify
        data:
          title: "P2000 {{ trigger.to_state.attributes.discipline }}"
          message: "{{ trigger.to_state.attributes.msg }}"

  - alias: "P2000: melding voor mijn capcode"
    trigger:
      - platform: mqtt
        topic: "p2000/+/capcode/0620999"      # eigen capcode, 7 cijfers
    action:
      - service: notify.notify
        data:
          message: "{{ trigger.payload_json.msg }}"
```

### Node-RED
**mqtt in**-node, server `<coremp135>:1883` met gebruiker `nodered`, topic `p2000/+/msg` (of `p2000/#`), output
*"a parsed JSON object"*. Daarna geeft `msg.payload.msg`, `msg.payload.capcodes`, `msg.payload.prio` enz.
Voorbeeld van een **switch**-node: `msg.payload.prio == "high"` → alleen A1/P1.

## UPS (APC Back-UPS BE850G2)

NUT (`usbhid-ups` + `upsd`, alleen op localhost; config in [`deploy/nut/`](../deploy/nut/)) leest de UPS uit; de
service pollt elke 5 s en publiceert via Zenoh en MQTT:

| Key / topic | Wanneer | Inhoud |
|---|---|---|
| `ups/core/status` | bij wijziging, minimaal elke 30 s | JSON, zie hieronder |
| `ups/core/event` | bij een overgang | `{"event": "...", "status", "state", "battery_charge", "runtime_s", "ts"}` |

`ups/core/status`:
```json
{"node":"core","ups":"apc","state":"online","status":"OL","online":true,"on_battery":false,
 "low_battery":false,"replace_battery":false,"overload":false,"charging":false,
 "battery_charge":100,"runtime_s":4347,"load_pct":6,"power_w":31,"input_voltage":228,
 "battery_voltage":13.7,"model":"Back-UPS BE850G2","serial":"...",
 "test_result":"Done and passed","updated_at":"...","vars":{"battery.charge":100, "...": "alle NUT-variabelen"}}
```
`state` is `online`, `on_battery`, `low_battery` of `comm_lost`. `power_w` is een schatting
(belasting × 520 W nominaal).

Mogelijke waarden van `event`:

| event | betekenis |
|---|---|
| `on_battery` | netstroom weg, UPS draait op accu |
| `online` | netstroom terug |
| `low_battery` | accu bijna leeg (NUT-vlag `LB`, standaard < 10% of < 120 s) |
| `battery_ok` | `LB`-vlag weer weg |
| `replace_battery` | UPS meldt dat de accu vervangen moet worden |
| `overload` / `overload_cleared` | overbelasting |
| `comm_lost` / `comm_ok` | UPS of `upsd` niet uit te lezen (3x mislukt) / weer wel |

Er is bewust **geen** `upsmon`: de CoreMP135 schakelt zichzelf niet uit bij een lege accu. Acties hang je
zelf aan de events.

### Node-RED-voorbeeld
`mqtt in` (`ups/core/event`, parsed JSON) → **switch** op `msg.payload.event`:
- `on_battery` → melding sturen, en via een **trigger**-node na bijv. 10 min (tenzij er eerder `online`
  binnenkomt) apparaten netjes uitschakelen;
- `low_battery` → direct uitschakelen;
- `online` → trigger resetten, melding "stroom terug".

Voor drempels (bijv. `msg.payload.runtime_s < 600`) gebruik je `ups/core/status`.

### Home Assistant
Via discovery verschijnt het apparaat **UPS core** (American Power Conversion, Back-UPS BE850G2, met serienummer
en firmware) met deze entiteiten: *Toestand* (enum; alle NUT-variabelen als attributen), *Netstroom*,
*Accu bijna leeg*, *Accu vervangen*, *Accu* (%), *Resterende looptijd*, *Belasting*, *Vermogen*,
*Ingangsspanning*, *Accuspanning*, *Zelftest*, en de event-entiteit *Gebeurtenis*
(`event.ups_core_gebeurtenis`, `event_type` = zie tabel). Statuswaarden verlopen na 90 s zonder update.

## ZeroTier en het vriendennetwerk

De CoreMP135 zit in een privé ZeroTier-netwerk; `zenohd` luistert daar ook op poort 7447 (Zenoh) en 1883 (MQTT).
Multicast-scouting van Zenoh gaat niet betrouwbaar over ZeroTier, dus andere apparaten verbinden er actief mee
(`tcp/<zerotier-adres>:7447`).

Om vrienden toegang te geven zonder dat ze in de eigen netwerken komen, zit de CoreMP135 daarnaast in een **apart,
openbaar** ZeroTier-netwerk:

| | Vriendennetwerk | LAN / privé-VPN |
|---|---|---|
| Zenoh lezen (abonneren, `history`) | ✅ | ✅ |
| Zenoh publiceren, queryables, liveliness | ❌ (ACL in `zenohd`) | ✅ |
| Zenoh admin-space `@/**` | ❌ | ✅ |
| MQTT 1883 | alleen met login | alleen met login |
| SSH, nginx, al het andere | ❌ (firewall) | ✅ |
| Doorgifte naar LAN/VPN | ❌ (geen IP-forwarding + firewall) | n.v.t. |

- **Firewall:** `p2000-friends-firewall.service` → [`deploy/friends-firewall.sh`](../deploy/friends-firewall.sh).
  Dit zijn alleen eigen `iptables-legacy`-chains op de ZeroTier-interface van het vriendennetwerk; de M5Stack-kernel
  heeft geen nftables voor IPv4/IPv6. Hij start vóór ZeroTier, dus er is geen open moment bij het opstarten.
- **ACL:** `access_control` in [`deploy/zenohd.json5`](../deploy/zenohd.json5), subject = dezelfde interface.
- De p2000-service draait als Zenoh-**client** van de lokale router (`P2000_ZENOH_MODE=client`). Als peer zou hij
  via gossip zelf verbindingen met vrienden-peers opzetten, buiten de ACL van de router om.

Voor vrienden (alleen lezen):
```json5
{ mode: "client", connect: { endpoints: ["tcp/<adres-in-vriendennetwerk>:7447"] } }
```

## Op het apparaat

| Pad | Wat |
|---|---|
| `/usr/local/bin/p2000coremp135` | binary |
| `/etc/systemd/system/p2000coremp135.service` | service (enabled, `Restart=always`, `MemoryMax=96M`) |
| `/etc/default/p2000coremp135` | configuratie (env-variabelen, zie [`deploy/p2000coremp135.default`](../deploy/p2000coremp135.default)) |
| `/etc/zenohd/zenohd.json5` | config Zenoh-router + MQTT-plugin (bron: [`deploy/zenohd.json5`](../deploy/zenohd.json5)) |
| `zenohd.service` | Zenoh-router (pakket `zenohd` + `zenoh-plugin-mqtt` 1.10.1, enabled) |
| `/etc/nut/{nut,ups,upsd}.conf` | NUT-config UPS (bron: `deploy/nut/`); `nut-monitor` staat uit |
| `/etc/zenohd/mqtt-users` | MQTT-gebruikers (0600, alleen op het apparaat) |
| `p2000-friends-firewall.service`, `/etc/p2000coremp135/friends-firewall.sh` | firewall vriendennetwerk |
| `/etc/udev/rules.d/99-p2000-techo.rules` | `/dev/p2000`-symlink + ModemManager-uitsluiting |
| `/root/p2000coremp135` | kopie van dit project |

```bash
journalctl -u p2000coremp135 -f
journalctl -u zenohd -f
upsc apc                     # UPS rechtstreeks uitlezen
systemctl restart p2000coremp135
```

Configuratie (env of CLI-flags, `p2000coremp135 --help`):
`P2000_SERIAL`, `P2000_BAUD`, `P2000_NODE`, `P2000_PREFIX`, `P2000_FB` (`none` = zonder LCD/touch, bijv. als een
andere dienst het scherm van de CoreMP135 gebruikt — zo gebruikt sinds het herstel van 2026-12-25),
`P2000_SHOW_REMOTE`, `P2000_HISTORY`, `P2000_HA_DISCOVERY`, `P2000_HA_PREFIX`, `P2000_UPS`, `P2000_UPS_PREFIX`,
`P2000_LISTEN`, `P2000_CONNECT`, `P2000_ZENOH_MODE`, `P2000_ZENOH_CONFIG`, `RUST_LOG`, `TZ`.
Statuspagina (LCD): `P2000_STATUS_CHECKS` (extra TCP-checks, `label=ip:poort,…`) en `P2000_HA_ADDR` (IPv4 van
Home Assistant voor de indicator "HA-bridge MQTT"; zonder telt elke externe verbinding op 1883).

Gemeten verbruik: ongeveer 10 MB RSS en minder dan 1% CPU.
