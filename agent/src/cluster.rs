//! The cluster's own API: nothing here is guessed from a node.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

use anyhow::Context;
use virtax::{Api, ApiKey, Client, Health, Machine, Member, Shape};

use crate::seal::{Carried, Seal};
use crate::takeover;
use crate::view::{Asking, CARRIED, Given, LABEL, Node, Role};

/// So many labels virtax lets a machine have.
pub const LABELS: usize = 64;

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

/// The machines that ask for an address of their own.
pub fn asking(machines: &[Machine], seal: &Seal) -> Vec<Asking> {
    machines
        .iter()
        .filter_map(|machine| {
            Some(Asking {
                id: machine.id.to_string(),
                made: machine.made,
                address: machine.labels.get(LABEL)?.clone(),
                private: private(&machine.shape),
                keep: takeover::is_kept(machine),
                unfit: unfit(machine),
                on: machine.on.as_ref().map(ToString::to_string),
                carried: Carried::of(seal, machine),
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
    let labels = machine.labels.keys().filter(|label| *label != CARRIED);
    (labels.count() >= LABELS)
        .then(|| format!("it has {LABELS} labels, and one more is needed once it is carried on"))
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

/// The address of the first net device that has one.
pub fn private(shape: &Shape) -> Option<Ipv4Addr> {
    shape
        .nets()
        .find_map(|net| net.address.as_ref()?.parse().ok())
}
