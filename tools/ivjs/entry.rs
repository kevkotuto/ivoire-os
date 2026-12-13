//! ivOS EL0 entry point. Only stdio and a small fixed-size input survive startup.
#![no_std]
#![no_main]
use libivoire::{self as iv, stdio};
unsafe extern "C" {
    fn evaluate(source: *const u8, length: usize, bootstrap: *const u8, size: usize) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut mode = [0u8; 4];
    let document = iv::read(stdio::ARGS, &mut mode) == 4 && mode == *b"web\0";
    for cap in [stdio::ARGS, stdio::CWD, stdio::ROOT, stdio::VOLUME] {
        iv::cap_close(cap);
    }
    let mut source = [0; 8193];
    let mut length = 0;
    loop {
        let n = iv::read(stdio::STDIN, &mut source[length..]);
        if n < 0 {
            iv::exit(1);
        }
        if n == 0 {
            break;
        }
        length += n as usize;
        if length >= source.len() {
            iv::write_all(stdio::STDERR, b"js: limit 8192 bytes\n");
            iv::exit(2)
        }
    }
    iv::cap_close(stdio::STDIN);
    if length == 0 || core::str::from_utf8(&source[..length]).is_err() {
        iv::write_all(stdio::STDERR, b"js: UTF-8 source required on stdin\n");
        iv::exit(2);
    }
    let bootstrap: &[u8] = if document {
        include_bytes!("document.js")
    } else {
        &[]
    };
    iv::exit(unsafe { evaluate(source.as_ptr(), length, bootstrap.as_ptr(), bootstrap.len()) })
}
#[unsafe(no_mangle)]
pub extern "C" fn js_stop(code: i32) -> ! {
    iv::exit(code)
}
#[unsafe(no_mangle)]
pub extern "C" fn js_write(ptr: *const u8, n: usize, error: i32) {
    let dest = if error == 0 {
        stdio::STDOUT
    } else {
        stdio::STDERR
    };
    if !iv::write_all(dest, unsafe { core::slice::from_raw_parts(ptr, n) }) {
        iv::exit(1);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn rand() -> i32 {
    let mut b = [0u8; 4];
    if iv::getrandom(&mut b) != 4 {
        iv::exit(1);
    }
    i32::from_le_bytes(b) & 0x7fffffff
}
