# How Holdline works

One program, `holdline`, runs on every worker and every ingress node, beside virtax. It reads what is wanted from virtax's API, loads its own packet programs next to virtax's, and writes the maps they read. virtax's own programs, services and files stay as its installer left them.

## An address of its own

virtax gives a machine a private address. What it sends to the outside leaves under its worker's address, and the worker remembers which connection is whose. That memory is why a connection is tied to the worker it was opened on: after a live move the old worker has to go on passing the packets.

Holdline swaps one address for one other address and never touches a port. Nothing about a connection has to be remembered, so there is nothing to lose with a server.

```mermaid
flowchart LR
  subgraph worker["worker"]
    M["machine<br/>10.96.0.2"] --> T["its tap<br/>virtax: own address only, egress rules, opened connections"]
    T --> L["leave<br/>wraps it"]
    E["enter<br/>only what the machine asked for"] --> T
  end
  subgraph ingress["ingress node that carries 203.0.113.50"]
    C["cross<br/>10.96.0.2 becomes 203.0.113.50"]
    D["door<br/>203.0.113.50 becomes 10.96.0.2"]
  end
  L -- "virtax's tunnel" --> C --> O(("the outside"))
  O --> D -- "virtax's tunnel" --> E
```

- **On the way out**, virtax's program at the machine's tap runs first, as always. It drops what does not come from the machine's own address, applies the egress rules and notes each connection the machine opens. Only what it lets through is marked for Holdline by one `nftables` rule and one routing rule, both in tables of Holdline's own. An address is never a way round an egress rule.
- **On the way in**, `door` turns the outside address back and sends the packet to the worker the machine is on now. `enter` gives it to the machine only if the machine asked for it: it belongs to a connection the machine opened, by virtax's own record of them, or it answers a ping of the machine's, or it is an error about a packet on one of these. Later pieces of a packet follow only a first piece that was let in. A stranger's packet ends there. A public port of virtax's on the same address keeps working.
- **ICMP errors** quote the packet they are about. The address inside the quote is turned as well, so that "too big" and "time exceeded" reach the program they are for.
- **Private networks** (`10.0.0.0/8` and the like, `beside` in the configuration) are left to virtax as before: they would not know the way back to a public address.

## Who carries an address

Every agent sends a signed beat to every other ten times a second. An ingress node that has not been heard for 500 ms is gone; it is back once it has been heard for 3 s, or at once if there is no other. If an agent was held up itself, on a server with too much to do, it takes that off the silence of the others. All agents work out by themselves, with the same sum over the names of the nodes that are there (rendezvous hashing), which one carries an address. When it changes, the new one announces the address to its network three times. The one before answers for the address only under a lease in the packet program's own map, which runs out by itself if its agent stops. An ingress node that hears nobody takes itself for the one cut off, and carries nothing.

With no node to carry an address, the packet is dropped and counted. A machine that has an address never sends under another. That holds from a server's boot on: virtax's worker is started after the agent has marked the machines it last knew of. And it holds for the address, too: what a neighbour on the wire or a machine on a network with a range of its own writes as its source is not sent on under it, because virtax has not handed it over.

A machine that has an address keeps it, whoever asks for it later and whichever was made first. The leading agent writes that on the machine, as a label sealed for this machine and this address, with the time (`holdline-has`), so every node gives the same answer, and one that has just joined as well. Of two such labels the newest is good, so one that was saved and put back takes nothing from anybody. If nobody has the address yet, the machine made first gets it. While a machine is being carried on, its address waits for the copy. `holdline status` says which machine was refused, and why.

## Outliving its server

An address stays when a server dies; the machine does not. The label `holdline-keep=yes` adds that. It is the method of Remus (Cully and others, NSDI 2008), made from virtax's points:

1. What the machine sends waits at its tap, in the kernel's `plug` queue.
2. When something waits, the agent ends an epoch and takes a point of the machine, memory and all.
3. Once the point is safe in the pool, what waited when the epoch ended is let go. The point before it is removed.

When to take the next point decides how fast such a machine is. After a point, the machine's memory is write-protected, and each page has to be copied when it is written to for the first time again. A machine that gets one point right after the other does nothing but copy pages: in the trials' cluster it got through less than a thousandth of its work. So the agent watches the machine's processors, which are threads on its server. Once all of them sleep, the machine has said what it had to say, and the point is taken at once: a quick answer stays quick. A machine that works on without a rest gets a point every 2 s. That is a fixed time and not a multiple of what a point takes: to copy its pages again costs such a machine up to half a second after each one, however quick the point was.

So everything anyone outside has ever seen of the machine is in a safe point. When its server is lost, the agent that leads the workers starts a copy from the newest one, with the same private address, disks, labels, public ports and host names. To the other end it is the same machine: whatever it had sent and nobody had seen, it sends again.

Two of a machine must never speak at once. The rules for that:

- The leading agent acts when virtax calls the worker dead **and** its beats have stopped. If they go on, it waits 15 s for the cluster to change its mind. An agent that has only just started leads nobody until it has listened.
- The lost machine is removed from the cluster **before** the point is chosen. From then on no new point of it can become safe, so nothing more can be let go there, even if its server lives on behind a broken cable. One that becomes ready after that does not count: before anything is let go, the agent asks whether the machine is still there and still on its server. A point that virtax itself has doubts about is not used, nor is one from an earlier stay on the lost server: the newest point of all must be one that was taken there, and a machine that comes to a server unheld has all its older points retired before the first is taken: no takeover may begin from them, and they are removed once a newer one is safe.
- A private address may go to another machine within a moment. So a held tap is named, and let go, only by what the cluster has answered since the tap was there. The agent hears of a new tap from the kernel and asks the cluster at once, so a machine that was moved does not wait for its turn. The tap of a machine that was kept until a moment ago is held before anyone has said whose it is.
- The packet program itself lets a kept machine speak only at a tap that has its queue. So a copy that has just arrived says nothing while no agent runs beside it.
- A held tap stays held for as long as it exists, and not only for as long as virtax's map names it: when virtax comes back on a server that was given up, it changes the map first and ends the old machine a moment later. A server that comes back finds that its machine is no longer its to keep, and what the old machine says is never let go.
- A takeover may be cut short. All that the copy needs is written on the point before the machine is removed, and any agent that finds such a point finishes the work. Each step can be done twice without harm. If the server is back by then with the machine still on it, the plan is thrown away instead.
- It also ends. That the copy is made is written down too, so a copy that its owner has removed since is not made again, and a public port or host name that was given back meanwhile is left alone.

### What the far ends say meanwhile

While the server is silent, the far end of each connection asks again and again, and waits twice as long each time: after half a minute it may not ask again for another half. So the ingress node keeps what they say, from 0.3 s after the last beat of the machine's worker on, or once that worker says that the machine's output has waited for a point for more than a second, as during a live move. That is soon enough for the last segment, which a far end that hears nothing sends once more after two round trips: with it, the far end learns at once what is missing. `door` puts a copy of what comes on a connection of a machine that is away into a queue on the node, for up to five minutes. Which connections those are the node knows from the machine's worker; what a stranger sends is not kept. Between the removal of the lost machine and the start of its copy the address stays the lost machine's in every agent's view, so nothing is let out to nobody. When the machine speaks again, the queue is let out through the same program, to wherever the machine is now. TCP answers what it gets, late or twice, with where it stands, and both ends go on at once.

A machine that began to be kept again without any of this, because its agent was replaced for example, is given one empty segment per connection, outside any window, as if from the far end. TCP answers that with where it stands as well (RFC 9293, 3.10.7.4). The answer is the machine's own, and it waits and leaves like all it sends.

### Which connections there are

The connections live in the machine's memory, but virtax's record of what the machine opened lives on the worker, and is lost with it. So `hold` notes each connection at the tap before its first packet has left, and when it has ended. Only what bears the machine's own address is noted, and each machine has a share of the notes, so no machine can push another's out. One that opens more than its share forgets its own quietest. The worker tells the other agents which ones are open, as a whole, each time that changes and once a second. The agents keep the list on disk, and the worker the copy starts on gives it to virtax before the copy's first packet comes.

### A plan that others can finish

Before the machine is removed, its name, labels, tags, public ports and host names are written on the point, over as many labels as it takes (virtax allows 255 characters in each). A label can be written by anyone the cluster lets label things, so the plan is sealed with a key made from the one the agents share, and so is the label that says whose copy a machine is. A plan without a good seal is not one. If a machine has more to it than the labels of a point can hold, the agent keeps the plan in its own memory and says so in its log.

## What it asks of your cluster

- **Time.** virtax calls a worker dead `dead_after` after its last report, 30 s unless the cluster says otherwise, and workers report every 10 s. That wait is most of the silence when a server dies. Clocks more than 30 s apart are reported in the log: a beat from too long ago is not believed.
- **Work done by a kept machine.** With 1,000 connections, each speaking again a second after its last answer, a kept machine made about 100 exchanges a second in the trials' cluster, and one as virtax starts it 160 to 260, with its one processor full. Beside a neighbour that fills the rest of the server it was fewer still, on some of GitHub's computers 20 to 45. Each connection waits longer for that.
- **Live moves of a kept machine.** virtax takes no points of a machine while it moves it. So what the machine sends waits until it has arrived: mostly 2 to 3.5 s in the trials' cluster, and as long as the move takes. A machine with only an address of its own is not held, and moves as it does without Holdline.
- **Memory.** Each point is one more layer of the copy's memory. virtax counts a layer as at least 64 MiB and merges them past 32, so leave the machine's memory and 2 GiB more free on the server that is to take it over. What waits at a kept machine's tap is 64 MiB and 65,536 packets at most from one point to the next, and the same again while a point is being made safe. An ingress node keeps as much for machines that are away, all of them together. Past that, packets are dropped and counted.
- **One loss at a time.** A copy is safe again once its own first point is, a moment after it starts. Until then there is no newer point than the one it started from.
- **Work for virtax.** Each agent asks the API for the nodes, networks, machines and points once a second, and at once when a machine comes to its server. A kept machine that is idle is one point taken and one removed every 2 s; one that is busy is a round as often as the pacing above allows. Each round is a few writes to the cluster's log.
- **One setting of the kernel.** What a point lets go comes at once, and the kernel drops what is more than `net.core.netdev_max_backlog` packets for one processor, 1,000 by default. The agent raises that to 131,072 on each node, and `install.sh down` sets it back.
- **More room at a kept machine's tap.** What was let go together is answered together, and a tap takes 1,000 packets at once. With a thousand connections some answers were lost there, and TCP waits longer after each loss. A tap that is held takes 16,384, and gets its own length back when it is held no more.
- **A port.** The agents talk over UDP port 7477, on the network between the nodes. What they say is signed, not encrypted.
- **Labels.** Holdline writes two on a machine, `holdline-has` and, on a copy, `holdline-carried`. virtax replaces a machine's labels as a whole, so if you change a machine's labels in the same few milliseconds in which it first gets its address, look at them again.
- **One net device.** The address is that of the machine's first net device, which must be on a network of the cluster's own addresses, not one with a range of its own. A machine with more than one device, or with more than 62 labels of yours, has its address but does not outlive its server, and `holdline status` says why.
- **Disks.** The copy gets disks of its own, made from the point. Those of the lost machine stay for you to look at and remove, as virtax leaves them.
- **Trust.** Every agent needs an API key to follow the cluster and the leading one to carry a machine on, so there is one on each node, in a file only root can read. Whoever may label a machine may ask for any free address in the block you gave Holdline. Beats and lists are signed with a key the installer makes, and an old one played back is not believed: none that is older than the last one heard, or than 30 s where none was heard yet. That key and the API key are the same on every node, so whoever is root on one node can speak for all of them.

## The code

| | |
|---|---|
| [`programs/src`](../programs/src) | the packet programs, tested in [`packets.rs`](../agent/src/packets.rs): `worker.rs` (leave, enter), `door.rs` (cross, door, again), `hold.rs` (hold, let go), `packet.rs` (one address for another, with every checksum) |
| [`maps/src`](../maps/src) | what the programs and the agent share |
| [`agent/src/run.rs`](../agent/src/run.rs), [`follow.rs`](../agent/src/follow.rs), [`node.rs`](../agent/src/node.rs), [`ingress.rs`](../agent/src/ingress.rs) | the agent's rounds, what it hears from the cluster, what it does on a worker, and what on an ingress node |
| [`agent/src/view.rs`](../agent/src/view.rs) | who has which address, and what a worker does with a kept machine's tap (`stand`) |
| [`agent/src/keep.rs`](../agent/src/keep.rs), [`pulse.rs`](../agent/src/pulse.rs), [`queue.rs`](../agent/src/queue.rs) | points, over and over; whether the machine rests; the queues |
| [`agent/src/takeover.rs`](../agent/src/takeover.rs), [`seal.rs`](../agent/src/seal.rs), [`wake.rs`](../agent/src/wake.rs) | carrying a machine on, in steps that anyone can finish; the seal on what is written for it; stirring its connections |
| [`agent/src/beats.rs`](../agent/src/beats.rs), [`flows.rs`](../agent/src/flows.rs) | who lives, who carries what, and which connections are open |
