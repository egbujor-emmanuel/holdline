#!/bin/bash
# Leaves the cluster as a trial wants it: every node up, and no machine, point, port or disk of an earlier trial.
set -uo pipefail
. /var/lib/rig/vx.env; here=$(dirname "$0")
bash "$here/nodes.sh" up > /dev/null || exit 1
for _ in $(seq 60); do vx node list | grep -q dead || break; sleep 1; done
if vx node list | grep dead; then echo "a node is not back"; exit 1; fi
of() { vx --json "$1" list | jq -r ".${1}s[] | select(.name != \"python\") | .id"; }
for m in $(of machine); do (timeout 25 vx machine stop "$m" --wait; timeout 5 vx machine remove "$m") > /dev/null 2>&1 & done; wait
for p in $(of port); do timeout 5 vx port release "$p" > /dev/null; done
for p in $(of point); do timeout 5 vx point remove "$p" > /dev/null; done
for d in $(of disk); do for _ in $(seq 12); do timeout 5 vx disk remove "$d" > /dev/null 2>&1 && break; sleep 1; done; done
for what in machine port point disk; do left=$(of $what); [ -z "$left" ] || { echo "a $what is left: $left"; exit 1; }; done
