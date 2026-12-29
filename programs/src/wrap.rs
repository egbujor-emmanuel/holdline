use core::mem::offset_of;

use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::{__sk_buff, BPF_F_ZERO_CSUM_TX, TC_ACT_SHOT, bpf_tunnel_key};
use aya_ebpf::helpers::{bpf_redirect, bpf_skb_get_tunnel_key, bpf_skb_set_tunnel_key};
use aya_ebpf::programs::TcContext;
use holdline_maps::{Address, count};
use virtax_network_maps::Config;

use crate::maps;

const TTL: u8 = 64;
const KEY: u32 = offset_of!(bpf_tunnel_key, __bindgen_anon_3) as u32;

pub struct Wrapping {
    pub source: Address,
    pub kind: u32,
}

/// Who wrapped this packet and as what, when it came through the tunnel.
pub fn unwrapped(ctx: &TcContext) -> Option<Wrapping> {
    // SAFETY: bpf_tunnel_key is plain integers, for which zero is a valid value.
    let mut key: bpf_tunnel_key = unsafe { core::mem::zeroed() };
    // SAFETY: the context is the program's own skb, and the key is a live stack value of the size given.
    let got =
        unsafe { bpf_skb_get_tunnel_key(ctx.as_ptr().cast::<__sk_buff>(), &raw mut key, KEY, 0) };
    if got < 0 {
        return None;
    }
    // SAFETY: the helper fills remote_ipv4 for a tunnel over IPv4, the only kind virtax makes.
    let remote = unsafe { key.__bindgen_anon_1.remote_ipv4 };
    Some(Wrapping {
        source: remote.to_be_bytes(),
        kind: key.tunnel_id,
    })
}

/// Sends the packet to the node at `remote` through virtax's own tunnel.
pub fn send(ctx: &TcContext, config: &Config, remote: Address, kind: u32) -> i32 {
    // SAFETY: as in unwrapped.
    let mut key: bpf_tunnel_key = unsafe { core::mem::zeroed() };
    key.tunnel_id = kind;
    key.__bindgen_anon_1.remote_ipv4 = u32::from_be_bytes(remote);
    key.tunnel_ttl = TTL;
    key.__bindgen_anon_3.local_ipv4 = u32::from_be_bytes(config.underlay);
    // SAFETY: as in unwrapped.
    let set = unsafe {
        bpf_skb_set_tunnel_key(
            ctx.as_ptr().cast::<__sk_buff>(),
            &raw mut key,
            size_of::<bpf_tunnel_key>() as u32,
            u64::from(BPF_F_ZERO_CSUM_TX),
        )
    };
    if set < 0 {
        maps::counted(count::BROKEN);
        return TC_ACT_SHOT;
    }
    // SAFETY: bpf_redirect only records where the packet goes once the program returns.
    unsafe { bpf_redirect(config.tunnel, 0) as i32 }
}
