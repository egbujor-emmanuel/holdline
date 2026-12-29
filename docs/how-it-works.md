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
- **On the way in**, `door` turns the outside address back and sends the packet to the worker the machine is on now. `enter` gives it to the machine only if it belongs to a connection the machine opened, by virtax's own record of them, or is the answer to a ping or an error about something it sent. A stranger's packet ends there. A public port of virtax's on the same address keeps working.
- **ICMP errors** quote the packet they are about. The address inside the quote is turned as well, so that "too big" and "time exceeded" reach the program they are for.
- **Private networks** (`10.0.0.0/8` and the like, `beside` in the configuration) are left to virtax as before: they would not know the way back to a public address.

## Who carries an address

Every agent sends a signed beat to every other ten times a second. An ingress node that has not been heard for 500 ms is gone; it is back once it has been heard for 3 s. All agents work out by themselves, with the same sum over the names of the nodes that are there (rendezvous hashing), which one carries an address. When it changes, the new one announces the address to its network three times. The one before answers for the address only under a lease in the packet program's own map, which runs out by itself if its agent stops.

With no node to carry an address, the packet is dropped and counted. It never leaves under another address.

## Outliving its server

An address stays when a server dies; the machine does not. The label `holdline-keep=yes` adds that. It is the method of Remus (Cully and others, NSDI 2008), made from virtax's points:

1. What the machine sends waits at its tap, in the kernel's `plug` queue.
2. When something waits, the agent ends an epoch and takes a point of the machine, memory and all.
3. Once the point is safe in the pool, what waited when the epoch ended is let go. The point before it is removed.

So everything anyone outside has ever seen of the machine is in a safe point. When its server is lost, the agent that leads the workers starts a copy from the newest one, with the same private address, disks, labels, public ports and host names. To the other end it is the same machine: whatever it had sent and nobody had seen, it sends again.

Two of a machine must never speak at once. The rules for that:

- The leading agent acts when virtax calls the worker dead **and** its beats have stopped. If they go on, it waits 15 s for the cluster to change its mind.
- The lost machine is removed from the cluster **before** the point is chosen. From then on no new point of it can become safe, so nothing more can be let go there, even if its server lives on behind a broken cable.
- A private address may go to another machine within a moment. So a held tap is named, and let go, only by what the cluster has answered since the tap was there. The agent hears of a new tap from the kernel and asks the cluster at once, so a machine that was moved does not wait for its turn.
- A held tap stays held for as long as it exists. A server that comes back finds that its machine is no longer its to keep, and what the old machine says is never let go.
- A server may come back before the machine is removed. The takeover is then called off, and the plan with it.
- A takeover may be cut short too. All that the copy needs is written on the point before the machine is removed, and any agent that finds such a point finishes the work. Each step can be done twice without harm.

While the server is silent, the other end of each connection asks again and again, and waits twice as long each time: after half a minute it may not ask again for another half. Two things keep the machine from sitting there unheard once it is back:

- The ingress node that carries the address answers what it cannot deliver as a router does, with "host unreachable". TCP then does not double its wait (RFC 6069). The kernel writes these messages and limits how many.
- Once the copy's first point is safe, the agent gives it one pair of empty segments per connection, outside any window, as if from the far end. TCP answers such a segment with where it stands (RFC 9293, 3.10.7.4). The answer is the machine's own, and the far end goes on when it hears it.

The connections themselves live in the machine's memory. virtax's record of them lives on the worker, so the agents pass that record on in their beats, keep it on disk, and give it to the worker the copy starts on.

## What it asks of the servers

- **Time.** virtax calls a worker dead `dead_after` after its last report, 30 s unless the cluster says otherwise, and workers report every 10 s. That wait is most of the silence when a server dies.
- **Memory.** Each point is one more layer of the copy's memory. virtax counts a layer as at least 64 MiB and merges them past 32, so leave the machine's memory and 2 GiB more free on the server that is to take it over.

## The code

| | |
|---|---|
| [`programs/src`](../programs/src) | the packet programs: `worker.rs` (leave, enter), `door.rs` (cross, door), `hold.rs` (hold, let go), `packet.rs` (one address for another, with every checksum) |
| [`maps/src`](../maps/src) | what the programs and the agent share |
| [`agent/src/run.rs`](../agent/src/run.rs), [`follow.rs`](../agent/src/follow.rs), [`node.rs`](../agent/src/node.rs) | the agent's rounds, what it hears from the cluster, and what it does on its own node |
| [`agent/src/view.rs`](../agent/src/view.rs) | who has which address, and what a worker does with a kept machine's tap (`stand`) |
| [`agent/src/keep.rs`](../agent/src/keep.rs), [`queue.rs`](../agent/src/queue.rs) | points, over and over, and the queue |
| [`agent/src/takeover.rs`](../agent/src/takeover.rs), [`wake.rs`](../agent/src/wake.rs) | carrying a machine on, in steps that anyone can finish, and stirring its connections |
| [`agent/src/beats.rs`](../agent/src/beats.rs), [`flows.rs`](../agent/src/flows.rs) | who lives, who carries what, and which connections are open |
