//! The packet programs: loaded beside virtax's, over the maps virtax pins.

use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use aya::maps::{Array, HashMap, Map, MapData, MapError, MapInfo, PerCpuArray};
use aya::programs::links::{FdLink, LinkOrder, PinnedLink};
use aya::programs::tc::{SchedClassifier, SchedClassifierLink, TcAttach, TcAttachType};
use aya::{Ebpf, EbpfLoader, Pod};
use holdline_maps::{Held, Node, Owned, PINS, Talk, count, name};
use virtax_network_maps::{self as theirs, FlowKey, Left, names};

use crate::flows::{self, Looked};
use crate::queue::Queue;
use crate::view::Role;

const OBJECT: &[u8] = aya::include_bytes_aligned!(concat!(env!("OUT_DIR"), "/holdline-programs"));
const TUNNEL: &str = "virtax-net-tun";

/// The maps of virtax's that the programs of each role read there.
const EVERYWHERE: [&str; 3] = [names::CONFIG, names::NETS, names::UNDERLAYS];
const ON_A_WORKER: [&str; 2] = [names::OPENED, names::LEFT];
const ON_AN_INGRESS: [&str; 1] = [names::PUBLIC];
/// Those of our own that only a worker fills.
const A_WORKERS_OWN: [&str; 2] = [name::TALKS, name::ASKED];
const OURS: [&str; 8] = [
    name::MACHINES,
    name::ADDRESSES,
    name::JOINED,
    name::WAITED,
    name::NODE,
    name::COUNTS,
    name::TALKS,
    name::ASKED,
];
/// Has an entry inserted only where there is none yet.
const NEW: u64 = 1;

pub struct Programs {
    ebpf: Ebpf,
    role: Role,
    /// The maps of virtax's these programs read, as they were at the load.
    over: Vec<(PathBuf, u32)>,
}

/// Tells when a packet was last put to wait in one queue.
pub struct Waited {
    times: HashMap<MapData, u32, u64>,
    queue: u32,
}

impl Waited {
    pub fn of(queue: &Queue) -> anyhow::Result<Self> {
        let map = MapData::from_pin(Path::new(PINS).join(name::WAITED))?;
        Ok(Self {
            times: HashMap::try_from(Map::HashMap(map))?,
            queue: queue.into,
        })
    }

    pub fn last(&self) -> anyhow::Result<u64> {
        Ok(self.times.get(&self.queue, 0)?)
    }
}

fn map_id(path: &Path) -> anyhow::Result<u32> {
    MapInfo::from_pin(path)
        .map(|info| info.id())
        .with_context(|| format!("virtax has no map at {}", path.display()))
}

impl Programs {
    /// Loads the programs over the maps of the virtax that runs here. A map
    /// that is missing or laid out otherwise ends the load: nothing is made
    /// in virtax's name, and nothing is attached.
    pub fn load(role: Role) -> anyhow::Result<Self> {
        let theirs = Path::new(theirs::PIN_DIRECTORY);
        let ours = Path::new(PINS);
        std::fs::create_dir_all(ours)?;
        let (here, not_here): (&[&str], &[&str]) = match role {
            Role::Worker => (&ON_A_WORKER, &ON_AN_INGRESS),
            Role::Ingress => (&ON_AN_INGRESS, &ON_A_WORKER),
        };
        let mut over = Vec::new();
        let mut paths = Vec::new();
        for map in EVERYWHERE.iter().chain(here) {
            let path = theirs.join(map);
            over.push((path.clone(), map_id(&path)?));
            paths.push((*map, path));
        }
        paths.extend(OURS.iter().map(|map| (*map, ours.join(map))));
        let mut loader = EbpfLoader::new();
        // The programs of the other role are in the object, never attached
        // here: their maps are this project's own, stay empty, and are made
        // small, since the kernel sets aside the memory of a whole map.
        for map in not_here {
            let path = ours.join(map);
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error).with_context(|| format!("{} stays", path.display()));
                }
                _ => {}
            }
            loader.map_max_entries(map, 1);
            paths.push((*map, path));
        }
        if role == Role::Ingress {
            for map in A_WORKERS_OWN {
                loader.map_max_entries(map, 1);
            }
        }
        for (map, path) in &paths {
            loader.map_pin_path(map, path.as_path());
        }
        let ebpf = loader
            .load(OBJECT)
            .context("the programs do not load over the maps of this virtax")?;
        Ok(Self { ebpf, role, over })
    }

    /// Whether virtax has made its maps anew since, as a new release may:
    /// then the programs have to be loaded again.
    pub fn stale(&self) -> bool {
        self.over
            .iter()
            .any(|(path, id)| map_id(path).ok() != Some(*id))
    }

    /// Attaches this role's programs, before virtax's. One the agent before
    /// this one left is replaced in its place, so that no packet meets none.
    pub fn attach(&mut self, card: Option<&str>) -> anyhow::Result<()> {
        let hooks = match (self.role, card) {
            (Role::Worker, _) => vec![
                ("leave", crate::host::DEVICE, TcAttachType::Egress),
                ("enter", TUNNEL, TcAttachType::Ingress),
            ],
            (Role::Ingress, Some(card)) => vec![
                ("cross", TUNNEL, TcAttachType::Ingress),
                ("door", card, TcAttachType::Ingress),
            ],
            (Role::Ingress, None) => bail!("an ingress node needs its card"),
        };
        for (program, device, attach_type) in hooks {
            let index: u32 = std::fs::read_to_string(format!("/sys/class/net/{device}/ifindex"))
                .with_context(|| format!("there is no device {device}"))?
                .trim()
                .parse()?;
            self.hook(program, index, attach_type, &format!("link_{program}"))
                .with_context(|| format!("{program} is not attached to {device}"))?;
        }
        Ok(())
    }

    fn hook(
        &mut self,
        program: &str,
        index: u32,
        attach_type: TcAttachType,
        pin: &str,
    ) -> anyhow::Result<()> {
        let pin = Path::new(PINS).join(pin);
        let classifier: &mut SchedClassifier = self
            .ebpf
            .program_mut(program)
            .with_context(|| format!("no program {program}"))?
            .try_into()?;
        if classifier.fd().is_err() {
            classifier
                .load()
                .with_context(|| format!("the kernel does not take {program}"))?;
        }
        if let Some(link) = left_at(&pin, index, attach_type)? {
            let id = classifier.attach_to_link(SchedClassifierLink::try_from(link)?)?;
            // The pin holds the link; this handle on it is closed, no more.
            drop(classifier.take_link(id)?);
            return Ok(());
        }
        let order = LinkOrder::first();
        let id = classifier.attach(index, TcAttach::Tcx { attach_type, order })?;
        FdLink::try_from(classifier.take_link(id)?)?.pin(&pin)?;
        Ok(())
    }

    /// The tap of the machine at `machine`, while the machine is here.
    pub fn tap(&mut self, machine: Ipv4Addr) -> anyhow::Result<Option<u32>> {
        let net = match self
            .hash::<[u8; 4], theirs::Net>(names::NETS)?
            .get(&machine.octets(), 0)
        {
            Ok(net) => net,
            Err(aya::maps::MapError::KeyNotFound) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        Ok((net.kind == theirs::place::HERE).then_some(net.place))
    }

    /// The private address of the machine whose tap this is.
    pub fn at(&mut self, tap: u32) -> anyhow::Result<Option<Ipv4Addr>> {
        Ok(self
            .hash::<[u8; 4], theirs::Net>(names::NETS)?
            .iter()
            .filter_map(Result::ok)
            .find(|(_, net)| net.kind == theirs::place::HERE && net.place == tap)
            .map(|(address, _)| address.into()))
    }

    /// Has what comes out of `tap` wait in `queue`. From when this returns
    /// nothing the machine sends goes past it, whether an agent runs or not.
    pub fn hold(&mut self, tap: u32, queue: &Queue) -> anyhow::Result<()> {
        self.hook(
            "let_go",
            queue.out,
            TcAttachType::Ingress,
            &format!("let_go_{tap}"),
        )?;
        let mut waited = self.hash::<u32, u64>(name::WAITED)?;
        if waited.get(&queue.into, 0).is_err() {
            waited.insert(&queue.into, &0, 0)?;
        }
        let mut joined = self.hash::<u32, u32>(name::JOINED)?;
        joined.insert(&queue.out, &tap, 0)?;
        joined.insert(&tap, &queue.into, 0)?;
        self.hook("hold", tap, TcAttachType::Ingress, &format!("hold_{tap}"))
    }

    /// Forgets a tap that is gone, or whose machine is not kept any more.
    pub fn stop_holding(&mut self, tap: u32, queue: &Queue) -> anyhow::Result<()> {
        for pin in [format!("hold_{tap}"), format!("let_go_{tap}")] {
            let _ = std::fs::remove_file(Path::new(PINS).join(pin));
        }
        let mut joined = self.hash::<u32, u32>(name::JOINED)?;
        for index in [tap, queue.out] {
            unless_gone(joined.remove(&index))?;
        }
        unless_gone(self.hash::<u32, u64>(name::WAITED)?.remove(&queue.into))
    }

    /// Has what comes out of the queue for machines that are away go the way of
    /// what comes from the outside.
    pub fn bring_again(&mut self, queue: &Queue) -> anyhow::Result<()> {
        self.hook("again", queue.out, TcAttachType::Ingress, "link_again")
    }

    /// Notes connections that were open before their machine was held here.
    pub fn note_talks(&mut self, flows: &[FlowKey]) -> anyhow::Result<()> {
        let mut talks = self.hash::<FlowKey, Talk>(name::TALKS)?;
        let talk = Talk {
            last: monotonic(),
            ..Talk::default()
        };
        for flow in flows {
            match talks.insert(flow, &talk, NEW) {
                Err(MapError::SyscallError(error))
                    if error.io_error.kind() == ErrorKind::AlreadyExists => {}
                noted => noted?,
            }
        }
        Ok(())
    }

    /// Notes connections as opened by a machine that opened them elsewhere.
    pub fn note_opened(&mut self, flows: &[FlowKey]) -> anyhow::Result<()> {
        let mut opened = self.hash::<FlowKey, u64>(names::OPENED)?;
        for flow in flows {
            opened.insert(flow, &monotonic(), 0)?;
        }
        Ok(())
    }

    fn hash<K: Pod, V: Pod>(&mut self, map: &str) -> anyhow::Result<HashMap<&mut MapData, K, V>> {
        let map = self
            .ebpf
            .map_mut(map)
            .with_context(|| format!("no map {map}"))?;
        Ok(HashMap::try_from(map)?)
    }

    pub fn network(&self) -> anyhow::Result<theirs::Config> {
        let map = self.ebpf.map(names::CONFIG).context("no configuration")?;
        Ok(Array::<_, theirs::Config>::try_from(map)?.get(&0, 0)?)
    }

    pub fn set_node(&mut self, node: Node) -> anyhow::Result<()> {
        let map = self.ebpf.map_mut(name::NODE).context("no node map")?;
        Ok(Array::<_, Node>::try_from(map)?.set(0, &node, 0)?)
    }

    /// Makes the machines' entries these and no others.
    pub fn set_machines(
        &mut self,
        wanted: &std::collections::BTreeMap<Ipv4Addr, Owned>,
    ) -> anyhow::Result<()> {
        settle(self.hash(name::MACHINES)?, wanted)
    }

    /// Makes the addresses' entries these and no others.
    pub fn set_addresses(
        &mut self,
        wanted: &std::collections::BTreeMap<Ipv4Addr, Held>,
    ) -> anyhow::Result<()> {
        settle(self.hash(name::ADDRESSES)?, wanted)
    }

    /// Takes back what virtax ties to the worker a machine moved off. It
    /// sends the connections open at the move through that worker for up to
    /// an hour, since they left under its address; a machine's own address
    /// is on no worker, so they need none and must not end with it. They are
    /// noted as opened here, as virtax notes those the machine opens here.
    pub fn untie(&mut self, machines: impl Fn(Ipv4Addr) -> bool) -> anyhow::Result<usize> {
        let tied: Vec<FlowKey> = self
            .hash::<FlowKey, Left>(names::LEFT)?
            .keys()
            .filter_map(Result::ok)
            .filter(|flow| machines(flow.machine.into()))
            .collect();
        for flow in &tied {
            self.hash::<FlowKey, u64>(names::OPENED)?
                .insert(flow, &monotonic(), 0)?;
            unless_gone(self.hash::<FlowKey, Left>(names::LEFT)?.remove(flow))?;
        }
        Ok(tied.len())
    }
}

/// A pinned map, for a look at all of it beside the agent's rounds.
fn pinned<K: Pod, V: Pod>(directory: &str, map: &str) -> anyhow::Result<HashMap<MapData, K, V>> {
    let path = Path::new(directory).join(map);
    let data = MapData::from_pin(&path)
        .with_context(|| format!("there is no map at {}", path.display()))?;
    Ok(HashMap::try_from(Map::LruHashMap(data))?)
}

/// The connections `machine` has opened, as virtax notes them. It is a look at
/// those of every machine here, and may take a while.
pub fn opened_by(machine: Ipv4Addr) -> anyhow::Result<Vec<FlowKey>> {
    let opened = pinned::<FlowKey, u64>(theirs::PIN_DIRECTORY, names::OPENED)?;
    Ok(opened
        .keys()
        .filter_map(Result::ok)
        .filter(|flow| flow.machine == machine.octets())
        .collect())
}

/// The connections of the machines kept here, and forgets those that ended.
pub fn look_at_talks() -> anyhow::Result<Looked> {
    let at = Instant::now();
    let mut talks = pinned::<FlowKey, Talk>(PINS, name::TALKS)?;
    let opened = pinned::<FlowKey, u64>(theirs::PIN_DIRECTORY, names::OPENED)?;
    let all = talks.iter().filter_map(Result::ok).collect();
    let (of, forget) = flows::chosen(all, monotonic(), |flow| opened.get(flow, 0).is_ok());
    for flow in forget {
        unless_gone(talks.remove(&flow))?;
    }
    Ok(Looked { at, of })
}

/// The link pinned at `pin`, when it is still one of this device's. One left
/// of a device that is gone, or of another that has its number now, is let go.
fn left_at(pin: &Path, index: u32, attach_type: TcAttachType) -> anyhow::Result<Option<FdLink>> {
    if !pin.exists() {
        return Ok(None);
    }
    let link = FdLink::from(PinnedLink::from_pin(pin)?);
    let program = link.info()?.program_id();
    let (_, attached) = SchedClassifier::query_tcx(index, attach_type)?;
    if attached.iter().any(|one| one.id() == program) {
        return Ok(Some(link));
    }
    std::fs::remove_file(pin)?;
    Ok(None)
}

fn settle<V: Pod + PartialEq>(
    mut map: HashMap<&mut MapData, [u8; 4], V>,
    wanted: &std::collections::BTreeMap<Ipv4Addr, V>,
) -> anyhow::Result<()> {
    let old: Vec<[u8; 4]> = map
        .keys()
        .filter_map(Result::ok)
        .filter(|key| !wanted.contains_key(&Ipv4Addr::from(*key)))
        .collect();
    for (address, value) in wanted {
        if map.get(&address.octets(), 0).ok().as_ref() != Some(value) {
            map.insert(&address.octets(), value, 0)?;
        }
    }
    for key in old {
        unless_gone(map.remove(&key))?;
    }
    Ok(())
}

/// An entry to be deleted that is not there is as good as deleted. The library
/// says so as the kernel does, and not with its own `KeyNotFound`.
fn unless_gone(deleted: Result<(), MapError>) -> anyhow::Result<()> {
    match deleted {
        Err(MapError::SyscallError(error)) if error.io_error.kind() == ErrorKind::NotFound => {
            Ok(())
        }
        deleted => Ok(deleted?),
    }
}

/// The kernel's monotonic clock, in nanoseconds, as the programs read it.
pub fn monotonic() -> u64 {
    // SAFETY: timespec is plain integers, for which zero is a valid value.
    let mut at: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: the clock is always there, and `at` lives through the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut at) };
    Duration::new(
        u64::try_from(at.tv_sec).unwrap_or_default(),
        u32::try_from(at.tv_nsec).unwrap_or_default(),
    )
    .as_nanos()
    .try_into()
    .unwrap_or(u64::MAX)
}

/// The counts the pinned programs keep, by what became of the packet.
pub fn counts() -> anyhow::Result<Vec<(&'static str, u64)>> {
    let data = MapData::from_pin(Path::new(PINS).join(name::COUNTS))
        .context("no agent has run on this node")?;
    let counts = PerCpuArray::<_, u64>::try_from(Map::PerCpuArray(data))?;
    (0..count::MOST)
        .filter(|what| !count::NAMES[*what as usize].is_empty())
        .map(|what| {
            let each = counts.get(&what, 0)?;
            Ok((count::NAMES[what as usize], each.iter().sum()))
        })
        .collect()
}

/// Takes every program and map of this project's off the node.
pub fn undo() -> anyhow::Result<()> {
    match std::fs::remove_dir_all(PINS) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use aya::sys::SyscallError;

    use super::*;

    fn failed(kind: ErrorKind) -> Result<(), MapError> {
        Err(MapError::SyscallError(SyscallError {
            call: "bpf_map_delete_elem",
            io_error: kind.into(),
        }))
    }

    #[test]
    fn an_entry_that_is_gone_already_is_deleted() {
        assert!(unless_gone(Ok(())).is_ok());
        assert!(unless_gone(failed(ErrorKind::NotFound)).is_ok());
        assert!(unless_gone(failed(ErrorKind::PermissionDenied)).is_err());
    }
}
