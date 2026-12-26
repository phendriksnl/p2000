# Opnames met een RTL-SDR: dienst `p2000-sdr`

Doorlopend opnemen naast de bestaande ontvangers, voor de eigen DSP, de framelaag en de
[ML-demodulator](ML-DEMODULATOR.md). Tegelijk draait multimon-ng op precies hetzelfde signaal als referentie.
Alleen ontvangen.

```text
rtl_sdr ─cu8 1,024 MS/s─┬─► flex-decoder --invoer cu8 ──────────────────► /srv/p2000-sdr/meldingen-eigen/<dag>.jsonl (+ Zenoh)
 (afgestemd 25 kHz      └─► flex-opname ─┬─ basisband-IQ 25,6 kS/s ─────► /srv/p2000-sdr/iq/iq-<UTC>.cs16 + .json
  onder 169,650 MHz)                     └─ FM-audio 22 050 Hz ─► multimon-ng -a FLEX ─► flex-decoder
                                                                        ─► /srv/p2000-sdr/meldingen/<dag>.jsonl
```

## Onderdelen

| Wat | Waar |
|---|---|
| DSP (mixen, decimeren, discriminator, audio, `framesync`) | `crates/flex-dsp` (zonder afhankelijkheden) |
| Opnametool | `flex-opname` (bin in `flex-dsp`) |
| Keten als script | `deploy/p2000-sdr-keten.sh` → `/usr/local/lib/p2000-sdr/keten.sh` |
| Dienst | `deploy/p2000-sdr.service` (gebruiker `p2000sdr`, groep `plugdev`, alleen `/srv/p2000-sdr` schrijfbaar; `KillMode=mixed`, `TimeoutStopSec=20` zodat IQ-bestanden netjes sluiten) |
| Instellingen | `/etc/default/p2000-sdr` (voorbeeld `deploy/p2000-sdr.default`): node, gain, ppm, max. GB, `SDR_EIGEN`, `SDR_ZENOH` |
| Mappen en opruimen | `deploy/p2000-sdr.tmpfiles`: `meldingen/` en `meldingen-eigen/` 90 dagen; `iq/` ruimt `flex-opname` zelf op (`SDR_MAX_GB`); `bewaard/` nooit |
| Uitrollen | `scripts/deploy-sdr.sh [host…]`, anders `P2000_SDR_HOSTS` uit `~/.config/p2000/deploy.env` |

```bash
cargo zigbuild --release -p flex-dsp -p flex-decoder --target x86_64-unknown-linux-musl
scripts/deploy-sdr.sh                      # pakketten, gebruiker, binaries, unit; /etc/default alleen als hij ontbreekt
journalctl -u p2000-sdr -f                 # elke minuut: niveau (dBFS), oversturing, achterstand op de klok
```

**Zonder dongle** wacht de keten (melding in de journal) en start hij vanzelf zodra er een RTL-SDR is. Zet
`SDR_DEVICE` op het serienummer (`rtl_test`) als er meer dan één aan de host kan hangen. Een bus-gevoede hub levert
vaak te weinig stroom (de dongle valt dan weg met `error -71`): gebruik een gevoede hub.

**Opslag:** ±8,8 GB per dag. Geef `/srv/p2000-sdr` een eigen dataset of partitie, zonder snapshots en zonder
replicatie of back-up (de opnames roteren toch), met een quota boven `SDR_MAX_GB`.

**Gain:** begin op 40 dB. Staat "oversturing" in de journal boven ±0,1 %, dan lager (op een tweede opstellingsplek
dichter bij een mast gaf gain 40 bijvoorbeeld 9,5 % oversturing; terugzetten naar 19,7 bracht het signaal op ±−17 dBFS
zonder oversturing). Is het niveau bij uitzending lager dan ±−30 dBFS, dan hoger (of de antenne verbeteren).

## Bestandsformaat

- `iq-YYYYMMDDTHHMMSSZ.cs16`: interleaved I/Q, int16 little-endian, 25 600 S/s, schaal 16 384 = volle u8-schaal
  van de dongle. Het P2000-kanaal ligt op 0 Hz. Eén bestand per uur (op de klok), ±369 MB.
- `iq-….json` ernaast. Velden:
  - `fs`, `fs_sdr`, `verschuiving_hz`;
  - `start_utc` / `start_unix`: tijd van de eerste sample, uit de samplestroom;
  - `start_klok_unix`: systeemklok bij het openen;
  - `samples`, `vermogen_dbfs`, `clip_fractie`, `verloren_schatting_s` (samples die de dongle liet vallen);
  - `meta`: `freq_hz`, `gain`, `ppm`, `node`.

  `open: true` = het bestand loopt nog of is afgebroken. Tussenstand elke minuut; `samples` = bestandsgrootte / 4.
- `meldingen/<dag>.jsonl`: de payload van flex-decoder (`received_at`, `msg`, `capcodes`, `cycle`, `frame`, …),
  één regel per melding.

Inlezen in Python:

```python
import numpy as np
x = np.fromfile("iq-….cs16", dtype="<i2").astype(np.float32).reshape(-1, 2)
z = (x[:, 0] + 1j * x[:, 1]) / 16384                                 # complexe basisband, 25 600 S/s
f = np.angle(z[1:] * np.conj(z[:-1])) * 25600 / (2 * np.pi)          # momentane frequentie (Hz)
bits = (f[fase::16] < 0)                                             # P2000: hogere frequentie = 0
```

## Privacy

De opnames en `meldingen/` bevatten echte P2000-meldingen (mensen in nood):

- de mappen zijn alleen leesbaar voor `p2000sdr` (0750, umask 0027);
- niets in git (`.gitignore` sluit `*.cs16`, `*.cu8`, `*.raw` en `opnames/` uit);
- niets publiceren;
- naar een gehuurde GPU alleen voorbereide datasets, en die daarna verwijderen (zie [ML-DEMODULATOR.md](ML-DEMODULATOR.md) §6).

Analyse van de opnames: alleen statistiek (niveau, syncs, foutpercentages), geen teksten overnemen.

## Zonder dienst (handmatig)

```bash
rtl_sdr -f 169625000 -s 1024000 -g 40 - \
  | flex-opname --fs 1024000 --verschuiving 25000 --map opnames/iq --audio - \
  | multimon-ng -q -a FLEX -t raw - | cargo run -q -p flex-decoder -- --node sdr-test

# Achteraf: een bestaande cu8-opname omzetten
flex-opname --fs 1024000 --verschuiving 25000 --map opnames/iq --audio opnames/p2000.raw < opname.cu8
multimon-ng -a FLEX -t raw opnames/p2000.raw
```
