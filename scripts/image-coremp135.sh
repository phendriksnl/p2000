#!/usr/bin/env bash
# Alleen een lokale kopie van het bekende fabrieksimage aanpassen. Geen apparaten openen of mounten.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$PATH:/usr/sbin"
bron=${1:?Geef M5_CoreMP135_buildroot_20240628.img als argument}
[[ -f $bron ]]
echo "f507097844727007add20ac55c6c895b343335ad0d8d91117ea959ef4f88d400  $bron" | sha256sum -c -
mkdir -p dist/lokaal
tmp=$(mktemp -d dist/lokaal/.bouw.XXXXXX)
trap 'rm -rf "$tmp"' EXIT
bin=target/armv7-unknown-linux-musleabihf/release/p2000
file "$bin" | grep -E 'ARM.*statically linked'
cp "$bron" "$tmp/sd.img"
dd if="$tmp/sd.img" of="$tmp/root" bs=512 skip=7482 count=245760 status=none
truncate -s 512M "$tmp/sd.img"
sfdisk --relocate gpt-bak-std "$tmp/sd.img"
echo ',+' | sfdisk --no-reread -N 5 "$tmp/sd.img"
read -r start lengte < <(sfdisk -d "$tmp/sd.img" | awk '/img5 :/ {gsub(/,/,"");print $4,$6}')
[[ $start == 7482 && $lengte -gt 245760 ]]
truncate -s "$((lengte*512))" "$tmp/root"
e2fsck -pf "$tmp/root"
resize2fs "$tmp/root"
echo '$PRODUCT=bda/283[28]/.* 65534:65534 600' > "$tmp/mdev"
debugfs -R 'cat /etc/mdev.conf' "$tmp/root" >> "$tmp/mdev"
# De fabrieks-SSH-dienst blijft uit. Geen netwerkinlog met fabriekswachtwoord.
debugfs -w -f - "$tmp/root" <<EINDE
rm /etc/init.d/S50dropbear
rm /etc/mdev.conf
write $tmp/mdev /etc/mdev.conf
mkdir /data
sif /data uid 65534
sif /data gid 65534
sif /data mode 040700
write $bin /opt/p2000
sif /opt/p2000 mode 0100755
write deploy/p2000-image.toml /etc/p2000.toml
write deploy/S99p2000 /etc/init.d/S99p2000
sif /etc/init.d/S99p2000 mode 0100755
EINDE
for p in /opt/p2000 /etc/p2000.toml /etc/init.d/S99p2000 /etc/mdev.conf; do
  debugfs -R "dump $p $tmp/test" "$tmp/root"
  case "$p" in
    /opt/*) cmp "$bin" "$tmp/test" ;;
    */S99*) cmp deploy/S99p2000 "$tmp/test" ;;
    */mdev*) cmp "$tmp/mdev" "$tmp/test" ;;
    *) cmp deploy/p2000-image.toml "$tmp/test" ;;
  esac
done
e2fsck -fn "$tmp/root"
dd if="$tmp/root" of="$tmp/sd.img" bs=512 seek="$start" conv=notrunc status=none
sfdisk --verify "$tmp/sd.img"
mv -T "$tmp/sd.img" dist/lokaal/coremp135.img
