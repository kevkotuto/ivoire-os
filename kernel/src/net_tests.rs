//! Self-tests of the virtio-net driver against QEMU's user-mode network (the harness attaches `-netdev user` to every run): the
//! guest has MAC 52:54:00:12:34:56 and address 10.0.2.15, the gateway 10.0.2.2 answers ARP from the MAC 52:55:0a:00:02:02.
use crate::arch::timer;
use crate::net::{self, NetError, MAX_FRAME};

const OUR_MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
const GATEWAY_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
const OUR_IP: [u8; 4] = [10, 0, 2, 15];
const GATEWAY_IP: [u8; 4] = [10, 0, 2, 2];

fn arp_request(target: [u8; 4]) -> [u8; 42] {
    let mut frame = [0u8; 42];
    frame[..6].copy_from_slice(&[0xff; 6]);
    frame[6..12].copy_from_slice(&OUR_MAC);
    frame[12..14].copy_from_slice(&[0x08, 0x06]);
    frame[14..22].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]); // Ethernet, IPv4, hlen 6, plen 4, request
    frame[22..28].copy_from_slice(&OUR_MAC);
    frame[28..32].copy_from_slice(&OUR_IP);
    frame[38..42].copy_from_slice(&target);
    frame
}

/// Wait up to `seconds` for a frame accepted by `want`.
fn wait_for(seconds: u64, want: impl Fn(&[u8]) -> bool) -> bool {
    let deadline = timer::counter() + seconds * timer::frequency();
    let mut frame = [0u8; MAX_FRAME];
    while timer::counter() < deadline {
        if let Ok(Some(length)) = net::recv(&mut frame) {
            if want(&frame[..length]) {
                return true;
            }
        }
    }
    false
}

fn is_arp_reply_from_gateway(frame: &[u8]) -> bool {
    frame.len() >= 42 && frame[12..14] == [0x08, 0x06] && frame[20..22] == [0, 2] && frame[22..28] == GATEWAY_MAC
        && frame[28..32] == GATEWAY_IP && frame[32..38] == OUR_MAC && frame[38..42] == OUR_IP && frame[..6] == OUR_MAC
}

pub fn net_probe() -> bool {
    net::mac() == Ok(OUR_MAC) && net::free_buffers() == Ok((16, 0))
}

pub fn net_arp_round_trip() -> bool {
    net::send(&arp_request(GATEWAY_IP)) == Ok(()) && wait_for(5, is_arp_reply_from_gateway)
}

pub fn net_bad_frames() -> bool {
    let (_, sent_before, _) = net::counters().unwrap_or((0, 0, 0));
    let short = [0u8; 13];
    let long = [0u8; MAX_FRAME + 1];
    let ok = net::send(&short) == Err(NetError::BadFrame) && net::send(&long) == Err(NetError::BadFrame) && net::send(&[]) == Err(NetError::BadFrame);
    let (_, sent_after, _) = net::counters().unwrap_or((0, 0, 0));
    ok && sent_before == sent_after
}

/// Many frames both ways: every buffer comes back, nothing is lost or stuck.
pub fn net_no_leak() -> bool {
    let mut replies = 0;
    for _ in 0..100 {
        match net::send(&arp_request(GATEWAY_IP)) {
            Ok(()) => {}
            Err(NetError::Busy) => {}
            Err(_) => return false,
        }
        if wait_for(5, is_arp_reply_from_gateway) {
            replies += 1;
        }
    }
    // Exercise admission under a burst without generating extra ARP replies.
    let mut frame = [0; 60];
    frame[..6].copy_from_slice(&GATEWAY_MAC);
    frame[6..12].copy_from_slice(&OUR_MAC);
    frame[12..14].copy_from_slice(&[0x88, 0xb5]); // local experimental EtherType
    for _ in 0..64 {
        if net::tx_ready() && net::send(&frame) != Ok(()) {
            return false;
        }
    }
    // let the last completions arrive, then everything is free again
    let _ = wait_for(1, |_| false);
    replies >= 90 && net::free_buffers() == Ok((16, 0))
}

/// ICMP echo to the gateway through the whole stack (ARP resolution, IPv4, ICMP, checksums): the reply carries our payload.
pub fn net_ping_gateway() -> bool {
    use smoltcp::socket::icmp;
    use smoltcp::wire::{Icmpv4Packet, Icmpv4Repr, IpAddress};
    let payload = *b"ivoire-os ping payload 0123456789";
    let outcome = crate::netstack::with_stack(|stack| {
        let handle = stack.add_icmp();
        let mut ok = false;
        {
            let socket = stack.sockets.get_mut::<icmp::Socket>(handle);
            if socket.bind(icmp::Endpoint::Ident(0x1234)).is_err() {
                return false;
            }
            let request = Icmpv4Repr::EchoRequest { ident: 0x1234, seq_no: 7, data: &payload };
            let Ok(buffer) = socket.send(request.buffer_len(), IpAddress::Ipv4(crate::netstack::GATEWAY)) else { return false };
            let mut packet = Icmpv4Packet::new_unchecked(buffer);
            request.emit(&mut packet, &smoltcp::phy::ChecksumCapabilities::default());
        }
        let deadline = timer::counter() + 5 * timer::frequency();
        while timer::counter() < deadline && !ok {
            stack.poll();
            let socket = stack.sockets.get_mut::<icmp::Socket>(handle);
            if let Ok((data, from)) = socket.recv() {
                let packet = Icmpv4Packet::new_checked(data);
                if let Ok(packet) = packet {
                    if let Ok(Icmpv4Repr::EchoReply { ident: 0x1234, seq_no: 7, data }) = Icmpv4Repr::parse(&packet, &smoltcp::phy::ChecksumCapabilities::default()) {
                        ok = data == payload && from == IpAddress::Ipv4(crate::netstack::GATEWAY);
                    }
                }
            }
        }
        stack.sockets.remove(handle);
        ok
    });
    outcome == Some(true)
}

/// A TCP connection to a port nobody listens on is refused (RST) quickly and cleanly: handshake, state machine and the
/// reset path all run. A second socket to the same place proves nothing was left behind.
pub fn net_tcp_refused() -> bool {
    use smoltcp::socket::tcp;
    use smoltcp::wire::{IpAddress, IpEndpoint};
    let outcome = crate::netstack::with_stack(|stack| {
        let mut refused = 0;
        for round in 0..2u16 {
            let handle = stack.add_tcp(2048);
            let remote = IpEndpoint::new(IpAddress::Ipv4(crate::netstack::GATEWAY), 1);
            if stack.tcp_connect(handle, remote, 49152 + round).is_err() {
                return false;
            }
            let deadline = timer::counter() + 5 * timer::frequency();
            while timer::counter() < deadline {
                stack.poll();
                let socket = stack.sockets.get_mut::<tcp::Socket>(handle);
                if socket.state() == tcp::State::Closed {
                    refused += 1;
                    break;
                }
                if socket.state() == tcp::State::Established {
                    break; // somebody answered on port 1: not what this test expects
                }
            }
            stack.sockets.remove(handle);
        }
        refused == 2 && stack.socket_count() == 0
    });
    outcome == Some(true)
}
