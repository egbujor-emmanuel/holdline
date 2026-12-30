//! What the agent writes and the packet programs read.
#![cfg_attr(not(feature = "user"), no_std)]

pub type Address = [u8; 4];

/// Where this project's maps are pinned, apart from virtax's own.
pub const PINS: &str = "/sys/fs/bpf/holdline";

/// Marks what a machine sends for the worker's routing.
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
    /// Not zero for a kept machine on a worker: what it sends leaves only from
    /// a tap that has a queue, be there an agent to see to that or not.
    pub kept: u32,
    /// The tap it was seen at on this worker, zero while it is not here. At any
    /// other tap here its private address is a new machine's by now, which is
    /// not to send under this one's before an agent has seen it.
    pub tap: u32,
}

/// An address this ingress node knows of, by the address.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub machine: Address,
    /// Not zero while a kept machine is not known to run: a copy of what comes
    /// for its connections then waits, and reaches it when it is back.
    pub away: u32,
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
    /// Where a copy of what comes for a machine that is away waits; none
    /// while zero.
    pub queue: u32,
}

/// Something a machine sent whose answer has no port to be known by.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub machine: Address,
    pub far: Address,
    /// The ping's identifier, or that of the packet a piece is of.
    pub id: [u8; 2],
    pub what: u8,
    pub protocol: u8,
}

pub mod asked {
    pub const PING: u8 = 1;
    /// The first piece of a packet that was let in: the others may follow.
    pub const PIECE: u8 = 2;
}

/// A connection of a kept machine, noted at its tap before anything of it has
/// left: when the machine last sent something on it, and how far it has ended.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Talk {
    pub last: u64,
    pub ended: u32,
    pub _pad: u32,
}

/// How far a TCP connection has ended, as bits.
pub mod ending {
    pub const BY_THE_MACHINE: u32 = 1;
    pub const BY_THE_FAR_END: u32 = 2;
    /// By the machine. One that the far end resets is not noted: whoever knows
    /// its ports could say so in its name.
    pub const RESET: u32 = 4;

    /// Whether nothing can come of it any more. One closed from one side alone
    /// may still carry a download.
    pub const fn is_over(bits: u32) -> bool {
        bits & RESET != 0 || bits & 3 == 3
    }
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
    pub const AWAY: u32 = 8;
    pub const NOT_NOTED: u32 = 9;
    pub const FIRST_DROP: u32 = 10;
    pub const NOT_OWNED: u32 = 10;
    pub const NO_CARRIER: u32 = 11;
    pub const NOT_ASKED_FOR: u32 = 12;
    pub const NOWHERE: u32 = 13;
    pub const STRANGER: u32 = 14;
    pub const NO_ROUTE: u32 = 15;
    pub const BROKEN: u32 = 16;
    pub const TOO_MANY: u32 = 17;
    pub const NOT_HERE: u32 = 18;
    pub const NOT_IPV4: u32 = 19;
    pub const NOT_HELD: u32 = 20;
    pub const MOST: u32 = 21;

    pub const NAMES: [&str; MOST as usize] = [
        "left the machine",
        "sent to the outside",
        "arrived from the outside",
        "given to the machine",
        "sent on to where the machine moved",
        "ARP answered",
        "held until a point is safe",
        "let go",
        "kept for a machine that is away",
        "opened a connection past its share, which a takeover will not know",
        "dropped: machine has no address of its own",
        "dropped: no ingress node carries the address",
        "dropped: the machine did not ask for it",
        "dropped: the machine runs nowhere",
        "dropped: not from a node of the cluster",
        "dropped: no route out",
        "dropped: could not be rewritten",
        "dropped: too many wait already",
        "dropped: came for a machine that has no address of its own here",
        "dropped: the host's own, and not IPv4",
        "dropped: its machine is kept, and not held yet",
    ];
}

pub mod name {
    pub const MACHINES: &str = "HL_MACHINES";
    pub const ADDRESSES: &str = "HL_ADDRESSES";
    pub const JOINED: &str = "HL_JOINED";
    pub const WAITED: &str = "HL_WAITED";
    pub const WAITING: &str = "HL_WAITING";
    pub const NODE: &str = "HL_NODE";
    pub const COUNTS: &str = "HL_COUNTS";
    /// On a worker: the connections of the machines kept there. On an ingress
    /// node: those of the machines that are away.
    pub const TALKS: &str = "HL_TALKS";
    /// On a worker: how many more connections may be noted of each.
    pub const ROOM: &str = "HL_ROOM";
    /// On a worker: what its machines sent whose answers have no ports.
    pub const ASKED: &str = "HL_ASKED";
}

pub const MOST_ADDRESSES: u32 = 65_536;
pub const MOST_TALKS: u32 = 65_536;
/// So many packets wait in a queue from one point to the next, however small:
/// the kernel's own limit counts their bytes, and not the memory each takes.
pub const MOST_WAITING: u32 = 65_536;
pub const MOST_ASKED: u32 = 16_384;

#[cfg(feature = "user")]
mod user {
    // SAFETY: each is repr(C), of integers alone, with its padding named.
    unsafe impl aya::Pod for super::Owned {}
    // SAFETY: as above.
    unsafe impl aya::Pod for super::Held {}
    // SAFETY: as above.
    unsafe impl aya::Pod for super::Node {}
    // SAFETY: as above.
    unsafe impl aya::Pod for super::Talk {}
}

#[cfg(test)]
mod tests {
    use super::ending::{BY_THE_FAR_END, BY_THE_MACHINE, RESET, is_over};

    #[test]
    fn a_connection_is_over_once_both_have_closed_it_or_one_has_reset_it() {
        assert!(!is_over(0));
        assert!(!is_over(BY_THE_MACHINE), "it may still be sent a download");
        assert!(!is_over(BY_THE_FAR_END));
        assert!(is_over(BY_THE_MACHINE | BY_THE_FAR_END));
        assert!(is_over(RESET));
    }
}
