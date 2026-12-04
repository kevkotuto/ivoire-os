use crate::{arch, platform};

#[path = "pl011_port.rs"]
mod port;

// Safety: the virt platform maps this PL011 page. The console lock serializes writes after initial setup.
const PORT: port::Port = unsafe { port::Port::new(platform::UART_BASE) };
pub const CONFIG: [(usize, u32); 6] = [
    (0x24, 13), (0x28, 1), (0x2c, 0x60), (0x30, 0x101), (0x38, 0), (0x48, 0),
];

fn transmit(value: u8) {
    if !PORT.write_byte(value) {
        arch::halt();
    }
}
pub fn initialize() {
    if !PORT.initialize(CONFIG[0].1, CONFIG[1].1) {
        arch::halt();
    }
}
pub fn configuration() -> [u32; 6] {
    // Safety: CONFIG contains only readable, aligned PL011 configuration registers.
    CONFIG.map(|(offset, _)| unsafe { PORT.read(offset) })
}
/// One writer at a time: a line printed by one core is never cut by another's. The lock is recursive per core (`text` is called
/// from `number`), lives in `.data` (a non-zero initial value) so it is valid even in the scenarios that corrupt the BSS, and is
/// identified by `smp::core_id`, which needs no set-up.
static LOCK: crate::spin::RecursiveLock = crate::spin::RecursiveLock::new();

/// Runs `body` with the console held, so that several `text`/`number` calls make one uninterrupted line.
/// Interrupts are masked while the console is held: a thread preempted with the console would keep it on this core while
/// the kernel lock moves on, and the core that next needs the console would wait for a thread that cannot run (lot 16c).
pub fn locked<R>(body: impl FnOnce() -> R) -> R {
    let saved = crate::arch::irq_save();
    let me = crate::smp::core_id();
    LOCK.lock(me, core::hint::spin_loop);
    let result = body();
    let _ = LOCK.unlock(me);
    crate::arch::irq_restore(saved);
    result
}

/// Does the calling core hold the console? (An interrupt taken then means `locked` let interrupts in.)
pub fn held_by_me() -> bool {
    LOCK.owner() == crate::smp::core_id()
}

/// The dying core takes the console whatever its state: whoever held it is gone or about to be silenced.
pub fn seize() {
    LOCK.force_unlock();
    LOCK.lock(crate::smp::core_id(), core::hint::spin_loop);
}

pub fn text(value: &str) {
    locked(|| {
        for byte in value.bytes() {
            transmit(byte);
        }
    })
}
pub fn byte(value: u8) {
    locked(|| transmit(value))
}
pub fn number(key: &str, value: u64) {
    locked(|| {
        text("DIAG "); text(key); text("=0x");
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for digit in (0..16).rev() {
            transmit(HEX[((value >> (digit * 4)) & 15) as usize]);
        }
        text("\n");
    })
}

#[cfg(feature = "desktop-session")]
pub fn enable_input() { PORT.enable_receive(); }

#[cfg(feature = "desktop-session")]
pub fn read_input() -> Option<u8> { PORT.try_read_byte() }
