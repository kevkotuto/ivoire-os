//! One active Ethernet link, IPv4 lease or manual address, and a bounded DNS resolver.
use crate::netstack::{self, Stack};
use smoltcp::iface::{SocketHandle, SocketSet};
use smoltcp::socket::{dhcpv4, dns};
use smoltcp::wire::{DnsQueryType, IpAddress, IpCidr};

type Address = [u8; 4];
const DNS_RECORD: &[u8] = b"dhcp-dns";
const RECORD: &[u8] = b"ipv4.conf";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Config {
    Dhcp,
    Static {
        address: Address,
        prefix: u8,
        gateway: Option<Address>,
        dns: Option<Address>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub mac: Option<[u8; 6]>,
    pub config: Config,
    pub address: Option<Address>,
    pub prefix: u8,
    pub gateway: Option<Address>,
    pub dns: Option<Address>,
    pub dhcp_dns: Option<Address>,
}

const EMPTY: Snapshot = Snapshot {
    mac: None,
    config: Config::Dhcp,
    address: None,
    prefix: 0,
    gateway: None,
    dns: None,
    dhcp_dns: None,
};

impl Config {
    fn validate(self) -> Result<(), &'static str> {
        let Self::Static {
            address,
            prefix,
            gateway,
            dns,
        } = self
        else {
            return Ok(());
        };
        if prefix > 32 {
            return Err("prefix");
        }
        let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
        let host = !mask;
        let local = u32::from_be_bytes(address);
        let unicast = |a: Address| !matches!(a[0], 0 | 127 | 224..=255);
        let usable = |a: Address| {
            let n = u32::from_be_bytes(a) & host;
            unicast(a) && (prefix >= 31 || (n != 0 && n != host))
        };
        if !usable(address) {
            return Err("address");
        }
        if gateway.is_some_and(|g| {
            !usable(g) || g == address || (u32::from_be_bytes(g) ^ local) & mask != 0
        }) {
            return Err("gateway");
        }
        if dns.is_some_and(|d| {
            !unicast(d) || ((u32::from_be_bytes(d) ^ local) & mask == 0 && !usable(d))
        }) {
            return Err("dns");
        }
        Ok(())
    }

    fn encode(self) -> [u8; 18] {
        let mut record = [0; 18];
        record[..4].copy_from_slice(b"IVN1");
        if let Self::Static {
            address,
            prefix,
            gateway,
            dns,
        } = self
        {
            record[4] = 1;
            record[5] = prefix;
            record[6..10].copy_from_slice(&address);
            record[10..14].copy_from_slice(&gateway.unwrap_or_default());
            record[14..].copy_from_slice(&dns.unwrap_or_default());
        }
        record
    }

    fn decode(record: &[u8]) -> Option<Self> {
        if record.len() != 18 || &record[..4] != b"IVN1" {
            return None;
        }
        let addr =
            |slice: &[u8]| -> Option<Address> { slice.try_into().ok().filter(|a| *a != [0; 4]) };
        let config = match record[4] {
            0 if record[5..].iter().all(|b| *b == 0) => Self::Dhcp,
            1 => Self::Static {
                address: addr(&record[6..10])?,
                prefix: record[5],
                gateway: addr(&record[10..14]),
                dns: addr(&record[14..]),
            },
            _ => return None,
        };
        config.validate().ok().map(|_| config)
    }
}

pub(crate) struct Runtime {
    pub snapshot: Snapshot,
    pub dhcp: Option<SocketHandle>,
    resolver: SocketHandle,
    lease_dns: Option<Address>,
    pending: usize,
    epoch: u64,
}

fn resolver() -> dns::Socket<'static> {
    // The admission limit in resolve() keeps the owned slot vector from growing.
    dns::Socket::new(&[], (0..4).map(|_| None).collect::<alloc::vec::Vec<_>>())
}

impl Runtime {
    pub fn new(mac: [u8; 6], sockets: &mut SocketSet<'static>) -> Self {
        Self {
            snapshot: Snapshot {
                mac: Some(mac),
                ..EMPTY
            },
            dhcp: Some(sockets.add(dhcpv4::Socket::new())),
            resolver: sockets.add(resolver()),
            lease_dns: None,
            pending: 0,
            epoch: 0,
        }
    }
}

pub fn snapshot() -> Snapshot {
    netstack::observe(|s| s.network.snapshot).unwrap_or(EMPTY)
}

pub fn restore() {
    crate::net::restore_interface();
    let config = crate::vfs::network_preference(RECORD)
        .ok()
        .and_then(|bytes| Config::decode(&bytes))
        .unwrap_or(Config::Dhcp);
    let dhcp_dns = crate::vfs::network_preference(DNS_RECORD)
        .ok()
        .and_then(|b| Address::try_from(b.as_slice()).ok())
        .filter(|a| valid_dns(*a));
    netstack::with_stack(|stack| {
        stack.network.snapshot.dhcp_dns = dhcp_dns;
        stack.configure(config);
    });
    crate::desktop_ipv6::restore();
}

fn valid_dns(address: Address) -> bool {
    !matches!(address[0], 0 | 127 | 224..=255)
}

/// Override only the resolver while retaining the current lease and its route.
/// None resumes use of the most recent DNS server advertised by DHCP.
pub fn set_dhcp_dns(server: Option<Address>) -> Result<(), &'static str> {
    let current = snapshot();
    if current.mac.is_none() || current.config != Config::Dhcp {
        return Err("offline");
    }
    if server.is_some_and(|a| !valid_dns(a)) {
        return Err("dns");
    }
    crate::vfs::set_network_preference(DNS_RECORD, &server.unwrap_or_default())
        .map_err(|_| "storage")?;
    netstack::with_stack(|stack| {
        stack.network.snapshot.dhcp_dns = server;
        let effective = stack
            .network
            .snapshot
            .address
            .and(server.or(stack.network.lease_dns));
        if effective != stack.network.snapshot.dns {
            stack.set_dns(effective);
        }
    })
    .ok_or("offline")
}

pub fn apply(config: Config) -> Result<(), &'static str> {
    config.validate()?;
    if snapshot().mac.is_none() {
        return Err("offline");
    }
    crate::vfs::set_network_preference(RECORD, &config.encode()).map_err(|_| "storage")?;
    netstack::with_stack(|stack| stack.configure(config)).ok_or("offline")
}

impl Stack {
    pub(crate) fn configure(&mut self, config: Config) {
        if let Some(handle) = self.network.dhcp.take() {
            self.sockets.remove(handle);
        }
        self.network.lease_dns = None;
        self.network.snapshot.config = config;
        match config {
            Config::Dhcp => {
                self.set_address(None, 0, None, None);
                self.network.dhcp = Some(self.sockets.add(dhcpv4::Socket::new()));
            }
            Config::Static {
                address,
                prefix,
                gateway,
                dns,
            } => self.set_address(Some(address), prefix, gateway, dns),
        }
    }

    fn set_address(
        &mut self,
        address: Option<Address>,
        prefix: u8,
        gateway: Option<Address>,
        dns: Option<Address>,
    ) {
        self.iface.update_ip_addrs(|addresses| {
            addresses.retain(|cidr| !matches!(cidr, IpCidr::Ipv4(_)));
            if let Some(ip) = address {
                let _ = addresses.push(IpCidr::new(IpAddress::Ipv4(ip.into()), prefix));
            }
        });
        self.iface.routes_mut().remove_default_ipv4_route();
        if let Some(router) = gateway {
            let _ = self
                .iface
                .routes_mut()
                .add_default_ipv4_route(router.into());
        }
        self.network.snapshot.address = address;
        self.network.snapshot.prefix = prefix;
        self.network.snapshot.gateway = gateway;
        self.set_dns(dns);
    }

    fn set_dns(&mut self, dns: Option<Address>) {
        self.sockets.remove(self.network.resolver);
        let mut socket = resolver();
        if let Some(server) = dns {
            socket.update_servers(&[IpAddress::Ipv4(server.into())]);
        }
        self.network.resolver = self.sockets.add(socket);
        self.network.pending = 0;
        self.network.epoch = self.network.epoch.wrapping_add(1);
        self.network.snapshot.dns = dns;
    }

    pub(crate) fn poll_dhcp(&mut self) -> bool {
        let Some(dhcp) = self.network.dhcp else {
            return false;
        };
        let mut update = match self.sockets.get_mut::<dhcpv4::Socket>(dhcp).poll() {
            Some(dhcpv4::Event::Configured(lease)) => (
                Some(lease.address.address().octets()),
                lease.address.prefix_len(),
                lease.router.map(|a| a.octets()),
                lease.dns_servers.first().map(|a| a.octets()),
            ),
            Some(dhcpv4::Event::Deconfigured) => (None, 0, None, None),
            None => return false,
        };
        self.network.lease_dns = update.3;
        let old = self.network.snapshot;
        update.3 = update.0.and(old.dhcp_dns.or(update.3));
        if (old.address, old.prefix, old.gateway, old.dns) == update {
            return false;
        }
        self.set_address(update.0, update.1, update.2, update.3);
        true
    }
}

pub struct Query {
    handle: Option<dns::QueryHandle>,
    epoch: u64,
}

pub fn resolve(name: &str, record: DnsQueryType) -> Result<Query, &'static str> {
    if snapshot().dns.is_none() {
        return Err("DNS unavailable");
    }
    netstack::with_stack(|stack| {
        if stack.network.pending >= 4 {
            return Err("DNS busy");
        }
        let socket = stack.sockets.get_mut::<dns::Socket>(stack.network.resolver);
        let handle = socket
            .start_query(stack.iface.context(), name, record)
            .map_err(|_| "DNS name or capacity")?;
        stack.network.pending += 1;
        Ok(Query {
            handle: Some(handle),
            epoch: stack.network.epoch,
        })
    })
    .ok_or("offline")?
}

impl Query {
    pub fn poll(&mut self) -> Option<Result<core::net::IpAddr, &'static str>> {
        let handle = self.handle?;
        let result = netstack::with_stack(|stack| {
            if stack.network.epoch != self.epoch {
                return Some(Err("Network changed"));
            }
            let result = match stack
                .sockets
                .get_mut::<dns::Socket>(stack.network.resolver)
                .get_query_result(handle)
            {
                Ok(addresses) => Some(
                    addresses.first().copied().map(core::net::IpAddr::from)
                        .ok_or("DNS empty answer"),
                ),
                Err(dns::GetQueryResultError::Pending) => None,
                Err(dns::GetQueryResultError::Failed) => Some(Err("DNS request failed")),
            };
            if result.is_some() {
                stack.network.pending -= 1;
            }
            result
        })
        .unwrap_or(Some(Err("offline")));
        if result.is_some() {
            self.handle = None;
        }
        result
    }
}
impl Drop for Query {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            netstack::with_stack(|stack| {
                if stack.network.epoch == self.epoch {
                    stack
                        .sockets
                        .get_mut::<dns::Socket>(stack.network.resolver)
                        .cancel_query(handle);
                    stack.network.pending -= 1;
                }
            });
        }
    }
}

#[cfg(feature = "test-desktop-network")]
pub(crate) fn test_configuration() {
    use crate::{sched, uart};
    fn check_dns() -> bool {
        let Ok(mut query) = resolve("peer.ivos.test", DnsQueryType::A) else {
            return false;
        };
        for _ in 0..500 {
            if let Some(result) = query.poll() {
                return result == Ok(core::net::IpAddr::from([192, 0, 2, 90]));
            }
            sched::sleep_ticks(1);
        }
        false
    }
    let address = [192, 0, 2, 41];
    let gateway = Some([192, 0, 2, 1]);
    let dns = Some([203, 0, 113, 53]);
    let manual = Config::Static {
        address,
        prefix: 24,
        gateway,
        dns,
    };
    let was_manual = snapshot().config == manual;
    let alternate = Some([198, 51, 100, 53]);
    if was_manual {
        if snapshot().address == Some(address) && check_dns() && apply(Config::Dhcp).is_ok() {
            uart::text("TEST_IPV4_RESTORED_STATIC\n");
        }
    }
    for _ in 0..700 {
        if snapshot().address.is_some() {
            break;
        }
        sched::sleep_ticks(1);
    }
    let active = snapshot();
    if active.config != Config::Dhcp
        || active.address != Some([192, 0, 2, 19])
        || active.prefix != 24
        || active.gateway != gateway
        || active.dns != (if was_manual { alternate } else { dns })
        || !check_dns()
    {
        uart::text("TEST_IPV4_DHCP_FAILED\n");
        return;
    }
    uart::text("TEST_IPV4_DHCP_DNS\n");
    if set_dhcp_dns(alternate).is_err()
        || snapshot().address != active.address
        || !check_dns()
        || set_dhcp_dns(None).is_err()
        || snapshot().dns != dns
        || !check_dns()
        || set_dhcp_dns(alternate).is_err()
    {
        uart::text("TEST_IPV4_OVERRIDE_FAILED\n");
        return;
    }
    let active = snapshot();
    uart::text("TEST_IPV4_OVERRIDE_OK\n");
    let invalid = Config::Static {
        address,
        prefix: 24,
        gateway: Some([198, 51, 100, 1]),
        dns,
    };
    if apply(invalid).is_ok()
        || snapshot() != active
        || apply(manual).is_err()
        || snapshot().address != Some(address)
        || !check_dns()
    {
        uart::text("TEST_IPV4_STATIC_FAILED\n");
        return;
    }
    if let Ok(mut query) = resolve("peer.ivos.test", DnsQueryType::Aaaa) {
        for _ in 0..500 {
            if let Some(answer) = query.poll() {
                if answer == Ok(core::net::Ipv6Addr::new(0x2001,0xdb8,0,0,0,0,0,90).into()) {
                    uart::text("TEST_DNS_AAAA_OK\n");
                }
                break;
            }
            sched::sleep_ticks(1);
        }
    }
    uart::text("TEST_IPV4_STATIC_DNS\n");
}
