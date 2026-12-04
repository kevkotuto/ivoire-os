//! Shared by the `bench_*` programs (included with `#[path]`, so `libivoire` itself is untouched).
//! Every benchmark prints ONE JSON line on stdout: `{"bench":"name","iterations":N,"ticks":T,"unit":"u"}`.
//! `ticks` is the elapsed time in 100 Hz clock ticks, `iterations` counts `unit`s done in that time.
#![allow(dead_code)]

use libivoire::{argv, clock_ticks, stdio, write_all};

/// Default measurement window: 300 ticks = 3 s.
pub const DEFAULT_TICKS: u64 = 300;

pub fn now() -> u64 {
    clock_ticks() as u64
}

/// Waits for the start of a fresh tick so a window begins on a tick edge (error at most one tick at each end).
pub fn sync_tick() -> u64 {
    let first = now();
    loop {
        let t = now();
        if t != first {
            return t;
        }
    }
}

pub fn parse(word: &[u8]) -> Option<u64> {
    if word.is_empty() || word.len() > 9 || !word.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(word.iter().fold(0u64, |n, &b| n * 10 + u64::from(b - b'0')))
}

/// The mode word (argument 1) and the window length in ticks (argument 2, default 300).
pub fn mode_and_ticks<'a>(block: &'a mut [u8; libivoire::argv::ARGS_MAX], default_ticks: u64) -> (&'a [u8], u64) {
    let mut words = argv(block);
    words.next();
    let mode = words.next().unwrap_or(b"");
    let ticks = match words.next() {
        Some(word) => match parse(word) {
            Some(t) if t > 0 => t,
            _ => {
                libivoire::complain(b"bench", b"ticks must be a positive number");
                libivoire::exit(2)
            }
        },
        None => default_ticks,
    };
    (mode, ticks)
}

struct Line {
    bytes: [u8; 160],
    len: usize,
}

impl Line {
    fn new() -> Line {
        Line { bytes: [0; 160], len: 0 }
    }
    fn text(&mut self, text: &[u8]) {
        self.bytes[self.len..self.len + text.len()].copy_from_slice(text);
        self.len += text.len();
    }
    fn number(&mut self, mut n: u64) {
        let mut digits = [0u8; 20];
        let mut i = digits.len();
        loop {
            i -= 1;
            digits[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.text(&digits[i..]);
    }
    fn send(&self, handle: u64) -> ! {
        if write_all(handle, &self.bytes[..self.len]) { libivoire::exit(0) } else { libivoire::exit(1) }
    }
}

pub fn emit(bench: &[u8], iterations: u64, ticks: u64, unit: &[u8]) -> ! {
    emit_on(stdio::STDOUT, bench, iterations, ticks, unit)
}

/// Same line on another capability (stderr, when stdout has been redirected to a file the program works on).
pub fn emit_on(handle: u64, bench: &[u8], iterations: u64, ticks: u64, unit: &[u8]) -> ! {
    let mut line = Line::new();
    line.text(b"{\"bench\":\"");
    line.text(bench);
    line.text(b"\",\"iterations\":");
    line.number(iterations);
    line.text(b",\"ticks\":");
    line.number(ticks);
    line.text(b",\"unit\":\"");
    line.text(unit);
    line.text(b"\"}\n");
    line.send(handle)
}

/// `{"progress_ticks":T}` (not a result): lets a driver that repeats a measurement know when to stop.
pub fn emit_progress(ticks: u64) -> ! {
    let mut line = Line::new();
    line.text(b"{\"progress_ticks\":");
    line.number(ticks);
    line.text(b"}\n");
    line.send(stdio::STDERR)
}

/// `{"tick":T}`: a stopwatch reading for the host (`bench_spawn`).
pub fn emit_tick(ticks: u64) -> ! {
    let mut line = Line::new();
    line.text(b"{\"tick\":");
    line.number(ticks);
    line.text(b"}\n");
    line.send(stdio::STDOUT)
}

pub fn usage(text: &[u8]) -> ! {
    libivoire::complain(b"bench", text);
    libivoire::exit(2)
}
