//! The queue a kept machine's output waits in, or on an ingress node what comes
//! for a machine that is away: a pair of joined devices with the kernel's
//! `plug` discipline on the first, which was written for this (Remus, 2008).
//! It holds what comes, and lets go on being told, an epoch at a time.

use anyhow::Context;

use crate::command::run;
use crate::host::device;

/// How much may wait, in bytes: past it packets are lost as on a full link,
/// and sent again by whoever sent them.
const LIMIT: &str = "67108864";
/// The queue of an ingress node, for all machines that are away.
const AWAY: &str = "hlaway";
/// How many packets the tap of a held machine takes at once. What waited is let
/// go together, so the answers come together too: a thousand connections fill
/// the thousand that virtax gives a tap, and TCP waits longer after each loss.
/// Each may be a packet of 64 KiB that is counted for no machine, so a machine
/// that takes none of what comes ties up a quarter of a gigabyte for each of its
/// queues: much longer than this it must not be.
const DEEP: u32 = 4_096;
/// Before the length the tap had, in the other name of a queue's second end.
const WAS: &str = "holdline: its tap took ";
/// The other name of a queue whose machine has no point from before it was held.
const COVERED: &str = "holdline: held since its first point";
/// Larger than any machine's packet, so that none is refused for its size.
const MTU: &str = "65535";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queue {
    name: String,
    /// The device that packets go into, and the one they come out of.
    pub into: u32,
    pub out: u32,
}

fn index(device: &str) -> anyhow::Result<u32> {
    let path = format!("/sys/class/net/{device}/ifindex");
    Ok(std::fs::read_to_string(&path)
        .with_context(|| format!("there is no device {device}"))?
        .trim()
        .parse()?)
}

fn set_depth(device: &str, packets: u32) -> anyhow::Result<()> {
    let packets = packets.to_string();
    let words = ["link", "set", "dev", device, "txqueuelen", &packets];
    run("ip", &words).map(drop)
}

/// Gives `device` the discipline, holding from the first packet on.
fn plug(device: &str) -> anyhow::Result<()> {
    run(
        "tc",
        &[
            "qdisc", "add", "dev", device, "root", "plug", "limit", LIMIT,
        ],
    )?;
    run(
        "tc",
        &["qdisc", "change", "dev", device, "root", "plug", "block"],
    )
    .map(drop)
}

/// Whether the pair of `out` was made to the end: `out` is set up last. An
/// agent may end between any two of the steps, and the next one finds the rest.
fn is_whole(out: &str) -> bool {
    const UP: u32 = 1;
    std::fs::read_to_string(format!("/sys/class/net/{out}/flags"))
        .ok()
        .and_then(|flags| u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).ok())
        .is_some_and(|flags| flags & UP == UP)
}

/// The steps that make a pair, in order. Holding from the first packet on:
/// the discipline is there before the device is up.
fn steps(name: &str, out: &str) -> [Step; 6] {
    let (name, out) = (name.to_owned(), out.to_owned());
    let quiet = |device: String| -> Step { Box::new(move || without_ipv6(&device)) };
    let up = |device: String| -> Step {
        Box::new(move || run("ip", &["link", "set", &device, "arp", "off", "up"]).map(drop))
    };
    let (first, second) = (name.clone(), out.clone());
    let pair: Step = Box::new(move || {
        let words = [
            "link", "add", &first, "mtu", MTU, "type", "veth", "peer", "name", &second, "mtu", MTU,
        ];
        run("ip", &words).map(drop)
    });
    let plugged = name.clone();
    [
        pair,
        quiet(name.clone()),
        quiet(out.clone()),
        Box::new(move || plug(&plugged)),
        up(name),
        up(out),
    ]
}

type Step = Box<dyn Fn() -> anyhow::Result<()>>;

fn without_ipv6(device: &str) -> anyhow::Result<()> {
    let path = format!("/proc/sys/net/ipv6/conf/{device}/disable_ipv6");
    match std::fs::write(path, "1") {
        // The host has no IPv6 at all.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => Ok(done?),
    }
}

impl Queue {
    /// The queue of `tap`, made when it is not there, or not whole.
    pub fn of(tap: u32) -> anyhow::Result<Self> {
        Self::named(format!("hl{tap}"))
    }

    /// The queue for what comes for machines that are away.
    pub fn of_the_away() -> anyhow::Result<Self> {
        Self::named(AWAY.to_owned())
    }

    fn named(name: String) -> anyhow::Result<Self> {
        let out = format!("{name}o");
        if !is_whole(&out) {
            if index(&name).is_ok() {
                run("ip", &["link", "del", &name])?;
            }
            for step in steps(&name, &out) {
                step()?;
            }
        }
        Ok(Self {
            into: index(&name)?,
            out: index(&out)?,
            name,
        })
    }

    /// Begins anew with nothing waiting. The kernel does not say how much of
    /// what waits belongs to the epoch that an agent before this one had
    /// ended, so none of it can be let go in the right order: it is lost, as
    /// on a link that was down, and whoever sent it sends it again. Nothing
    /// passes unheld meanwhile, for the device is down.
    pub fn begin(&self) -> anyhow::Result<()> {
        run("ip", &["link", "set", &self.name, "down"])?;
        // It has none when a beginning before this one was cut short here.
        let _ = run("tc", &["qdisc", "del", "dev", &self.name, "root"]);
        plug(&self.name)?;
        run("ip", &["link", "set", &self.name, "up"]).map(drop)
    }

    /// Makes room at the tap for what comes back at once, and notes how much
    /// there was: the note is there first, for an agent may end in between.
    pub fn deepen(&self, tap: u32) -> anyhow::Result<()> {
        let device = device(tap).with_context(|| format!("tap {tap} is gone"))?;
        let path = format!("/sys/class/net/{device}/tx_queue_len");
        let depth: u32 = std::fs::read_to_string(path)?.trim().parse()?;
        if depth >= DEEP {
            return Ok(());
        }
        let (out, note) = (format!("{}o", self.name), format!("{WAS}{depth}"));
        run("ip", &["link", "set", "dev", &out, "alias", &note])?;
        set_depth(&device, DEEP)
    }

    /// Gives the tap back the length it had, if it is still there.
    fn give_back(&self) -> anyhow::Result<()> {
        let note = std::fs::read_to_string(format!("/sys/class/net/{}o/ifalias", self.name));
        let depth = note
            .ok()
            .and_then(|note| note.trim().strip_prefix(WAS)?.parse().ok());
        let tap = self.name.strip_prefix("hl").and_then(|n| n.parse().ok());
        let (Some(depth), Some(tap)) = (depth, tap) else {
            return Ok(());
        };
        let Some(device) = device(tap) else {
            return Ok(());
        };
        match set_depth(&device, depth) {
            // It went away with its machine just now.
            Err(_) if index(&device).is_err() => Ok(()),
            done => done,
        }
    }

    /// Whether every point there is of its machine was taken while it was held.
    /// The kernel keeps the mark for as long as the queue is there.
    pub fn is_covered(&self) -> bool {
        std::fs::read_to_string(format!("/sys/class/net/{}/ifalias", self.name))
            .is_ok_and(|alias| alias.trim() == COVERED)
    }

    /// Notes that no point from before it was held is left.
    pub fn cover(&self) -> anyhow::Result<()> {
        self.call(COVERED)
    }

    /// Takes the note back, before anything may pass unheld. One whose tap is
    /// gone may be gone as well.
    pub fn uncover(&self) -> anyhow::Result<()> {
        if self.is_covered() {
            self.call("")?;
        }
        Ok(())
    }

    fn call(&self, alias: &str) -> anyhow::Result<()> {
        let words = ["link", "set", "dev", &self.name, "alias", alias];
        run("ip", &words).map(drop)
    }

    /// Ends an epoch: what waits now is let go together, at the next `let_go`.
    pub fn end_epoch(&self) -> anyhow::Result<()> {
        run(
            "tc",
            &[
                "qdisc", "change", "dev", &self.name, "root", "plug", "block",
            ],
        )
        .map(drop)
    }

    /// Lets go what waited when the last epoch ended, and nothing since.
    pub fn let_go(&self) -> anyhow::Result<()> {
        run(
            "tc",
            &[
                "qdisc", "change", "dev", &self.name, "root", "plug", "release",
            ],
        )
        .map(drop)
    }

    pub fn remove(&self) -> anyhow::Result<()> {
        if index(&self.name).is_err() {
            return Ok(());
        }
        self.give_back()?;
        run("ip", &["link", "del", &self.name]).map(drop)
    }
}

/// The taps that have a queue on this node, from this agent or one before it.
pub fn taps() -> anyhow::Result<Vec<u32>> {
    let mut taps = Vec::new();
    for entry in std::fs::read_dir("/sys/class/net")? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        taps.extend(
            name.strip_prefix("hl")
                .and_then(|tap| tap.parse::<u32>().ok()),
        );
    }
    Ok(taps)
}

/// Removes every queue there is.
pub fn undo() -> anyhow::Result<()> {
    let taps = taps()?.into_iter().map(|tap| format!("hl{tap}"));
    for name in taps.chain([AWAY.to_owned()]) {
        if let (Ok(into), out) = (index(&name), index(&format!("{name}o"))) {
            let out = out.unwrap_or_default();
            Queue { name, into, out }.remove()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "makes network devices: run as root with --include-ignored"]
    fn a_held_tap_has_more_room_and_gets_its_own_length_back() {
        const TAP: &str = "holdline-test";
        let depth = || {
            std::fs::read_to_string(format!("/sys/class/net/{TAP}/tx_queue_len"))
                .expect("a length")
                .trim()
                .to_owned()
        };
        run("ip", &["tuntap", "add", "name", TAP, "mode", "tap"]).expect("a tap");
        set_depth(TAP, 700).expect("its own length");
        let tap = index(TAP).expect("its number");
        let queue = Queue::of(tap).expect("its queue");
        let mut depths = Vec::new();
        // The second is the next agent's, which finds it done.
        for queue in [&queue, &Queue::of(tap).expect("the same queue")] {
            queue.deepen(tap).expect("made longer");
            depths.push(depth());
        }
        queue.remove().expect("removed");
        depths.push(depth());
        let again = Queue::of(tap).expect("its queue");
        again.deepen(tap).expect("made longer");
        run("ip", &["link", "del", TAP]).expect("the tap goes first");
        let gone = again.remove();
        assert_eq!(depths, ["4096", "4096", "700"]);
        gone.expect("a queue whose tap is gone goes as well");
    }

    /// No device of the host has a number this high.
    const NO_TAP: u32 = 4_000_000_000;

    #[test]
    #[ignore = "makes network devices: run as root with --include-ignored"]
    fn a_queue_cut_short_after_any_step_is_made_whole_by_the_next_agent() {
        for cut in 0..=6 {
            let tap = NO_TAP + cut;
            let (name, out) = (format!("hl{tap}"), format!("hl{tap}o"));
            for step in steps(&name, &out).iter().take(cut as usize) {
                step().expect("a step");
            }
            let queue = Queue::of(tap).expect("the next agent's queue");
            let discipline = run("tc", &["qdisc", "show", "dev", &name]);
            let (whole, up) = (is_whole(&out), is_whole(&name));
            let mut noted = vec![queue.is_covered()];
            queue.cover().expect("noted");
            noted.push(Queue::of(tap).expect("the same queue").is_covered());
            queue.uncover().expect("taken back");
            noted.push(queue.is_covered());
            queue.remove().expect("removed");
            assert_eq!(
                noted,
                [false, true, false],
                "the note of a new queue, a noted one, and after"
            );
            assert!(whole && up, "cut after {cut} steps, an end is not up");
            assert!(
                discipline.expect("shown").contains("plug"),
                "cut after {cut} steps, nothing holds"
            );
        }
    }
}
