//! An ingress node's part: which addresses it answers for, and what it keeps
//! for the machines that are away.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use anyhow::Context;
use holdline_maps::{Held, Node as Here, Owned, away};
use virtax_network_maps::FlowKey;

use crate::announce::Card;
use crate::beats::Lives;
use crate::config::Config;
use crate::flows::Flows;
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
                next.flows.extend_from_slice(known.of(given.private));
            }
        }
        next
    }

    /// Of what comes for the machine at `address`, what waits for it.
    fn waits(&self, address: Ipv4Addr, is_told: bool) -> u32 {
        match (self.awaited.contains(&address), is_told) {
            (false, _) => away::HERE,
            (true, true) => away::KNOWN,
            (true, false) => away::UNKNOWN,
        }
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
            .next(view, known, |on| lives.is_heard(on, now), now);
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
            };
            (given.private, owned)
        });
        programs.set_machines(&machines.collect())?;
        let addresses = view.given.iter().map(|(address, given)| {
            let held = Held {
                machine: given.private.octets(),
                away: stands.waits(*address, known.told(given.private).is_some()),
                until: if is_mine(address) { lease } else { 0 },
            };
            (*address, held)
        });
        programs.set_addresses(&addresses.collect())?;
        self.let_out(programs, stands)?;
        self.announce(view.given.keys().copied().filter(is_mine).collect())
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

    fn announce(&mut self, mine: Vec<Ipv4Addr>) -> anyhow::Result<()> {
        let mut carried = BTreeMap::new();
        for address in mine {
            let left = self.carried.get(&address).copied();
            let left = left.unwrap_or(ANNOUNCEMENTS);
            if left > 0 {
                self.card
                    .announce(address)
                    .with_context(|| format!("{address} is not announced"))?;
            }
            carried.insert(address, left.saturating_sub(1));
        }
        self.carried = carried;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::told_of;
    use crate::view::Given;

    const ADDRESS: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 50);
    const PRIVATE: Ipv4Addr = Ipv4Addr::new(10, 96, 0, 2);

    fn view(keep: bool) -> View {
        let given = Given {
            machine: "mch_a".to_owned(),
            private: PRIVATE,
            keep,
            on: Some("w-0".to_owned()),
            carried: false,
        };
        View {
            given: BTreeMap::from([(ADDRESS, given)]),
            ..View::default()
        }
    }

    #[test]
    fn a_kept_machine_is_away_while_no_node_that_is_heard_says_it_speaks() {
        let (known, now) = (told_of("w-0", PRIVATE, 2), Instant::now());
        let before = Stands::default();
        let here = before.next(&view(true), &known, |on| on == "w-0", now);
        assert_eq!(here, Stands::default());
        let away = before.next(&view(true), &known, |_| false, now);
        assert_eq!(away.away[&ADDRESS], now);
        assert_eq!(away.flows, known.of(PRIVATE));
        assert_eq!(away.waits(ADDRESS, true), away::KNOWN);
        assert_eq!(away.waits(ADDRESS, false), away::UNKNOWN);
        // One that is not kept has nobody to wait for.
        let not_kept = before.next(&view(false), &known, |_| false, now);
        assert_eq!(not_kept, Stands::default());
    }

    #[test]
    fn what_comes_for_it_is_kept_for_a_while_and_not_for_ever() {
        let (known, start) = (told_of("w-0", PRIVATE, 2), Instant::now());
        let first = Stands::default().next(&view(true), &known, |_| false, start);
        let late = start + AWAITED;
        let last = first.next(&view(true), &known, |_| false, late);
        assert_eq!(last.away[&ADDRESS], start, "it is away since then");
        assert!(last.awaited.is_empty() && last.flows.is_empty());
        assert_eq!(last.waits(ADDRESS, true), away::HERE);
        // Back and lost again, it is awaited anew.
        let back = last.next(&view(true), &known, |_| true, late);
        let again = back.next(&view(true), &known, |_| false, late);
        assert!(again.awaited.contains(&ADDRESS));
    }
}
