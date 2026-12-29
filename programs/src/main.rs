//! Seven programs that give a virtax machine an address of its own on the
//! outside, beside virtax's own programs and without a change to them.
//!
//! ```text
//! machine -> tap (virtax judges it) -> holdline0 leave =tunnel=> cross -> card -> outside
//! machine <- tap <- enter <=tunnel= door <- card <- outside
//!            \____ the worker ____/          \___ an ingress node ___/
//! ```
//!
//! No packet's way depends on a connection that a node remembers: an address is
//! replaced one to one, so any ingress node can carry any packet at any time,
//! and a node's loss loses nothing but the packets it had in hand.
#![no_std]
#![no_main]
#![expect(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "aya's program macros hand the kernel's context pointer to a safe function"
)]

mod door;
mod hold;
mod maps;
mod packet;
mod route;
mod worker;
mod wrap;

use aya_ebpf::bindings::TC_ACT_SHOT;
use aya_ebpf::macros::classifier;
use aya_ebpf::programs::TcContext;

/// On a worker, at the device the host routes to for a machine that has an
/// address of its own: what virtax let out goes to the node that carries it.
#[classifier]
pub fn leave(ctx: TcContext) -> i32 {
    worker::leave(&ctx)
}

/// On a worker, where the tunnel comes in, before virtax's program.
#[classifier]
pub fn enter(ctx: TcContext) -> i32 {
    worker::enter(&ctx)
}

/// On a worker, at the tap of a machine that is kept, before virtax's program.
#[classifier]
pub fn hold(ctx: TcContext) -> i32 {
    hold::hold(&ctx)
}

/// On a worker, where what was held comes out of its queue.
#[classifier]
pub fn let_go(ctx: TcContext) -> i32 {
    hold::let_go(&ctx)
}

/// On an ingress node, where the tunnel comes in, before virtax's program.
#[classifier]
pub fn cross(ctx: TcContext) -> i32 {
    door::cross(&ctx)
}

/// On an ingress node, at the outside card, before virtax's program.
#[classifier]
pub fn door(ctx: TcContext) -> i32 {
    door::door(&ctx)
}

/// On an ingress node, where what came for a machine that was away comes out of
/// its queue.
#[classifier]
pub fn again(ctx: TcContext) -> i32 {
    door::again(&ctx)
}

fn dropped(why: u32) -> i32 {
    maps::counted(why);
    TC_ACT_SHOT
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 4] = *b"GPL\0";
