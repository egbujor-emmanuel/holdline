//! What a kept machine sends waits here, at its own tap and before virtax sees
//! it, until a point taken after it was sent is safe. So whatever anyone has
//! ever seen of the machine, a copy made from that point has done as well.
//!
//! ```text
//! machine -> tap (hold) -> queue, which waits -> its other end (let_go) -> tap -> virtax
//! ```

use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::tcx_action_base::TCX_NEXT;
use aya_ebpf::bindings::{__sk_buff, BPF_F_INGRESS};
use aya_ebpf::helpers::bpf_redirect;
use aya_ebpf::programs::TcContext;
use holdline_maps::count;

use crate::packet::Packet;
use crate::{dropped, maps};

/// Says of a packet that it has waited. Only the host can mark a packet.
const WAITED: u32 = 0x68_6c_72;

pub fn hold(ctx: &TcContext) -> i32 {
    // SAFETY: the context is the program's own skb, whose mark a classifier may read.
    let mark = unsafe { (*ctx.as_ptr().cast::<__sk_buff>()).mark };
    if mark == WAITED {
        ctx.skb.set_mark(0);
        return TCX_NEXT;
    }
    let Some(queue) = maps::other_end(ctx) else {
        return TCX_NEXT;
    };
    // The rest, such as ARP, is between the machine and virtax's own
    // programs, which answer it alike on every worker.
    let Some(packet) = Packet::read(ctx) else {
        return TCX_NEXT;
    };
    if !maps::has_place(queue) {
        return dropped(count::TOO_MANY);
    }
    // What it sends in another's name virtax drops, further on.
    if maps::is_at_its_tap(ctx, packet.ip.source) {
        note(ctx, &packet);
    }
    maps::counted(count::HELD);
    maps::waits(queue);
    // SAFETY: bpf_redirect only records where the packet goes once the program returns.
    unsafe { bpf_redirect(queue, 0) as i32 }
}

/// Notes which connection this is of, for the other nodes to know before the
/// first of it has left. An answer to one that came from the outside is not
/// noted; of UDP that cannot be told here, and the agent asks virtax's record.
fn note(ctx: &TcContext, packet: &Packet) {
    let Some(ports) = packet.ports(ctx) else {
        return;
    };
    let flow = packet.flow_from(&ports);
    if packet.opens(ctx) || (!maps::says(&flow, packet.ends(ctx)) && packet.is_udp()) {
        maps::opens(&flow);
    }
}

pub fn let_go(ctx: &TcContext) -> i32 {
    let Some(tap) = maps::other_end(ctx) else {
        return dropped(count::NOWHERE);
    };
    ctx.skb.set_mark(WAITED);
    maps::counted(count::LET_GO);
    // SAFETY: as in hold.
    unsafe { bpf_redirect(tap, u64::from(BPF_F_INGRESS)) as i32 }
}
