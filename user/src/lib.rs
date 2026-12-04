//! Minimal user-space runtime (ABI v0: `svc #0`, number in x8, arguments x0.., result in x0).
#![no_std]

use core::arch::asm;

#[cfg(all(feature = "ssh-admin", feature = "lab-shell-insecure"))]
compile_error!("ssh-admin and lab-shell-insecure are mutually exclusive");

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
pub const SYS_CONNECT6: u64 = 38;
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
pub const ADMIN_SSH_CONFIG_SIZE: usize = 320;

pub const EPERM: i64 = -1;
pub const ENOENT: i64 = -2;
pub const EBADF: i64 = -9;
pub const EEXIST: i64 = -17;
pub const ENOTDIR: i64 = -20;
pub const ENOTEMPTY: i64 = -39;
pub const EAGAIN: i64 = -11;
pub const ENOMEM: i64 = -12;
pub const EMFILE: i64 = -24;
pub const EADDRINUSE: i64 = -98;
pub const ECONNREFUSED: i64 = -111;
pub const ENOTCONN: i64 = -107;
pub const EFAULT: i64 = -14;
pub const EPIPE: i64 = -32;
pub const EINVAL: i64 = -22;
pub const ENOSYS: i64 = -38;

pub mod rights {
    pub const WRITE: u64 = 1;
    pub const WAIT: u64 = 2;
    pub const KILL: u64 = 4;
    pub const DUP: u64 = 8;
    pub const SPAWN: u64 = 16;
    pub const READ: u64 = 32;
    pub const EXEC: u64 = 64;
    pub const NET: u64 = 128;
    pub const EJECT: u64 = 256;
}

/// `openat` flags: the low bits are the rights asked for (`WRITE`, `READ`, `EXEC`), the others say how to open.
pub mod open {
    pub const WRITE: u64 = 1;
    pub const READ: u64 = 32;
    pub const EXEC: u64 = 64;
    pub const CREATE: u64 = 0x100;
    pub const TRUNC: u64 = 0x200;
    pub const DIR: u64 = 0x400;
    pub const EXCL: u64 = 0x800;
    /// The result is an open file with a cursor: `read` and `write` work on it (stdin/stdout redirection).
    pub const STREAM: u64 = 0x1000;
    /// With `STREAM` and `WRITE`: every write goes to the end of the file.
    pub const APPEND: u64 = 0x2000;
}

pub mod archive;
pub mod argv;
pub mod shparse;
pub mod lines;
pub mod http;
pub mod locale;
pub mod textutil;

/// The capabilities a command started by the shell holds, by position (the convention of lot 13c). stdin is read, stdout and
/// stderr are written (a console, a socket, a pipe or an open file); `ARGS` is the read end of a pipe that holds the encoded
/// arguments (`argv`); `CWD` and `ROOT` are read-only directories for the paths the command opens.
pub mod stdio {
    pub const STDIN: u64 = super::initial_handle(0);
    pub const STDOUT: u64 = super::initial_handle(1);
    pub const STDERR: u64 = super::initial_handle(2);
    pub const ARGS: u64 = super::initial_handle(3);
    pub const CWD: u64 = super::initial_handle(4);
    pub const ROOT: u64 = super::initial_handle(5);
    pub const VOLUME: u64 = super::initial_handle(6);
}

/// À appeler avant d'allouer d'autres capacités, car la position est facultative.
pub fn initial_volume(slot: u64) -> Option<u64> {
    let fd = initial_handle(slot);
    let mut stat = [0; 3];
    (fstat(fd, &mut stat) == 0 && stat[0] == VOLUME_KIND).then_some(fd)
}

/// Type rendu par `fstat` pour une capacité de volume brut en lecture seule.
pub const VOLUME_KIND: u64 = 3;

/// Transmet uniquement les droits du profil de volume actif au service de confiance.
pub fn volume_service_rights(handle: u64) -> u64 {
    let base = rights::READ | rights::DUP | rights::EJECT;
    let probe = cap_dup(handle, rights::WRITE);
    if probe < 0 { return base; }
    cap_close(probe as u64);
    base | rights::WRITE
}

pub fn eject_volume(handle: u64) -> i64 {
    syscall1(SYS_VOLUME_EJECT, handle)
}

/// The command's arguments, read from `stdio::ARGS` into `block`. Word 0 is the command's name. A missing or damaged block is
/// a usage error: the command says so on stderr and exits 2.
pub fn argv(block: &mut [u8; argv::ARGS_MAX]) -> argv::Argv<'_> {
    let mut len = 0;
    loop {
        let got = read(stdio::ARGS, &mut block[len..]);
        if got == EBADF && len == 0 {
            break; // started without an argument capability: no arguments
        }
        if got < 0 {
            let _ = write_all(stdio::STDERR, locale::message(b"cannot read the arguments\n"));
            exit(2);
        }
        if got == 0 {
            break;
        }
        len += got as usize;
        if len == block.len() {
            // exactly full: there must be nothing more
            let mut probe = [0u8; 1];
            if read(stdio::ARGS, &mut probe) > 0 {
                let _ = write_all(stdio::STDERR, locale::message(b"arguments too long\n"));
                exit(2);
            }
            break;
        }
    }
    cap_close(stdio::ARGS); // the pipe is useless now: free it as soon as the parent's copy is gone too
    match argv::Argv::new(&block[..len]) {
        Some(argv) => argv,
        None => {
            let _ = write_all(stdio::STDERR, locale::message(b"damaged arguments\n"));
            exit(2)
        }
    }
}

/// Opens `path` as a stream (`read`/`write` with a cursor): relative to the working directory, or to the root when it starts
/// with `/`. Returns the capability or `-errno`.
pub fn open_path(path: &[u8], flags: u64) -> i64 {
    open_node(path, flags | open::STREAM)
}

/// `open_path` without the stream flag: a node capability, for directories (`open::DIR`) and `stat`.
pub fn open_node(path: &[u8], flags: u64) -> i64 {
    match path.strip_prefix(b"/") {
        Some(rest) if !rest.is_empty() => openat(stdio::ROOT, rest, flags),
        Some(_) if flags & open::STREAM != 0 => -21, // "/" is a directory
        Some(_) => dup_root(),
        None => openat(stdio::CWD, path, flags),
    }
}

fn dup_root() -> i64 {
    cap_dup(stdio::ROOT, rights::READ)
}

/// Says `name: what` on stderr (best effort).
pub fn complain(name: &[u8], what: &[u8]) {
    let _ = write_all(stdio::STDERR, name);
    let _ = write_all(stdio::STDERR, b": ");
    let _ = write_all(stdio::STDERR, locale::message(what));
    let _ = write_all(stdio::STDERR, b"\n");
}

/// The text of an error for a person ("no such file or directory"): the errors the file system returns.
pub fn error_text(errno: i64) -> &'static [u8] {
    locale::message(match errno {
        ENOENT => b"no such file or directory",
        EPERM => b"permission denied",
        EBADF => b"bad file",
        ENOTDIR => b"not a directory",
        EINVAL => b"invalid argument",
        EMFILE => b"too many open files",
        EAGAIN => b"resource temporarily unavailable",
        EEXIST => b"file exists",
        ENOMEM => b"out of memory",
        EFAULT => b"bad address",
        EPIPE => b"broken pipe",
        ENOSYS => b"operation not implemented",
        ENOTEMPTY => b"directory not empty",
        EADDRINUSE => b"address already in use",
        ECONNREFUSED => b"connection refused",
        ENOTCONN => b"not connected",
        -21 => b"is a directory",
        -28 => b"no space left",
        _ => b"error",
    })
}

/// The initial capability `index` (they are installed in slots `0..n`, generation 1).
pub const fn initial_handle(index: u64) -> u64 {
    (1 << 16) | index
}
/// Test-only: ask the kernel to rewrite the code at `x0` into `mov x0, #x1`.
pub const SYS_TEST_PATCH_CODE: u64 = 0x100;

#[inline(always)]
pub fn syscall0(number: u64) -> i64 {
    let result: i64;
    // Safety: `svc` traps to the kernel, which preserves every register except x0 (the result).
    unsafe { asm!("svc #0", in("x8") number, lateout("x0") result, options(nostack)) };
    result
}

#[inline(always)]
pub fn syscall1(number: u64, a0: u64) -> i64 {
    let result: i64;
    // Safety: as above.
    unsafe { asm!("svc #0", in("x8") number, inlateout("x0") a0 => result, options(nostack)) };
    result
}

#[inline(always)]
pub fn syscall2(number: u64, a0: u64, a1: u64) -> i64 {
    let result: i64;
    // Safety: as above.
    unsafe { asm!("svc #0", in("x8") number, inlateout("x0") a0 => result, in("x1") a1, options(nostack)) };
    result
}

#[inline(always)]
pub fn syscall3(number: u64, a0: u64, a1: u64, a2: u64) -> i64 {
    let result: i64;
    // Safety: as above.
    unsafe { asm!("svc #0", in("x8") number, inlateout("x0") a0 => result, in("x1") a1, in("x2") a2, options(nostack)) };
    result
}

#[inline(always)]
pub fn syscall4(number: u64, a0: u64, a1: u64, a2: u64, a3: u64) -> i64 {
    let result: i64;
    // Safety: as above.
    unsafe { asm!("svc #0", in("x8") number, inlateout("x0") a0 => result, in("x1") a1, in("x2") a2, in("x3") a3, options(nostack)) };
    result
}

/// Programs the kernel carries (`kernel/src/programs.rs`).
pub mod program {
    pub const HELLO_EXIT: u64 = 0;
    pub const CHILD_PROBE: u64 = 1;
    pub const YIELD_THEN_EXIT: u64 = 2;
    pub const SPIN: u64 = 3;
    pub const WAIT_CAP0: u64 = 4;
    pub const RECURSE: u64 = 5;
    pub const PIPE_SOURCE: u64 = 6;
    pub const PIPE_FILTER: u64 = 7;
    pub const PIPE_SINK: u64 = 8;
    pub const PIPE_READER: u64 = 9;
    pub const FILE_FIRST_BYTE: u64 = 10;
    pub const ECHO_CONN: u64 = 11;
    pub const SLEEP_LONG: u64 = 14;
    pub const SH: u64 = 15;
    pub const SHD: u64 = 16;
    pub const LIRE: u64 = 46;
    pub const EXPORTER: u64 = 49;
    #[cfg(feature = "ssh-admin")]
    pub const SSHD: u64 = 50;
    #[cfg(feature = "ssh-admin")]
    pub const SSH_SESSION: u64 = 51;
}

/// Exit status of a process killed through a capability, as `wait` reports it: `KILL_TAG | class`.
pub const KILLED_BY_CAPABILITY: i64 = (1 << 40) | 0x200;

/// `spawn(spawner, program, [(handle, rights)..])`: a Process handle or `-errno`.
pub fn spawn(spawner: u64, program: u64, passed: &[(u64, u64)]) -> i64 {
    syscall4(SYS_SPAWN, spawner, program, passed.as_ptr() as u64, passed.len() as u64)
}

/// `openat(dir, path, flags)`: a handle to the file or directory, resolved below `dir` (never above it).
pub fn openat(dir: u64, path: &[u8], flags: u64) -> i64 {
    syscall4(SYS_OPENAT, dir, path.as_ptr() as u64, path.len() as u64, flags)
}

pub fn pread(handle: u64, buffer: &mut [u8], offset: u64) -> i64 {
    syscall4(SYS_PREAD, handle, buffer.as_mut_ptr() as u64, buffer.len() as u64, offset)
}

pub fn pwrite(handle: u64, bytes: &[u8], offset: u64) -> i64 {
    syscall4(SYS_PWRITE, handle, bytes.as_ptr() as u64, bytes.len() as u64, offset)
}

/// `fstat(handle, &mut [kind, size, links])`: kind 1 = file, 2 = directory.
pub fn fstat(handle: u64, out: &mut [u64; 3]) -> i64 {
    syscall2(SYS_FSTAT, handle, out.as_mut_ptr() as u64)
}

/// `readdir(dir, index, &mut entry)`: name length (0 past the end); `entry` = 64 bytes of name then the kind as a u64.
pub fn readdir(dir: u64, index: u64, entry: &mut [u8; 72]) -> i64 {
    syscall3(SYS_READDIR, dir, index, entry.as_mut_ptr() as u64)
}

pub fn mkdir(dir: u64, path: &[u8]) -> i64 {
    syscall3(SYS_MKDIR, dir, path.as_ptr() as u64, path.len() as u64)
}

pub fn unlink(dir: u64, path: &[u8]) -> i64 {
    syscall3(SYS_UNLINK, dir, path.as_ptr() as u64, path.len() as u64)
}

/// `fsync(handle)`: make the whole file system durable; returns the generation written or `-errno`.
pub fn fsync(handle: u64) -> i64 {
    syscall1(SYS_FSYNC, handle)
}

/// `sysinfo(&mut [free frames, total frames, threads, processes, pipes, sockets, fs nodes, ticks])`.
pub fn sysinfo(out: &mut [u64; 8]) -> i64 {
    syscall1(SYS_SYSINFO, out.as_mut_ptr() as u64)
}

pub const TASK_SNAPSHOT_BYTES: usize = 128;

/// Instantané public : 64 octets de compteurs `sysinfo` puis un octet d'état par PID.
pub fn task_snapshot(out: &mut [u8; TASK_SNAPSHOT_BYTES]) -> i64 {
    syscall2(SYS_TASK_SNAPSHOT, out.as_mut_ptr() as u64, out.len() as u64)
}

pub fn ftruncate(handle: u64, size: u64) -> i64 {
    syscall2(SYS_FTRUNCATE, handle, size)
}

/// `spawn_file(spawner, file, [(handle, rights)..])`: start the ELF file `file` (rights `READ|EXEC`) as a child.
pub fn spawn_file(spawner: u64, file: u64, passed: &[(u64, u64)]) -> i64 {
    syscall4(SYS_SPAWN_FILE, spawner, file, passed.as_ptr() as u64, passed.len() as u64)
}

/// `socket(net, 1)`: a TCP socket capability (`READ|WRITE|DUP`).
pub fn socket(net: u64) -> i64 {
    syscall2(SYS_SOCKET, net, 1)
}

/// `listen(socket, port)`: bind to `port` on every address and start accepting.
pub fn listen(socket: u64, port: u16) -> i64 {
    syscall2(SYS_LISTEN, socket, u64::from(port))
}

/// `accept(socket)`: the next connection as a new socket capability; blocks until one arrives.
pub fn accept(socket: u64) -> i64 {
    syscall1(SYS_ACCEPT, socket)
}

/// `connect(socket, [a, b, c, d], port)`: blocks until the connection is established or refused.
pub fn connect(socket: u64, ip: [u8; 4], port: u16) -> i64 {
    syscall3(SYS_CONNECT, socket, u64::from(u32::from_be_bytes(ip)), u64::from(port))
}

/// Connect over the active IPv6 interface. The address bytes are in network order.
pub fn connect6(socket: u64, address: &[u8; 16], port: u16) -> i64 {
    syscall3(SYS_CONNECT6, socket, address.as_ptr() as u64, u64::from(port))
}


/// Read up to 256 entropy bytes without waiting. A short read is valid; retry `-EAGAIN` later.
pub fn getrandom(buffer: &mut [u8]) -> i64 {
    syscall2(SYS_GETRANDOM, buffer.as_mut_ptr() as u64, buffer.len() as u64)
}

/// Read the boot configuration through a dedicated capability. Returns 320 bytes or `-errno`.
pub fn admin_ssh_config(handle: u64, buffer: &mut [u8; ADMIN_SSH_CONFIG_SIZE]) -> i64 {
    syscall3(SYS_ADMIN_SSH_CONFIG, handle, buffer.as_mut_ptr() as u64, buffer.len() as u64)
}

/// `pipe(&mut ends)`: `ends = [read_handle, write_handle]`; 0 or `-errno`.
pub fn pipe(ends: &mut [u64; 2]) -> i64 {
    syscall1(SYS_PIPE, ends.as_mut_ptr() as u64)
}

/// `read(handle, buffer)`: bytes read (0 = end of file) or `-errno`; blocks while the pipe is empty and has writers.
pub fn read(handle: u64, buffer: &mut [u8]) -> i64 {
    syscall3(SYS_READ, handle, buffer.as_mut_ptr() as u64, buffer.len() as u64)
}

/// `read` with a raw pointer and length (for tests of argument validation).
pub fn read_raw(handle: u64, pointer: u64, length: u64) -> i64 {
    syscall3(SYS_READ, handle, pointer, length)
}

/// Write all of `bytes` (`write` takes at most 256 per call); false on the first error.
pub fn write_all(handle: u64, mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        let done = write(handle, bytes);
        if done <= 0 {
            return false;
        }
        bytes = &bytes[done as usize..];
    }
    true
}

/// `wait(handle, &mut status)`: 0 or `-errno`.
pub fn wait(handle: u64, status: &mut i64) -> i64 {
    syscall2(SYS_WAIT, handle, status as *mut i64 as u64)
}

/// `try_wait(handle, &mut status)`: 0 with the status if the process has ended, `-EAGAIN` if it is still running.
pub fn try_wait(handle: u64, status: &mut i64) -> i64 {
    syscall2(SYS_TRY_WAIT, handle, status as *mut i64 as u64)
}

/// `sleep_until(tick)`: return when `clock_ticks()` reaches `tick` (10 ms ticks); `-ENODEV` when no timer tick runs.
pub fn sleep_until(tick: u64) -> i64 {
    syscall1(SYS_SLEEP_UNTIL, tick)
}

/// Sleep for `ticks` ticks (10 ms each).
pub fn sleep_ticks(ticks: u64) -> i64 {
    sleep_until(clock_ticks() as u64 + ticks)
}

pub fn kill(handle: u64) -> i64 {
    syscall1(SYS_KILL, handle)
}

pub fn write_raw(handle: u64, pointer: u64, length: u64) -> i64 {
    syscall3(SYS_WRITE, handle, pointer, length)
}

pub fn write(handle: u64, bytes: &[u8]) -> i64 {
    write_raw(handle, bytes.as_ptr() as u64, bytes.len() as u64)
}

pub fn cap_dup(handle: u64, rights: u64) -> i64 {
    syscall2(SYS_CAP_DUP, handle, rights)
}

pub fn cap_close(handle: u64) -> i64 {
    syscall1(SYS_CAP_CLOSE, handle)
}

pub fn brk(address: u64) -> i64 {
    syscall1(SYS_BRK, address)
}

pub fn ivlib_symbol(file: u64, name: &[u8]) -> i64 {
    syscall3(SYS_IVLIB_SYMBOL, file, name.as_ptr() as u64, name.len() as u64)
}

pub fn abi_version() -> i64 {
    syscall0(SYS_ABI_VERSION)
}

pub fn clock_ticks() -> i64 {
    syscall0(SYS_CLOCK_TICKS)
}

/// Exit with the number of the first failed check (0 = all passed).
#[macro_export]
macro_rules! check {
    ($step:expr, $condition:expr) => {
        if !$condition {
            $crate::exit($step)
        }
    };
}

pub fn exit(code: i32) -> ! {
    syscall1(SYS_EXIT, code as i64 as u64);
    // The kernel never returns from exit; a loop keeps the type honest if it ever did.
    loop {
        core::hint::spin_loop();
    }
}

pub fn yield_now() {
    syscall0(SYS_YIELD);
}

pub fn getpid() -> i64 {
    syscall0(SYS_GETPID)
}

/// The console capability by convention: the first capability a process is given (slot 0).
pub const CONSOLE: u64 = initial_handle(0);

/// `core::fmt` over the Console capability (`write` takes at most 256 bytes per call: longer text is sent in pieces).
pub struct Console;

impl core::fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let mut rest = text.as_bytes();
        while !rest.is_empty() {
            let piece = &rest[..rest.len().min(256)];
            let written = write(CONSOLE, piece);
            if written <= 0 {
                return Err(core::fmt::Error);
            }
            rest = &rest[written as usize..];
        }
        Ok(())
    }
}

#[macro_export]
macro_rules! print {
    ($($argument:tt)*) => {{
        use core::fmt::Write;
        let _ = write!($crate::Console, $($argument)*);
    }};
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($argument:tt)*) => {{
        use core::fmt::Write;
        let _ = writeln!($crate::Console, $($argument)*);
    }};
}

/// Localized operator log. Format literals are checked in both languages.
#[macro_export]
macro_rules! service_log {
    ($en:literal, $fr:literal $(, $arg:expr)* $(,)?) => {{
        match $crate::locale::language() {
            $crate::locale::Language::English => $crate::println!($en $(, $arg)*),
            $crate::locale::Language::French => $crate::println!($fr $(, $arg)*),
        }
    }};
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Best effort: with a console capability the process says where it failed; without one the write is refused.
    println!("panic: {}", info.message());
    exit(101)
}
