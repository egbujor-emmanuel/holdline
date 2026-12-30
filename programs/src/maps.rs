//! This project's own maps, and the maps of virtax's it reads, by the names
//! and layouts virtax pins them under. The agent checks each one's layout
//! against the running node before it loads the programs.

use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::{__sk_buff, BPF_F_NO_PREALLOC};
use aya_ebpf::helpers::bpf_ktime_get_ns;
use aya_ebpf::macros::map;
use aya_ebpf::maps::{Array, HashMap, LruHashMap, PerCpuArray};
use aya_ebpf::programs::TcContext;
use holdline_maps::{
    Address, Asked, Held, MOST_ADDRESSES, MOST_ASKED, MOST_TALKS, MOST_WAITING, Node, Owned, Talk,
    count, ending,
};
use virtax_network_maps::place;
use virtax_network_maps::{Config, FlowKey, Host, Left, Net, PortKey, Public, most};

#[map(name = "HL_MACHINES")]
static MACHINES: HashMap<Address, Owned> = HashMap::pinned(MOST_ADDRESSES, BPF_F_NO_PREALLOC);
#[map(name = "HL_ADDRESSES")]
static ADDRESSES: HashMap<Address, Held> = HashMap::pinned(MOST_ADDRESSES, BPF_F_NO_PREALLOC);
#[map(name = "HL_JOINED")]
static JOINED: HashMap<u32, u32> = HashMap::pinned(MOST_ADDRESSES, BPF_F_NO_PREALLOC);
/// When a packet of a kept machine was last put to wait, by its queue.
#[map(name = "HL_WAITED")]
static WAITED: HashMap<u32, u64> = HashMap::pinned(MOST_ADDRESSES, BPF_F_NO_PREALLOC);
/// How many packets were put to wait in each queue since a point was last safe.
#[map(name = "HL_WAITING")]
static WAITING: HashMap<u32, u32> = HashMap::pinned(MOST_ADDRESSES, BPF_F_NO_PREALLOC);
#[map(name = "HL_NODE")]
static NODE: Array<Node> = Array::pinned(1, 0);
#[map(name = "HL_COUNTS")]
static COUNTS: PerCpuArray<u64> = PerCpuArray::pinned(count::MOST, 0);

/// The connections of the machines kept here, noted as they leave the machine.
/// Each machine has its share, so that none can push out another's.
#[map(name = "HL_TALKS")]
static TALKS: HashMap<FlowKey, Talk> = HashMap::pinned(MOST_TALKS, BPF_F_NO_PREALLOC);
#[map(name = "HL_ROOM")]
static ROOM: HashMap<Address, u32> = HashMap::pinned(MOST_ADDRESSES, BPF_F_NO_PREALLOC);
#[map(name = "HL_ASKED")]
static ASKED: LruHashMap<Asked, u64> = LruHashMap::pinned(MOST_ASKED, 0);

#[map(name = "VIRTAX_CONFIG")]
static CONFIG: Array<Config> = Array::pinned(1, 0);
#[map(name = "VIRTAX_NETS")]
static NETS: HashMap<Address, Net> = HashMap::pinned(most::NETS, 0);
#[map(name = "VIRTAX_UNDER")]
static UNDERLAYS: HashMap<Address, Host> = HashMap::pinned(most::HOSTS, 0);
#[map(name = "VIRTAX_OPENED")]
static OPENED: LruHashMap<FlowKey, u64> = LruHashMap::pinned(most::FLOWS, 0);
#[map(name = "VIRTAX_LEFT")]
static LEFT: LruHashMap<FlowKey, Left> = LruHashMap::pinned(most::LEFT, 0);
#[map(name = "VIRTAX_PUBLIC")]
static PUBLIC: HashMap<PortKey, Public> = HashMap::pinned(most::PORTS, 0);

/// The device this packet is at.
fn here(ctx: &TcContext) -> u32 {
    // SAFETY: the context is the program's own skb, whose ifindex a classifier may read.
    unsafe { (*ctx.as_ptr().cast::<__sk_buff>()).ifindex }
}

/// Whether `machine` is the one whose tap this packet is at.
pub fn is_at_its_tap(ctx: &TcContext, machine: Address) -> bool {
    net(machine).is_some_and(|net| net.kind == place::HERE && net.place == here(ctx))
}

/// Whether `machine` is at a tap here that no queue is joined to.
pub fn is_at_a_bare_tap(machine: Address) -> bool {
    // SAFETY: as in owned.
    net(machine)
        .is_some_and(|net| net.kind == place::HERE && unsafe { JOINED.get(&net.place) }.is_none())
}

/// Whether `machine` is here at another tap than this one.
pub fn is_at_another_tap(machine: Address, tap: u32) -> bool {
    net(machine).is_some_and(|net| net.kind == place::HERE && net.place != tap)
}

/// The device joined to the one this packet is at: a kept machine's queue by
/// its tap, and its tap by the queue's other end.
pub fn other_end(ctx: &TcContext) -> Option<u32> {
    let index = here(ctx);
    // SAFETY: as in owned.
    unsafe { JOINED.get(&index).copied() }
}

/// Notes that a packet goes to wait in `queue`, for the agent to see. A time
/// and not a count: of two packets at once either may write last, and the
/// agent sees a change all the same.
pub fn waits(queue: u32) {
    if let Some(at) = WAITED.get_ptr_mut(&queue) {
        // SAFETY: the pointer is valid for the program's run, and the value
        // is written whole.
        unsafe { at.write_volatile(now()) };
    }
}

/// Takes a place in `queue`, if there is one. Of two packets at once one may
/// not be counted: this bounds the memory, and need not be exact.
pub fn has_place(queue: u32) -> bool {
    let Some(waiting) = WAITING.get_ptr_mut(&queue) else {
        return true;
    };
    // SAFETY: the pointer is valid for the program's run.
    unsafe {
        let now = waiting.read_volatile();
        if now >= MOST_WAITING {
            return false;
        }
        waiting.write_volatile(now + 1);
    }
    true
}

pub fn owned(machine: Address) -> Option<Owned> {
    // SAFETY: the value is copied out at once; the agent replaces entries whole.
    unsafe { MACHINES.get(&machine).copied() }
}

pub fn held(address: Address) -> Option<Held> {
    // SAFETY: as in owned.
    unsafe { ADDRESSES.get(&address).copied() }
}

pub fn node() -> Option<&'static Node> {
    NODE.get(0)
}

pub fn config() -> Option<&'static Config> {
    CONFIG.get(0)
}

pub fn net(address: Address) -> Option<Net> {
    // SAFETY: as in owned; virtax replaces entries whole.
    unsafe { NETS.get(&address).copied() }
}

/// Whether the node at `address` is one of the cluster's, of `kind`.
pub fn is_host(address: Address, kind: u8) -> bool {
    // SAFETY: as in net.
    unsafe { UNDERLAYS.get(&address) }.is_some_and(|host| host.kind == kind)
}

/// Whether the machine opened `flow` itself, as virtax's worker notes it at
/// the machine's tap and carries it along when the machine moves.
pub fn opened(flow: &FlowKey) -> bool {
    OPENED.get_ptr(flow).is_some() || LEFT.get_ptr(flow).is_some()
}

/// Notes a connection that a kept machine opens: whatever ended before it
/// between the same ports was another.
pub fn opens(flow: &FlowKey) {
    let talk = Talk {
        last: now(),
        ended: 0,
        _pad: 0,
    };
    if let Some(before) = TALKS.get_ptr_mut(flow) {
        // SAFETY: as in says.
        unsafe { *before = talk };
        return;
    }
    let Some(room) = ROOM.get_ptr_mut(&flow.machine) else {
        return;
    };
    // SAFETY: the pointer is valid for the program's run. Of two at once one
    // may not be counted: the agent counts them all at each look.
    let left = unsafe { room.read_volatile() };
    if left == 0 || TALKS.insert(flow, &talk, 0).is_err() {
        counted(count::NOT_NOTED);
        return;
    }
    // SAFETY: as above.
    unsafe { room.write_volatile(left - 1) };
}

/// Whether this is a connection of a machine that is away.
pub fn is_noted(flow: &FlowKey) -> bool {
    TALKS.get_ptr(flow).is_some()
}

/// Notes that a kept machine sends on a connection, and what of it that ends.
/// Answers whether the connection is one that is noted.
pub fn says(flow: &FlowKey, ends: u32) -> bool {
    let Some(talk) = TALKS.get_ptr_mut(flow) else {
        return false;
    };
    // SAFETY: the pointer is valid for the program's run. Should two
    // processors write at once, the bit lost comes again with the next
    // segment, or the connection is told of for longer than it need be.
    unsafe {
        (*talk).last = now();
        (*talk).ended |= ends;
    }
    true
}

/// Notes that the far end has said all it has to say.
pub fn is_told_all(flow: &FlowKey) {
    if let Some(talk) = TALKS.get_ptr_mut(flow) {
        // SAFETY: as in says.
        unsafe { (*talk).ended |= ending::BY_THE_FAR_END };
    }
}

pub fn asks(what: &Asked) {
    let _ = ASKED.insert(what, &now(), 0);
}

pub fn was_asked(what: &Asked) -> bool {
    ASKED.get_ptr(what).is_some()
}

/// Whether virtax has a public port at `port`.
pub fn is_public(port: &PortKey) -> bool {
    PUBLIC.get_ptr(port).is_some()
}

pub fn now() -> u64 {
    // SAFETY: bpf_ktime_get_ns has no preconditions.
    unsafe { bpf_ktime_get_ns() }
}

pub fn counted(what: u32) {
    if let Some(at) = COUNTS.get_ptr_mut(what) {
        // SAFETY: the pointer is this processor's own count, valid for the program's run.
        unsafe { *at += 1 };
    }
}
