#!/bin/bash
# Makes the image every node starts from: Ubuntu 24.04 on its HWE kernel, headers and compiler in place.
set -euo pipefail
cd /var/lib/rig
rm -f base.qcow2; qemu-img create -q -f qcow2 -F qcow2 -b noble-server-cloudimg-amd64.img base.qcow2 40G
cat > base-user <<E2
#cloud-config
ssh_authorized_keys: ["$(cat key.pub)"]
package_update: true
packages: [linux-generic-hwe-24.04, dkms, nftables, curl, ca-certificates, kmod, e2fsprogs, nvme-cli, tcpdump, jq, python3]
runcmd:
  # Ubuntu upgrades itself now and then, and restarts services for it: not in the middle of a trial.
  - [systemctl, mask, apt-daily.timer, apt-daily-upgrade.timer, unattended-upgrades.service, fwupd-refresh.timer, man-db.timer, motd-news.timer]
  - [sh, -c, "uname -r; ls /boot/vmlinuz-*; cloud-init clean --logs --machine-id; rm -f /etc/netplan/50-cloud-init.yaml; echo BASE-READY > /dev/ttyS0; poweroff"]
E2
printf 'instance-id: base\nlocal-hostname: base\n' > base-meta
cloud-localds base-seed.img base-user base-meta
timeout 900 qemu-system-x86_64 -enable-kvm -cpu host -smp 4 -m 4G -display none -serial file:base.console \
  -drive file=base.qcow2,if=virtio,cache=unsafe -drive file=base-seed.img,if=virtio,format=raw \
  -nic user,model=virtio-net-pci
grep -q BASE-READY base.console && echo "base image made"
