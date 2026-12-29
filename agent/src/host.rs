//! What the host itself is told: on a worker, that what comes from a machine
//! with an address of its own goes to `holdline0`, where `leave` waits, and not to
//! the outside card under the worker's address.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use holdline_maps::MOST_WAITING;

use crate::command::{given, run};
use crate::view::Block;

pub const DEVICE: &str = "holdline0";
/// The routing table and the mark are this project's own. The rule stands right
/// behind the kernel's own for local addresses: a host with two cards often has
/// rules by source, and one of those would take a marked packet first.
const TABLE: &str = "28535";
const PLACE: &str = "1";
/// [`holdline_maps::MARK`], as the tools write it.
const MARK: &str = "0x686c";

/// Where virtax hands the host what its machines on this worker send to the
/// outside, once it has seen that each says its own address. A neighbour of the
/// worker can write the same address, and comes in by another device.
const FROM_MACHINES: &str = "virtax-net0";

/// How often it is looked whether the rules are there.
const CHECKED: Duration = Duration::from_secs(2);

/// Until virtax says what fits its tunnel.
const MTU: u16 = 1400;

fn ip(words: &[&str]) -> anyhow::Result<String> {
    run("ip", words)
}

/// The name of the device of this host with the number `index`, if there is one.
pub fn device(index: u32) -> Option<String> {
    let mut name = [0; libc::IF_NAMESIZE];
    // SAFETY: the buffer is as long as the call may write.
    let found = unsafe { libc::if_indextoname(index, name.as_mut_ptr()) };
    if found.is_null() {
        return None;
    }
    // SAFETY: the call has put a name there, with a zero at its end.
    let name = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
    Some(name.to_string_lossy().into_owned())
}

/// The device, the route through it and the rule that sends the marked there.
pub fn way_out(mtu: u16) -> anyhow::Result<()> {
    let mtu = mtu.to_string();
    if ip(&["link", "show", DEVICE]).is_err() {
        ip(&["link", "add", DEVICE, "type", "dummy"])?;
    }
    ip(&["link", "set", DEVICE, "mtu", &mtu, "arp", "off", "up"])?;
    ip(&["route", "replace", "default", "dev", DEVICE, "table", TABLE])?;
    rule()
}

/// Has nothing that `machines` send leave under the worker's address before the
/// programs are there: after a boot, virtax may start a machine first. The
/// device takes what is sent there and drops it.
pub fn shut(machines: &BTreeSet<Ipv4Addr>, beside: &[Block]) -> anyhow::Result<()> {
    if ip(&["link", "show", DEVICE]).is_ok() {
        return Ok(());
    }
    way_out(MTU)?;
    mark(machines, beside)
}

fn rule() -> anyhow::Result<()> {
    if in_place(&ip(&["rule", "show"])?) {
        return Ok(());
    }
    no_rule()?;
    ip(&[
        "rule", "add", "fwmark", MARK, "lookup", TABLE, "priority", PLACE,
    ])?;
    Ok(())
}

/// Whether the rule is among `rules`, as `ip rule show` writes them, and there
/// is none of an earlier version at another place.
fn in_place(rules: &str) -> bool {
    let mut places = rules
        .lines()
        .filter(|rule| rule.contains(MARK))
        .filter_map(|rule| rule.split_once(':'))
        .map(|(place, _)| place);
    places.next() == Some(PLACE) && places.next().is_none()
}

fn no_rule() -> anyhow::Result<()> {
    while ip(&["rule", "show"])?.contains(MARK) {
        ip(&["rule", "del", "fwmark", MARK, "lookup", TABLE])?;
    }
    Ok(())
}

/// The rules that mark what comes from `machines` for anywhere but `beside`.
/// It is kept out of the host's connection tracking, which would otherwise
/// hold on this worker what is to outlive it.
pub fn marking(machines: &BTreeSet<Ipv4Addr>, beside: &[Block]) -> String {
    let joined = |all: Vec<String>| all.join(", ");
    let mut text =
        String::from("table ip holdline {}\ndelete table ip holdline\ntable ip holdline {\n");
    let machines = joined(machines.iter().map(ToString::to_string).collect());
    let beside = joined(beside.iter().map(ToString::to_string).collect());
    let set = |text: &mut String, name: &str, kind: &str, elements: &str| {
        let elements = match elements {
            "" => String::new(),
            some => format!("\n    elements = {{ {some} }}"),
        };
        let _ = writeln!(text, "  set {name} {{\n    {kind}{elements}\n  }}");
    };
    set(&mut text, "machines", "type ipv4_addr", &machines);
    set(
        &mut text,
        "beside",
        "type ipv4_addr\n    flags interval\n    auto-merge",
        &beside,
    );
    let _ = write!(
        text,
        "  chain from_machines {{\n    type filter hook prerouting priority raw; policy accept;\n    \
         iifname \"{FROM_MACHINES}\" ip saddr @machines ip daddr != @beside meta mark set {MARK} notrack\n  }}\n}}\n"
    );
    text
}

pub fn mark(machines: &BTreeSet<Ipv4Addr>, beside: &[Block]) -> anyhow::Result<()> {
    nft(&marking(machines, beside))
}

fn nft(rules: &str) -> anyhow::Result<()> {
    given("nft", &["-f", "-"], rules).map(drop)
}

/// Looks again and again whether the host's rules are there, beside the agent's
/// rounds: it takes three programs to see, and the beats must not wait for them.
#[derive(Debug, Default)]
pub struct Rules {
    /// Set by the look, and taken back by who writes them.
    are_gone: Arc<AtomicBool>,
    looks: bool,
}

impl Rules {
    pub fn are_there(&self) -> bool {
        !self.are_gone.load(Ordering::Acquire)
    }

    /// Notes that they are written, and has them looked after from then on.
    pub fn are_written(&mut self) {
        self.are_gone.store(false, Ordering::Release);
        if std::mem::replace(&mut self.looks, true) {
            return;
        }
        let are_gone = Arc::downgrade(&self.are_gone);
        let look = move || {
            loop {
                std::thread::sleep(CHECKED);
                let Some(are_gone) = are_gone.upgrade() else {
                    return;
                };
                if !is_in_order() {
                    are_gone.store(true, Ordering::Release);
                }
            }
        };
        let thread = std::thread::Builder::new().name("rules".to_owned());
        if let Err(error) = thread.spawn(look) {
            tracing::warn!("the host's rules are not looked after: {error}");
        }
    }
}

/// Whether the rule, the route and the marks are all there. Another program that
/// sets up the host's network may take them away.
fn is_in_order() -> bool {
    let routes = ip(&["route", "show", "table", TABLE]);
    let marks = run("nft", &["list", "chain", "ip", "holdline", "from_machines"]);
    ip(&["rule", "show"]).is_ok_and(|rules| in_place(&rules))
        && routes.is_ok_and(|routes| routes.contains(DEVICE))
        && marks.is_ok_and(|marks| marks.contains("notrack"))
}

/// How many packets may wait for one processor of this host. What a point lets
/// go comes at once, past the 1,000 there are by default, and the rest would be
/// lost: the machine's own, and with them whatever else comes that way.
const BACKLOG: &str = "/proc/sys/net/core/netdev_max_backlog";
const BACKLOG_WANTED: u32 = 2 * MOST_WAITING;
/// What it was before.
const BACKLOG_BEFORE: &str = "/var/lib/holdline/netdev_max_backlog";

/// Has room for all that is let go together.
pub fn make_room() -> anyhow::Result<()> {
    let now = std::fs::read_to_string(BACKLOG)?;
    if now.trim().parse::<u32>()? >= BACKLOG_WANTED {
        return Ok(());
    }
    crate::run::write(BACKLOG_BEFORE, now.as_bytes())?;
    Ok(std::fs::write(BACKLOG, BACKLOG_WANTED.to_string())?)
}

fn no_room() -> anyhow::Result<()> {
    match std::fs::read_to_string(BACKLOG_BEFORE) {
        Ok(before) => Ok(std::fs::write(BACKLOG, before)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Takes back all of the above; machines leave under the worker's address
/// again.
pub fn undo() -> anyhow::Result<()> {
    no_room()?;
    nft("table ip holdline {}\ndelete table ip holdline\n")?;
    no_rule()?;
    if ip(&["link", "show", DEVICE]).is_ok() {
        ip(&["link", "del", DEVICE])?;
    }
    // The kernel knows no such table once nothing is in it.
    if ip(&["route", "show", "table", TABLE]).is_ok_and(|routes| !routes.is_empty()) {
        ip(&["route", "flush", "table", TABLE])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_name_each_machine_and_leave_out_what_is_beside() {
        let machines = BTreeSet::from([Ipv4Addr::new(10, 96, 0, 2), Ipv4Addr::new(10, 96, 0, 9)]);
        let beside = ["10.0.0.0/8".parse().expect("a block")];
        let text = marking(&machines, &beside);
        assert!(text.contains("elements = { 10.96.0.2, 10.96.0.9 }"));
        assert!(text.contains("elements = { 10.0.0.0/8 }"));
        assert!(
            text.contains("iifname \"virtax-net0\" ip saddr @machines ip daddr != @beside meta mark set 0x686c notrack")
        );
    }

    #[test]
    fn the_tools_and_the_programs_mean_the_same_mark() {
        assert_eq!(MARK, format!("{:#x}", holdline_maps::MARK));
    }

    #[test]
    fn the_rule_is_in_place_only_ahead_of_the_hosts_own_and_alone() {
        let (local, by_source) = (
            "0:\tfrom all lookup local\n",
            "77:\tfrom 203.0.113.0/24 lookup 77\n",
        );
        let first = "1:\tfrom all fwmark 0x686c lookup 28535\n";
        let late = "1535:\tfrom all fwmark 0x686c lookup 28535\n";
        assert!(in_place(&format!("{local}{first}{by_source}")));
        assert!(!in_place(&format!("{local}{by_source}{late}")));
        assert!(!in_place(&format!("{local}{first}{by_source}{late}")));
        assert!(!in_place(local));
    }

    #[test]
    fn the_first_device_is_there_and_one_without_a_number_is_not() {
        assert_eq!(device(1).as_deref(), Some("lo"));
        assert_eq!(device(0), None);
    }

    #[test]
    fn no_machine_makes_an_empty_set_and_not_an_empty_list() {
        assert!(!marking(&BTreeSet::new(), &[]).contains("elements"));
    }
}
