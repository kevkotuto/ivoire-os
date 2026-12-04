//! Socket argument validation and the refused connection. Capabilities: 0 = Console, 1 = Net. Exit code = first failed check.
#![no_std]
#![no_main]

use libivoire::{
    accept, cap_close, cap_dup, check, connect, initial_handle, listen, read, rights, socket, write, EADDRINUSE, EBADF, ECONNREFUSED, EINVAL,
    ENOTCONN, EPERM,
};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let (console, net) = (initial_handle(0), initial_handle(1));
    check!(1, socket(console) == EPERM); // a console is not a network capability
    check!(2, socket(0xdead) == EBADF);
    check!(3, libivoire::syscall2(libivoire::SYS_SOCKET, net, 2) == EINVAL); // only TCP streams exist
    let client = socket(net);
    check!(4, client > 0);
    let client = client as u64;
    let mut buffer = [0u8; 8];
    check!(5, write(client, b"x") == ENOTCONN && read(client, &mut buffer) == ENOTCONN); // not connected yet
    check!(6, connect(client, [10, 0, 2, 2], 1) == ECONNREFUSED); // nobody listens on port 1: the gateway resets
    check!(7, connect(client, [10, 0, 2, 2], 0) == EINVAL);
    // a listener
    let server = socket(net);
    check!(8, server > 0 && listen(server as u64, 0) == EINVAL && listen(server as u64, 7777) == 0);
    let server = server as u64;
    check!(9, listen(server, 7778) == EINVAL); // already listening
    let second = socket(net) as u64;
    check!(10, listen(second, 7777) == EADDRINUSE);
    check!(11, accept(second) == EINVAL && accept(0xdead) == EBADF); // not a listener; forged
    check!(12, write(server, b"x") == ENOTCONN && read(server, &mut buffer) == ENOTCONN);
    check!(13, connect(server, [10, 0, 2, 2], 80) == EINVAL); // a listener cannot connect
    // rights: a read-only copy cannot connect or listen, a write-only copy cannot accept
    let read_only = cap_dup(second, rights::READ) as u64;
    check!(14, connect(read_only, [10, 0, 2, 2], 1) == EPERM && listen(read_only, 9) == EPERM);
    let write_only = cap_dup(server, rights::WRITE) as u64;
    check!(15, accept(write_only) == EPERM);
    // closing a listener frees its port
    check!(16, cap_close(write_only) == 0 && cap_close(server) == 0);
    let again = socket(net) as u64;
    check!(17, listen(again, 7777) == 0);
    check!(18, cap_close(again) == 0 && cap_close(client) == 0 && cap_close(second) == 0 && cap_close(read_only) == 0);
    libivoire::exit(0)
}
