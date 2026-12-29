//! The agent's loop: what is wanted comes from the cluster, who lives from
//! the beats, and the maps are made to say both.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use tokio::net::UdpSocket;
use tokio::sync::{Notify, watch};
use tokio::time::Interval;
use virtax::Client;

use crate::beats::{self, Clock, Lives, Unheard};
use crate::config::{BEAT, Config};
use crate::flows::{self, Flows, Here, Looked, Telling, Word};
use crate::follow::{self, Following, Watch};
use crate::links::Links;
use crate::node::Node;
use crate::seal::Seal;
use crate::view::{Role, Told, View};
use crate::{host, programs, state};

const PORT: u16 = 7477;
/// How often the cluster is asked what is wanted, and this node looked over.
pub const ASK: Duration = Duration::from_secs(1);
/// The connections the machines kept elsewhere have open, for an agent that
/// starts after their worker is lost.
const KNOWN: &str = "/var/lib/holdline/flows";

/// How often the connections of the machines kept here are looked at, and how
/// much longer than a look the pause after it is at least.
const LOOK: Duration = Duration::from_millis(250);
const PAUSE: u32 = 10;

#[tokio::main]
pub async fn run(config: &Config) -> anyhow::Result<()> {
    let key = config.shared_key()?;
    let api_key = config.api_key()?;
    if config.role == Role::Worker {
        shut(config);
    }
    // virtax's worker waits for this at a boot, and for no more than this.
    if let Err(error) = said_ready() {
        tracing::warn!("systemd is not told that this is under way: {error:#}");
    }
    let client = follow::connected(&config.api, &api_key);
    let mut node = beside_virtax(config, &client).await;
    let socket = Arc::new(
        UdpSocket::bind((config.at, PORT))
            .await
            .with_context(|| format!("{}:{PORT} is not to be had", config.at))?,
    );
    let (tell, mut told) = watch::channel(follow::kept());
    let (refuse, refused) = watch::channel(Vec::new());
    let (lead, leads) = watch::channel(Watch::default());
    let bell = Arc::new(Notify::new());
    let following = Following::of(
        client,
        config.name.clone(),
        config.addresses.clone(),
        Seal::from(&key),
        leads,
        Arc::clone(&bell),
    );
    tokio::spawn(following.follow(tell, refuse));
    let looked = look_again_and_again(config.role)?;
    let links = Links::listen()?;
    let mut ear = Ear::with(
        key,
        Lives::new(config.gone_after(), config.back_after(), Instant::now()),
    );
    let mut saved = ear.known.saved();
    let mut mouth = Mouth::of(config, key, Arc::clone(&socket));
    let mut save = tokio::time::interval(ASK);
    let mut round = tokio::time::interval(BEAT);
    round.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut end = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut bytes = [0; 2048];
    loop {
        ear.lives.listens(Instant::now());
        tokio::select! {
            _ = end.recv() => return Ok(()),
            heard = socket.recv_from(&mut bytes) => {
                if let Ok((length, _)) = heard {
                    ear.hear(&bytes[..length], &told.borrow().view);
                }
                continue;
            }
            _ = save.tick() => {
                let state = node.state(&told.borrow().view, &ear.lives, &refused.borrow());
                if let Err(error) = write_json(state::FILE, &state) {
                    tracing::warn!("what this agent says of itself is not written: {error:#}");
                }
                let now = ear.known.saved();
                if now != saved {
                    if let Err(error) = write(KNOWN, &now) {
                        tracing::warn!("the open connections are not saved: {error:#}");
                    }
                    saved = now;
                }
                continue;
            }
            // A new device may be the tap of a machine that is to be held: that
            // is seen to at once. Or it is of one not heard of yet.
            news = links.changed() => {
                news?;
                bell.notify_one();
            }
            () = turn(&mut round, &mut told) => {}
        }
        // It may have been held up while it waited, too.
        ear.lives.listens(Instant::now());
        let Told { view, asked } = told.borrow_and_update().clone();
        node.settle(&view, asked, &ear.lives, &mut ear.known)?;
        if node.waits_for_word() {
            bell.notify_one();
        }
        let stands = node.stands(looked.borrow().as_ref());
        for word in mouth.say(&view, stands) {
            ear.known.hear(&config.name, word);
        }
        let now = watched(config, &view, &ear.lives);
        lead.send_if_modified(|before| {
            let changed = *before != now;
            *before = now;
            changed
        });
    }
}

/// What is heard from the other nodes.
struct Ear {
    key: [u8; 32],
    lives: Lives,
    known: Flows,
    /// The nodes whose clocks are too far from this one's, once each.
    apart: BTreeSet<String>,
}

impl Ear {
    fn with(key: [u8; 32], lives: Lives) -> Self {
        Self {
            key,
            lives,
            known: Flows::restored(&std::fs::read(KNOWN).unwrap_or_default()),
            apart: BTreeSet::new(),
        }
    }

    fn hear(&mut self, bytes: &[u8], view: &View) {
        let now = Instant::now();
        let heard = match beats::read(&self.key, bytes, SystemTime::now()) {
            Ok(heard) => heard,
            Err(Unheard::Strange) => return,
            Err(Unheard::Clock { name, apart }) => {
                if self.apart.insert(name.clone()) {
                    tracing::warn!(
                        "{name} is not heard: its clock and this node's are {} s apart",
                        apart.as_secs()
                    );
                }
                return;
            }
        };
        self.apart.remove(heard.name);
        if !self.lives.heard(&heard, now) || heard.word.is_empty() {
            return;
        }
        let Some(word) = flows::read(heard.word) else {
            return;
        };
        // Whoever has the machine says how it stands. The one that had it may
        // still say something else, after a cut that is mended.
        let has_it = view
            .given
            .values()
            .find(|given| given.private == word.machine)
            .is_some_and(|given| match &given.on {
                Some(on) => on == heard.name || !self.lives.is_heard(on, now),
                None => true,
            });
        if has_it {
            self.known.hear(heard.name, word);
        }
    }
}

/// What this node says to the others.
struct Mouth<'c> {
    config: &'c Config,
    key: [u8; 32],
    socket: Arc<UdpSocket>,
    clock: Clock,
    telling: Telling,
}

impl<'c> Mouth<'c> {
    fn of(config: &'c Config, key: [u8; 32], socket: Arc<UdpSocket>) -> Self {
        Self {
            config,
            key,
            socket,
            clock: Clock::default(),
            telling: Telling::default(),
        }
    }

    /// Says that this node lives, and what is due about the machines here.
    /// Answers the latter, for the agent after this one to know as well.
    fn say(&mut self, view: &View, stands: Vec<(Ipv4Addr, Here)>) -> Vec<Word> {
        self.send(view, &[]);
        let round = self.clock.next(SystemTime::now());
        let due = self.telling.due(stands, round, Instant::now());
        for word in &due {
            self.send(view, word);
        }
        due.iter().filter_map(|word| flows::read(word)).collect()
    }

    fn send(&mut self, view: &View, word: &[u8]) {
        let at = self.clock.next(SystemTime::now());
        let said = beats::beat(&self.key, &self.config.name, word, at);
        for other in view
            .nodes
            .iter()
            .filter(|other| other.name != self.config.name)
        {
            // One that is lost is said again before anyone is taken for gone.
            let _ = self.socket.try_send_to(&said, (other.at, PORT).into());
        }
    }
}

/// Looks at the connections of the machines kept here, in a thread of its own:
/// there may be many, and the beats must not wait for it.
fn look_again_and_again(role: Role) -> anyhow::Result<watch::Receiver<Option<Looked>>> {
    let (tell, looked) = watch::channel(None);
    if role == Role::Worker {
        let look = move || {
            let mut said = false;
            while !tell.is_closed() {
                let begun = Instant::now();
                match programs::look_at_talks() {
                    Ok(looked) => {
                        said = false;
                        tell.send_replace(Some(looked));
                    }
                    Err(error) if !std::mem::replace(&mut said, true) => {
                        tracing::warn!("the open connections are not looked at: {error:#}");
                    }
                    Err(_) => {}
                }
                std::thread::sleep(LOOK.max(begun.elapsed() * PAUSE));
            }
        };
        std::thread::Builder::new()
            .name("looks".to_owned())
            .spawn(look)
            .context("no thread to look at the connections")?;
    }
    Ok(looked)
}

/// Keeps the machines that the cluster last gave an address from leaving under
/// this worker's before the programs are there.
fn shut(config: &Config) {
    let machines = follow::kept()
        .view
        .given
        .values()
        .map(|given| given.private)
        .collect();
    if let Err(error) = host::shut(&machines, &config.beside) {
        tracing::warn!(
            "until virtax runs, machines may leave under this worker's address: {error:#}"
        );
    }
}

/// Tells systemd that what is ordered after this may start (sd_notify(3)).
fn said_ready() -> anyhow::Result<()> {
    let Some(name) = std::env::var_os("NOTIFY_SOCKET") else {
        return Ok(());
    };
    let socket = UnixDatagram::unbound()?;
    // One that starts with @ is in the kernel's own names, not in a directory.
    let address = match name.as_bytes().strip_prefix(b"@") {
        Some(name) => SocketAddr::from_abstract_name(name)?,
        None => SocketAddr::from_pathname(&name)?,
    };
    socket.send_to_addr(b"READY=1", &address)?;
    Ok(())
}

/// Returns when a round is due, or before that once the cluster has answered.
async fn turn(round: &mut Interval, told: &mut watch::Receiver<Told>) {
    tokio::select! {
        _ = round.tick() => {}
        Ok(()) = told.changed() => {}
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

/// Writes a file whole or not at all.
pub fn write(path: &str, bytes: &[u8]) -> anyhow::Result<()> {
    let path = Path::new(path);
    std::fs::create_dir_all(path.parent().context("it lies in a directory")?)?;
    let new = path.with_extension("new");
    std::fs::write(&new, bytes)?;
    Ok(std::fs::rename(new, path)?)
}

pub fn write_json(path: &str, what: &impl serde::Serialize) -> anyhow::Result<()> {
    write(path, &serde_json::to_vec(what)?)
}

/// One worker's agent acts for the lost ones: the first by name of those that
/// live. Should two take themselves for it, each step of a takeover is one the
/// cluster lets through once.
fn leads_the_workers(config: &Config, view: &View, lives: &Lives) -> bool {
    let now = Instant::now();
    config.role == Role::Worker
        // Until then it would take itself for the only one there.
        && lives.has_listened(now)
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
            .filter(|node| node.name == config.name || lives.is_there(&node.name, now))
            .map(|node| node.name.clone())
            .collect(),
    }
}
