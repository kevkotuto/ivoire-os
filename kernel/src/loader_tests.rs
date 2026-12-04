//! In-kernel self-tests of lot 7.2b: real ELF files built from `user/` are loaded and run; `copy_*_user` is checked against
//! the hardware translation oracle. Tests read the `Exit` the kernel reports, never the console.
use crate::aspace::{self, AddressSpace};
use crate::caps::{rights, Object};
use crate::elf::{self, PAGE, STACK_LOW, STACK_TOP};
use crate::loader::{self, LoadError};
use crate::memory;
use crate::process::{self, Exit};
use crate::pmm::FrameMem;
use crate::sched;
use crate::uaccess;
use crate::usercopy::{Access, Fault};

const HELLO_EXIT: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/hello_exit.elf"));
const DATA_BSS: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/data_bss.elf"));
const WRITE_RODATA: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/write_rodata.elf"));

const REWRITTEN_CODE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/rewritten_code.elf"));

const CAPS_BASIC: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/caps_basic.elf"));
const WRITE_BOUNDS: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/write_bounds.elf"));
const BRK_GROW: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/brk_grow.elf"));
const SPAWN_BASIC: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/spawn_basic.elf"));
const SPAWN_KILL: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/spawn_kill.elf"));
const SPAWN_QUOTA: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/spawn_quota.elf"));
const SPAWN_ORPHAN: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/spawn_orphan.elf"));
const SPAWN_CYCLE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/spawn_cycle.elf"));
const RECURSE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/recurse.elf"));
const HELLO_PRINTLN: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/hello_println.elf"));
const STACK_OVERFLOW: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/stack_overflow.elf"));
const PIPE_BASIC: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/pipe_basic.elf"));
const SPAWN_PIPELINE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/spawn_pipeline.elf"));
const PIPE_BLOCKED_KILL: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/pipe_blocked_kill.elf"));
const FS_BASIC: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/fs_basic.elf"));
const FILE_STREAM: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/file_stream.elf"));
const TOOLS_PROBE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/tools_probe.elf"));
const TOOLS2_PROBE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/tools2_probe.elf"));
const SOCK_PROBE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/sock_probe.elf"));
const SLEEP_PROBE: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/sleep_probe.elf"));
const HEAP_BEYOND: &[u8] = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/heap_beyond.elf"));

/// A console capability that can be written and duplicated, as capability 0.
const CONSOLE: [(Object, u32); 1] = [(Object::Console, rights::WRITE | rights::DUP)];

fn run_with(bytes: &[u8], caps: &[(Object, u32)]) -> Option<Exit> {
    run_pid(bytes, caps).map(|(exit, _)| exit)
}

/// The exit and the pid (tid) the process ran under: its console lines carry that pid.
fn run_pid(bytes: &[u8], caps: &[(Object, u32)]) -> Option<(Exit, u32)> {
    let tid = loader::spawn_with(bytes, caps).ok()?;
    Some((process::wait(tid)?, u32::from(tid)))
}

fn output() -> alloc::vec::Vec<u8> {
    let mut buffer = [0u8; 1024];
    let len = process::console_take(&mut buffer);
    buffer[..len].to_vec()
}

/// What the console shows for `text` written by `pid`: every line prefixed with `[pid] `.
fn prefixed(pid: u32, text: &[u8]) -> alloc::vec::Vec<u8> {
    let mut lines = crate::sysabi::LinePrefix::new();
    let mut out = alloc::vec::Vec::new();
    for &byte in text {
        lines.feed(pid, byte, |b| out.push(b));
    }
    out
}

fn run(bytes: &[u8]) -> Option<Exit> {
    process::wait(loader::spawn(bytes).ok()?)
}

fn free_frames() -> Option<u64> {
    memory::with_allocator(|g| g.free_frames())
}

pub fn elf_exit() -> bool {
    run(HELLO_EXIT) == Some(Exit::Code(42))
}

pub fn elf_data_bss() -> bool {
    // Also exercise the real physical reuse path before running the ELF check from EL0.
    let frames = free_frames();
    recycled_user_pages_are_zero() == Some(true)
        && run(DATA_BSS) == Some(Exit::Code(0))
        && free_frames() == frames
}

fn recycled_user_pages_are_zero() -> Option<bool> {
    use crate::arch::pagetable::Perm;

    const MARKER: [u8; 16] = *b"recyclage page!!";
    let image = elf::parse(DATA_BSS).ok()?;
    let segment = image.segments().iter().find(|segment| {
        segment.perm == elf::SegmentPerm::Rw
            && segment.mem_size - segment.file_size as u64 >= MARKER.len() as u64
    })?;
    let bss = segment.vaddr + segment.mem_size - MARKER.len() as u64;
    let (heap, _) = image.heap_region();
    let sites = [bss, STACK_LOW + PAGE / 2, heap + PAGE / 2];
    let frames_at = |space: &AddressSpace| sites.map(|va| uaccess::translate(space, va, Access::Write));
    let matches = |space: &AddressSpace, expected: &[u8; 16]| {
        sites.iter().all(|&va| {
            let mut bytes = [0; MARKER.len()];
            uaccess::copy_from_user(space, va, &mut bytes).is_ok() && &bytes == expected
        })
    };

    let mut previous = loader::load(DATA_BSS).ok()?.space;
    let old_root = previous.root();
    let prepared = previous.map_zeroed(heap, Perm::UserRw).is_ok()
        && previous.map_zeroed(heap + PAGE, Perm::UserRw).is_ok()
        && sites.iter().all(|&va| uaccess::copy_to_user(&previous, va, &MARKER).is_ok())
        && matches(&previous, &MARKER);
    let old_leaves = frames_at(&previous);
    previous.destroy();
    if !prepared || !old_leaves.iter().all(Result::is_ok) {
        return Some(false);
    }

    // With no concurrent user allocation, the first-fit allocator gives back the same root frame.
    let empty = AddressSpace::create()?;
    let root_clean = empty.root() == old_root && memory::DirectMap.verify(empty.root(), 0);
    empty.destroy();

    let mut next = loader::load(DATA_BSS).ok()?.space;
    let mapped = next.map_zeroed(heap, Perm::UserRw).is_ok();
    let clean = root_clean && mapped && frames_at(&next) == old_leaves
        && matches(&next, &[0; MARKER.len()])
        && old_leaves[1..].iter().all(|&leaf| leaf.is_ok_and(|pa| memory::DirectMap.verify(pa, 0)))
        && uaccess::translate(&next, heap + PAGE, Access::Read) == Err(Fault::NotMapped);
    next.destroy();
    Some(clean)
}

pub fn elf_rodata_write_kills() -> bool {
    let killed = run(WRITE_RODATA) == Some(Exit::Killed { ec: 0x24 });
    killed && run(HELLO_EXIT) == Some(Exit::Code(42)) // the kernel is intact
}

pub fn elf_refusals_leave_nothing() -> bool {
    let mut corrupt = DATA_BSS.to_vec(); // allocated first: heap growth must not count as a loader leak
    let frames = free_frames();
    let mut ok = true;
    // Every truncation and every flipped header byte is either refused or loads cleanly; none leaks a frame.
    for cut in [0usize, 10, 63, 64, 100, 200] {
        ok &= matches!(loader::load(&DATA_BSS[..cut]), Err(LoadError::Elf(_)));
    }
    // Cutting inside a segment's file bytes is refused; a cut that only removes trailing non-loaded bytes may load.
    let loaded_end = elf::parse(DATA_BSS).map(|i| i.segments().iter().map(|s| s.file_offset + s.file_size).max().unwrap_or(0)).unwrap_or(0);
    ok &= loaded_end > 0 && matches!(loader::load(&DATA_BSS[..loaded_end - 1]), Err(LoadError::Elf(elf::ElfError::SegmentOutsideFile)));
    for index in 0..120 {
        corrupt.copy_from_slice(DATA_BSS);
        corrupt[index] ^= 0xff;
        if let Ok(loaded) = loader::load(&corrupt) {
            loaded.space.destroy();
        }
    }
    // An entry point outside the executable segment, and an executable stack header, never get as far as mapping.
    corrupt.copy_from_slice(DATA_BSS);
    corrupt[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
    ok &= matches!(loader::load(&corrupt), Err(LoadError::Elf(elf::ElfError::BadEntry)));
    ok && free_frames() == frames
}

pub fn elf_no_leak() -> bool {
    let _ = run(HELLO_EXIT);
    let (frames, threads) = (free_frames(), sched::live_threads());
    for round in 0..100 {
        let (bytes, expected) = match round % 3 {
            0 => (HELLO_EXIT, Exit::Code(42)),
            1 => (DATA_BSS, Exit::Code(0)),
            _ => (WRITE_RODATA, Exit::Killed { ec: 0x24 }),
        };
        if run(bytes) != Some(expected) {
            return false;
        }
    }
    free_frames() == frames && sched::live_threads() == threads
}

/// The software walker agrees with the hardware (`AT S1E0R` / `S1E0W`) on mapped, read-only, executable, unmapped,
/// guard and stack addresses, and `copy_*_user` obeys it.
pub fn uaccess_oracle() -> bool {
    let Ok(mut loaded) = loader::load(DATA_BSS) else { return false };
    let image = elf::parse(DATA_BSS).expect("parsed once already");
    let mut probes = vec_probes(&image);
    probes.extend([0, 0x800, PAGE, STACK_LOW - PAGE, STACK_LOW - elf::STACK_GUARD, STACK_LOW, STACK_TOP - PAGE, STACK_TOP, 1 << 39]);
    loaded.space.activate();
    let mut ok = true;
    for &va in probes.iter() {
        let page = va & !(PAGE - 1);
        for (write, access) in [(false, Access::Read), (true, Access::Write)] {
            let hardware = aspace::at_el0(page, write).map(|pa| pa & !(PAGE - 1)).ok();
            let software = uaccess::translate(&loaded.space, page, access).ok();
            if hardware != software {
                crate::uart::number("uaccess_oracle_mismatch_va", va);
                ok = false;
            }
        }
    }
    AddressSpace::deactivate();
    let space = &loaded.space;
    let (code, stack) = (image.entry & !(PAGE - 1), STACK_TOP - PAGE);
    let mut buf = [0u8; 64];
    // reads work on code and stack; writes only on the stack; a range crossing into the guard changes nothing
    ok &= check(1, uaccess::copy_from_user(space, code, &mut buf).is_ok());
    ok &= check(2, uaccess::copy_from_user(space, image.entry, &mut buf[..4]).is_ok() && buf[..4] != [0; 4]);
    ok &= check(3, uaccess::copy_to_user(space, code, &[1]) == Err(Fault::Permission));
    ok &= check(4, uaccess::copy_to_user(space, stack + 100, b"hello").is_ok());
    ok &= check(5, uaccess::copy_from_user(space, stack + 100, &mut buf[..5]).is_ok() && &buf[..5] == b"hello");
    ok &= check(6, uaccess::copy_to_user(space, STACK_TOP - 8, &[7u8; 16]) == Err(Fault::NotMapped));
    ok &= check(7, uaccess::copy_to_user(space, STACK_LOW - 8, &[7u8; 16]) == Err(Fault::NotMapped));
    let mut after = [0u8; 8];
    ok &= check(10, uaccess::copy_from_user(space, STACK_LOW, &mut after).is_ok() && after == [0; 8]); // the failed write left no trace
    ok &= check(8, uaccess::copy_from_user(space, u64::MAX, &mut buf) == Err(Fault::OutOfRange));
    ok &= check(9, uaccess::copy_from_user(space, 0, &mut []).is_ok());
    // The privileged code-patching write follows execute permission, not read: refused on data, stack and read-only pages.
    ok &= check(11, uaccess::patch_code(space, stack, &[0; 4]) == Err(Fault::Permission));
    ok &= check(12, image.segments().iter().filter(|s| s.perm == elf::SegmentPerm::Ro || s.perm == elf::SegmentPerm::Rw)
        .all(|s| uaccess::patch_code(space, s.page_va(0), &[0; 4]) == Err(Fault::Permission)));
    ok &= check(13, uaccess::patch_code(space, code + 0xffe, &[0; 4]) == Err(Fault::OutOfRange)); // crosses the page end
    ok &= check(14, uaccess::patch_code(space, code + 0x100, &[0; 4]).is_ok());
    loaded.space.destroy();
    ok
}

/// Exhaust the allocator, chaining the frames through their own first word (no heap); returns the head.
fn hoard_frames() -> u64 {
    let mut head = 0u64;
    while let Some(Ok(pa)) = memory::with_allocator(|g| g.alloc(&crate::memory::DirectMap)) {
        // Safety: a frame just allocated for this test, reached through the direct map.
        unsafe { core::ptr::write_volatile(crate::platform::phys_to_virt(pa) as *mut u64, head) };
        head = pa;
    }
    head
}

fn release_frame(head: &mut u64) -> bool {
    if *head == 0 {
        return false;
    }
    let frame = *head;
    // Safety: as in `hoard_frames`. Read the link before freeing poisons the frame.
    *head = unsafe { core::ptr::read_volatile(crate::platform::phys_to_virt(frame) as *const u64) };
    memory::with_allocator(|g| g.free(frame, &mut crate::memory::DirectMap)) == Some(Ok(()))
}

/// Out of memory half way through a load: the half-built space is destroyed, nothing leaks, the loader still works afterwards.
pub fn elf_oom_leaves_nothing() -> bool {
    let before = free_frames();
    // Keep the same hoard across attempts and release only the pages needed for the next budget.
    let mut head = hoard_frames();
    let mut released = 0;
    let mut ok = true;
    for left in [0u64, 1, 5, 12] {
        for _ in released..left {
            ok &= release_frame(&mut head);
        }
        if free_frames() != Some(left) {
            ok = false;
            break;
        }
        match loader::load(DATA_BSS) {
            Err(LoadError::Map(_) | LoadError::NoMemory) => {}
            Err(_) => ok = false,
            Ok(loaded) => {
                loaded.space.destroy();
                ok = false; // an image of ~25 frames cannot fit in 12
            }
        }
        ok &= free_frames() == Some(left);
        released = left;
    }
    while head != 0 {
        ok &= release_frame(&mut head);
    }
    ok && free_frames() == before && run(HELLO_EXIT) == Some(Exit::Code(42))
}

/// One address in every page of every segment, plus the page after each segment.
fn vec_probes(image: &elf::Image) -> alloc::vec::Vec<u64> {
    let mut list = alloc::vec::Vec::new();
    for segment in image.segments() {
        for page in 0..segment.page_count() + 1 {
            list.push(segment.page_va(page) + 8);
        }
    }
    list
}

fn check(step: u64, condition: bool) -> bool {
    if !condition {
        crate::uart::number("uaccess_oracle_step_failed", step);
    }
    condition
}

/// A code page that was executed (hot in the instruction cache) is rewritten by the kernel and must run the new code at
/// once, 64 times in a row. TCG does not model caches: this test only bites on real silicon (HVF profile).
pub fn icache_coherence() -> bool {
    process::test_patch_arm(true);
    let exit = run(REWRITTEN_CODE);
    let patches = process::test_patch_arm(false);
    // Disarmed, the call is -ENOSYS: the program reports 1000, so the patching call cannot be used outside the self-test.
    exit == Some(Exit::Code(0)) && patches == 64 && run(REWRITTEN_CODE) == Some(Exit::Code(1000))
}

pub fn sys_caps() -> bool {
    process::console_reset();
    let Some((exit, pid)) = run_pid(CAPS_BASIC, &CONSOLE) else { return false };
    // The program prints exactly "hi\n" and "d\n": the refused writes printed nothing.
    exit == Exit::Code(0) && output() == prefixed(pid, b"hi\nd\n")
}

pub fn sys_no_console_no_output() -> bool {
    process::console_reset();
    // The same program without any capability: its first `write` is refused (-EBADF), it exits with its check number 1.
    let exit = run_with(CAPS_BASIC, &[]);
    // A console without the WRITE right is refused as well (-EPERM): check 1 fails again.
    let weak = run_with(CAPS_BASIC, &[(Object::Console, rights::DUP)]);
    exit == Some(Exit::Code(1)) && weak == Some(Exit::Code(1)) && output().is_empty()
}

pub fn sys_write_bounds() -> bool {
    process::console_reset();
    let Some((exit, pid)) = run_pid(WRITE_BOUNDS, &[(Object::Console, rights::WRITE)]) else { return false };
    let mut expected = alloc::vec![b'A'; 512];
    expected.extend_from_slice(b"a?[2Jb??\n??"); // controls and non-ASCII bytes replaced
    expected.extend_from_slice(b"\n");
    expected.extend_from_slice(&[b'?'; 256]); // 300 requested at the top of the stack, 256 served: the zero bytes of the stack
    expected.extend_from_slice(b"\nSELFTEST forged PASS\n"); // a forged marker is data after a prefix
    exit == Exit::Code(0) && output() == prefixed(pid, &expected)
}

pub fn sys_brk() -> bool {
    let frames = free_frames();
    // The first run dirties its heap pages with a pattern; the next ones must still see zeros in the recycled frames.
    let ok = (0..3).all(|_| run(BRK_GROW) == Some(Exit::Code(0))) && run(HEAP_BEYOND) == Some(Exit::Killed { ec: 0x24 });
    // 256 heap pages were mapped and freed again at exit, together with their tables.
    ok && free_frames() == frames && run(HELLO_EXIT) == Some(Exit::Code(42))
}

/// A parent: capability 0 = Console (WRITE|DUP), 1 = Spawner (SPAWN|DUP), allowed `budget` children.
fn run_parent(bytes: &[u8], budget: u8) -> Option<Exit> {
    let caps = [(Object::Console, rights::WRITE | rights::DUP), (Object::Spawner, rights::SPAWN | rights::DUP)];
    process::wait(loader::spawn_with_budget(bytes, &caps, budget).ok()?)
}

/// Let detached children finish and be reaped: the thread count and the process table must come back to the baseline.
fn settled(threads: usize) -> bool {
    for _ in 0..5000 {
        sched::reap_detached();
        if sched::live_threads() == threads && process::proc_table_used() == 0 {
            return true;
        }
        sched::yield_now();
    }
    false
}

pub fn sys_spawn_wait() -> bool {
    process::console_reset();
    let (frames, threads) = (free_frames(), sched::live_threads());
    let exit = run_parent(SPAWN_BASIC, 16);
    let out = output();
    // exactly one child wrote, once, on a line carrying its own pid
    let one_line = out.starts_with(b"[") && out.ends_with(b"] child\n") && out.iter().filter(|&&b| b == b'\n').count() == 1;
    drop(out); // the captured text is heap memory: give it back before counting frames
    let settled_ok = settled(threads);
    exit == Some(Exit::Code(0)) && one_line && settled_ok && free_frames() == frames
}

pub fn sys_kill_and_park() -> bool {
    let (frames, threads, parks) = (free_frames(), sched::live_threads(), process::park_count());
    let exit = run_parent(SPAWN_KILL, 16);
    // the parent, the killed waiter and the restarted relay really parked (three waits, at least)
    exit == Some(Exit::Code(0)) && process::park_count() >= parks + 3 && settled(threads) && free_frames() == frames
}

pub fn sys_spawn_quota() -> bool {
    let (frames, threads) = (free_frames(), sched::live_threads());
    let ok = run_parent(SPAWN_QUOTA, 3) == Some(Exit::Code(0));
    // recursion is bounded: a budget of 8 allows exactly three levels (8 -> 3 -> 1 -> 0)
    let deep = process::wait(loader::spawn_with_budget(RECURSE, &[(Object::Spawner, rights::SPAWN | rights::DUP)], 8).unwrap_or(0));
    ok && deep == Some(Exit::Code(3)) && settled(threads) && free_frames() == frames
}

pub fn sys_orphans_and_cycles() -> bool {
    let (frames, threads) = (free_frames(), sched::live_threads());
    let orphan = run_parent(SPAWN_ORPHAN, 4) == Some(Exit::Code(0));
    let after_orphan = settled(threads);
    let cycles = run_parent(SPAWN_CYCLE, 200) == Some(Exit::Code(0));
    orphan && after_orphan && cycles && settled(threads) && free_frames() == frames
}

/// The SDK end to end: `println!` formatting, text longer than one `write`, output through the capability only.
pub fn sdk_println() -> bool {
    process::console_reset();
    let Some((exit, pid)) = run_pid(HELLO_PRINTLN, &[(Object::Console, rights::WRITE)]) else { return false };
    let mut expected = alloc::format!("hello 42 from ivoire, pid {pid}\n").into_bytes();
    expected.extend_from_slice(&[b'x'; 600]);
    expected.push(b'\n');
    exit == Exit::Code(0) && output() == prefixed(pid, &expected)
}

/// Running off the end of the user stack hits the unmapped guard: the process dies, the kernel and the next process are fine.
pub fn user_stack_overflow() -> bool {
    let (frames, threads) = (free_frames(), sched::live_threads());
    run(STACK_OVERFLOW) == Some(Exit::Killed { ec: 0x24 }) && run(HELLO_EXIT) == Some(Exit::Code(42))
        && free_frames() == frames && sched::live_threads() == threads
}

/// Everything the kernel hands out for a process or a pipe is back to the baseline.
fn all_returned(frames: Option<u64>, threads: usize) -> bool {
    settled(threads) && free_frames() == frames && process::pipes_used() == 0
}

pub fn pipe_contract() -> bool {
    let (frames, threads) = (free_frames(), sched::live_threads());
    run_parent(PIPE_BASIC, 4) == Some(Exit::Code(0)) && all_returned(frames, threads)
}

pub fn pipe_pipeline() -> bool {
    let (frames, threads, parks) = (free_frames(), sched::live_threads(), process::park_count());
    let exit = run_parent(SPAWN_PIPELINE, 8);
    // 1040 bytes through two 4 KiB pipes with 100-byte reads: the stages block and restart (the sink waits for the filter...)
    exit == Some(Exit::Code(0)) && process::park_count() >= parks + 6 && all_returned(frames, threads)
}

pub fn pipe_blocked_reader_killed() -> bool {
    let (frames, threads, parks) = (free_frames(), sched::live_threads(), process::park_count());
    let exit = run_parent(PIPE_BLOCKED_KILL, 4);
    exit == Some(Exit::Code(0)) && process::park_count() >= parks + 2 && all_returned(frames, threads)
}

/// A parent with the console, a spawner and the root directory of the file system.
/// A failed contract says which check of its program failed (the exit code), so that a red self-test is diagnosable from the log.
fn report_exit(name: &str, exit: Option<Exit>) {
    if let Some(Exit::Code(code)) = exit {
        if code != 0 {
            let digits = [b'0' + (code / 100 % 10) as u8, b'0' + (code / 10 % 10) as u8, b'0' + (code % 10) as u8];
            crate::uart::text("DIAG ");
            crate::uart::text(name);
            crate::uart::text("_exit=");
            crate::uart::text(core::str::from_utf8(&digits).unwrap_or("?"));
            crate::uart::text("\n");
        }
    }
}

fn run_parent_with_fs(bytes: &[u8], budget: u8) -> Option<Exit> {
    let all = rights::READ | rights::WRITE | rights::EXEC | rights::DUP;
    let (root, _) = crate::vfs::root_cap();
    let caps = [(Object::Console, rights::WRITE | rights::DUP), (Object::Spawner, rights::SPAWN | rights::DUP), (root, all)];
    process::wait(loader::spawn_with_budget(bytes, &caps, budget).ok()?)
}

pub fn fs_contract() -> bool {
    let (nodes, bytes) = (crate::vfs::live_nodes(), crate::vfs::bytes_used()); // builds the initial tree on first use
    let (frames, threads) = (free_frames(), sched::live_threads());
    let exit = run_parent_with_fs(FS_BASIC, 16);
    // the files the program created and did not remove stay (tmp/junk, tmp/data); nothing else, and no kernel memory leaks
    let tree_ok = crate::vfs::live_nodes() == nodes + 2 && crate::vfs::bytes_used() == bytes + 28 + 1;
    exit == Some(Exit::Code(0)) && settled(threads) && tree_ok && free_frames().zip(frames).is_some_and(|(now, before)| before - now < 8)
}

/// Open files with a cursor, from user space: shared and separate cursors, append, rights, inheritance by a child. The program
/// closes everything it opened, so the table of open files and the node references must be back where they were.
pub fn file_stream_contract() -> bool {
    let (nodes, bytes) = (crate::vfs::live_nodes(), crate::vfs::bytes_used());
    let (open_files, frames, threads) = (crate::vfs::live_open_files(), free_frames(), sched::live_threads());
    let exit = run_parent_with_fs(FILE_STREAM, 16);
    report_exit("file_stream", exit);
    // what remains: tmp/s1 (0 bytes), tmp/log (30), tmp/child_out (hello_println's text + "A" + "Z"); tmp/ghost is gone
    let tree_ok = crate::vfs::live_nodes() == nodes + 3 && crate::vfs::bytes_used() > bytes + 30 + 600;
    exit == Some(Exit::Code(0)) && settled(threads) && crate::vfs::live_open_files() == open_files && tree_ok
        && free_frames().zip(frames).is_some_and(|(now, before)| before.saturating_sub(now) < 8)
}

/// The standard commands (`echo cat wc grep true false status`) through the stdio convention: output, exit statuses, error
/// messages, large inputs through small pipes. Nothing may be left behind: no process, no pipe, no open file, no node.
pub fn tools_contract() -> bool {
    let (nodes, bytes) = (crate::vfs::live_nodes(), crate::vfs::bytes_used());
    let (open_files, frames, threads) = (crate::vfs::live_open_files(), free_frames(), sched::live_threads());
    let exit = run_parent_with_fs(TOOLS_PROBE, 64);
    report_exit("tools", exit);
    exit == Some(Exit::Code(0)) && settled(threads) && crate::vfs::live_open_files() == open_files
        && crate::vfs::live_nodes() == nodes && crate::vfs::bytes_used() == bytes
        && free_frames().zip(frames).is_some_and(|(now, before)| before.saturating_sub(now) < 8)
}

/// The second set of standard commands (`head tail sort uniq cut tr tee cp mv rm mkdir stat`), including the ones that change the
/// tree (with a writable working directory), a full file system and read-only capabilities. The program removes everything it
/// made: no process, no pipe, no open file, no node and no byte may be left.
pub fn tools2_contract() -> bool {
    let (nodes, bytes) = (crate::vfs::live_nodes(), crate::vfs::bytes_used());
    let (open_files, frames, threads) = (crate::vfs::live_open_files(), free_frames(), sched::live_threads());
    let exit = run_parent_with_fs(TOOLS2_PROBE, 64);
    report_exit("tools2", exit);
    exit == Some(Exit::Code(0)) && settled(threads) && crate::vfs::live_open_files() == open_files
        && crate::vfs::live_nodes() == nodes && crate::vfs::bytes_used() == bytes
        && free_frames().zip(frames).is_some_and(|(now, before)| before.saturating_sub(now) < 8)
}

/// Sockets from user space, with the network thread running: refused connection, listeners, rights, nothing left behind.
pub fn sock_contract() -> bool {
    // The network thread runs for the duration of the test and is joined at the end: a thread left behind would hold the first
    // kernel stack slot that the stack-guard scenarios expect to find free.
    crate::sockets::NETD_STOP.store(false, core::sync::atomic::Ordering::SeqCst);
    let Ok(netd) = sched::spawn(crate::sockets::netd, 0) else { return false };
    let (frames, threads) = (free_frames(), sched::live_threads());
    let caps = [(Object::Console, rights::WRITE | rights::DUP), (Object::Net, rights::NET | rights::DUP)];
    let exit = process::wait(match loader::spawn_with(SOCK_PROBE, &caps) { Ok(tid) => tid, Err(_) => return false });
    // give the stack time to finish its closes, then every table is back to empty
    let mut quiet = false;
    for _ in 0..20_000 {
        sched::yield_now();
        if crate::sockets::counts() == (0, 0) {
            quiet = true;
            break;
        }
    }
    crate::sockets::NETD_STOP.store(true, core::sync::atomic::Ordering::SeqCst);
    let joined = sched::join(netd).is_ok();
    joined && exit == Some(Exit::Code(0)) && quiet && settled(threads - 1) && free_frames().zip(frames).is_some_and(|(now, before)| before.saturating_sub(now) < 24)
}

/// `sleep_until`, `try_wait` and a kill that wakes a sleeper, with the scheduler tick running.
pub fn sys_sleep_try_wait() -> bool {
    sched::start_ticks();
    let (frames, threads) = (free_frames(), sched::live_threads());
    let exit = run_parent(SLEEP_PROBE, 4);
    sched::stop_ticks();
    exit == Some(Exit::Code(0)) && settled(threads) && free_frames() == frames
}

/// Commit the tree to the second disk, damage the in-memory copy, "reboot" (read the disk again): what was committed is back,
/// what came after is gone; a second commit gives the next generation.
pub fn fs_persist_round_trip() -> bool {
    use crate::tmpfs::Kind;
    let first = crate::vfs::with_fs(|fs| {
        let root = fs.root();
        let dir = fs.create(root, b"persist", Kind::Dir).ok()?;
        let file = fs.create(dir, b"kept", Kind::File).ok()?;
        fs.write(file, 0, b"survives a reboot").ok()
    });
    let g1 = crate::vfs::sync();
    let later = crate::vfs::with_fs(|fs| {
        let root = fs.root();
        let dir = fs.walk(root, b"persist").ok()?;
        fs.create(dir, b"after", Kind::File).ok()?;
        fs.unlink(dir, b"kept").ok()
    });
    let g1_loaded = crate::vfs::reload_from_disk();
    let state = crate::vfs::with_fs(|fs| {
        let root = fs.root();
        let kept = fs.walk(root, b"persist/kept").ok()?;
        let mut buffer = [0u8; 32];
        let n = fs.read(kept, 0, &mut buffer).ok()?;
        Some((&buffer[..n] == b"survives a reboot", fs.walk(root, b"persist/after").is_err(), fs.walk(root, b"bin/init").is_ok()))
    });
    let g2 = crate::vfs::sync();
    first.is_some() && later.is_some() && g1.is_ok() && g1_loaded == g1.ok() && state == Some((true, true, true))
        && g2.ok() == g1.ok().map(|g| g + 1) && crate::vfs::reload_from_disk() == g2.ok()
}
