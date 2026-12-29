//! What Holdline writes into the cluster's labels it seals: anyone who may
//! label a machine or a point can write a label by the same name, and would
//! otherwise have a machine made of their choosing, or pass one off as carried
//! on. The seal's key comes from the one the agents share.

use std::time::{Duration, SystemTime};

use virtax::Machine;

use crate::view::{CARRIED, HAS, LABEL};

const PURPOSE: &str = "holdline 2026-12-29 labels of machines and points";
/// So much of the sum is written: 128 bits, in hex.
const WRITTEN: usize = 32;

#[derive(Clone, Debug)]
pub struct Seal([u8; 32]);

impl Seal {
    pub fn from(shared: &[u8; 32]) -> Self {
        Self(blake3::derive_key(PURPOSE, shared))
    }

    /// The seal of `parts`, each told from the next by its length.
    pub fn of(&self, parts: &[&str]) -> String {
        let mut hasher = blake3::Hasher::new_keyed(&self.0);
        for part in parts {
            hasher.update(&(part.len() as u64).to_be_bytes());
            hasher.update(part.as_bytes());
        }
        hasher.finalize().to_hex()[..WRITTEN].to_owned()
    }

    pub fn holds(&self, parts: &[&str], seal: &str) -> bool {
        let right = self.of(parts);
        // The comparison takes as long whichever letter differs.
        right.len() == seal.len()
            && right
                .bytes()
                .zip(seal.bytes())
                .fold(0, |all, (a, b)| all | (a ^ b))
                == 0
    }
}

/// The label of a copy: the machine it was until then, and since when the first
/// of them has had its address. It is written before the copy is there, and so
/// cannot name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    pub was: String,
    pub since: SystemTime,
}

impl Carried {
    pub fn written(&self, seal: &Seal, address: &str) -> String {
        let since = nanos(self.since);
        let mac = seal.of(&[CARRIED, address, &self.was, &since]);
        format!("{}/{since}/{mac}", self.was)
    }

    /// Reads a label, when the agents have written it for that address.
    pub fn read(seal: &Seal, address: &str, label: &str) -> Option<Self> {
        let mut parts = label.split('/');
        let (was, since, mac) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || !seal.holds(&[CARRIED, address, was, since], mac) {
            return None;
        }
        Some(Self {
            was: was.to_owned(),
            since: time(since)?,
        })
    }

    pub fn of(seal: &Seal, machine: &Machine) -> Option<Self> {
        let address = machine.labels.get(LABEL)?;
        Self::read(seal, address, machine.labels.get(CARRIED)?)
    }
}

/// The label of a machine that has its address: since when. It names both, so
/// on another machine, or beside another address, it says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Has {
    pub since: SystemTime,
}

impl Has {
    pub fn written(self, seal: &Seal, machine: &str, address: &str) -> String {
        let since = nanos(self.since);
        let mac = seal.of(&[HAS, machine, address, &since]);
        format!("{since}/{mac}")
    }

    pub fn read(seal: &Seal, machine: &str, address: &str, label: &str) -> Option<Self> {
        let (since, mac) = label.split_once('/')?;
        if !seal.holds(&[HAS, machine, address, since], mac) {
            return None;
        }
        Some(Self {
            since: time(since)?,
        })
    }

    pub fn of(seal: &Seal, machine: &Machine) -> Option<Self> {
        let (address, label) = (machine.labels.get(LABEL)?, machine.labels.get(HAS)?);
        Self::read(seal, machine.id.as_ref(), address, label)
    }
}

fn nanos(time: SystemTime) -> String {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string()
}

fn time(nanos: &str) -> Option<SystemTime> {
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(nanos.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: &str = "203.0.113.50";

    fn since() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_nanos(1_798_000_000_123_456_789)
    }

    fn carried() -> Carried {
        Carried {
            was: "mch_a".to_owned(),
            since: since(),
        }
    }

    #[test]
    fn a_label_is_read_as_it_was_written_and_only_under_the_same_key() {
        let (seal, other) = (Seal::from(&[7; 32]), Seal::from(&[8; 32]));
        let label = carried().written(&seal, ADDRESS);
        assert_eq!(Carried::read(&seal, ADDRESS, &label), Some(carried()));
        assert_eq!(Carried::read(&other, ADDRESS, &label), None);
        let has = Has { since: since() };
        let label = has.written(&seal, "mch_a", ADDRESS);
        assert_eq!(Has::read(&seal, "mch_a", ADDRESS, &label), Some(has));
        assert_eq!(Has::read(&other, "mch_a", ADDRESS, &label), None);
    }

    #[test]
    fn a_label_that_someone_else_wrote_or_changed_says_nothing() {
        let seal = Seal::from(&[7; 32]);
        let label = carried().written(&seal, ADDRESS);
        let other = label.replace("mch_a", "mch_b");
        let older = label.replace("/1798", "/1698");
        for label in [
            "mch_a",
            "mch_a/1/",
            "",
            &other,
            &older,
            &format!("{label}/"),
        ] {
            assert_eq!(Carried::read(&seal, ADDRESS, label), None, "{label}");
        }
        for label in ["", "/", "1", "1/", &label] {
            assert_eq!(Has::read(&seal, "mch_a", ADDRESS, label), None, "{label}");
        }
    }

    #[test]
    fn a_label_put_on_another_machine_or_beside_another_address_says_nothing() {
        let seal = Seal::from(&[7; 32]);
        let label = Has { since: since() }.written(&seal, "mch_a", ADDRESS);
        assert_eq!(Has::read(&seal, "mch_b", ADDRESS, &label), None);
        assert_eq!(Has::read(&seal, "mch_a", "203.0.113.51", &label), None);
        let label = carried().written(&seal, ADDRESS);
        assert_eq!(Carried::read(&seal, "203.0.113.51", &label), None);
    }

    #[test]
    fn parts_cannot_be_shifted_into_each_other() {
        let seal = Seal::from(&[7; 32]);
        assert_ne!(seal.of(&["ab", "c"]), seal.of(&["a", "bc"]));
    }
}
