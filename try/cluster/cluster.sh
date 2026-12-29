#!/bin/bash
# virtax itself, by its own installer and unmodified, on the five nodes; then a network and a disk with Python on it.
set -euo pipefail
mkdir -p /var/lib/rig/cluster; cd /var/lib/rig/cluster
cat > cluster.toml <<C
[release]
version = "$VIRTAX"
[cluster]
name_servers = ["1.1.1.1", "8.8.8.8"]
dead_after = ${DEAD_AFTER:-10}
addresses = "10.96.0.0/12"
[[cluster.ranges]]
name = "ports"
use = "ports"
blocks = ["203.0.113.30/32", "203.0.113.31/32"]
[cluster.worker]
outside = "eth0"
[cluster.worker.storage.target]
paths = ["10.77.0.10:4420"]
subsystem = "nqn.2026-12.rig:pool"
[cluster.worker.storage.pools.pool]
nguid = "ce523a37-6d45-4c82-8c87-26be7a23ffe0"
[[control]]
name = "ctl-0"
ssh = "10.77.0.10"
at = "10.77.0.10"
[[worker]]
name = "worker-0"
ssh = "10.77.0.20"
at = "10.77.0.20"
spare = 1
[worker.storage.target]
host_nqn = "nqn.2026-12.rig:worker-0"
host_id = "9927973b-576a-4b2a-a9dc-46476fbd21e1"
[[worker]]
name = "worker-1"
ssh = "10.77.0.21"
at = "10.77.0.21"
spare = 1
[worker.storage.target]
host_nqn = "nqn.2026-12.rig:worker-1"
host_id = "4b1f0c2e-8d7a-4e95-b3c6-1a2d9e8f7c60"
[[ingress]]
name = "ingress-0"
ssh = "10.77.0.30"
at = "10.77.0.30"
addresses = ["203.0.113.30"]
edge = ["wan0"]
[[ingress]]
name = "ingress-1"
ssh = "10.77.0.31"
at = "10.77.0.31"
addresses = ["203.0.113.31"]
edge = ["wan0"]
C
# The installer reaches the nodes as this host's ssh does.
install -d -m 700 /root/.ssh; include="Include /var/lib/rig/ssh_config"
grep -qsxF "$include" /root/.ssh/config || { printf '%s\n' "$include" | cat - /root/.ssh/config 2>/dev/null > /root/.ssh/config.new || true; mv /root/.ssh/config.new /root/.ssh/config; }
../virtax-install up cluster.toml
echo "export VIRTAX_API=10.77.0.10 VIRTAX_API_KEY=$(cat .virtax-state/api-key)" > ../vx.env; chmod 600 ../vx.env; . ../vx.env
[ -n "$(vx --json network list | jq '.networks[] | select(.name == "web")')" ] || vx network create --name web
[ -n "$(vx --json disk list | jq '.disks[] | select(.name == "python")')" ] || vx disk from-image docker.io/library/python:3.12-alpine --name python
