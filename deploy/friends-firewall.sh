#!/bin/sh
# Firewall voor het ZeroTier-vriendennetwerk (interface @VRIENDEN_IF@, ingevuld door scripts/deploy.sh).
# Alleen Zenoh (7447/tcp, 7446/udp scouting), MQTT (1883/tcp) en ICMP; de rest (SSH e.d.) dicht.
# Geen doorgifte van/naar dit netwerk. LAN en het eigen ZeroTier-netwerk worden niet gefilterd.
#
# iptables-legacy: de M5Stack-kernel heeft geen nftables voor IPv4/IPv6 (NF_TABLES_INET/IPV4/IPV6 uit).
# Gebruik: friends-firewall.sh start|stop
set -eu
IF=@VRIENDEN_IF@
case "$IF" in *@*|'') echo "IF niet ingevuld: installeer dit script via scripts/deploy.sh" >&2; exit 1 ;; esac
IN=P2000_FRIENDS_IN

unhook() { # $1 = iptables-commando
    while $1 -D INPUT -i "$IF" -j "$IN" 2>/dev/null; do :; done
    while $1 -D FORWARD -i "$IF" -j DROP 2>/dev/null; do :; done
    while $1 -D FORWARD -o "$IF" -j DROP 2>/dev/null; do :; done
    $1 -F "$IN" 2>/dev/null || true
    $1 -X "$IN" 2>/dev/null || true
}

start() { # $1 = iptables-commando, $2 = icmp-protocol
    unhook "$1"
    $1 -N "$IN"
    $1 -A "$IN" -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT
    $1 -A "$IN" -p "$2" -j ACCEPT
    $1 -A "$IN" -p tcp -m multiport --dports 7447,1883 -m comment --comment "Zenoh, MQTT" -j ACCEPT
    $1 -A "$IN" -p udp --dport 7446 -m comment --comment "Zenoh scouting" -j ACCEPT
    $1 -A "$IN" -j DROP
    $1 -I INPUT 1 -i "$IF" -j "$IN"
    $1 -I FORWARD 1 -i "$IF" -j DROP
    $1 -I FORWARD 1 -o "$IF" -j DROP
}

case "${1:-start}" in
    start) start iptables-legacy icmp; start ip6tables-legacy ipv6-icmp ;;
    stop) unhook iptables-legacy; unhook ip6tables-legacy ;;
    *) echo "gebruik: $0 start|stop" >&2; exit 2 ;;
esac
