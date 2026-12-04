//! Open files with a cursor (`open::STREAM`): `read`/`write` on a file capability, shared cursors, append, rights, inheritance.
//! Capabilities: 0 = Console, 1 = Spawner, 2 = the root directory. Exit code = number of the first failed check.
#![no_std]
#![no_main]

use libivoire::{cap_close, cap_dup, check, fstat, initial_handle, open, openat, pread, read, rights, spawn_file, unlink, wait, write, write_all, EINVAL};

fn size_of(handle: u64) -> u64 {
    let mut stat = [0u64; 3];
    if fstat(handle, &mut stat) == 0 { stat[1] } else { u64::MAX }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let (spawner, root) = (initial_handle(1), initial_handle(2));
    let mut buffer = [0u8; 64];
    let mut status = 0i64;
    // writes move the cursor: two writes land one after the other
    let out = openat(root, b"tmp/s1", open::CREATE | open::TRUNC | open::WRITE | open::STREAM);
    check!(1, out > 0);
    let out = out as u64;
    check!(2, write_all(out, b"hello ") && write_all(out, b"world"));
    let node = openat(root, b"tmp/s1", open::READ);
    check!(3, node > 0 && size_of(node as u64) == 11 && pread(node as u64, &mut buffer, 0) == 11 && &buffer[..11] == b"hello world");
    // reads move the cursor, and 0 means the end
    let input = openat(root, b"tmp/s1", open::READ | open::STREAM);
    check!(4, input > 0);
    let input = input as u64;
    check!(5, read(input, &mut buffer[..5]) == 5 && &buffer[..5] == b"hello");
    check!(6, read(input, &mut buffer) == 6 && &buffer[..6] == b" world");
    check!(7, read(input, &mut buffer) == 0 && read(input, &mut buffer) == 0);
    // a duplicated capability shares the cursor; a second open has its own
    let again = openat(root, b"tmp/s1", open::READ | open::STREAM) as u64;
    let twin = cap_dup(again, rights::READ);
    check!(8, twin > 0);
    check!(9, read(again, &mut buffer[..3]) == 3 && &buffer[..3] == b"hel");
    check!(10, read(twin as u64, &mut buffer[..3]) == 3 && &buffer[..3] == b"lo ");
    let fresh = openat(root, b"tmp/s1", open::READ | open::STREAM) as u64;
    check!(11, read(fresh, &mut buffer[..2]) == 2 && &buffer[..2] == b"he");
    check!(12, cap_close(again) == 0 && read(twin as u64, &mut buffer[..2]) == 2 && &buffer[..2] == b"wo"); // the open outlives one copy
    // rights: a read-only stream cannot write, a write-only stream cannot read
    check!(13, write(input, b"x") < 0 && size_of(node as u64) == 11);
    check!(14, read(out, &mut buffer) < 0);
    // TRUNC empties the file, no TRUNC keeps it and starts at 0 (overwrites)
    let over = openat(root, b"tmp/s1", open::WRITE | open::STREAM);
    check!(15, over > 0 && write_all(over as u64, b"HE") && size_of(node as u64) == 11);
    check!(16, pread(node as u64, &mut buffer, 0) == 11 && &buffer[..11] == b"HEllo world");
    let cut = openat(root, b"tmp/s1", open::WRITE | open::TRUNC | open::STREAM);
    check!(17, cut > 0 && size_of(node as u64) == 0);
    // append: writes go to the end whatever the other writers did, and two appenders do not overwrite each other
    let a = openat(root, b"tmp/log", open::CREATE | open::TRUNC | open::WRITE | open::STREAM | open::APPEND) as u64;
    let b = openat(root, b"tmp/log", open::WRITE | open::STREAM | open::APPEND) as u64;
    let log = openat(root, b"tmp/log", open::READ) as u64;
    let mut i = 0;
    while i < 10 {
        check!(18, write_all(a, b"A") && write_all(b, b"BB"));
        i += 1;
    }
    check!(19, size_of(log) == 30 && pread(log, &mut buffer, 0) == 30);
    check!(20, buffer[..30].chunks(3).all(|c| c == b"ABB"));
    // without APPEND the second writer starts at 0 and overwrites: the difference is real
    let p = openat(root, b"tmp/log", open::WRITE | open::STREAM) as u64;
    check!(21, write_all(p, b"zz") && pread(log, &mut buffer, 0) == 30 && &buffer[..3] == b"zzB");
    // bad combinations
    check!(22, openat(root, b"tmp/log", open::WRITE | open::APPEND) == EINVAL); // APPEND needs STREAM
    check!(23, openat(root, b"tmp/log", open::READ | open::STREAM | open::APPEND) == EINVAL); // ...and WRITE
    check!(24, openat(root, b"tmp/log", open::STREAM) == EINVAL); // no right asked
    check!(25, openat(root, b"tmp/log", open::READ | open::EXEC | open::STREAM) == EINVAL);
    check!(26, openat(root, b"tmp", open::READ | open::STREAM) < 0 && openat(root, b"tmp", open::READ | open::DIR | open::STREAM) == EINVAL);
    check!(27, openat(root, b"tmp/nothing", open::READ | open::STREAM) < 0);
    // a stream survives its name: unlink, then still read (the open file holds its own reference on the node)
    let ghost = openat(root, b"tmp/ghost", open::CREATE | open::READ | open::WRITE | open::STREAM) as u64;
    let ghost_in = openat(root, b"tmp/ghost", open::READ | open::STREAM) as u64;
    check!(28, write_all(ghost, b"boo") && unlink(root, b"tmp/ghost") == 0);
    check!(29, read(ghost_in, &mut buffer) == 3 && &buffer[..3] == b"boo" && openat(root, b"tmp/ghost", open::READ) < 0);
    // inheritance: a child writes to the stream it was given as its capability 0, at the shared cursor
    let shared = openat(root, b"tmp/child_out", open::CREATE | open::TRUNC | open::READ | open::WRITE | open::STREAM) as u64;
    check!(30, write_all(shared, b"A"));
    let program = openat(root, b"bin/hello_println", open::READ | open::EXEC);
    check!(31, program > 0);
    let child = spawn_file(spawner, program as u64, &[(shared, rights::WRITE)]);
    check!(32, child > 0 && wait(child as u64, &mut status) == 0 && status == 0);
    check!(33, write_all(shared, b"Z"));
    let result = openat(root, b"tmp/child_out", open::READ);
    let length = size_of(result as u64) as usize;
    check!(34, length > 600 && length < 640);
    let mut tail = [0u8; 2];
    check!(35, pread(result as u64, &mut buffer[..8], 0) == 8 && &buffer[..8] == b"Ahello 4");
    check!(36, pread(result as u64, &mut tail, length as u64 - 2) == 2 && tail == *b"\nZ");
    // a cursor left past the end by someone else's truncation: the gap is zeros, as with `pwrite` far past the end
    let writer = openat(root, b"tmp/gap", open::CREATE | open::TRUNC | open::READ | open::WRITE | open::STREAM) as u64;
    check!(38, write_all(writer, b"0123456789"));
    let other = openat(root, b"tmp/gap", open::WRITE | open::TRUNC) as u64;
    let probe = openat(root, b"tmp/gap", open::READ) as u64;
    check!(39, size_of(probe) == 0 && cap_close(other) == 0);
    check!(40, write_all(writer, b"ab"));
    check!(41, size_of(probe) == 12 && pread(probe, &mut buffer, 0) == 12 && buffer[..10] == [0; 10] && &buffer[10..12] == b"ab");
    check!(42, cap_close(probe) == 0 && cap_close(writer) == 0 && unlink(root, b"tmp/gap") == 0);
    // everything is released: closing the last capability of each open leaves nothing for the kernel to count
    for handle in [out, input, twin as u64, fresh, over as u64, cut as u64, a, b, p, ghost, ghost_in, shared] {
        check!(37, cap_close(handle) == 0);
    }
    libivoire::exit(0)
}
