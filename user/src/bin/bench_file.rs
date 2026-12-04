//! tmpfs file throughput through an open stream (cursor, 256-byte blocks: the kernel serves at most 256 bytes per call),
//! one pass over a file of 1 MiB (the tmpfs maximum) per run of the program.
//! A command started by the shell cannot create or open a file for writing (its directory capabilities are read-only), and
//! `pread`/`pwrite`/`ftruncate` do not take stream capabilities, so the file comes from the shell's redirections and one
//! process can do exactly one pass (no rewind). The host therefore runs the program many times and sums the passes.
//! `bench_file write > /tmp/bench_file`: 4096 `write`s of 256 bytes on stdout (the JSON line goes to STDERR).
//! `bench_file read < /tmp/bench_file`: `read`s of 256 bytes on stdin until the end (it must hold exactly 1 MiB); JSON on stdout.
//! The window starts at the program's first instruction, NOT on a tick edge: with a 10 ms tick the error of one pass is
//! up to one tick either way, and it only averages out over many passes.
#![no_std]
#![no_main]

use libivoire::{read, stdio, write};

#[path = "../bench_common.rs"]
mod common;

const MIB: u64 = 1 << 20;

fn fail(text: &[u8]) -> ! {
    libivoire::complain(b"bench_file", text);
    libivoire::exit(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let (mode, _) = common::mode_and_ticks(&mut block, common::DEFAULT_TICKS);
    let mut data = [b'x'; 256];
    data[255] = b'\n';
    let mut buffer = [0u8; 256];
    match mode {
        b"write" => {
            let start = common::now();
            for _ in 0..MIB / 256 {
                if write(stdio::STDOUT, &data) != 256 {
                    fail(b"short or failed write (stdout must be a fresh file: bench_file write > f)");
                }
            }
            common::emit_on(stdio::STDERR, b"file_write_256_pass", MIB, common::now() - start, b"bytes")
        }
        b"read" => {
            let start = common::now();
            let mut total = 0u64;
            loop {
                let got = read(stdio::STDIN, &mut buffer);
                if got < 0 {
                    fail(b"read failed (stdin must be the file: bench_file read < f)");
                }
                if got == 0 {
                    break;
                }
                total += got as u64;
            }
            let ticks = common::now() - start;
            if total != MIB {
                fail(b"the file must hold exactly 1 MiB");
            }
            common::emit(b"file_read_256_pass", MIB, ticks, b"bytes")
        }
        _ => common::usage(b"usage: bench_file write > /tmp/f  |  bench_file read < /tmp/f"),
    }
}
