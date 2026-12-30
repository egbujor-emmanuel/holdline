//! An ingress node's part: which addresses it answers for, and what it keeps
//! for the machines that are away.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use holdline_maps::{Held, Node as Here, Owned};
use virtax_network_maps::FlowKey;

use crate::announce::Card;
use crate::beats::Lives;
use crate::config::Config;
use crate::flows::{self, Flows};
use crate::programs::{self, Programs};
use crate::queue::Queue;
use crate::view::View;

/// After taking an address a node says so this many times, a beat apart: one
/// announcement may be lost.
const ANNOUNCEMENTS: u8 = 3;
/// How long what comes for a machine that is away is kept for it. Nobody who
/// spoke to it waits for longer, or not for this.
const AWAITED: Duration = Duration::from_secs(300);

pub struct Ingress {
    /// The card to the outside.
    card: Card,
    /// Where what comes for the machines that are away waits.
    queue: Queue,
    stands: Stands,
    /// The addresses this node carries, and how often it has yet to say so.
    carried: BTreeMap<Ipv4Addr, u8>,
}

/// How the machines stand, as this node knows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stands {
    /// Since when each machine that is away is, by its address.
    away: BTreeMap<Ipv4Addr, Instant>,
    /// Those of them for whom something is still kept.
    awaited: BTreeSet<Ipv4Addr>,
    /// The connections of those.
    flows: Vec<FlowKey>,
}

impl Stands {
    /// What follows on this. A machine that is kept is away while no node that
    /// is `heard` says that it speaks there.
    fn next(&self, view: &View, known: &Flows, heard: impl Fn(&str) -> bool, now: Instant) -> Self {
        let mut next = Self::default();
        for (address, given) in view.given.iter().filter(|(_, given)| given.keep) {
            if known.speaks(given.private, &heard) {
                continue;
            }
            let since = self.away.get(address).copied().unwrap_or(now);
            next.away.insert(*address, since);
            if now.duration_since(since) < AWAITED {
                next.awaited.insert(*address);
            }
        }
        // There may be many, above all as an agent starts and has heard nobody.
        let share = usize::try_from(flows::share(next.awaited.len())).unwrap_or(flows::MOST);
        next.flows = next
            .awaited
            .iter()
            .flat_map(|address| known.of(view.given[address].private).iter().take(share))
            .copied()
            .collect();
        next
    }
}

impl Ingress {
    pub fn open(card: &str) -> anyhow::Result<Self> {
        Ok(Self {
            card: Card::open(card)?,
            queue: Queue::of_the_away()?,
            stands: Stands::default(),
            carried: BTreeMap::new(),
        })
    }

    /// Tells the programs of this node's card and queue.
    pub fn prepare(&self, programs: &mut Programs) -> anyhow::Result<()> {
        programs.set_node(Here {
            card: self.card.index,
            hardware: self.card.hardware,
            _pad: [0; 2],
            queue: self.queue.into,
        })?;
        programs.count_waiting(&self.queue)?;
        programs.bring_again(&self.queue)
    }

    /// Has this node answer for the addresses it carries by `carriers`, and
    /// keep what comes for those that are away.
    pub fn settle(
        &mut self,
        programs: &mut Programs,
        config: &Config,
        carriers: &BTreeMap<Ipv4Addr, Option<String>>,
        (view, lives, known): (&View, &Lives, &Flows),
    ) -> anyhow::Result<()> {
        let now = Instant::now();
        let stands = self
            .stands
            .next(view, known, |on| lives.is_close(on, now), now);
        // Soon: when a far end hears nothing it sends its last segment once
        // more, two round trips later. If that is kept, the far end learns at
        // once what is missing, and does not take what it sent for late.
        // Noted before they are asked for.
        if self.stands.flows != stands.flows {
            programs.set_awaited(&stands.flows)?;
        }
        let lease = programs::monotonic()
            + u64::try_from(config.gone_after().as_nanos()).unwrap_or(u64::MAX);
        let is_mine =
            |address: &Ipv4Addr| carriers[address].as_deref() == Some(config.name.as_str());
        let machines = view.given.iter().map(|(address, given)| {
            let owned = Owned {
                public: address.octets(),
                carrier: [0; 4],
                kept: 0,
                tap: 0,
            };
            (given.private, owned)
        });
        programs.set_machines(&machines.collect())?;
        let addresses = view.given.iter().map(|(address, given)| {
            let held = Held {
                machine: given.private.octets(),
                away: stands.awaited.contains(address).into(),
                until: if is_mine(address) { lease } else { 0 },
            };
            (*address, held)
        });
        programs.set_addresses(&addresses.collect())?;
        self.let_out(programs, stands)?;
        self.announce(view.given.keys().copied().filter(is_mine).collect());
        Ok(())
    }

    /// Has what came for a machine while it was away brought to it, once it is
    /// back, or no longer awaited. What waits for another goes to wait again as
    /// it comes out.
    fn let_out(&mut self, programs: &mut Programs, stands: Stands) -> anyhow::Result<()> {
        let before = std::mem::replace(&mut self.stands, stands);
        if before.awaited.is_subset(&self.stands.awaited) {
            return Ok(());
        }
        programs.count_waiting(&self.queue)?;
        self.queue.end_epoch()?;
        self.queue.let_go()
    }

    fn announce(&mut self, mine: Vec<Ipv4Addr>) {
        let mut carried = BTreeMap::new();
        for address in mine {
            let left = self.carried.get(&address).copied();
            let left = left.unwrap_or(ANNOUNCEMENTS);
            let said = left == 0 || self.is_announced(address);
            carried.insert(address, left - u8::from(left > 0 && said));
        }
        self.carried = carried;
    }

    /// Says to the outside that this node has the address. If it cannot now, it
    /// answers who asks, and says it again.
    fn is_announced(&self, address: Ipv4Addr) -> bool {
        let said = self.card.announce(address);
        if let Err(error) = &said {
            tracing::debug!(%address, "is not announced: {error:#}");
        }
        said.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Given;

    const ADDRESS: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 50);
    const PRIVATE: Ipv4Addr = Ipv4Addr::new(10, 96, 0, 2);

    fn known() -> Flows {
        let mut known = Flows::default();
        known.learn(PRIVATE, 2);
        known.speaks_on(PRIVATE, "w-0");
        known
    }

    fn view(keep: bool) -> View {
        let given = Given {
            machine: "mch_a".to_owned(),
            private: PRIVATE,
            keep,
            on: Some("w-0".to_owned()),
            to: None,
            carried: false,
            since: None,
        };
        View {
            given: BTreeMap::from([(ADDRESS, given)]),
            ..View::default()
        }
    }

    #[test]
    fn a_kept_machine_is_away_while_no_node_that_is_heard_says_it_speaks() {
        let (known, now) = (known(), Instant::now());
        let before = Stands::default();
        let here = before.next(&view(true), &known, |on| on == "w-0", now);
        assert_eq!(here, Stands::default());
        let away = before.next(&view(true), &known, |_| false, now);
        assert_eq!(away.away[&ADDRESS], now);
        assert_eq!(away.flows, known.of(PRIVATE));
        assert!(away.awaited.contains(&ADDRESS));
        // One that is not kept has nobody to wait for.
        let not_kept = before.next(&view(false), &known, |_| false, now);
        assert_eq!(not_kept, Stands::default());
    }

    #[test]
    fn the_connections_of_many_that_are_away_fit_in_the_map_together() {
        let mut known = Flows::default();
        let mut view = view(true);
        let one = view.given[&ADDRESS].clone();
        for number in 0..=u8::MAX {
            let private = Ipv4Addr::new(10, 96, 1, number);
            known.learn(private, 1000);
            let given = Given {
                private,
                ..one.clone()
            };
            view.given
                .insert(Ipv4Addr::new(198, 51, 100, number), given);
        }
        let away = Stands::default().next(&view, &known, |_| false, Instant::now());
        let each = |private: [u8; 4]| {
            away.flows
                .iter()
                .filter(|one| one.machine == private)
                .count()
        };
        assert!(away.flows.len() <= holdline_maps::MOST_TALKS as usize);
        assert!(each([10, 96, 1, 0]) > 200 && each([10, 96, 1, 255]) > 200);
    }

    #[test]
    fn what_comes_for_it_is_kept_for_a_while_and_not_for_ever() {
        let (known, start) = (known(), Instant::now());
        let first = Stands::default().next(&view(true), &known, |_| false, start);
        let late = start + AWAITED;
        let last = first.next(&view(true), &known, |_| false, late);
        assert_eq!(last.away[&ADDRESS], start, "it is away since then");
        assert!(last.awaited.is_empty() && last.flows.is_empty());
        // Back and lost again, it is awaited anew.
        let back = last.next(&view(true), &known, |_| true, late);
        let again = back.next(&view(true), &known, |_| false, late);
        assert!(again.awaited.contains(&ADDRESS));
    }
}
