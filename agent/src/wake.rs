//! Has a machine that was silent for a while say where its connections stand.
//!
//! The far end of a connection that gets no answer asks again after twice as
//! long each time, so after half a minute it may not ask again for another
//! half. It goes on at once when it hears from the machine. A machine says
//! where it stands when it gets a segment that is not in its window (RFC 9293,
//! 3.10.7.4), so it is given one, with nothing in it, as if from the far end.
//! What it answers is its own, and waits and leaves as all it sends does.

use std::net::Ipv4Addr;

use virtax_network_maps::{Address, FlowKey, hardware};

const TCP: u8 = 6;
const ACK: u8 = 0x10;
const IPV4: [u8; 2] = [8, 0];
const HEADERS: u16 = 40;

/// Two empty segments half the numbers apart: no window reaches both.
pub fn frames(flow: &FlowKey, gateway: Ipv4Addr) -> Option<[Vec<u8>; 2]> {
    (flow.protocol == TCP).then(|| [0, 1 << 31].map(|number| frame(flow, gateway, number)))
}

fn frame(flow: &FlowKey, gateway: Ipv4Addr, number: u32) -> Vec<u8> {
    let mut ip = vec![0x45, 0];
    ip.extend_from_slice(&HEADERS.to_be_bytes());
    // Not to be cut, 64 hops, and the place of the checksum.
    ip.extend_from_slice(&[0, 0, 0x40, 0, 64, TCP, 0, 0]);
    ip.extend_from_slice(&flow.caller);
    ip.extend_from_slice(&flow.machine);
    let sum = checksum(&[&ip]);
    ip[10..12].copy_from_slice(&sum);

    let mut tcp = Vec::with_capacity(20);
    tcp.extend_from_slice(&flow.caller_port);
    tcp.extend_from_slice(&flow.machine_port);
    tcp.extend_from_slice(&number.to_be_bytes());
    tcp.extend_from_slice(&[0; 4]);
    tcp.extend_from_slice(&[5 << 4, ACK, 0, 0, 0, 0, 0, 0]);
    let sum = checksum(&[&beside_tcp(flow.caller, flow.machine), &tcp]);
    tcp[16..18].copy_from_slice(&sum);

    let mut frame = Vec::with_capacity(54);
    frame.extend_from_slice(&hardware(flow.machine));
    frame.extend_from_slice(&hardware(gateway.octets()));
    frame.extend_from_slice(&IPV4);
    frame.extend_from_slice(&ip);
    frame.extend_from_slice(&tcp);
    frame
}

/// What TCP's checksum covers of the IP header.
fn beside_tcp(from: Address, to: Address) -> [u8; 12] {
    let ([a, b, c, d], [e, f, g, h]) = (from, to);
    [a, b, c, d, e, f, g, h, 0, TCP, 0, 20]
}

/// The internet checksum of `parts`, each of an even length.
fn checksum(parts: &[&[u8]]) -> [u8; 2] {
    let sum: u32 = parts
        .iter()
        .flat_map(|part| part.as_chunks::<2>().0)
        .map(|pair| u32::from(u16::from_be_bytes(*pair)))
        .sum();
    let once = (sum & 0xffff) + (sum >> 16);
    let folded = (once & 0xffff) + (once >> 16);
    // Both halves are added up: what is left fits.
    (!u16::try_from(folded).unwrap_or(u16::MAX)).to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(protocol: u8) -> FlowKey {
        FlowKey {
            machine: [10, 96, 0, 2],
            caller: [203, 0, 113, 200],
            machine_port: 45678_u16.to_be_bytes(),
            caller_port: 9000_u16.to_be_bytes(),
            protocol,
            _pad: [0; 3],
        }
    }

    #[test]
    fn it_is_an_empty_segment_from_the_far_end_with_both_checksums_right() {
        let gateway = Ipv4Addr::new(10, 96, 0, 1);
        for frame in frames(&flow(TCP), gateway).expect("a TCP connection") {
            assert_eq!(frame.len(), 54);
            assert_eq!(frame[..6], [2, 0, 10, 96, 0, 2]);
            assert_eq!(
                (&frame[26..30], &frame[30..34]),
                (&[203, 0, 113, 200][..], &[10, 96, 0, 2][..])
            );
            assert_eq!(frame[34..36], 9000_u16.to_be_bytes());
            // Summed with its checksum in place, what is right comes to nothing.
            assert_eq!(checksum(&[&frame[14..34]]), [0, 0]);
            let beside = beside_tcp([203, 0, 113, 200], [10, 96, 0, 2]);
            assert_eq!(checksum(&[&beside, &frame[34..]]), [0, 0]);
        }
    }

    #[test]
    fn the_two_cannot_both_be_in_a_window() {
        let [one, other] = frames(&flow(TCP), Ipv4Addr::LOCALHOST).expect("a TCP connection");
        let number = |frame: &[u8]| {
            u32::from_be_bytes(*frame[38..].first_chunk().expect("the sequence number"))
        };
        assert_eq!(number(&other).wrapping_sub(number(&one)), 1 << 31);
    }

    #[test]
    fn only_tcp_has_something_to_say() {
        assert!(frames(&flow(17), Ipv4Addr::LOCALHOST).is_none());
    }
}
