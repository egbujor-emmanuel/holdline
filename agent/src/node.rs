//! This node's part: the maps and the taps here are made to say what the
//! cluster wants and who lives.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use holdline_maps::Owned;
use tokio::sync::watch;
use virtax::Client;
use virtax_network_maps::FlowKey;

use crate::beats::{self, Lives};
use crate::config::Config;
use crate::flows::{Flows, Here as Stands, Looked};
use crate::ingress::Ingress;
use crate::keep::{Keeper, Kept, forget_points};
use crate::programs::{self, Programs};
use crate::queue::Queue;
use crate::raw::Raw;
use crate::run::ASK;
use crate::view::{Given, Refused, Role, Stand, View, Whose, Word, stand};
use crate::{host, queue, state, wake};

/// A machine that comes is here within this time of its tap.
const COMES: Duration = Duration::from_secs(30);
/// How long a tap at the address of a kept machine that is there no more is
/// taken for that of its copy, until the cluster says whose it is.
const LATELY: Duration = Duration::from_secs(120);
/// How long the cluster's word that a machine is on its way here is good for.
const WORD_LASTS: Duration = Duration::from_secs(5);

/// A tap whose machine's output waits.
struct Tap {
    whose: Whose,
    tap: u32,
    queue: Queue,
    /// Whether all is in place that has its output wait and its connections
    /// noted: not at one that was given up, or whose freeing failed half way.
    is_whole: bool,
    /// Lets it go, where the machine is this worker's to keep.
    keeper: Option<Keeper>,
    /// What was kept here, once it is not any more.
    left: Option<Kept>,
    stirring: Stirring,
}

impl Tap {
    fn held(tap: u32, queue: Queue, is_whole: bool) -> Self {
        Self {
            whose: None,
            tap,
            queue,
            is_whole,
            keeper: None,
            left: None,
            stirring: Stirring::Asleep,
        }
    }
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
    /// Those that virtax names no more, or whose address another tap has now,
    /// and that are still there. The machine behind one may run on for as long
    /// as virtax takes to end it: it is held until its tap is gone.
    passed: Vec<Tap>,
    /// The taps of the machines that matter here, by their private addresses,
    /// and when each was first seen.
    seen: BTreeMap<Ipv4Addr, (u32, Instant)>,
    /// The taps at which an agent before this one last saw the machines.
    seen_before: BTreeMap<Ipv4Addr, u32>,
    /// The private addresses of kept machines, and when each was last one's.
    lately: BTreeMap<Ipv4Addr, Instant>,
    /// The private addresses of those that something fails for, said once each.
    failing: BTreeSet<Ipv4Addr>,
    /// The machines that were here a round ago.
    here: BTreeSet<String>,
    programs: Programs,
    raw: Raw,
    /// The machines the host's rules were last written for.
    marked: Option<BTreeSet<Ipv4Addr>>,
    rules: host::Rules,
    /// When the taps here were first looked for: those seen then were there
    /// before this agent.
    began: Option<Instant>,
    carriers: BTreeMap<Ipv4Addr, Option<String>>,
    /// On an ingress node, its part.
    ingress: Option<Ingress>,
    looked: Instant,
    /// Whether a machine here waits for the cluster to name it.
    asks: bool,
}

impl<'c> Node<'c> {
    pub fn start(
        config: &'c Config,
        client: watch::Receiver<Option<Client>>,
    ) -> anyhow::Result<Self> {
        let ingress = match (config.role, config.card.as_deref()) {
            (Role::Ingress, Some(card)) => Some(Ingress::open(card)?),
            _ => None,
        };
        let programs = Self::programs(config, ingress.as_ref())?;
        if let Err(error) = host::make_room() {
            tracing::warn!("much let go at once may be lost: {error:#}");
        }
        let mut node = Self {
            config,
            client,
            taps: BTreeMap::new(),
            passed: Vec::new(),
            seen: BTreeMap::new(),
            seen_before: BTreeMap::new(),
            lately: BTreeMap::new(),
            failing: BTreeSet::new(),
            here: BTreeSet::new(),
            programs,
            raw: Raw::open()?,
            marked: None,
            rules: host::Rules::default(),
            began: None,
            carriers: BTreeMap::new(),
            ingress,
            looked: Instant::now(),
            asks: false,
        };
        if config.role == Role::Worker {
            node.seen_before = node.programs.seen_before()?;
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
            if host::device(tap).is_none() {
                let queue = Queue::of(tap)?;
                self.programs.stop_holding(tap, &queue)?;
                queue.remove()?;
            } else if let Some(private) = self.programs.at(tap)? {
                self.hold(private, tap)?;
            } else {
                self.passed.push(Tap::held(tap, Queue::of(tap)?, false));
            }
        }
        Ok(())
    }

    fn programs(config: &Config, ingress: Option<&Ingress>) -> anyhow::Result<Programs> {
        let mut programs = Programs::load(config.role)?;
        if let Some(ingress) = ingress {
            ingress.prepare(&mut programs)?;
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
                self.programs = Self::programs(self.config, self.ingress.as_ref())?;
                for (private, held) in &self.taps {
                    let done = self.programs.hold(*private, held.tap, &held.queue);
                    // One that has just gone is freed below.
                    if host::device(held.tap).is_some() {
                        done?;
                    }
                }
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
        let ingress = |is_good: &dyn Fn(&str) -> bool| -> BTreeMap<&str, Ipv4Addr> {
            let nodes = view.nodes.iter().filter(|node| node.role == Role::Ingress);
            nodes
                .filter(|node| is_good(&node.name))
                .map(|node| (node.name.as_str(), node.at))
                .collect()
        };
        let mut there = ingress(&is_there);
        // One that has only just come back is better than none.
        if there.is_empty() && self.config.role == Role::Worker {
            there = ingress(&|name| lives.is_heard(name, now));
        }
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
        match &mut self.ingress {
            None => self.settle_worker(view, asked, &there, known),
            Some(ingress) => ingress.settle(
                &mut self.programs,
                self.config,
                &self.carriers,
                (view, lives, known),
            ),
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
        let mut machines: BTreeMap<Ipv4Addr, Owned> = view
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
                    kept: given.keep.into(),
                    tap: self.seen.get(&given.private).map_or(0, |(tap, _)| *tap),
                };
                (given.private, owned)
            })
            .collect();
        // Still marked, what such a one sends goes nowhere.
        let marked: BTreeSet<Ipv4Addr> = machines.keys().copied().collect();
        if self.marked.is_some() && !self.rules.are_there() {
            tracing::warn!("the host's rules for Holdline were taken away: they are written anew");
            host::way_out(self.programs.network()?.mtu)?;
            self.marked = None;
        }
        let is_new = asked.is_some_and(|asked| now.duration_since(asked) < WORD_LASTS);
        let awaited =
            |given: &&Given| is_new && given.to.as_deref() == Some(self.config.name.as_str());
        let coming: BTreeSet<Ipv4Addr> = view
            .given
            .values()
            .filter(awaited)
            .map(|given| given.private)
            .collect();
        machines.retain(|private, _| coming.contains(private) || !self.is_unnamed(*private, asked));
        self.asks = machines.len() < marked.len();
        self.programs.set_machines(&machines)?;
        if self.marked.as_ref() != Some(&marked) {
            host::mark(&marked, &self.config.beside)?;
            self.marked = Some(marked);
            self.rules.are_written();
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
        self.began.get_or_insert(now);
        Ok(self
            .seen
            .iter()
            .filter(|(_, (_, since))| asked.is_some_and(|asked| asked > *since))
            .map(|(private, _)| *private)
            .collect())
    }

    /// Whether the tap at this address came after the cluster's last word: it may
    /// be of a new machine, at the address of one that is gone. The next word is
    /// asked for at once, and until it comes what the machine sends is dropped.
    /// One that the word before said was on its way here is none of these: its
    /// address is not free while it moves. Before the first word it is one that
    /// came after this agent, or is not where the agent before saw the machine.
    fn is_unnamed(&self, private: Ipv4Addr, asked: Option<Instant>) -> bool {
        let Some((tap, since)) = self.seen.get(&private) else {
            return false;
        };
        if let Some(asked) = asked {
            return *since >= asked;
        }
        self.began.is_some_and(|began| *since > began)
            || self.seen_before.get(&private).is_some_and(|was| was != tap)
    }

    /// Whether a machine has just come here that is held, or silent, until the
    /// cluster says whose it is. One that is still held later is an old copy.
    pub fn waits_for_word(&self) -> bool {
        self.asks
            || self.taps.iter().any(|(private, held)| {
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
            // The others are kept all the same, and this one is tried again.
            match self.settle_tap(view, private, tap, fresh.contains(&private)) {
                Ok(()) => {
                    self.failing.remove(&private);
                }
                Err(error) if self.failing.insert(private) => {
                    tracing::warn!(%private, "is not held or let go as it should be: {error:#}");
                }
                Err(_) => {}
            }
        }
        for mut held in std::mem::take(&mut self.passed) {
            if host::device(held.tap).is_none() {
                let Err(error) = self.let_loose(&held) else {
                    continue;
                };
                if held.is_whole {
                    tracing::warn!(
                        tap = held.tap,
                        "what held a tap that is gone stays, and is tried again: {error:#}"
                    );
                }
                held.is_whole = false;
            }
            self.passed.push(held);
        }
        let held = self.taps.keys().copied().collect();
        self.programs.note_only(&held)
    }

    /// Does what this worker has to about the machine at `private`, whose tap
    /// here is `tap`.
    fn settle_tap(
        &mut self,
        view: &View,
        private: Ipv4Addr,
        tap: Option<u32>,
        fresh: bool,
    ) -> anyhow::Result<()> {
        let word = match view.word(private) {
            Word::Nobody if self.lately.contains_key(&private) => Word::Nobodys,
            word => word,
        };
        if let Some(held) = self.taps.get(&private).map(|held| held.tap)
            && Some(held) != tap
        {
            match host::device(held) {
                None => self.free(private, word)?,
                Some(_) => self.pass(private)?,
            }
        }
        let Some(tap) = tap else { return Ok(()) };
        // One that was moved away can be brought back, to the tap it had: a move
        // that virtax calls off ends so. Its connections were noted no more.
        if let Some(at) = self.passed.iter().position(|held| held.tap == tap) {
            let mut held = self.passed.swap_remove(at);
            held.is_whole = false;
            self.taps.entry(private).or_insert(held);
        }
        let held = self.taps.get(&private).map(|held| &held.whose);
        match stand(word, fresh, held, &self.config.name) {
            Stand::Free => self.free(private, word),
            Stand::Hold => {
                let held = self.hold(private, tap)?;
                if let Some(keeper) = held.keeper.take() {
                    tracing::warn!(machine = %keeper.kept.machine, "is not this worker's to keep any more: what it sends here waits");
                }
                Ok(())
            }
            Stand::Keep => self.keep(private, tap, word),
        }
    }

    /// Goes on holding a tap that virtax names no more, or not at this address,
    /// and lets nothing of it go any more.
    fn pass(&mut self, private: Ipv4Addr) -> anyhow::Result<()> {
        if let Some(mut held) = self.taps.remove(&private) {
            held.keeper = None;
            // What it says elsewhere from now on no point from here covers.
            let uncovered = held.queue.uncover();
            let machine = held.whose.as_deref().unwrap_or("one not known yet");
            tracing::info!(
                machine,
                "leaves this worker: it is held until its tap is gone"
            );
            self.passed.push(held);
            uncovered?;
        }
        Ok(())
    }

    /// Takes away what held a tap.
    fn let_loose(&mut self, held: &Tap) -> anyhow::Result<()> {
        // An agent that ends before the queue is gone must not leave one that
        // says that all it sent since was held.
        held.queue.uncover()?;
        self.programs.stop_holding(held.tap, &held.queue)?;
        held.queue.remove()
    }

    /// Has what comes out of `tap` wait, and its machine's connections noted, if
    /// they are not yet.
    fn hold(&mut self, private: Ipv4Addr, tap: u32) -> anyhow::Result<&mut Tap> {
        match self.taps.entry(private) {
            Entry::Occupied(held) => {
                let held = held.into_mut();
                if !held.is_whole {
                    self.programs.hold(private, tap, &held.queue)?;
                    held.is_whole = true;
                }
                Ok(held)
            }
            Entry::Vacant(free) => {
                let queue = Queue::of(tap)?;
                self.programs.hold(private, tap, &queue)?;
                // It is held all the same: only bursts are lost sooner.
                if let Err(error) = queue.deepen(tap) {
                    tracing::warn!("a held tap keeps its own length: {error:#}");
                }
                Ok(free.insert(Tap::held(tap, queue, true)))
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
    /// no more. Where that fails the tap stays among those held here, for it to be
    /// tried again: what comes out of it would wait for good.
    fn free(&mut self, private: Ipv4Addr, word: Word<'_>) -> anyhow::Result<()> {
        let Some(mut held) = self.taps.remove(&private) else {
            return Ok(());
        };
        // It asks for no other point from here on, and leaves the queue alone.
        if let Some(keeper) = held.keeper.take() {
            held.left = Some(keeper.kept.clone());
        }
        if let Err(error) = self.let_loose(&held) {
            held.is_whole = false;
            self.taps.insert(private, held);
            return Err(error);
        }
        let whose = held.whose.as_deref().unwrap_or("one not known yet");
        tracing::info!(machine = whose, "is kept here no more");
        // The points of a machine that is gone may be what it is being carried
        // on from, and those of one that is kept elsewhere are that agent's to
        // remove, once it has a newer one.
        let is_plain = match word {
            Word::Given(given) => !given.keep && Some(&given.machine) == held.whose.as_ref(),
            Word::Plain(machine) => Some(machine) == held.whose.as_deref(),
            Word::Nobody | Word::Nobodys => false,
        };
        let client = self.client.borrow().clone();
        if let (Some(kept), Some(client), true) = (held.left, client, is_plain) {
            tokio::spawn(async move {
                if let Err(error) = forget_points(client, &kept).await {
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
            let speaks = held.keeper.as_ref().is_some_and(Keeper::speaks);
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
