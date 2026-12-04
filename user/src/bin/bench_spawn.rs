//! `bench_spawn`: prints `{"tick":T}`, the guest clock, and exits. It is a stopwatch for the HOST harness.
//! A command started by the shell holds no spawner capability, so "spawn + run + wait of a trivial process" can only be
//! measured through the shell: the host sends a line `bench_spawn;true;true;...;true;bench_spawn` (150 `true`) and takes
//! the difference of the two ticks. That difference covers about 151 spawn/run/exit/wait cycles (150 `true`, plus the
//! second stopwatch up to its clock read and the first one's exit) and includes the shell's parsing and execution
//! machinery, the ELF load from tmpfs and the output of the first tick through the socket. It is NOT the cost of the bare
//! `spawn` system call.
#![no_std]
#![no_main]

#[path = "../bench_common.rs"]
mod common;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    common::emit_tick(common::now())
}
