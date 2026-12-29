//! The cluster's own API: nothing here is guessed from a node.

use std::collections::BTreeSet;

use anyhow::Context;
use virtax::{Api, ApiKey, Client, Health, Machine, Member};

use crate::takeover;
use crate::view::{Asking, CARRIED, LABEL, Node, Role};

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
pub fn asking(machines: &[Machine]) -> Vec<Asking> {
    machines
        .iter()
        .filter_map(|machine| {
            Some(Asking {
                id: machine.id.to_string(),
                made: machine.made,
                address: machine.labels.get(LABEL)?.clone(),
                private: machine
                    .shape
                    .nets()
                    .find_map(|net| net.address.as_ref()?.parse().ok()),
                keep: takeover::is_kept(machine),
                on: machine.on.as_ref().map(ToString::to_string),
                carried: machine.labels.contains_key(CARRIED),
            })
        })
        .collect()
}
