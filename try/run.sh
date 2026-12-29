#!/bin/bash
# The trials, on one Linux machine: a virtax cluster of five virtual machines, Holdline on it, and every fault for real.
#
#   sudo try/run.sh up             make the cluster, build Holdline and install it (once; about six minutes)
#   sudo try/run.sh all [TIMES]    every trial, each from a clean cluster, a line for each
#   sudo try/run.sh TRIAL [WORD]   one of them, with all it says: moved, server_lost, crowded, cut_off, stalled, rough,
#                                  labels, first_packet, other_traffic, speed, cost
#   sudo try/run.sh status         who has which address, as worker-0 sees it
#   sudo try/run.sh down           stop the cluster and take down its networks; its files stay in /var/lib/rig
#
# VIRTAX=0.1.27 sudo -E try/run.sh up tries another release of virtax than the one these trials were run on.
# Needs x86-64 Ubuntu 24.04 or later with /dev/kvm (nested will do), 4 cores, 16 GB of memory and 60 GB of disk.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); root=$(dirname "$here"); logs=/var/lib/rig/logs
[ "$(id -u)" = 0 ] || { echo "it makes bridges and virtual machines: run it with sudo"; exit 1; }
export HOME=/root PATH=/root/.cargo/bin:$PATH VIRTAX=${VIRTAX:-0.1.26}
usage() { sed -n '3,11p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }

holdline() { # up|down
  local common=(--api 10.77.0.10 --key /var/lib/rig/cluster/.virtax-state/api-key --ssh-config /var/lib/rig/ssh_config)
  if [ "$1" = up ]; then common+=(--addresses 203.0.113.48/28 --card wan0); fi
  bash "$root/install/install.sh" "$1" "${common[@]}"
}
build() { (cd "$root" && cargo build --release --locked); }
trial() { # name [word]
  bash "$here/cluster/clean.sh" && python3 -u "$here/$1.py" "${@:2}"
}
all() {
  local failed=0 log result; mkdir -p "$logs"
  for n in $(seq "${1:-1}"); do
    for words in moved server_lost cut_off stalled crowded "rough planned" "rough stopped" "rough removed" "rough queued" "rough copied" labels first_packet other_traffic; do
      log="$logs/$n-${words// /-}.log"
      # shellcheck disable=SC2086 # a trial and its word
      trial $words > "$log" 2>&1 || failed=1
      result=$(grep -E "PASSED|FAILED" "$log" | tail -1 || true); echo "$n  ${result:-$words FAILED, it did not end: $(tail -1 "$log")}   ($log)"
    done
  done
  bash "$here/cluster/clean.sh"; return $failed
}
case ${1:-} in
  up)
    [ -e /dev/kvm ] || { echo "this machine has no /dev/kvm"; exit 1; }
    if [ -d /sys/module/kvm_amd ]; then
      uname -r; grep -H . /sys/module/kvm_amd/parameters/* || true
      modprobe -r kvm_amd && modprobe kvm_amd nested=1 vnmi=0 vgif=0 vls=0 avic=0; grep -H . /sys/module/kvm_amd/parameters/* || true; ls -l /dev/kvm
    fi
    bash "$here/cluster/prepare.sh"
    [ -f /var/lib/rig/base.qcow2 ] || bash "$here/cluster/base.sh"
    bash "$here/cluster/tools.sh" & tools=$!
    bash "$here/cluster/nodes.sh" up; bash "$here/cluster/cluster.sh"
    wait $tools; build; holdline up;;
  build) build; holdline up;;
  all) all "${2:-1}";;
  status) ssh -F /var/lib/rig/ssh_config 10.77.0.20 sudo holdline status;;
  down) holdline down || true; bash "$here/cluster/nodes.sh" gone;;
  frozen) [ "${2:-}" != alone ] || holdline down; trial "$@";;
  moved|server_lost|crowded|cut_off|stalled|rough|labels|first_packet|other_traffic|speed|cost) trial "$@";;
  *) usage;;
esac
