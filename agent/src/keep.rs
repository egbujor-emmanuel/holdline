//! Keeps a machine alive past its server: takes points of it over and over,
//! and lets go of what it sent only once a point taken after that is safe in
//! the pool. Whatever fails here, nothing is let go: a machine that cannot be
//! kept safe for a while falls silent for that while, and never says to the
//! outside what a copy of it would not know.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use tokio::task::{JoinHandle, block_in_place};
use virtax::{Client, MachineId, Point, PointId, PointState};

use crate::host;
use crate::programs::Waited;
use crate::pulse::Pulse;
use crate::queue::Queue;

/// A point's labels: the worker it was taken on, and that a takeover has begun
/// from it.
pub const ON: &str = "holdline-on";
pub const TAKING: &str = "holdline-taking";
/// In the place of [`ON`] on a point that no takeover may begin from any more:
/// the worker whose agent said so, and removes it.
pub const PAST: &str = "holdline-past";

const NAME: &str = "holdline";
const PATIENCE: Duration = Duration::from_secs(20);
const AGAIN: Duration = Duration::from_millis(200);
/// How long a machine that sends nothing is left alone between points. No one
/// outside has seen what it did since the last one, so a copy may do it again.
const REST: Duration = Duration::from_secs(2);
/// How long a point asked for before may take to be safe.
const SETTLES: Duration = Duration::from_secs(5);
/// How long a machine that does not come to rest has from one point to the next.
/// After a point it has to copy each page again before it can write there, and
/// that takes up to half a second however quick the point was: with less time it
/// would do little else.
const APART: Duration = Duration::from_secs(2);
/// A machine whose output has waited for a point for this long is silent.
const SILENT: Duration = Duration::from_secs(1);
/// How often it is looked whether something waits, and the machine rests.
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
    progress: Arc<Mutex<Progress>>,
    task: JoinHandle<()>,
}

/// How far the keeping of a machine is.
#[derive(Clone, Copy, Debug, Default)]
struct Progress {
    /// When the newest safe point was taken, if there is one.
    safe: Option<Instant>,
    /// Since when what waits now has waited for a point to be safe.
    waits: Option<Instant>,
}

impl Progress {
    /// Whether the machine is heard outside: a point of it is safe, and none
    /// has been waited for for long.
    fn speaks(self, now: Instant) -> bool {
        let waits = self.waits.map(|since| now.duration_since(since));
        self.safe.is_some() && waits.is_none_or(|waits| waits < SILENT)
    }
}

fn noted(progress: &Mutex<Progress>, change: impl FnOnce(&mut Progress)) {
    change(&mut progress.lock().unwrap_or_else(PoisonError::into_inner));
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Keeper {
    /// Begins to keep the machine at `tap`, whose output waits in `queue` already.
    pub fn start(client: Client, kept: Kept, tap: u32, queue: Queue) -> Self {
        let progress = Arc::default();
        let keeping = keep(client, kept.clone(), tap, queue, Arc::clone(&progress));
        Self {
            kept,
            progress,
            task: tokio::spawn(keeping),
        }
    }

    /// Since when the newest safe point has been taken, when there is one.
    pub fn safe_since(&self) -> Option<Instant> {
        self.progress().safe
    }

    /// Whether the machine is heard outside now. While virtax takes no points,
    /// such as during a move, it is not, and what comes for it is to be kept.
    pub fn speaks(&self) -> bool {
        self.progress().speaks(Instant::now())
    }

    fn progress(&self) -> Progress {
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn keep(client: Client, kept: Kept, tap: u32, queue: Queue, progress: Arc<Mutex<Progress>>) {
    // Where nothing was held until now, a point from before covers less than
    // what has been sent since, whichever worker it was taken on: no takeover
    // may begin from one. They stay until a newer one is safe all the same:
    // that shares most of its memory with them, and virtax would have to save
    // it all again. Where an agent before this one has held it all along, its
    // last point is good until the first of this one's is safe.
    if !queue.is_covered() {
        until_done(&kept, "its older points still count", || {
            retire_points(&client, &kept)
        })
        .await;
        until_done(&kept, "that it is held is not noted", async || {
            block_in_place(|| queue.cover())
        })
        .await;
    }
    until_done(&kept, "its queue does not begin", async || {
        block_in_place(|| queue.begin())
    })
    .await;
    // Those still there go once there is a newer one.
    let mut older: Vec<PointId> = until_done(&kept, "its older points are not known", async || {
        let points = points_of(&client, &kept).await?;
        Ok(points.into_iter().map(|point| point.id).collect())
    })
    .await;
    let mut waited = until_done(&kept, "what waits is not seen", async || Waited::of(&queue)).await;
    let mut last: Option<PointId> = None;
    let mut covered = 0;
    let mut due = Instant::now();
    let mut pulse = None;
    let mut said = false;
    loop {
        if last.is_some() {
            // Not before: a machine has a tap before it has a processor, and
            // only one that runs has had a point taken.
            pulse = pulse.or_else(|| pulse_of(&kept, tap, &mut said));
            something_waits(&waited, covered).await;
            is_ready(pulse.as_ref(), due).await;
        }
        let round = Instant::now();
        noted(&progress, |now| now.waits = Some(round));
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
        due = round + APART;
        noted(&progress, |now| now.safe = Some(round));
        until_done(&kept, "what it sent is not let go", async || {
            block_in_place(|| queue.let_go())
        })
        .await;
        noted(&progress, |now| now.waits = None);
        if let Err(error) = waited.make_room() {
            tracing::debug!("how many wait is counted on: {error:#}");
        }
        tracing::debug!(?ended, ?safe, let_go = ?round.elapsed(), "a round");
        if last.is_none() {
            tracing::info!(machine = %kept.machine, address = %kept.private, "is kept: a point of it is safe");
        }
        // Beside the next round: what waits need not wait for this.
        older.extend(last.replace(point));
        tokio::spawn(remove(client.clone(), std::mem::take(&mut older)));
    }
}

/// Removes points that a newer one has taken the place of, each once it has
/// settled: see [`forget_points`].
async fn remove(client: Client, points: Vec<PointId>) {
    for id in points {
        let point = client.point(id);
        let begun = Instant::now();
        while begun.elapsed() < SETTLES
            && point
                .get()
                .await
                .is_ok_and(|point| point.state == PointState::Keeping)
        {
            tokio::time::sleep(AGAIN).await;
        }
        if let Err(error) = point.remove().await {
            tracing::debug!("a point stays until the machine leaves: {error}");
        }
    }
}

/// Returns once something waits that no point covers yet, or after [`REST`].
/// A time that cannot be read is taken for something that waits.
async fn something_waits(waited: &Waited, covered: u64) {
    let until = Instant::now() + REST;
    while Instant::now() < until && waited.last().is_ok_and(|last| last == covered) {
        tokio::time::sleep(LOOK).await;
    }
}

/// Returns once the machine rests, seen twice in a row, for then it has said
/// all it has to say for now; or when the point is `due`, for one that works on.
async fn is_ready(pulse: Option<&Pulse>, due: Instant) {
    let mut rested = false;
    while Instant::now() < due {
        let rests = pulse.is_some_and(Pulse::is_at_rest);
        if rests && rested {
            return;
        }
        rested = rests;
        tokio::time::sleep(LOOK).await;
    }
}

/// Finds the machine's processors. Where that fails it is tried again with the
/// next point, and is `said` once.
fn pulse_of(kept: &Kept, tap: u32, said: &mut bool) -> Option<Pulse> {
    let pulse = host::device(tap)
        .context("its tap is gone")
        .and_then(|tap| Pulse::of(&tap));
    pulse
        .inspect_err(|error| {
            if !std::mem::replace(said, true) {
                tracing::warn!(machine = %kept.machine, "whether it rests is not seen yet, so its points are further apart: {error:#}");
            }
        })
        .ok()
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
        .label(ON, &kept.on)
        .wait()
        .await?;
    match point.state {
        PointState::Ready if point.doubtful.is_none() => {
            // A point may become ready after its machine is removed, when only
            // its last pieces were missing, and after a takeover has chosen an
            // older one. If the machine is there now, whoever removes it later
            // finds this point.
            let machine = client
                .machine(&point.of)
                .get()
                .await
                .context("the machine is not there any more")?;
            match machine.on.map(|on| on.to_string()) {
                Some(on) if on == kept.on => Ok(point.id),
                Some(on) => {
                    // It was taken there, and says that it was taken here.
                    client.point(point.id).remove().await?;
                    bail!("the machine has moved to {on}")
                }
                None => bail!("the machine is on no worker any more"),
            }
        }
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

/// Takes it off every point that the agents took of a machine that a takeover
/// may begin from it, but for one that a takeover has begun from.
///
/// They are not removed here. A machine that comes back to a worker soon would
/// have points there that never get ready: virtax gives up what only they had of
/// its memory, while that worker takes it for saved and does not save it again.
async fn retire_points(client: &Client, kept: &Kept) -> anyhow::Result<()> {
    for point in points_of(client, kept).await? {
        if let Some(labels) = retired(&point.labels, &kept.on) {
            client.point(point.id).update().labels(labels).await?;
        }
    }
    Ok(())
}

/// The labels of a point once the agent on `by` has retired it, if it was not.
fn retired(labels: &BTreeMap<String, String>, by: &str) -> Option<BTreeMap<String, String>> {
    labels.contains_key(ON).then(|| {
        let others = labels.iter().filter(|(label, _)| *label != ON);
        others
            .map(|(label, value)| (label.clone(), value.clone()))
            .chain([(PAST.to_owned(), by.to_owned())])
            .collect()
    })
}

/// Whether the agents took the point with these labels.
pub fn is_ours(labels: &BTreeMap<String, String>) -> bool {
    [ON, PAST].iter().any(|label| labels.contains_key(*label))
}

/// Removes the points that the agent on this worker took of a machine or has
/// retired, but for one that a takeover has begun from.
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
            .filter(|point| {
                [ON, PAST]
                    .iter()
                    .any(|label| point.labels.get(*label) == Some(&kept.on))
            })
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

/// The points that the agents took of a machine and no takeover has begun from.
async fn points_of(client: &Client, kept: &Kept) -> anyhow::Result<Vec<Point>> {
    let points = client
        .points()
        .list()
        .of(kept.machine.as_str())
        .await
        .context("the points are not listed")?;
    Ok(points
        .into_iter()
        .filter(|point| is_ours(&point.labels) && !point.labels.contains_key(TAKING))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retired_point_is_still_ours_but_no_takeover_begins_from_it() {
        let labels = |all: &[(&str, &str)]| -> BTreeMap<String, String> {
            all.iter()
                .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
                .collect()
        };
        let taken = labels(&[(ON, "worker-0"), ("team", "blue")]);
        let past = retired(&taken, "worker-1").expect("it was not retired");
        assert_eq!(past, labels(&[(PAST, "worker-1"), ("team", "blue")]));
        assert!(is_ours(&taken) && is_ours(&past));
        assert_eq!(retired(&past, "worker-0"), None);
        assert!(!is_ours(&labels(&[("team", "blue")])));
    }

    #[test]
    fn a_machine_speaks_once_a_point_is_safe_and_while_none_is_long_in_coming() {
        let start = Instant::now();
        let progress = |safe, waits| Progress { safe, waits };
        assert!(!progress(None, None).speaks(start));
        assert!(!progress(None, Some(start)).speaks(start));
        assert!(progress(Some(start), None).speaks(start + SILENT * 9));
        let waiting = progress(Some(start), Some(start));
        assert!(waiting.speaks(start + SILENT / 2));
        assert!(!waiting.speaks(start + SILENT));
    }
}
