//! Carries a kept machine on from its last safe point when its server is lost.
//!
//! It needs no step on the lost server, which may be cut off and still run. The
//! machine is removed from the cluster first, and with that every point of it
//! that is not safe yet fails: from then on nothing it sends is let go there.
//! Only then is the newest safe point chosen, so none that has let anything go
//! can come after it.
//!
//! The agent that does this may be lost as well, at any step. So before the
//! machine is removed all that its copy needs is written on a point of it, and
//! what comes after that is done the same way by whoever finds such a point,
//! as often as it takes.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use virtax::{
    Block, Client, DiskId, HostTarget, Machine, MachineId, Phase, Point, PointState, Target,
};

use crate::cluster::{self, LABELS};
use crate::keep::{ON, TAKING};
use crate::seal::{Carried, Seal};
use crate::view::{CARRIED, Given, KEEP, LABEL, Lost, Reserved};

/// What the machine's copy is to be, written on the point before the machine is
/// removed: over as many labels as it takes, numbered from `holdline-plan-00`.
const PLAN: &str = "holdline-plan-";
/// The seal of the plan.
const SEAL: &str = "holdline-seal";
/// On a disk made for a machine's copy: which machine.
const FOR: &str = "holdline-for";
/// So many letters virtax lets a label's value have.
const LETTERS: usize = 255;

const REMOVED_WITHIN: Duration = Duration::from_secs(60);
const RUNS_WITHIN: Duration = Duration::from_secs(30);
const AGAIN: Duration = Duration::from_millis(200);
/// How long an end that failed, and that no other agent could make, waits.
const ALONE: Duration = Duration::from_secs(5);

/// What is to be done about a machine.
#[derive(Debug)]
pub enum Task {
    /// Its server is lost.
    Begin { machine: Box<Machine>, from: String },
    /// It is removed, and this says what is left to do.
    Finish(Box<Planned>),
}

impl Task {
    /// Names it, so that it is done once at a time.
    pub fn name(&self) -> String {
        match self {
            Self::Begin { machine, .. } => machine.id.to_string(),
            Self::Finish(planned) => planned.of.to_string(),
        }
    }
}

/// What a machine's copy needs that no point holds by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Plan {
    name: String,
    labels: BTreeMap<String, String>,
    tags: Vec<String>,
    /// Since when the machine, or the one it was carried on from, had its address.
    since: SystemTime,
    /// The public ports that led to it, with the net device and its port.
    ports: Vec<(String, String, u16)>,
    /// The host names that led to it, with its port.
    hosts: Vec<(String, u16)>,
}

/// A takeover that is written down.
#[derive(Clone, Debug)]
pub struct Planned {
    /// The machine, and the worker it was kept on.
    pub of: MachineId,
    on: String,
    /// The point it is written on, and whether that is safe.
    point: virtax::PointId,
    ready: bool,
    private: Option<Ipv4Addr>,
    plan: Plan,
}

impl Planned {
    fn read(seal: &Seal, point: &Point) -> Option<Self> {
        let on = point.labels.get(ON)?;
        let written = joined(&point.labels);
        let parts = [point.of.to_string(), on.clone(), written];
        if !seal.holds(
            &parts.each_ref().map(String::as_str),
            point.labels.get(SEAL)?,
        ) {
            return None;
        }
        Some(Self {
            of: point.of.clone(),
            on: on.clone(),
            point: point.id.clone(),
            ready: point.state == PointState::Ready,
            private: cluster::private(&point.shape),
            plan: serde_json::from_str(&parts[2]).ok()?,
        })
    }
}

/// The labels that say `plan`, in pieces that virtax takes, or none when a
/// point that has `others` already has no room for so many.
fn spread(plan: &str, others: usize) -> Option<Vec<(String, String)>> {
    let letters: Vec<char> = plan.chars().collect();
    let pieces: Vec<(String, String)> = letters
        .chunks(LETTERS)
        .enumerate()
        .map(|(at, piece)| (format!("{PLAN}{at:02}"), piece.iter().collect()))
        .collect();
    (others + pieces.len() <= LABELS).then_some(pieces)
}

fn joined(labels: &BTreeMap<String, String>) -> String {
    labels
        .iter()
        .filter(|(label, _)| label.starts_with(PLAN))
        .map(|(_, piece)| piece.as_str())
        .collect()
}

pub fn is_kept(machine: &Machine) -> bool {
    machine.labels.contains_key(LABEL) && machine.labels.get(KEEP).is_some_and(|keep| keep == "yes")
}

/// The machines to take over: kept, meant to run, and on a worker that is
/// lost.
pub fn wanted(
    machines: &[Machine],
    given: &BTreeMap<Ipv4Addr, Given>,
    lost: &BTreeSet<String>,
) -> Vec<Task> {
    let kept: BTreeSet<&str> = given
        .values()
        .filter(|given| given.keep)
        .map(|given| given.machine.as_str())
        .collect();
    machines
        .iter()
        .filter(|machine| machine.wanted == Phase::Running)
        .filter(|machine| kept.contains(machine.id.to_string().as_str()))
        .filter_map(|machine| {
            let on = machine.on.as_ref()?.to_string();
            lost.contains(&on).then(|| Task::Begin {
                machine: Box::new(machine.clone()),
                from: on,
            })
        })
        .collect()
}

/// The takeovers that are written down. A plan that the agents have not sealed
/// is someone else's label, and not one.
pub async fn planned(client: &Client, seal: &Seal) -> anyhow::Result<Vec<Planned>> {
    let points = client.points().list().label(TAKING, "yes").await?;
    Ok(points
        .iter()
        .filter_map(|point| Planned::read(seal, point))
        .collect())
}

/// The addresses that wait for the copies of machines that are removed.
pub fn reserved(planned: &[Planned], machines: &[Machine]) -> Reserved {
    planned
        .iter()
        .filter(|planned| machines.iter().all(|machine| machine.id != planned.of))
        .filter_map(|planned| {
            let address = planned.plan.labels.get(LABEL)?.parse().ok()?;
            // Where another machine has its private address by now, a word of
            // the lost one would be taken for a word of that one.
            let has_it = |machine: &Machine| cluster::private(&machine.shape) == planned.private;
            let lost = Lost {
                machine: planned.of.to_string(),
                private: planned.private.filter(|_| !machines.iter().any(has_it)),
            };
            Some((address, lost))
        })
        .collect()
}

/// What becomes of a takeover that an agent began and did not end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// The machine is removed: only the copy is left to make.
    Finish,
    /// The machine is still there, on a lost server or stopped by the agent
    /// that began: it is begun anew.
    Begin,
    /// The server is back with the machine on it. Left there, the plan would
    /// bring the machine back once its owner has removed it.
    CallOff,
}

/// Where a machine is that the cluster still has.
#[derive(Clone, Copy, Debug)]
struct Stands<'m> {
    on: Option<&'m str>,
    is_to_run: bool,
}

fn fate(machine: Option<Stands<'_>>, dead: &BTreeSet<String>) -> Fate {
    match machine {
        None => Fate::Finish,
        Some(Stands {
            on: Some(on),
            is_to_run: true,
        }) if !dead.contains(on) => Fate::CallOff,
        Some(_) => Fate::Begin,
    }
}

/// The takeovers left to finish. Those that are not needed any more are
/// called off, but for the ones `under_way` here.
pub async fn left_undone(
    client: &Client,
    planned: Vec<Planned>,
    machines: &[Machine],
    dead: &BTreeSet<String>,
    under_way: &BTreeSet<String>,
) -> anyhow::Result<Vec<Task>> {
    let mut tasks = Vec::new();
    for planned in planned {
        if under_way.contains(&planned.of.to_string()) {
            continue;
        }
        let machine = machines.iter().find(|machine| machine.id == planned.of);
        let on = machine.and_then(|machine| machine.on.as_ref().map(ToString::to_string));
        let stands = machine.map(|machine| Stands {
            on: on.as_deref(),
            is_to_run: machine.wanted == Phase::Running,
        });
        match (fate(stands, dead), machine) {
            (Fate::Begin, Some(machine)) => tasks.push(Task::Begin {
                machine: Box::new(machine.clone()),
                from: planned.on,
            }),
            (Fate::CallOff, _) => {
                client.point(&planned.point).remove().await?;
                tracing::info!(machine = %planned.of, "its server is back: it is not carried on");
            }
            _ if planned.ready => tasks.push(Task::Finish(Box::new(planned))),
            _ => {}
        }
    }
    Ok(tasks)
}

pub async fn run(client: &Client, seal: &Seal, task: Task) -> anyhow::Result<()> {
    let (planned, is_written) = match task {
        Task::Begin { machine, from } => begin(client, seal, &machine, &from).await?,
        Task::Finish(planned) => (*planned, true),
    };
    loop {
        match finish(client, seal, &planned).await {
            // Nobody else could end it: this agent alone knows what is left.
            Err(error) if !is_written => {
                tracing::error!(machine = %planned.of, "is not carried on yet: {error:#}");
                tokio::time::sleep(ALONE).await;
            }
            done => return done,
        }
    }
}

/// Writes down what the machine's copy needs, and removes the machine.
/// Answers that, and whether it could be written.
async fn begin(
    client: &Client,
    seal: &Seal,
    machine: &Machine,
    from: &str,
) -> anyhow::Result<(Planned, bool)> {
    let point = newest_safe(client, &machine.id, from).await?;
    tracing::info!(machine = %machine.id, %from, "its server is lost: carrying it on");
    // What leads to the machine is read while it is there: its removal points
    // them nowhere.
    let ports = client.ports().list().machine(&machine.id).await?;
    let hosts = client.hosts().list().machine(&machine.id).await?;
    let since = Carried::of(seal, machine)
        .map(|carried| carried.since)
        .or(machine.made)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let plan = Plan {
        name: machine.name.clone(),
        labels: machine
            .labels
            .iter()
            .filter(|(label, _)| *label != CARRIED)
            .map(|(label, value)| (label.clone(), value.clone()))
            .collect(),
        tags: machine.tags.clone(),
        since,
        ports: ports
            .into_iter()
            .filter_map(|port| Some((port.id.to_string(), port.to?)))
            .map(|(id, to)| (id, to.net, to.port))
            .collect(),
        hosts: hosts
            .into_iter()
            .filter_map(|host| Some((host.id.to_string(), host.to?.port)))
            .collect(),
    };
    let is_written = write(client, seal, &point, from, &plan).await?;
    let planned = Planned {
        of: machine.id.clone(),
        on: from.to_owned(),
        private: cluster::private(&point.shape),
        point: point.id,
        ready: true,
        plan,
    };
    client.machine(&machine.id).stop().force().await?;
    remove(client, machine).await?;
    Ok((planned, is_written))
}

/// Writes the plan on the point, when there is room for it.
async fn write(
    client: &Client,
    seal: &Seal,
    point: &Point,
    on: &str,
    plan: &Plan,
) -> anyhow::Result<bool> {
    let written = serde_json::to_string(plan)?;
    let mut labels = point.labels.clone();
    labels.retain(|label, _| !label.starts_with(PLAN));
    labels.insert(TAKING.to_owned(), "yes".to_owned());
    let mac = seal.of(&[point.of.as_ref(), on, &written]);
    labels.insert(SEAL.to_owned(), mac);
    let Some(pieces) = spread(&written, labels.len()) else {
        tracing::warn!(machine = %point.of, "has more labels, ports and names than a point can note: if this agent ends before the copy runs, no other can finish it");
        return Ok(false);
    };
    labels.extend(pieces);
    client.point(&point.id).update().labels(labels).await?;
    Ok(true)
}

/// Makes the copy, unless it is made, leads to it what led to the machine, and
/// forgets the takeover once the copy runs.
async fn finish(client: &Client, seal: &Seal, planned: &Planned) -> anyhow::Result<()> {
    let Planned { of, on, plan, .. } = planned;
    let carried = Carried {
        was: of.to_string(),
        since: plan.since,
    }
    .written(seal);
    let made = client.machines().list().label(CARRIED, &carried).await?;
    // A fork of the copy has its labels, and was made after it.
    let copy = match made.into_iter().min_by_key(|machine| machine.made) {
        Some(copy) => copy,
        None => {
            let point = newest_safe(client, of, on).await?;
            make(client, &point, plan, &carried).await?
        }
    };
    for (port, net, to) in &plan.ports {
        let to = Target::new(&copy.id, net, *to);
        client.port(port.as_str()).point(Some(to)).await?;
    }
    for (host, to) in &plan.hosts {
        let to = HostTarget::new(&copy.id, *to);
        client.host(host.as_str()).point(to).await?;
    }
    // The copy starts from its point: only once it runs may that go.
    let runs_on = runs(client, &copy).await?;
    forget(client, of).await?;
    tracing::info!(machine = %of, as_ = %copy.id, on = %runs_on, "carried on");
    Ok(())
}

/// Waits until the copy runs, and says where.
async fn runs(client: &Client, made: &Machine) -> anyhow::Result<String> {
    let running = tokio::time::timeout(RUNS_WITHIN, client.machine(&made.id).until(Phase::Running))
        .await
        .with_context(|| format!("its copy {} does not run after {RUNS_WITHIN:?}", made.id))?
        .with_context(|| format!("its copy {} does not run", made.id))?;
    Ok(running.on.map(|on| on.to_string()).unwrap_or_default())
}

/// Removes the points the agents took of a machine that is gone and has been
/// carried on. Those that its owner took stay.
async fn forget(client: &Client, machine: &MachineId) -> anyhow::Result<()> {
    let points = client.points().list().of(machine).await?;
    for point in points.iter().filter(|point| point.labels.contains_key(ON)) {
        client
            .point(&point.id)
            .remove()
            .await
            .context("a point of the lost machine stays")?;
    }
    Ok(())
}

/// The newest point that is safe and was taken where the machine ran last.
async fn newest_safe(client: &Client, machine: &MachineId, from: &str) -> anyhow::Result<Point> {
    let points = client.points().list().of(machine).await?;
    newest_of(points, from).context("no point of it is safe: it was not kept on that worker yet")
}

fn newest_of(points: Vec<Point>, from: &str) -> Option<Point> {
    points
        .into_iter()
        .filter(|point| point.state == PointState::Ready && point.doubtful.is_none())
        .filter(|point| point.labels.get(ON).is_some_and(|on| on == from))
        .max_by_key(|point| point.made)
}

async fn remove(client: &Client, machine: &Machine) -> anyhow::Result<()> {
    let start = tokio::time::Instant::now();
    loop {
        match client.machine(&machine.id).remove().await {
            Ok(_) => return Ok(()),
            Err(error) if start.elapsed() > REMOVED_WITHIN => {
                return Err(error).context("the lost machine is not removed");
            }
            Err(_) => tokio::time::sleep(AGAIN).await,
        }
    }
}

/// Makes the copy, with every device and the very addresses it had, so that
/// nothing changes for what runs in it.
async fn make(
    client: &Client,
    point: &Point,
    plan: &Plan,
    carried: &str,
) -> anyhow::Result<Machine> {
    let was = point.of.to_string();
    // There is no copy, so these are from an attempt that failed.
    for disk in client.disks().list().label(FOR, &was).await? {
        client
            .disk(&disk.id)
            .remove()
            .await
            .context("a disk of an attempt before stays")?;
    }
    let boot = copied(client, point, "boot", &was).await?;
    let mut create = client
        .machines()
        .create_from_point(&point.id, &boot)
        .label(CARRIED, carried);
    if !plan.name.is_empty() {
        create = create.name(&plan.name);
    }
    for (label, value) in &plan.labels {
        create = create.label(label, value);
    }
    for tag in &plan.tags {
        create = create.tag(tag);
    }
    for net in point.shape.nets() {
        create = create.net(net.clone());
    }
    for block in point.shape.blocks().filter(|block| !block.is_boot()) {
        let copy = copied(client, point, &block.name, &was).await?;
        let mut with = Block::new(&block.name, &copy);
        if let Some(path) = &block.mount_at {
            with = with.mount_at(path);
        }
        create = create.block(with);
    }
    Ok(create.await?)
}

/// A copy of a disk as the point has it, labelled as made for the machine `was`.
async fn copied(client: &Client, point: &Point, disk: &str, was: &str) -> anyhow::Result<DiskId> {
    let frozen = point
        .disk(disk)
        .with_context(|| format!("the point has no disk {disk}"))?;
    let copy = client.disk(frozen).copy().label(FOR, was).wait().await?;
    Ok(copy.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_takeover_cut_short_is_finished_begun_anew_or_called_off() {
        let dead = BTreeSet::from(["w-0".to_owned()]);
        let stands = |on, is_to_run| fate(Some(Stands { on, is_to_run }), &dead);
        assert_eq!(fate(None, &dead), Fate::Finish, "the machine is removed");
        assert_eq!(stands(Some("w-0"), true), Fate::Begin);
        assert_eq!(stands(Some("w-1"), true), Fate::CallOff);
        assert_eq!(stands(None, true), Fate::Begin, "it is on no worker");
        // The agent before has stopped it, and ended before it was removed.
        for on in [None, Some("w-0"), Some("w-1")] {
            assert_eq!(stands(on, false), Fate::Begin, "stopped, on {on:?}");
        }
    }

    #[test]
    fn a_plan_of_any_length_is_read_from_the_pieces_it_was_written_in() {
        for length in [1, LETTERS, LETTERS + 1, LETTERS * 60] {
            let plan: String = "a\u{e9}\u{4e16}\"".chars().cycle().take(length).collect();
            let pieces = spread(&plan, 4).expect("there is room");
            assert!(pieces.iter().all(|(label, piece)| {
                label.len() <= 63 && (1..=LETTERS).contains(&piece.chars().count())
            }));
            assert_eq!(joined(&pieces.into_iter().collect()), plan);
        }
        assert!(spread(&"a".repeat(LETTERS * 60 + 1), 4).is_none());
    }
}
