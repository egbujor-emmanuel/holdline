# Holdline

Your payment provider lets in one address, and your worker has held a connection to it open since Monday. On Wednesday the server under that worker is switched off. The address changes, the connection is gone, and nobody can let you back in before Thursday.

Holdline gives a [virtax](https://github.com/boxd-sh/virtax) machine an outside address of its own. What it sends to the outside leaves under that address, whichever server it runs on. The connections it has opened stay open when it is moved, and when the server it came from dies. With one more label they stay open when its own server dies.

It runs beside virtax 0.1.26 as released. virtax is not patched, and nothing is installed in your machines. While it runs it writes to virtax in two ways only: over its API, and two of its packet maps, to say which connections a machine that arrives has open.

## Try it

You need one x86-64 machine with Ubuntu 24.04, `/dev/kvm`, 4 cores, 16 GB of memory and 60 GB of disk. A cloud machine with nested virtualization will do.

```sh
git clone https://github.com/egbujor-emmanuel/holdline && cd holdline
sudo try/run.sh up            # five virtual machines, virtax by its own installer, Holdline on top
sudo try/run.sh server_lost   # under a minute: cut the power of a server with open connections on it
sudo try/run.sh all           # every trial below, a line for each
```

`server_lost` starts two machines side by side. `own` has the two labels, `shared` is virtax as it is. Each opens six connections to a server outside, once and never again, and checks every byte. Then the server under both loses power:

```
  18.15 12 of 12 connections open, from own, shared
  25.15 before                                own     6 of 6 connections go on, longest silence  1.89 s (tick 1.15, load 1.89), seen from 203.0.113.50
  25.15 before                                shared  6 of 6 connections go on, longest silence  0.14 s (tick 0.14, load 0.06), seen from 10.77.0.20
  25.18 worker-0 loses power, with both machines on it
  36.15 the cluster says worker-0 is dead
  40.16 from the cut until all answer again   own     6 of 6 connections go on, longest silence 14.76 s (tick 13.53, load 14.76), seen from 203.0.113.50
  40.16 from the cut until all answer again   shared  0 of 6 connections go on, longest silence 15.01 s (tick 15.01, load 14.63), seen from 10.77.0.20
  41.49 the ingress nodes kept 19 and 23 packets for own while it was away
  47.49 after it                              own     6 of 6 connections go on, longest silence  0.73 s (tick 0.73, load 0.49), seen from 203.0.113.50
  47.49 after it                              shared  0 of 6 connections go on, longest silence  6.00 s (tick 6.00, load 6.00), seen from 10.77.0.20
  48.91 SERVER LOST PASSED own held: True; virtax as it is broke: True
```

No accounts, keys or addresses are needed: the outside is a network on the same machine. `sudo try/run.sh down` stops the cluster and takes its networks down.

## Use it

```sh
vx machine create "$DISK" --name payments --net "eth0=$NETWORK" \
  --label holdline=203.0.113.50 \
  --label holdline-keep=yes        # leave this one out unless it must outlive its server
```

Labels can be set and removed while the machine runs. The address of new packets changes with them within a second or so, so the connections open at that moment end, as with any change of address. A machine that has an address keeps it, whoever else asks for it. `sudo holdline status` on any node says who has which address:

```
ADDRESS       MACHINE                   ON        CARRIED BY  OUTLIVES ITS SERVER
203.0.113.50  mch_f0910f0182db82ad2ed3  worker-0  ingress-0   yes, safe 0.4 s ago

       21311  left the machine
       36315  given to the machine
       17850  held until a point is safe
       16655  let go
         ...
```

To put it on a cluster of your own, with `vx`, `jq` and `ssh` on your side:

```sh
try/cluster/tools.sh          # Rust and the eBPF linker, for you alone; missing packages by sudo
PATH=$HOME/.cargo/bin:$PATH cargo build --release --locked
install/install.sh up --api 10.0.0.1 --key api-key --card eth1 --addresses 198.51.100.48/28
```

The addresses must be routed to your ingress nodes, or be free on the network of the card you name. The nodes talk to each other over UDP port 7477, next to virtax's own ports. `install/install.sh down` takes everything off again.

## What was broken, and what happened

Every fault is real: the power of a virtual server is cut with `SIGKILL`, a cable is pulled, an agent is killed. The trial only opens connections, breaks things and watches from outside. `sudo try/run.sh all` does all of it again.

| Trial | What is broken | With Holdline | virtax as it is |
|---|---|---|---|
| `moved` | The machine is moved live, then the server it came from loses power | 6 of 6 go on, longest silence 4.0 s | the move is fine; 0 of 6 are left once the old server is gone |
| | The node that carries the address is cut off from the cluster, though not from the outside | 6 of 6, 0.9 s | not on its way: the worker sends by itself |
| | The node that carries it next loses power | 6 of 6, 0.9 s | not on its way |
| `server_lost` | The server under the machine loses power | 6 of 6, 14.8 s | 0 of 6, the machine is gone |
| | The same with virtax's default wait of 30 s | 6 of 6, 30.1 and 24.3 s | 0 of 6, the machine is gone |
| `cut_off` | The server is cut off and runs on, so there are two copies until the cable is back | 6 of 6, 10.4 s; the old copy sends nothing | |
| `crowded` | The server is lost under a machine with 1,000 connections, 12 public ports, 20 labels and a second disk, while another machine waits for its address and a neighbour floods the server with connections, half of them in its name | 1,000 of 1,000, 14.5 s, against 15.7 s in the same company before the loss; all of it is there again | |
| `stalled` | virtax itself stops on the server and goes on later, while the machine and the agent beside it never stop | 6 of 6, 25.1 s; the old copy sends nothing | |
| `rough` | The agent is killed, the machine moved live, the next agent killed, its server lost, and the agent that rescues it killed half way, at four different moments | 6 of 6 every time, 18.8 s at worst | |
| `labels` | The labels are changed while it runs, and four machines take the same address in turn | nothing is lost, and nobody inherits a thing or takes the address back with an old label | |
| `first_packet` | Four machines send from their first instant | 0 of 1,212 packets under another address | |

Silence is the longest any connection had to wait. The figures are from the last run of each trial, and [`results/`](results) has all it said. Most of it after a lost server is virtax's own wait before it calls a server dead: 30 s unless you set `dead_after`. The trials set it to 10 s. For the row at 30 s the cluster was set up with `DEAD_AFTER=30 sudo -E try/run.sh up`.

`other_traffic` checks what is not a plain TCP connection. Each of these works from the machine's own address: UDP, UDP and ping in pieces, traceroute, a link on the way that takes only 1,200 bytes, names, neighbours on the same network, and a public port of virtax's. What the egress rules deny is still denied, and a stranger who tries the address finds nothing.

## What it costs

Measured on this same setup, where the servers are virtual machines inside a virtual machine, so take the ratios rather than the figures. What being kept costs was measured four times, and it swings.

| | virtax as it is | `holdline` | `holdline` and `holdline-keep`, under load |
|---|---|---|---|
| Round trip, median | 0.26 ms | 0.36 ms | |
| Round trip, slowest 1 in 100 | 0.76 ms | 1.12 ms | |
| One connection at full speed, in / out | 4.3 / 9.3 Gbit/s | 2.5 / 2.3 Gbit/s | |
| Answers next to a steady download, median | 1 to 3 ms | | 493 to 1,249 ms |
| The same, slowest 1 in 100 | 17 to 86 ms | | 1,095 to 3,173 ms |
| Memory writes by a program that never rests | 100 % | | 39 to 72 % |

An address of its own costs a trip through the tunnel. Being kept costs far more, because nothing leaves before a point that covers it is safe on another server. That is why it is a label of its own. Holdline takes a point as soon as something waits and the machine is at rest, and gives a machine that never rests four times as long to work as its last point took. It suits a worker that talks to a bank, not a database. The cluster has work with it too: a kept machine that is idle is one point taken and one removed every 2 s, a busy one as many as fit.

## What is new here

- **The connections a machine opens itself.** virtax keeps connections that come in through a move. Those that go out are tied to the worker they were opened on, and end with it. Holdline changes one address for one other and never a port, so no server has anything to remember, and any server can take over in the middle of a connection.
- **An address that belongs to the machine**, not to the server under it, and moves between ingress nodes by itself within a second.
- **Output that waits at the tap, before virtax sees it.** A kept machine's packets are let go only when a point that covers them is safe. That idea is Remus's (NSDI 2008). New is that it is made of virtax's own points, on an unmodified virtax, and holds for connections to servers that have never heard of virtax.
- **An ingress node that keeps what the far ends say** while a machine is away, and lets it out when the machine is back. TCP asks twice as rarely each time it gets no answer, so a connection that was silent for 30 s would otherwise stay silent for up to another 30.
- **A takeover that can be cut short.** The plan is written on the point itself, and sealed. `rough` kills the rescuing agent in the middle of its work, at five moments, and another finishes it, or leaves it when the owner has removed the copy meanwhile.

[How it works](docs/how-it-works.md) has the path of a packet, the rules that keep two copies from ever speaking at once, and what to leave free on your servers.

## What is in here

| | |
|---|---|
| [`programs/`](programs/src) | the eBPF programs, in Rust |
| [`agent/`](agent/src) | the agent on each node |
| [`maps/`](maps/src) | what both share |
| [`install/`](install) | puts it on a cluster, takes it off |
| [`try/`](try) | the cluster on one machine, and the trials |

`cargo test --release` runs the unit tests, without a cluster, on Linux with what `try/cluster/tools.sh` installs. As root and with `-- --include-ignored` it also runs the packet programs in the kernel, on made-up packets, and checks what comes out.

## License

The packet programs are under GPL-2.0-only, `maps/` under GPL-2.0-only or MIT, and everything else under Apache-2.0. The texts are in [`LICENSES`](LICENSES). Holdline uses virtax's Rust client (Apache-2.0) and its map definitions (GPL-2.0-only or MIT), and none of its source-available core.
