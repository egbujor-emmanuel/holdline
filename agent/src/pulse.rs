//! Whether a machine has anything to do right now, as its server's kernel sees
//! it: each of its processors is a thread there, and sleeps while the machine
//! waits.
//!
//! It is what decides when the next point is taken. After a point the machine
//! copies each page before it writes to it for the first time again, and one
//! that is given the next point at once may never get past that.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;

/// The names virtax gives to the process of a machine and to its processors.
const PROCESS: &str = "virtax-vmm";
const PROCESSOR: &str = "virtax-cpu-";

/// The processors of one machine.
#[derive(Debug)]
pub struct Pulse(Vec<PathBuf>);

impl Pulse {
    /// The processors of the machine whose tap has this name.
    pub fn of(tap: &str) -> anyhow::Result<Self> {
        let process = entries(Path::new("/proc"))
            .find(|process| is_named(process, PROCESS) && has_open(process, tap))
            .with_context(|| format!("no machine has {tap} open"))?;
        Self::within(&process, PROCESSOR)
    }

    fn within(process: &Path, prefix: &str) -> anyhow::Result<Self> {
        let threads: Vec<PathBuf> = entries(&process.join("task"))
            .filter(|thread| is_named(thread, prefix))
            .collect();
        anyhow::ensure!(!threads.is_empty(), "the machine has no processor");
        Ok(Self(threads))
    }

    /// Whether every processor sleeps. One that is gone does not count.
    pub fn is_at_rest(&self) -> bool {
        self.0.iter().all(|thread| {
            fs::read_to_string(thread.join("stat")).map_or(true, |stat| state(&stat) == Some('S'))
        })
    }
}

fn entries(directory: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
}

fn is_named(task: &Path, prefix: &str) -> bool {
    fs::read_to_string(task.join("comm")).is_ok_and(|name| name.starts_with(prefix))
}

/// Whether the process has the network device `tap` open.
fn has_open(process: &Path, tap: &str) -> bool {
    entries(&process.join("fdinfo")).any(|file| {
        fs::read_to_string(file).is_ok_and(|said| {
            said.lines()
                .filter_map(|line| line.strip_prefix("iff:"))
                .any(|name| name.trim() == tap)
        })
    })
}

/// The letter for a thread's state. Its name comes before that, in brackets,
/// and may have brackets of its own.
fn state(stat: &str) -> Option<char> {
    stat.rsplit_once(") ")?.1.chars().next()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn the_state_comes_after_the_name_whatever_that_is() {
        assert_eq!(state("7 (virtax-cpu-0) S 1 7 7"), Some('S'));
        assert_eq!(state("7 (a) R (b) R 1 7 7"), Some('R'));
        assert_eq!(state(""), None);
    }

    #[test]
    fn it_is_at_rest_once_all_its_processors_sleep() {
        static WORKS: AtomicBool = AtomicBool::new(true);
        let (end, ended) = mpsc::channel::<()>();
        let named = |name: &str| thread::Builder::new().name(name.to_owned());
        let sleeper = named("trial-cpu-0").spawn(move || ended.recv());
        let worker = named("trial-cpu-1").spawn(|| {
            while WORKS.load(Ordering::Relaxed) {
                std::hint::spin_loop();
            }
            thread::sleep(Duration::from_secs(2));
        });
        let (sleeper, worker) = (sleeper.expect("a thread"), worker.expect("a thread"));
        let own = Path::new("/proc/self");
        let becomes = |wanted: bool| {
            let until = Instant::now() + Duration::from_secs(1);
            let is = || {
                Pulse::within(own, "trial-cpu-")
                    .is_ok_and(|pulse| pulse.0.len() == 2 && pulse.is_at_rest() == wanted)
            };
            while !is() && Instant::now() < until {
                thread::sleep(Duration::from_millis(1));
            }
            is()
        };
        assert!(becomes(false), "one of two works");
        WORKS.store(false, Ordering::Relaxed);
        assert!(becomes(true), "both sleep");
        drop(end);
        let _ = sleeper.join();
        worker.join().expect("it ends");
        assert!(Pulse::within(own, "trial-cpu-").is_err(), "it has none");
    }
}
