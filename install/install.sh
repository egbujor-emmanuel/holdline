#!/usr/bin/env bash
# Puts Holdline on every worker and ingress node of a virtax cluster, or takes it off again. virtax itself is not touched.
#
#   ./install.sh up   --api ADDRESS --key FILE --addresses BLOCK --card CARD [--binary FILE] [--ssh-config FILE]
#   ./install.sh down --api ADDRESS --key FILE [--ssh-config FILE]
#
#   --api         the cluster's API, as `vx login --api` takes it
#   --key         a file with an API key
#   --addresses   the outside addresses to give out, such as 203.0.113.48/28: routed to, or on the link of, every ingress node
#   --card        the ingress nodes' card to the outside, such as eth1
#   --binary      the program, target/release/holdline unless given
#   --ssh-config  a file for `ssh -F`: how to reach the nodes, as a user who may sudo
#
# Needs `vx`, `jq` and `ssh` here; systemd, nft, iproute2 and kernel 6.6 or later on the nodes, as virtax does.
set -euo pipefail
usage() { sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
mode=${1:-}; [ "$mode" = up ] || [ "$mode" = down ] || usage; shift
here=$(cd "$(dirname "$0")/.." && pwd); binary=$here/target/release/holdline; api='' key='' addresses='' card='' ssh=(ssh -o BatchMode=yes)
while [ $# -gt 0 ]; do
  [ $# -ge 2 ] || usage
  case $1 in
    --api) api=$2;; --key) key=$2;; --addresses) addresses=$2;; --card) card=$2;; --binary) binary=$2;; --ssh-config) ssh+=(-F "$2");;
    *) usage;;
  esac; shift 2
done
[ -n "$api" ] && [ -r "$key" ] || usage
if [ "$mode" = up ]; then [ -n "$addresses" ] && [ -n "$card" ] || usage; [ -x "$binary" ] || { echo "$binary is not there: cargo build --release"; exit 1; }; fi

cluster() { VIRTAX_API=$api VIRTAX_API_KEY=$(cat "$key") vx --json "$@"; }
nodes=$(cluster node list | jq -r '.members[] | select(.kind == "worker" or .kind == "ingress") | "\(.name) \(.at) \(.kind)"')
[ -n "$nodes" ] || { echo "the cluster has no nodes"; exit 1; }

# One secret for all agents: the one a node has already, so that adding a node does not cut off the others.
secret=''
if [ "$mode" = up ]; then
  while read -r _ at _; do
    secret=$("${ssh[@]}" -n "$at" 'sudo cat /etc/holdline/shared.key 2>/dev/null' || true); [ -z "$secret" ] || break
  done <<< "$nodes"
  [ -n "$secret" ] || secret=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
fi

put() { # address mode path: writes a file there whole or not at all, from what comes in
  "${ssh[@]}" "$1" "sudo install -D -m $2 /dev/stdin $3.new && sudo mv $3.new $3"
}
up() { # name address kind
  "${ssh[@]}" -n "$2" 'sudo install -d -m 700 /etc/holdline'
  put "$2" 755 /usr/local/bin/holdline < "$binary"
  put "$2" 600 /etc/holdline/shared.key <<< "$secret"
  put "$2" 600 /etc/holdline/api.key < "$key"
  { echo "name = \"$1\""; echo "role = \"$3\""; echo "at = \"$2\""; [ "$3" = worker ] || echo "card = \"$card\""
    echo "api = \"$api\""; echo 'api_key = "/etc/holdline/api.key"'; echo 'shared_key = "/etc/holdline/shared.key"'; echo "addresses = [\"$addresses\"]"
  } | put "$2" 600 /etc/holdline/holdline.toml
  put "$2" 644 /etc/systemd/system/holdline.service < "$here/install/holdline.service"
  # A node that loses power a moment later must find all of it on its disk.
  "${ssh[@]}" -n "$2" 'sudo systemctl daemon-reload && sudo systemctl enable -q holdline && sudo sync && sudo systemctl restart holdline'
  "${ssh[@]}" -n "$2" 'for i in $(seq 50); do sudo test -e /run/holdline/state.json && sudo find /run/holdline/state.json -newermt "-2 seconds" | grep -q . && exit 0; sleep 0.2; done; sudo journalctl -u holdline -n 5 --no-pager -o cat; exit 1' && echo "$1: up"
}
down() {
  "${ssh[@]}" -n "$2" 'sudo systemctl disable -q --now holdline 2>/dev/null; if [ -x /usr/local/bin/holdline ]; then sudo holdline undo || exit 1; fi; sudo rm -rf /etc/systemd/system/holdline.service /etc/holdline /var/lib/holdline /run/holdline /usr/local/bin/holdline; sudo systemctl daemon-reload' && echo "$1: off" || { echo "$1: Holdline is still there"; return 1; }
}
# What the agents have left in the cluster: the last point of each kept machine, but for one a machine is being carried on
# from, and their notes on the machines.
tidy() {
  local id machines words
  for id in $(cluster point list | jq -r '.points[] | select((.labels["holdline-on"] or .labels["holdline-past"]) and (.labels["holdline-taking"] | not)) | .id'); do
    cluster point remove "$id" > /dev/null || echo "the point $id stays"
  done
  machines=$(cluster machine list)
  for id in $(jq -r '.machines[] | select(.labels["holdline-has"]) | .id' <<< "$machines"); do
    mapfile -d '' words < <(jq -j --arg id "$id" '.machines[] | select(.id == $id) | .labels | to_entries[] | select(.key | IN("holdline-has", "holdline-carried") | not) | "--label\u0000\(.key)=\(.value)\u0000"' <<< "$machines")
    [ ${#words[@]} -gt 0 ] || words=(--no-labels)
    cluster machine update "$id" "${words[@]}" > /dev/null || echo "the machine $id keeps the label holdline-has"
  done
}
failed=0; jobs=()
while read -r name at kind; do "$mode" "$name" "$at" "$kind" & jobs+=($!); done <<< "$nodes"
for job in "${jobs[@]}"; do wait "$job" || failed=1; done
[ "$mode" = up ] || [ $failed = 1 ] || tidy
exit $failed
