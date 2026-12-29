//! The cluster's own API: nothing here is guessed from a node.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::time::SystemTime;

use anyhow::Context;
use virtax::{Api, ApiKey, Client, Health, Machine, MachineId, Member, Net, NetworkId, Shape};

use crate::seal::{Carried, Has, Seal};
use crate::takeover;
use crate::view::{Asking, CARRIED, Given, HAS, LABEL, Node, Role};

/// So many labels virtax lets a machine have.
pub const LABELS: usize = 64;
/// Those the agents write on a machine themselves.
pub const OURS: [&str; 2] = [CARRIED, HAS];

pub async fn connect(api: &str, key: &str) -> anyhow::Result<Client> {
    let api: Api = api.parse().context("the API's address is not one")?;
    let key: ApiKey = key.parse().context("the API's key is not one")?;
    Ok(Client::connect(&api, key).await?)
}

/// The cluster's nodes, and which of its workers it has given up.
pub async fn nodes(client: &Client) -> anyhow::Result<(Vec<Node>, BTreeSet<String>)> {
    let mut dead = BTreeSet::new();
    let mut nodes = Vec::new();
    for member in client.nodes().await?.members {
        let name = member.name().to_string();
        let (role, at) = match member {
            Member::Worker(worker) => {
                if worker.health == Health::Dead {
                    dead.insert(name.clone());
                }
                (Role::Worker, worker.at)
            }
            Member::Ingress(ingress) => (Role::Ingress, ingress.at),
            _ => continue,
        };
        let at = at.parse().with_context(|| format!("{name} is at {at}"))?;
        nodes.push(Node { name, role, at });
    }
    Ok((nodes, dead))
}

/// The networks with a range of their own. An address there may be another
/// machine's elsewhere in the cluster.
pub async fn apart(client: &Client) -> anyhow::Result<BTreeSet<NetworkId>> {
    let networks = client.networks().list().await?;
    let apart = networks.into_iter().filter(|one| one.range.is_some());
    Ok(apart.map(|one| one.id).collect())
}

/// The machines that ask for an address of their own. On a network that lies
/// `apart` they have none that the nodes could know them by.
pub fn asking(machines: &[Machine], apart: &BTreeSet<NetworkId>, seal: &Seal) -> Vec<Asking> {
    machines
        .iter()
        .filter_map(|machine| {
            Some(Asking {
                id: machine.id.to_string(),
                made: machine.made,
                address: machine.labels.get(LABEL)?.clone(),
                private: net(&machine.shape)
                    .filter(|net| !apart.contains(&net.network))
                    .and_then(|_| private(&machine.shape)),
                keep: takeover::is_kept(machine),
                unfit: unfit(machine),
                on: machine.on.as_ref().map(ToString::to_string),
                carried: Carried::of(seal, machine),
                has: Has::of(seal, machine),
            })
        })
        .collect()
}

/// Why a machine could not be kept as it says it should.
fn unfit(machine: &Machine) -> Option<String> {
    let nets = machine.shape.nets().count();
    if nets > 1 {
        return Some(format!(
            "it has {nets} net devices, and what leaves by the others would not wait: a machine with one can be kept"
        ));
    }
    let labels = machine
        .labels
        .keys()
        .filter(|label| !OURS.contains(&label.as_str()))
        .count();
    (labels + OURS.len() > LABELS).then(|| {
        format!(
            "it has {labels} labels, and with the {} of Holdline's own a machine can have {LABELS}",
            OURS.len()
        )
    })
}

/// What is to be written on the machines about who has which address.
pub fn notes(
    machines: &[Machine],
    given: &BTreeMap<Ipv4Addr, Given>,
    seal: &Seal,
    now: SystemTime,
) -> Vec<(MachineId, Option<String>)> {
    let having: BTreeMap<&str, &Ipv4Addr> = given
        .iter()
        .map(|(address, given)| (given.machine.as_str(), address))
        .collect();
    machines
        .iter()
        .filter_map(|machine| {
            let id: &str = machine.id.as_ref();
            match (having.get(id), Has::of(seal, machine)) {
                (Some(address), None) => {
                    let since = Carried::of(seal, machine).map_or(now, |from| from.since);
                    let has = Has { since }.written(seal, id, &address.to_string());
                    Some((machine.id.clone(), Some(has)))
                }
                // Left there, it would be good again if it asks again.
                (None, _) if machine.labels.contains_key(HAS) => Some((machine.id.clone(), None)),
                _ => None,
            }
        })
        .collect()
}

/// Writes on a machine that it has its address, or takes that off it. virtax
/// takes a machine's labels only as a whole: they are read just before.
pub async fn note(client: &Client, machine: &MachineId, has: Option<String>) -> anyhow::Result<()> {
    let machine = client.machine(machine);
    let mut labels = machine.get().await?.labels;
    match has {
        Some(has) => labels.insert(HAS.to_owned(), has),
        None => labels.remove(HAS),
    };
    machine.update().labels(labels).await?;
    Ok(())
}

/// The machines on the worker `me` that have no address of their own, whether
/// they ask for one or not, by their private address.
pub fn plain(
    machines: &[Machine],
    given: &BTreeMap<Ipv4Addr, Given>,
    me: &str,
) -> BTreeMap<Ipv4Addr, String> {
    let has: BTreeSet<&str> = given.values().map(|given| given.machine.as_str()).collect();
    machines
        .iter()
        .filter(|machine| machine.on.as_ref().is_some_and(|on| on.to_string() == me))
        .map(|machine| (private(&machine.shape), machine.id.to_string()))
        .filter_map(|(private, id)| Some((private?, id)))
        .filter(|(_, id)| !has.contains(id.as_str()))
        .collect()
}

/// The first net device that has an address.
fn net(shape: &Shape) -> Option<&Net> {
    shape.nets().find(|net| net.address.is_some())
}

/// The address of the first net device that has one.
pub fn private(shape: &Shape) -> Option<Ipv4Addr> {
    net(shape)?.address.as_ref()?.parse().ok()
}
