# Holdline

[![trials](https://github.com/egbujor-emmanuel/holdline/actions/workflows/trials.yml/badge.svg)](https://github.com/egbujor-emmanuel/holdline/actions/workflows/trials.yml)
[![virtax 0.1.26 and 0.1.27, not patched](https://img.shields.io/badge/virtax-0.1.26_and_0.1.27%2C_not_patched-10263f)](https://github.com/boxd-sh/virtax)
[![licences](https://img.shields.io/badge/licences-Apache--2.0_and_GPL--2.0-10263f)](#licences)

**Holdline keeps a virtual machine's connections to the outside open, even when its server fails.**

[![Two machines on one server, each with six open connections. The server loses power. The plain machine's six lines are dead. The other's are held for 8.4 seconds, until its copy on the second server goes on with all six, under the same address](docs/images/play.gif)](#check-it-yourself)

Many programs stay connected to something outside for hours or days: a payment service, a chat system, a live feed of data. When their server fails, those connections are lost. The program can be started again on another server, but there it has a different address, and a service that only accepts known addresses turns it away.

Holdline solves both for machines on [virtax](https://github.com/boxd-sh/virtax). Each machine gets its own fixed outside address, and the connections it has opened carry on when it is moved to another server or when the server it came from fails. With a second label they also carry on when its own server fails. You install Holdline beside virtax and add the labels. virtax is not patched, and nothing changes inside your machine.

**The power was cut 158 times more, and every time all six connections went on**, while plain virtax beside it lost all six. 160 were begun, ten in a row on each of 16 of GitHub's computers; in the other 2 a machine never started, so there was nothing to cut. [What happened there](#measured), [the logs](results/in_a_row).

| Start here | What it is |
|---|---|
| **[Watch the film](https://github.com/egbujor-emmanuel/holdline/releases/tag/film)** | 2 minutes 44 seconds: the problem, how it is solved, how you use it, and the power cut for real |
| **[Watch it on GitHub's own machines](https://github.com/egbujor-emmanuel/holdline/actions/runs/52632958402)** | Every trial below, three times over, each from an empty computer: five servers, virtax by its own installer, and the power cut for real |
| **[Five-minute tour](JUDGES.md)** | What to run and what it shows, minute by minute |
| **[Check it yourself](#check-it-yourself)** | One command makes the servers, one cuts the power |
| **[How it works](docs/how-it-works.md)** | The path of a packet, and the rules that keep two copies from ever speaking at once |
| **[Every result, unedited](results)** | 116 logs, with what the agents wrote meanwhile |
| **Two faults found in virtax** | Building this turned up both, and virtax's developers have confirmed them and are fixing them: [a wait of 30 seconds](https://github.com/boxd-sh/virtax/issues/3107) and [a snapshot that is never ready](https://github.com/boxd-sh/virtax/issues/3108) |

[![Demo film, 2 minutes 44 seconds](docs/images/film.png)](https://github.com/egbujor-emmanuel/holdline/releases/download/film/holdline.mp4)

## Check it yourself

**On GitHub, with nothing to install.** Fork this, open Actions, then "trials", then "Run workflow". About a quarter of an hour, on GitHub's computers. If a trial ends at its first step, GitHub gave it an AMD computer, where machines of plain virtax too now and then freeze or crash as they are moved: choose "Re-run failed jobs" and it gets another.

**On your machine:** x86-64, Ubuntu 24.04, `/dev/kvm`, 4 cores, 16 GB of memory and 60 GB of disk. A cloud machine with nested virtualization will do. No accounts, keys or addresses: the outside is a network on the same machine.

```sh
git clone https://github.com/egbujor-emmanuel/holdline && cd holdline
sudo try/run.sh up            # five virtual machines, virtax by its own installer, Holdline on top
sudo try/run.sh server_lost   # under a minute: cut the power of a server with open connections on it
sudo try/run.sh all           # every trial below, a line for each
sudo try/run.sh down          # stop it all and take its networks down
```

`server_lost` starts two machines side by side. `own` has the two labels, `shared` is virtax as it is. Each opens six connections to a server outside, once and never again, and checks every byte. This is one of the runs above:

```
  16.27 12 of 12 connections open, from own, shared
  23.27 before                                own     6 of 6 connections go on, longest silence  0.91 s (tick 0.91, load 0.52), seen from 203.0.113.50
  23.27 before                                shared  6 of 6 connections go on, longest silence  0.08 s (tick 0.08, load 0.06), seen from 10.77.0.20
  23.28 worker-0 loses power, with both machines on it
  29.76 the cluster says worker-0 is dead
  31.77 from the cut until all answer again   own     6 of 6 connections go on, longest silence  8.39 s (tick 8.38, load 8.39), seen from 203.0.113.50
  31.77 from the cut until all answer again   shared  0 of 6 connections go on, longest silence  8.49 s (tick 8.49, load 8.49), seen from 10.77.0.20
  31.78 this one, a tick, has been still for 8.5 s; what TCP here says of it:
  31.79 this one, a tick, has been still for 8.5 s; what TCP here says of it:
  31.80 this one, a tick, has been still for 8.5 s; what TCP here says of it:
  31.80 this one, a load, has been still for 8.5 s; what TCP here says of it:
  31.81 this one, a load, has been still for 8.5 s; what TCP here says of it:
  31.81 this one, a tick, has been still for 8.5 s; what TCP here says of it:
  32.63 the ingress nodes kept 23 and 0 packets for own while it was away
  38.63 after it                              own     6 of 6 connections go on, longest silence  0.79 s (tick 0.79, load 0.48), seen from 203.0.113.50
  38.63 after it                              shared  0 of 6 connections go on, longest silence  6.00 s (tick 6.00, load 6.00), seen from 10.77.0.20
  38.63 this one, a tick, has been still for 15.4 s; what TCP here says of it:
  38.64 this one, a tick, has been still for 15.4 s; what TCP here says of it:
  38.65 this one, a tick, has been still for 15.4 s; what TCP here says of it:
  38.65 this one, a load, has been still for 15.4 s; what TCP here says of it:
  38.66 this one, a load, has been still for 15.4 s; what TCP here says of it:
  38.66 this one, a tick, has been still for 15.4 s; what TCP here says of it:
  39.06 SERVER LOST PASSED own held: True; virtax as it is broke: True
```

## Measured

Every fault is real: the power of a virtual server is cut with `SIGKILL`, a cable is pulled, virtax or an agent is stopped. The trial only opens connections, breaks things and watches from outside.

[![A chart. Every fault, 3 runs of each. In every run all six connections went on. The longest silence was 26.1 seconds. Without Holdline none are left once the server is lost](docs/images/runs.png)](results)

| What is broken | With Holdline | virtax as it is | Logs |
|---|---|---|---|
| The machine is moved live, then the server it came from loses power | 6 of 6 go on, 1.1 to 1.4 s | the move is fine; 0 of 6 are left once the old server is gone | [1](results/moved-1.log) [2](results/moved-2.log) [3](results/moved-3.log) |
| Then the node that carries its address is cut off from the cluster, though not from the outside | 6 of 6, 0.9 s | not on its way: the worker sends by itself |  |
| Then the node that carries it next loses power | 6 of 6, 0.9 s | not on its way |  |
| A machine that is kept is moved live to the other server and back, twelve times in a row, and then loses the server it is on | 6 of 6 every time, at most 2.5 to 2.7 s for a move, 7.4 to 8.3 s for the loss |  | [1](results/to_and_fro-1.log) [2](results/to_and_fro-2.log) [3](results/to_and_fro-3.log) |
| virtax calls a live move off after it has turned the packets to the other server. Then the server the machine stayed on loses power | 6 of 6, 4.0 to 5.2 s for the move, 4.2 to 11.3 s for the loss |  | [1](results/final/called_off-1.log) [2](results/final/called_off-2.log) [3](results/final/called_off-3.log) |
| The server under the machine loses power | 6 of 6, 4.0 to 8.4 s | 0 of 6, the machine is gone | [1](results/server_lost-1.log) [2](results/server_lost-2.log) [3](results/server_lost-3.log) |
| The server is cut off and runs on, so there are two of the machine until the cable is back | 6 of 6, 4.4 to 12.2 s; the old one sends nothing |  | [1](results/cut_off-1.log) [2](results/cut_off-2.log) [3](results/cut_off-3.log) |
| virtax itself stops on the server and goes on later, while the machine and the agent beside it never stop | 6 of 6, 20.7 to 26.1 s; the old one sends nothing |  | [1](results/stalled-1.log) [2](results/stalled-2.log) [3](results/stalled-3.log) |
| The server is lost under a machine with 200 connections that each speak every 10 s, 12 public ports, 20 labels and a second disk. Another machine waits for its address, and a neighbour floods the server with connections, half of them in its name | 200 of 200, 16.3 to 17.6 s with the 10 s each is quiet by itself, against 11.5 to 13.5 s before the loss; all of it is there again |  | [1](results/crowded-1.log) [2](results/crowded-2.log) [3](results/crowded-3.log) |
| The agent is killed, the machine moved live, the next agent killed, its server lost, and the agent that rescues it killed half way, at four different moments | 6 of 6 every time, 14.3 to 21.6 s |  | planned: [1](results/rough-planned-1.log) [2](results/rough-planned-2.log) [3](results/rough-planned-3.log)<br> stopped: [1](results/rough-stopped-1.log) [2](results/rough-stopped-2.log) [3](results/rough-stopped-3.log)<br> removed: [1](results/rough-removed-1.log) [2](results/rough-removed-2.log) [3](results/rough-removed-3.log)<br> queued: [1](results/rough-queued-1.log) [2](results/rough-queued-2.log) [3](results/rough-queued-3.log) |
| The same, but the owner removes the copy at that moment | no other is made, and nothing is left over |  | [1](results/rough-copied-1.log) [2](results/rough-copied-2.log) [3](results/rough-copied-3.log) |
| The labels are changed while it runs, and other machines ask for its address, one of them with an old label it has saved | nothing is lost, and nobody takes the address |  | [1](results/labels-1.log) [2](results/labels-2.log) [3](results/labels-3.log) |
| Machines send from their first instant | 0 of 3,710 packets under another address |  | [1](results/first_packet-1.log) [2](results/first_packet-2.log) [3](results/first_packet-3.log) |

Silence is the longest any connection had to wait, over three runs of each. Most of it after a lost server is virtax's own wait before it calls a server dead: 30 s unless you set `dead_after`. The trials set it to 10 s. Four connections in six carry a number and its echo. Two are downloads, and one of those goes on when the machine has acknowledged more of it.
The table is from one run, and its row on a move called off is from a later one. After the first, the code was reviewed once more and corrected, and every trial was run another three times on the code as it is now: all 45 passed, and `speed` and `cost` were measured again ([the run](https://github.com/egbujor-emmanuel/holdline/actions/runs/52710527598), [the logs](results/final)). So did all 15, once each, on virtax 0.1.27 ([the run](https://github.com/egbujor-emmanuel/holdline/actions/runs/52710688320), [the logs](results/virtax-0.1.27)).

A server that loses power, `server_lost`, was also begun 160 times more, ten in a row on each of 16 computers ([one run](https://github.com/egbujor-emmanuel/holdline/actions/runs/52647588860), [another](https://github.com/egbujor-emmanuel/holdline/actions/runs/52654302366), [the logs](results/in_a_row)). In 158 the power was cut, and all six connections went on every time, after 2.5 to 13.6 s, half of the times within 6.0 s. In the other 2, one of the machines never got its connections open, so no power was cut. One log says why: the program in the machine that was to be kept crashed as it started. Plain machines do that as well: on servers that had just come back from a power cut, 3 of 240 without a label crashed in the same way, and none of 120 with Holdline's ([the logs](results/starts)).

`other_traffic` checks what is not a plain TCP connection. Each of these works from the machine's own address: UDP, UDP and ping in pieces, traceroute, a link on the way that takes only 1,200 bytes, names, neighbours on the same network, and a public port of virtax's. What the egress rules deny is still denied, and a stranger who tries the address finds nothing.

## Use it

```sh
vx machine create "$DISK" --name payments --net "eth0=$NETWORK" \
  --label holdline=203.0.113.50 \
  --label holdline-keep=yes        # leave this one out unless it must outlive its server
```

Labels can be set and removed while the machine runs. New packets take the new address within a second or so, and the connections open at that moment end, as with any change of address. A machine that has an address keeps it, whoever else asks for it. `sudo holdline status` on any node says who has which:

```
ADDRESS       MACHINE                   ON        CARRIED BY  OUTLIVES ITS SERVER
203.0.113.50  mch_77037e6fc34456d912d9  worker-0  ingress-0   yes, safe 0.5 s ago

        3196  left the machine
        8089  given to the machine
        3250  held until a point is safe
        3196  let go
         ...
```

To put it on a cluster of your own, with `vx`, `jq` and `ssh` on your side:

```sh
try/cluster/tools.sh          # Rust and the eBPF linker, for you alone; missing packages by sudo
PATH=$HOME/.cargo/bin:$PATH cargo build --release --locked
install/install.sh up --api 10.0.0.1 --key api-key --card eth1 --addresses 198.51.100.48/28
```

The addresses must be routed to your ingress nodes, or be free on the network of the card you name. The nodes talk to each other over UDP port 7477, next to virtax's own ports. `install/install.sh down` takes everything off again.

## How it works

![Three steps. What the machine sends waits at its server's edge. virtax saves a snapshot that remembers it, and only then does it go out. When the server is lost, a copy starts from that snapshot, so it knows everything the far side has ever heard](docs/images/how.png)

1. **One address for one other.** eBPF programs beside virtax's own swap the machine's private address for its outside one, and never touch a port. No server has anything to remember about a connection, so none can lose it.
2. **Nothing leaves before it is safe.** What a kept machine sends waits at its tap, before virtax sees it, in the kernel's `plug` queue. When something waits, the agent takes a virtax point, memory and all. Once that is safe in the pool, what waited is let go.
3. **The server is lost.** The leading agent writes a sealed plan on the newest point, removes the machine, and starts a copy from that point with the same private address, disks, labels, public ports and host names.
4. **The line is held meanwhile.** The ingress node keeps what the far ends say, and gives it to the copy. TCP asks twice as rarely each time it gets no answer, so without that a connection silent for 30 s could stay silent for another 30.
5. **Any agent can finish.** If the one that rescues is killed half way, the next finds the plan on the point and goes on.

<details><summary>The path of a packet</summary>

```mermaid
flowchart LR
  subgraph worker["worker"]
    M["machine"] --> T["its tap: hold, then virtax's own rules"]
    T --> L["leave: wraps it"]
    E["enter: only what the machine asked for"] --> T
  end
  subgraph ingress["ingress node that carries the address"]
    C["cross: private becomes outside"]
    D["door: outside becomes private"]
  end
  L -- "virtax's tunnel" --> C --> O(("the outside"))
  O --> D -- "virtax's tunnel" --> E
```

</details>

## Every part of virtax it uses

| Part | What it does here | Code |
|---|---|---|
| Points | What a copy starts from. Taken over and over, and nothing is let go before one that covers it is safe | [keep.rs](agent/src/keep.rs) |
| Machines from a point | The copy, with the very address, disks and labels it had | [takeover.rs](agent/src/takeover.rs) |
| Labels | How you ask for an address. How the agents write down, sealed, who has one and how a rescue goes on | [seal.rs](agent/src/seal.rs), [cluster.rs](agent/src/cluster.rs) |
| Public ports and host names | Lead to the copy once it is made | [takeover.rs](agent/src/takeover.rs) |
| The health of its nodes | A server is lost when virtax says so and its agent is not heard either | [follow.rs](agent/src/follow.rs) |
| Six of its packet maps | Where each machine is, which connections it opened, which ports are public. Checked against the running node before anything is loaded | [maps.rs](programs/src/maps.rs), [programs.rs](agent/src/programs.rs) |
| Its tunnel | Carries packets between a worker and the ingress node, as kinds virtax does not use | [wrap.rs](programs/src/wrap.rs) |
| Its egress rules | Run first and decide, as always. An address is never a way round one | [worker.rs](programs/src/worker.rs) |
| Live moves | A machine that arrives is known before it comes, and its connections need the old server no more | [node.rs](agent/src/node.rs) |

## Why two copies never both speak

A server may be cut off and run on, with the old machine on it. If both spoke under one address, every connection would break.

- The lost machine is removed from the cluster **before** the point for its copy is chosen. From then on no new point of it can become safe, so nothing more of it is let go, even behind a broken cable.
- What the old machine says is held for as long as its tap exists, not for as long as virtax's map names it.
- The newest point of all is used, or none.

`cut_off` watches this from inside the server that is cut off, ten times a second: in the first run it held 450 packets a second after the cut and 462 at its end, and had let go 428 from first to last. `stalled` does the same while virtax itself hangs and comes back.

## What it costs

Measured where the servers are virtual machines inside a virtual machine, so take the ratios rather than the figures.

| | virtax as it is | `holdline` | `holdline` and `holdline-keep`, under load |
|---|---|---|---|
| Round trip, median | 0.25 to 0.38 ms | 0.43 to 0.85 ms | |
| Round trip, slowest 1 in 100 | 1.01 to 2.31 ms | 1.26 to 5.10 ms | |
| One connection at full speed, in | 3.3 to 4.0 Gbit/s | 2.2 to 3.1 Gbit/s | |
| One connection at full speed, out | 2.0 to 2.8 Gbit/s | 1.8 to 2.7 Gbit/s | |
| Answers next to a steady download, median | 3 to 6 ms | | 531 to 562 ms |
| The same, slowest 1 in 100 | 36 to 83 ms | | 834 to 1,110 ms |
| Memory writes by a program that never rests | 100 % | | 52 to 61 % |

An address of its own costs a trip through the tunnel. Being kept costs far more, which is why it is a label of its own. A quick answer waits for one point, and a machine that never rests has a point every 2 s. It suits a program that sends a little at a time, not a busy database. The cluster has work with it too: a kept machine that is idle is one point taken and one removed every 2 s.

## What is new here

- **The connections a machine opens itself.** virtax keeps connections that come in through a move. Those that go out are tied to the server they were opened on, and end with it.
- **An address that belongs to the machine**, not to the server under it, and moves between ingress nodes by itself within a second.
- **Output that waits, made of virtax's own points.** The idea is that of Remus (Cully and others, NSDI 2008). New is that it runs beside an unmodified virtax, and holds for connections to servers that have never heard of virtax.
- **An ingress node that keeps what the far ends say** while a machine is away.
- **A rescue that can be cut short** at any of five moments, and is finished by whoever comes next, or left alone when the owner has removed the copy meanwhile.

## For judges

| What is judged | Where to see it |
|---|---|
| What it does with virtax | [Every part of virtax it uses](#every-part-of-virtax-it-uses), beside a virtax that is not patched, and two faults in it, [one](https://github.com/boxd-sh/virtax/issues/3107) and [two](https://github.com/boxd-sh/virtax/issues/3108), that its developers have confirmed |
| How hard the problem is | [Why two copies never both speak](#why-two-copies-never-both-speak), and [how it works](docs/how-it-works.md) in full |
| How well it is built | [42 runs on GitHub's machines](https://github.com/egbujor-emmanuel/holdline/actions/runs/52632958402), 78 tests of which nine run the packet programs in the kernel, and [every log](results) |

## Where things are

| Folder | What it holds |
|---|---|
| [programs](programs/src) | The packet programs, in Rust |
| [agent](agent/src) | The agent on each node |
| [maps](maps/src) | What both share |
| [install](install) | Puts it on a cluster, takes it off |
| [try](try) | The five servers on one machine, and the trials |
| [results](results) | What the trials said |

`cargo test --release` runs the unit tests, without a cluster, on Linux with what `try/cluster/tools.sh` installs. As root and with `-- --include-ignored` it also runs the packet programs in the kernel, on made-up packets, and checks what comes out.

## Licences

The packet programs are under GPL-2.0-only, `maps/` under GPL-2.0-only or MIT, and everything else under Apache-2.0. The texts are in [`LICENSES`](LICENSES). Holdline uses virtax's Rust client (Apache-2.0) and its map definitions (GPL-2.0-only or MIT), and none of its source-available core.
