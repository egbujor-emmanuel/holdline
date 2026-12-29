//! This project's own maps, and the maps of virtax's it reads, by the names
//! and layouts virtax pins them under. The agent checks each one's layout
//! against the running node before it loads the programs.

use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::{__sk_buff, BPF_F_NO_PREALLOC};
use aya_ebpf::helpers::bpf_ktime_get_ns;
use aya_ebpf::macros::map;
use aya_ebpf::maps::{Array, HashMap, LruHashMap, PerCpuArray};
use aya_ebpf::programs::TcContext;
use holdline_maps::{Address, Held, MOST_ADDRESSES, Node, Owned, count};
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
#[map(name = "HL_NODE")]
static NODE: Array<Node> = Array::pinned(1, 0);
#[map(name = "HL_COUNTS")]
static COUNTS: PerCpuArray<u64> = PerCpuArray::pinned(count::MOST, 0);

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

/// The device joined to the one this packet is at: a kept machine's queue by
/// its tap, and its tap by the queue's other end.
pub fn other_end(ctx: &TcContext) -> Option<u32> {
    // SAFETY: the context is the program's own skb, whose ifindex a classifier may read.
    let index = unsafe { (*ctx.as_ptr().cast::<__sk_buff>()).ifindex };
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
