use aya_ebpf::bindings::tcx_action_base::TCX_NEXT;
use aya_ebpf::helpers::bpf_redirect;
use aya_ebpf::programs::TcContext;
use holdline_maps::{count, kind};
use virtax_network_maps::{hardware, host, place};

use crate::packet::{self, ICMP, Packet};
use crate::{dropped, maps, wrap};

pub fn leave(ctx: &TcContext) -> i32 {
    let (Some(packet), Some(config)) = (Packet::read(ctx), maps::config()) else {
        return dropped(count::NOT_IPV4);
    };
    let Some(owned) = maps::owned(packet.ip.source) else {
        return dropped(count::NOT_OWNED);
    };
    if owned.tap != 0 && maps::is_at_another_tap(packet.ip.source, owned.tap) {
        return dropped(count::NOT_OWNED);
    }
    // A copy may run here before an agent has seen it, above all when the agent
    // that made it was killed. Whatever it said then no point would cover.
    if owned.kept != 0 && maps::is_at_a_bare_tap(packet.ip.source) {
        return dropped(count::NOT_HELD);
    }
    if owned.carrier == [0; 4] {
        return dropped(count::NO_CARRIER);
    }
    if let Some(ping) = packet.ping(ctx) {
        maps::asks(&ping);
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
        return dropped(count::NOT_HERE);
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
    if packet.is_the_last(ctx)
        && let Some(ports) = packet.ports(ctx)
    {
        maps::is_told_all(&packet.flow_to(&ports));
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
/// opened, answers its ping, is an error about something it sent, or is a later
/// piece of a packet of these.
fn asked_for(ctx: &TcContext, packet: &Packet) -> bool {
    if packet.is_piece() {
        return maps::was_asked(&packet.piece());
    }
    let asked = match packet.message(ctx) {
        Some(packet::ECHO_REPLY) => packet
            .answered_ping(ctx)
            .is_some_and(|ping| maps::was_asked(&ping)),
        Some(message) if packet::is_error(message) => is_about_its_own(ctx, packet),
        Some(_) => false,
        None => packet
            .ports(ctx)
            .is_some_and(|ports| maps::opened(&packet.flow_to(&ports))),
    };
    if asked && packet.has_more() {
        maps::asks(&packet.piece());
    }
    asked
}

/// Whether an ICMP error quotes a packet that its receiver has sent.
fn is_about_its_own(ctx: &TcContext, error: &Packet) -> bool {
    let Some(sent) = error.quoted(ctx) else {
        return false;
    };
    if sent.ip.source != error.ip.destination || sent.is_piece() {
        return false;
    }
    if sent.ip.protocol == ICMP {
        return sent.ping(ctx).is_some_and(|ping| maps::was_asked(&ping));
    }
    sent.ports(ctx)
        .is_some_and(|ports| maps::opened(&sent.flow_from(&ports)))
}
