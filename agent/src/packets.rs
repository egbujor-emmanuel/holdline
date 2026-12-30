//! Tests that run the packet programs themselves in the kernel, on packets made
//! up here, over maps of their own. `cross` and `enter` take only what came
//! through a tunnel, which such a run has not: the trials are their test.

use std::path::{Path, PathBuf};

use aya::maps::{Array, HashMap, MapData, PerCpuArray};
use aya::programs::tc::SchedClassifier;
use aya::{Ebpf, EbpfLoader, Pod, TestRun, TestRunOptions};
use holdline_maps::{Held, MOST_WAITING, Owned, Talk, count, name};
use virtax_network_maps::{
    Block, Config, FlowKey, MOST_BLOCKS, MOST_NAME_SERVERS, Net, PortKey, Public, names, place,
};

use crate::programs::{OBJECT, OURS, loaded};

const PUBLIC: [u8; 4] = [203, 0, 113, 50];
const PRIVATE: [u8; 4] = [10, 96, 0, 2];
const NEIGHBOUR: [u8; 4] = [10, 96, 0, 3];
const FAR: [u8; 4] = [198, 51, 100, 7];
/// The device such a run has its packets on: the loopback.
const HERE: u32 = 1;
const QUEUE: u32 = 77;
const ELSEWHERE: u32 = u32::from_ne_bytes([10, 77, 0, 21]);

const NEXT: u32 = u32::MAX;
const SHOT: u32 = 2;
const REDIRECT: u32 = 7;

const TCP: u8 = 6;
const UDP: u8 = 17;
const ICMP: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const ACK: u8 = 16;

struct Pins(PathBuf);

impl Drop for Pins {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Bench {
    ebpf: Ebpf,
    _pins: Pins,
}

impl Bench {
    /// The programs over new maps, virtax's own among them, for the test `test`.
    fn new(test: &str) -> Self {
        let pins = Pins(Path::new("/sys/fs/bpf").join(format!("holdline-test-{test}")));
        let _ = std::fs::remove_dir_all(&pins.0);
        std::fs::create_dir_all(&pins.0).expect("a directory for the maps");
        let theirs = [
            names::CONFIG,
            names::NETS,
            names::UNDERLAYS,
            names::OPENED,
            names::LEFT,
            names::PUBLIC,
        ];
        let paths: Vec<(&str, PathBuf)> = OURS
            .into_iter()
            .chain(theirs)
            .map(|map| (map, pins.0.join(map)))
            .collect();
        let pinned = || {
            let mut loader = EbpfLoader::new();
            for (map, path) in &paths {
                loader.map_pin_path(map, path.as_path());
            }
            loader
        };
        // An earlier version had fewer counts.
        let earlier = pinned().map_max_entries(name::COUNTS, 3).load(OBJECT);
        drop(earlier.expect("the programs, as root"));
        let ebpf = loaded(&mut pinned(), &pins.0).expect("the programs over the maps left there");
        let mut bench = Self { ebpf, _pins: pins };
        let config = Config {
            gateway: [10, 96, 0, 1],
            mask: [255, 255, 0, 0],
            this: [10, 77, 0, 20],
            underlay: [10, 77, 0, 20],
            tunnel: HERE,
            device: HERE,
            mtu: 1400,
            servers: 0,
            flags: 0,
            name_servers: [[0; 4]; MOST_NAME_SERVERS],
        };
        let map = bench.ebpf.map_mut(names::CONFIG).expect("the map");
        Array::<_, Config>::try_from(map)
            .and_then(|mut map| map.set(0, &config, 0))
            .expect("configured");
        bench
    }

    fn map<K: Pod, V: Pod>(&mut self, map: &str) -> HashMap<&mut MapData, K, V> {
        let map = self.ebpf.map_mut(map).expect("the map");
        HashMap::try_from(map).expect("a map of these")
    }

    fn put<K: Pod, V: Pod>(&mut self, map: &str, key: K, value: V) {
        self.map(map).insert(&key, &value, 0).expect("written");
    }

    fn places(&mut self, machine: [u8; 4], place: u32, kind: u8) {
        let net = Net {
            network: 1,
            at: 0,
            place,
            kind,
            moved: 0,
            _pad: [0; 2],
        };
        self.put(names::NETS, machine, net);
    }

    /// An ingress node that knows of the address, whose machine is elsewhere.
    fn at_the_door(test: &str, away: u32) -> Self {
        let mut bench = Self::new(test);
        let held = Held {
            machine: PRIVATE,
            away,
            until: 0,
        };
        bench.put(name::ADDRESSES, PUBLIC, held);
        bench.places(PRIVATE, ELSEWHERE, place::THERE);
        bench
    }

    /// A worker with a kept machine at the only tap there is, and its neighbour
    /// at another.
    fn at_the_tap(test: &str, room: u32, waiting: u32) -> Self {
        let mut bench = Self::new(test);
        bench.places(PRIVATE, HERE, place::HERE);
        bench.places(NEIGHBOUR, HERE + 1, place::HERE);
        bench.put(name::JOINED, HERE, QUEUE);
        bench.put(name::WAITED, QUEUE, 0_u64);
        bench.put(name::WAITING, QUEUE, waiting);
        for machine in [PRIVATE, NEIGHBOUR] {
            bench.put(name::ROOM, machine, room);
        }
        bench
    }

    /// What becomes of a packet, and how it looks then.
    fn run(&mut self, program: &str, packet: &[u8]) -> (u32, Vec<u8>) {
        let program: &mut SchedClassifier = self
            .ebpf
            .program_mut(program)
            .expect("the program")
            .try_into()
            .expect("a classifier");
        if program.fd().is_err() {
            program.load().expect("the kernel takes it");
        }
        let mut out = vec![0; packet.len() + 64];
        let mut options = TestRunOptions::new();
        options.data_in = Some(packet);
        options.data_out = Some(&mut out);
        let ran = program.test_run(options).expect("run");
        out.truncate(ran.data_size_out as usize);
        (ran.return_value, out)
    }

    fn counted(&self, what: u32) -> u64 {
        let map = self.ebpf.map(name::COUNTS).expect("the map");
        let counts = PerCpuArray::<_, u64>::try_from(map).expect("counts");
        counts.get(&what, 0).expect("a count").iter().sum()
    }

    fn noted(&mut self) -> Vec<FlowKey> {
        let talks = self.map::<FlowKey, Talk>(name::TALKS);
        talks.keys().map(|flow| flow.expect("a flow")).collect()
    }
}

/// The internet checksum over `parts`, each but the last of an even length.
/// Over what has its own in place it is zero.
fn sum(parts: &[&[u8]]) -> u16 {
    let words = parts.iter().flat_map(|part| part.chunks(2));
    let sum: u32 = words
        .map(|word| u32::from(u16::from_be_bytes([word[0], *word.get(1).unwrap_or(&0)])))
        .sum();
    let folded = (sum & 0xffff) + (sum >> 16);
    !u16::try_from((folded & 0xffff) + (folded >> 16)).expect("folded")
}

fn ip(protocol: u8, source: [u8; 4], destination: [u8; 4], inside: &[u8]) -> Vec<u8> {
    let length = u16::try_from(20 + inside.len()).expect("a short packet");
    let mut ip = vec![0x45, 0];
    ip.extend(length.to_be_bytes());
    ip.extend([0, 9, 0x40, 0, 64, protocol, 0, 0]);
    ip.extend(source);
    ip.extend(destination);
    let checksum = sum(&[&ip]);
    ip[10..12].copy_from_slice(&checksum.to_be_bytes());
    ip.extend(inside);
    ip
}

/// What the checksum of TCP and UDP covers of the IP header.
fn beside(ip: &[u8]) -> Vec<u8> {
    let length = u16::try_from(ip.len() - 20).expect("a short packet");
    [&ip[12..20], &[0, ip[9]], &length.to_be_bytes()].concat()
}

fn segment(
    source: ([u8; 4], u16),
    destination: ([u8; 4], u16),
    protocol: u8,
    flags: u8,
) -> Vec<u8> {
    let mut inside = [source.1.to_be_bytes(), destination.1.to_be_bytes()].concat();
    let at = if protocol == TCP {
        inside.extend([0, 0, 0, 1, 0, 0, 0, 2, 5 << 4, flags, 4, 0, 0, 0, 0, 0]);
        16
    } else {
        inside.extend([0, 13, 0, 0]);
        6
    };
    inside.extend(b"hello");
    let mut whole = ip(protocol, source.0, destination.0, &inside);
    let checksum = sum(&[&beside(&whole), &whole[20..]]);
    whole[20 + at..22 + at].copy_from_slice(&checksum.to_be_bytes());
    whole
}

fn framed(ip: &[u8]) -> Vec<u8> {
    [&[2, 0, 0, 0, 0, 9, 2, 0, 0, 0, 0, 8, 8, 0], ip].concat()
}

fn flow(machine: [u8; 4], port: u16) -> FlowKey {
    FlowKey {
        machine,
        caller: FAR,
        machine_port: port.to_be_bytes(),
        caller_port: 443_u16.to_be_bytes(),
        protocol: TCP,
        _pad: [0; 3],
    }
}

fn is_right(ip: &[u8]) -> bool {
    sum(&[&ip[..20]]) == 0 && sum(&[&beside(ip), &ip[20..]]) == 0
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn what_comes_for_the_address_goes_to_the_machine_with_every_checksum_right() {
    let mut bench = Bench::at_the_door("door", 0);
    for protocol in [TCP, UDP] {
        let sent = segment((FAR, 443), (PUBLIC, 45_678), protocol, ACK);
        assert!(is_right(&sent), "the test's own packet");
        let (becomes, out) = bench.run("door", &framed(&sent));
        assert_eq!(becomes, REDIRECT);
        let (hardware, ip) = out.split_at(14);
        assert_eq!(hardware[..6], [2, 0, 10, 96, 0, 2], "the machine's own");
        assert_eq!((&ip[12..16], &ip[16..20]), (&FAR[..], &PRIVATE[..]));
        assert_eq!(ip[20..24], sent[20..24], "no port is touched");
        assert!(is_right(ip), "protocol {protocol}: {ip:?}");
    }
    assert_eq!(bench.counted(count::ARRIVED), 2);
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn an_error_names_the_machines_address_in_what_it_quotes_as_well() {
    let mut bench = Bench::at_the_door("error", 0);
    let quoted = segment((PUBLIC, 45_678), (FAR, 443), TCP, ACK);
    // "Too big", with the size that fits, about the first 28 bytes.
    let mut error = [&[3, 4, 0, 0, 0, 0, 4, 176], &quoted[..28]].concat();
    let checksum = sum(&[&error]);
    error[2..4].copy_from_slice(&checksum.to_be_bytes());
    let router = [192, 0, 2, 1];
    let (becomes, out) = bench.run("door", &framed(&ip(ICMP, router, PUBLIC, &error)));
    assert_eq!(becomes, REDIRECT);
    let ip = &out[14..];
    assert_eq!(ip[16..20], PRIVATE);
    let inner = &ip[28..];
    assert_eq!(inner[12..16], PRIVATE, "or the machine does not know it");
    assert_eq!(sum(&[&ip[..20]]), 0);
    assert_eq!(sum(&[&ip[20..]]), 0, "the message's own checksum");
    assert_eq!(sum(&[&inner[..20]]), 0, "the quoted header's");
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn a_stranger_opens_nothing_and_a_public_port_stays_virtaxs() {
    let mut bench = Bench::at_the_door("stranger", 0);
    let opening = framed(&segment((FAR, 5000), (PUBLIC, 22), TCP, SYN));
    assert_eq!(bench.run("door", &opening).0, SHOT);
    assert_eq!(bench.counted(count::NOT_ASKED_FOR), 1);
    let port = PortKey {
        address: PUBLIC,
        port: 22_u16.to_be_bytes(),
        protocol: TCP,
        _pad: 0,
    };
    let public = Public {
        address: PRIVATE,
        port: 22_u16.to_be_bytes(),
        everyone: 1,
        count: 0,
        from: [Block {
            address: [0; 4],
            mask: [0; 4],
        }; MOST_BLOCKS],
    };
    bench.put(names::PUBLIC, port, public);
    assert_eq!(bench.run("door", &opening), (NEXT, opening.clone()));
    let other = framed(&segment((FAR, 5000), ([203, 0, 113, 51], 22), TCP, SYN));
    assert_eq!(bench.run("door", &other), (NEXT, other.clone()));
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn what_a_machine_sends_leaves_only_under_an_address_that_a_node_carries() {
    let mut bench = Bench::new("leave");
    let sent = framed(&segment((PRIVATE, 45_678), (FAR, 443), TCP, ACK));
    assert_eq!(bench.run("leave", &sent).0, SHOT);
    assert_eq!(bench.counted(count::NOT_OWNED), 1);
    let other = [&[0; 12][..], &[0x86, 0xdd], &[0; 60]].concat();
    assert_eq!(bench.run("leave", &other).0, SHOT);
    assert_eq!(
        bench.counted(count::NOT_OWNED),
        1,
        "that was none of the machines'"
    );
    let owned = |carrier| Owned {
        public: PUBLIC,
        carrier,
        kept: 0,
        tap: 0,
    };
    bench.put(name::MACHINES, PRIVATE, owned([0; 4]));
    assert_eq!(bench.run("leave", &sent).0, SHOT);
    assert_eq!(bench.counted(count::NO_CARRIER), 1);
    bench.put(name::MACHINES, PRIVATE, owned([10, 77, 0, 30]));
    assert_eq!(bench.run("leave", &sent).0, REDIRECT);
    assert_eq!(bench.counted(count::LEFT), 1);
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn a_new_machine_at_a_private_address_does_not_send_under_the_one_before() {
    let mut bench = Bench::new("another");
    let sent = framed(&segment((PRIVATE, 45_678), (FAR, 443), TCP, ACK));
    let owned = |tap| Owned {
        public: PUBLIC,
        carrier: [10, 77, 0, 30],
        kept: 0,
        tap,
    };
    bench.places(PRIVATE, HERE, place::HERE);
    bench.put(name::MACHINES, PRIVATE, owned(HERE));
    assert_eq!(bench.run("leave", &sent).0, REDIRECT, "its own tap");
    bench.put(name::MACHINES, PRIVATE, owned(HERE + 1));
    assert_eq!(bench.run("leave", &sent).0, SHOT, "that was another's tap");
    assert_eq!(bench.counted(count::NOT_OWNED), 1);
    bench.put(name::MACHINES, PRIVATE, owned(0));
    assert_eq!(bench.run("leave", &sent).0, REDIRECT, "it has just come");
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn a_kept_machine_says_nothing_from_a_tap_without_a_queue() {
    let mut bench = Bench::new("bare");
    let sent = framed(&segment((PRIVATE, 45_678), (FAR, 443), TCP, ACK));
    let owned = |kept| Owned {
        public: PUBLIC,
        carrier: [10, 77, 0, 30],
        kept,
        tap: 0,
    };
    bench.places(PRIVATE, HERE, place::HERE);
    bench.put(name::MACHINES, PRIVATE, owned(1));
    assert_eq!(bench.run("leave", &sent).0, SHOT);
    assert_eq!(bench.counted(count::NOT_HELD), 1);
    bench.put(name::MACHINES, PRIVATE, owned(0));
    assert_eq!(bench.run("leave", &sent).0, REDIRECT, "it need not be held");
    bench.put(name::MACHINES, PRIVATE, owned(1));
    bench.put(name::JOINED, HERE, QUEUE);
    assert_eq!(bench.run("leave", &sent).0, REDIRECT, "it was held");
    assert_eq!(bench.counted(count::NOT_HELD), 1);
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn a_kept_machines_connections_are_noted_and_what_it_says_for_another_is_not() {
    let mut bench = Bench::at_the_tap("noted", 2, 0);
    let mut says = |source, port, flags| {
        let packet = framed(&segment((source, port), (FAR, 443), TCP, flags));
        assert_eq!(
            bench.run("hold", &packet).0,
            REDIRECT,
            "it waits, whatever it is"
        );
        bench.noted()
    };
    assert!(
        says(PRIVATE, 1, ACK).is_empty(),
        "it is of no connection seen opened"
    );
    assert_eq!(says(PRIVATE, 1, SYN), [flow(PRIVATE, 1)]);
    assert_eq!(says(NEIGHBOUR, 2, SYN), [flow(PRIVATE, 1)]);
    assert_eq!(says(PRIVATE, 3, SYN).len(), 2);
    assert_eq!(says(PRIVATE, 4, SYN).len(), 2, "its share is used up");
    assert_eq!(says(PRIVATE, 3, RST).len(), 2);
    let ended = bench
        .map::<FlowKey, Talk>(name::TALKS)
        .get(&flow(PRIVATE, 3), 0)
        .expect("the connection")
        .ended;
    assert!(holdline_maps::ending::is_over(ended));
    assert_eq!(bench.counted(count::NOT_NOTED), 1);
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn no_more_wait_than_there_are_places_and_nothing_goes_past() {
    let mut bench = Bench::at_the_tap("places", 9, MOST_WAITING - 1);
    let packet = framed(&segment((PRIVATE, 1), (FAR, 443), TCP, ACK));
    assert_eq!(bench.run("hold", &packet).0, REDIRECT);
    assert_eq!(bench.run("hold", &packet).0, SHOT);
    assert_eq!(bench.counted(count::TOO_MANY), 1);
    let waited = bench.map::<u32, u64>(name::WAITED).get(&QUEUE, 0);
    assert!(
        waited.expect("the queue") > 0,
        "the agent sees that one waits"
    );
}

#[test]
#[ignore = "loads packet programs: run as root with --include-ignored"]
fn for_a_machine_that_is_away_only_what_is_of_its_connections_is_kept() {
    let mut bench = Bench::at_the_door("away", 1);
    let node = holdline_maps::Node {
        card: HERE,
        hardware: [0; 6],
        _pad: [0; 2],
        queue: HERE,
    };
    let map = bench.ebpf.map_mut(name::NODE).expect("the map");
    Array::<_, holdline_maps::Node>::try_from(map)
        .and_then(|mut map| map.set(0, &node, 0))
        .expect("a node with a queue");
    bench.put(name::TALKS, flow(PRIVATE, 45_678), Talk::default());
    let mut says = |port| {
        let packet = framed(&segment((FAR, 443), (PUBLIC, port), TCP, ACK));
        assert_eq!(
            bench.run("door", &packet).0,
            REDIRECT,
            "it goes on all the same"
        );
        bench.counted(count::AWAY)
    };
    assert_eq!(says(9), 0, "a stranger's");
    assert_eq!(says(45_678), 1);
}
