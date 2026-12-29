//! Tells the outside network that an address is at this node's card now.

use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use anyhow::Context;

const ARP: u16 = 0x0806;
const EVERYONE: [u8; 6] = [0xff; 6];

/// An announcement (RFC 5227): a question about the address by itself, and
/// the same as an answer, since neighbours differ in which they heed.
pub fn frames(address: Ipv4Addr, hardware: [u8; 6]) -> [Vec<u8>; 2] {
    [(1u16, [0; 6]), (2, EVERYONE)].map(|(operation, target)| {
        let mut frame = Vec::with_capacity(42);
        frame.extend_from_slice(&EVERYONE);
        frame.extend_from_slice(&hardware);
        frame.extend_from_slice(&ARP.to_be_bytes());
        frame.extend_from_slice(&[0, 1, 8, 0, 6, 4]);
        frame.extend_from_slice(&operation.to_be_bytes());
        frame.extend_from_slice(&hardware);
        frame.extend_from_slice(&address.octets());
        frame.extend_from_slice(&target);
        frame.extend_from_slice(&address.octets());
        frame
    })
}

pub struct Card {
    pub index: u32,
    pub hardware: [u8; 6],
    socket: OwnedFd,
}

impl Card {
    pub fn open(name: &str) -> anyhow::Result<Self> {
        let read = |file: &str| {
            std::fs::read_to_string(format!("/sys/class/net/{name}/{file}"))
                .with_context(|| format!("there is no card {name}"))
        };
        let index = read("ifindex")?.trim().parse()?;
        let address = read("address")?;
        let mut hardware = [0; 6];
        let mut parts = address.trim().split(':');
        for byte in &mut hardware {
            *byte = u8::from_str_radix(parts.next().unwrap_or_default(), 16)
                .with_context(|| format!("{name} has no Ethernet address"))?;
        }
        // SAFETY: socket has no preconditions; what it returns is checked.
        let socket = unsafe {
            libc::socket(
                libc::AF_PACKET,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                0,
            )
        };
        if socket < 0 {
            return Err(std::io::Error::last_os_error()).context("no socket for announcements");
        }
        // SAFETY: the descriptor was just opened and is nobody else's.
        let socket = unsafe { OwnedFd::from_raw_fd(socket) };
        Ok(Self {
            index,
            hardware,
            socket,
        })
    }

    pub fn announce(&self, address: Ipv4Addr) -> std::io::Result<()> {
        for frame in frames(address, self.hardware) {
            // SAFETY: sockaddr_ll is plain integers, for which zero is a valid value.
            let mut to: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
            to.sll_family = libc::AF_PACKET as u16;
            to.sll_protocol = ARP.to_be();
            to.sll_ifindex = i32::try_from(self.index).unwrap_or_default();
            to.sll_halen = 6;
            to.sll_addr[..6].copy_from_slice(&EVERYONE);
            // SAFETY: the frame and the address live through the call, with their own sizes given.
            let sent = unsafe {
                libc::sendto(
                    self.socket.as_raw_fd(),
                    frame.as_ptr().cast(),
                    frame.len(),
                    0,
                    (&raw const to).cast(),
                    size_of::<libc::sockaddr_ll>() as u32,
                )
            };
            if sent < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_announcement_names_the_address_as_its_sender_and_its_target() {
        let address = Ipv4Addr::new(203, 0, 113, 50);
        for frame in frames(address, [2, 0, 0, 0, 0, 1]) {
            assert_eq!(frame.len(), 42);
            assert_eq!(frame[..6], [0xff; 6]);
            assert_eq!(frame[28..32], address.octets());
            assert_eq!(frame[38..42], address.octets());
        }
    }
}
