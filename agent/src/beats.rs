//! Which nodes live, as this node hears it itself, and who carries what.
//!
//! Every agent tells every other that it lives, many times a second. Nodes
//! need not agree: an address is replaced one to one and nothing is kept of a
//! connection, so two ingress nodes that both carry an address for a moment
//! do the same to every packet. Only the neighbours' ARP has to settle on one.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant, SystemTime};

const TAG: usize = 16;
/// Three beats.
const CLOSE: Duration = Duration::from_millis(300);
/// An agent that is on time listens at least once a beat.
const PAUSE: Duration = Duration::from_millis(200);
const TIME: usize = 8;
/// How far two nodes' clocks may differ before a beat is taken for a replay.
const CLOCKS_DIFFER: Duration = Duration::from_secs(30);

/// The times this node puts on what it says. Each is later than the one
/// before, or the others would take it for a replay: also when several are
/// said at once, or the node's clock is set back.
#[derive(Debug, Default)]
pub struct Clock(u64);

impl Clock {
    pub fn next(&mut self, now: SystemTime) -> u64 {
        self.0 = micros(now).max(self.0 + 1);
        self.0
    }
}

/// What a node says to the others, under a key they share: when and who, and
/// `word`, which is empty when it says no more than that it lives.
pub fn beat(key: &[u8; 32], name: &str, word: &[u8], at: u64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(TAG + TIME + 1 + name.len() + word.len());
    bytes.extend_from_slice(&[0; TAG]);
    bytes.extend_from_slice(&at.to_be_bytes());
    // A node's name in virtax is far shorter than this can say.
    let name = &name.as_bytes()[..name.len().min(usize::from(u8::MAX))];
    bytes.push(u8::try_from(name.len()).unwrap_or(u8::MAX));
    bytes.extend_from_slice(name);
    bytes.extend_from_slice(word);
    let tag = blake3::keyed_hash(key, &bytes[TAG..]);
    bytes[..TAG].copy_from_slice(&tag.as_bytes()[..TAG]);
    bytes
}

#[derive(Debug, PartialEq, Eq)]
pub struct Heard<'b> {
    pub name: &'b str,
    pub at: u64,
    pub word: &'b [u8],
}

/// Why something that came is not taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unheard {
    /// It is not whole, or not from one of these nodes.
    Strange,
    /// It is from this node, but from so long ago, or so far ahead. Unless
    /// someone replays it, one of the two clocks is wrong.
    Clock { name: String, apart: Duration },
}

pub fn read<'b>(key: &[u8; 32], bytes: &'b [u8], now: SystemTime) -> Result<Heard<'b>, Unheard> {
    let heard = opened(key, bytes).ok_or(Unheard::Strange)?;
    let apart = Duration::from_micros(micros(now).abs_diff(heard.at));
    if apart > CLOCKS_DIFFER {
        return Err(Unheard::Clock {
            name: heard.name.to_owned(),
            apart,
        });
    }
    Ok(heard)
}

fn opened<'b>(key: &[u8; 32], bytes: &'b [u8]) -> Option<Heard<'b>> {
    let (tag, said) = bytes.split_at_checked(TAG)?;
    let whole: [u8; 32] = *blake3::keyed_hash(key, said).as_bytes();
    // The comparison takes as long whichever byte differs.
    let differs = tag.iter().zip(&whole).fold(0, |all, (a, b)| all | (a ^ b));
    if differs != 0 {
        return None;
    }
    let at = u64::from_be_bytes(said.get(..TIME)?.try_into().ok()?);
    let (length, rest) = said.get(TIME..)?.split_first()?;
    let (name, word) = rest.split_at_checked(usize::from(*length))?;
    let name = std::str::from_utf8(name).ok()?;
    Some(Heard { name, at, word })
}

fn micros(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
        })
}

#[derive(Clone, Copy, Debug)]
struct Life {
    since: Instant,
    last: Instant,
    at: u64,
    /// Whether a pause of this agent's own was taken off its silence already.
    is_excused: bool,
}

/// The nodes this node has heard, and when.
#[derive(Debug)]
pub struct Lives {
    gone_after: Duration,
    back_after: Duration,
    lives: HashMap<String, Life>,
    started: Instant,
    /// When this agent last listened.
    listened: Instant,
}

impl Lives {
    /// A node silent for `gone_after` is gone. One that comes back is used
    /// again once it has been heard for `back_after`, so that a node that
    /// comes and goes does not take addresses with it each time.
    pub fn new(gone_after: Duration, back_after: Duration, now: Instant) -> Self {
        Self {
            gone_after,
            back_after,
            lives: HashMap::new(),
            started: now,
            listened: now,
        }
    }

    /// Notes that this agent listens now. If it could not for a while, on a
    /// server with too much to do, that is no silence of the others': it is
    /// taken off theirs, once until each is heard again. One that was gone before
    /// stays gone.
    pub fn listens(&mut self, now: Instant) {
        let before = std::mem::replace(&mut self.listened, now);
        let pause = now.duration_since(before);
        if pause < PAUSE {
            return;
        }
        let gone_after = self.gone_after;
        let lived = |life: &&mut Life| before.duration_since(life.last) <= gone_after;
        for life in self.lives.values_mut().filter(lived) {
            if !life.is_excused {
                life.last = (life.last + pause).min(now);
                life.is_excused = true;
            }
        }
    }

    /// Notes a beat; one no newer than the last is a replay, and is not.
    pub fn heard(&mut self, heard: &Heard<'_>, now: Instant) -> bool {
        match self.lives.get_mut(heard.name) {
            Some(life) if heard.at <= life.at => return false,
            Some(life) => {
                if now.duration_since(life.last) > self.gone_after {
                    life.since = now;
                }
                life.last = now;
                life.at = heard.at;
                life.is_excused = false;
            }
            None => {
                self.lives.insert(
                    heard.name.to_owned(),
                    Life {
                        since: now,
                        last: now,
                        at: heard.at,
                        is_excused: false,
                    },
                );
            }
        }
        true
    }

    /// Whether this agent has listened for long enough to have heard every
    /// node that lives.
    pub fn has_listened(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= self.gone_after * 2
    }

    /// Whether a node beats now, however short a time it has been back.
    pub fn is_heard(&self, name: &str, now: Instant) -> bool {
        self.lives
            .get(name)
            .is_some_and(|life| now.duration_since(life.last) <= self.gone_after)
    }

    /// Whether a node has beaten within the last few beats. One that has not may
    /// be well all the same: this is for what does no harm if it is.
    pub fn is_close(&self, name: &str, now: Instant) -> bool {
        self.lives
            .get(name)
            .is_some_and(|life| now.duration_since(life.last) <= CLOSE.min(self.gone_after))
    }

    /// Whether a node may be counted on.
    pub fn is_there(&self, name: &str, now: Instant) -> bool {
        self.is_heard(name, now)
            && self.lives.get(name).is_some_and(|life| {
                now.duration_since(life.since) >= self.back_after
                    // Those heard as this agent starts were there before it.
                    || life.since.duration_since(self.started) < self.gone_after
            })
    }
}

/// The ingress node of `there` that carries `address`: each node ranks them
/// alike, and when one goes only the addresses it carried change hands.
pub fn carrier<'n>(address: Ipv4Addr, there: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    there.into_iter().max_by_key(|name| {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&address.octets());
        hasher.update(name.as_bytes());
        (*hasher.finalize().as_bytes(), *name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];
    const GONE: Duration = Duration::from_millis(500);
    const BACK: Duration = Duration::from_secs(3);

    fn at(millis: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(1_800_000_000_000 + millis)
    }

    #[test]
    fn a_beat_is_read_by_its_key_alone_and_whole() {
        let bytes = beat(&KEY, "ingress-0", b"word", micros(at(0)));
        let heard = read(&KEY, &bytes, at(5)).expect("it is whole");
        assert_eq!((heard.name, heard.word), ("ingress-0", b"word".as_slice()));
        assert_eq!(read(&[8; 32], &bytes, at(5)), Err(Unheard::Strange));
        for index in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[index] ^= 1;
            assert_eq!(
                read(&KEY, &changed, at(5)),
                Err(Unheard::Strange),
                "byte {index}"
            );
            assert_eq!(
                read(&KEY, &bytes[..index], at(5)),
                Err(Unheard::Strange),
                "cut at {index}"
            );
        }
    }

    #[test]
    fn an_old_beat_and_one_heard_before_are_not_taken() {
        let bytes = beat(&KEY, "ingress-0", b"word", micros(at(0)));
        assert_eq!(
            read(&KEY, &bytes, at(31_000)),
            Err(Unheard::Clock {
                name: "ingress-0".to_owned(),
                apart: Duration::from_secs(31)
            })
        );
        let start = Instant::now();
        let mut lives = Lives::new(GONE, BACK, start);
        let heard = Heard {
            name: "ingress-0",
            at: 9,
            word: &[],
        };
        assert!(lives.heard(&heard, start));
        assert!(!lives.heard(&heard, start + GONE));
        assert!(!lives.is_there("ingress-0", start + GONE + Duration::from_millis(1)));
    }

    #[test]
    fn no_two_things_are_said_at_the_same_time_even_if_the_clock_is_set_back() {
        let mut clock = Clock::default();
        let first = clock.next(at(5));
        assert_eq!(clock.next(at(5)), first + 1);
        assert_eq!(clock.next(at(0)), first + 2);
        assert_eq!(clock.next(at(9)), micros(at(9)));
    }

    #[test]
    fn a_pause_of_this_agents_own_is_no_silence_of_the_others_but_hides_none_for_long() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut lives = Lives::new(GONE, BACK, start);
        let beat = |at| Heard {
            name: "a",
            at,
            word: b"",
        };
        lives.heard(&beat(1), start);
        lives.listens(after(100));
        // It is held up for longer than a node may be silent.
        let held_up = u64::try_from(GONE.as_millis()).expect("short") * 3;
        lives.listens(after(100 + held_up));
        assert!(lives.is_there("a", after(100 + held_up)));
        lives.heard(&beat(2), after(110 + held_up));
        assert!(
            lives.is_there("a", after(110 + held_up)),
            "and need not come back"
        );
        // One that is gone is found out, however slow this agent is.
        let slow = 110 + held_up;
        for round in 1..=9 {
            lives.listens(after(slow + round * held_up));
        }
        assert!(!lives.is_heard("a", after(slow + 9 * held_up)));
    }

    #[test]
    fn a_pause_of_this_agents_own_brings_nobody_back_who_was_gone_before() {
        let start = Instant::now();
        let mut lives = Lives::new(GONE, BACK, start);
        let beat = Heard {
            name: "a",
            at: 1,
            word: b"",
        };
        lives.heard(&beat, start);
        let mut now = start;
        while now < start + 2 * GONE {
            now += Duration::from_millis(100);
            lives.listens(now);
        }
        assert!(!lives.is_heard("a", now));
        now += 10 * GONE;
        lives.listens(now);
        assert!(!lives.is_heard("a", now));
    }

    #[test]
    fn a_node_that_comes_back_is_used_once_it_has_stayed() {
        let start = Instant::now();
        let mut lives = Lives::new(GONE, BACK, start);
        lives.heard(
            &Heard {
                name: "a",
                at: 1,
                word: &[],
            },
            start,
        );
        assert!(lives.is_there("a", start));
        let back = start + Duration::from_secs(10);
        assert!(!lives.is_there("a", back));
        assert!(!lives.is_heard("a", back));
        for beat in 0..=30u32 {
            let now = back + Duration::from_millis(100) * beat;
            lives.heard(
                &Heard {
                    name: "a",
                    at: 2 + u64::from(beat),
                    word: &[],
                },
                now,
            );
            assert!(lives.is_heard("a", now), "beat {beat}");
            assert_eq!(lives.is_there("a", now), beat == 30, "beat {beat}");
        }
    }

    #[test]
    fn a_node_that_goes_moves_its_own_addresses_and_no_other() {
        let all = ["ingress-0", "ingress-1", "ingress-2"];
        let addresses = (0..=255).map(|last| Ipv4Addr::new(203, 0, 113, last));
        let mut carried = [0; 3];
        for address in addresses {
            let before = carrier(address, all).expect("one carries it");
            carried[all
                .iter()
                .position(|name| *name == before)
                .expect("one of them")] += 1;
            let after = carrier(address, all.into_iter().filter(|name| *name != "ingress-1"));
            if before != "ingress-1" {
                assert_eq!(after, Some(before));
            }
        }
        assert!(carried.iter().all(|count| *count > 50), "{carried:?}");
        assert_eq!(carrier(Ipv4Addr::LOCALHOST, []), None);
    }
}
