//! Single-use, offline local HTML reader. Only stdin and stdout are needed.
#![no_std]
#![no_main]

#[path = "../web.rs"]
mod web;

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicUsize, Ordering};
use libivoire::{read, stdio, write_all};

const CAPACITY: usize = 512 * 1024;
struct Arena {
    next: AtomicUsize,
    bytes: UnsafeCell<[u8; CAPACITY]>,
}
#[global_allocator]
static HEAP: Arena = Arena {
    next: AtomicUsize::new(0),
    bytes: UnsafeCell::new([0; CAPACITY]),
};

// SAFETY: each successful reservation owns a disjoint interval. The process
// handles exactly one document and the loader reclaims all pages on exit.
unsafe impl Sync for Arena {}
unsafe impl GlobalAlloc for Arena {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let base = self.bytes.get().cast::<u8>();
        let mut offset = 0;
        let reserve = self
            .next
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |start| {
                let ptr = (base as usize).checked_add(start)?;
                let mask = layout.align() - 1;
                offset = (ptr.checked_add(mask)? & !mask) - (base as usize);
                offset
                    .checked_add(layout.size())
                    .filter(|end| *end <= CAPACITY)
            });
        if reserve.is_err() {
            return core::ptr::null_mut();
        }
        // SAFETY: offset and the full allocation were checked inside reserve.
        unsafe { base.add(offset) }
    }
    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
}

fn run() -> Option<()> {
    let mut data = [0u8; 4097];
    let mut used = 0;
    loop {
        let end = (used + 256).min(data.len());
        let count = usize::try_from(read(stdio::STDIN, &mut data[used..end])).ok()?;
        if count == 0 {
            break;
        }
        if count > end - used {
            return None;
        }
        used += count;
        if used > 4096 {
            return None;
        }
    }
    let source = core::str::from_utf8(&data[..used]).ok()?;
    if source.contains('\0') {
        return None;
    }
    let mut remaining = 48 * 1024usize;
    for mut row in web::render(source) {
        row.push('\n');
        remaining = remaining.checked_sub(row.len())?;
        if !write_all(stdio::STDOUT, row.as_bytes()) {
            return None;
        }
    }
    Some(())
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    libivoire::exit(if run().is_some() { 0 } else { 1 })
}
