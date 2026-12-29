//! Follows the cluster: what it wants of the nodes, and which machines the
//! leading worker's agent is to carry on.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use tokio::sync::{Notify, watch};
use virtax::Client;

use crate::run::{ASK, write_json};
use crate::seal::Seal;
use crate::view::{Block, Given, Refused, Told, View, given};
use crate::{cluster, takeover};

const WITHIN: Duration = Duration::from_secs(5);
/// How long after an answer it is asked again at the earliest.
const SOON: Duration = Duration::from_millis(50);
/// How long a takeover that failed waits before it is tried again.
const AGAIN: Duration = Duration::from_secs(5);
/// How long a worker that the cluster has given up, but whose beats are still
/// heard, is left to be found well again.
const DOUBT: Duration = Duration::from_secs(15);
/// What the cluster last said, for a start while it does not answer.
const KEPT: &str = "/var/lib/holdline/view.json";

pub fn kept() -> Told {
    let view = std::fs::read(KEPT)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    Told {
        view: view.unwrap_or_default(),
        asked: None,
    }
}

/// The client connects by itself again later, but the first time it has to:
/// until then the agent does what the cluster last said.
pub fn connected(api: &str, key: &str) -> watch::Receiver<Option<Client>> {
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
pub struct Watch {
    pub leads: bool,
    pub there: BTreeSet<String>,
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
pub struct Following {
    client: watch::Receiver<Option<Client>>,
    me: String,
    pool: Vec<Block>,
    seal: Seal,
    leads: watch::Receiver<Watch>,
    /// Rung when the cluster is to be asked before the next second is over.
    bell: Arc<Notify>,
    under_way: Arc<Mutex<BTreeSet<String>>>,
    given_up: GivenUp,
}

impl Following {
    pub fn of(
        client: watch::Receiver<Option<Client>>,
        me: String,
        pool: Vec<Block>,
        seal: Seal,
        leads: watch::Receiver<Watch>,
        bell: Arc<Notify>,
    ) -> Self {
        Self {
            client,
            me,
            pool,
            seal,
            leads,
            bell,
            under_way: Arc::default(),
            given_up: GivenUp::default(),
        }
    }

    /// While the cluster does not answer, what it last said stands.
    pub async fn follow(mut self, tell: watch::Sender<Told>, refuse: watch::Sender<Vec<Refused>>) {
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
        let mut before = kept().view.given;
        let mut silent = false;
        loop {
            let asked = Instant::now();
            match self.ask(&client, &before).await {
                Ok((view, refused)) => {
                    if std::mem::take(&mut silent) {
                        tracing::info!("the cluster answers again");
                    }
                    for refused in refused.iter().filter(|new| !refused_before.contains(new)) {
                        tracing::warn!(machine = %refused.id, "{}", refused.why);
                    }
                    let _ = refuse.send(refused.clone());
                    refused_before = refused;
                    if tell.borrow().view != view
                        && let Err(error) = write_json(KEPT, &view)
                    {
                        tracing::warn!("what the cluster says is not kept: {error:#}");
                    }
                    before.clone_from(&view.given);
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
            tokio::time::sleep(SOON).await;
            let _ = tokio::time::timeout(ASK - SOON, self.bell.notified()).await;
        }
    }

    async fn ask(
        &mut self,
        client: &Client,
        before: &BTreeMap<Ipv4Addr, Given>,
    ) -> anyhow::Result<(View, Vec<Refused>)> {
        tokio::time::timeout(WITHIN, async {
            let (nodes, dead) = cluster::nodes(client).await?;
            let apart = cluster::apart(client).await?;
            let machines = client.machines().list().await?;
            // Asked for after the machines: one that is missing among them was
            // removed before, and its plan was written before that.
            let planned = takeover::planned(client, &self.seal).await?;
            let reserved = takeover::reserved(&planned, &machines);
            let asking = cluster::asking(&machines, &apart, &self.seal);
            let (given, refused) = given(asking, before, &reserved, &self.pool);
            let watch = self.leads.borrow().clone();
            let lost = self
                .given_up
                .lost(dead.clone(), &watch.there, Instant::now());
            if watch.leads {
                for (machine, has) in
                    cluster::notes(&machines, &given, &self.seal, SystemTime::now())
                {
                    if let Err(error) = cluster::note(client, &machine, has).await {
                        tracing::debug!(%machine, "who has its address is not noted yet: {error:#}");
                    }
                }
                let mut tasks = takeover::wanted(&machines, &given, &lost);
                let under_way = locked(&self.under_way).clone();
                tasks.extend(
                    takeover::left_undone(client, planned, &machines, &dead, &under_way).await?,
                );
                for task in tasks {
                    self.begin(client, task);
                }
            }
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
        let (client, seal) = (client.clone(), self.seal.clone());
        let under_way = Arc::clone(&self.under_way);
        tokio::spawn(async move {
            if let Err(error) = takeover::run(&client, &seal, task).await {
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
