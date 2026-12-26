#!/usr/bin/env bash
# Bouw twee OCI-archieven zonder containerdaemon. Alleen expliciet geselecteerde bestanden meenemen.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p dist/lokaal
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for arch in amd64 arm; do
  target=x86_64-unknown-linux-musl
  if [[ $arch == arm ]]; then target=armv7-unknown-linux-musleabihf; fi
  oci=$tmp/$arch
  umoci init --layout "$oci"
  umoci new --image "$oci:p2000"
  umoci insert --history.created_by "P2000" --image "$oci:p2000" "target/$target/release/p2000" /p2000
  umoci insert --history.created_by "Configuratie" --image "$oci:p2000" deploy/p2000-image.toml /p2000.toml
  umoci insert --history.created_by "Certificaten" --image "$oci:p2000" /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
  umoci config --no-history --image "$oci:p2000" --architecture "$arch" --os linux \
    --config.user 65534:65534 --config.entrypoint /p2000 --config.cmd /p2000.toml \
    --config.volume /data --config.exposedports 8080/tcp
  umoci gc --layout "$oci"
  tar -C "$oci" -cf "dist/lokaal/p2000-$arch.oci.tar" blobs index.json oci-layout
done
