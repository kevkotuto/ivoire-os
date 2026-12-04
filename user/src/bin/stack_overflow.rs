//! Recurses with big frames until the stack runs out: the unmapped guard below it must kill the process (data abort).
#![no_std]
#![no_main]

fn descend(depth: u64) -> u64 {
    let mut frame = [0u8; 2048];
    frame[(depth as usize) % 2048] = depth as u8;
    let inner = descend(depth + 1);
    core::hint::black_box(&frame);
    inner + u64::from(frame[0])
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    libivoire::exit(descend(0) as i32)
}
