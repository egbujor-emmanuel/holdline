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
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use virtax::{Block, Client, HostTarget, Machine, MachineId, Phase, Point, PointState, Target};

use crate::keep::{ON, PLAN, TAKING};
use crate::view::{CARRIED, KEEP, LABEL};

const REMOVED_WITHIN: Duration = Duration::from_secs(60);
const RUNS_WITHIN: Duration = Duration::from_secs(30);
const AGAIN: Duration = Duration::from_millis(200);

/// What is to be done about a machine.
#[derive(Debug)]
pub enum Task {
    /// Its server is lost.
    Begin { machine: Box<Machine>, from: String },
    /// It is removed, and this point of it says what is left to do.
    Finish { point: Box<Point> },
}

impl Task {
    /// Names it, so that it is done once at a time.
    pub fn name(&self) -> String {
        match self {
            Self::Begin { machine, .. } => machine.id.to_string(),
            Self::Finish { point } => point.of.to_string(),
        }
    }
}

/// What a machine's copy needs that no point holds by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Plan {
    name: String,
    labels: BTreeMap<String, String>,
    /// The public ports that led to it, with the net device and its port.
    ports: Vec<(String, String, u16)>,
    /// The host names that led to it, with its port.
    hosts: Vec<(String, u16)>,
}

pub fn is_kept(machine: &Machine) -> bool {
    machine.labels.contains_key(LABEL) && machine.labels.get(KEEP).is_some_and(|keep| keep == "yes")
}

/// The machines to take over: kept, meant to run, and on a worker that is
/// lost.
pub fn wanted(machines: &[Machine], lost: &BTreeSet<String>) -> Vec<Task> {
    machines
        .iter()
        .filter(|machine| is_kept(machine) && machine.wanted == Phase::Running)
        .filter_map(|machine| {
            let on = machine.on.as_ref()?.to_string();
            lost.contains(&on).then(|| Task::Begin {
                machine: Box::new(machine.clone()),
                from: on,
            })
        })
        .collect()
}

/// What becomes of a takeover that an agent began and did not end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// The machine is removed: only the copy is left to make.
    Finish,
    /// The machine is still there, on a lost server: it is begun anew.
    Begin,
    /// The server is back with the machine on it. Left there, the plan would
    /// bring the machine back once its owner has removed it.
    CallOff,
}

/// `on` is the worker of the machine, if the cluster still has the machine.
fn fate(on: Option<Option<&str>>, dead: &BTreeSet<String>) -> Fate {
    match on {
        None => Fate::Finish,
        Some(Some(on)) if !dead.contains(on) => Fate::CallOff,
        Some(_) => Fate::Begin,
    }
}

/// The takeovers left to finish. Those that are not needed any more are
/// called off, but for the ones `under_way` here.
pub async fn left_undone(
    client: &Client,
    machines: &[Machine],
    dead: &BTreeSet<String>,
    under_way: &BTreeSet<String>,
) -> anyhow::Result<Vec<Task>> {
    let mut tasks = Vec::new();
    for point in client.points().list().label(TAKING, "yes").await? {
        let machine = machines.iter().find(|machine| machine.id == point.of);
        let on = machine.map(|machine| machine.on.as_ref().map(ToString::to_string));
        match fate(on.as_ref().map(Option::as_deref), dead) {
            Fate::Finish if point.state == PointState::Ready => tasks.push(Task::Finish {
                point: Box::new(point),
            }),
            Fate::CallOff if !under_way.contains(&point.of.to_string()) => {
                client.point(&point.id).remove().await?;
                tracing::info!(machine = %point.of, "its server is back: it is not carried on");
            }
            _ => {}
        }
    }
    Ok(tasks)
}

pub async fn run(client: &Client, task: Task) -> anyhow::Result<()> {
    let point = match task {
        Task::Begin { machine, from } => begin(client, &machine, &from).await?,
        Task::Finish { point } => *point,
    };
    finish(client, &point).await
}

/// Writes down what the machine's copy needs, and removes the machine.
/// Answers the point that has the plan.
async fn begin(client: &Client, machine: &Machine, from: &str) -> anyhow::Result<Point> {
    let point = newest_safe(client, &machine.id, from).await?;
    tracing::info!(machine = %machine.id, %from, "its server is lost: carrying it on");
    // What leads to the machine is read while it is there: its removal points
    // them nowhere.
    let ports = client.ports().list().machine(&machine.id).await?;
    let hosts = client.hosts().list().machine(&machine.id).await?;
    let plan = Plan {
        name: machine.name.clone(),
        labels: machine.labels.clone(),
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
    let mut labels = point.labels.clone();
    labels.insert(TAKING.to_owned(), "yes".to_owned());
    labels.insert(PLAN.to_owned(), serde_json::to_string(&plan)?);
    let point = client.point(&point.id).update().labels(labels).await?;
    client.machine(&machine.id).stop().force().await?;
    remove(client, machine).await?;
    Ok(point)
}

/// Makes the copy, unless it is made, leads to it what led to the machine, and
/// forgets the takeover once the copy runs.
async fn finish(client: &Client, planned: &Point) -> anyhow::Result<()> {
    let label = |label: &str| {
        planned
            .labels
            .get(label)
            .with_context(|| format!("the point {} has no label {label}", planned.id))
    };
    let plan: Plan = serde_json::from_str(label(PLAN)?).context("the plan is not one")?;
    let was = planned.of.to_string();
    let made = client.machines().list().label(CARRIED, &was).await?;
    let copy = match made.into_iter().next() {
        Some(copy) => copy,
        None => {
            let point = newest_safe(client, &planned.of, label(ON)?).await?;
            make(client, &point, &plan).await?
        }
    };
    for (port, net, to) in plan.ports {
        let to = Target::new(&copy.id, net, to);
        client.port(port.as_str()).point(Some(to)).await?;
    }
    for (host, to) in plan.hosts {
        let to = HostTarget::new(&copy.id, to);
        client.host(host.as_str()).point(to).await?;
    }
    // The copy starts from its point: only once it runs may that go.
    let on = runs(client, &copy).await?;
    forget(client, &planned.of).await?;
    tracing::info!(machine = %was, as_ = %copy.id, %on, "carried on");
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

/// Removes every point of a machine that is gone and has been carried on.
async fn forget(client: &Client, machine: &MachineId) -> anyhow::Result<()> {
    for point in client.points().list().of(machine).await? {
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
async fn make(client: &Client, point: &Point, plan: &Plan) -> anyhow::Result<Machine> {
    let boot = client.point(&point.id).boot_disk().await?;
    let mut create = client
        .machines()
        .create_from_point(&point.id, &boot.id)
        .label(CARRIED, point.of.to_string());
    if !plan.name.is_empty() {
        create = create.name(&plan.name);
    }
    for (label, value) in plan.labels.iter().filter(|(label, _)| *label != CARRIED) {
        create = create.label(label, value);
    }
    for net in point.shape.nets() {
        create = create.net(net.clone());
    }
    for block in point.shape.blocks().filter(|block| !block.is_boot()) {
        let frozen = point
            .disk(&block.name)
            .with_context(|| format!("the point has no disk {}", block.name))?;
        let copy = client.disk(frozen).copy().wait().await?;
        let mut with = Block::new(&block.name, &copy.id);
        if let Some(path) = &block.mount_at {
            with = with.mount_at(path);
        }
        create = create.block(with);
    }
    Ok(create.await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_takeover_cut_short_is_finished_begun_anew_or_called_off() {
        let dead = BTreeSet::from(["w-0".to_owned()]);
        assert_eq!(fate(None, &dead), Fate::Finish, "the machine is removed");
        assert_eq!(fate(Some(Some("w-0")), &dead), Fate::Begin);
        assert_eq!(fate(Some(Some("w-1")), &dead), Fate::CallOff);
        assert_eq!(fate(Some(None), &dead), Fate::Begin, "it is on no worker");
    }
}
