//! IPv4 over virtio-net. Desktop sessions use DHCP or a saved manual configuration.
//! Socket system calls and the network thread move frames and run timers in bounded rounds. Device IRQs wake the thread.
//! All access is under `with_stack` (IRQs masked, single CPU).
use alloc::vec;
use alloc::vec::Vec;

use smoltcp::iface::{Config, Interface, PollIngressSingleResult, PollResult, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{icmp, tcp};
use smoltcp::time::Instant;
use smoltcp::wire::{EthernetAddress, HardwareAddress, Ipv4Address};
#[cfg(not(feature = "desktop-session"))]
use smoltcp::wire::{IpAddress, IpCidr};

use crate::arch::{self, timer};
use crate::net::{self, MAX_FRAME};

pub const OUR_ADDRESS: Ipv4Address = Ipv4Address::new(10, 0, 2, 15);
pub const GATEWAY: Ipv4Address = Ipv4Address::new(10, 0, 2, 2);

/// The virtio-net driver as a smoltcp device: at most one received frame is held between `receive` and `consume`.
struct VirtioDevice {
    frame: [u8; MAX_FRAME],
    #[cfg(feature = "desktop-session")]
    control: Option<crate::desktop_ipv6::Event>,
    #[cfg(feature = "desktop-session")]
    ipv6_addrs: [Option<[u8;16]>;2],
}

struct Rx<'a>(&'a [u8]);
struct Tx;

impl RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(self.0)
    }
}

impl TxToken for Tx {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut buffer = [0u8; MAX_FRAME];
        let len = len.min(MAX_FRAME);
        let result = f(&mut buffer[..len]);
        // Tokens are issued only with TX credit. The enclosing stack poll
        // excludes other driver callers until the token is consumed.
        let _ = net::send(&buffer[..len]);
        result
    }
}

impl Device for VirtioDevice {
    type RxToken<'a> = Rx<'a> where Self: 'a;
    type TxToken<'a> = Tx where Self: 'a;

    fn receive(&mut self, _timestamp: Instant) -> Option<(Rx<'_>, Tx)> {
        let length = net::recv_with_tx(&mut self.frame)?;
        #[cfg(feature = "desktop-session")]
        {
            let frame = &self.frame[..length];
            self.control = crate::desktop_ipv6::inspect(frame);
            // Keep tentative addresses outside the transport stack while DAD runs.
            if !crate::desktop_ipv6::accepts(frame, self.ipv6_addrs) {return Some((Rx(&[]),Tx));}
        }
        Some((Rx(&self.frame[..length]), Tx))
    }

    fn transmit(&mut self, _timestamp: Instant) -> Option<Tx> {
        net::tx_ready().then_some(Tx)
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ethernet;
        capabilities.max_transmission_unit = MAX_FRAME;
        // One descriptor holds one complete frame in each 16-entry virtqueue.
        capabilities.max_burst_size = Some(usize::from(net::QUEUE_SIZE));
        capabilities
    }
}

pub struct Stack {
    device: VirtioDevice,
    pub(crate) iface: Interface,
    #[cfg(feature = "desktop-session")]
    pub(crate) network: crate::desktop_network::Runtime,
    #[cfg(feature = "desktop-session")]
    pub(crate) ipv6: crate::desktop_ipv6::Runtime,
    pub sockets: SocketSet<'static>,
}

pub struct PollRound {
    pub changed: bool,
    pub ingress_budget_exhausted: bool,
}

static mut STACK: Option<Option<Stack>> = None;

fn now() -> Instant {
    let ticks = timer::counter() as u128;
    Instant::from_millis((ticks * 1000 / timer::frequency() as u128) as i64)
}

fn build() -> Option<Stack> {
    let mac = net::mac().ok()?;
    let mut device = VirtioDevice { frame: [0; MAX_FRAME], #[cfg(feature = "desktop-session")] control: None, #[cfg(feature = "desktop-session")] ipv6_addrs:[None;2] };
    let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
    config.random_seed = u64::from_le_bytes([mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0x49, 0x56]) ^ timer::counter();
    let iface = Interface::new(config, &mut device, now());
    #[cfg(not(feature = "desktop-session"))]
    let iface = {
        let mut iface = iface;
        configure_server(&mut iface);
        iface
    };
    let sockets = SocketSet::new(Vec::new());
    #[cfg(feature = "desktop-session")]
    let (network, sockets) = {
        let mut sockets = sockets;
        (crate::desktop_network::Runtime::new(mac, &mut sockets), sockets)
    };
    Some(Stack { device, iface, sockets, #[cfg(feature = "desktop-session")] network, #[cfg(feature = "desktop-session")] ipv6: crate::desktop_ipv6::Runtime::new(mac) })
}

#[cfg(not(feature = "desktop-session"))]
fn configure_server(iface: &mut Interface) {
    iface.update_ip_addrs(|addresses| {
        let _ = addresses.push(IpCidr::new(IpAddress::Ipv4(OUR_ADDRESS), 24));
    });
    let _ = iface.routes_mut().add_default_ipv4_route(GATEWAY);
}

/// Run `body` on the stack (created on first use). `None` when there is no network device.
pub fn with_stack<R>(body: impl FnOnce(&mut Stack) -> R) -> Option<R> {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked: the reference does not escape and nothing re-enters.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(STACK) };
    if slot.is_none() {
        *slot = Some(build());
    }
    let result = slot.as_mut().and_then(Option::as_mut).map(body);
    arch::irq_restore(saved);
    result
}

#[cfg(feature = "desktop-session")]
pub(crate) fn observe<R>(body: impl FnOnce(&Stack) -> R) -> Option<R> {
    let saved = arch::irq_save();
    // Single CPU, read while IRQs are masked. Observing must never probe an offline device.
    let result = unsafe { (&*core::ptr::addr_of!(STACK)).as_ref().and_then(Option::as_ref).map(body) };
    arch::irq_restore(saved);
    result
}

#[cfg(feature = "server")]
pub(crate) fn refresh_link(mac: [u8; 6]) {
    with_stack(|stack| {
        let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
        config.random_seed = timer::counter();
        stack.iface = Interface::new(config, &mut stack.device, now());
        #[cfg(not(feature = "desktop-session"))]
        configure_server(&mut stack.iface);
        #[cfg(feature = "desktop-session")]
        {
            let requested = stack.network.snapshot.config;
            stack.network.snapshot.mac = Some(mac);
            stack.configure(requested);
            stack.ipv6.restart(mac);
        }
    });
}

impl Stack {
    /// Move frames in and out and run the protocol timers. Returns true if some socket's state may have changed.
    pub fn poll(&mut self) -> bool {
        self.poll_round().changed
    }

    pub fn poll_round(&mut self) -> PollRound {
        let timestamp = now();
        let mut changed = false;
        let mut ingress_budget_exhausted = true;
        for _ in 0..net::QUEUE_SIZE {
            #[cfg(feature = "desktop-session")]
            { self.device.ipv6_addrs = self.ipv6.active_addresses(); }
            let ingress = self.iface.poll_ingress_single(timestamp, &mut self.device, &mut self.sockets);
            #[cfg(feature = "desktop-session")]
            if let Some(event) = self.device.control.take() { self.ipv6.receive(&mut self.iface, event, timestamp); }
            match ingress {
                PollIngressSingleResult::None => {
                    ingress_budget_exhausted = false;
                    break;
                }
                PollIngressSingleResult::PacketProcessed => {}
                PollIngressSingleResult::SocketStateChanged => changed = true,
            }
        }
        changed |= self.iface.poll_egress(timestamp, &mut self.device, &mut self.sockets)
            == PollResult::SocketStateChanged;
        #[cfg(feature = "desktop-session")]
        { changed |= self.poll_dhcp(); self.ipv6.tick(&mut self.iface, timestamp); }
        PollRound { changed, ingress_budget_exhausted }
    }

    pub fn socket_count(&self) -> usize {
        let count = self.sockets.iter().count();
        #[cfg(feature = "desktop-session")]
        let count = count - 1 - usize::from(self.network.dhcp.is_some());
        count
    }

    pub fn add_icmp(&mut self) -> SocketHandle {
        let rx = icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; 4], vec![0; 512]);
        let tx = icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; 4], vec![0; 512]);
        self.sockets.add(icmp::Socket::new(rx, tx))
    }

    pub fn add_tcp(&mut self, buffer: usize) -> SocketHandle {
        let rx = tcp::SocketBuffer::new(vec![0; buffer]);
        let tx = tcp::SocketBuffer::new(vec![0; buffer]);
        self.sockets.add(tcp::Socket::new(rx, tx))
    }

    pub fn tcp_connect(&mut self, handle: SocketHandle, remote: smoltcp::wire::IpEndpoint, local_port: u16) -> Result<(), tcp::ConnectError> {
        let context = self.iface.context();
        self.sockets.get_mut::<tcp::Socket>(handle).connect(context, remote, local_port)
    }
}
