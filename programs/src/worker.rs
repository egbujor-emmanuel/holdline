use aya_ebpf::bindings::tcx_action_base::TCX_NEXT;
use aya_ebpf::helpers::bpf_redirect;
use aya_ebpf::programs::TcContext;
use holdline_maps::{count, kind};
use virtax_network_maps::{hardware, host, place};

use crate::packet::{self, Packet};
use crate::{dropped, maps, wrap};

pub fn leave(ctx: &TcContext) -> i32 {
    let (Some(packet), Some(config)) = (Packet::read(ctx), maps::config()) else {
        return dropped(count::NOT_OWNED);
    };
    let Some(owned) = maps::owned(packet.ip.source) else {
        return dropped(count::NOT_OWNED);
    };
    if owned.carrier == [0; 4] {
        return dropped(count::NO_CARRIER);
    }
    // The mark led the packet here. Left on, it would lead the wrapped packet
    // here as well, in place of to the node it is for.
    ctx.skb.set_mark(0);
    maps::counted(count::LEFT);
    wrap::send(ctx, config, owned.carrier, kind::OUT)
}

pub fn enter(ctx: &TcContext) -> i32 {
    let Some(wrapping) = wrap::unwrapped(ctx) else {
        return TCX_NEXT;
    };
    let from = match wrapping.kind {
        kind::IN => host::INGRESS,
        kind::ON => host::WORKER,
        _ => return TCX_NEXT,
    };
    if !maps::is_host(wrapping.source, from) {
        return dropped(count::STRANGER);
    }
    let (Some(packet), Some(config)) = (Packet::read(ctx), maps::config()) else {
        return dropped(count::BROKEN);
    };
    let machine = packet.ip.destination;
    if maps::owned(machine).is_none() {
        return dropped(count::NOT_OWNED);
    }
    let Some(net) = maps::net(machine) else {
        return dropped(count::NOWHERE);
    };
    if net.kind == place::THERE && wrapping.kind == kind::IN {
        maps::counted(count::SENT_ON);
        return wrap::send(ctx, config, net.place.to_ne_bytes(), kind::ON);
    }
    if net.kind != place::HERE {
        return dropped(count::NOWHERE);
    }
    if !asked_for(ctx, &packet) {
        return dropped(count::NOT_ASKED_FOR);
    }
    if ctx.store(0, &hardware(machine), 0).is_err()
        || ctx.store(6, &hardware(config.gateway), 0).is_err()
    {
        return dropped(count::BROKEN);
    }
    maps::counted(count::DELIVERED);
    // SAFETY: bpf_redirect only records where the packet goes once the program returns.
    unsafe { bpf_redirect(net.place, 0) as i32 }
}

/// Whether the machine has asked for this: it belongs to a flow the machine
/// opened, or is an answer to its ping or an error about what it sent. A
/// later piece of a cut packet is of no use without its first, judged here.
fn asked_for(ctx: &TcContext, packet: &Packet) -> bool {
    if packet.is_piece() {
        return true;
    }
    if let Some(message) = packet.message(ctx) {
        return message == 0 || packet::is_error(message);
    }
    packet
        .ports(ctx)
        .is_some_and(|ports| maps::opened(&packet.flow_to(&ports)))
}
