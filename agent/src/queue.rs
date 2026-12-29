//! The queue a kept machine's output waits in: a pair of joined devices with
//! the kernel's `plug` discipline on the first, which was written for this
//! (Remus, 2008). It holds what comes, and lets go on being told, an epoch at
//! a time.

use anyhow::Context;

use crate::command::run;

/// How much may wait, in bytes: past it packets are lost as on a full link,
/// and sent again by whoever sent them.
const LIMIT: &str = "67108864";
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

impl Queue {
    /// The queue of `tap`, made when it is not there.
    pub fn of(tap: u32) -> anyhow::Result<Self> {
        let (name, out) = (format!("hl{tap}"), format!("hl{tap}o"));
        if index(&name).is_err() {
            run(
                "ip",
                &[
                    "link", "add", &name, "mtu", MTU, "type", "veth", "peer", "name", &out, "mtu",
                    MTU,
                ],
            )?;
            for device in [&name, &out] {
                std::fs::write(
                    format!("/proc/sys/net/ipv6/conf/{device}/disable_ipv6"),
                    "1",
                )
                .or_else(|error| match error.kind() {
                    std::io::ErrorKind::NotFound => Ok(()),
                    _ => Err(error),
                })?;
            }
            // Holding from the first packet on: the discipline is there
            // before the device is up.
            plug(&name)?;
            for device in [&name, &out] {
                run("ip", &["link", "set", device, "arp", "off", "up"])?;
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
    for tap in taps()? {
        run("ip", &["link", "del", &format!("hl{tap}")])?;
    }
    Ok(())
}
