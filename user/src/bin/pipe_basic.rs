//! Pipe contract, single process. Capabilities: 0 = Console, 1 = Spawner. Exit code = first failed check.
#![no_std]
#![no_main]

use libivoire::{cap_close, cap_dup, check, pipe, read, rights, write, EBADF, EFAULT, EPERM, EPIPE};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut ends = [0u64; 2];
    check!(1, pipe(&mut ends) == 0 && ends[0] != ends[1] && ends[0] > 0xffff);
    let (reader, writer) = (ends[0], ends[1]);
    let mut buffer = [0u8; 16];
    check!(2, write(writer, b"hello") == 5);
    check!(3, read(writer, &mut buffer) == EPERM); // the write end cannot read
    check!(4, write(reader, b"x") == EPERM); // the read end cannot write
    check!(5, libivoire::read_raw(reader, 0x7f_0000_0000 - 2, 8) == EFAULT); // bad destination: nothing is consumed
    check!(6, read(reader, &mut buffer) == 5 && &buffer[..5] == b"hello");
    check!(7, read(0xdead, &mut buffer) == EBADF && read(libivoire::initial_handle(0), &mut buffer) == EPERM); // forged; a console has no READ right
    check!(8, libivoire::read_raw(reader, 0, 0) == 0 && write(writer, b"") == 0);
    // a duplicate keeps the pipe (and the write end) alive: no end of file yet
    let spare = cap_dup(writer, rights::WRITE);
    check!(9, spare > 0 && cap_close(writer) == 0);
    check!(10, write(spare as u64, b"ab") == 2);
    check!(11, cap_close(spare as u64) == 0); // the last writer leaves: data first, then end of file
    check!(12, read(reader, &mut buffer) == 2 && &buffer[..2] == b"ab");
    check!(13, read(reader, &mut buffer) == 0 && read(reader, &mut buffer) == 0);
    // a second pipe: writing with no reader left is a broken pipe
    check!(14, pipe(&mut ends) == 0);
    check!(15, cap_close(ends[0]) == 0);
    check!(16, write(ends[1], b"x") == EPIPE);
    check!(17, cap_close(ends[1]) == 0 && write(ends[1], b"x") == EBADF);
    // capacity: a full pipe accepts 4096 bytes in 256-byte writes, then a reader frees room
    check!(18, pipe(&mut ends) == 0);
    let chunk = [7u8; 256];
    for _ in 0..16 {
        check!(19, write(ends[1], &chunk) == 256);
    }
    check!(20, read(ends[0], &mut buffer) == 16);
    check!(21, write(ends[1], &chunk) == 16); // only 16 bytes of room: a short write
    // a full capability table: `pipe` fails as a whole and creates nothing
    let mut last = 0;
    for _ in 0..40 {
        last = cap_dup(libivoire::initial_handle(0), rights::WRITE);
        if last < 0 {
            break;
        }
    }
    check!(22, last == libivoire::EMFILE);
    check!(23, pipe(&mut ends) == libivoire::EMFILE);
    libivoire::exit(0)
}
