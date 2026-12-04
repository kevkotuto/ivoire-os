//! The SDK's `println!` over the Console capability (capability 0). Exit code 0.
#![no_std]
#![no_main]

use libivoire::println;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    println!("hello {} from ivoire, pid {}", 42, libivoire::getpid());
    let long = [b'x'; 600];
    println!("{}", core::str::from_utf8(&long).unwrap_or("?")); // longer than one write: sent in pieces
    libivoire::exit(0)
}
