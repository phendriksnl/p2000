#!/usr/bin/env bash
# Synchroniseer het project naar de CoreMP135 en installeer de binaries + services (decoder en p2000-web).
# Doel, wachtwoordbestanden (SurrealDB-gebruikers p2000 en p2000_lezer) en de ZeroTier-interface van het
# vriendennetwerk komen uit de omgeving of uit ~/.config/p2000/deploy.env (zie deploy/deploy.env.example).
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/deploy-env.sh
HOST="${HOST:-${P2000_COREMP135_HOST:-}}"
[ -n "$HOST" ] || { echo "fout: geen doel. Zet HOST of P2000_COREMP135_HOST (omgeving of $DEPLOY_ENV)." >&2; exit 1; }
verplicht P2000_VRIENDEN_IF
[[ "$P2000_VRIENDEN_IF" =~ ^[A-Za-z0-9_-]+$ ]] || { echo "fout: P2000_VRIENDEN_IF ongeldig: $P2000_VRIENDEN_IF" >&2; exit 1; }
BIN=target/armv7-unknown-linux-musleabihf/release/p2000coremp135
WEB=target/armv7-unknown-linux-musleabihf/release/p2000-web
# Altijd bouwen: cargo is incrementeel, en zo gaat nooit een verouderd binary mee
scripts/build.sh
scripts/build-web.sh

# Projectbronnen naar /root/p2000coremp135 (zonder target/)
tar --exclude=./target --exclude=./dist -czf - . | ssh "$HOST" 'mkdir -p /root/p2000coremp135 && tar --no-same-owner -xzf - -C /root/p2000coremp135'

scp -q "$BIN" "$HOST:/usr/local/bin/p2000coremp135.new"
scp -q "$WEB" "$HOST:/usr/local/bin/p2000-web.new"
ssh "$HOST" 'rm -rf /usr/local/share/p2000-web.new && mkdir -p /usr/local/share/p2000-web.new'
tar -C dist/web -czf - . | ssh "$HOST" 'tar --no-same-owner -xzf - -C /usr/local/share/p2000-web.new'
if ! ssh "$HOST" 'test -f /etc/p2000coremp135/p2000-web.env'; then
  verplicht P2000_DB_PASS_FILE
  printf 'P2000WEB_DB_PASS=%s\n' "$(cat "$P2000_DB_PASS_FILE")" |
    ssh "$HOST" 'mkdir -p /etc/p2000coremp135 && umask 077 && cat > /etc/p2000coremp135/p2000-web.env'
fi
# Alleen-lezen gebruiker voor query's uit de frontend (/api/query, /api/tabel)
if ! ssh "$HOST" 'grep -q ^P2000WEB_DB_LEZER_PASS= /etc/p2000coremp135/p2000-web.env'; then
  verplicht P2000_DB_LEZER_PASS_FILE
  printf 'P2000WEB_DB_LEZER_PASS=%s\n' "$(cat "$P2000_DB_LEZER_PASS_FILE")" |
    ssh "$HOST" 'cat >> /etc/p2000coremp135/p2000-web.env'
fi
ssh "$HOST" "VRIENDEN_IF='$P2000_VRIENDEN_IF'"'
  set -e
  mv /usr/local/bin/p2000coremp135.new /usr/local/bin/p2000coremp135
  chmod 755 /usr/local/bin/p2000coremp135
  mv /usr/local/bin/p2000-web.new /usr/local/bin/p2000-web
  chmod 755 /usr/local/bin/p2000-web
  rm -rf /usr/local/share/p2000-web && mv /usr/local/share/p2000-web.new /usr/local/share/p2000-web
  cd /root/p2000coremp135/deploy
  install -m644 99-p2000-techo.rules /etc/udev/rules.d/
  udevadm control --reload && udevadm trigger --subsystem-match=tty --action=add
  [ -f /etc/default/p2000coremp135 ] || install -m644 p2000coremp135.default /etc/default/p2000coremp135
  install -m644 p2000coremp135.service /etc/systemd/system/
  [ -f /etc/default/p2000-web ] || install -m644 p2000-web.default /etc/default/p2000-web
  install -m644 p2000-web.service /etc/systemd/system/
  # Interface van het vriendennetwerk invullen (staat niet in git)
  mkdir -p /etc/zenohd && sed "s/@VRIENDEN_IF@/$VRIENDEN_IF/g" zenohd.json5 > /etc/zenohd/zenohd.json5.new
  chmod 644 /etc/zenohd/zenohd.json5.new && mv /etc/zenohd/zenohd.json5.new /etc/zenohd/zenohd.json5
  # MQTT-gebruikers: alleen aanmaken als ze nog niet bestaan (wachtwoorden staan niet in git)
  if [ ! -f /etc/zenohd/mqtt-users ]; then
    umask 077
    for u in homeassistant nodered; do echo "$u:$(head -c 18 /dev/urandom | base64 | tr -d "/+=")"; done > /etc/zenohd/mqtt-users
    chown zenohd:zenohd /etc/zenohd/mqtt-users
    echo "MQTT-gebruikers aangemaakt in /etc/zenohd/mqtt-users"
  fi
  # Firewall vriendennetwerk
  mkdir -p /etc/p2000coremp135 && sed "s/@VRIENDEN_IF@/$VRIENDEN_IF/g" friends-firewall.sh > /etc/p2000coremp135/friends-firewall.sh.new
  chmod 755 /etc/p2000coremp135/friends-firewall.sh.new && mv /etc/p2000coremp135/friends-firewall.sh.new /etc/p2000coremp135/friends-firewall.sh
  install -m644 p2000-friends-firewall.service /etc/systemd/system/
  systemctl daemon-reload && systemctl enable p2000-friends-firewall >/dev/null 2>&1 && systemctl restart p2000-friends-firewall
  dpkg -s nut-server >/dev/null 2>&1 || DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends nut-server nut-client
  for f in nut.conf ups.conf upsd.conf; do install -m640 -g nut nut/$f /etc/nut/$f; done
  # Geen automatische shutdown; masken omdat nut.target hem anders altijd meestart
  systemctl disable --now nut-monitor >/dev/null 2>&1 || true
  systemctl mask nut-monitor >/dev/null 2>&1 || true
  systemctl restart nut-driver-enumerator nut-server
  dpkg -s zenoh-plugin-mqtt >/dev/null 2>&1 || apt-get install -y zenoh-plugin-mqtt=$(dpkg-query -W -f=\${Version} zenohd)
  systemctl daemon-reload
  systemctl enable zenohd p2000coremp135 p2000-web >/dev/null 2>&1
  systemctl restart zenohd
  systemctl restart p2000coremp135 p2000-web
  sleep 3; systemctl --no-pager -l status p2000coremp135 p2000-web | grep -E "●|Active:"'
