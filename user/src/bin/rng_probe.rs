//! QEMU witness for the RNG syscall. The exit status reports only the read length or a test failure.
#![no_std]
#![no_main]

use libivoire::{SYS_GETRANDOM, exit, getrandom, sleep_ticks, syscall2};

fn receive(bytes: &mut [u8], canary: u8) -> (i64, bool) {
    let mut pending = false;
    for _ in 0..500 {
        let result = getrandom(bytes);
        if result != -11 {
            return (result, pending);
        }
        pending = true;
        if bytes.iter().any(|&byte| byte != canary) {
            exit(1005);
        }
        if sleep_ticks(1) != 0 {
            break;
        }
    }
    (-11, pending)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    if syscall2(SYS_GETRANDOM, 0, 0) != 0
        || syscall2(SYS_GETRANDOM, u64::MAX, 1) != -14
        || syscall2(SYS_GETRANDOM, _start as *const () as u64, 1) != -14
    {
        exit(1001);
    }

    let mut bytes = [0x69; 512];
    let (written, _) = receive(&mut bytes, 0x69);
    if written == -19 && getrandom(&mut bytes) == -19 && bytes == [0x69; 512] {
        exit(0);
    }
    if !(32..=256).contains(&written) {
        exit(1002);
    }
    let used = written as usize;
    if bytes[used..].iter().any(|&b| b != 0x69) || bytes[..used].iter().all(|&b| b == 0x69) {
        exit(1003);
    }
    let mut next = [0; 32];
    let (second, pending) = receive(&mut next, 0);
    if second != next.len() as i64 || next == bytes[..32] {
        exit(1004);
    }
    // The test device that returns a short first read used its full rate quota.
    if used < 256 && !pending {
        exit(1006);
    }
    exit(written as i32);
}
