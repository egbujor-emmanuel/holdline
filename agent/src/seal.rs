//! What Holdline writes into the cluster's labels it seals: anyone who may
//! label a machine or a point can write a label by the same name, and would
//! otherwise have a machine made of their choosing, or pass one off as carried
//! on. The seal's key comes from the one the agents share.

use std::time::{Duration, SystemTime};

use virtax::Machine;

use crate::view::CARRIED;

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

/// What a copy's label says: the machine it was until then, and since when
/// the first of them has had its address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    pub was: String,
    pub since: SystemTime,
}

impl Carried {
    pub fn written(&self, seal: &Seal) -> String {
        let since = self
            .since
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_string();
        let mac = seal.of(&[CARRIED, &self.was, &since]);
        format!("{}/{since}/{mac}", self.was)
    }

    /// Reads a label, when the agents have written it.
    pub fn read(seal: &Seal, label: &str) -> Option<Self> {
        let mut parts = label.split('/');
        let (was, since, mac) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || !seal.holds(&[CARRIED, was, since], mac) {
            return None;
        }
        Some(Self {
            was: was.to_owned(),
            since: SystemTime::UNIX_EPOCH + Duration::from_nanos(since.parse().ok()?),
        })
    }

    pub fn of(seal: &Seal, machine: &Machine) -> Option<Self> {
        Self::read(seal, machine.labels.get(CARRIED)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carried() -> Carried {
        Carried {
            was: "mch_a".to_owned(),
            since: SystemTime::UNIX_EPOCH + Duration::from_nanos(1_798_000_000_123_456_789),
        }
    }

    #[test]
    fn a_label_is_read_as_it_was_written_and_only_under_the_same_key() {
        let seal = Seal::from(&[7; 32]);
        let label = carried().written(&seal);
        assert_eq!(Carried::read(&seal, &label), Some(carried()));
        assert_eq!(Carried::read(&Seal::from(&[8; 32]), &label), None);
    }

    #[test]
    fn a_label_that_someone_else_wrote_or_changed_says_nothing() {
        let seal = Seal::from(&[7; 32]);
        let label = carried().written(&seal);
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
            assert_eq!(Carried::read(&seal, label), None, "{label}");
        }
    }

    #[test]
    fn parts_cannot_be_shifted_into_each_other() {
        let seal = Seal::from(&[7; 32]);
        assert_ne!(seal.of(&["ab", "c"]), seal.of(&["a", "bc"]));
    }
}
