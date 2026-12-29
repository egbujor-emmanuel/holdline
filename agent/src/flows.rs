//! The connections a kept machine has opened, told by its worker to the
//! others: after a takeover its new worker has to know them, and the old one
//! can tell nobody any more.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use virtax_network_maps::FlowKey;

const FLOW: usize = 13;
/// So many in a message that it fits any link whole.
pub const MOST: usize = 64;
/// One not told of for this long before the last word of its machine has ended.
const ENDED: Duration = Duration::from_secs(5);

pub fn written(flows: &[FlowKey]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(flows.len() * FLOW);
    for flow in flows {
        bytes.extend_from_slice(&flow.machine);
        bytes.extend_from_slice(&flow.caller);
        bytes.extend_from_slice(&flow.machine_port);
        bytes.extend_from_slice(&flow.caller_port);
        bytes.push(flow.protocol);
    }
    bytes
}

pub fn read(bytes: &[u8]) -> Option<Vec<FlowKey>> {
    let (flows, rest) = bytes.as_chunks::<FLOW>();
    if !rest.is_empty() || flows.len() > MOST {
        return None;
    }
    Some(
        flows
            .iter()
            .map(|&[a, b, c, d, e, f, g, h, i, j, k, l, protocol]| FlowKey {
                machine: [a, b, c, d],
                caller: [e, f, g, h],
                machine_port: [i, j],
                caller_port: [k, l],
                protocol,
                _pad: [0; 3],
            })
            .collect(),
    )
}

type Flow = (Ipv4Addr, [u8; 2], [u8; 2], u8);

#[derive(Debug, Default)]
pub struct Flows {
    of: HashMap<Ipv4Addr, HashMap<Flow, Instant>>,
}

impl Flows {
    pub fn told(&mut self, flows: &[FlowKey], now: Instant) {
        for flow in flows {
            let known = self.of.entry(flow.machine.into()).or_default();
            known.insert(
                (
                    flow.caller.into(),
                    flow.machine_port,
                    flow.caller_port,
                    flow.protocol,
                ),
                now,
            );
        }
        for known in self.of.values_mut() {
            let last = known.values().max().copied().unwrap_or(now);
            known.retain(|_, told| last.duration_since(*told) < ENDED);
        }
    }

    pub fn of(&self, machine: Ipv4Addr) -> Vec<FlowKey> {
        self.of
            .get(&machine)
            .into_iter()
            .flatten()
            .map(|((caller, machine_port, caller_port, protocol), _)| FlowKey {
                machine: machine.octets(),
                caller: caller.octets(),
                machine_port: *machine_port,
                caller_port: *caller_port,
                protocol: *protocol,
                _pad: [0; 3],
            })
            .collect()
    }

    /// Forgets every machine but `kept`.
    pub fn keep_only(&mut self, kept: impl Fn(Ipv4Addr) -> bool) {
        self.of.retain(|machine, _| kept(*machine));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(port: u8) -> FlowKey {
        FlowKey {
            machine: [10, 96, 0, 2],
            caller: [203, 0, 113, 200],
            machine_port: [0x90, port],
            caller_port: [1, 187],
            protocol: 6,
            _pad: [0; 3],
        }
    }

    #[test]
    fn flows_are_read_as_they_were_written_and_a_torn_message_is_not() {
        let flows = [flow(1), flow(2)];
        let bytes = written(&flows);
        assert_eq!(read(&bytes), Some(flows.to_vec()));
        assert_eq!(read(&bytes[..bytes.len() - 1]), None);
        assert_eq!(read(&written(&[flow(1); MOST + 1])), None);
    }

    #[test]
    fn a_connection_that_ended_is_forgotten_and_the_last_ones_stay_after_their_worker_falls_silent() {
        let (mut flows, start) = (Flows::default(), Instant::now());
        flows.told(&[flow(1), flow(2)], start);
        flows.told(&[flow(2)], start + ENDED);
        assert_eq!(flows.of([10, 96, 0, 2].into()), [flow(2)]);
        // Nothing more is heard: what was known stays known, however long.
        let mut other = flow(9);
        other.machine = [10, 96, 0, 3];
        flows.told(&[other], start + ENDED * 100);
        assert_eq!(flows.of([10, 96, 0, 2].into()), [flow(2)]);
        flows.keep_only(|machine| machine == Ipv4Addr::new(10, 96, 0, 3));
        assert!(flows.of([10, 96, 0, 2].into()).is_empty());
    }
}
