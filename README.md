# Holdline

Your payment provider lets in one address, and your worker has held a connection to it open since Monday. On Wednesday the server under that worker is switched off. The address changes, the connection is gone, and nobody can let you back in before Thursday.

Holdline gives a [virtax](https://github.com/boxd-sh/virtax) machine an outside address of its own. Everything it sends leaves under that address, whichever server it runs on. The connections it has opened stay open when it is moved, when the server it came from dies, and when the node that carries the address dies. With one more label they stay open when its own server dies.

It runs beside virtax 0.1.26 as released. virtax is not patched, and nothing is installed in your machines.

## Try it

You need one x86-64 machine with Ubuntu 24.04, `/dev/kvm`, 4 cores, 16 GB of memory and 60 GB of disk. A cloud machine with nested virtualization will do.

```sh
git clone https://github.com/REPOSITORY holdline && cd holdline
sudo try/run.sh up            # five virtual machines, virtax by its own installer, Holdline on top
sudo try/run.sh server_lost   # under a minute: cut the power of a server with open connections on it
sudo try/run.sh all           # every trial below, a line for each
```

`server_lost` starts two machines side by side. `own` has the two labels, `shared` is virtax as it is. Each opens six connections to a server outside, once and never again, and checks every byte. Then the server under both loses power:

```
SERVER_LOST_OUTPUT
```

No accounts, keys or addresses are needed: the outside is a network on the same machine. `sudo try/run.sh down` stops it all.

## Use it

```sh
vx machine create "$DISK" --name payments --net "eth0=$NETWORK" \
  --label holdline=203.0.113.50 \
  --label holdline-keep=yes        # leave this one out unless it must outlive its server
```

Labels can be set and removed while the machine runs. `sudo holdline status` on any node says who has which address:

```
STATUS_OUTPUT
```

To put it on a cluster of your own, with `vx`, `jq` and `ssh` on your side:

```sh
try/cluster/tools.sh          # Rust and the eBPF linker, for you alone; missing packages by sudo
PATH=$HOME/.cargo/bin:$PATH cargo build --release --locked
install/install.sh up --api 10.0.0.1 --key api-key --card eth1 --addresses 198.51.100.48/28
```

The addresses must be routed to your ingress nodes, or be free on the network of the card you name. `install/install.sh down` takes everything off again.

## What was broken, and what happened

Every fault is real: the power of a virtual server is cut with `SIGKILL`, a cable is pulled, an agent is killed. The trial only opens connections, breaks things and watches from outside. `sudo try/run.sh all` does all of it again.

| Trial | What is broken | With Holdline | virtax as it is |
|---|---|---|---|
TRIALS_TABLE

FOOTNOTE

`other_traffic` checks what is not a plain TCP connection. Each of these works from the machine's own address: UDP, UDP and ping in pieces, traceroute, a link on the way that takes only 1,200 bytes, names, neighbours on the same network, and a public port of virtax's. What the egress rules deny is still denied, and a stranger who tries the address finds nothing.

## What it costs

COSTS

## What is new here

- **The connections a machine opens itself.** virtax keeps connections that come in through a move. Those that go out are tied to the worker they were opened on, and end with it. Holdline changes one address for one other and never a port, so no server has anything to remember, and any server can take over in the middle of a connection.
- **An address that belongs to the machine**, not to the server under it, and moves between ingress nodes by itself within a second.
- **Output that waits at the tap, before virtax sees it.** A kept machine's packets are let go only when a point that covers them is safe. That idea is Remus's (NSDI 2008). New is that it is made of virtax's own points, on an unmodified virtax, and holds for connections to servers that have never heard of virtax.
- **An ingress node that keeps what the far ends say** while a machine is away, and lets it out when the machine is back. TCP asks twice as rarely each time it gets no answer, so a connection that was silent for 30 s would otherwise stay silent for up to another 30.
- **A takeover that can be cut short anywhere.** The plan is written on the point itself, and sealed. `rough` kills the rescuing agent in the middle of its work, and another finishes it.

[How it works](docs/how-it-works.md) has the path of a packet, the rules that keep two copies from ever speaking at once, and what to leave free on your servers.

## What is in here

| | |
|---|---|
| [`programs/`](programs/src) | the eBPF programs, in Rust |
| [`agent/`](agent/src) | the agent on each node |
| [`maps/`](maps/src) | what both share |
| [`install/`](install) | puts it on a cluster, takes it off |
| [`try/`](try) | the cluster on one machine, and the trials |

`cargo test --release` runs the unit tests, without a cluster.

## License

The packet programs are under GPL-2.0-only, `maps/` under GPL-2.0-only or MIT, and everything else under Apache-2.0. The texts are in [`LICENSES`](LICENSES). Holdline uses virtax's Rust client (Apache-2.0) and its map definitions (GPL-2.0-only or MIT), and none of its source-available core.
