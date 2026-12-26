# p2000-tui — lokale FLEX-ontvanger

Eén statisch Linux-programma voor een terminal of SSH-sessie. Een compatibele RTL-SDR aan USB is genoeg;
de computer verzorgt ontvangst, decodering en opslag. Ondersteuning van de verschillende tuners en de
verwerkingssnelheid op een CoreMP135 moeten nog op hardware worden getest. Alleen ontvangen.

![Tabel met verzonnen oefenmeldingen](../../docs/img/p2000-tui-tabel.png)

## Starten

```sh
cargo zigbuild --release -p p2000-tui --target x86_64-unknown-linux-musl
umask 077
target/x86_64-unknown-linux-musl/release/p2000-tui --database p2000.db --bewaar 30
```

Voor ARMv7 is het doel `armv7-unknown-linux-musleabihf`. `--ppm` corrigeert de frequentie,
`--gain` kiest een vaste versterking in dB. Standaard automatisch, 169,650 MHz, 1,024 MS/s met
25 kHz verschuiving. De gebruiker moet toegang tot de dongle hebben; laat deze vrij voor één proces.
Bij een verbroken verbinding probeert de TUI elke vijf seconden opnieuw.

Draait de [lokale webserver](../../docs/ALLES-IN-EEN.md) al, gebruik dan
`p2000-tui --lezen --database p2000.db`. Dit volgt de bestaande database, opent geen USB-apparaat en
stuurt geen berichten door. Houd het bestand en de bijbehorende `-wal` en `-shm` privé.
Zonder `--bewaar` verwijdert de zelfstandige TUI geen meldingen; een andere schrijver kan wel opruimen.

| Toets | Actie |
|---|---|
| ↑ / ↓ of k / j | Bladeren. Het getoonde archief blijft tijdens het bladeren op dezelfde positie bij nieuwe meldingen. |
| PgUp / PgDn | Een scherm terug of verder |
| Home of g | Terug naar de nieuwste melding, filter behouden |
| / | Zoeken in het hele archief, bijvoorbeeld `brand OF storm` of `brand EN NIET voertuig` |
| Enter | Zoekopdracht bevestigen of details openen/sluiten |
| Esc | Invoer annuleren, detail sluiten of filter wissen |
| u | UDP omschakelen als een doel is ingesteld |
| q of Ctrl+C | Afsluiten |

![Zoekresultaat](../../docs/img/p2000-tui-zoeken.png)
![Detail](../../docs/img/p2000-tui-detail.png)

## UDP voor eigen gereedschap

```sh
p2000-tui --udp 255.255.255.255:5000
```

UDP staat standaard uit. `--udp` zet het direct aan. Geef desgewenst `--bron <lokaal-IPv4-adres>` op.
Het programma accepteert de beperkte broadcast, lokale privéadressen (ook gerichte unicast) en loopback.
Kies voor één afnemer bij voorkeur diens privéadres. De TTL is 1. UDP is onversleuteld, zonder ontvangstbevestiging.
Op een gedeeld netwerk kunnen anderen de meldingen lezen. Gebruik uitsluitend een vertrouwd, afgeschermd netwerk.

Per nieuw gedecodeerd bericht één UTF-8-JSON-datagram, vóór samenvoegen, met de velden van `p2000_model::Message`
(`node`, `received_at`, `msg`, `capcodes`, `type`, `discipline`, `prio`, `cycle`, `frame`, …). Herhalingen zijn
mogelijk. De teller toont lokaal verzonden datagrammen en verzendfouten. Geen archiefherhaling of IQ.

## FLEX-modi

De kopregel bij USB-ontvangst telt de exacte A-woorden per verbinding. `1600/2` is de enige gedecodeerde
modus. `3200/2`, `1600/4` en `3200/4` zijn kandidaatcodes volgens de tabel in `flex`, nog te verifiëren.
Een onbekend of beschadigd A-woord telt als `afwijkend`, ook als de decoder het kan corrigeren.
De tellers meten synchronisaties, geen unieke incidenten. Volledige 4-FSK-decodering vraagt eerst
herhaalbare waarnemingen, controle van de vier niveaus en validatie van de framelaag.
