use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::tcx_action_base::TCX_NEXT;
use aya_ebpf::bindings::{__sk_buff, TC_ACT_SHOT};
use aya_ebpf::helpers::{bpf_clone_redirect, bpf_redirect, bpf_redirect_neigh};
use aya_ebpf::programs::TcContext;
use holdline_maps::{Address, count, kind};
use virtax_network_maps::{hardware, host, place};

use crate::packet::{ETHERNET, End, Packet};
use crate::route::{self, Route};
use crate::{dropped, maps, wrap};

const ARP: [u8; 2] = [0x08, 0x06];
const TCP: u8 = 6;

#[repr(C)]
#[derive(Clone, Copy)]
struct Arp {
    fixed: [u8; 6],
    operation: [u8; 2],
    sender: [u8; 6],
    sender_address: Address,
    target: [u8; 6],
    target_address: Address,
}

const ETHERNET_IPV4: [u8; 6] = [0, 1, 8, 0, 6, 4];
const ASKS: [u8; 2] = [0, 1];
const ANSWERS: [u8; 2] = [0, 2];

/// What a machine sends, wrapped here by its worker: out under its address.
pub fn cross(ctx: &TcContext) -> i32 {
    let Some(wrapping) = wrap::unwrapped(ctx) else {
        return TCX_NEXT;
    };
    if wrapping.kind != kind::OUT {
        return TCX_NEXT;
    }
    if !maps::is_host(wrapping.source, host::WORKER) {
        return dropped(count::STRANGER);
    }
    let Some(packet) = Packet::read(ctx) else {
        return dropped(count::BROKEN);
    };
    let Some(owned) = maps::owned(packet.ip.source) else {
        return dropped(count::NOT_OWNED);
    };
    let Some(way) = route::out(ctx, &packet, owned.public) else {
        return dropped(count::NO_ROUTE);
    };
    if packet.readdress(ctx, End::Source, owned.public).is_err() {
        return dropped(count::BROKEN);
    }
    maps::counted(count::SENT);
    match way {
        Route::Neighbour {
            card,
            source,
            destination,
        } => {
            if ctx.store(0, &destination, 0).is_err() || ctx.store(6, &source, 0).is_err() {
                return dropped(count::BROKEN);
            }
            // SAFETY: bpf_redirect only records where the packet goes once the program returns.
            unsafe { bpf_redirect(card, 0) as i32 }
        }
        // SAFETY: with no parameters bpf_redirect_neigh looks up the next hop itself; it only records where the packet goes.
        Route::Unresolved { card } => unsafe {
            bpf_redirect_neigh(card, core::ptr::null_mut(), 0, 0) as i32
        },
    }
}

/// What comes from the outside for an address of a machine's own.
pub fn door(ctx: &TcContext) -> i32 {
    if ctx.load::<[u8; 2]>(12).is_ok_and(|kind| kind == ARP) {
        return asked_where(ctx);
    }
    let Some(packet) = Packet::read(ctx) else {
        return TCX_NEXT;
    };
    let Some(held) = maps::held(packet.ip.destination) else {
        return TCX_NEXT;
    };
    // A public port of virtax's on the same address stays virtax's.
    if let Some(ports) = packet.ports(ctx)
        && maps::is_public(&packet.port_key(&ports))
    {
        return TCX_NEXT;
    }
    if packet.opens(ctx) {
        return dropped(count::NOT_ASKED_FOR);
    }
    if held.away != 0 && packet.ip.protocol == TCP {
        keep_for_later(ctx);
    }
    let Some(net) = maps::net(held.machine).filter(|net| net.kind == place::THERE) else {
        return dropped(count::NOWHERE);
    };
    let Some(config) = maps::config() else {
        return dropped(count::BROKEN);
    };
    if packet
        .readdress(ctx, End::Destination, held.machine)
        .is_err()
        || ctx.store(0, &hardware(held.machine), 0).is_err()
        || ctx.store(6, &hardware(config.this), 0).is_err()
    {
        return dropped(count::BROKEN);
    }
    maps::counted(count::ARRIVED);
    wrap::send(ctx, config, net.place.to_ne_bytes(), kind::IN)
}

/// What comes out of the queue where it waited for its machine to be back, just
/// as it came from the outside. If that machine still is not, or another is
/// away, a copy goes to wait again, behind all that was let out with it.
pub fn again(ctx: &TcContext) -> i32 {
    match door(ctx) {
        // It is for no machine any more, and was never for this host.
        TCX_NEXT => TC_ACT_SHOT,
        done => done,
    }
}

/// Puts a copy of the packet to wait until the machine is back. It is what the
/// far end sent last, and sends again after twice as long each time: given to
/// the machine at once, it is answered at once. The packet itself goes on, for
/// the server may have lost no more than its agent.
fn keep_for_later(ctx: &TcContext) {
    let Some(node) = maps::node().filter(|node| node.queue != 0) else {
        return;
    };
    let skb = ctx.as_ptr().cast::<__sk_buff>();
    // SAFETY: the context is the program's own skb. No pointer into the packet is held across the call.
    if unsafe { bpf_clone_redirect(skb, node.queue, 0) } == 0 {
        maps::counted(count::AWAY);
    }
}

/// Answers who has an address this node carries, while it may: the lease in
/// the map runs out by itself when the agent stops moving it on.
fn asked_where(ctx: &TcContext) -> i32 {
    let (Ok(arp), Some(node)) = (ctx.load::<Arp>(ETHERNET), maps::node()) else {
        return TCX_NEXT;
    };
    if arp.fixed != ETHERNET_IPV4 || arp.operation != ASKS {
        return TCX_NEXT;
    }
    let Some(held) = maps::held(arp.target_address) else {
        return TCX_NEXT;
    };
    // Its own announcement, or another node's: neither is a question.
    if arp.sender_address == arp.target_address || maps::now() >= held.until {
        return TCX_NEXT;
    }
    let answer = Arp {
        fixed: ETHERNET_IPV4,
        operation: ANSWERS,
        sender: node.hardware,
        sender_address: arp.target_address,
        target: arp.sender,
        target_address: arp.sender_address,
    };
    if ctx.store(ETHERNET, &answer, 0).is_err()
        || ctx.store(0, &arp.sender, 0).is_err()
        || ctx.store(6, &node.hardware, 0).is_err()
    {
        return dropped(count::BROKEN);
    }
    maps::counted(count::ANSWERED_ARP);
    // SAFETY: bpf_redirect only records where the packet goes once the program returns.
    unsafe { bpf_redirect(node.card, 0) as i32 }
}
