//! Pure decisions of the system-call ABI v1 (no `unsafe`, `core` only, host-testable): error numbers, handle decoding,
//! console filtering, write bounds and the `brk` plan. The kernel glue (`process.rs`) only moves the bytes.
//!
//! Frozen contract (see `docs/abi/syscalls-v1.md`): `svc #0`, number in the full 64-bit `x8`, arguments `x0..x5`, result
//! in `x0` (a value `>= 0` or `-errno`); every other register is preserved.
#![allow(dead_code)]

pub const ABI_VERSION: u64 = 1;
pub const PAGE: u64 = 4096;

pub const EPERM: u64 = 1;
pub const ECHILD: u64 = 10;
pub const EBADF: u64 = 9;
pub const EAGAIN: u64 = 11;
pub const ENOMEM: u64 = 12;
pub const EFAULT: u64 = 14;
pub const EINVAL: u64 = 22;
pub const EMFILE: u64 = 24;
pub const ENOENT: u64 = 2;
pub const EEXIST: u64 = 17;
pub const ENOTDIR: u64 = 20;
pub const EISDIR: u64 = 21;
pub const ENOSPC: u64 = 28;
pub const EPIPE: u64 = 32;
pub const ENOTEMPTY: u64 = 39;
pub const EIO: u64 = 5;
pub const ENODEV: u64 = 19;
pub const ENOSYS: u64 = 38;
pub const EADDRINUSE: u64 = 98;
pub const ECONNRESET: u64 = 104;
pub const ENOTCONN: u64 = 107;
pub const ECONNREFUSED: u64 = 111;

/// The `x0` value for `-errno`.
pub const fn err(errno: u64) -> u64 {
    (errno as i64).wrapping_neg() as u64
}

pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_GETPID: u64 = 2;
pub const SYS_CLOCK_TICKS: u64 = 3;
pub const SYS_WRITE: u64 = 4;
pub const SYS_ABI_VERSION: u64 = 5;
pub const SYS_CAP_DUP: u64 = 6;
pub const SYS_CAP_CLOSE: u64 = 7;
pub const SYS_BRK: u64 = 8;
pub const SYS_SPAWN: u64 = 9;
pub const SYS_WAIT: u64 = 10;
pub const SYS_KILL: u64 = 11;
pub const SYS_SLEEP_UNTIL: u64 = 12;
pub const SYS_PIPE: u64 = 13;
pub const SYS_READ: u64 = 14;
pub const SYS_OPENAT: u64 = 15;
pub const SYS_PREAD: u64 = 16;
pub const SYS_PWRITE: u64 = 17;
pub const SYS_FSTAT: u64 = 18;
pub const SYS_READDIR: u64 = 19;
pub const SYS_MKDIR: u64 = 20;
pub const SYS_UNLINK: u64 = 21;
pub const SYS_FTRUNCATE: u64 = 22;
pub const SYS_SPAWN_FILE: u64 = 23;
pub const SYS_SOCKET: u64 = 24;
pub const SYS_LISTEN: u64 = 25;
pub const SYS_ACCEPT: u64 = 26;
pub const SYS_CONNECT: u64 = 27;
pub const SYS_TRY_WAIT: u64 = 28;
pub const SYS_FSYNC: u64 = 29;
pub const SYS_SYSINFO: u64 = 30;
pub const SYS_TASK_SNAPSHOT: u64 = 31;
pub const SYS_VOLUME_EJECT: u64 = 32;
pub const SYS_VOLUME_EXPORT: u64 = 33;
pub const SYS_GETRANDOM: u64 = 34;
pub const SYS_ADMIN_SSH_CONFIG: u64 = 35;
pub const SYS_LANGUAGE: u64 = 36;
pub const SYS_IVLIB_SYMBOL: u64 = 37;
pub const SYS_CONNECT6: u64 = 38;

pub const TASK_SNAPSHOT_SLOTS: usize = 64;
pub const TASK_SNAPSHOT_BYTES: usize = 64 + TASK_SNAPSHOT_SLOTS;
pub const TASK_READY: u8 = 1;
pub const TASK_RUNNING: u8 = 2;
pub const TASK_BLOCKED: u8 = 3;
pub const TASK_SLEEPING: u8 = 4;

/// A handle is a 32-bit value; the register is 64 bits wide and every bit counts (no truncation: `1 << 32 | h` is not `h`).
pub fn handle(raw: u64) -> Option<u32> {
    u32::try_from(raw).ok()
}

/// Rights are a 32-bit mask for the same reason.
pub fn rights(raw: u64) -> Option<u32> {
    u32::try_from(raw).ok()
}

/// Longest read or write served per call; a longer request is a short write, never an allocation proportional to `len`.
pub const WRITE_MAX: usize = 256;

pub fn write_len(requested: u64) -> usize {
    core::cmp::min(requested, WRITE_MAX as u64) as usize
}

/// Console filter: a process must not drive the terminal (escape sequences, cursor, bell, ...). Printable ASCII, `\n`
/// and `\t` pass; everything else (controls, `0x7f`, bytes >= 0x80) becomes `?`. The output is always valid ASCII.
pub fn filter(byte: u8) -> u8 {
    match byte {
        b'\n' | b'\t' | 0x20..=0x7e => byte,
        _ => b'?',
    }
}

/// Every console line written by a process starts with `[pid] `, so a process can never forge a kernel or test line
/// (`PASS`, `DIAG ...`): whatever it writes, the line it starts is prefixed. A line left open by one process is
/// terminated before another process writes.
pub struct LinePrefix {
    at_line_start: bool,
    last_pid: u32,
}

impl LinePrefix {
    pub const fn new() -> LinePrefix {
        LinePrefix { at_line_start: true, last_pid: 0 }
    }

    /// Feed one (already filtered) byte written by `pid`; `emit` receives the bytes to print.
    pub fn feed(&mut self, pid: u32, byte: u8, mut emit: impl FnMut(u8)) {
        if !self.at_line_start && pid != self.last_pid {
            emit(b'\n');
            self.at_line_start = true;
        }
        if self.at_line_start {
            emit(b'[');
            let mut digits = [0u8; 10];
            let (mut n, mut value) = (0, pid);
            loop {
                digits[n] = b'0' + (value % 10) as u8;
                n += 1;
                value /= 10;
                if value == 0 {
                    break;
                }
            }
            while n > 0 {
                n -= 1;
                emit(digits[n]);
            }
            emit(b']');
            emit(b' ');
            self.at_line_start = false;
        }
        self.last_pid = pid;
        emit(byte);
        if byte == b'\n' {
            self.at_line_start = true;
        }
    }
}

/// The break of a process: `[start, cur)` is its heap, pages up to `mapped` exist, `limit` is the end of the allowed region.
/// `start`, `mapped` and `limit` are page aligned; `start <= cur <= mapped <= limit` (`cur` may sit inside the last mapped page).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heap {
    pub start: u64,
    pub cur: u64,
    pub mapped: u64,
    pub limit: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrkPlan {
    pub new_cur: u64,
    pub map_from: u64,
    pub map_to: u64,
}

/// `brk(0)` reports the current break. A growth maps the missing pages (`map_from..map_to`); shrinking is refused
/// (`EINVAL`: unmapped-then-regrown pages would have to be re-zeroed, and nothing needs it yet); beyond `limit` is `ENOMEM`.
pub fn brk_plan(heap: &Heap, addr: u64) -> Result<BrkPlan, u64> {
    if addr == 0 {
        return Ok(BrkPlan { new_cur: heap.cur, map_from: heap.mapped, map_to: heap.mapped });
    }
    if addr < heap.cur {
        return Err(EINVAL);
    }
    if addr > heap.limit {
        return Err(ENOMEM);
    }
    let to = (addr + PAGE - 1) & !(PAGE - 1); // addr <= limit < 2^39: no overflow
    Ok(BrkPlan { new_cur: addr, map_from: heap.mapped, map_to: core::cmp::max(heap.mapped, to) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_negative_errno() {
        assert_eq!(err(ENOSYS) as i64, -38);
        assert_eq!(err(EFAULT) as i64, -14);
        assert!(err(EPERM) > u64::MAX / 2);
    }

    #[test]
    fn handles_and_rights_use_every_bit_of_the_register() {
        assert_eq!(handle(0x1_0000), Some(0x1_0000));
        assert_eq!(handle(0x1_0001_0000), None, "bit 32 set: not the handle with the low half");
        assert_eq!(handle(u64::MAX), None);
        assert_eq!(rights(0x8), Some(8));
        assert_eq!(rights(1 << 32 | 8), None);
    }

    #[test]
    fn write_length_is_bounded() {
        assert_eq!((write_len(0), write_len(1), write_len(256), write_len(257)), (0, 1, 256, 256));
        assert_eq!(write_len(u64::MAX), 256);
        assert_eq!(write_len(1 << 40), 256);
    }

    #[test]
    fn filter_passes_text_and_replaces_everything_else() {
        for byte in 0..=255u8 {
            let out = filter(byte);
            let keep = byte == b'\n' || byte == b'\t' || (0x20..=0x7e).contains(&byte);
            assert_eq!(out, if keep { byte } else { b'?' }, "{byte:#x}");
            assert!(out.is_ascii());
        }
        assert_eq!(filter(0x1b), b'?', "ESC");
        assert_eq!(filter(0x07), b'?', "BEL");
        assert_eq!(filter(0x0d), b'?', "CR");
        assert_eq!(filter(0x7f), b'?', "DEL");
        assert_eq!(filter(0xc3), b'?');
    }

    fn run(prefix: &mut LinePrefix, pid: u32, text: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        for &byte in text {
            prefix.feed(pid, byte, |b| out.push(b));
        }
        out
    }

    #[test]
    fn every_line_a_process_writes_carries_its_pid() {
        let mut p = LinePrefix::new();
        assert_eq!(run(&mut p, 7, b"ab\ncd"), b"[7] ab\n[7] cd");
        assert_eq!(run(&mut p, 7, b"ef\n"), b"ef\n", "same process, same open line: no second prefix");
        // a forged marker is just the text after the prefix
        assert_eq!(run(&mut p, 12, b"\nSELFTEST x PASS\n"), b"[12] \n[12] SELFTEST x PASS\n");
        // another process cannot continue a line left open by the first one
        let mut p = LinePrefix::new();
        assert_eq!(run(&mut p, 3, b"open"), b"[3] open");
        assert_eq!(run(&mut p, 4, b"x\n"), b"\n[4] x\n");
        assert_eq!(run(&mut LinePrefix::new(), 0, b"z"), b"[0] z");
        assert_eq!(run(&mut LinePrefix::new(), 4_294_967_295, b"z"), b"[4294967295] z");
    }

    fn heap() -> Heap {
        Heap { start: 0x50_0000, cur: 0x50_0000, mapped: 0x50_0000, limit: 0x50_0000 + 256 * PAGE }
    }

    #[test]
    fn brk_query_grow_refuse() {
        let h = heap();
        assert_eq!(brk_plan(&h, 0), Ok(BrkPlan { new_cur: 0x50_0000, map_from: 0x50_0000, map_to: 0x50_0000 }));
        // growth by one byte maps one page; the break may sit inside the last page
        assert_eq!(brk_plan(&h, 0x50_0001), Ok(BrkPlan { new_cur: 0x50_0001, map_from: 0x50_0000, map_to: 0x50_1000 }));
        let grown = Heap { cur: 0x50_0001, mapped: 0x50_1000, ..h };
        assert_eq!(brk_plan(&grown, 0x50_0fff), Ok(BrkPlan { new_cur: 0x50_0fff, map_from: 0x50_1000, map_to: 0x50_1000 }), "same page: nothing to map");
        assert_eq!(brk_plan(&grown, 0x50_1001), Ok(BrkPlan { new_cur: 0x50_1001, map_from: 0x50_1000, map_to: 0x50_2000 }));
        // exact limit is allowed, one byte more is not
        assert_eq!(brk_plan(&h, h.limit).map(|p| p.map_to), Ok(h.limit));
        assert_eq!(brk_plan(&h, h.limit + 1), Err(ENOMEM));
        assert_eq!(brk_plan(&h, u64::MAX), Err(ENOMEM));
        // no shrinking, and nothing below the start
        assert_eq!(brk_plan(&grown, 0x50_0000), Err(EINVAL));
        assert_eq!(brk_plan(&grown, 1), Err(EINVAL));
    }

    #[test]
    fn brk_after_a_failed_growth_resumes_where_it_stopped() {
        // `mapped` advanced (2 pages mapped) but `cur` did not: the retry only maps what is missing.
        let h = Heap { cur: 0x50_0000, mapped: 0x50_2000, ..heap() };
        assert_eq!(brk_plan(&h, 0x50_4000), Ok(BrkPlan { new_cur: 0x50_4000, map_from: 0x50_2000, map_to: 0x50_4000 }));
        assert_eq!(brk_plan(&h, 0x50_1000), Ok(BrkPlan { new_cur: 0x50_1000, map_from: 0x50_2000, map_to: 0x50_2000 }));
    }
}
