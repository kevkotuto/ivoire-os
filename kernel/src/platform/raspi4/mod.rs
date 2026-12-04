use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};

#[cfg(feature = "pi4-desktop")]
mod desktop;
#[cfg(feature = "pi4-bureau")]
pub(crate) use desktop::surface as desktop_surface;
#[path = "../../drivers/pl011_port.rs"]
mod pl011;
#[cfg(feature = "pi4-usb")]
mod usb;

global_asm!(include_str!("boot.S"));

const GPIO_FUNCTION_1: *mut u32 = 0xfe20_0004 as *mut u32;
const GPIO_PULL_0: *mut u32 = 0xfe20_00e4 as *mut u32;
// Safety: the Pi 4 low peripheral map exposes UART0 here. Only the boot core accesses it.
const UART: pl011::Port = unsafe { pl011::Port::new(0xfe20_1000) };

fn route_uart0_to_header() {
    // GPIO 14 and 15 use ALT0 for PL011 TXD0/RXD0. Preserve the other pin settings.
    const PINS: u32 = (0b111 << 12) | (0b111 << 15);
    const UART_ALT0: u32 = (0b100 << 12) | (0b100 << 15);
    const PULLS: u32 = (0b11 << 28) | (0b11 << 30);
    // Safety: these aligned GPIO registers are in the BCM2711 low peripheral map.
    unsafe {
        write_volatile(GPIO_PULL_0, read_volatile(GPIO_PULL_0) & !PULLS);
        write_volatile(
            GPIO_FUNCTION_1,
            (read_volatile(GPIO_FUNCTION_1) & !PINS) | UART_ALT0,
        );
    }
}

fn serial_write(bytes: impl IntoIterator<Item = u8>) {
    for byte in bytes {
        if !UART.write_byte(byte) {
            halt();
        }
    }
}

fn serial_line(message: &str) {
    serial_write(message.bytes().chain([b'\r', b'\n']));
}

#[cfg(feature = "pi4-bureau")]
pub(crate) fn console_text(value: &str) {
    serial_write(value.bytes());
}

#[cfg(feature = "pi4-bureau")]
fn serve_desktop(mut console: crate::input_console::Console) -> ! {
    let frame_ticks = usb::ticks_per_ms().unwrap_or(0) * 16;
    loop {
        // Only the finite probe/handshake owns the busy indicator, never the idle attach wait.
        let require_change = match console.with_busy(usb::counter, frame_ticks, usb::BootHid::open) {
            Ok(Some(mut input)) => {
                serial_line("IVOIRE PI4 USB HID PRET");
                let mut deliver = |event| match event {
                    usb::Event::Key { usage, down, modifiers } => {
                        console.physical_key(usage, down, modifiers);
                    }
                    usb::Event::Mouse { dx, dy, buttons, pressed } => {
                        console.physical_pointer(i32::from(dx), i32::from(dy), buttons & pressed & 1 != 0);
                    }
                };
                let reason = loop {
                    if let Err(reason) = input.poll(&mut deliver) {
                        break reason;
                    }
                    input.wait_tick();
                };
                if let Err(error) = input.stop(&mut deliver) {
                    serial_line(error);
                    halt();
                }
                serial_line(reason);
                reason != usb::DISCONNECTED
            }
            Ok(None) => {
                let attached = usb::attached();
                serial_line(if attached { "IVOIRE PI4 USB HID NON PRIS EN CHARGE" }
                            else { "IVOIRE PI4 USB HID ABSENT" });
                attached
            }
            Err(reason) => {
                serial_line(reason);
                true
            }
        };
        if let Err(reason) = usb::wait_for_attach(require_change) {
            serial_line(reason);
            halt();
        }
    }
}

fn halt() -> ! {
    loop {
        // Safety: WFE needs no memory or stack and works with interrupts masked.
        unsafe { asm!("wfe", options(nomem, nostack, preserves_flags)) };
    }
}

#[cfg(feature = "pi4-bench")]
fn wait_for_bench_commands() -> ! {
    // The measurement profile deliberately polls one core to avoid IRQ setup and wake-up latency.
    loop {
        if UART.try_read_byte() == Some(b'n') && desktop::next_frame() {
            serial_line("IVOIRE PI4 FRAME");
        }
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
extern "C" fn raspi4_kernel_main(_dtb: usize) -> ! {
    route_uart0_to_header();
    // 115200 baud at the firmware's 48 MHz PL011 clock.
    if !UART.initialize(26, 3) {
        halt();
    }
    #[cfg(feature = "pi4-bench")]
    UART.enable_receive();
    serial_line("IVOIRE PI4 EL1");
    #[cfg(all(feature = "pi4-usb", not(feature = "pi4-bureau")))]
    usb::report();
    #[cfg(feature = "pi4-desktop")]
    let display_ready = desktop::show();
    #[cfg(feature = "pi4-desktop")]
    serial_line(if display_ready {
        "IVOIRE PI4 AFFICHAGE OK"
    } else {
        "IVOIRE PI4 AFFICHAGE ECHEC"
    });
    #[cfg(feature = "pi4-bureau")]
    if display_ready {
        let console = crate::input_console::Console::new();
        serial_line("");
        serial_line("IVOIRE PI4 BUREAU PRET");
        serial_line("IVOIRE PI4 PRET");
        serve_desktop(console);
    }
    serial_line("IVOIRE PI4 PRET");
    #[cfg(feature = "pi4-bench")]
    if display_ready {
        wait_for_bench_commands();
    }
    halt()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    serial_line("IVOIRE PI4 PANIC");
    halt()
}
