//! One boot frame through the BCM2711 VideoCore property mailbox.
use core::arch::asm;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
#[cfg(feature = "pi4-bureau")]
use core::sync::atomic::AtomicUsize;
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "pi4-bench")]
#[path = "perf.rs"]
mod perf;
#[cfg(feature = "pi4-bench")]
pub use perf::next_frame;

const MAILBOX: usize = 0xfe00_b880;
const READ: usize = MAILBOX;
const READ_STATUS: usize = MAILBOX + 0x18;
const WRITE: usize = MAILBOX + 0x20;
const WRITE_STATUS: usize = MAILBOX + 0x38;
const EMPTY: u32 = 1 << 30;
const FULL: u32 = 1 << 31;
const PROPERTY_CHANNEL: u32 = 8;
const DIRECT_BUS_ALIAS: u32 = 0xc000_0000;
const VC_RAM_LIMIT: usize = 0x4000_0000;

const WIDTH: u32 = if cfg!(feature = "pi4-bureau") {
    800
} else {
    640
};
const PIXEL_ORDER: u32 = if cfg!(feature = "pi4-bureau") { 0 } else { 1 };
const HEIGHT: u32 = 480;
const PHYSICAL: usize = 2;
const VIRTUAL: usize = 7;
const OFFSET: usize = 12;
const DEPTH: usize = 17;
const ORDER: usize = 21;
const ALPHA: usize = 25;
const ALLOCATION: usize = 29;
const PITCH: usize = 34;
const VC_MEMORY: usize = 38;
const WORDS: usize = 44;
const RESPONSE: u32 = 1 << 31;

#[rustfmt::skip]
const REQUEST: [u32; WORDS] = [
    (WORDS * 4) as u32, 0,
    0x0004_8003, 8, 0, WIDTH, HEIGHT, // Physical size
    0x0004_8004, 8, 0, WIDTH, HEIGHT, // Virtual size
    0x0004_8009, 8, 0, 0, 0,          // Virtual offset
    0x0004_8005, 4, 0, 32,            // 32 bits per pixel
    0x0004_8006, 4, 0, PIXEL_ORDER,   // Pixel order (0: BGR, 1: RGB)
    0x0004_8007, 4, 0, 2,             // Ignore alpha
    0x0004_0001, 8, 0, 4096, 0,       // Allocate with page alignment
    0x0004_0008, 4, 0, 0,             // Get pitch
    0x0001_0006, 8, 0, 0, 0,          // Get reserved VideoCore memory
    0,
];

#[repr(C, align(64))]
struct Message([u32; WORDS]);

// Firmware may finish a request after our timeout. Give it permanent backing
// and issue the request at most once, so no later user can reuse that storage.
static mut BUFFER: Message = Message([0; WORDS]);
static REQUESTED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    static __raspi4_image_end: u8;
}

fn barrier() {
    // Safety: publish and complete CPU memory accesses before crossing to VideoCore.
    unsafe { asm!("dsb sy", options(nostack)) };
}

fn ticks() -> u64 {
    let value: u64;
    // Safety: the Pi 4 entry enables access to the physical timer at EL1.
    unsafe { asm!("mrs {value}, cntpct_el0", value = out(reg) value, options(nomem, nostack)) };
    value
}

fn counter_frequency() -> u64 {
    let value: u64;
    // Safety: read-only access from EL1.
    unsafe { asm!("mrs {value}, cntfrq_el0", value = out(reg) value, options(nomem, nostack)) };
    value
}

fn wait_for_status(register: usize, mask: u32, start: u64, timeout: u64) -> bool {
    // Keep boot bounded even if the firmware leaves the timer stopped.
    for _ in 0..2_000_000 {
        // Safety: register is the mailbox read or write status register.
        if unsafe { read_volatile(register as *const u32) } & mask == 0 {
            return true;
        }
        if ticks().wrapping_sub(start) >= timeout {
            break;
        }
    }
    false
}

fn exchange() -> Option<*const u32> {
    let buffer = addr_of_mut!(BUFFER).cast::<u32>();
    let address = buffer.addr();
    if address & 15 != 0 || address >= VC_RAM_LIMIT - WORDS * 4 {
        return None;
    }
    let control: u64;
    // Safety: these read-only accesses are valid on the Pi 4 EL1 boot path.
    unsafe {
        asm!("mrs {value}, sctlr_el1", value = out(reg) control, options(nomem, nostack));
    }
    let frequency = counter_frequency();
    if control & ((1 << 25) | (1 << 2) | 1) != 0 || frequency == 0 {
        return None;
    }
    // Boot parks every other core and masks IRQs. Avoid an exclusive access
    // to memory while translation is disabled.
    if REQUESTED.load(Ordering::Relaxed) {
        return None;
    }
    REQUESTED.store(true, Ordering::Relaxed);
    for (index, word) in REQUEST.iter().copied().enumerate() {
        // Safety: the boot core owns the aligned request buffer until it rings the mailbox.
        unsafe { write_volatile(buffer.add(index), word) };
    }
    let start = ticks();
    let timeout = frequency / 2;
    if !wait_for_status(WRITE_STATUS, FULL, start, timeout) {
        return None;
    }

    let message = address as u32 | DIRECT_BUS_ALIAS | PROPERTY_CHANNEL;
    barrier();
    // Safety: this is the mailbox write data port at the documented BCM2711 base.
    unsafe { write_volatile(WRITE as *mut u32, message) };
    for _ in 0..64 {
        if !wait_for_status(READ_STATUS, EMPTY, start, timeout) {
            return None;
        }
        // Safety: the status register indicated there is a message available.
        let response = unsafe { read_volatile(READ as *const u32) };
        if response == message {
            barrier();
            return Some(buffer.cast_const());
        }
    }
    None
}

struct Framebuffer {
    base: usize,
    pitch: usize,
    width: usize,
    height: usize,
    rgb: bool,
}

impl Framebuffer {
    fn negotiate() -> Option<Self> {
        Self::from_response(exchange()?)
    }

    fn from_response(buffer: *const u32) -> Option<Self> {
        // Safety: the firmware reply has completed, and every index here is inside Message.
        let word = |index: usize| unsafe { read_volatile(buffer.add(index)) };
        if word(0) != REQUEST[0] || word(1) != RESPONSE || word(WORDS - 1) != 0 {
            return None;
        }
        for index in [
            PHYSICAL, VIRTUAL, OFFSET, DEPTH, ORDER, ALPHA, ALLOCATION, PITCH, VC_MEMORY,
        ] {
            if word(index) != REQUEST[index]
                || word(index + 1) != REQUEST[index + 1]
                || word(index + 2) != (RESPONSE | REQUEST[index + 1])
            {
                return None;
            }
        }

        let width = word(PHYSICAL + 3) as usize;
        let height = word(PHYSICAL + 4) as usize;
        let order = word(ORDER + 3);
        if !(320..=1920).contains(&width)
            || !(200..=1080).contains(&height)
            || word(VIRTUAL + 3) as usize != width
            || word(VIRTUAL + 4) as usize != height
            || word(OFFSET + 3) != 0
            || word(OFFSET + 4) != 0
            || word(DEPTH + 3) != 32
            || order > 1
            || word(ALPHA + 3) != 2
        {
            return None;
        }

        // The 32-bit GPU bus supplies the alias in bits 31:30, above the low RAM.
        let base = (word(ALLOCATION + 3) & 0x3fff_ffff) as usize;
        let length = word(ALLOCATION + 4) as usize;
        let pitch = word(PITCH + 3) as usize;
        let vc_base = (word(VC_MEMORY + 3) & 0x3fff_ffff) as usize;
        let vc_end = vc_base.checked_add(word(VC_MEMORY + 4) as usize)?;
        let allocated_end = base.checked_add(length)?;
        let visible_bytes = height.checked_mul(pitch)?;
        if base & 4095 != 0
            || pitch % 4 != 0
            || pitch < width.checked_mul(4)?
            || visible_bytes > length
            || vc_base < addr_of!(__raspi4_image_end).addr()
            || vc_end > VC_RAM_LIMIT
            || base < vc_base
            || allocated_end > vc_end
        {
            return None;
        }
        Some(Self {
            base,
            pitch,
            width,
            height,
            rgb: order == 1,
        })
    }

    #[cfg(any(not(feature = "pi4-bureau"), feature = "pi4-bench"))]
    fn rect(&self, x: usize, y: usize, width: usize, height: usize, color: [u8; 3]) {
        debug_assert!(x + width <= self.width && y + height <= self.height);
        let [r, g, b] = color;
        let pixel = if self.rgb {
            [r, g, b, 255]
        } else {
            [b, g, r, 255]
        };
        let value = u32::from_le_bytes(pixel);
        for y in y..y + height {
            let row = self.base + y * self.pitch;
            for x in x..x + width {
                // Safety: the validated pitch/range covers these aligned pixels in VideoCore RAM.
                unsafe { write_volatile((row + x * 4) as *mut u32, value) };
            }
        }
    }

    #[cfg(not(feature = "pi4-bureau"))]
    fn draw(&self) {
        let width = self.width;
        let height = self.height;
        let third = width / 3;
        self.rect(0, 0, width, height, [0x14, 0x23, 0x31]);
        self.rect(0, 32, third, 32, [0xf7, 0x7f, 0x00]);
        self.rect(third, 32, third, 32, [0xff, 0xff, 0xff]);
        self.rect(third * 2, 32, width - third * 2, 32, [0x00, 0x9e, 0x60]);
        self.rect(
            width / 8,
            height / 3,
            width - 2 * (width / 8),
            height / 3,
            [0x1b, 0x31, 0x42],
        );

        // Seven rows of five pixels per glyph, including the gap between words.
        const GLYPHS: [[u8; 7]; 9] = [
            [31, 4, 4, 4, 4, 4, 31],      // I
            [17, 17, 17, 17, 17, 10, 4],  // V
            [14, 17, 17, 17, 17, 17, 14], // O
            [31, 4, 4, 4, 4, 4, 31],      // I
            [30, 17, 17, 30, 20, 18, 17], // R
            [31, 16, 16, 30, 16, 16, 31], // E
            [0; 7],
            [14, 17, 17, 17, 17, 17, 14], // O
            [15, 16, 16, 14, 1, 1, 30],   // S
        ];
        const SCALE: usize = 4;
        let left = (width - (GLYPHS.len() * 6 - 1) * SCALE) / 2;
        let top = (height - 7 * SCALE) / 2;
        for (letter, glyph) in GLYPHS.iter().enumerate() {
            for (row, bits) in glyph.iter().copied().enumerate() {
                for column in 0..5 {
                    if bits & (1 << (4 - column)) != 0 {
                        let x = left + (letter * 6 + column) * SCALE;
                        let y = top + row * SCALE;
                        self.rect(x, y, SCALE, SCALE, [0xff, 0xff, 0xff]);
                    }
                }
            }
        }
    }
}

// The Pi mailbox owns the assigned memory. Only the local UI on the boot core
// accesses it once the response has been validated.
#[cfg(feature = "pi4-bureau")]
static DESKTOP_BASE: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "pi4-bureau")]
static DESKTOP_STRIDE: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "pi4-bureau")]
pub fn surface() -> Option<(*mut u32, usize, usize, usize)> {
    let base = DESKTOP_BASE.load(Ordering::Acquire);
    (base != 0).then(|| {
        (
            base as *mut u32,
            WIDTH as usize,
            HEIGHT as usize,
            DESKTOP_STRIDE.load(Ordering::Relaxed),
        )
    })
}

/// Initialize the Pi 4 display on the boot core at EL1, MMU and data cache off.
pub fn show() -> bool {
    let Some(screen) = Framebuffer::negotiate() else {
        return false;
    };
    #[cfg(feature = "pi4-bureau")]
    {
        // The shared desktop stores 0x00RRGGBB values. Little-endian memory
        // therefore contains B,G,R,X in that order, with alpha ignored.
        if screen.rgb || screen.width != WIDTH as usize || screen.height != HEIGHT as usize {
            return false;
        }
        DESKTOP_STRIDE.store(screen.pitch / size_of::<u32>(), Ordering::Relaxed);
        DESKTOP_BASE.store(screen.base, Ordering::Release);
    }
    #[cfg(not(feature = "pi4-bureau"))]
    {
        screen.draw();
        barrier();
        #[cfg(feature = "pi4-bench")]
        perf::run(&screen);
    }
    true
}
