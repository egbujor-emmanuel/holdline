//! The connections a kept machine has opened, told by its worker to the
//! others: after a takeover its new worker has to know them, and the old one
//! can tell nobody any more.
//!
//! They are told as a whole, again and again, so what is told last is all there
//! is: a connection that has ended is not in it, and nobody has to say so. With
//! them goes whether the machine speaks there. An ingress node keeps what comes
//! for one that speaks nowhere.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use holdline_maps::{MOST_TALKS, Talk, ending};
use virtax_network_maps::FlowKey;

const TCP: u8 = 6;
/// A flow in the file, and one in a message that says once whose they are.
const SAVED: usize = 13;
const TOLD: usize = SAVED - 4;
/// What comes before the flows in a message.
const HEAD: usize = 17;
/// How long those of a machine that is there no more are remembered: its copy
/// may have to wait for room.
const LINGERS: Duration = Duration::from_secs(600);
/// So many in a message that it fits any link whole.
const IN_A_PART: usize = 128;
/// So many are told of one machine.
pub const MOST: usize = 4096;
/// So many are noted of one machine at most, those that ended among them, and
/// fewer where all that are kept here would not have as many.
const SHARE: u32 = 16_384;
/// So many before the first look.
pub const FIRST: u32 = 1024;
/// UDP has no end to be seen: this long after the machine's last word on it a
/// flow has ended, as in the kernel's own connection tracking.
const QUIET: Duration = Duration::from_secs(180);
/// How long one that has ended is left in the map, for its last segments.
const LEFT: Duration = Duration::from_secs(1);
/// How often all is told again when nothing has changed.
const AGAIN: Duration = Duration::from_secs(1);

/// The connections of each machine kept here, as they were at one look.
#[derive(Clone, Debug)]
pub struct Looked {
    pub at: Instant,
    pub of: BTreeMap<Ipv4Addr, Vec<FlowKey>>,
}

/// How many connections may be noted of each machine when `machines` are kept.
pub fn share(machines: usize) -> u32 {
    let each = MOST_TALKS / u32::try_from(machines.max(1)).unwrap_or(u32::MAX);
    each.min(SHARE)
}

/// What becomes of the connections noted here.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    pub told: BTreeMap<Ipv4Addr, Vec<FlowKey>>,
    pub forget: Vec<FlowKey>,
    /// How many more may be noted of each machine kept here.
    pub room: BTreeMap<Ipv4Addr, u32>,
}

/// Of what is noted here at `now`, on the kernel's clock, of the machines
/// `kept` here: what to tell, and what to forget. `opened` says of a flow that
/// is not TCP whether the machine has opened it.
///
/// One whose far end is gone without a word never ends. So of a machine that
/// has used most of its share the quietest are forgotten, and there is always
/// room for a new one.
pub fn chosen(
    talks: Vec<(FlowKey, Talk)>,
    kept: &BTreeSet<Ipv4Addr>,
    now: u64,
    opened: impl Fn(&FlowKey) -> bool,
) -> Chosen {
    let share = share(kept.len());
    // Each with when it was last used, and whether it is one to tell of.
    let mut open: BTreeMap<Ipv4Addr, Vec<(FlowKey, u64, bool)>> = BTreeMap::new();
    let mut forget = Vec::new();
    for (flow, talk) in talks {
        let silent = Duration::from_nanos(now.saturating_sub(talk.last));
        let is_tcp = flow.protocol == TCP;
        if !kept.contains(&flow.machine.into()) {
            forget.push(flow);
        } else if is_tcp && ending::is_over(talk.ended) {
            if silent > LEFT {
                forget.push(flow);
            }
        } else if !is_tcp && silent > QUIET {
            forget.push(flow);
        } else {
            // One that virtax has not noted may be about to be, for it waits
            // yet, or was never let out. It has a place all the same.
            let is_told = is_tcp || opened(&flow);
            open.entry(flow.machine.into())
                .or_default()
                .push((flow, talk.last, is_told));
        }
    }
    let most = usize::try_from(share / 4 * 3).unwrap_or(MOST);
    let mut room: BTreeMap<Ipv4Addr, u32> = kept.iter().map(|one| (*one, share)).collect();
    let told = open
        .into_iter()
        .map(|(machine, mut flows)| {
            flows.sort_unstable_by_key(|(flow, last, is_told)| {
                (!is_told, flow.protocol != TCP, std::cmp::Reverse(*last))
            });
            if flows.len() > most {
                forget.extend(flows.drain(most..).map(|(flow, _, _)| flow));
            }
            let noted = u32::try_from(flows.len()).unwrap_or(share);
            room.insert(machine, share.saturating_sub(noted));
            let told = flows.into_iter().filter(|(_, _, is_told)| *is_told);
            let mut flows: Vec<FlowKey> = told.map(|(flow, _, _)| flow).take(MOST).collect();
            // The same connections are the same list, whichever spoke last.
            flows.sort_unstable_by_key(saved);
            (machine, flows)
        })
        .collect();
    Chosen { told, forget, room }
}

/// How a machine stands on the worker that tells of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Here {
    /// It is held: nothing it says leaves.
    Held,
    /// A point of it is safe and it speaks, but which connections it has open
    /// is not known here yet.
    Speaks,
    /// It speaks, and these are its connections.
    With(Vec<FlowKey>),
}

/// What this node has told of its machines, so that it tells what is new at
/// once and the rest once in a while.
#[derive(Debug, Default)]
pub struct Telling {
    told: HashMap<Ipv4Addr, (Here, Instant)>,
}

impl Telling {
    /// The messages that are due. `round` is another at each call.
    pub fn due(&mut self, here: Vec<(Ipv4Addr, Here)>, round: u64, now: Instant) -> Vec<Vec<u8>> {
        self.told
            .retain(|machine, _| here.iter().any(|(one, _)| one == machine));
        let mut due = Vec::new();
        for (machine, stands) in here {
            let known = self
                .told
                .get(&machine)
                .is_some_and(|(told, at)| *told == stands && now.duration_since(*at) < AGAIN);
            if !known {
                due.extend(written(machine, &stands, round));
                self.told.insert(machine, (stands, now));
            }
        }
        due
    }
}

fn written(machine: Ipv4Addr, stands: &Here, round: u64) -> Vec<Vec<u8>> {
    let (how, flows): (u8, &[FlowKey]) = match stands {
        Here::Held => (0, &[]),
        Here::Speaks => (1, &[]),
        Here::With(flows) => (2, flows),
    };
    let parts: Vec<&[FlowKey]> = if flows.is_empty() {
        vec![&[]]
    } else {
        flows.chunks(IN_A_PART).collect()
    };
    let of = u16::try_from(parts.len()).unwrap_or(u16::MAX);
    (0..of)
        .zip(parts)
        .map(|(part, flows)| {
            let mut bytes = Vec::with_capacity(HEAD + flows.len() * TOLD);
            bytes.extend_from_slice(&machine.octets());
            bytes.push(how);
            bytes.extend_from_slice(&round.to_be_bytes());
            bytes.extend_from_slice(&part.to_be_bytes());
            bytes.extend_from_slice(&of.to_be_bytes());
            for flow in flows {
                bytes.extend_from_slice(&saved(flow)[SAVED - TOLD..]);
            }
            bytes
        })
        .collect()
}

/// One message, or a part of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub machine: Ipv4Addr,
    how: u8,
    round: u64,
    part: u16,
    of: u16,
    flows: Vec<FlowKey>,
}

pub fn read(bytes: &[u8]) -> Option<Word> {
    let (machine, rest) = bytes.split_first_chunk::<4>()?;
    let (&[how], rest) = rest.split_first_chunk::<1>()?;
    let (round, rest) = rest.split_first_chunk::<8>()?;
    let (part, rest) = rest.split_first_chunk::<2>()?;
    let (of, rest) = rest.split_first_chunk::<2>()?;
    let (flows, torn) = rest.as_chunks::<TOLD>();
    if how > 2 || !torn.is_empty() || flows.len() > IN_A_PART {
        return None;
    }
    let flow = |bytes: &[u8; TOLD]| {
        let mut whole = [0; SAVED];
        whole[..4].copy_from_slice(machine);
        whole[4..].copy_from_slice(bytes);
        restored(&whole)
    };
    Some(Word {
        machine: (*machine).into(),
        how,
        round: u64::from_be_bytes(*round),
        part: u16::from_be_bytes(*part),
        of: u16::from_be_bytes(*of),
        flows: flows.iter().map(flow).collect(),
    })
}

fn saved(flow: &FlowKey) -> [u8; SAVED] {
    let ([a, b, c, d], [e, f, g, h]) = (flow.machine, flow.caller);
    let ([i, j], [k, l]) = (flow.machine_port, flow.caller_port);
    [a, b, c, d, e, f, g, h, i, j, k, l, flow.protocol]
}

fn restored(&[a, b, c, d, e, f, g, h, i, j, k, l, protocol]: &[u8; SAVED]) -> FlowKey {
    FlowKey {
        machine: [a, b, c, d],
        caller: [e, f, g, h],
        machine_port: [i, j],
        caller_port: [k, l],
        protocol,
        _pad: [0; 3],
    }
}

/// A message that has come in part.
#[derive(Debug)]
struct Coming {
    machine: Ipv4Addr,
    round: u64,
    next: u16,
    flows: Vec<FlowKey>,
}

/// What the others have told.
#[derive(Debug, Default)]
pub struct Flows {
    of: BTreeMap<Ipv4Addr, Vec<FlowKey>>,
    /// The node on which each machine speaks, as far as is known.
    speaks: HashMap<Ipv4Addr, String>,
    /// By the node it comes from.
    coming: HashMap<String, Coming>,
    /// The machine that has each address, by its id.
    whose: HashMap<Ipv4Addr, String>,
    /// Since when a machine that is known of is there no more.
    gone: HashMap<Ipv4Addr, Instant>,
}

/// The machines that have an address of their own now, by their private ones:
/// the id of each, and whether it is the copy of a lost one.
pub type There<'v> = BTreeMap<Ipv4Addr, (&'v str, bool)>;

impl Flows {
    /// Takes what the node `from` says of a machine on it. The connections are
    /// taken once every part has come, in order; one that is lost comes again
    /// with the next round.
    pub fn hear(&mut self, from: &str, word: Word) {
        if word.how == 0 {
            if self.speaks.get(&word.machine).is_some_and(|on| on == from) {
                self.speaks.remove(&word.machine);
            }
            return;
        }
        if self.speaks.get(&word.machine).is_none_or(|on| on != from) {
            self.speaks.insert(word.machine, from.to_owned());
        }
        if word.how == 1 {
            return;
        }
        let before = self.coming.remove(from);
        let mut coming = match before {
            _ if word.part == 0 => Coming {
                machine: word.machine,
                round: word.round,
                next: 0,
                flows: Vec::new(),
            },
            Some(before)
                if (before.machine, before.round, before.next)
                    == (word.machine, word.round, word.part) =>
            {
                before
            }
            _ => return,
        };
        coming.next += 1;
        coming.flows.extend(word.flows);
        if coming.next >= word.of {
            self.of.insert(word.machine, coming.flows);
        } else if coming.flows.len() < MOST {
            self.coming.insert(from.to_owned(), coming);
        }
    }

    /// Whether the machine speaks on a node that is `heard`.
    pub fn speaks(&self, machine: Ipv4Addr, heard: impl Fn(&str) -> bool) -> bool {
        self.speaks.get(&machine).is_some_and(|on| heard(on))
    }

    /// Its connections, if anyone has told of them, be it that it has none.
    pub fn told(&self, machine: Ipv4Addr) -> Option<&[FlowKey]> {
        self.of.get(&machine).map(Vec::as_slice)
    }

    pub fn of(&self, machine: Ipv4Addr) -> &[FlowKey] {
        self.told(machine).unwrap_or_default()
    }

    /// Forgets the machines that have not been `there` for [`LINGERS`], and
    /// what was known of one whose address another has now: only a copy has
    /// the connections of the one before it.
    pub fn settle(&mut self, there: &There<'_>, now: Instant) {
        for (address, (machine, is_copy)) in there {
            if self.whose.get(address).is_none_or(|whose| whose != machine) {
                let before = self.whose.insert(*address, (*machine).to_owned());
                if before.is_some() && !is_copy {
                    self.of.remove(address);
                }
            }
        }
        let gone = &mut self.gone;
        self.of.retain(|machine, _| {
            if there.contains_key(machine) {
                gone.remove(machine);
                return true;
            }
            now.duration_since(*gone.entry(*machine).or_insert(now)) < LINGERS
        });
        let of = &self.of;
        gone.retain(|machine, _| of.contains_key(machine));
        self.speaks
            .retain(|machine, _| there.contains_key(machine) || of.contains_key(machine));
        self.whose
            .retain(|machine, _| there.contains_key(machine) || of.contains_key(machine));
    }

    /// All that is known, for the agent after this one; the same bytes for
    /// the same connections.
    pub fn saved(&self) -> Vec<u8> {
        self.of.values().flatten().flat_map(saved).collect()
    }

    /// What the agent before this one knew, when its bytes are whole.
    pub fn restored(bytes: &[u8]) -> Self {
        let mut flows = Self::default();
        let (all, torn) = bytes.as_chunks::<SAVED>();
        if torn.is_empty() {
            for flow in all.iter().map(restored) {
                flows.of.entry(flow.machine.into()).or_default().push(flow);
            }
        }
        flows
    }
}

#[cfg(test)]
impl Flows {
    /// Knows of so many connections of a machine.
    pub fn learn(&mut self, machine: Ipv4Addr, count: u16) {
        let flow = |port: u16| FlowKey {
            machine: machine.octets(),
            caller: [203, 0, 113, 200],
            machine_port: port.to_be_bytes(),
            caller_port: [1, 187],
            protocol: TCP,
            _pad: [0; 3],
        };
        self.of.insert(machine, (0..count).map(flow).collect());
    }

    pub fn speaks_on(&mut self, machine: Ipv4Addr, node: &str) {
        self.speaks.insert(machine, node.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MACHINE: Ipv4Addr = Ipv4Addr::new(10, 96, 0, 2);
    const SECOND: u64 = 1_000_000_000;

    fn flow(port: u16) -> FlowKey {
        FlowKey {
            machine: MACHINE.octets(),
            caller: [203, 0, 113, 200],
            machine_port: port.to_be_bytes(),
            caller_port: [1, 187],
            protocol: TCP,
            _pad: [0; 3],
        }
    }

    fn many(count: usize) -> Vec<FlowKey> {
        (0..u16::MAX).take(count).map(flow).collect()
    }

    fn talk(last: u64, ended: u32) -> Talk {
        Talk {
            last,
            ended,
            _pad: 0,
        }
    }

    fn kept() -> BTreeSet<Ipv4Addr> {
        BTreeSet::from([MACHINE])
    }

    fn told(flows: &mut Flows, from: &str, stands: &Here, round: u64) {
        for part in written(MACHINE, stands, round) {
            flows.hear(from, read(&part).expect("a whole part"));
        }
    }

    #[test]
    fn a_part_is_read_as_it_was_written_and_a_torn_one_is_not() {
        let part = &written(MACHINE, &Here::With(many(2)), 9)[0];
        let word = read(part).expect("a whole part");
        assert_eq!((word.machine, word.round, word.of), (MACHINE, 9, 1));
        assert_eq!(word.flows, many(2));
        assert_eq!(read(&part[..part.len() - 1]), None);
        assert_eq!(read(&part[..HEAD - 1]), None);
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn a_part_fits_a_link_that_takes_1280_bytes() {
        let parts = written(MACHINE, &Here::With(many(MOST)), 0);
        assert_eq!(parts.len(), MOST / IN_A_PART);
        // The tag, the time, the longest name of a node, and the headers.
        assert!(parts.iter().all(|part| part.len() + 25 + 43 + 28 <= 1280));
    }

    #[test]
    fn what_is_told_last_is_all_there_is() {
        let mut flows = Flows::default();
        told(&mut flows, "w-0", &Here::With(many(300)), 1);
        assert_eq!(flows.of(MACHINE), many(300));
        told(&mut flows, "w-0", &Here::With(many(1)), 2);
        assert_eq!(flows.of(MACHINE), many(1));
        told(&mut flows, "w-1", &Here::Speaks, 3);
        assert_eq!(flows.of(MACHINE), many(1), "they are not known there yet");
        told(&mut flows, "w-1", &Here::With(Vec::new()), 4);
        assert!(flows.of(MACHINE).is_empty());
    }

    #[test]
    fn a_round_of_which_a_part_is_lost_or_comes_twice_changes_nothing() {
        let mut flows = Flows::default();
        told(&mut flows, "w-0", &Here::With(many(1)), 1);
        let parts: Vec<Word> = written(MACHINE, &Here::With(many(300)), 2)
            .iter()
            .filter_map(|part| read(part))
            .collect();
        for order in [&[0, 2][..], &[1, 2], &[0, 0, 2], &[0, 1, 1, 2]] {
            for part in order {
                flows.hear("w-0", parts[*part].clone());
            }
            assert_eq!(flows.of(MACHINE), many(1), "{order:?}");
        }
        // Another round's part does not fit between.
        flows.hear("w-0", parts[0].clone());
        flows.hear(
            "w-0",
            Word {
                round: 3,
                ..parts[1].clone()
            },
        );
        flows.hear("w-0", parts[2].clone());
        assert_eq!(flows.of(MACHINE), many(1));
    }

    #[test]
    fn a_machine_speaks_where_it_was_last_said_to_and_the_node_is_heard() {
        let mut flows = Flows::default();
        assert!(!flows.speaks(MACHINE, |_| true));
        told(&mut flows, "w-0", &Here::Speaks, 1);
        assert!(flows.speaks(MACHINE, |on| on == "w-0"));
        assert!(!flows.speaks(MACHINE, |_| false), "its server is silent");
        told(&mut flows, "w-1", &Here::Held, 2);
        assert!(flows.speaks(MACHINE, |on| on == "w-0"));
        told(&mut flows, "w-1", &Here::Speaks, 3);
        assert!(flows.speaks(MACHINE, |on| on == "w-1"));
        told(&mut flows, "w-0", &Here::Held, 4);
        assert!(flows.speaks(MACHINE, |on| on == "w-1"), "the old one held");
        told(&mut flows, "w-1", &Here::Held, 5);
        assert!(!flows.speaks(MACHINE, |_| true));
    }

    #[test]
    fn what_is_new_is_told_at_once_and_the_rest_once_a_second() {
        let (mut telling, start) = (Telling::default(), Instant::now());
        let mut due = |stands: Here, after: Duration| {
            telling.due(vec![(MACHINE, stands)], 1, start + after).len()
        };
        let tenth = Duration::from_millis(100);
        assert_eq!(due(Here::Held, Duration::ZERO), 1);
        assert_eq!(due(Here::Held, tenth), 0);
        assert_eq!(due(Here::With(many(200)), tenth * 2), 2);
        assert_eq!(due(Here::With(many(200)), tenth * 3), 0);
        assert_eq!(due(Here::With(many(200)), tenth * 12), 2);
    }

    #[test]
    fn a_connection_both_have_closed_is_not_told_and_later_forgotten() {
        let talks = vec![
            (flow(1), talk(0, 0)),
            (flow(2), talk(0, ending::BY_THE_MACHINE)),
            (flow(3), talk(0, 3)),
            (flow(4), talk(100 * SECOND, ending::RESET)),
        ];
        let chosen = chosen(talks, &kept(), 100 * SECOND, |_| false);
        assert_eq!(chosen.told[&MACHINE], [flow(1), flow(2)]);
        assert_eq!(
            chosen.forget,
            [flow(3)],
            "the other has ended only just now"
        );
    }

    #[test]
    fn udp_is_told_while_it_is_used_and_the_machine_began_it() {
        let udp = |port| FlowKey {
            protocol: 17,
            ..flow(port)
        };
        let talks = vec![
            (udp(1), talk(0, 0)),
            (udp(2), talk(100 * SECOND, 0)),
            (udp(3), talk(100 * SECOND, 0)),
        ];
        let chosen = chosen(talks, &kept(), 200 * SECOND, |flow| *flow != udp(3));
        assert_eq!(chosen.told[&MACHINE], [udp(2)]);
        assert_eq!(chosen.forget, [udp(1)]);
    }

    #[test]
    fn of_too_many_the_ones_used_last_are_told_and_tcp_before_all_else() {
        let udp = FlowKey {
            protocol: 17,
            ..flow(0)
        };
        let mut talks: Vec<(FlowKey, Talk)> = (0..u16::MAX)
            .take(MOST + 1)
            .map(|port| (flow(port), talk(u64::from(port), 0)))
            .collect();
        talks.push((udp, talk(SECOND, 0)));
        let told = &chosen(talks, &kept(), SECOND, |_| true).told[&MACHINE];
        assert_eq!(told.len(), MOST);
        assert!(!told.contains(&flow(0)) && !told.contains(&udp));
    }

    #[test]
    fn one_machine_with_too_many_makes_room_among_its_own_and_takes_none_from_another() {
        let other = Ipv4Addr::new(10, 96, 0, 3);
        let its = FlowKey {
            machine: other.octets(),
            ..flow(1)
        };
        // The other's is the oldest of all, as one that is seldom used.
        let mut talks: Vec<(FlowKey, Talk)> = (0..u16::MAX)
            .take(SHARE as usize)
            .map(|port| (flow(port), talk(u64::from(port) + 1, 0)))
            .collect();
        talks.push((its, talk(0, 0)));
        let kept = BTreeSet::from([MACHINE, other]);
        let chosen = chosen(talks, &kept, SECOND, |_| true);
        assert_eq!(chosen.told[&other], [its]);
        assert_eq!(chosen.forget.len(), SHARE as usize / 4);
        assert!(chosen.forget.contains(&flow(0)) && !chosen.forget.contains(&its));
        assert_eq!(
            chosen.room,
            [(MACHINE, SHARE / 4), (other, SHARE - 1)].into()
        );
    }

    #[test]
    fn what_is_not_told_of_takes_up_the_share_as_well() {
        // UDP to a neighbour: virtax notes none of it as opened.
        let talks: Vec<(FlowKey, Talk)> = (0..u16::MAX)
            .take(SHARE as usize)
            .map(|port| FlowKey {
                protocol: 17,
                ..flow(port)
            })
            .map(|flow| (flow, talk(SECOND, 0)))
            .chain([(flow(1), talk(0, 0))])
            .collect();
        let chosen = chosen(talks, &kept(), SECOND, |_| false);
        assert_eq!(chosen.told[&MACHINE], [flow(1)], "TCP goes before all that");
        assert_eq!(chosen.room[&MACHINE], SHARE / 4);
        assert_eq!(chosen.forget.len(), SHARE as usize / 4 + 1);
    }

    #[test]
    fn the_shares_of_all_fit_in_the_map_together() {
        for machines in [0, 1, 4, 5, 100, 5_000] {
            let all = u64::from(share(machines)) * machines as u64;
            assert!(all <= u64::from(MOST_TALKS), "{machines}");
        }
    }

    #[test]
    fn those_of_a_machine_that_is_kept_here_no_more_are_forgotten() {
        let talks = vec![(flow(1), talk(SECOND, 0))];
        let chosen = chosen(talks, &BTreeSet::new(), SECOND, |_| true);
        assert!(chosen.told.is_empty() && chosen.room.is_empty());
        assert_eq!(chosen.forget, [flow(1)]);
    }

    #[test]
    fn those_of_a_lost_machine_wait_for_its_copy_and_not_for_ever() {
        let (mut flows, start) = (Flows::default(), Instant::now());
        told(&mut flows, "w-0", &Here::With(many(1)), 1);
        let (none, there) = (There::new(), There::from([(MACHINE, ("mch_a", false))]));
        flows.settle(&none, start);
        flows.settle(&none, start + LINGERS / 2);
        assert_eq!(flows.of(MACHINE), many(1));
        flows.settle(&there, start + LINGERS);
        flows.settle(&none, start + LINGERS * 2);
        assert_eq!(
            flows.of(MACHINE),
            many(1),
            "it was there again: counted anew"
        );
        flows.settle(&none, start + LINGERS * 3);
        assert!(flows.of(MACHINE).is_empty());
    }

    #[test]
    fn a_copy_has_the_connections_of_the_one_before_and_a_new_machine_has_not() {
        let now = Instant::now();
        for (is_copy, left) in [(true, many(3)), (false, Vec::new())] {
            let mut flows = Flows::default();
            told(&mut flows, "w-0", &Here::With(many(3)), 1);
            flows.settle(&There::from([(MACHINE, ("mch_a", false))]), now);
            assert_eq!(flows.of(MACHINE), many(3), "the first that is heard of");
            flows.settle(&There::new(), now);
            flows.settle(&There::from([(MACHINE, ("mch_b", is_copy))]), now);
            assert_eq!(flows.of(MACHINE), left);
        }
    }

    #[test]
    fn the_agent_after_this_one_knows_the_same() {
        let mut flows = Flows::default();
        told(&mut flows, "w-0", &Here::With(many(300)), 1);
        let after = Flows::restored(&flows.saved());
        assert_eq!(after.saved(), flows.saved());
        assert_eq!(after.of(MACHINE), many(300));
        assert!(Flows::restored(b"torn").saved().is_empty());
    }
}
