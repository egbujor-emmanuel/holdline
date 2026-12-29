//! What the agent says of itself, for `holdline status`: a file it writes
//! again and again, which says as much when the agent has stopped.

use std::fmt::Write as _;
use std::net::Ipv4Addr;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use serde::{Deserialize, Serialize};

pub const FILE: &str = "/run/holdline/state.json";
/// One written longer ago than this was written by an agent that has stopped.
const OLD: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub at: SystemTime,
    pub node: String,
    /// The other nodes, and whether each is heard.
    pub others: Vec<(String, bool)>,
    pub addresses: Vec<Address>,
    /// The machines that ask for what they do not get, and why.
    pub refused: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub address: Ipv4Addr,
    pub machine: String,
    pub on: Option<String>,
    pub carrier: Option<String>,
    pub keep: bool,
    /// How old its newest safe point is, where it is kept by this node.
    pub safe_ms: Option<u64>,
}

/// The state and what became of the packets, for programs to read.
#[derive(Debug, Serialize)]
pub struct Said {
    #[serde(flatten)]
    pub state: State,
    pub packets: serde_json::Map<String, serde_json::Value>,
}

pub fn read() -> anyhow::Result<State> {
    let bytes = std::fs::read(FILE).context("no agent has run on this node since it started")?;
    Ok(serde_json::from_slice(&bytes)?)
}

impl State {
    pub fn told(&self, now: SystemTime) -> String {
        let mut text = String::new();
        let age = now.duration_since(self.at).unwrap_or_default();
        if age > OLD {
            let _ = writeln!(
                text,
                "The agent on {} has not run for {} s. This is how things were:\n",
                self.node,
                age.as_secs()
            );
        }
        let rows: Vec<[String; 5]> = self.addresses.iter().map(Address::row).collect();
        if rows.is_empty() {
            text.push_str("No machine asks for an address of its own.\n");
        } else {
            let head = [
                "ADDRESS",
                "MACHINE",
                "ON",
                "CARRIED BY",
                "OUTLIVES ITS SERVER",
            ];
            table(&mut text, &head.map(str::to_owned), &rows);
        }
        for (machine, why) in &self.refused {
            let _ = writeln!(text, "{machine} {why}");
        }
        for (node, _) in self.others.iter().filter(|(_, there)| !there) {
            let _ = writeln!(text, "{node} is not heard");
        }
        text
    }
}

impl Address {
    fn row(&self) -> [String; 5] {
        let or =
            |name: &Option<String>, none: &str| name.clone().unwrap_or_else(|| none.to_owned());
        let kept = match (self.keep, self.safe_ms) {
            (false, _) => "no".to_owned(),
            (true, None) => "asked for; its worker says more".to_owned(),
            (true, Some(ms)) => format!("yes, safe {}.{} s ago", ms / 1000, ms % 1000 / 100),
        };
        [
            self.address.to_string(),
            self.machine.clone(),
            or(&self.on, "no worker"),
            or(&self.carrier, "no node"),
            kept,
        ]
    }
}

fn table(text: &mut String, head: &[String; 5], rows: &[[String; 5]]) {
    let all = || std::iter::once(head).chain(rows);
    let widths: [usize; 5] =
        std::array::from_fn(|column| all().map(|row| row[column].len()).max().unwrap_or(0));
    for row in all() {
        let line: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:width$}"))
            .collect();
        let _ = writeln!(text, "{}", line.join("  ").trim_end());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            at: SystemTime::UNIX_EPOCH,
            node: "worker-0".to_owned(),
            others: vec![
                ("ingress-0".to_owned(), true),
                ("ingress-1".to_owned(), false),
            ],
            addresses: vec![Address {
                address: Ipv4Addr::new(203, 0, 113, 50),
                machine: "mch_a".to_owned(),
                on: Some("worker-0".to_owned()),
                carrier: Some("ingress-0".to_owned()),
                keep: true,
                safe_ms: Some(260),
            }],
            refused: vec![(
                "mch_b".to_owned(),
                "has no address of its own: it is mch_a's".to_owned(),
            )],
        }
    }

    #[test]
    fn it_says_who_has_what_who_was_refused_and_who_is_not_heard() {
        let text = state().told(SystemTime::UNIX_EPOCH);
        assert!(
            text.contains("203.0.113.50  mch_a    worker-0  ingress-0   yes, safe 0.2 s ago"),
            "{text}"
        );
        assert!(text.contains("mch_b has no address of its own: it is mch_a's"));
        assert!(
            text.contains("ingress-1 is not heard") && !text.contains("ingress-0 is not heard")
        );
        assert!(!text.contains("has not run"));
    }

    #[test]
    fn what_a_stopped_agent_wrote_is_not_passed_off_as_now() {
        let text = state().told(SystemTime::UNIX_EPOCH + Duration::from_secs(60));
        assert!(text.starts_with("The agent on worker-0 has not run for 60 s."));
    }
}
