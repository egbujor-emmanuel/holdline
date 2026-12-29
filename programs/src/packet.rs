//! One address for another, with every checksum kept right, and nothing
//! remembered of the connection: ports are never touched.

use aya_ebpf::bindings::{BPF_F_MARK_MANGLED_0, BPF_F_PSEUDO_HDR};
use aya_ebpf::programs::TcContext;
use holdline_maps::Address;
use virtax_network_maps::{FlowKey, PortKey, protocol};

pub const ETHERNET: usize = 14;
const KIND: usize = 12;
const IPV4: [u8; 2] = [0x08, 0x00];
pub const ICMP: u8 = 1;
const FRAGMENT_OFFSET: u16 = 0x1fff;
const HEADER: usize = 20;
const WORD: u64 = 4;
const SYN: u8 = 0x02;
const ACK: u8 = 0x10;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Ipv4 {
    pub version_length: u8,
    pub service: u8,
    pub length: [u8; 2],
    pub identification: [u8; 2],
    pub fragment: [u8; 2],
    pub ttl: u8,
    pub protocol: u8,
    pub checksum: [u8; 2],
    pub source: Address,
    pub destination: Address,
}

#[derive(Clone, Copy)]
pub enum End {
    Source,
    Destination,
}

impl End {
    const fn at(self) -> usize {
        match self {
            Self::Source => 12,
            Self::Destination => 16,
        }
    }

    const fn other(self) -> Self {
        match self {
            Self::Source => Self::Destination,
            Self::Destination => Self::Source,
        }
    }
}

pub struct Packet {
    pub ip: Ipv4,
    /// Where the transport's header starts.
    pub start: usize,
}

impl Packet {
    pub fn read(ctx: &TcContext) -> Option<Self> {
        let kind: [u8; 2] = ctx.load(KIND).ok()?;
        if kind != IPV4 {
            return None;
        }
        let ip: Ipv4 = ctx.load(ETHERNET).ok()?;
        let header = usize::from(ip.version_length & 0x0f) * 4;
        if ip.version_length >> 4 != 4 || header < HEADER {
            return None;
        }
        Some(Self {
            ip,
            start: ETHERNET + header,
        })
    }

    /// Whether this is a later piece of a packet cut up, which has no ports.
    pub fn is_piece(&self) -> bool {
        u16::from_be_bytes(self.ip.fragment) & FRAGMENT_OFFSET != 0
    }

    /// The ports, source first, of a TCP or UDP packet that has them.
    pub fn ports(&self, ctx: &TcContext) -> Option<[[u8; 2]; 2]> {
        if self.is_piece() || !matches!(self.ip.protocol, protocol::TCP | protocol::UDP) {
            return None;
        }
        ctx.load(self.start).ok()
    }

    pub fn port_key(&self, ports: &[[u8; 2]; 2]) -> PortKey {
        PortKey {
            address: self.ip.destination,
            port: ports[1],
            protocol: self.ip.protocol,
            _pad: 0,
        }
    }

    /// The flow this packet, on its way to a machine, belongs to.
    pub fn flow_to(&self, ports: &[[u8; 2]; 2]) -> FlowKey {
        FlowKey {
            machine: self.ip.destination,
            caller: self.ip.source,
            machine_port: ports[1],
            caller_port: ports[0],
            protocol: self.ip.protocol,
            _pad: [0; 3],
        }
    }

    /// Whether this opens a TCP connection.
    pub fn opens(&self, ctx: &TcContext) -> bool {
        self.ip.protocol == protocol::TCP
            && !self.is_piece()
            && ctx
                .load::<u8>(self.start + 13)
                .is_ok_and(|flags| flags & (SYN | ACK) == SYN)
    }

    /// The type of an ICMP message.
    pub fn message(&self, ctx: &TcContext) -> Option<u8> {
        if self.ip.protocol != ICMP || self.is_piece() {
            return None;
        }
        ctx.load(self.start).ok()
    }

    /// Writes `to` in place of the address at `end`. An ICMP error quotes the
    /// packet it is about, sent the other way: there the same address stands
    /// at the other end, and is replaced too, or its receiver would not know
    /// its own connection.
    pub fn readdress(&self, ctx: &TcContext, end: End, to: Address) -> Result<(), ()> {
        let from = match end {
            End::Source => self.ip.source,
            End::Destination => self.ip.destination,
        };
        let (old, new) = (number(from), number(to));
        ctx.l3_csum_replace(ETHERNET + 10, old, new, WORD)
            .map_err(|_| ())?;
        if !self.is_piece() {
            let (checksum, mangled) = match self.ip.protocol {
                protocol::TCP => (16, 0),
                protocol::UDP => (6, u64::from(BPF_F_MARK_MANGLED_0)),
                _ => (0, 0),
            };
            if checksum != 0 {
                ctx.l4_csum_replace(
                    self.start + checksum,
                    old,
                    new,
                    u64::from(BPF_F_PSEUDO_HDR) | mangled | WORD,
                )
                .map_err(|_| ())?;
            }
        }
        ctx.store(ETHERNET + end.at(), &to, 0).map_err(|_| ())?;
        if self.message(ctx).is_some_and(is_error) {
            self.readdress_quoted(ctx, end.other(), from, to)?;
        }
        Ok(())
    }

    /// The quoted header's checksum takes up exactly what its address
    /// changed, so the ICMP message's own checksum stays right untouched.
    fn readdress_quoted(
        &self,
        ctx: &TcContext,
        end: End,
        from: Address,
        to: Address,
    ) -> Result<(), ()> {
        let quoted = self.start + 8;
        let Ok(address) = ctx.load::<Address>(quoted + end.at()) else {
            return Ok(());
        };
        if address != from {
            return Ok(());
        }
        ctx.l3_csum_replace(quoted + 10, number(from), number(to), WORD)
            .map_err(|_| ())?;
        ctx.store(quoted + end.at(), &to, 0).map_err(|_| ())
    }
}

const fn number(address: Address) -> u64 {
    u32::from_ne_bytes(address) as u64
}

/// Destination unreachable (with it "too big"), time exceeded, a bad header.
pub const fn is_error(message: u8) -> bool {
    matches!(message, 3 | 11 | 12)
}
