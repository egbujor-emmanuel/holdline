//! Tells the outside network that an address is at this node's card now.

use std::net::Ipv4Addr;

use anyhow::Context;

use crate::raw::Raw;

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
    raw: Raw,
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
        Ok(Self {
            index,
            hardware,
            raw: Raw::open()?,
        })
    }

    pub fn announce(&self, address: Ipv4Addr) -> std::io::Result<()> {
        for frame in frames(address, self.hardware) {
            self.raw.send(self.index, &frame)?;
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
