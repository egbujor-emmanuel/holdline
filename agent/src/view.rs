//! What the cluster says: its nodes, and which machine asks for which address.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::seal::{Carried, Has};

/// The label that gives a machine an address of its own.
pub const LABEL: &str = "holdline";
/// The label that has such a machine outlive its server, when it says `yes`.
pub const KEEP: &str = "holdline-keep";
/// The label a machine has that was carried on, with the name of the machine it
/// was until then.
pub const CARRIED: &str = "holdline-carried";
/// The label a machine has that has its address, with since when.
pub const HAS: &str = "holdline-has";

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
    /// The machines on this worker that have none, by their private address.
    #[serde(default)]
    pub plain: BTreeMap<Ipv4Addr, String>,
}

/// The view, and when the cluster was asked for it, if it was since the start.
#[derive(Clone, Debug, Default)]
pub struct Told {
    pub view: View,
    pub asked: Option<Instant>,
}

impl View {
    pub fn word(&self, private: Ipv4Addr) -> Word<'_> {
        let given = self.given.values().find(|given| given.private == private);
        match (given, self.plain.get(&private)) {
            (Some(given), _) => Word::Given(given),
            (None, Some(machine)) => Word::Plain(machine),
            (None, None) => Word::Nobody,
        }
    }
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
    /// The worker it is being moved to.
    #[serde(default)]
    pub to: Option<String>,
    /// Whether it was carried on from a server that was lost, and so has
    /// connections open that this cluster's workers never saw opened.
    #[serde(default)]
    pub carried: bool,
    /// Since when it has had its address, once that is noted on it.
    #[serde(default)]
    pub since: Option<SystemTime>,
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

/// Whose a held tap is, once that is known.
pub type Whose = Option<String>;

/// What the cluster says of a tap's address: which machine has it.
#[derive(Clone, Copy, Debug)]
pub enum Word<'v> {
    /// One with an address of its own.
    Given(&'v Given),
    /// One on this worker that has none.
    Plain(&'v str),
    /// None that is of any matter here.
    Nobody,
    /// None now, but a kept machine had it a moment ago, and a copy of that one
    /// may be coming.
    Nobodys,
}

/// How this worker, `me`, stands to a tap whose output is held here already
/// when `held` says so.
///
/// A tap is one machine's for as long as it is there: it is let go or freed by
/// that machine's word alone, never because the machine is no longer there or
/// another has its address. And a private address may go to a new machine
/// within a moment, so a word is of the machine at the tap only when it is
/// `fresh`, asked for after the tap was there. An older one frees and names
/// nothing.
pub fn stand(word: Word<'_>, fresh: bool, held: Option<&Whose>, me: &str) -> Stand {
    let its_own = |machine: &str| {
        fresh
            && held
                .and_then(Option::as_ref)
                .is_none_or(|whose| whose == machine)
    };
    match word {
        Word::Given(given) if given.on.as_deref() == Some(me) && its_own(&given.machine) => {
            if given.keep { Stand::Keep } else { Stand::Free }
        }
        Word::Plain(machine) if its_own(machine) => Stand::Free,
        Word::Given(given) if given.keep => Stand::Hold,
        Word::Nobodys => Stand::Hold,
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
    /// Why it cannot be kept, if it cannot.
    pub unfit: Option<String>,
    pub on: Option<String>,
    pub to: Option<String>,
    /// The machine it was carried on from, by the agents' own word.
    pub carried: Option<Carried>,
    /// Since when it has had its address, by the agents' own word.
    pub has: Option<Has>,
}

/// The claim of a machine to an address, the best first: of two that say that
/// they have it, the one of which that was noted last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Claim {
    /// It has it, as was noted then. Where its owner has just written its labels
    /// anew this node remembers the note, or one that somebody has saved from an
    /// earlier time would win.
    Has(Reverse<SystemTime>),
    /// It had it a moment ago, as far as this node knows, and that is not noted yet.
    Had,
    /// It is the copy of one that had it.
    Carried,
    /// It asks for it.
    Asks,
}

impl Asking {
    fn claim(&self, before: &BTreeMap<Ipv4Addr, Given>) -> Claim {
        match self.since(before) {
            Some(since) => Claim::Has(Reverse(since)),
            None if self.had(before).is_some() => Claim::Had,
            None if self.carried.is_some() => Claim::Carried,
            None => Claim::Asks,
        }
    }

    /// Its address as it had it before, if it did.
    fn had<'g>(&self, before: &'g BTreeMap<Ipv4Addr, Given>) -> Option<&'g Given> {
        let given = before.get(&self.address.parse().ok()?)?;
        (given.machine == self.id).then_some(given)
    }

    /// The newest note that it has its address: the one on it, or the one that
    /// this node remembers.
    fn since(&self, before: &BTreeMap<Ipv4Addr, Given>) -> Option<SystemTime> {
        let remembered = self.had(before).and_then(|given| given.since);
        self.has.map(|has| has.since).max(remembered)
    }
}

/// What a machine asks for and does not get.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub id: String,
    pub why: String,
}

/// A machine that is removed and whose copy is not there yet.
#[derive(Clone, Debug)]
pub struct Lost {
    pub machine: String,
    /// None when another machine has it by now.
    pub private: Option<Ipv4Addr>,
}

/// The addresses of the lost machines that are being carried on.
pub type Reserved = BTreeMap<Ipv4Addr, Lost>;

/// Gives each address to one machine: when several ask, to the one that has it,
/// whichever was made first, so that none can ever take a running one's. That is
/// written on the machine, so every node, asked in any order, gives the same
/// answer; when none has it yet, to the one made first. Between a lost
/// machine and its copy the address is `reserved`: one that waits for it does
/// not get it then, and it stays the lost machine's, which is on no worker: what
/// comes for it goes on waiting. A fork of a copy has the copy's labels, and so its place,
/// but was made after it.
pub fn given(
    mut asking: Vec<Asking>,
    before: &BTreeMap<Ipv4Addr, Given>,
    reserved: &Reserved,
    pool: &[Block],
) -> (BTreeMap<Ipv4Addr, Given>, Vec<Refused>) {
    asking.sort_by_cached_key(|one| (one.claim(before), one.made, one.id.clone()));
    let mut given: BTreeMap<Ipv4Addr, Given> = BTreeMap::new();
    let mut refused = Vec::new();
    for machine in asking {
        let mut refuse = |why: String| {
            refused.push(Refused {
                id: machine.id.clone(),
                why: format!("has no address of its own: {why}"),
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
            refuse("it has no net device with an address of the cluster's".to_owned());
            continue;
        };
        if let Some(Given {
            machine: holder, ..
        }) = given.get(&address)
        {
            refuse(format!("{address} is {holder}'s"));
            continue;
        }
        if let Some(lost) = reserved.get(&address)
            && machine.id != lost.machine
            && machine
                .carried
                .as_ref()
                .is_none_or(|from| from.was != lost.machine)
        {
            refuse(format!(
                "{address} is {}'s, which is being carried on",
                lost.machine
            ));
            continue;
        }
        let since = machine.since(before);
        // Its address stays: it may have run under it for long.
        let keep = machine.keep && machine.unfit.is_none();
        if let (true, Some(why)) = (machine.keep, machine.unfit) {
            refused.push(Refused {
                id: machine.id.clone(),
                why: format!("does not outlive its server: {why}"),
            });
        }
        given.insert(
            address,
            Given {
                machine: machine.id,
                private,
                keep,
                on: machine.on,
                to: machine.to,
                carried: machine.carried.is_some(),
                since,
            },
        );
    }
    for (address, lost) in reserved {
        if let Some(private) = lost.private {
            given.entry(*address).or_insert_with(|| Given {
                machine: lost.machine.clone(),
                private,
                keep: true,
                on: None,
                to: None,
                carried: false,
                since: None,
            });
        }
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
            made: Some(time(made)),
            address: address.to_owned(),
            private: private.map(|address| address.parse().expect("an address")),
            keep: false,
            unfit: None,
            on: None,
            to: None,
            carried: None,
            has: None,
        }
    }

    fn time(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn kept(machine: &str, keep: bool, on: &str) -> Given {
        Given {
            machine: machine.to_owned(),
            private: Ipv4Addr::new(10, 96, 0, 2),
            keep,
            on: Some(on.to_owned()),
            to: None,
            carried: false,
            since: None,
        }
    }

    const FRESH: bool = true;
    const STALE: bool = false;

    #[test]
    fn a_kept_machine_is_let_speak_only_where_the_cluster_says_it_runs() {
        let (keep, not) = (kept("mch_a", true, "w-0"), kept("mch_a", false, "w-0"));
        assert_eq!(stand(Word::Given(&keep), FRESH, None, "w-0"), Stand::Keep);
        assert_eq!(stand(Word::Given(&keep), FRESH, None, "w-1"), Stand::Hold);
        assert_eq!(stand(Word::Given(&not), FRESH, None, "w-0"), Stand::Free);
    }

    #[test]
    fn a_server_that_comes_back_never_lets_its_old_copy_speak() {
        let whose = Some("mch_old".to_owned());
        for (keep, on) in [(true, "w-1"), (true, "w-0"), (false, "w-1"), (false, "w-0")] {
            let new = kept("mch_new", keep, on);
            for fresh in [FRESH, STALE] {
                let stands = stand(Word::Given(&new), fresh, Some(&whose), "w-0");
                assert_eq!(stands, Stand::Hold, "{new:?}, fresh: {fresh}");
            }
        }
        for word in [Word::Nobody, Word::Plain("mch_new")] {
            assert_eq!(stand(word, FRESH, Some(&whose), "w-0"), Stand::Hold);
        }
    }

    #[test]
    fn a_copy_whose_tap_is_there_before_the_clusters_word_of_it_is_kept_once_the_word_comes() {
        let (before, after) = (kept("mch_old", true, "w-0"), kept("mch_new", true, "w-1"));
        assert_eq!(stand(Word::Given(&before), STALE, None, "w-1"), Stand::Hold);
        assert_eq!(
            stand(Word::Given(&after), FRESH, Some(&None), "w-1"),
            Stand::Keep
        );
    }

    #[test]
    fn a_tap_at_a_lately_kept_address_is_held_until_the_cluster_names_its_machine() {
        for fresh in [FRESH, STALE] {
            assert_eq!(stand(Word::Nobodys, fresh, None, "w-0"), Stand::Hold);
        }
        assert_eq!(stand(Word::Nobody, STALE, None, "w-0"), Stand::Free);
        let word = Word::Plain("mch_new");
        assert_eq!(stand(word, FRESH, Some(&None), "w-0"), Stand::Free);
    }

    #[test]
    fn a_new_machine_at_the_address_of_one_just_removed_is_not_taken_for_it() {
        // The word is still of the machine before, and names this very worker.
        let old = kept("mch_old", true, "w-0");
        assert_eq!(stand(Word::Given(&old), STALE, None, "w-0"), Stand::Hold);
        // The next word is of the new one, whatever that asks for.
        let new = kept("mch_new", false, "w-0");
        assert_eq!(
            stand(Word::Given(&new), FRESH, Some(&None), "w-0"),
            Stand::Free
        );
        assert_eq!(
            stand(Word::Plain("mch_new"), FRESH, Some(&None), "w-0"),
            Stand::Free
        );
    }

    #[test]
    fn a_machine_whose_labels_are_taken_off_is_free_again() {
        let whose = Some("mch_a".to_owned());
        let not = kept("mch_a", false, "w-0");
        for word in [Word::Given(&not), Word::Plain("mch_a")] {
            assert_eq!(stand(word, FRESH, Some(&whose), "w-0"), Stand::Free);
            assert_eq!(stand(word, STALE, Some(&whose), "w-0"), Stand::Hold);
        }
    }

    fn pool() -> Vec<Block> {
        vec!["203.0.113.48/28".parse().expect("a block")]
    }

    #[test]
    fn a_machine_that_has_its_address_keeps_it_from_one_made_before() {
        let address = "203.0.113.50";
        let older = asks("mch_a", 1, address, Some("10.96.0.2"));
        let holder_now = asks("mch_b", 5, address, Some("10.96.0.3"));
        let has = |since| Some(Has { since: time(since) });
        let has_it = Asking {
            has: has(9),
            ..holder_now.clone()
        };
        let both = |one: &Asking| vec![older.clone(), one.clone()];
        assert_eq!(holder(both(&has_it), &Reserved::new()), ["mch_b"]);
        // Another had it before, and its owner has saved the note of that time.
        let had_it = Asking {
            has: has(3),
            ..older.clone()
        };
        assert_eq!(
            holder(vec![had_it, has_it.clone()], &Reserved::new()),
            ["mch_b"]
        );
        // Its owner has just written its labels anew: the agents remember it.
        let (before, _) = given(vec![has_it], &BTreeMap::new(), &Reserved::new(), &pool());
        let (after, refused) = given(both(&holder_now), &before, &Reserved::new(), &pool());
        assert_eq!(after, before);
        assert_eq!(refused[0].id, "mch_a");
        // A copy as well, whose own label is not there yet.
        let copy = Asking {
            carried: Some(Carried {
                was: "mch_lost".to_owned(),
            }),
            ..holder_now
        };
        assert_eq!(holder(both(&copy), &Reserved::new()), ["mch_b"]);
    }

    #[test]
    fn a_saved_note_wins_nothing_while_the_owner_of_the_one_that_has_it_writes_its_labels_anew() {
        let address = Ipv4Addr::new(203, 0, 113, 48);
        let pool = ["203.0.113.48/28".parse().expect("a block")];
        let noted = |since| Some(Has { since: time(since) });
        let mut holder = asks("mch_holds", 9, "203.0.113.48", Some("10.96.0.2"));
        holder.has = noted(20);
        let (before, _) = given(
            vec![holder.clone()],
            &BTreeMap::new(),
            &Reserved::new(),
            &pool,
        );
        assert_eq!(before[&address].since, Some(time(20)));

        holder.has = None;
        let mut saved = asks("mch_had_it_once", 1, "203.0.113.48", Some("10.96.0.3"));
        saved.has = noted(10);
        for all in [
            [holder.clone(), saved.clone()],
            [saved.clone(), holder.clone()],
        ] {
            let (now, _) = given(all.to_vec(), &before, &Reserved::new(), &pool);
            assert_eq!(now[&address].machine, "mch_holds");
            assert_eq!(
                now[&address].since,
                Some(time(20)),
                "it is still remembered"
            );
        }
    }

    #[test]
    fn the_machine_made_first_gets_the_address_in_whatever_order_they_are_listed() {
        let old = asks("mch_b", 1, "203.0.113.50", Some("10.96.0.2"));
        let new = asks("mch_a", 2, "203.0.113.50", Some("10.96.0.3"));
        for asking in [vec![old.clone(), new.clone()], vec![new, old]] {
            let (given, refused) = given(asking, &BTreeMap::new(), &Reserved::new(), &pool());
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
            &BTreeMap::new(),
            &Reserved::new(),
            &pool(),
        );
        assert!(given.is_empty());
        assert_eq!(refused.len(), 3);
    }

    fn holder(asking: Vec<Asking>, reserved: &Reserved) -> Vec<String> {
        let (given, _) = given(asking, &BTreeMap::new(), reserved, &pool());
        given.into_values().map(|given| given.machine).collect()
    }

    #[test]
    fn a_copy_has_the_place_of_the_machine_it_was_before_one_that_waits_and_before_a_fork() {
        let address = "203.0.113.50";
        let carried = Some(Carried {
            was: "mch_lost".to_owned(),
        });
        let waits = asks("mch_a", 2, address, Some("10.96.0.3"));
        let copy = Asking {
            carried: carried.clone(),
            ..asks("mch_c", 5, address, Some("10.96.0.2"))
        };
        let fork = Asking {
            carried,
            ..asks("mch_b", 6, address, Some("10.96.0.4"))
        };
        assert_eq!(holder(vec![waits, fork, copy], &Reserved::new()), ["mch_c"]);
    }

    #[test]
    fn while_a_machine_is_carried_on_its_address_is_its_copys_alone() {
        let address = "203.0.113.50";
        let reserved = |private: Option<&str>| {
            let lost = Lost {
                machine: "mch_lost".to_owned(),
                private: private.map(|address| address.parse().expect("an address")),
            };
            Reserved::from([(address.parse().expect("an address"), lost)])
        };
        let waits = asks("mch_a", 2, address, Some("10.96.0.3"));
        assert!(holder(vec![waits.clone()], &reserved(None)).is_empty());
        // Until the copy is there, what comes for it has somebody to wait for.
        let reserved = reserved(Some("10.96.0.2"));
        let (between, _) = given(vec![waits.clone()], &BTreeMap::new(), &reserved, &pool());
        let between: Vec<&Given> = between.values().collect();
        assert_eq!(between.len(), 1);
        assert_eq!(between[0].machine, "mch_lost");
        assert_eq!((between[0].keep, &between[0].on), (true, &None));
        let copy = Asking {
            carried: Some(Carried {
                was: "mch_lost".to_owned(),
            }),
            ..asks("mch_c", 5, address, Some("10.96.0.2"))
        };
        assert_eq!(holder(vec![waits, copy], &reserved), ["mch_c"]);
    }

    #[test]
    fn a_machine_that_cannot_be_kept_has_its_address_all_the_same_and_is_told_if_it_asks_to_be() {
        let unfit = Asking {
            unfit: Some("it has two net devices".to_owned()),
            ..asks("mch_a", 1, "203.0.113.50", Some("10.96.0.2"))
        };
        let kept = Asking {
            keep: true,
            ..unfit.clone()
        };
        for (one, told) in [(unfit, 0), (kept, 1)] {
            let (given, refused) = given(vec![one], &BTreeMap::new(), &Reserved::new(), &pool());
            assert_eq!(refused.len(), told);
            let given: Vec<&Given> = given.values().collect();
            assert_eq!((given[0].machine.as_str(), given[0].keep), ("mch_a", false));
        }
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
