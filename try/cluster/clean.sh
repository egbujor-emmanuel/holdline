#!/bin/bash
# Leaves the cluster as a trial wants it: every node up, and no machine, point, port or disk of an earlier trial.
set -uo pipefail
. /var/lib/rig/vx.env; here=$(dirname "$0")
bash "$here/nodes.sh" up > /dev/null || exit 1
# A trial that was broken off may have left a cable out, or virtax stopped.
for e in 10 20 21 30 31; do ip link set "l$e" master lan; done
for w in 10.77.0.20 10.77.0.21; do ssh -F /var/lib/rig/ssh_config $w sudo systemctl kill --kill-whom=main -s CONT virtax-worker 2> /dev/null; done
# A worker that was dead is alive a while before it takes machines again.
back() { vx --json node list | jq -e '[.members[] | select(.kind == "worker") | .health == "alive" and .membership == "serving" and .held == null and .placement != "excluded"] | all' > /dev/null; }
for _ in $(seq 60); do back && break; sleep 1; done
back || { vx node list; echo "a node is not back"; exit 1; }
of() { vx --json "$1" list | jq -r ".${1}s[] | select(.name != \"python\") | .id"; }
# Each order may come too early for the cluster: it is given again until nothing is left.
none_left() { # machine|port|point|disk, and the words that take one away
  local what=$1 left; shift
  for _ in $(seq 40); do
    left=$(of "$what") || { sleep 1; continue; }
    [ -n "$left" ] || return 0
    for id in $left; do
      { [ "$what" != machine ] || timeout 25 vx machine stop "$id" --wait; timeout 10 vx "$what" "$1" "$id"; } > /dev/null 2>&1 &
    done
    wait; sleep 0.5
  done
  echo "a $what is left: $left"; return 1
}
none_left machine remove && none_left port release && none_left point remove && none_left disk remove
