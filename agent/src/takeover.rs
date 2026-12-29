//! Carries a kept machine on from its last safe point when its server is lost.
//!
//! It needs no step on the lost server, which may be cut off and still run. The
//! machine is removed from the cluster first, and with that every point of it
//! that is not safe yet fails: from then on nothing it sends is let go there.
//! Only then is the newest safe point chosen, so none that has let anything go
//! can come after it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::Context;
use virtax::{Block, Client, HostTarget, Machine, MachineId, Phase, Point, PointState, Target};

use crate::keep::{CALLED, OF, ON, TAKING};
use crate::view::{KEEP, LABEL};

const REMOVED_WITHIN: Duration = Duration::from_secs(60);
const RUNS_WITHIN: Duration = Duration::from_secs(30);
const AGAIN: Duration = Duration::from_millis(200);

/// What is to be done about a machine, or about a takeover left half done.
#[derive(Debug)]
pub enum Task {
    TakeOver { machine: Box<Machine>, from: String },
    /// The machine is removed already, and its copy was never made.
    Finish { point: Box<Point> },
    /// The copy was made, and the point it began from still says otherwise.
    Forget { point: Box<Point> },
}

impl Task {
    /// Names it, so that it is done once at a time.
    pub fn name(&self) -> String {
        match self {
            Self::TakeOver { machine, .. } => machine.id.to_string(),
            Self::Finish { point } | Self::Forget { point } => point.of.to_string(),
        }
    }
}

pub fn is_kept(machine: &Machine) -> bool {
    machine.labels.contains_key(LABEL)
        && machine.labels.get(KEEP).is_some_and(|keep| keep == "yes")
}

/// The machines to take over: kept, meant to run, and on a worker the cluster
/// itself has given up.
pub fn wanted(machines: &[Machine], dead: &BTreeSet<String>) -> Vec<Task> {
    machines
        .iter()
        .filter(|machine| is_kept(machine) && machine.wanted == Phase::Running)
        .filter_map(|machine| {
            let on = machine.on.as_ref()?.to_string();
            dead.contains(&on).then(|| Task::TakeOver {
                machine: Box::new(machine.clone()),
                from: on,
            })
        })
        .collect()
}

/// The takeovers whose agent was lost on the way. A point says that one had
/// begun: when no machine has its address the copy was never made, and when
/// one has, the point is to be forgotten before that machine is ever removed,
/// or the removed machine would come back.
pub async fn left_undone(client: &Client, machines: &[Machine]) -> anyhow::Result<Vec<Task>> {
    let phases: BTreeMap<&str, Phase> = machines
        .iter()
        .flat_map(|machine| machine.shape.nets().map(|net| (net, machine.phase)))
        .filter_map(|(net, phase)| Some((net.address.as_deref()?, phase)))
        .collect();
    let points = client.points().list().label(TAKING, "yes").await?;
    Ok(points
        .into_iter()
        .filter(|point| point.state == PointState::Ready)
        .filter(|point| !machines.iter().any(|machine| machine.id == point.of))
        .filter_map(|point| {
            let copy = phases.get(point.labels.get(OF)?.as_str()).copied();
            let point = Box::new(point);
            match copy {
                None => Some(Task::Finish { point }),
                Some(Phase::Running) => Some(Task::Forget { point }),
                Some(_) => None,
            }
        })
        .collect())
}

pub async fn run(client: &Client, task: Task) -> anyhow::Result<()> {
    match task {
        Task::TakeOver { machine, from } => take_over(client, &machine, &from).await,
        Task::Finish { point } => {
            let name = point.labels.get(CALLED).cloned().unwrap_or_default();
            let from = point.labels.get(ON).cloned().unwrap_or_default();
            let point = newest_safe(client, &point.of, &from).await?;
            let made = make(client, &point, &point.labels, &name).await?;
            runs(client, &made).await?;
            forget(client, &point.of).await?;
            tracing::info!(machine = %made.id, "a takeover left half done is finished");
            Ok(())
        }
        Task::Forget { point } => forget(client, &point.of).await,
    }
}

async fn take_over(client: &Client, machine: &Machine, from: &str) -> anyhow::Result<()> {
    let point = newest_safe(client, &machine.id, from).await?;
    tracing::info!(machine = %machine.id, %from, point = %point.id, "its server is lost: carrying it on");
    client
        .point(&point.id)
        .update()
        .labels(
            point
                .labels
                .clone()
                .into_iter()
                .chain([
                    (TAKING.to_owned(), "yes".to_owned()),
                    (CALLED.to_owned(), machine.name.clone()),
                ]),
        )
        .await?;
    // What leads to the machine is read while it is there: its removal
    // points them nowhere.
    let ports = client.ports().list().machine(&machine.id).await?;
    let hosts = client.hosts().list().machine(&machine.id).await?;
    client.machine(&machine.id).stop().force().await?;
    remove(client, machine).await?;
    let point = newest_safe(client, &machine.id, from).await?;
    let made = make(client, &point, &machine.labels, &machine.name).await?;
    for port in ports {
        if let Some(to) = port.to {
            let to = Target::new(&made.id, to.net, to.port);
            client.port(&port.id).point(Some(to)).await?;
        }
    }
    for host in hosts {
        if let Some(to) = host.to {
            let to = HostTarget::new(&made.id, to.port);
            client.host(&host.id).point(to).await?;
        }
    }
    // The copy starts from the point: only once it runs may that go.
    let on = runs(client, &made).await?;
    forget(client, &machine.id).await?;
    tracing::info!(machine = %machine.id, as_ = %made.id, %on, "carried on");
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
        client.point(&point.id).remove().await.context("a point of the lost machine stays")?;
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
    labels: &BTreeMap<String, String>,
    name: &str,
) -> anyhow::Result<Machine> {
    let boot = client.point(&point.id).boot_disk().await?;
    let mut create = client
        .machines()
        .create_from_point(&point.id, &boot.id);
    if !name.is_empty() {
        create = create.name(name);
    }
    for (label, value) in labels.iter().filter(|(label, _)| ![OF, ON, TAKING, CALLED].contains(&label.as_str())) {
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
