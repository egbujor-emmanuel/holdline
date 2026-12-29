//! The connections a kept machine has opened, told by its worker to the
//! others: after a takeover its new worker has to know them, and the old one
//! can tell nobody any more.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use virtax_network_maps::FlowKey;

const FLOW: usize = 13;
/// How long those of a machine that is there no more are remembered: its copy
/// may have to wait for room.
const LINGERS: Duration = Duration::from_secs(600);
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

/// Reads a message, which has no more than [`MOST`].
pub fn read(bytes: &[u8]) -> Option<Vec<FlowKey>> {
    (bytes.len() <= MOST * FLOW).then(|| read_all(bytes))?
}

fn read_all(bytes: &[u8]) -> Option<Vec<FlowKey>> {
    let (flows, rest) = bytes.as_chunks::<FLOW>();
    if !rest.is_empty() {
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
    /// Since when a machine that is known of is there no more.
    gone: HashMap<Ipv4Addr, Instant>,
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
            .map(
                |((caller, machine_port, caller_port, protocol), _)| FlowKey {
                    machine: machine.octets(),
                    caller: caller.octets(),
                    machine_port: *machine_port,
                    caller_port: *caller_port,
                    protocol: *protocol,
                    _pad: [0; 3],
                },
            )
            .collect()
    }

    /// Forgets the machines that have not been `there` for [`LINGERS`].
    pub fn forget_gone(&mut self, there: impl Fn(Ipv4Addr) -> bool, now: Instant) {
        let gone = &mut self.gone;
        self.of.retain(|machine, _| {
            if there(*machine) {
                gone.remove(machine);
                return true;
            }
            now.duration_since(*gone.entry(*machine).or_insert(now)) < LINGERS
        });
        let of = &self.of;
        gone.retain(|machine, _| of.contains_key(machine));
    }

    /// All that is known, for the agent after this one; the same bytes for
    /// the same connections.
    pub fn saved(&self) -> Vec<u8> {
        let mut parts: Vec<Vec<u8>> = self
            .of
            .keys()
            .flat_map(|machine| self.of(*machine))
            .map(|flow| written(&[flow]))
            .collect();
        parts.sort_unstable();
        parts.concat()
    }

    /// What the agent before this one knew, when its bytes are whole.
    pub fn restored(bytes: &[u8], now: Instant) -> Self {
        let mut flows = Self::default();
        flows.told(&read_all(bytes).unwrap_or_default(), now);
        flows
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
    fn a_connection_that_ended_is_forgotten_and_the_last_ones_stay_after_their_worker_falls_silent()
    {
        let (mut flows, start) = (Flows::default(), Instant::now());
        flows.told(&[flow(1), flow(2)], start);
        flows.told(&[flow(2)], start + ENDED);
        assert_eq!(flows.of([10, 96, 0, 2].into()), [flow(2)]);
        // Nothing more is heard: what was known stays known, however long.
        let mut other = flow(9);
        other.machine = [10, 96, 0, 3];
        flows.told(&[other], start + ENDED * 100);
        assert_eq!(flows.of([10, 96, 0, 2].into()), [flow(2)]);
    }

    #[test]
    fn those_of_a_lost_machine_wait_for_its_copy_and_not_for_ever() {
        let (mut flows, start) = (Flows::default(), Instant::now());
        flows.told(&[flow(1)], start);
        let machine = [10, 96, 0, 2].into();
        flows.forget_gone(|_| false, start);
        flows.forget_gone(|_| false, start + LINGERS / 2);
        assert_eq!(flows.of(machine), [flow(1)]);
        flows.forget_gone(|_| true, start + LINGERS);
        flows.forget_gone(|_| false, start + LINGERS * 2);
        assert_eq!(
            flows.of(machine),
            [flow(1)],
            "it was there again: counted anew"
        );
        flows.forget_gone(|_| false, start + LINGERS * 3);
        assert!(flows.of(machine).is_empty());
    }

    #[test]
    fn the_agent_after_this_one_knows_the_same() {
        let (mut flows, now) = (Flows::default(), Instant::now());
        let many: Vec<FlowKey> = (0..=u8::MAX).map(flow).collect();
        flows.told(&many, now);
        let after = Flows::restored(&flows.saved(), now);
        assert_eq!(after.saved(), flows.saved());
        assert_eq!(after.of([10, 96, 0, 2].into()).len(), many.len());
        assert!(Flows::restored(b"torn", now).saved().is_empty());
    }
}
