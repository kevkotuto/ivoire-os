//! Read-only host inspection of the last completed scheduler sample.
//! All fields are little endian on this target. Read all 96 bytes and accept only
//! matching, non-zero, even generations. No guest address is supplied by the reader.
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering, fence};

const SLOTS: usize = crate::sysabi::TASK_SNAPSHOT_SLOTS;

#[repr(C, align(8))]
struct TaskSnapshot {
    magic: [u8; 4],
    version: u16,
    slots: u16,
    begin: AtomicU64,
    monotonic_ms: AtomicU64,
    states: [AtomicU8; SLOTS],
    end: AtomicU64,
}

const _: () = assert!(SLOTS == 64 && size_of::<TaskSnapshot>() == 96);
const _: () = assert!(core::mem::offset_of!(TaskSnapshot, states) == 24);
const _: () = assert!(core::mem::offset_of!(TaskSnapshot, end) == 88);

#[unsafe(no_mangle)]
#[used]
static IVOS_TASKS_V1: TaskSnapshot = TaskSnapshot {
    magic: *b"IVTP",
    version: 1,
    slots: SLOTS as u16,
    begin: AtomicU64::new(0),
    monotonic_ms: AtomicU64::new(0),
    states: [const { AtomicU8::new(0) }; SLOTS],
    end: AtomicU64::new(0),
};

/// The existing desktop input worker is the only writer.
pub fn publish(now_ms: u64) {
    let snapshot = &IVOS_TASKS_V1;
    let states = crate::sched::task_states();
    let next = snapshot.begin.load(Ordering::Relaxed).wrapping_add(2).max(2);
    // Invalidate both sentinels before replacing any payload byte.
    snapshot.begin.store(next - 1, Ordering::Relaxed);
    snapshot.end.store(next - 1, Ordering::Relaxed);
    fence(Ordering::SeqCst);
    snapshot.monotonic_ms.store(now_ms, Ordering::Relaxed);
    for (cell, state) in snapshot.states.iter().zip(states) {
        cell.store(state, Ordering::Relaxed);
    }
    snapshot.end.store(next, Ordering::Release);
    snapshot.begin.store(next, Ordering::Release);
}
