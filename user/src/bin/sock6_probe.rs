//! Test-only consumer of the public IPv6 socket ABI; the peer is another isolated ivOS VM.
#![no_std]
#![no_main]

use libivoire::{
    cap_close, cap_dup, check, connect6, initial_handle, read, rights, socket, write_all,
};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let handle = socket(initial_handle(1));
    check!(1, handle >= 0);
    let handle = handle as u64;
    // EUI-64 link-local address of the peer MAC 52:54:00:00:00:01.
    let peer = [
        0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0x50, 0x54, 0, 0xff, 0xfe, 0, 0, 1,
    ];
    check!(2, connect6(handle, &peer, 0) == libivoire::EINVAL);
    check!(3, connect6(handle, &[0; 16], 7) == libivoire::EINVAL);
    check!(
        4,
        libivoire::syscall3(libivoire::SYS_CONNECT6, handle, 0, 7) == -14
    );
    let read_only = cap_dup(handle, rights::READ);
    check!(
        5,
        read_only >= 0 && connect6(read_only as u64, &peer, 7) == libivoire::EPERM
    );
    cap_close(read_only as u64);
    check!(6, connect6(handle, &peer, 7) == 0);
    let text = b"ivOS IPv6 EL0 echo";
    check!(7, write_all(handle, text));
    let mut echoed = [0; 18];
    let mut done = 0;
    while done < echoed.len() {
        let n = read(handle, &mut echoed[done..]);
        check!(8, n > 0);
        done += n as usize;
    }
    check!(9, &echoed == text);
    cap_close(handle);
    libivoire::exit(0)
}
