//! This node's part: the maps and the taps here are made to say what the
//! cluster wants and who lives.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use holdline_maps::{Held, Node as Here, Owned};
use tokio::sync::watch;
use virtax::Client;
use virtax_network_maps::FlowKey;

use crate::announce::Card;
use crate::beats::{self, Lives};
use crate::config::Config;
use crate::flows::{Flows, Here as Stands, Looked};
use crate::keep::{Keeper, Kept, forget_points};
use crate::programs::{self, Programs};
use crate::queue::Queue;
use crate::raw::Raw;
use crate::run::ASK;
use crate::view::{Given, Refused, Role, Stand, View, Whose, Word, stand};
use crate::{host, queue, state, wake};

/// After taking an address a node says so this many times, a beat apart: one
/// announcement may be lost.
const ANNOUNCEMENTS: u8 = 3;

/// A machine that comes is here within this time of its tap.
const COMES: Duration = Duration::from_secs(30);
/// How long a tap at the address of a kept machine that is there no more is
/// taken for that of its copy, until the cluster says whose it is.
const LATELY: Duration = Duration::from_secs(120);
/// How long what comes for a machine that is away is kept for it. Nobody who
/// spoke to it waits for longer, or not for this.
const AWAITED: Duration = Duration::from_secs(300);

/// A tap whose machine's output waits.
struct Tap {
    whose: Whose,
    tap: u32,
    queue: Queue,
    /// Lets it go, where the machine is this worker's to keep.
    keeper: Option<Keeper>,
    stirring: Stirring,
}

/// How far the connections of a machine that has begun to be kept here are
/// stirred.
enum Stirring {
    Asleep,
    /// It is looked which it has.
    Looking(Arc<OnceLock<Vec<FlowKey>>>),
    /// Since then they are noted among those of the machines kept here.
    Awake(Instant),
}

/// This node's part.
pub struct Node<'c> {
    config: &'c Config,
    client: watch::Receiver<Option<Client>>,
    /// The taps held here, by their machines' private addresses.
    taps: BTreeMap<Ipv4Addr, Tap>,
    /// The taps of the machines that matter here, by their private addresses,
    /// and when each was first seen.
    seen: BTreeMap<Ipv4Addr, (u32, Instant)>,
    /// The private addresses of kept machines, and when each was last one's.
    lately: BTreeMap<Ipv4Addr, Instant>,
    /// The machines that were here a round ago.
    here: BTreeSet<String>,
    programs: Programs,
    card: Option<Card>,
    raw: Raw,
    /// The machines the host's rules were last written for.
    marked: Option<BTreeSet<Ipv4Addr>>,
    /// The addresses this node carries, and how often it has yet to say so.
    carried: BTreeMap<Ipv4Addr, u8>,
    carriers: BTreeMap<Ipv4Addr, Option<String>>,
    /// On an ingress node, where what comes for the machines that are away
    /// waits, and since when each of them is.
    queue: Option<Queue>,
    away: BTreeMap<Ipv4Addr, Instant>,
    looked: Instant,
}

impl<'c> Node<'c> {
    pub fn start(
        config: &'c Config,
        client: watch::Receiver<Option<Client>>,
    ) -> anyhow::Result<Self> {
        let card = match (config.role, config.card.as_deref()) {
            (Role::Ingress, Some(card)) => Some(Card::open(card)?),
            _ => None,
        };
        let queue = match config.role {
            Role::Ingress => Some(Queue::of_the_away()?),
            Role::Worker => None,
        };
        let programs = Self::programs(config, card.as_ref(), queue.as_ref())?;
        let mut node = Self {
            config,
            client,
            taps: BTreeMap::new(),
            seen: BTreeMap::new(),
            lately: BTreeMap::new(),
            here: BTreeSet::new(),
            programs,
            card,
            raw: Raw::open()?,
            marked: None,
            carried: BTreeMap::new(),
            carriers: BTreeMap::new(),
            queue,
            away: BTreeMap::new(),
            looked: Instant::now(),
        };
        if config.role == Role::Worker {
            node.take_up()?;
        }
        tracing::info!(node = %config.name, role = ?config.role, "running beside virtax");
        Ok(node)
    }

    /// Takes up the taps that an agent before this one left held, for the
    /// cluster's word to say what becomes of them. A queue whose tap is gone
    /// went with nobody: it is removed.
    fn take_up(&mut self) -> anyhow::Result<()> {
        for tap in queue::taps()? {
            if !host::device(tap).is_some() {
                let queue = Queue::of(tap)?;
                self.programs.stop_holding(tap, &queue)?;
                queue.remove()?;
            } else if let Some(private) = self.programs.at(tap)? {
                self.hold(private, tap)?;
            }
        }
        Ok(())
    }

    fn programs(
        config: &Config,
        card: Option<&Card>,
        queue: Option<&Queue>,
    ) -> anyhow::Result<Programs> {
        let mut programs = Programs::load(config.role)?;
        if let Some(card) = card {
            programs.set_node(Here {
                card: card.index,
                hardware: card.hardware,
                _pad: [0; 2],
                queue: queue.map_or(0, |queue| queue.into),
            })?;
        }
        if let Some(queue) = queue {
            programs.bring_again(queue)?;
        }
        if config.role == Role::Worker {
            host::way_out(programs.network()?.mtu)?;
        }
        programs.attach(config.card.as_deref())?;
        Ok(programs)
    }

    pub fn settle(
        &mut self,
        view: &View,
        asked: Option<Instant>,
        lives: &Lives,
        known: &mut Flows,
    ) -> anyhow::Result<()> {
        let now = Instant::now();
        if now.duration_since(self.looked) >= ASK {
            self.looked = now;
            if self.programs.stale() {
                tracing::info!("virtax made its maps anew: the programs are loaded over them");
                self.programs =
                    Self::programs(self.config, self.card.as_ref(), self.queue.as_ref())?;
            }
        }
        // One that hears nobody is itself the one cut off: the others have
        // shared out its addresses.
        let hears_someone = view.nodes.len() < 2
            || view
                .nodes
                .iter()
                .any(|node| node.name != self.config.name && lives.is_there(&node.name, now));
        let is_there = |name: &str| {
            if name == self.config.name {
                hears_someone
            } else {
                lives.is_there(name, now)
            }
        };
        let there: BTreeMap<&str, Ipv4Addr> = view
            .nodes
            .iter()
            .filter(|node| node.role == Role::Ingress && is_there(&node.name))
            .map(|node| (node.name.as_str(), node.at))
            .collect();
        let carriers: BTreeMap<Ipv4Addr, Option<String>> = view
            .given
            .keys()
            .map(|address| {
                let carrier = beats::carrier(*address, there.keys().copied());
                (*address, carrier.map(ToOwned::to_owned))
            })
            .collect();
        for (address, carrier) in &carriers {
            if self.carriers.get(address) != Some(carrier) {
                tracing::info!(%address, carrier = carrier.as_deref().unwrap_or("none"), "is carried by");
            }
        }
        self.carriers = carriers;
        let given = view.given.values();
        let machines = given
            .map(|given| (given.private, (given.machine.as_str(), given.carried)))
            .collect();
        known.settle(&machines, now);
        match self.config.role {
            Role::Worker => self.settle_worker(view, asked, &there, known),
            Role::Ingress => self.settle_ingress(view, lives, known),
        }
    }

    pub fn state(&self, view: &View, lives: &Lives, refused: &[Refused]) -> state::State {
        let now = Instant::now();
        let age = |given: &Given| {
            let since = self
                .taps
                .get(&given.private)?
                .keeper
                .as_ref()?
                .safe_since()?;
            u64::try_from(now.duration_since(since).as_millis()).ok()
        };
        state::State {
            at: SystemTime::now(),
            node: self.config.name.clone(),
            others: view
                .nodes
                .iter()
                .filter(|node| node.name != self.config.name)
                .map(|node| (node.name.clone(), lives.is_there(&node.name, now)))
                .collect(),
            addresses: view
                .given
                .iter()
                .map(|(address, given)| state::Address {
                    address: *address,
                    machine: given.machine.clone(),
                    on: given.on.clone(),
                    carrier: self.carriers.get(address).cloned().flatten(),
                    keep: given.keep,
                    safe_ms: age(given),
                })
                .collect(),
            refused: refused
                .iter()
                .map(|refused| (refused.id.clone(), refused.why.clone()))
                .collect(),
        }
    }

    fn settle_worker(
        &mut self,
        view: &View,
        asked: Option<Instant>,
        there: &BTreeMap<&str, Ipv4Addr>,
        known: &Flows,
    ) -> anyhow::Result<()> {
        // Held before it may send under its address, never after.
        let now = Instant::now();
        self.lately
            .retain(|_, last| now.duration_since(*last) < LATELY);
        let kept = view.given.values().filter(|given| given.keep);
        self.lately.extend(kept.map(|given| (given.private, now)));
        let matter: Vec<Ipv4Addr> = view
            .given
            .values()
            .map(|given| given.private)
            .chain(self.lately.keys().copied())
            .collect();
        let fresh = self.look(matter, asked)?;
        self.settle_kept(view, &fresh)?;
        self.settle_arrived(view, &fresh, known)?;
        self.wake(known)?;
        let machines = view
            .given
            .iter()
            .map(|(address, given)| {
                let carrier = self.carriers[address]
                    .as_deref()
                    .and_then(|name| there.get(name))
                    .map_or([0; 4], Ipv4Addr::octets);
                let owned = Owned {
                    public: address.octets(),
                    carrier,
                };
                (given.private, owned)
            })
            .collect();
        self.programs.set_machines(&machines)?;
        let marked: BTreeSet<Ipv4Addr> = machines.keys().copied().collect();
        if self.marked.as_ref() != Some(&marked) {
            host::mark(&marked, &self.config.beside)?;
            self.marked = Some(marked);
        }
        let untied = self
            .programs
            .untie(|machine| machines.contains_key(&machine))?;
        if untied > 0 {
            tracing::info!(
                untied,
                "connections of machines that moved here need their old worker no more"
            );
        }
        Ok(())
    }

    /// Looks at the taps of these machines and of those held here, and answers
    /// the ones that were there before the cluster was asked: what it said is
    /// of the machines they are of.
    fn look(
        &mut self,
        matter: Vec<Ipv4Addr>,
        asked: Option<Instant>,
    ) -> anyhow::Result<BTreeSet<Ipv4Addr>> {
        let now = Instant::now();
        let all: BTreeSet<Ipv4Addr> = matter
            .into_iter()
            .chain(self.taps.keys().copied())
            .collect();
        let mut seen = BTreeMap::new();
        for private in all {
            if let Some(tap) = self.programs.tap(private)? {
                let before = self.seen.get(&private).filter(|(was, _)| *was == tap);
                seen.insert(private, before.copied().unwrap_or((tap, now)));
            }
        }
        self.seen = seen;
        Ok(self
            .seen
            .iter()
            .filter(|(_, (_, since))| asked.is_some_and(|asked| asked > *since))
            .map(|(private, _)| *private)
            .collect())
    }

    /// Whether a machine has just come here that is held until the cluster says
    /// whose it is to keep. One that is still held later is an old copy.
    pub fn waits_for_word(&self) -> bool {
        self.taps.iter().any(|(private, held)| {
            held.keeper.is_none()
                && self
                    .seen
                    .get(private)
                    .is_some_and(|(_, since)| since.elapsed() < COMES)
        })
    }

    /// Holds what the kept machines here send, and keeps those that run here.
    fn settle_kept(&mut self, view: &View, fresh: &BTreeSet<Ipv4Addr>) -> anyhow::Result<()> {
        let all: BTreeSet<Ipv4Addr> = self
            .taps
            .keys()
            .copied()
            .chain(self.lately.keys().copied())
            .collect();
        for private in all {
            let tap = self.seen.get(&private).map(|(tap, _)| *tap);
            let word = match view.word(private) {
                Word::Nobody if self.lately.contains_key(&private) => Word::Nobodys,
                word => word,
            };
            if self
                .taps
                .get(&private)
                .is_some_and(|held| Some(held.tap) != tap)
            {
                self.free(private, word)?;
            }
            let Some(tap) = tap else { continue };
            let held = self.taps.get(&private).map(|held| &held.whose);
            match stand(word, fresh.contains(&private), held, &self.config.name) {
                Stand::Free => self.free(private, word)?,
                Stand::Hold => {
                    let held = self.hold(private, tap)?;
                    if let Some(keeper) = held.keeper.take() {
                        tracing::warn!(machine = %keeper.kept.machine, "is not this worker's to keep any more: what it sends here waits");
                    }
                }
                Stand::Keep => self.keep(private, tap, word)?,
            }
        }
        Ok(())
    }

    /// Has what comes out of `tap` wait, if it does not yet.
    fn hold(&mut self, private: Ipv4Addr, tap: u32) -> anyhow::Result<&mut Tap> {
        match self.taps.entry(private) {
            Entry::Occupied(held) => Ok(held.into_mut()),
            Entry::Vacant(free) => {
                let queue = Queue::of(tap)?;
                self.programs.hold(tap, &queue)?;
                Ok(free.insert(Tap {
                    whose: None,
                    tap,
                    queue,
                    keeper: None,
                    stirring: Stirring::Asleep,
                }))
            }
        }
    }

    fn keep(&mut self, private: Ipv4Addr, tap: u32, word: Word<'_>) -> anyhow::Result<()> {
        let client = self.client.borrow().clone();
        let on = self.config.name.clone();
        let held = self.hold(private, tap)?;
        let Word::Given(given) = word else {
            return Ok(());
        };
        held.whose = Some(given.machine.clone());
        let Some(client) = client else {
            return Ok(());
        };
        let kept = Kept {
            machine: given.machine.clone(),
            private,
            on,
        };
        if held.keeper.is_none() {
            held.keeper = Some(Keeper::start(client, kept, tap, held.queue.clone()));
            held.stirring = Stirring::Asleep;
        }
        Ok(())
    }

    /// Ends the holding at a tap that is gone, or whose machine is a kept one
    /// no more.
    fn free(&mut self, private: Ipv4Addr, word: Word<'_>) -> anyhow::Result<()> {
        let Some(held) = self.taps.remove(&private) else {
            return Ok(());
        };
        let kept = held.keeper.as_ref().map(|keeper| keeper.kept.clone());
        // It asks for no other point from here on, and leaves the queue alone.
        drop(held.keeper);
        let whose = held.whose.as_deref().unwrap_or("one not known yet");
        tracing::info!(machine = whose, "is kept here no more");
        self.programs.stop_holding(held.tap, &held.queue)?;
        held.queue.remove()?;
        // The points of a machine that is gone may be what it is being
        // carried on from.
        let there = match word {
            Word::Given(given) => Some(given.machine.as_str()),
            Word::Plain(machine) => Some(machine),
            Word::Nobody | Word::Nobodys => None,
        };
        let lives_on = there.is_some() && there == held.whose.as_deref();
        if let (Some(kept), Some(client), true) = (kept, self.client.borrow().clone(), lives_on) {
            tokio::spawn(async move {
                if let Err(error) = forget_points(&client, &kept).await {
                    tracing::warn!(machine = %kept.machine, "its points stay: {error:#}");
                }
            });
        }
        Ok(())
    }

    /// Tells virtax's own map which connections a machine that has just come
    /// here has open. After a live move virtax has done so itself; after a
    /// takeover only the others remember.
    fn settle_arrived(
        &mut self,
        view: &View,
        fresh: &BTreeSet<Ipv4Addr>,
        known: &Flows,
    ) -> anyhow::Result<()> {
        let mut here = BTreeSet::new();
        for given in view.given.values() {
            // The word of a copy may come after its tap, and until then the
            // word is of the lost machine.
            if !fresh.contains(&given.private) {
                continue;
            }
            here.insert(given.machine.clone());
            if given.carried && !self.here.contains(&given.machine) {
                let flows = known.of(given.private);
                self.programs.note_opened(flows)?;
                if !flows.is_empty() {
                    tracing::info!(machine = %given.machine, flows = flows.len(), "came here with its connections");
                }
            }
        }
        self.here = here;
        Ok(())
    }

    /// Stirs the connections of each machine that has begun to be kept here:
    /// it was silent, or what it had waiting was lost with the agent before.
    /// Its first point is safe by then, so it runs and what it says will leave.
    ///
    /// Which they are the last to keep it has told, this agent itself or the one
    /// before it among them. Of a machine that nobody has kept only virtax
    /// knows, whose record has every connection that has ended as well.
    fn wake(&mut self, known: &Flows) -> anyhow::Result<()> {
        let gateway = self.programs.network()?.gateway.into();
        for (private, held) in &mut self.taps {
            let Some(keeper) = &held.keeper else {
                continue;
            };
            if keeper.safe_since().is_none() || !self.here.contains(&keeper.kept.machine) {
                continue;
            }
            let flows = match &held.stirring {
                Stirring::Awake(_) => continue,
                Stirring::Looking(found) => match found.get() {
                    Some(flows) => flows.as_slice(),
                    None => continue,
                },
                Stirring::Asleep if known.told(*private).is_some() => known.of(*private),
                Stirring::Asleep => {
                    held.stirring = Stirring::Looking(opened_by(*private));
                    continue;
                }
            };
            self.programs.note_talks(flows)?;
            for flow in flows {
                for frame in wake::frames(flow, gateway).into_iter().flatten() {
                    if let Err(error) = self.raw.send(held.tap, &frame) {
                        tracing::debug!("a connection is left to wake by itself: {error}");
                    }
                }
            }
            held.stirring = Stirring::Awake(Instant::now());
        }
        Ok(())
    }

    /// How the machines kept here stand, for the other nodes to know, with
    /// their connections as last `looked` at.
    pub fn stands(&self, looked: Option<&Looked>) -> Vec<(Ipv4Addr, Stands)> {
        let stands = |private: &Ipv4Addr, held: &Tap| {
            let speaks = held
                .keeper
                .as_ref()
                .is_some_and(|keeper| keeper.safe_since().is_some());
            match (&held.stirring, looked) {
                _ if !speaks => Stands::Held,
                (Stirring::Awake(since), Some(looked)) if looked.at > *since => {
                    Stands::With(looked.of.get(private).cloned().unwrap_or_default())
                }
                _ => Stands::Speaks,
            }
        };
        self.taps
            .iter()
            .map(|(private, held)| (*private, stands(private, held)))
            .collect()
    }

    /// Has what came for a machine while it was away brought to it, once it is
    /// back. What waits for another goes to wait again as it comes out.
    fn settle_away(&mut self, away: BTreeMap<Ipv4Addr, Instant>) -> anyhow::Result<()> {
        let back = self.away.keys().any(|before| !away.contains_key(before));
        self.away = away;
        if let Some(queue) = self.queue.as_ref().filter(|_| back) {
            queue.end_epoch()?;
            queue.let_go()?;
        }
        Ok(())
    }

    fn settle_ingress(&mut self, view: &View, lives: &Lives, known: &Flows) -> anyhow::Result<()> {
        let lease = programs::monotonic()
            + u64::try_from(self.config.gone_after().as_nanos()).unwrap_or(u64::MAX);
        let now = Instant::now();
        let mut machines = BTreeMap::new();
        let mut addresses = BTreeMap::new();
        let mut carried = BTreeMap::new();
        let mut away = BTreeMap::new();
        for (address, given) in &view.given {
            let speaks = known.speaks(given.private, |on| lives.is_heard(on, now));
            if given.keep && !speaks {
                let since = self.away.get(address).copied().unwrap_or(now);
                away.insert(*address, since);
            }
            let is_awaited = away
                .get(address)
                .is_some_and(|since| now.duration_since(*since) < AWAITED);
            let mine = self.carriers[address].as_deref() == Some(self.config.name.as_str());
            machines.insert(
                given.private,
                Owned {
                    public: address.octets(),
                    carrier: [0; 4],
                },
            );
            addresses.insert(
                *address,
                Held {
                    machine: given.private.octets(),
                    away: is_awaited.into(),
                    until: if mine { lease } else { 0 },
                },
            );
            if mine {
                let left = self.carried.get(address).copied().unwrap_or(ANNOUNCEMENTS);
                carried.insert(*address, left);
            }
        }
        self.programs.set_machines(&machines)?;
        self.programs.set_addresses(&addresses)?;
        self.settle_away(away)?;
        if let Some(card) = &self.card {
            for (address, left) in carried.iter_mut().filter(|(_, left)| **left > 0) {
                card.announce(*address)
                    .with_context(|| format!("{address} is not announced"))?;
                *left -= 1;
            }
        }
        self.carried = carried;
        Ok(())
    }
}

/// Looks up which connections a machine has open, beside the rounds. Where that
/// fails there are none to stir, and each goes on by itself.
fn opened_by(machine: Ipv4Addr) -> Arc<OnceLock<Vec<FlowKey>>> {
    let found = Arc::new(OnceLock::new());
    let told = Arc::clone(&found);
    tokio::task::spawn_blocking(move || {
        let flows = programs::opened_by(machine).unwrap_or_else(|error| {
            tracing::warn!(%machine, "its connections are not looked up: {error:#}");
            Vec::new()
        });
        let _ = told.set(flows);
    });
    found
}
