#!/bin/bash
# nodes.sh up|down|gone: five virtual machines as the cluster's servers, on two bridges of this host.
#   lan 10.77.0.0/24     the network between the servers (this host is .1 and their way out)
#   wan 203.0.113.0/24   the outside: ingress nodes have a card in it, this host is .1 (gateway) and .200 (far server)
set -euo pipefail
cd /var/lib/rig
names=(ctl-0 worker-0 worker-1 ingress-0 ingress-1)
ends=(10 20 21 30 31); mem=(1536M 5120M 5120M 1536M 1536M); cpus=(2 2 2 1 1)
# Everything of the cluster's off this host again, but for its files. Forwarding is left as it is: others may need it.
gone() {
  down
  for i in "${!names[@]}"; do ip link del "l${ends[$i]}" 2>/dev/null || true; ip link del "w${ends[$i]}" 2>/dev/null || true; done
  for b in lan wan; do
    ip link del $b 2>/dev/null || true
    for d in -i -o; do iptables -D DOCKER-USER $d $b -j ACCEPT 2>/dev/null || true; done
  done
  nft delete table ip rig 2>/dev/null || true
  [ ! -f /root/.ssh/config ] || sed -i '\#^Include /var/lib/rig/ssh_config$#d' /root/.ssh/config
}
down() { for n in "${names[@]}"; do systemctl stop "rig-$n" 2>/dev/null || true; systemctl reset-failed "rig-$n" 2>/dev/null || true; done; }
bridge() { ip link show "$1" >/dev/null 2>&1 || ip link add "$1" type bridge; ip link set "$1" mtu 1600 up; }
tap() { ip link show "$1" >/dev/null 2>&1 || ip tuntap add "$1" mode tap; ip link set "$1" mtu 1600 master "$2" up; }
up() {
  bridge lan; bridge wan
  ip addr replace 10.77.0.1/24 dev lan; ip addr replace 203.0.113.1/24 dev wan; ip addr replace 203.0.113.200/24 dev wan
  sysctl -qw net.ipv4.ip_forward=1
  # Docker drops what this host forwards; its own chain for exceptions lets the rig's two networks through.
  if iptables -nL DOCKER-USER >/dev/null 2>&1; then for b in lan wan; do for d in -i -o; do iptables -C DOCKER-USER $d $b -j ACCEPT 2>/dev/null || iptables -I DOCKER-USER $d $b -j ACCEPT; done; done; fi
  card=$(ip -j route show default | jq -r '.[0].dev')
  nft -f - <<N
table ip rig {}
delete table ip rig
table ip rig {
  chain out {
    type nat hook postrouting priority srcnat
    oifname "$card" ip saddr { 10.77.0.0/24, 203.0.113.0/24 } masquerade
  }
}
N
  for i in "${!names[@]}"; do
    n=${names[$i]}; e=${ends[$i]}
    systemctl is-active -q "rig-$n" && continue
    systemctl reset-failed "rig-$n" 2>/dev/null || true  # a node cut off leaves its unit behind, and the name with it
    tap "l$e" lan; nets="-netdev tap,id=l,ifname=l$e,script=no,downscript=no,vhost=on -device virtio-net-pci,netdev=l,mac=52:54:00:77:00:$e,host_mtu=1600"
    wan=""
    if [ "$e" -ge 30 ]; then
      tap "w$e" wan; nets="$nets -netdev tap,id=w,ifname=w$e,script=no,downscript=no,vhost=on -device virtio-net-pci,netdev=w,mac=52:54:00:33:00:$e"
      wan="  wan0: {match: {macaddress: '52:54:00:33:00:$e'}, set-name: wan0, addresses: [203.0.113.$e/24], routes: [{to: default, via: 203.0.113.1, table: 77}, {to: 203.0.113.0/24, scope: link, table: 77}], routing-policy: [{from: 203.0.113.0/24, table: 77, priority: 77}]}"
    fi
    if [ ! -f "$n.qcow2" ]; then
      qemu-img create -q -f qcow2 -F qcow2 -b base.qcow2 "$n.qcow2" 40G
      printf 'instance-id: %s\nlocal-hostname: %s\n' "$n" "$n" > "$n-meta"
      printf '#cloud-config\nssh_authorized_keys: ["%s"]\n' "$(cat key.pub)" > "$n-user"
      printf 'version: 2\nethernets:\n  eth0: {match: {macaddress: "52:54:00:77:00:%s"}, set-name: eth0, mtu: 1600, addresses: [10.77.0.%s/24], routes: [{to: default, via: 10.77.0.1}], nameservers: {addresses: [1.1.1.1, 8.8.8.8]}}\n%s\n' "$e" "$e" "$wan" > "$n-net"
      cloud-localds -N "$n-net" "$n-seed.img" "$n-user" "$n-meta"
    fi
    systemd-run -q --unit "rig-$n" qemu-system-x86_64 -enable-kvm -machine q35 -cpu host -smp "${cpus[$i]}" -m "${mem[$i]}" -display none \
      -serial "file:/var/lib/rig/$n.console" -drive "file=/var/lib/rig/$n.qcow2,if=virtio,cache=unsafe,discard=unmap" \
      -drive "file=/var/lib/rig/$n-seed.img,if=virtio,format=raw,readonly=on" $nets
  done
  cat > ssh_config <<S
Host 10.77.0.*
  User ubuntu
  IdentityFile /var/lib/rig/key
  StrictHostKeyChecking no
  UserKnownHostsFile /dev/null
  LogLevel ERROR
  ConnectTimeout 3
S
  for i in "${!names[@]}"; do
    for t in $(seq 45); do ssh -F ssh_config "10.77.0.${ends[$i]}" 'echo "$(hostname) $(uname -r) kvm:$(ls /dev/kvm 2>/dev/null) mtu:$(cat /sys/class/net/eth0/mtu)"' 2>/dev/null && break; sleep 1; done
  done
  # The pool's target lives in the kernel of ctl-0, which forgets it.
  ssh -F ssh_config 10.77.0.10 'sudo bash -s' <<'T'
set -e
modprobe -a nvmet nvmet-tcp
[ -f /srv/pool.img ] || truncate -s 512G /srv/pool.img 2>/dev/null || { mkdir -p /srv; truncate -s 512G /srv/pool.img; }
c=/sys/kernel/config/nvmet; q=$c/subsystems/nqn.2026-12.rig:pool
[ -d $q ] && exit 0
mkdir -p $q/namespaces/1; echo 1 > $q/attr_allow_any_host
echo ce523a37-6d45-4c82-8c87-26be7a23ffe0 > $q/namespaces/1/device_nguid
echo /srv/pool.img > $q/namespaces/1/device_path; echo 1 > $q/namespaces/1/buffered_io; echo 1 > $q/namespaces/1/enable
mkdir -p $c/ports/1; cd $c/ports/1; echo ipv4 > addr_adrfam; echo tcp > addr_trtype; echo 10.77.0.10 > addr_traddr; echo 4420 > addr_trsvcid
ln -s $q subsystems/nqn.2026-12.rig:pool
T
}
"$@"
