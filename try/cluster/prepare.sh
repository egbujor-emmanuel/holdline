#!/bin/bash
# Fetches what the test cluster is made of: packages, the Ubuntu cloud image, and virtax's own release, side by side.
set -euo pipefail
rig=/var/lib/rig; mkdir -p $rig; cd $rig
release=https://storage.googleapis.com/virtax-releases/releases/$VIRTAX
fetch() { # file: from virtax's release, checked against its sums
  curl -fsS --retry 6 --retry-all-errors -O "$release/$1"; curl -fsS --retry 6 --retry-all-errors "$release/SHA256SUMS" | grep " $1\$" | sha256sum -c --quiet
}
image() {
  local base=https://cloud-images.ubuntu.com/noble/current f=noble-server-cloudimg-amd64.img
  [ -f $f ] && return
  curl -fsS --retry 6 --retry-all-errors -o $f.part $base/$f; curl -fsS --retry 6 --retry-all-errors $base/SHA256SUMS | grep "\*$f\$" | sed "s/$f/$f.part/" | sha256sum -c --quiet; mv $f.part $f
}
programs() {
  fetch virtax-install-linux-x86_64; install -m755 virtax-install-linux-x86_64 virtax-install
  fetch vx-linux-x86_64.tar.gz; mkdir -p vx-release; tar -xzf vx-linux-x86_64.tar.gz -C vx-release; install -m755 "$(find vx-release -type f -name vx)" /usr/local/bin/vx
}
packages() {
  DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends qemu-system-x86 qemu-utils cloud-image-utils jq nftables iproute2 iputils-ping \
    openssh-client python3 curl git build-essential pkg-config zstd protobuf-compiler > apt.log 2>&1
}
apt-get update -q > /dev/null
jobs=(); for part in packages image programs; do $part & jobs+=($!); done
for job in "${jobs[@]}"; do wait "$job"; done
[ -f key ] || ssh-keygen -q -t ed25519 -N '' -f key
echo prepared
