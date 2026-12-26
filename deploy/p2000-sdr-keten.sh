#!/usr/bin/env bash
# Ontvangstketen met een RTL-SDR (alleen ontvangen), als dienst p2000-sdr (deploy/p2000-sdr.service):
#
#   rtl_sdr ─cu8─► flex-opname ─┬─ basisband-IQ per uur ──► $SDR_MAP/iq/       (materiaal voor DSP en ML-demodulator)
#                               └─ FM-audio 22050 Hz ─► multimon-ng -a FLEX ─► flex-decoder ─► $SDR_MAP/meldingen/<dag>.jsonl
#
# Afstemmen gebeurt SDR_VERSCHUIVING Hz onder de P2000-frequentie, zodat de DC-piek van de dongle buiten het signaal valt.
# Instellingen: /etc/default/p2000-sdr (voorbeeld: deploy/p2000-sdr.default). Opnames bevatten echte meldingen: niet delen.
set -euo pipefail

: "${SDR_MAP:=/srv/p2000-sdr}"
: "${SDR_NODE:=sdr}"
: "${SDR_DEVICE:=0}"
: "${SDR_FREQ:=169650000}"
: "${SDR_VERSCHUIVING:=25000}"
: "${SDR_FS:=1024000}"
: "${SDR_GAIN:=40}"
: "${SDR_PPM:=0}"
: "${SDR_MAX_GB:=50}"
: "${SDR_IQ:=ja}"

afstem=$((SDR_FREQ - SDR_VERSCHUIVING))
mkdir -p "$SDR_MAP/iq" "$SDR_MAP/meldingen"
iq_opties=()
[ "$SDR_IQ" = ja ] && iq_opties=(--map "$SDR_MAP/iq" --max-gb "$SDR_MAX_GB")

echo "p2000-sdr: node $SDR_NODE, afstemmen op $afstem Hz (signaal +$SDR_VERSCHUIVING), $SDR_FS S/s, gain $SDR_GAIN, ppm $SDR_PPM, IQ $SDR_IQ" >&2

rtl_sdr -d "$SDR_DEVICE" -f "$afstem" -s "$SDR_FS" -g "$SDR_GAIN" -p "$SDR_PPM" - \
  | flex-opname --fs "$SDR_FS" --verschuiving "$SDR_VERSCHUIVING" "${iq_opties[@]}" --audio - \
      --meta "freq_hz=$SDR_FREQ" --meta "gain=$SDR_GAIN" --meta "ppm=$SDR_PPM" --meta "node=$SDR_NODE" \
  | multimon-ng -q -a FLEX -t raw - \
  | flex-decoder --node "$SDR_NODE" \
  | while IFS= read -r regel; do
      printf '%s\n' "$regel" >> "$SDR_MAP/meldingen/$(date -u +%F).jsonl"
    done
