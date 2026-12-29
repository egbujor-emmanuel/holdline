//! One address for another, with every checksum kept right, and nothing
//! remembered of the connection: ports are never touched.

use aya_ebpf::bindings::{BPF_F_MARK_MANGLED_0, BPF_F_PSEUDO_HDR};
use aya_ebpf::programs::TcContext;
use holdline_maps::{Address, Asked, asked, ending};
use virtax_network_maps::{FlowKey, PortKey, protocol};

pub const ETHERNET: usize = 14;
const KIND: usize = 12;
const IPV4: [u8; 2] = [0x08, 0x00];
pub const ICMP: u8 = 1;
const FRAGMENT_OFFSET: u16 = 0x1fff;
const MORE_FRAGMENTS: u16 = 0x2000;
const ECHO: u8 = 8;
pub const ECHO_REPLY: u8 = 0;
const HEADER: usize = 20;
const WORD: u64 = 4;
const FIN: u8 = 0x01;
const SYN: u8 = 0x02;
const RST: u8 = 0x04;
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
        Self::read_at(ctx, ETHERNET)
    }

    fn read_at(ctx: &TcContext, at: usize) -> Option<Self> {
        let ip: Ipv4 = ctx.load(at).ok()?;
        let header = usize::from(ip.version_length & 0x0f) * 4;
        if ip.version_length >> 4 != 4 || header < HEADER {
            return None;
        }
        Some(Self {
            ip,
            start: at + header,
        })
    }

    /// The packet an ICMP error is about: sent the other way, and cut short
    /// behind its ports.
    pub fn quoted(&self, ctx: &TcContext) -> Option<Self> {
        Self::read_at(ctx, self.start + 8)
    }

    /// Whether this is a later piece of a packet cut up, which has no ports.
    pub fn is_piece(&self) -> bool {
        u16::from_be_bytes(self.ip.fragment) & FRAGMENT_OFFSET != 0
    }

    /// Whether pieces of this packet follow.
    pub fn has_more(&self) -> bool {
        u16::from_be_bytes(self.ip.fragment) & MORE_FRAGMENTS != 0
    }

    /// The packet, on its way to a machine, that this is a piece of.
    pub fn piece(&self) -> Asked {
        Asked {
            machine: self.ip.destination,
            far: self.ip.source,
            id: self.ip.identification,
            what: asked::PIECE,
            protocol: self.ip.protocol,
        }
    }

    /// The ping a machine sends with this, if it is one.
    pub fn ping(&self, ctx: &TcContext) -> Option<Asked> {
        if self.message(ctx)? != ECHO {
            return None;
        }
        self.ping_between(ctx, self.ip.source, self.ip.destination)
    }

    /// The ping this answers, when it is an answer.
    pub fn answered_ping(&self, ctx: &TcContext) -> Option<Asked> {
        if self.message(ctx)? != ECHO_REPLY {
            return None;
        }
        self.ping_between(ctx, self.ip.destination, self.ip.source)
    }

    fn ping_between(&self, ctx: &TcContext, machine: Address, far: Address) -> Option<Asked> {
        Some(Asked {
            machine,
            far,
            id: ctx.load(self.start + 4).ok()?,
            what: asked::PING,
            protocol: ICMP,
        })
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

    /// The flow this packet, sent by a machine, belongs to.
    pub fn flow_from(&self, ports: &[[u8; 2]; 2]) -> FlowKey {
        FlowKey {
            machine: self.ip.source,
            caller: self.ip.destination,
            machine_port: ports[0],
            caller_port: ports[1],
            protocol: self.ip.protocol,
            _pad: [0; 3],
        }
    }

    pub fn is_udp(&self) -> bool {
        self.ip.protocol == protocol::UDP
    }

    fn flags(&self, ctx: &TcContext) -> Option<u8> {
        if self.ip.protocol != protocol::TCP || self.is_piece() {
            return None;
        }
        ctx.load(self.start + 13).ok()
    }

    /// Whether this opens a TCP connection.
    pub fn opens(&self, ctx: &TcContext) -> bool {
        self.flags(ctx)
            .is_some_and(|flags| flags & (SYN | ACK) == SYN)
    }

    /// Whether this says that its sender has no more to say.
    pub fn is_the_last(&self, ctx: &TcContext) -> bool {
        self.flags(ctx).is_some_and(|flags| flags & FIN != 0)
    }

    /// What this, sent by a machine, ends of the TCP connection it is of.
    pub fn ends(&self, ctx: &TcContext) -> u32 {
        match self.flags(ctx) {
            Some(flags) if flags & RST != 0 => ending::RESET,
            Some(flags) if flags & FIN != 0 => ending::BY_THE_MACHINE,
            _ => 0,
        }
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
