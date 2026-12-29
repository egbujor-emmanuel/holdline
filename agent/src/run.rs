//! The agent's rounds: what is wanted comes from the cluster, who lives from
//! the beats, and the maps are made to say both.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use holdline_maps::{Held, Node as Here, Owned};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use virtax::Client;
use virtax_network_maps::FlowKey;

use crate::announce::Card;
use crate::beats::{self, Lives};
use crate::config::{BEAT, Config};
use crate::flows::{self, Flows};
use crate::keep::{Keeper, Kept, forget_points};
use crate::programs::{self, Programs};
use crate::queue::Queue;
use crate::view::{Given, Refused, Role, Stand, Told, View, Whose, Word, given, stand};
use crate::{cluster, host, queue, state, takeover};

const PORT: u16 = 7477;
/// How often the cluster is asked what is wanted.
const ASK: Duration = Duration::from_secs(1);
const WITHIN: Duration = Duration::from_secs(5);
/// How long a takeover that failed waits before it is tried again.
const AGAIN: Duration = Duration::from_secs(5);
/// How long a worker that the cluster has given up, but whose beats are still
/// heard, is left to be found well again.
const DOUBT: Duration = Duration::from_secs(15);
/// What the cluster last said, for a start while it does not answer.
const KEPT: &str = "/var/lib/holdline/view.json";
/// The connections the machines kept elsewhere have open, for an agent that
/// starts after their worker is lost.
const KNOWN: &str = "/var/lib/holdline/flows";
/// After taking an address a node says so this many times, a beat apart: one
/// announcement may be lost.
const ANNOUNCEMENTS: u8 = 3;

#[tokio::main]
pub async fn run(config: &Config) -> anyhow::Result<()> {
    let key = config.shared_key()?;
    let api_key = config.api_key()?;
    let mut node = beside_virtax(config, &connected(&config.api, &api_key).await).await;
    let socket = Arc::new(
        UdpSocket::bind((config.at, PORT))
            .await
            .with_context(|| format!("{}:{PORT} is not to be had", config.at))?,
    );
    let (tell, mut told) = watch::channel(kept());
    let (refuse, refused) = watch::channel(Vec::new());
    let (lead, leads) = watch::channel(Watch::default());
    tokio::spawn(
        Following {
            client: node.client.clone(),
            me: config.name.clone(),
            pool: config.addresses.clone(),
            leads,
            under_way: Arc::default(),
            given_up: GivenUp::default(),
        }
        .follow(tell, refuse),
    );
    let mut known = Flows::restored(&std::fs::read(KNOWN).unwrap_or_default(), Instant::now());
    let mut saved = known.saved();
    let mut save = tokio::time::interval(ASK);
    let mut lives = Lives::new(config.gone_after(), config.back_after(), Instant::now());
    let mut round = tokio::time::interval(BEAT);
    round.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut end = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut bytes = [0; 2048];
    loop {
        tokio::select! {
            _ = end.recv() => return Ok(()),
            heard = socket.recv_from(&mut bytes) => {
                if let Ok((length, _)) = heard
                    && let Some(beat) = beats::read(&key, &bytes[..length], SystemTime::now())
                {
                    lives.heard(&beat, Instant::now());
                    known.told(&flows::read(beat.flows).unwrap_or_default(), Instant::now());
                }
            }
            _ = save.tick() => {
                let state = node.state(&told.borrow().view, &lives, &refused.borrow());
                if let Err(error) = serde_json::to_vec(&state).map_err(Into::into).and_then(|state| write(state::FILE, &state)) {
                    tracing::warn!("what this agent says of itself is not written: {error:#}");
                }
                let now = known.saved();
                if now != saved {
                    if let Err(error) = write(KNOWN, &now) {
                        tracing::warn!("the open connections are not saved: {error:#}");
                    }
                    saved = now;
                }
            }
            _ = round.tick() => {
                let Told { view, asked } = told.borrow_and_update().clone(); node.settle(&view, asked, &lives, &mut known)?;
                let opened = node.opened()?;
                let mut parts = opened.chunks(flows::MOST).map(flows::written);
                let first = parts.next().unwrap_or_default();
                for part in std::iter::once(first).chain(parts) {
                    let beat = beats::beat(&key, &config.name, &part, SystemTime::now());
                    for other in view.nodes.iter().filter(|other| other.name != config.name) {
                        let _ = socket.try_send_to(&beat, (other.at, PORT).into());
                    }
                }
                let now = watched(config, &view, &lives);
                lead.send_if_modified(|before| {
                    let changed = *before != now;
                    *before = now;
                    changed
                });
            }
        }
    }
}

/// Starts this node's part once virtax is there: at a boot it is not yet.
async fn beside_virtax<'c>(
    config: &'c Config,
    client: &watch::Receiver<Option<Client>>,
) -> Node<'c> {
    let mut said = String::new();
    loop {
        let why = match Node::start(config, client.clone()) {
            Ok(node) => return node,
            Err(error) => format!("{error:#}"),
        };
        if why != said {
            tracing::warn!("waiting for virtax on this node: {why}");
            said = why;
        }
        tokio::time::sleep(ASK).await;
    }
}

fn kept() -> Told {
    let view = std::fs::read(KEPT)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    Told {
        view: view.unwrap_or_default(),
        asked: None,
    }
}

fn keep(view: &View) -> anyhow::Result<()> {
    write(KEPT, &serde_json::to_vec(view)?)
}

/// Writes a file whole or not at all.
fn write(path: &str, bytes: &[u8]) -> anyhow::Result<()> {
    let path = Path::new(path);
    std::fs::create_dir_all(path.parent().context("it lies in a directory")?)?;
    let new = path.with_extension("new");
    std::fs::write(&new, bytes)?;
    Ok(std::fs::rename(new, path)?)
}

/// One worker's agent acts for the lost ones: the first by name of those that
/// live. Should two take themselves for it, each step of a takeover is one the
/// cluster lets through once.
fn leads_the_workers(config: &Config, view: &View, lives: &Lives) -> bool {
    let now = Instant::now();
    config.role == Role::Worker
        && view
            .nodes
            .iter()
            .filter(|node| node.role == Role::Worker && node.name != config.name)
            .all(|node| node.name > config.name || !lives.is_there(&node.name, now))
}

fn watched(config: &Config, view: &View, lives: &Lives) -> Watch {
    let now = Instant::now();
    Watch {
        leads: leads_the_workers(config, view, lives),
        there: view
            .nodes
            .iter()
            .filter(|node| lives.is_there(&node.name, now))
            .map(|node| node.name.clone())
            .collect(),
    }
}

/// The client connects by itself again later, but the first time it has to:
/// until then the agent does what the cluster last said.
async fn connected(api: &str, key: &str) -> watch::Receiver<Option<Client>> {
    let (tell, told) = watch::channel(None);
    let (api, key) = (api.to_owned(), key.to_owned());
    tokio::spawn(async move {
        let mut said = false;
        loop {
            match cluster::connect(&api, &key).await {
                Ok(client) => {
                    let _ = tell.send(Some(client));
                    // Held open for as long as anyone may ask for it.
                    tell.closed().await;
                    return;
                }
                Err(error) if !std::mem::replace(&mut said, true) => {
                    tracing::warn!("the cluster does not answer, what it said stands: {error:#}");
                }
                Err(_) => {}
            }
            tokio::time::sleep(ASK).await;
        }
    });
    told
}

/// What the beats say to who follows the cluster.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Watch {
    leads: bool,
    there: BTreeSet<String>,
}

/// Since when the cluster has given up each worker.
#[derive(Debug, Default)]
struct GivenUp(BTreeMap<String, Instant>);

impl GivenUp {
    /// The workers whose machines are to be carried on: those the cluster has
    /// given up and that are not heard here either. One that is heard may be
    /// well and have reported late, so it is left for a while; if the cluster
    /// still says so then, nothing can be kept safe on it any more.
    fn lost(
        &mut self,
        dead: BTreeSet<String>,
        there: &BTreeSet<String>,
        now: Instant,
    ) -> BTreeSet<String> {
        self.0.retain(|name, _| dead.contains(name));
        dead.into_iter()
            .filter(|name| {
                let since = *self.0.entry(name.clone()).or_insert(now);
                !there.contains(name) || now.duration_since(since) >= DOUBT
            })
            .collect()
    }
}

/// Follows the cluster, and takes over what is lost when this agent leads.
struct Following {
    client: watch::Receiver<Option<Client>>,
    me: String,
    pool: Vec<crate::view::Block>,
    leads: watch::Receiver<Watch>,
    under_way: Arc<Mutex<BTreeSet<String>>>,
    given_up: GivenUp,
}

impl Following {
    /// While the cluster does not answer, what it last said stands.
    async fn follow(mut self, tell: watch::Sender<Told>, refuse: watch::Sender<Vec<Refused>>) {
        let Ok(client) = self
            .client
            .wait_for(Option::is_some)
            .await
            .map(|client| client.clone())
        else {
            return;
        };
        let Some(client) = client else { return };
        let mut refused_before: Vec<Refused> = Vec::new();
        let mut silent = false;
        loop {
            let asked = Instant::now();
            match self.ask(&client).await {
                Ok((view, refused)) => {
                    if std::mem::take(&mut silent) {
                        tracing::info!("the cluster answers again");
                    }
                    for refused in refused.iter().filter(|new| !refused_before.contains(new)) {
                        tracing::warn!(machine = %refused.id, "has no address of its own: {}", refused.why);
                    }
                    let _ = refuse.send(refused.clone());
                    refused_before = refused;
                    if tell.borrow().view != view
                        && let Err(error) = keep(&view)
                    {
                        tracing::warn!("what the cluster says is not kept: {error:#}");
                    }
                    let _ = tell.send(Told {
                        view,
                        asked: Some(asked),
                    });
                }
                Err(error) => {
                    if !std::mem::replace(&mut silent, true) {
                        tracing::warn!(
                            "the cluster does not answer, what it said stands: {error:#}"
                        );
                    }
                }
            }
            tokio::time::sleep(ASK).await;
        }
    }

    async fn ask(&mut self, client: &Client) -> anyhow::Result<(View, Vec<Refused>)> {
        tokio::time::timeout(WITHIN, async {
            let (nodes, dead) = cluster::nodes(client).await?;
            let machines = client.machines().list().await?;
            let watch = self.leads.borrow().clone();
            let lost = self.given_up.lost(dead, &watch.there, Instant::now());
            if watch.leads {
                let mut tasks = takeover::wanted(&machines, &lost);
                tasks.extend(takeover::left_undone(client, &machines).await?);
                for task in tasks {
                    self.begin(client, task);
                }
            }
            let (given, refused) = given(cluster::asking(&machines), &self.pool);
            let plain = cluster::plain(&machines, &given, &self.me);
            Ok((
                View {
                    nodes,
                    given,
                    plain,
                },
                refused,
            ))
        })
        .await
        .context("no answer in time")?
    }

    /// Begins a takeover, unless it is under way.
    fn begin(&self, client: &Client, task: takeover::Task) {
        let name = task.name();
        if !locked(&self.under_way).insert(name.clone()) {
            return;
        }
        let (client, under_way) = (client.clone(), Arc::clone(&self.under_way));
        tokio::spawn(async move {
            if let Err(error) = takeover::run(&client, task).await {
                tracing::error!(machine = %name, "is not carried on: {error:#}");
                tokio::time::sleep(AGAIN).await;
            }
            locked(&under_way).remove(&name);
        });
    }
}

fn locked<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A tap whose machine's output waits.
struct Tap {
    whose: Whose,
    tap: u32,
    queue: Queue,
    /// Lets it go, where the machine is this worker's to keep.
    keeper: Option<Keeper>,
}

/// This node's part.
struct Node<'c> {
    config: &'c Config,
    client: watch::Receiver<Option<Client>>,
    /// The taps held here, by their machines' private addresses.
    taps: BTreeMap<Ipv4Addr, Tap>,
    /// The taps of the machines that matter here, by their private addresses,
    /// and when each was first seen.
    seen: BTreeMap<Ipv4Addr, (u32, Instant)>,
    /// The machines that were here a round ago.
    here: BTreeSet<String>,
    programs: Programs,
    card: Option<Card>,
    /// The machines the host's rules were last written for.
    marked: Option<BTreeSet<Ipv4Addr>>,
    /// The addresses this node carries, and how often it has yet to say so.
    carried: BTreeMap<Ipv4Addr, u8>,
    carriers: BTreeMap<Ipv4Addr, Option<String>>,
    looked: Instant,
}

impl<'c> Node<'c> {
    fn start(config: &'c Config, client: watch::Receiver<Option<Client>>) -> anyhow::Result<Self> {
        let card = match (config.role, config.card.as_deref()) {
            (Role::Ingress, Some(card)) => Some(Card::open(card)?),
            _ => None,
        };
        let programs = Self::programs(config, card.as_ref())?;
        tracing::info!(node = %config.name, role = ?config.role, "running beside virtax");
        let mut node = Self {
            config,
            client,
            taps: BTreeMap::new(),
            seen: BTreeMap::new(),
            here: BTreeSet::new(),
            programs,
            card,
            marked: None,
            carried: BTreeMap::new(),
            carriers: BTreeMap::new(),
            looked: Instant::now(),
        };
        if config.role == Role::Worker {
            node.take_up()?;
        }
        Ok(node)
    }

    /// Takes up the taps that an agent before this one left held, for the
    /// cluster's word to say what becomes of them.
    fn take_up(&mut self) -> anyhow::Result<()> {
        for tap in queue::taps()? {
            if let Some(private) = self.programs.at(tap)? {
                self.hold(private, tap)?;
            }
        }
        Ok(())
    }

    fn programs(config: &Config, card: Option<&Card>) -> anyhow::Result<Programs> {
        let mut programs = Programs::load(config.role)?;
        if let Some(card) = card {
            programs.set_node(Here {
                card: card.index,
                hardware: card.hardware,
                _pad: [0; 2],
            })?;
        }
        if config.role == Role::Worker {
            host::way_out(programs.network()?.mtu)?;
        }
        programs.attach(config.card.as_deref())?;
        Ok(programs)
    }

    fn settle(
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
                self.programs = Self::programs(self.config, self.card.as_ref())?;
            }
        }
        let there: BTreeMap<&str, Ipv4Addr> = view
            .nodes
            .iter()
            .filter(|node| node.role == Role::Ingress)
            .filter(|node| node.name == self.config.name || lives.is_there(&node.name, now))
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
        match self.config.role {
            Role::Worker => self.settle_worker(view, asked, &there, known),
            Role::Ingress => self.settle_ingress(view),
        }
    }

    fn state(&self, view: &View, lives: &Lives, refused: &[Refused]) -> state::State {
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
        known: &mut Flows,
    ) -> anyhow::Result<()> {
        // Held before it may send under its address, never after.
        let fresh = self.look(view.given.values().map(|given| given.private), asked)?;
        self.settle_kept(view, &fresh)?;
        self.settle_arrived(view, &fresh, known)?;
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
        given: impl Iterator<Item = Ipv4Addr>,
        asked: Option<Instant>,
    ) -> anyhow::Result<BTreeSet<Ipv4Addr>> {
        let now = Instant::now();
        let all: BTreeSet<Ipv4Addr> = given.chain(self.taps.keys().copied()).collect();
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

    /// Holds what the kept machines here send, and keeps those that run here.
    fn settle_kept(&mut self, view: &View, fresh: &BTreeSet<Ipv4Addr>) -> anyhow::Result<()> {
        let all: BTreeSet<Ipv4Addr> = self
            .taps
            .keys()
            .copied()
            .chain(
                view.given
                    .values()
                    .filter(|given| given.keep)
                    .map(|given| given.private),
            )
            .collect();
        for private in all {
            let tap = self.seen.get(&private).map(|(tap, _)| *tap);
            let word = view.word(private);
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
            held.keeper = Some(Keeper::start(client, kept, held.queue.clone()));
        }
        Ok(())
    }

    /// Ends the holding at a tap that is gone, or whose machine is a kept one
    /// no more.
    fn free(&mut self, private: Ipv4Addr, word: Word<'_>) -> anyhow::Result<()> {
        let Some(held) = self.taps.remove(&private) else {
            return Ok(());
        };
        let whose = held.whose.as_deref().unwrap_or("one not known yet");
        tracing::info!(machine = whose, "is kept here no more");
        self.programs.stop_holding(held.tap, &held.queue)?;
        held.queue.remove()?;
        // The points of a machine that is gone may be what it is being
        // carried on from.
        let there = match word {
            Word::Given(given) => Some(given.machine.as_str()),
            Word::Plain(machine) => Some(machine),
            Word::Nobody => None,
        };
        let lives_on = there.is_some() && there == held.whose.as_deref();
        if let (Some(keeper), Some(client), true) =
            (held.keeper, self.client.borrow().clone(), lives_on)
        {
            let kept = keeper.kept.clone();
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
        known: &mut Flows,
    ) -> anyhow::Result<()> {
        known.forget_gone(
            |machine| view.given.values().any(|given| given.private == machine),
            Instant::now(),
        );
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
                self.programs.note_opened(&flows)?;
                if !flows.is_empty() {
                    tracing::info!(machine = %given.machine, flows = flows.len(), "came here with its connections");
                }
            }
        }
        self.here = here;
        Ok(())
    }

    /// The connections of the machines kept here, for the other nodes to know.
    fn opened(&mut self) -> anyhow::Result<Vec<FlowKey>> {
        let kept: Vec<Ipv4Addr> = self.taps.keys().copied().collect();
        let mut opened = Vec::new();
        for machine in kept {
            opened.extend(self.programs.opened(machine)?);
        }
        Ok(opened)
    }

    fn settle_ingress(&mut self, view: &View) -> anyhow::Result<()> {
        let lease = programs::monotonic()
            + u64::try_from(self.config.gone_after().as_nanos()).unwrap_or(u64::MAX);
        let mut machines = BTreeMap::new();
        let mut addresses = BTreeMap::new();
        let mut carried = BTreeMap::new();
        for (address, given) in &view.given {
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
                    _pad: [0; 4],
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

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_worker_given_up_and_not_heard_is_lost_at_once() {
        let lost = GivenUp::default().lost(names(&["w-0"]), &names(&["w-1"]), Instant::now());
        assert_eq!(lost, names(&["w-0"]));
    }

    #[test]
    fn a_worker_still_heard_is_lost_only_if_it_stays_given_up() {
        let (mut given_up, start, there) = (GivenUp::default(), Instant::now(), names(&["w-0"]));
        assert!(given_up.lost(names(&["w-0"]), &there, start).is_empty());
        let late = start + DOUBT;
        assert_eq!(
            given_up.lost(names(&["w-0"]), &there, late),
            names(&["w-0"])
        );
        assert!(given_up.lost(names(&[]), &there, late).is_empty());
        assert!(
            given_up.lost(names(&["w-0"]), &there, late).is_empty(),
            "counted anew"
        );
    }
}
