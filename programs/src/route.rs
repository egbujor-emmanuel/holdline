use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::{
    __sk_buff, BPF_FIB_LKUP_RET_NO_NEIGH, BPF_FIB_LKUP_RET_SUCCESS, bpf_fib_lookup,
};
use aya_ebpf::helpers::bpf_fib_lookup as fib_lookup;
use aya_ebpf::programs::TcContext;
use holdline_maps::Address;

use crate::packet::Packet;

const AF_INET: u8 = 2;

pub enum Route {
    Neighbour {
        card: u32,
        source: [u8; 6],
        destination: [u8; 6],
    },
    Unresolved {
        card: u32,
    },
}

/// The host's own route for the packet as it will leave, from `from`.
pub fn out(ctx: &TcContext, packet: &Packet, from: Address) -> Option<Route> {
    let ports = packet.ports(ctx).unwrap_or_default();
    // SAFETY: bpf_fib_lookup is plain integers, for which zero is a valid value.
    let mut asked: bpf_fib_lookup = unsafe { core::mem::zeroed() };
    asked.family = AF_INET;
    asked.l4_protocol = packet.ip.protocol;
    asked.sport = u16::from_ne_bytes(ports[0]);
    asked.dport = u16::from_ne_bytes(ports[1]);
    // SAFETY: the context is the program's own skb, whose ifindex a classifier may read.
    asked.ifindex = unsafe { (*ctx.as_ptr().cast::<__sk_buff>()).ifindex };
    asked.__bindgen_anon_2.tos = packet.ip.service;
    asked.__bindgen_anon_3.ipv4_src = u32::from_ne_bytes(from);
    asked.__bindgen_anon_4.ipv4_dst = u32::from_ne_bytes(packet.ip.destination);
    // SAFETY: the context is the program's own skb, and `asked` is a live stack value of the size given.
    let found = unsafe {
        fib_lookup(
            ctx.as_ptr(),
            &raw mut asked,
            size_of::<bpf_fib_lookup>() as i32,
            0,
        )
    };
    match u32::try_from(found) {
        Ok(BPF_FIB_LKUP_RET_SUCCESS) => {
            // SAFETY: a successful lookup fills both hardware addresses.
            let hardware = unsafe { asked.__bindgen_anon_6.__bindgen_anon_2 };
            Some(Route::Neighbour {
                card: asked.ifindex,
                source: hardware.smac,
                destination: hardware.dmac,
            })
        }
        Ok(BPF_FIB_LKUP_RET_NO_NEIGH) => Some(Route::Unresolved {
            card: asked.ifindex,
        }),
        _ => None,
    }
}
