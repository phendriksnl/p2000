#!/usr/bin/env bash
# Ontvangstketen met een RTL-SDR (alleen ontvangen), als dienst p2000-sdr (deploy/p2000-sdr.service):
#
#   rtl_sdr ─cu8─┬─► flex-decoder --invoer cu8 (eigen decoder) ─────────────────────► $SDR_MAP/meldingen-eigen/<dag>.jsonl
#                │                                    └─ (SDR_ZENOH) ─► Zenoh p2000/<node>/msg + status ─► p2000-web
#                └─► flex-opname ─┬─ basisband-IQ per uur ──► $SDR_MAP/iq/        (materiaal voor DSP en ML-demodulator)
#                                 └─ FM-audio 22050 Hz ─► multimon-ng -a FLEX ─► flex-decoder ─► $SDR_MAP/meldingen/<dag>.jsonl
#
# Afstemmen gebeurt SDR_VERSCHUIVING Hz onder de P2000-frequentie, zodat de DC-piek van de dongle buiten het signaal valt.
# Instellingen: /etc/default/p2000-sdr (voorbeeld: deploy/p2000-sdr.default). Opnames bevatten echte meldingen: niet delen.
# Stoppen (SIGTERM, KillMode=mixed): alleen rtl_sdr stopt; de rest loopt leeg, zodat het IQ-bestand netjes dicht gaat.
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
: "${SDR_EIGEN:=ja}"
: "${SDR_ZENOH:=}"

afstem=$((SDR_FREQ - SDR_VERSCHUIVING))
mkdir -p "$SDR_MAP/iq" "$SDR_MAP/meldingen" "$SDR_MAP/meldingen-eigen"
iq_opties=()
[ "$SDR_IQ" = ja ] && iq_opties=(--map "$SDR_MAP/iq" --max-gb "$SDR_MAX_GB")

# Wachten tot er een RTL-SDR is (bij SDR_DEVICE als serienummer: precies die), in plaats van elke 10 s te crashen.
dongle_aanwezig() {
  local d
  for d in /sys/bus/usb/devices/*; do
    [ "$(cat "$d/idVendor" 2>/dev/null)" = 0bda ] || continue
    case "$(cat "$d/idProduct" 2>/dev/null)" in 2832|2838) ;; *) continue ;; esac
    # Korte waarde = index; langere = serienummer
    [ "${#SDR_DEVICE}" -le 2 ] && return 0
    [ "$(cat "$d/serial" 2>/dev/null)" = "$SDR_DEVICE" ] && return 0
  done
  return 1
}
if ! dongle_aanwezig; then
  echo "p2000-sdr: geen RTL-SDR ($SDR_DEVICE) gevonden; wacht tot hij er is" >&2
  until dongle_aanwezig; do sleep 30; done
  sleep 2
fi

# JSON-regels per dag (UTC) in $SDR_MAP/<map>/
schrijf() {
  local map="$SDR_MAP/$1" regel
  while IFS= read -r regel; do
    printf '%s\n' "$regel" >> "$map/$(date -u +%F).jsonl"
  done
}
eigen() {
  if [ "$SDR_EIGEN" = ja ]; then
    local z=()
    [ -n "$SDR_ZENOH" ] && z=(--zenoh "$SDR_ZENOH")
    flex-decoder --invoer cu8 --fs "$SDR_FS" --verschuiving "$SDR_VERSCHUIVING" --node "$SDR_NODE" "${z[@]}" | schrijf meldingen-eigen
  else
    cat > /dev/null
  fi
}

echo "p2000-sdr: node $SDR_NODE, afstemmen op $afstem Hz (signaal +$SDR_VERSCHUIVING), $SDR_FS S/s, gain $SDR_GAIN, ppm $SDR_PPM, IQ $SDR_IQ, eigen decoder $SDR_EIGEN, zenoh ${SDR_ZENOH:-uit}" >&2

rtl_sdr -d "$SDR_DEVICE" -f "$afstem" -s "$SDR_FS" -g "$SDR_GAIN" -p "$SDR_PPM" - \
  | tee >(eigen) \
  | flex-opname --fs "$SDR_FS" --verschuiving "$SDR_VERSCHUIVING" "${iq_opties[@]}" --audio - \
      --meta "freq_hz=$SDR_FREQ" --meta "gain=$SDR_GAIN" --meta "ppm=$SDR_PPM" --meta "node=$SDR_NODE" \
  | multimon-ng -q -a FLEX -t raw - \
  | flex-decoder --node "$SDR_NODE" \
  | schrijf meldingen &
keten=$!
trap 'pkill -TERM -P $$ -x rtl_sdr || true' TERM INT
wait "$keten" || true
wait || true
