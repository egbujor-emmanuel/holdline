//! What the cluster says: its nodes, and which machine asks for which address.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

/// The label that gives a machine an address of its own.
pub const LABEL: &str = "holdline";
/// The label that has such a machine outlive its server, when it says `yes`.
pub const KEEP: &str = "holdline-keep";
/// The label a machine has that was carried on, with the name of the machine it
/// was until then.
pub const CARRIED: &str = "holdline-carried";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Worker,
    Ingress,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub role: Role,
    pub at: Ipv4Addr,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub nodes: Vec<Node>,
    /// Each address given out, and the machine it is for.
    pub given: BTreeMap<Ipv4Addr, Given>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Given {
    pub machine: String,
    pub private: Ipv4Addr,
    /// Whether it is to outlive its server.
    pub keep: bool,
    /// The worker it runs on, as the cluster has it.
    #[serde(default)]
    pub on: Option<String>,
    /// Whether it was carried on from a server that was lost, and so has
    /// connections open that this cluster's workers never saw opened.
    #[serde(default)]
    pub carried: bool,
}

/// What a worker does with what comes out of a kept machine's tap on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    /// Holds it, and lets it go as points become safe.
    Keep,
    /// Holds it and lets nothing go. The machine is on its way here, or this
    /// worker was given up and a copy speaks for the machine elsewhere.
    Hold,
    /// Holds nothing: the machine is not a kept one.
    Free,
}

/// Whose a held tap is, once that is known. A tap may be there before the
/// cluster's word of the machine that comes with it, and until then the word
/// is of the machine before.
pub type Whose = Option<String>;

/// How this worker, `me`, stands to a tap: `given` is the machine that has
/// the tap's address now, and `held` whose output is held here already. A tap
/// is one machine's for as long as it is there: it is let go or freed by that
/// machine's word alone, never because the machine is no longer there or
/// another has its address.
pub fn stand(given: Option<&Given>, held: Option<&Whose>, me: &str) -> Stand {
    let its_own = |given: &Given| {
        given.on.as_deref() == Some(me)
            && held
                .and_then(Option::as_ref)
                .is_none_or(|whose| *whose == given.machine)
    };
    match given {
        Some(given) if given.keep && its_own(given) => Stand::Keep,
        Some(given) if !given.keep && its_own(given) => Stand::Free,
        Some(given) if given.keep => Stand::Hold,
        _ if held.is_some() => Stand::Hold,
        _ => Stand::Free,
    }
}

/// A machine that asks for an address.
#[derive(Clone, Debug)]
pub struct Asking {
    pub id: String,
    pub made: Option<SystemTime>,
    pub address: String,
    pub private: Option<Ipv4Addr>,
    pub keep: bool,
    pub on: Option<String>,
    pub carried: bool,
}

/// Why a machine that asks for an address has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub id: String,
    pub why: String,
}

/// Gives each address to one machine: the one made first when several ask,
/// so that a later machine can never take a running one's address, and every
/// node, asked in any order, gives the same answer.
pub fn given(mut asking: Vec<Asking>, pool: &[Block]) -> (BTreeMap<Ipv4Addr, Given>, Vec<Refused>) {
    asking.sort_by(|a, b| (a.made, &a.id).cmp(&(b.made, &b.id)));
    let mut given: BTreeMap<Ipv4Addr, Given> = BTreeMap::new();
    let mut refused = Vec::new();
    for machine in asking {
        let mut refuse = |why: String| {
            refused.push(Refused {
                id: machine.id.clone(),
                why,
            });
        };
        let Ok(address) = machine.address.parse::<Ipv4Addr>() else {
            refuse(format!("{:?} is not an IPv4 address", machine.address));
            continue;
        };
        if !pool.iter().any(|block| block.contains(address)) {
            refuse(format!("{address} is not one of the addresses to give out"));
            continue;
        }
        let Some(private) = machine.private else {
            refuse("it has no net device with an address".to_owned());
            continue;
        };
        if let Some(Given {
            machine: holder, ..
        }) = given.get(&address)
        {
            refuse(format!("{address} is {holder}'s, which was made before it"));
            continue;
        }
        given.insert(
            address,
            Given {
                machine: machine.id,
                private,
                keep: machine.keep,
                on: machine.on,
                carried: machine.carried,
            },
        );
    }
    (given, refused)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    first: u32,
    length: u8,
}

impl Block {
    pub const fn mask(self) -> u32 {
        match self.length {
            0 => 0,
            length => u32::MAX << (32 - length),
        }
    }

    pub fn contains(self, address: Ipv4Addr) -> bool {
        u32::from(address) & self.mask() == self.first
    }
}

impl std::str::FromStr for Block {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> anyhow::Result<Self> {
        let (address, length) = text.split_once('/').unwrap_or((text, "32"));
        let (address, length): (Ipv4Addr, u8) = (address.parse()?, length.parse()?);
        anyhow::ensure!(length <= 32, "{text}: a block's length is at most 32");
        let block = Self { first: 0, length };
        Ok(Self {
            first: u32::from(address) & block.mask(),
            length,
        })
    }
}

impl std::fmt::Display for Block {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", Ipv4Addr::from(self.first), self.length)
    }
}

impl<'de> Deserialize<'de> for Block {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn asks(id: &str, made: u64, address: &str, private: Option<&str>) -> Asking {
        Asking {
            id: id.to_owned(),
            made: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(made)),
            address: address.to_owned(),
            private: private.map(|address| address.parse().expect("an address")),
            keep: false,
            on: None,
            carried: false,
        }
    }

    fn kept(machine: &str, keep: bool, on: &str) -> Given {
        Given {
            machine: machine.to_owned(),
            private: Ipv4Addr::new(10, 96, 0, 2),
            keep,
            on: Some(on.to_owned()),
            carried: false,
        }
    }

    #[test]
    fn a_kept_machine_is_let_speak_only_where_the_cluster_says_it_runs() {
        assert_eq!(
            stand(Some(&kept("mch_a", true, "w-0")), None, "w-0"),
            Stand::Keep
        );
        assert_eq!(
            stand(Some(&kept("mch_a", true, "w-0")), None, "w-1"),
            Stand::Hold
        );
        assert_eq!(
            stand(Some(&kept("mch_a", false, "w-0")), None, "w-0"),
            Stand::Free
        );
    }

    #[test]
    fn a_server_that_comes_back_never_lets_its_old_copy_speak() {
        let whose = Some("mch_old".to_owned());
        let held = Some(&whose);
        assert_eq!(
            stand(Some(&kept("mch_new", true, "w-1")), held, "w-0"),
            Stand::Hold
        );
        assert_eq!(
            stand(Some(&kept("mch_new", true, "w-0")), held, "w-0"),
            Stand::Hold
        );
        assert_eq!(
            stand(Some(&kept("mch_new", false, "w-1")), held, "w-0"),
            Stand::Hold
        );
        assert_eq!(
            stand(Some(&kept("mch_new", false, "w-0")), held, "w-0"),
            Stand::Hold
        );
        assert_eq!(stand(None, held, "w-0"), Stand::Hold);
    }

    #[test]
    fn a_copy_whose_tap_is_there_before_the_clusters_word_of_it_is_kept_once_the_word_comes() {
        let before = kept("mch_old", true, "w-0");
        assert_eq!(stand(Some(&before), None, "w-1"), Stand::Hold);
        assert_eq!(stand(Some(&before), Some(&None), "w-1"), Stand::Hold);
        assert_eq!(
            stand(Some(&kept("mch_new", true, "w-1")), Some(&None), "w-1"),
            Stand::Keep
        );
    }

    #[test]
    fn a_machine_whose_label_is_taken_off_is_free_again() {
        let given = kept("mch_a", false, "w-0");
        assert_eq!(
            stand(Some(&given), Some(&Some("mch_a".to_owned())), "w-0"),
            Stand::Free
        );
    }

    fn pool() -> Vec<Block> {
        vec!["203.0.113.48/28".parse().expect("a block")]
    }

    #[test]
    fn the_machine_made_first_keeps_the_address_in_whatever_order_they_are_listed() {
        let old = asks("mch_b", 1, "203.0.113.50", Some("10.96.0.2"));
        let new = asks("mch_a", 2, "203.0.113.50", Some("10.96.0.3"));
        for asking in [vec![old.clone(), new.clone()], vec![new, old]] {
            let (given, refused) = given(asking, &pool());
            assert_eq!(
                given
                    .values()
                    .map(|given| given.machine.as_str())
                    .collect::<Vec<_>>(),
                ["mch_b"]
            );
            assert_eq!(refused.len(), 1);
            assert_eq!(refused[0].id, "mch_a");
        }
    }

    #[test]
    fn an_address_outside_the_pool_a_word_and_a_machine_without_a_net_are_refused() {
        let (given, refused) = given(
            vec![
                asks("mch_a", 1, "198.51.100.1", Some("10.96.0.2")),
                asks("mch_b", 2, "yes", Some("10.96.0.3")),
                asks("mch_c", 3, "203.0.113.51", None),
            ],
            &pool(),
        );
        assert!(given.is_empty());
        assert_eq!(refused.len(), 3);
    }

    #[test]
    fn a_block_holds_its_own_addresses_and_no_other() {
        let block: Block = "203.0.113.50/28".parse().expect("a block");
        assert_eq!(block.to_string(), "203.0.113.48/28");
        assert!(block.contains(Ipv4Addr::new(203, 0, 113, 63)));
        assert!(!block.contains(Ipv4Addr::new(203, 0, 113, 64)));
        assert!(
            "0.0.0.0/0"
                .parse::<Block>()
                .expect("a block")
                .contains(Ipv4Addr::new(8, 8, 8, 8))
        );
        assert!("203.0.113.0/33".parse::<Block>().is_err());
    }
}
