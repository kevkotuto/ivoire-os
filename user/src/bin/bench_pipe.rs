//! Pipe throughput, 256-byte writes (a pipe holds 4096 bytes).
//! `bench_pipe self [ticks]`: one process fills the pipe with 16 writes, then drains it with 16 reads of 256 (no switch).
//! `bench_pipe writer | bench_pipe reader [ticks]`: two processes; the writer writes 256 bytes in a loop until the write
//! fails (the reader left), the reader reads up to 256 bytes per call (the kernel serves at most 256 bytes per read or write call) and counts them. Blocking and wake-ups included.
#![no_std]
#![no_main]

use libivoire::{pipe, read, stdio, write, write_all};

#[path = "../bench_common.rs"]
mod common;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let (mode, window) = common::mode_and_ticks(&mut block, common::DEFAULT_TICKS);
    let chunk = [0x5au8; 256];
    match mode {
        b"writer" => loop {
            if !write_all(stdio::STDOUT, &chunk) {
                libivoire::exit(0);
            }
        },
        b"reader" => {
            let mut buffer = [0u8; 256];
            let start = common::sync_tick();
            let mut bytes = 0u64;
            let mut reads = 0u32;
            loop {
                let got = read(stdio::STDIN, &mut buffer);
                if got <= 0 {
                    libivoire::complain(b"bench_pipe", b"the writer is missing (use: bench_pipe writer | bench_pipe reader)");
                    libivoire::exit(1);
                }
                bytes += got as u64;
                reads += 1;
                if reads % 64 == 0 {
                    let elapsed = common::now() - start;
                    if elapsed >= window {
                        common::emit(b"pipe_two_processes", bytes, elapsed, b"bytes");
                    }
                }
            }
        }
        b"self" => {
            let mut ends = [0u64; 2];
            if pipe(&mut ends) != 0 {
                libivoire::exit(1);
            }
            let mut sink = [0u8; 256];
            let start = common::sync_tick();
            let mut bytes = 0u64;
            loop {
                for _ in 0..16 {
                    if write(ends[1], &chunk) != 256 {
                        libivoire::exit(1);
                    }
                }
                for _ in 0..16 {
                    if read(ends[0], &mut sink) != 256 {
                        libivoire::exit(1);
                    }
                }
                bytes += 4096;
                if bytes % (4096 * 16) == 0 {
                    let elapsed = common::now() - start;
                    if elapsed >= window {
                        common::emit(b"pipe_one_process", bytes, elapsed, b"bytes");
                    }
                }
            }
        }
        _ => common::usage(b"usage: bench_pipe self [ticks] | bench_pipe writer | bench_pipe reader [ticks]"),
    }
}
