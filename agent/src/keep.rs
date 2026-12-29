//! Keeps a machine alive past its server: takes points of it over and over,
//! and lets go of what it sent only once a point taken after that is safe in
//! the pool. Whatever fails here, nothing is let go: a machine that cannot be
//! kept safe for a while falls silent for that while, and never says to the
//! outside what a copy of it would not know.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use tokio::task::{JoinHandle, block_in_place};
use virtax::{Client, MachineId, Point, PointId, PointState};

use crate::programs::Waited;
use crate::queue::Queue;

/// A point's labels: the private address of the machine it is of, the worker
/// it was taken on, and that a takeover has begun from it.
pub const OF: &str = "holdline-of";
pub const ON: &str = "holdline-on";
pub const TAKING: &str = "holdline-taking";

const NAME: &str = "holdline";
const PATIENCE: Duration = Duration::from_secs(20);
const AGAIN: Duration = Duration::from_millis(200);
/// How long a machine that sends nothing is left alone between points. No one
/// outside has seen what it did since the last one, so a copy may do it again.
const REST: Duration = Duration::from_secs(2);
/// How long a point asked for before may take to be safe.
const SETTLES: Duration = Duration::from_secs(5);
/// How often it is looked whether something waits.
const LOOK: Duration = Duration::from_millis(2);

/// Which machine is kept, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub machine: String,
    pub private: Ipv4Addr,
    pub on: String,
}

/// Keeping goes on until this is dropped.
pub struct Keeper {
    pub kept: Kept,
    safe: Arc<Mutex<Option<Instant>>>,
    task: JoinHandle<()>,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Keeper {
    /// Begins to keep a machine whose output waits in `queue` already.
    pub fn start(client: Client, kept: Kept, queue: Queue) -> Self {
        let safe = Arc::default();
        let task = tokio::spawn(keep(client, kept.clone(), queue, Arc::clone(&safe)));
        Self { kept, safe, task }
    }

    /// Since when the newest safe point has been taken, when there is one.
    pub fn safe_since(&self) -> Option<Instant> {
        *self.safe.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn keep(client: Client, kept: Kept, queue: Queue, last_safe: Arc<Mutex<Option<Instant>>>) {
    // A point from before covers less than what has been sent since, unheld:
    // no takeover may begin from one.
    until_done(&kept, "its older points are not removed", || {
        forget_points(&client, &kept)
    })
    .await;
    until_done(&kept, "its queue does not begin", async || {
        block_in_place(|| queue.begin())
    })
    .await;
    let waited = until_done(&kept, "what waits is not seen", async || Waited::of(&queue)).await;
    let mut last: Option<PointId> = None;
    let mut covered = 0;
    loop {
        if last.is_some() {
            rest(&waited, covered).await;
        }
        let round = Instant::now();
        covered = waited.last().unwrap_or(covered);
        // A packet is noted just before it is in the queue.
        tokio::time::sleep(LOOK).await;
        until_done(&kept, "its output cannot be held", async || {
            block_in_place(|| queue.end_epoch())
        })
        .await;
        let ended = round.elapsed();
        // A point that fails is asked for again within the same epoch: any
        // later one covers what waited when the epoch ended as well.
        let point = until_done(
            &kept,
            "no point of it is safe, and what it sends waits",
            || point_of(&client, &kept),
        )
        .await;
        let safe = round.elapsed();
        *last_safe.lock().unwrap_or_else(PoisonError::into_inner) = Some(round);
        until_done(&kept, "what it sent is not let go", async || {
            block_in_place(|| queue.let_go())
        })
        .await;
        tracing::debug!(?ended, ?safe, let_go = ?round.elapsed(), "a round");
        if last.is_none() {
            tracing::info!(machine = %kept.machine, address = %kept.private, "is kept: a point of it is safe");
        }
        if let Some(before) = last.replace(point) {
            // Beside the next round: what waits need not wait for this.
            let client = client.clone();
            tokio::spawn(async move {
                if let Err(error) = client.point(before).remove().await {
                    tracing::debug!("a point stays until the machine leaves: {error}");
                }
            });
        }
    }
}

/// Returns once something waits that no point covers yet, or after [`REST`].
/// A time that cannot be read is taken for something that waits.
async fn rest(waited: &Waited, covered: u64) {
    let until = Instant::now() + REST;
    while Instant::now() < until && waited.last().is_ok_and(|last| last == covered) {
        tokio::time::sleep(LOOK).await;
    }
}

async fn until_done<T, F>(kept: &Kept, otherwise: &str, mut attempt: impl FnMut() -> F) -> T
where
    F: Future<Output = anyhow::Result<T>>,
{
    let mut said = false;
    loop {
        let error = match tokio::time::timeout(PATIENCE, attempt()).await {
            Ok(Ok(done)) => {
                if said {
                    tracing::info!(machine = %kept.machine, "is kept again");
                }
                return done;
            }
            Ok(Err(error)) => error,
            Err(_) => anyhow::anyhow!("no answer for {PATIENCE:?}"),
        };
        if !std::mem::replace(&mut said, true) {
            tracing::warn!(machine = %kept.machine, "{otherwise}: {error:#}");
        }
        tokio::time::sleep(AGAIN).await;
    }
}

async fn point_of(client: &Client, kept: &Kept) -> anyhow::Result<PointId> {
    let machine = MachineId::from(kept.machine.as_str());
    let point: Point = client
        .machine(machine)
        .capture()
        .name(NAME)
        .label(OF, kept.private.to_string())
        .label(ON, &kept.on)
        .wait()
        .await?;
    match point.state {
        PointState::Ready if point.doubtful.is_none() => Ok(point.id),
        PointState::Ready => {
            let _ = client.point(point.id).remove().await;
            bail!("virtax does not vouch for the point it took")
        }
        PointState::Failed { why } => {
            let _ = client.point(point.id).remove().await;
            bail!("{why}")
        }
        PointState::Keeping => bail!("the point is not ready"),
    }
}

/// Removes the points taken of a machine on this worker, but for one that a
/// takeover has begun from.
///
/// One that is still being taken is left to settle first: virtax takes no other
/// point of the machine for 30 seconds when one is removed under its hands. It
/// may also be one that is never taken, and that goes after [`SETTLES`].
pub async fn forget_points(client: &Client, kept: &Kept) -> anyhow::Result<()> {
    let begun = Instant::now();
    loop {
        let (open, settled): (Vec<Point>, Vec<Point>) = points_of(client, kept)
            .await?
            .into_iter()
            .partition(|point| point.state == PointState::Keeping);
        let waits = !open.is_empty() && begun.elapsed() < SETTLES;
        let gone = settled
            .into_iter()
            .chain(open.into_iter().filter(|_| !waits));
        for point in gone {
            client.point(point.id).remove().await?;
        }
        if !waits {
            return Ok(());
        }
        tokio::time::sleep(AGAIN).await;
    }
}

async fn points_of(client: &Client, kept: &Kept) -> anyhow::Result<Vec<Point>> {
    let private = kept.private.to_string();
    let points = client
        .points()
        .list()
        .await
        .context("the points are not listed")?;
    Ok(points
        .into_iter()
        .filter(|point| {
            let labelled = |label: &str| point.labels.get(label).map(String::as_str);
            labelled(OF) == Some(&private)
                && labelled(ON) == Some(&kept.on)
                && labelled(TAKING).is_none()
        })
        .collect())
}
