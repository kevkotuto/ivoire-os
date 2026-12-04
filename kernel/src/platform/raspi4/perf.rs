//! Measure framebuffer writes on the boot core, independently of the display refresh.
use core::arch::asm;
use core::fmt::{self, Write};
use core::ptr::addr_of;
use core::sync::atomic::{AtomicBool, Ordering};

use super::{BUFFER, Framebuffer, barrier, counter_frequency};

const FRAMES: usize = 120;
const TRACK_WIDTH: usize = 224;
const TRACK_HEIGHT: usize = 48;
const TILE: usize = 32;
const TRACK: [u8; 3] = [0x1b, 0x31, 0x42];
const CYAN: [u8; 3] = [0x64, 0xdc, 0xff];
const ORANGE: [u8; 3] = [0xf7, 0x7f, 0x00];

static READY: AtomicBool = AtomicBool::new(false);
static ORANGE_TILE: AtomicBool = AtomicBool::new(false);

fn sample_ticks() -> u64 {
    let value: u64;
    // Safety: the Pi 4 entry enables access to the physical counter at EL1.
    // ISB orders the counter read. The caller issues DSB after the pixel stores.
    unsafe {
        asm!("isb", "mrs {value}, cntpct_el0", value = out(reg) value, options(nostack));
    }
    value
}

fn paint(screen: &Framebuffer, frame: usize, color: [u8; 3]) {
    let left = (screen.width - TRACK_WIDTH) / 2;
    let top = screen.height - screen.height / 4 - 8;
    let x = left + frame * (TRACK_WIDTH - TILE) / (FRAMES - 1);
    screen.rect(left, top, TRACK_WIDTH, TRACK_HEIGHT, TRACK);
    screen.rect(x, top + (TRACK_HEIGHT - TILE) / 2, TILE, TILE, color);
}

struct Line {
    bytes: [u8; 96],
    len: usize,
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len + text.len();
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

fn report(args: fmt::Arguments<'_>) {
    let mut line = Line {
        bytes: [0; 96],
        len: 0,
    };
    if line.write_fmt(args).is_ok()
        && let Ok(message) = core::str::from_utf8(&line.bytes[..line.len])
    {
        super::super::serial_line(message);
    }
}

pub(super) fn run(screen: &Framebuffer) {
    let frequency = counter_frequency();
    let mut durations = [0; FRAMES];
    let start = sample_ticks();
    for (frame, duration) in durations.iter_mut().enumerate() {
        let begin = sample_ticks();
        paint(screen, frame, CYAN);
        barrier();
        *duration = sample_ticks().wrapping_sub(begin);
    }
    let total = sample_ticks().wrapping_sub(start);

    // UART I/O and formatting occur outside the timed interval.
    report(format_args!(
        "IVOIRE PI4 BENCH FREQ {frequency} FRAMES {FRAMES} TOTAL {total}"
    ));
    for (frame, ticks) in durations.iter().enumerate() {
        report(format_args!("IVOIRE PI4 BENCH FRAME {} {ticks}", frame + 1));
    }
    super::super::serial_line("IVOIRE PI4 BENCH END");
    READY.store(true, Ordering::Relaxed);
}

pub fn next_frame() -> bool {
    if !READY.load(Ordering::Relaxed) {
        return false;
    }
    let Some(screen) = Framebuffer::from_response(addr_of!(BUFFER).cast::<u32>()) else {
        return false;
    };
    let orange = !ORANGE_TILE.load(Ordering::Relaxed);
    ORANGE_TILE.store(orange, Ordering::Relaxed);
    paint(&screen, FRAMES - 1, if orange { ORANGE } else { CYAN });
    barrier();
    true
}
