//! TCP sockets as capabilities: the table that ties a `Socket` capability to a smoltcp socket, and the calls that use it
//! (`socket`, `listen`, `accept`, `connect`; `read` and `write` on a socket go through the same system calls as pipes).
//!
//! A socket object is `(slot, serial)`, reference counted by the capabilities that point at it; the last reference closes the
//! connection gracefully (the smoltcp socket lingers until its FIN exchange is over, then `netd_step` removes it) or drops a
//! listener. Blocking calls park the process on the socket's I/O list and restart when `netd_step` or another call sees the state
//! change: every call re-reads the socket state, so a spurious wake-up is harmless.
//!
//! A listener holds `BACKLOG` smoltcp listening sockets on its port (smoltcp accepts one connection per listening socket);
//! `accept` takes an established one out and arms a fresh listener in its place.
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering::{Relaxed, SeqCst}};

use smoltcp::iface::SocketHandle;
use smoltcp::socket::tcp;
use smoltcp::wire::{IpAddress, IpEndpoint, Ipv4Address};

use crate::arch;
use crate::netstack::{self, Stack};
use crate::sched;
use crate::sched_core::NONE;
use crate::sysabi;

pub const MAX_SOCKETS: usize = 32;
const BACKLOG: usize = 32;
/// Each direction of a connection buffers this much (the TCP window).
const BUFFER: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SockId {
    pub slot: u8,
    pub serial: u32,
}

enum Kind {
    /// Created, not yet connected or listening.
    Fresh,
    Stream(SocketHandle),
    Listener { port: u16, handles: Vec<SocketHandle> },
}

struct Sock {
    serial: u32,
    refs: u32,
    kind: Kind,
}

struct Table {
    socks: [Option<Sock>; MAX_SOCKETS],
    next_serial: u32,
    next_port: u16,
    /// smoltcp sockets whose owner is gone but whose FIN exchange is not over.
    closing: Vec<(SocketHandle, u64)>,
}

static mut TABLE: Table = Table { socks: [const { None }; MAX_SOCKETS], next_serial: 1, next_port: 49152, closing: Vec::new() };

fn with_table<R>(body: impl FnOnce(&mut Table) -> R) -> R {
    let saved = arch::irq_save();
    // Safety: single CPU, IRQs masked; the reference does not escape `body`.
    let result = body(unsafe { &mut *core::ptr::addr_of_mut!(TABLE) });
    arch::irq_restore(saved);
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Io {
    Done(usize),
    /// Nothing to do yet: park and retry.
    Wait,
    Fail(u64),
}

fn sock<'t>(table: &'t mut Table, id: SockId) -> Option<&'t mut Sock> {
    table.socks.get_mut(id.slot as usize).and_then(Option::as_mut).filter(|s| s.serial == id.serial)
}

/// A new socket (one reference, the capability the caller is about to install).
pub fn create() -> Result<SockId, u64> {
    with_table(|table| {
        let slot = table.socks.iter().position(Option::is_none).ok_or(sysabi::ENOMEM)?;
        let serial = table.next_serial;
        table.next_serial = table.next_serial.wrapping_add(1).max(1);
        table.socks[slot] = Some(Sock { serial, refs: 1, kind: Kind::Fresh });
        Ok(SockId { slot: slot as u8, serial })
    })
}

pub fn retain(id: SockId) {
    with_table(|table| {
        if let Some(sock) = sock(table, id) {
            sock.refs += 1;
        }
    });
}

/// A capability to the socket is gone. The last one closes the connection (gracefully) or drops the listener.
pub fn release(id: SockId) {
    let gone = with_table(|table| {
        let sock = sock(table, id)?;
        sock.refs = sock.refs.saturating_sub(1);
        if sock.refs > 0 {
            return None;
        }
        table.socks[id.slot as usize].take()
    });
    let Some(gone) = gone else { return };
    netstack::with_stack(|stack| match gone.kind {
        Kind::Fresh => {}
        Kind::Stream(handle) => {
            let socket = stack.sockets.get_mut::<tcp::Socket>(handle);
            socket.close();
            // Gives the FIN a few seconds; `netd_step` removes the socket when it is closed or when time is up.
            let deadline = crate::arch::timer::counter() + 30 * crate::arch::timer::frequency();
            with_table(|table| table.closing.push((handle, deadline)));
            stack.poll();
        }
        Kind::Listener { handles, .. } => {
            for handle in handles {
                stack.sockets.get_mut::<tcp::Socket>(handle).abort();
                stack.sockets.remove(handle);
            }
        }
    });
    wake_all();
}

fn wake_list(slot: u8) -> u8 {
    crate::process::LIST_SOCKETS + slot
}

/// The I/O list of socket `id` (to park on).
pub fn list_of(id: SockId) -> u8 {
    wake_list(id.slot)
}

fn wake_all() {
    for slot in 0..MAX_SOCKETS as u8 {
        crate::process::wake_io(wake_list(slot));
    }
}

/// A syscall can consume packets for any socket, including one with a sleeping owner.
fn poll_and_wake(stack: &mut Stack) {
    if stack.poll() {
        wake_all();
    }
}

fn stream_handle(table: &mut Table, id: SockId) -> Result<SocketHandle, u64> {
    match sock(table, id).map(|s| &s.kind) {
        Some(Kind::Stream(handle)) => Ok(*handle),
        Some(Kind::Fresh) => Err(sysabi::ENOTCONN),
        Some(Kind::Listener { .. }) => Err(sysabi::ENOTCONN),
        None => Err(sysabi::EBADF),
    }
}

pub fn listen(id: SockId, port: u16) -> Result<(), u64> {
    if port == 0 {
        return Err(sysabi::EINVAL);
    }
    let in_use = with_table(|table| {
        if !matches!(sock(table, id).map(|s| &s.kind), Some(Kind::Fresh)) {
            return Err(if sock(table, id).is_some() { sysabi::EINVAL } else { sysabi::EBADF });
        }
        let taken = table.socks.iter().flatten().any(|s| matches!(s.kind, Kind::Listener { port: p, .. } if p == port));
        Ok(taken)
    })?;
    if in_use {
        return Err(sysabi::EADDRINUSE);
    }
    let handles = netstack::with_stack(|stack| -> Result<Vec<SocketHandle>, u64> {
        let mut handles = Vec::with_capacity(BACKLOG);
        for _ in 0..BACKLOG {
            let handle = stack.add_tcp(BUFFER);
            if stack.sockets.get_mut::<tcp::Socket>(handle).listen(port).is_err() {
                for made in handles {
                    stack.sockets.remove(made);
                }
                stack.sockets.remove(handle);
                return Err(sysabi::EINVAL);
            }
            handles.push(handle);
        }
        Ok(handles)
    })
    .ok_or(sysabi::ENODEV)??;
    with_table(|table| {
        if let Some(entry) = sock(table, id) {
            entry.kind = Kind::Listener { port, handles };
        }
    });
    Ok(())
}

/// Take a connection out of a listener. Wait for both a ready connection and a free socket object.
pub fn accept(id: SockId) -> Result<Option<SockId>, u64> {
    with_table(|table| {
        let slot = table.socks.iter().position(Option::is_none);
        let (port, handles) = match sock(table, id).map(|s| &mut s.kind) {
            Some(Kind::Listener { port, handles }) => (*port, handles),
            Some(_) => return Err(sysabi::EINVAL),
            None => return Err(sysabi::EBADF),
        };
        // release() wakes acceptors when the socket table gains a free slot.
        let Some(slot) = slot else { return Ok(None) };
        let taken = netstack::with_stack(|stack| {
            poll_and_wake(stack);
            let Some(ready) = handles.iter_mut().find(|handle| {
                matches!(stack.sockets.get::<tcp::Socket>(**handle).state(),
                    tcp::State::Established | tcp::State::CloseWait)
            }) else {
                return Ok(None);
            };
            let fresh = stack.add_tcp(BUFFER);
            if stack.sockets.get_mut::<tcp::Socket>(fresh).listen(port).is_err() {
                stack.sockets.remove(fresh);
                return Err(sysabi::EINVAL);
            }
            Ok(Some(core::mem::replace(ready, fresh)))
        })
        .ok_or(sysabi::ENODEV)??;
        let Some(handle) = taken else { return Ok(None) };
        let serial = table.next_serial;
        table.next_serial = table.next_serial.wrapping_add(1).max(1);
        table.socks[slot] = Some(Sock { serial, refs: 1, kind: Kind::Stream(handle) });
        Ok(Some(SockId { slot: slot as u8, serial }))
    })
}

/// Start (or continue) connecting to `ip:port`. `Done(0)` once established, `Wait` while the handshake runs.
fn connect(id: SockId, ip: IpAddress, port: u16) -> Io {
    if port == 0 {
        return Io::Fail(sysabi::EINVAL);
    }
    let state = with_table(|table| match sock(table, id).map(|s| &s.kind) {
        Some(Kind::Fresh) => Ok(None),
        Some(Kind::Stream(handle)) => Ok(Some(*handle)),
        Some(Kind::Listener { .. }) => Err(sysabi::EINVAL),
        None => Err(sysabi::EBADF),
    });
    let existing = match state {
        Ok(existing) => existing,
        Err(errno) => return Io::Fail(errno),
    };
    let outcome = netstack::with_stack(|stack| {
        let handle = match existing {
            Some(handle) => handle,
            None => {
                let handle = stack.add_tcp(BUFFER);
                let local = with_table(|table| {
                    let port = table.next_port;
                    table.next_port = if port == 65535 { 49152 } else { port + 1 };
                    port
                });
                let remote = IpEndpoint::new(ip, port);
                if stack.tcp_connect(handle, remote, local).is_err() {
                    stack.sockets.remove(handle);
                    return Io::Fail(sysabi::EINVAL);
                }
                with_table(|table| {
                    if let Some(entry) = sock(table, id) {
                        entry.kind = Kind::Stream(handle);
                    }
                });
                handle
            }
        };
        poll_and_wake(stack);
        match stack.sockets.get::<tcp::Socket>(handle).state() {
            tcp::State::Established => Io::Done(0),
            tcp::State::SynSent | tcp::State::SynReceived => Io::Wait,
            tcp::State::Closed => Io::Fail(sysabi::ECONNREFUSED),
            _ => Io::Done(0), // already past the handshake (a second `connect` on a live connection)
        }
    });
    outcome.unwrap_or(Io::Fail(sysabi::ENODEV))
}

pub fn write(id: SockId, data: &[u8]) -> Io {
    with_io(id, |stack, handle| {
        let socket = stack.sockets.get_mut::<tcp::Socket>(handle);
        let result = match socket.send_slice(data) {
            Ok(0) if !data.is_empty() => Io::Wait, // the send buffer is full
            Ok(count) => Io::Done(count),
            Err(_) => match socket.state() {
                tcp::State::SynSent | tcp::State::SynReceived => Io::Wait,
                tcp::State::Closed => Io::Fail(sysabi::ECONNRESET),
                _ => Io::Fail(sysabi::EPIPE),
            },
        };
        poll_and_wake(stack); // push queued data now
        result
    })
}

pub fn read(id: SockId, out: &mut [u8]) -> Io {
    with_io(id, |stack, handle| {
        poll_and_wake(stack);
        let socket = stack.sockets.get_mut::<tcp::Socket>(handle);
        match socket.recv_slice(out) {
            Ok(0) if !out.is_empty() => Io::Wait,
            Ok(count) => Io::Done(count),
            Err(tcp::RecvError::Finished) => Io::Done(0), // the peer closed: end of file
            Err(tcp::RecvError::InvalidState) => match socket.state() {
                tcp::State::SynSent | tcp::State::SynReceived => Io::Wait,
                _ => Io::Fail(sysabi::ECONNRESET),
            },
        }
    })
}

fn with_io(id: SockId, body: impl FnOnce(&mut Stack, SocketHandle) -> Io) -> Io {
    let handle = match with_table(|table| stream_handle(table, id)) {
        Ok(handle) => handle,
        Err(errno) => return Io::Fail(errno),
    };
    netstack::with_stack(|stack| body(stack, handle)).unwrap_or(Io::Fail(sysabi::ENODEV))
}

/// Move frames, run timers, clean up closed sockets, and wake users. Returns true if the RX budget was used up.
fn netd_step() -> bool {
    let Some(round) = netstack::with_stack(|stack| {
        let mut round = stack.poll_round();
        // lingering closes
        let now = crate::arch::timer::counter();
        with_table(|table| {
            table.closing.retain(|&(handle, deadline)| {
                let socket = stack.sockets.get_mut::<tcp::Socket>(handle);
                if socket.state() != tcp::State::Closed && now <= deadline {
                    return true;
                }
                socket.abort();
                stack.sockets.remove(handle);
                round.changed = true;
                false
            });
            // Rearm listeners in place after a reset during the handshake.
            for listener in table.socks.iter().flatten() {
                if let Kind::Listener { port, handles } = &listener.kind {
                    for &handle in handles {
                        let socket = stack.sockets.get_mut::<tcp::Socket>(handle);
                        if socket.state() == tcp::State::Closed && socket.listen(*port).is_ok() {
                            round.changed = true;
                        }
                    }
                }
            }
        });
        round
    }) else { return false };
    if round.changed {
        wake_all();
    }
    round.ingress_budget_exhausted
}

/// `(sockets in the table, smoltcp sockets alive)`: the leak check of the self-tests.
pub fn counts() -> (usize, usize) {
    let used = with_table(|table| table.socks.iter().flatten().count());
    let alive = netstack::with_stack(|stack| stack.socket_count()).unwrap_or(0);
    (used, alive)
}

pub static NETD_STOP: AtomicBool = AtomicBool::new(false);
static NETD_IRQ_TARGET: AtomicU8 = AtomicU8::new(NONE);

/// The device IRQ only makes the daemon runnable. Socket processing stays in thread context.
pub fn on_net_irq(frame: &mut Frame) {
    let target = NETD_IRQ_TARGET.load(Relaxed);
    if target != NONE {
        sched::wake_sleeper_from_irq(frame, target);
    }
}

pub extern "C" fn netd(_: usize) {
    #[cfg(feature="desktop-session")]
    sched::register_service(crate::sched_core::Service::Network);
    let saved = arch::irq_save();
    if sched::ticks_running() && crate::net::enable_rx_irq() {
        NETD_IRQ_TARGET.store(sched::current(), Relaxed);
    }
    arch::irq_restore(saved);

    #[cfg(feature = "server")]
    let mut next_link_check = 0;
    while !NETD_STOP.load(SeqCst) {
        #[cfg(feature = "server")]
        if crate::net::interface_count() > 1 {
            let now = crate::arch::timer::counter();
            if now >= next_link_check {
                crate::net::apply_link_policy();
                next_link_check = now.saturating_add(crate::arch::timer::frequency() / 4);
            }
        }
        let saved = arch::irq_save();
        // Commit the sleep before allowing an IRQ to acknowledge a packet arriving after the poll.
        // The timer also covers TCP deadlines, unavailable IRQs, and RX stalled behind TX completions.
        let slept = !netd_step() && sched::sleep_ticks(1);
        arch::irq_restore(saved);
        if !slept {
            sched::yield_now();
        }
    }
    NETD_IRQ_TARGET.store(NONE, Relaxed);
}

// ----------------------------------------------------------------------------------------------------------------
// System calls: 24 socket(net, kind), 25 listen(socket, port), 26 accept(socket), 27 connect(socket, ipv4, port).

use crate::arch::Frame;
use crate::caps::{rights, Handle, Object};
use crate::process::{cap_error, park_on_io, unpark_io, with_current};
use crate::sysabi::err;

/// The socket capability behind `raw` with the rights in `needed`, or the positive errno.
fn socket_of(process: &crate::process::Process, raw: u64, needed: u32) -> Result<SockId, u64> {
    let handle = sysabi::handle(raw).ok_or(sysabi::EBADF)?;
    match process.caps.require(Handle(handle), needed) {
        Ok(Object::Socket { slot, serial }) => Ok(SockId { slot, serial }),
        Ok(_) => Err(sysabi::EBADF),
        Err(error) => Err(0u64.wrapping_sub(cap_error(error))),
    }
}

pub fn syscall(frame: &mut Frame) {
    let [a0, a1, a2] = [frame.x[0], frame.x[1], frame.x[2]];
    unpark_io();
    match frame.x[8] {
        sysabi::SYS_SOCKET => frame.x[0] = sys_socket(a0, a1),
        sysabi::SYS_LISTEN => frame.x[0] = sys_listen(a0, a1),
        sysabi::SYS_ACCEPT => sys_accept(frame, a0),
        sysabi::SYS_CONNECT => sys_connect(frame, a0, a1, a2),
        #[cfg(feature = "desktop-session")]
        sysabi::SYS_CONNECT6 => sys_connect6(frame, a0, a1, a2),
        _ => frame.x[0] = err(sysabi::ENOSYS),
    }
}

/// `socket(net, kind)`: `kind` 1 = TCP stream. The result is a capability with `READ|WRITE|DUP`.
fn sys_socket(raw_net: u64, kind: u64) -> u64 {
    if kind != 1 {
        return err(sysabi::EINVAL);
    }
    let result = with_current(|process| -> Result<u64, u64> {
        let handle = sysabi::handle(raw_net).ok_or(sysabi::EBADF)?;
        match process.caps.require(Handle(handle), rights::NET) {
            Ok(Object::Net) => {}
            Ok(_) => return Err(sysabi::EBADF),
            Err(error) => return Err(0u64.wrapping_sub(cap_error(error))),
        }
        if !process.caps.has_free() {
            return Err(sysabi::EMFILE);
        }
        let id = create()?;
        // `create` counted the reference this capability represents.
        let cap = process.caps.insert(Object::Socket { slot: id.slot, serial: id.serial }, rights::READ | rights::WRITE | rights::DUP);
        match cap {
            Ok(cap) => Ok(u64::from(cap.0)),
            Err(_) => {
                release(id);
                Err(sysabi::EMFILE)
            }
        }
    });
    match result {
        Some(Ok(handle)) => handle,
        Some(Err(errno)) => err(errno),
        None => err(sysabi::EBADF),
    }
}

fn sys_listen(raw: u64, port: u64) -> u64 {
    let Ok(port) = u16::try_from(port) else { return err(sysabi::EINVAL) };
    let id = match with_current(|process| socket_of(process, raw, rights::WRITE)) {
        Some(Ok(id)) => id,
        Some(Err(errno)) => return err(errno),
        None => return err(sysabi::EBADF),
    };
    match listen(id, port) {
        Ok(()) => 0,
        Err(errno) => err(errno),
    }
}

fn sys_accept(frame: &mut Frame, raw: u64) {
    let checked = with_current(|process| -> Result<SockId, u64> {
        let id = socket_of(process, raw, rights::READ)?;
        if !process.caps.has_free() {
            return Err(sysabi::EMFILE);
        }
        Ok(id)
    });
    let id = match checked {
        Some(Ok(id)) => id,
        Some(Err(errno)) => {
            frame.x[0] = err(errno);
            return;
        }
        None => {
            frame.x[0] = err(sysabi::EBADF);
            return;
        }
    };
    match accept(id) {
        Ok(Some(new)) => {
            let inserted = with_current(|process| process.caps.insert(Object::Socket { slot: new.slot, serial: new.serial }, rights::READ | rights::WRITE | rights::DUP));
            frame.x[0] = match inserted {
                Some(Ok(cap)) => u64::from(cap.0),
                _ => {
                    release(new); // cannot happen: a free slot was checked
                    err(sysabi::EMFILE)
                }
            };
        }
        Ok(None) => park_on_io(frame, list_of(id)),
        Err(errno) => frame.x[0] = err(errno),
    }
}

fn sys_connect(frame: &mut Frame, raw: u64, ip: u64, port: u64) {
    let (Ok(ip), Ok(port)) = (u32::try_from(ip), u16::try_from(port)) else {
        frame.x[0] = err(sysabi::EINVAL);
        return;
    };
    let id = match with_current(|process| socket_of(process, raw, rights::WRITE)) {
        Some(Ok(id)) => id,
        Some(Err(errno)) => {
            frame.x[0] = err(errno);
            return;
        }
        None => {
            frame.x[0] = err(sysabi::EBADF);
            return;
        }
    };
    connect_result(frame, id, IpAddress::Ipv4(Ipv4Address::from(ip.to_be_bytes())), port);
}

#[cfg(feature = "desktop-session")]
fn sys_connect6(frame: &mut Frame, raw: u64, pointer: u64, port: u64) {
    let Ok(port) = u16::try_from(port) else { frame.x[0] = err(sysabi::EINVAL); return; };
    let target = with_current(|process| {
        let id = socket_of(process, raw, rights::WRITE)?;
        let mut bytes = [0; 16];
        crate::uaccess::copy_from_user(&process.space, pointer, &mut bytes).map_err(|_| sysabi::EFAULT)?;
        let address = smoltcp::wire::Ipv6Address::from(bytes);
        if port == 0 || address.is_unspecified() || address.is_multicast() {
            return Err(sysabi::EINVAL);
        }
        Ok((id, IpAddress::Ipv6(address)))
    }).unwrap_or(Err(sysabi::EBADF));
    match target {
        Ok((id, address)) => connect_result(frame, id, address, port),
        Err(errno) => frame.x[0] = err(errno),
    }
}

fn connect_result(frame: &mut Frame, id: SockId, address: IpAddress, port: u16) {
    match connect(id, address, port) {
        Io::Done(_) => frame.x[0] = 0,
        Io::Wait => park_on_io(frame, list_of(id)),
        Io::Fail(errno) => frame.x[0] = err(errno),
    }
}
