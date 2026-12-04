//! IPv6 for the active Ethernet link. One link-local and one preferred address,
//! duplicate detection, router discovery and a persistent manual override.
use crate::netstack;
use core::net::Ipv6Addr;
use smoltcp::{
    iface::Interface,
    phy::ChecksumCapabilities,
    time::Instant,
    wire::{
        EthernetAddress, HardwareAddress, IPV6_LINK_LOCAL_ALL_NODES, IPV6_LINK_LOCAL_ALL_ROUTERS,
        Icmpv6Packet, Icmpv6Repr, IpCidr, IpProtocol, Ipv6Cidr, Ipv6Packet, Ipv6Repr,
        NdiscPrefixInfoFlags, NdiscPrefixInformation, NdiscRepr,
    },
};

type Address = [u8; 16];
const RECORD: &[u8] = b"ipv6.conf";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Config {
    Auto,
    Static {
        address: Address,
        prefix: u8,
        gateway: Option<Address>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub config: Config,
    pub link_local: Option<Address>,
    pub address: Option<Address>,
    pub prefix: u8,
    pub gateway: Option<Address>,
}
const EMPTY: Snapshot = Snapshot {
    config: Config::Auto,
    link_local: None,
    address: None,
    prefix: 0,
    gateway: None,
};

fn usable(ip: Ipv6Addr) -> bool {
    !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() && ip.to_ipv4_mapped().is_none()
}

impl Config {
    fn validate(self) -> bool {
        let Self::Static {
            address,
            prefix,
            gateway,
        } = self
        else {
            return true;
        };
        let ip = Ipv6Addr::from(address);
        if prefix > 128 || !usable(ip) || ip.is_unicast_link_local() {
            return false;
        }
        gateway.is_none_or(|g| {
            let router = Ipv6Addr::from(g);
            usable(router)
                && router != ip
                && (router.is_unicast_link_local()
                    || Ipv6Cidr::new(ip, prefix).contains_addr(&router))
        })
    }
    fn encode(self) -> [u8; 38] {
        let mut record = [0; 38];
        record[..4].copy_from_slice(b"IV61");
        if let Self::Static {
            address,
            prefix,
            gateway,
        } = self
        {
            record[4] = 1;
            record[5] = prefix;
            record[6..22].copy_from_slice(&address);
            record[22..].copy_from_slice(&gateway.unwrap_or_default());
        }
        record
    }
    fn decode(record: &[u8]) -> Option<Self> {
        if record.len() != 38 || &record[..4] != b"IV61" {
            return None;
        }
        let config = match record[4] {
            0 if record[5..].iter().all(|b| *b == 0) => Self::Auto,
            1 => {
                let gateway = Address::try_from(&record[22..]).ok()?;
                Self::Static {
                    address: record[6..22].try_into().ok()?,
                    prefix: record[5],
                    gateway: (gateway != [0; 16]).then_some(gateway),
                }
            }
            _ => return None,
        };
        config.validate().then_some(config)
    }
}

pub fn snapshot() -> Snapshot {
    netstack::observe(|s| s.ipv6.state).unwrap_or(EMPTY)
}
pub fn restore() {
    let config = crate::vfs::network_preference(RECORD)
        .ok()
        .and_then(|v| Config::decode(&v))
        .unwrap_or(Config::Auto);
    netstack::with_stack(|stack| stack.ipv6.configure(&mut stack.iface, config));
}
pub fn apply(config: Config) -> Result<(), &'static str> {
    if !config.validate() {
        return Err("ipv6");
    }
    if crate::desktop_network::snapshot().mac.is_none() {
        return Err("offline");
    }
    crate::vfs::set_network_preference(RECORD, &config.encode()).map_err(|_| "storage")?;
    netstack::with_stack(|s| s.ipv6.configure(&mut s.iface, config)).ok_or("offline")
}

#[derive(Clone, Copy)]
enum Message {
    Advert {
        lifetime: u64,
        prefix: Option<NdiscPrefixInformation>,
    },
    Claim(Ipv6Addr),
}
#[derive(Clone, Copy)]
pub(crate) struct Event {
    mac: [u8; 6],
    source: Ipv6Addr,
    destination: Ipv6Addr,
    message: Message,
}

/// Only direct, checksum-valid Neighbor Discovery with a link-scoped hop limit.
pub(crate) fn inspect(frame: &[u8]) -> Option<Event> {
    if frame.get(12..14)? != [0x86, 0xdd] {
        return None;
    }
    let ip = Ipv6Packet::new_checked(frame.get(14..)?).ok()?;
    if ip.version() != 6 || ip.hop_limit() != 255 || ip.next_header() != IpProtocol::Icmpv6 {
        return None;
    }
    if !matches!(ip.payload().first(), Some(134..=136)) {
        return None;
    }
    let packet = Icmpv6Packet::new_checked(ip.payload()).ok()?;
    if packet.msg_code() != 0 {
        return None;
    }
    let source = ip.src_addr();
    let destination = ip.dst_addr();
    let message = match Icmpv6Repr::parse(
        &source,
        &destination,
        &packet,
        &ChecksumCapabilities::default(),
    )
    .ok()?
    {
        Icmpv6Repr::Ndisc(NdiscRepr::RouterAdvert {
            router_lifetime,
            prefix_info,
            ..
        }) if source.is_unicast_link_local() => Message::Advert {
            lifetime: router_lifetime.total_millis(),
            prefix: prefix_info,
        },
        Icmpv6Repr::Ndisc(NdiscRepr::NeighborAdvert { target_addr, .. })
            if usable(source) && usable(target_addr) =>
        {
            Message::Claim(target_addr)
        }
        Icmpv6Repr::Ndisc(NdiscRepr::NeighborSolicit {
            target_addr,
            lladdr: None,
        }) if source.is_unspecified()
            && usable(target_addr)
            && destination == solicited(target_addr) =>
        {
            Message::Claim(target_addr)
        }
        _ => return None,
    };
    let mac = frame.get(6..12)?.try_into().ok()?;
    Some(Event {
        mac,
        source,
        destination,
        message,
    })
}

pub(crate) fn accepts(frame: &[u8], active: [Option<Address>; 2]) -> bool {
    if frame.get(12..14) != Some(&[0x86, 0xdd]) {
        return true;
    }
    let Some(dst) = frame
        .get(38..54)
        .and_then(|d| Address::try_from(d).ok())
        .map(Ipv6Addr::from)
    else {
        return false;
    };
    dst == IPV6_LINK_LOCAL_ALL_NODES
        || active
            .into_iter()
            .flatten()
            .any(|a| dst.octets() == a || dst == solicited(a.into()))
}

fn solicited(ip: Ipv6Addr) -> Ipv6Addr {
    let a = ip.octets();
    Ipv6Addr::from([
        0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0xff, a[13], a[14], a[15],
    ])
}
fn with_iid(mut prefix: Address, mac: [u8; 6]) -> Ipv6Addr {
    prefix[8..].copy_from_slice(&[
        mac[0] ^ 2,
        mac[1],
        mac[2],
        0xff,
        0xfe,
        mac[3],
        mac[4],
        mac[5],
    ]);
    prefix.into()
}

pub(crate) struct Runtime {
    state: Snapshot,
    mac: [u8; 6],
    local: Ipv6Addr,
    candidate: Option<(Ipv6Addr, u8)>,
    dad_until: Option<u64>,
    rejected: Option<Ipv6Addr>,
    solicitations: u8,
    solicit_at: u64,
    candidate_until: u64,
    address_until: u64,
    route_until: u64,
}
impl Runtime {
    pub fn active_addresses(&self) -> [Option<Address>; 2] {
        [self.state.link_local, self.state.address]
    }
    pub fn new(mac: [u8; 6]) -> Self {
        let local = with_iid(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0).octets(), mac);
        Self {
            state: EMPTY,
            mac,
            local,
            candidate: Some((local, 64)),
            dad_until: None,
            rejected: None,
            solicitations: 0,
            solicit_at: 0,
            candidate_until: u64::MAX,
            address_until: u64::MAX,
            route_until: u64::MAX,
        }
    }
    pub fn restart(&mut self, mac: [u8; 6]) {
        let config = self.state.config;
        *self = Self::new(mac);
        self.state.config = config;
    }
    fn configure(&mut self, iface: &mut Interface, config: Config) {
        self.state.config = config;
        self.state.address = None;
        self.state.prefix = 0;
        self.state.gateway = None;
        self.solicitations = 0;
        self.solicit_at = 0;
        self.dad_until = None;
        self.rejected = None;
        self.candidate_until = u64::MAX;
        self.address_until = u64::MAX;
        self.route_until = u64::MAX;
        self.candidate = if self.state.link_local.is_none() {
            Some((self.local, 64))
        } else {
            None
        };
        self.install(iface);
    }
    fn install(&self, iface: &mut Interface) {
        iface.update_ip_addrs(|ips| {
            ips.retain(|ip| !matches!(ip, IpCidr::Ipv6(_)));
            if let Some(ip) = self.state.link_local {
                let _ = ips.push(Ipv6Cidr::new(ip.into(), 64).into());
            }
            if let Some(ip) = self.state.address {
                let _ = ips.push(Ipv6Cidr::new(ip.into(), self.state.prefix).into());
            }
        });
        iface.routes_mut().remove_default_ipv6_route();
        if let Some(router) = self.state.gateway {
            let _ = iface.routes_mut().add_default_ipv6_route(router.into());
        }
    }
    fn send(&self, source: Ipv6Addr, destination: Ipv6Addr, message: NdiscRepr) -> bool {
        let repr = Icmpv6Repr::Ndisc(message);
        let size = repr.buffer_len();
        let mut frame = [0u8; 96];
        let group = destination.octets();
        frame[..6].copy_from_slice(&[0x33, 0x33, group[12], group[13], group[14], group[15]]);
        frame[6..12].copy_from_slice(&self.mac);
        frame[12..14].copy_from_slice(&[0x86, 0xdd]);
        Ipv6Repr {
            src_addr: source,
            dst_addr: destination,
            next_header: IpProtocol::Icmpv6,
            hop_limit: 255,
            payload_len: size,
        }
        .emit(&mut Ipv6Packet::new_unchecked(&mut frame[14..54]));
        repr.emit(
            &source,
            &destination,
            &mut Icmpv6Packet::new_unchecked(&mut frame[54..54 + size]),
            &ChecksumCapabilities::default(),
        );
        crate::net::send(&frame[..54 + size]).is_ok()
    }
    pub fn tick(&mut self, iface: &mut Interface, timestamp: Instant) {
        let now = timestamp.total_millis() as u64;
        if now >= self.address_until {
            self.address_until = u64::MAX;
            self.state.address = None;
            self.state.prefix = 0;
            self.install(iface);
        }
        if now >= self.candidate_until {
            self.candidate_until = u64::MAX;
            self.candidate = None;
            self.dad_until = None;
        }
        if now >= self.route_until {
            self.route_until = u64::MAX;
            self.state.gateway = None;
            self.solicitations = 0;
            self.solicit_at = now;
            self.install(iface);
        }
        if let Some((ip, prefix)) = self.candidate {
            if let Some(end) = self.dad_until {
                if now >= end {
                    self.candidate = None;
                    self.dad_until = None;
                    if ip == self.local {
                        self.state.link_local = Some(ip.octets());
                    } else {
                        self.address_until = self.candidate_until;
                        self.candidate_until = u64::MAX;
                        self.state.address = Some(ip.octets());
                        self.state.prefix = prefix;
                        if let Config::Static { gateway, .. } = self.state.config {
                            self.state.gateway = gateway;
                        }
                    }
                    self.install(iface);
                }
            } else if self.send(
                Ipv6Addr::UNSPECIFIED,
                solicited(ip),
                NdiscRepr::NeighborSolicit {
                    target_addr: ip,
                    lladdr: None,
                },
            ) {
                self.dad_until = Some(now + 1000);
            }
            return;
        }
        if self.state.link_local.is_none() {
            return;
        }
        match self.state.config {
            Config::Static {
                address, prefix, ..
            } if self.state.address.is_none() && self.rejected != Some(address.into()) => {
                self.candidate = Some((address.into(), prefix))
            }
            Config::Auto if self.solicitations < 3 && now >= self.solicit_at => {
                let lladdr = Some(HardwareAddress::Ethernet(EthernetAddress(self.mac)).into());
                if self.send(
                    self.local,
                    IPV6_LINK_LOCAL_ALL_ROUTERS,
                    NdiscRepr::RouterSolicit { lladdr },
                ) {
                    self.solicitations += 1;
                    self.solicit_at = now + 4000;
                }
            }
            _ => (),
        }
    }
    pub fn receive(&mut self, iface: &mut Interface, event: Event, timestamp: Instant) {
        if event.mac == self.mac {
            return;
        }
        let now = timestamp.total_millis() as u64;
        match event.message {
            Message::Claim(ip)
                if self.candidate.is_some_and(|(s, _)| s == ip) && self.dad_until.is_some() =>
            {
                self.rejected = Some(ip);
                self.candidate = None;
                self.dad_until = None;
            }
            Message::Claim(ip)
                if event.source.is_unspecified()
                    && (self.state.link_local == Some(ip.octets())
                        || self.state.address == Some(ip.octets())) =>
            {
                let lladdr = Some(HardwareAddress::Ethernet(EthernetAddress(self.mac)).into());
                self.send(
                    ip,
                    IPV6_LINK_LOCAL_ALL_NODES,
                    NdiscRepr::NeighborAdvert {
                        flags: smoltcp::wire::NdiscNeighborFlags::OVERRIDE,
                        target_addr: ip,
                        lladdr,
                    },
                );
            }
            Message::Advert { lifetime, prefix }
                if self.state.config == Config::Auto
                    && self.state.link_local.is_some()
                    && (event.destination == IPV6_LINK_LOCAL_ALL_NODES
                        || event.destination == self.local) =>
            {
                if self
                    .state
                    .gateway
                    .is_some_and(|r| r != event.source.octets())
                {
                    return;
                }
                self.solicitations = 3;
                let gateway = (lifetime != 0).then_some(event.source.octets());
                self.route_until = if lifetime == 0 {
                    u64::MAX
                } else {
                    now + lifetime
                };
                if self.state.gateway != gateway {
                    self.state.gateway = gateway;
                    self.install(iface);
                }
                let Some(p) = prefix else {
                    return;
                };
                if !p.flags.contains(NdiscPrefixInfoFlags::ADDRCONF)
                    || p.prefix_len != 64
                    || p.prefix.is_unicast_link_local()
                    || !usable(p.prefix)
                    || p.preferred_lifetime > p.valid_lifetime
                {
                    return;
                }
                let ip = with_iid(p.prefix.octets(), self.mac);
                // A prefix may be autonomous without being advertised on-link.
                let cidr = if p.flags.contains(NdiscPrefixInfoFlags::ON_LINK) {
                    64
                } else {
                    128
                };
                if self.rejected == Some(ip) {
                    return;
                }
                if p.preferred_lifetime.total_millis() == 0
                    && self.state.address != Some(ip.octets())
                    && self.candidate.is_none_or(|(a, _)| a != ip)
                {
                    return;
                }
                let expires = now + p.preferred_lifetime.total_millis();
                if self.state.address == Some(ip.octets()) {
                    self.address_until = expires;
                    if self.state.prefix != cidr {
                        self.state.prefix = cidr;
                        self.install(iface);
                    }
                } else {
                    self.candidate_until = expires;
                    if self.candidate != Some((ip, cidr)) {
                        self.candidate = Some((ip, cidr));
                        self.dad_until = None;
                    }
                }
            }
            _ => (),
        }
    }
}
