//! Carries a kept machine on from its last safe point when its server is lost.
//!
//! It needs no step on the lost server, which may be cut off and still run. The
//! machine is removed from the cluster first, and with that every point of it
//! that is not safe yet fails: from then on nothing it sends is let go there.
//! Only then is the newest safe point chosen. One that becomes ready later
//! still lets nothing go: the lost server asks for the machine once a point is
//! ready, and there is none (`keep::point_of`).
//!
//! The agent that does this may be lost as well, at any step. So before the
//! machine is removed all that its copy needs is written on a point of it, and
//! what comes after that is done the same way by whoever finds such a point,
//! as often as it takes. Once a copy is made that is noted as well: a copy that
//! is not there then was removed by its owner, and is not made again.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use virtax::{
    Block, Class, Client, DiskId, HostTarget, Machine, MachineId, Phase, Point, PointId,
    PointState, Target,
};

use crate::cluster::{self, LABELS, OURS};
use crate::keep::{ON, TAKING, is_ours};
use crate::seal::{Carried, Has, Seal};
use crate::view::{CARRIED, Given, KEEP, LABEL, Lost, Reserved};

/// What the machine's copy is to be, written on the point before the machine is
/// removed: over as many labels as it takes, numbered from `holdline-plan-00`.
const PLAN: &str = "holdline-plan-";
/// The seal of the plan.
const SEAL: &str = "holdline-seal";
/// On the point with the plan, once the copy is made: the agents' word for it.
const COPY: &str = "holdline-copy";
/// On a disk made for a machine's copy: which machine.
const FOR: &str = "holdline-for";
/// So many letters virtax lets a label's value have.
const LETTERS: usize = 255;

const REMOVED_WITHIN: Duration = Duration::from_secs(60);
const RUNS_WITHIN: Duration = Duration::from_secs(30);
const AGAIN: Duration = Duration::from_millis(200);
/// How long an end that failed, and that no other agent could make, waits.
const ALONE: Duration = Duration::from_secs(5);
/// How long an address waits for a copy that only one agent can make: that one
/// may be gone as well.
const RESERVED: Duration = Duration::from_secs(600);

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

impl Planned {
    fn age(&self) -> Duration {
        self.taken
            .and_then(|taken| taken.elapsed().ok())
            .unwrap_or_default()
    }
}

/// What a machine's copy needs that no point holds by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Plan {
    name: String,
    labels: BTreeMap<String, String>,
    tags: Vec<String>,
    /// The public ports that led to it, with the net device and its port.
    ports: Vec<(String, String, u16)>,
    /// The host names that led to it, with its port.
    hosts: Vec<(String, u16)>,
    /// Whether this is all there is. Where a point has no room for that it says
    /// whose the address is, and no more.
    is_whole: bool,
}

impl Plan {
    /// As much as any point has room for.
    fn shortened(&self) -> Self {
        let address = self.labels.get_key_value(LABEL);
        Self {
            name: String::new(),
            labels: address
                .map(|(k, v)| (k.clone(), v.clone()))
                .into_iter()
                .collect(),
            tags: Vec::new(),
            ports: Vec::new(),
            hosts: Vec::new(),
            is_whole: false,
        }
    }
}

/// A takeover that is written down.
#[derive(Clone, Debug)]
pub struct Planned {
    /// The machine, and the worker it was kept on.
    pub of: MachineId,
    on: String,
    /// The point it is written on, and whether that is safe.
    point: PointId,
    ready: bool,
    /// When that point was taken: its copy was made later.
    taken: Option<SystemTime>,
    /// Whether the copy has been made.
    copied: bool,
    private: Option<Ipv4Addr>,
    plan: Plan,
}

impl Planned {
    fn read(seal: &Seal, point: &Point) -> Option<Self> {
        let on = point.labels.get(ON)?;
        let written = joined(&point.labels);
        if !seal.holds(&parts(point, on, &written), point.labels.get(SEAL)?) {
            return None;
        }
        let copied = point
            .labels
            .get(COPY)
            .is_some_and(|mac| seal.holds(&[COPY, point.id.as_ref()], mac));
        Some(Self {
            of: point.of.clone(),
            on: on.clone(),
            point: point.id.clone(),
            ready: point.state == PointState::Ready,
            taken: point.made,
            copied,
            private: cluster::private(&point.shape),
            plan: serde_json::from_str(&written).ok()?,
        })
    }
}

/// What a plan's seal is over: it is good on its own point alone.
fn parts<'p>(point: &'p Point, on: &'p str, written: &'p str) -> [&'p str; 4] {
    [point.id.as_ref(), point.of.as_ref(), on, written]
}

/// The labels that say `plan`, in pieces that virtax takes, or none when a
/// point that has `others` already has no room for so many and [`COPY`].
fn spread(plan: &str, others: usize) -> Option<Vec<(String, String)>> {
    let letters: Vec<char> = plan.chars().collect();
    let pieces: Vec<(String, String)> = letters
        .chunks(LETTERS)
        .enumerate()
        .map(|(at, piece)| (format!("{PLAN}{at:02}"), piece.iter().collect()))
        .collect();
    (others + pieces.len() < LABELS).then_some(pieces)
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
        .filter(|planned| planned.plan.is_whole || planned.age() < RESERVED)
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
                call_off(client, &planned.point).await?;
                tracing::info!(machine = %planned.of, "its server is back: it is not carried on");
            }
            _ if planned.ready && planned.plan.is_whole => {
                tasks.push(Task::Finish(Box::new(planned)))
            }
            _ => {}
        }
    }
    Ok(tasks)
}

pub async fn run(client: &Client, seal: &Seal, task: Task) -> anyhow::Result<()> {
    let (mut planned, is_written) = match task {
        Task::Begin { machine, from } => begin(client, seal, &machine, &from).await?,
        Task::Finish(planned) => (*planned, true),
    };
    loop {
        match finish(client, seal, &mut planned).await {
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
    let plan = Plan {
        name: machine.name.clone(),
        labels: machine
            .labels
            .iter()
            .filter(|(label, _)| !OURS.contains(&label.as_str()))
            .map(|(label, value)| (label.clone(), value.clone()))
            .collect(),
        tags: machine.tags.clone(),
        is_whole: true,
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
        taken: point.made,
        copied: false,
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
    let others = without_plan(&point.labels);
    let labels = |plan: &Plan| {
        let written = serde_json::to_string(plan)?;
        // With the seal and the word that it is taken.
        let pieces = spread(&written, others.len() + 2);
        let ours = [
            (TAKING.to_owned(), "yes".to_owned()),
            (SEAL.to_owned(), seal.of(&parts(point, on, &written))),
        ];
        anyhow::Ok(pieces.map(|pieces| pieces.into_iter().chain(ours).chain(others.clone())))
    };
    let (labels, is_written) = match labels(plan)? {
        Some(all) => (all, true),
        None => {
            tracing::warn!(machine = %point.of, "has more labels, ports and names than a point can note: if this agent ends before the copy runs, no other can finish it");
            let short = labels(&plan.shortened())?;
            (short.context("its point has no room for a note")?, false)
        }
    };
    client.point(&point.id).update().labels(labels).await?;
    Ok(is_written)
}

/// The labels of a point but for those of a plan.
fn without_plan(labels: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let is_plan = |label: &str| label.starts_with(PLAN) || [TAKING, SEAL, COPY].contains(&label);
    let others = labels.iter().filter(|(label, _)| !is_plan(label));
    others
        .map(|(label, value)| (label.clone(), value.clone()))
        .collect()
}

/// Takes the plan off a point, which stays: it may be the only one that covers
/// what the machine has said.
async fn call_off(client: &Client, point: &PointId) -> anyhow::Result<()> {
    let point = client.point(point);
    let labels = without_plan(&point.get().await?.labels);
    point.update().labels(labels).await?;
    Ok(())
}

/// Makes the copy, unless it is made, leads to it what led to the machine, and
/// forgets the takeover once the copy runs.
async fn finish(client: &Client, seal: &Seal, planned: &mut Planned) -> anyhow::Result<()> {
    let (of, plan) = (planned.of.clone(), planned.plan.clone());
    let address = plan
        .labels
        .get(LABEL)
        .context("the lost machine had no address")?;
    let was = of.to_string();
    let carried = Carried { was }.written(seal, address);
    let made = client.machines().list().label(CARRIED, &carried).await?;
    let copy = match first_since(made, |machine| machine.made, planned.taken) {
        Some(copy) => copy,
        None if planned.copied => {
            tracing::info!(machine = %of, "its copy is removed: it is not carried on again");
            return forget(client, &of).await;
        }
        None => {
            let point = newest_safe(client, &of, &planned.on).await?;
            make(client, seal, &point, &plan, &carried).await?
        }
    };
    if !std::mem::replace(&mut planned.copied, true) {
        note_copy(client, seal, &planned.point).await?;
    }
    for (port, net, to) in &plan.ports {
        let to = Target::new(&copy.id, net, *to);
        let port = client.port(port.as_str());
        let led = match port.get().await {
            Ok(now) if now.to.is_none() => port.point(Some(to)).await.map(drop),
            now => now.map(drop),
        };
        unless_missing(led, "public port")?;
    }
    for (host, to) in &plan.hosts {
        let to = HostTarget::new(&copy.id, *to);
        let host = client.host(host.as_str());
        let led = match host.get().await {
            Ok(now) if now.to.is_none() => host.point(to).await.map(drop),
            now => now.map(drop),
        };
        unless_missing(led, "host name")?;
    }
    // The copy starts from its point: only once it runs may that go. And its
    // address is its own, for as long as the plan keeps others from it.
    let runs_on = runs(client, &copy).await?;
    let now = SystemTime::now();
    let has = Has { since: now }.written(seal, copy.id.as_ref(), address);
    cluster::note(client, &copy.id, Some(has)).await?;
    forget(client, &of).await?;
    tracing::info!(machine = %of, as_ = %copy.id, on = %runs_on, "carried on");
    Ok(())
}

/// The copy among the machines with its label. A fork of it has its labels, and
/// was made after it; one that was given them by hand may have been made
/// before the point that the copy is of.
fn first_since<T>(
    all: Vec<T>,
    made: impl Fn(&T) -> Option<SystemTime>,
    since: Option<SystemTime>,
) -> Option<T> {
    all.into_iter()
        .filter(|one| made(one) >= since)
        .min_by_key(|one| made(one))
}

/// Notes on the point with the plan that the copy is made.
async fn note_copy(client: &Client, seal: &Seal, id: &PointId) -> anyhow::Result<()> {
    let point = client.point(id);
    let mut labels = point.get().await?.labels;
    labels.insert(COPY.to_owned(), seal.of(&[COPY, id.as_ref()]));
    point.update().labels(labels).await?;
    Ok(())
}

/// What led to the machine and was given back since leads nowhere any more, and
/// keeps nothing from being finished. What its owner has pointed elsewhere since
/// leads there.
fn unless_missing(led: Result<(), virtax::Error>, what: &str) -> anyhow::Result<()> {
    match led {
        Err(error) if error.class() == Some(Class::Missing) => {
            tracing::warn!("a {what} does not lead to the copy: {error}");
            Ok(())
        }
        led => Ok(led?),
    }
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
    for point in points.iter().filter(|point| is_ours(&point.labels)) {
        client
            .point(&point.id)
            .remove()
            .await
            .context("a point of the lost machine stays")?;
    }
    Ok(())
}

/// The newest point that is safe, if it was taken where the machine ran last.
async fn newest_safe(client: &Client, machine: &MachineId, from: &str) -> anyhow::Result<Point> {
    let points = client.points().list().of(machine).await?;
    let safe = points
        .into_iter()
        .filter(|point| point.state == PointState::Ready)
        .filter_map(|point| Some((point.made, point.labels.get(ON)?.clone(), point)))
        .collect();
    let newest = newest_of(safe, from)
        .context("no point of it is safe: it was not kept on that worker yet")?;
    // What was let go once it was safe no older one covers.
    anyhow::ensure!(
        newest.doubtful.is_none(),
        "virtax does not vouch for its newest point any more"
    );
    Ok(newest)
}

/// One of an earlier stay there is not it: after that the machine has spoken
/// elsewhere, and a newer point says so.
fn newest_of<T>(safe: Vec<(Option<SystemTime>, String, T)>, from: &str) -> Option<T> {
    safe.into_iter()
        .max_by_key(|(made, _, _)| *made)
        .filter(|(_, on, _)| on == from)
        .map(|(_, _, point)| point)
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

/// The label of the disks made for the copy of the machine `was`.
fn made_for(seal: &Seal, was: &MachineId) -> String {
    format!("{was}/{}", seal.of(&[FOR, was.as_ref()]))
}

/// Makes the copy, with every device and the very addresses it had, so that
/// nothing changes for what runs in it.
async fn make(
    client: &Client,
    seal: &Seal,
    point: &Point,
    plan: &Plan,
    carried: &str,
) -> anyhow::Result<Machine> {
    let was = made_for(seal, &point.of);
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

/// A copy of a disk as the point has it, labelled as made for the machine that
/// `was`.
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

    fn at(seconds: u64) -> Option<SystemTime> {
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
    }

    #[test]
    fn a_point_of_an_earlier_stay_on_the_lost_worker_is_not_carried_on_from() {
        let first = (at(1), "w-0".to_owned(), "first stay");
        let away = (at(2), "w-1".to_owned(), "away");
        let again = (at(3), "w-0".to_owned(), "second stay");
        assert_eq!(newest_of(vec![first.clone(), away.clone()], "w-0"), None);
        assert_eq!(
            newest_of(vec![first.clone(), away.clone()], "w-1"),
            Some("away")
        );
        assert_eq!(
            newest_of(vec![again, first, away], "w-0"),
            Some("second stay")
        );
    }

    #[test]
    fn the_copy_is_the_first_with_its_label_that_was_made_after_the_point() {
        let made = |all: &[u64]| all.iter().map(|made| at(*made)).collect::<Vec<_>>();
        let copy = |all: &[u64]| first_since(made(all), |made| *made, at(5));
        assert_eq!(
            copy(&[9, 6, 2]),
            Some(at(6)),
            "a fork, the copy, one made before"
        );
        assert_eq!(copy(&[2]), None);
    }

    #[test]
    fn a_plan_of_any_length_is_read_from_the_pieces_it_was_written_in() {
        for length in [1, LETTERS, LETTERS + 1, LETTERS * 59] {
            let plan: String = "a\u{e9}\u{4e16}\"".chars().cycle().take(length).collect();
            let pieces = spread(&plan, 4).expect("there is room");
            assert!(pieces.iter().all(|(label, piece)| {
                label.len() <= 63 && (1..=LETTERS).contains(&piece.chars().count())
            }));
            assert_eq!(joined(&pieces.into_iter().collect()), plan);
        }
        assert!(spread(&"a".repeat(LETTERS * 59 + 1), 4).is_none());
    }
}
