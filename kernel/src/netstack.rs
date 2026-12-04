//! The IP stack: smoltcp (vendored, pinned) over the virtio-net driver. One interface, address 10.0.2.15/24, gateway 10.0.2.2
//! (the QEMU user-mode network the project pins; a DHCP client replaces the constants when a real network matters).
//!
//! Socket system calls and the network thread move frames and run timers in bounded rounds. Device IRQs wake the thread.
//! All access is under `with_stack` (IRQs masked, single CPU).
use alloc::vec;
use alloc::vec::Vec;

use smoltcp::iface::{Config, Interface, PollIngressSingleResult, PollResult, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{icmp, tcp};
use smoltcp::time::Instant;
use smoltcp::wire::{EthernetAddress, HardwareAddress, IpAddress, IpCidr, Ipv4Address};

use crate::arch::{self, timer};
use crate::net::{self, MAX_FRAME};

pub const OUR_ADDRESS: Ipv4Address = Ipv4Address::new(10, 0, 2, 15);
pub const GATEWAY: Ipv4Address = Ipv4Address::new(10, 0, 2, 2);

/// The virtio-net driver as a smoltcp device: at most one received frame is held between `receive` and `consume`.
struct VirtioDevice {
    frame: [u8; MAX_FRAME],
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
    iface: Interface,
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
    let mut device = VirtioDevice { frame: [0; MAX_FRAME] };
    let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
    config.random_seed = u64::from_le_bytes([mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0x49, 0x56]) ^ timer::counter();
    let mut iface = Interface::new(config, &mut device, now());
    iface.update_ip_addrs(|addresses| {
        let _ = addresses.push(IpCidr::new(IpAddress::Ipv4(OUR_ADDRESS), 24));
    });
    iface.routes_mut().add_default_ipv4_route(GATEWAY).ok()?;
    Some(Stack { device, iface, sockets: SocketSet::new(Vec::new()) })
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
            match self.iface.poll_ingress_single(timestamp, &mut self.device, &mut self.sockets) {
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
        PollRound { changed, ingress_budget_exhausted }
    }

    pub fn socket_count(&self) -> usize {
        self.sockets.iter().count()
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
