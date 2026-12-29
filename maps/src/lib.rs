//! What the agent writes and the packet programs read.
#![cfg_attr(not(feature = "user"), no_std)]

pub type Address = [u8; 4];

/// Where this project's maps are pinned, apart from virtax's own.
pub const PINS: &str = "/sys/fs/bpf/holdline";

/// Marks a packet for the host's routing: on a worker what a machine sends, on
/// an ingress node the copy of a packet whose sender is to be told that it
/// cannot be brought to the machine now.
pub const MARK: u32 = 0x686c;

/// The kinds a packet is wrapped as between virtax's nodes, in the 24 bits of
/// Geneve that virtax fills with 1 to 7. Virtax's ingress program passes on a
/// kind it does not know; its worker program never sees these, since `enter`
/// comes before it.
pub mod kind {
    /// From the worker a machine is on to the ingress node that carries its address.
    pub const OUT: u32 = 0x68_6c_01;
    /// From that ingress node to the worker the machine is on.
    pub const IN: u32 = 0x68_6c_02;
    /// Sent on once, by a worker the machine has just moved off.
    pub const ON: u32 = 0x68_6c_03;
}

/// A machine that has an address of its own, by its private address.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Owned {
    pub public: Address,
    /// The ingress node that carries the address now, for a worker to send
    /// to. All zero while none does: then what the machine sends is dropped,
    /// never sent under another address.
    pub carrier: Address,
}

/// An address this ingress node knows of, by the address.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub machine: Address,
    /// Not zero while the server the machine is on is not heard.
    pub silent: u32,
    /// Until when, on the kernel's monotonic clock, this node answers for the
    /// address on its card. The agent moves it on while it may; an agent that
    /// stops for any reason stops answering by itself.
    pub until: u64,
}

/// This node, as the programs need it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Node {
    /// An ingress node's outside card and its hardware address.
    pub card: u32,
    pub hardware: [u8; 6],
    pub _pad: [u8; 2],
}

/// What became of a packet, each counted.
pub mod count {
    pub const LEFT: u32 = 0;
    pub const SENT: u32 = 1;
    pub const ARRIVED: u32 = 2;
    pub const DELIVERED: u32 = 3;
    pub const SENT_ON: u32 = 4;
    pub const ANSWERED_ARP: u32 = 5;
    pub const HELD: u32 = 6;
    pub const LET_GO: u32 = 7;
    pub const TOLD: u32 = 8;
    pub const FIRST_DROP: u32 = 9;
    pub const NOT_OWNED: u32 = 9;
    pub const NO_CARRIER: u32 = 10;
    pub const NOT_ASKED_FOR: u32 = 11;
    pub const NOWHERE: u32 = 12;
    pub const STRANGER: u32 = 13;
    pub const NO_ROUTE: u32 = 14;
    pub const BROKEN: u32 = 15;
    pub const MOST: u32 = 16;

    pub const NAMES: [&str; MOST as usize] = [
        "left the machine",
        "sent to the outside",
        "arrived from the outside",
        "given to the machine",
        "sent on to where the machine moved",
        "ARP answered",
        "held until a point is safe",
        "let go",
        "sender told that the server is silent",
        "dropped: machine has no address of its own",
        "dropped: no ingress node carries the address",
        "dropped: the machine did not ask for it",
        "dropped: the machine runs nowhere",
        "dropped: not from a node of the cluster",
        "dropped: no route out",
        "dropped: could not be rewritten",
    ];
}

pub mod name {
    pub const MACHINES: &str = "HL_MACHINES";
    pub const ADDRESSES: &str = "HL_ADDRESSES";
    pub const JOINED: &str = "HL_JOINED";
    pub const WAITED: &str = "HL_WAITED";
    pub const NODE: &str = "HL_NODE";
    pub const COUNTS: &str = "HL_COUNTS";
}

pub const MOST_ADDRESSES: u32 = 65_536;

#[cfg(feature = "user")]
mod user {
    // SAFETY: each is repr(C), of integers alone, with its padding named.
    unsafe impl aya::Pod for super::Owned {}
    // SAFETY: as above.
    unsafe impl aya::Pod for super::Held {}
    // SAFETY: as above.
    unsafe impl aya::Pod for super::Node {}
}
