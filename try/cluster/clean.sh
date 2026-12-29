#!/bin/bash
# Leaves the cluster as a trial wants it: every node up, and no machine, point, port or disk of an earlier trial.
set -uo pipefail
. /var/lib/rig/vx.env; here=$(dirname "$0")
bash "$here/nodes.sh" up > /dev/null || exit 1
for _ in $(seq 60); do vx node list | grep -q dead || break; sleep 1; done
if vx node list | grep dead; then echo "a node is not back"; exit 1; fi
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
