#!/usr/bin/env bash
# Rolt de SDR-ontvangstketen p2000-sdr uit naar een of meer Debian-hosts met een RTL-SDR (alleen ontvangen).
# Doelen: argumenten, anders P2000_SDR_HOSTS (spatiegescheiden; omgeving of ~/.config/p2000/deploy.env).
#
# Zet neer: pakketten rtl-sdr + multimon-ng, systeemgebruiker p2000sdr (groep plugdev), flex-opname en flex-decoder
# (x86_64-musl) in /usr/local/bin, /usr/local/lib/p2000-sdr/keten.sh, de unit en /etc/tmpfiles.d/p2000-sdr.conf.
# /etc/default/p2000-sdr alleen als hij nog niet bestaat (hij is per host: SDR_NODE, gain); het voorbeeld komt als
# /etc/default/p2000-sdr.voorbeeld. Opslag voor /srv/p2000-sdr (eigen dataset, geen snapshots) regel je zelf:
# zie docs/flex-decoder/OPNAMES.md. Bouwen eerst:
#   cargo zigbuild --release -p flex-dsp -p flex-decoder --target x86_64-unknown-linux-musl
set -euo pipefail
cd "$(dirname "$0")/.."

. scripts/deploy-env.sh
HOSTS="${*:-${P2000_SDR_HOSTS:-}}"
[ -n "$HOSTS" ] || { echo "fout: geen doel. Geef het als argument of zet P2000_SDR_HOSTS (omgeving of $DEPLOY_ENV)." >&2; exit 1; }
DOEL=target/x86_64-unknown-linux-musl/release
for b in flex-opname flex-decoder; do
  [ -x "$DOEL/$b" ] || { echo "bouw eerst $DOEL/$b (cargo zigbuild --release -p flex-dsp -p flex-decoder --target x86_64-unknown-linux-musl)" >&2; exit 1; }
done

for HOST in $HOSTS; do
  echo "== $HOST"
  tar -cf - -C "$DOEL" flex-opname flex-decoder -C "$PWD/deploy" p2000-sdr-keten.sh p2000-sdr.service p2000-sdr.tmpfiles p2000-sdr.default \
    | ssh "$HOST" 'set -e; t=$(mktemp -d); tar -C "$t" -xf -
      command -v rtl_sdr >/dev/null && command -v multimon-ng >/dev/null \
        || DEBIAN_FRONTEND=noninteractive apt-get install -y -q rtl-sdr multimon-ng >/dev/null
      id p2000sdr >/dev/null 2>&1 || useradd --system --home-dir /srv/p2000-sdr --no-create-home --shell /usr/sbin/nologin --groups plugdev p2000sdr
      # udev-regel van librtlsdr (groep plugdev) ook toepassen op een dongle die er al voor de installatie in zat
      udevadm trigger --subsystem-match=usb --attr-match=idVendor=0bda
      for b in flex-opname flex-decoder; do install -m 755 "$t/$b" "/usr/local/bin/$b.new"; mv -f "/usr/local/bin/$b.new" "/usr/local/bin/$b"; done
      install -D -m 755 "$t/p2000-sdr-keten.sh" /usr/local/lib/p2000-sdr/keten.sh
      install -m 644 "$t/p2000-sdr.service" /etc/systemd/system/p2000-sdr.service
      install -m 644 "$t/p2000-sdr.tmpfiles" /etc/tmpfiles.d/p2000-sdr.conf
      install -m 644 "$t/p2000-sdr.default" /etc/default/p2000-sdr.voorbeeld
      [ -f /etc/default/p2000-sdr ] || install -m 644 "$t/p2000-sdr.default" /etc/default/p2000-sdr
      rm -rf "$t"
      systemd-tmpfiles --create /etc/tmpfiles.d/p2000-sdr.conf
      systemctl daemon-reload
      systemctl enable -q p2000-sdr
      systemctl restart p2000-sdr
      sleep 5; systemctl is-active p2000-sdr'
done
echo "== klaar (volgen: journalctl -u p2000-sdr -f)"
