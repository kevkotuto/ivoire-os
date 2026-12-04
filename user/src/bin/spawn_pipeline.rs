//! A three-stage pipeline wired by the parent: source | filter | sink. Capabilities: 0 = Console, 1 = Spawner.
//! The parent closes its own copies of the pipe ends: without that no end of file would ever arrive.
#![no_std]
#![no_main]

use libivoire::{cap_close, check, initial_handle, pipe, program, rights, spawn, wait};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let spawner = initial_handle(1);
    let (mut first, mut second) = ([0u64; 2], [0u64; 2]);
    check!(1, pipe(&mut first) == 0 && pipe(&mut second) == 0);
    // Consumers first: they run first, find their pipe empty and park; the producer then wakes them one after the other,
    // and has to wait itself when the 4 KiB pipe is full.
    let sink = spawn(spawner, program::PIPE_SINK, &[(second[0], rights::READ)]);
    let filter = spawn(spawner, program::PIPE_FILTER, &[(first[0], rights::READ), (second[1], rights::WRITE)]);
    let source = spawn(spawner, program::PIPE_SOURCE, &[(first[1], rights::WRITE)]);
    check!(2, source > 0 && filter > 0 && sink > 0);
    for end in [first[0], first[1], second[0], second[1]] {
        check!(3, cap_close(end) == 0);
    }
    let mut status = -1i64;
    for (step, stage) in [(4, source), (5, filter), (6, sink)] {
        status = -1;
        check!(step, wait(stage as u64, &mut status) == 0 && status == 0);
    }
    let _ = status;
    libivoire::exit(0)
}
