//! The agent's loop: what is wanted comes from the cluster, who lives from
//! the beats, and the maps are made to say both.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use tokio::net::UdpSocket;
use tokio::sync::{Notify, watch};
use tokio::time::Interval;
use virtax::Client;

use crate::beats::{self, Lives};
use crate::config::{BEAT, Config};
use crate::flows::{self, Flows};
use crate::follow::{self, Following, Watch};
use crate::links::Links;
use crate::node::Node;
use crate::state;
use crate::view::{Role, Told, View};

const PORT: u16 = 7477;
/// How often the cluster is asked what is wanted, and this node looked over.
pub const ASK: Duration = Duration::from_secs(1);
/// The connections the machines kept elsewhere have open, for an agent that
/// starts after their worker is lost.
const KNOWN: &str = "/var/lib/holdline/flows";

#[tokio::main]
pub async fn run(config: &Config) -> anyhow::Result<()> {
    let key = config.shared_key()?;
    let api_key = config.api_key()?;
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
        leads,
        Arc::clone(&bell),
    );
    tokio::spawn(following.follow(tell, refuse));
    let links = Links::listen()?;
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
                if let Err(error) = write_json(state::FILE, &state) {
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
            // A new device may be the tap of a machine not heard of yet.
            news = links.changed() => {
                news?;
                bell.notify_one();
            }
            () = turn(&mut round, &mut told) => {
                let Told { view, asked } = told.borrow_and_update().clone();
                node.settle(&view, asked, &lives, &mut known)?;
                if node.waits_for_word() {
                    bell.notify_one();
                }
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
