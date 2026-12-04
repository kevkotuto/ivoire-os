//! Local boot selector. Network services start only after the final choice.
use core::sync::atomic::{AtomicU8, Ordering};

const WINDOW: u8 = 0;
const MENU: u8 = 1;
pub const NORMAL: u8 = 2;
pub const OFFLINE: u8 = 3;
pub const NETWORK: u8 = 4;
pub const TERMINAL: u8 = 5;
static MODE: AtomicU8 = AtomicU8::new(WINDOW);

pub fn mode() -> u8 { MODE.load(Ordering::Acquire) }
pub fn menu() -> bool { mode() == MENU }

pub fn key(usage: u8) -> bool {
    let old = mode();
    if old >= NORMAL { return false; }
    let next = match usage {
        0xe1 | 0xe5 => MENU,
        0x3d => OFFLINE,
        0x3e => NETWORK,
        0x3f => TERMINAL,
        0x28 | 0x29 if old == MENU => NORMAL,
        _ if old == MENU => return true,
        _ => NORMAL,
    };
    if MODE.compare_exchange(old, next, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return false;
    }
    if next == MENU && old != MENU {
        crate::uart::text("IVOS_BOOT_MENU F4 hors ligne | F5 reseau | F6 terminal | Entree normal\n");
    }
    old == MENU || next != NORMAL
}

pub fn choose() -> u8 {
    let start = crate::sched::now_ticks();
    while mode() < NORMAL {
        if crate::sched::now_ticks().wrapping_sub(start) >= 250 {
            let _ = MODE.compare_exchange(WINDOW, NORMAL, Ordering::AcqRel, Ordering::Acquire);
        }
        crate::sched::sleep_ticks(1);
    }
    mode()
}

pub fn diagnostic(line: &str) -> alloc::string::String {
    use alloc::format;
    match line.trim() {
        "disque" => match crate::blk::sectors_of(1) {
            Ok(n) => format!("Volume système : {} secteurs de 512 octets", n),
            Err(_) => "Volume système indisponible".into(),
        },
        "verifier" => crate::vfs::inspect_snapshot(),
        "vider-cache" => if crate::blk::flush_of(1).is_ok() {
            "Cache du périphérique synchronisé".into()
        } else { "Synchronisation du périphérique indisponible".into() },
        "aide" | "" => "aide   disque   verifier   vider-cache".into(),
        _ => "Commande inconnue. Tapez aide.".into(),
    }
}

pub fn force_terminal() { MODE.store(TERMINAL, Ordering::Release); }

/// Local serial recovery also works when no graphical output or keyboard is present.
pub fn serial_terminal() -> ! {
    crate::uart::enable_input();
    crate::uart::text("ivOS > aide | disque | verifier | vider-cache\n> ");
    let mut line = alloc::string::String::new();
    let mut previous_cr = false;
    loop {
        while let Some(byte) = crate::uart::read_input() {
            match byte {
                b'\n' if previous_cr => {}
                b'\r' | b'\n' => {
                    crate::uart::text("\n");
                    crate::uart::text(&diagnostic(&line));
                    crate::uart::text("\n> ");
                    line.clear();
                }
                8 | 127 if !line.is_empty() => { line.pop(); crate::uart::text("\x08 \x08"); }
                32..=126 if line.len() < 128 => { line.push(char::from(byte)); crate::uart::byte(byte); }
                _ => {}
            }
            previous_cr = byte == b'\r';
        }
        crate::sched::sleep_ticks(1);
    }
}
