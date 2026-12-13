//! Boot-only inventory of the populated modern virtio-mmio transports on QEMU virt.
use crate::{uart, virtio};

const INPUT_NAME: u8 = 0x01;
const EV_KEY: u8 = 1;
const EV_REL: u8 = 2;
const KEY_ENTER: usize = 28;
const KEY_A: usize = 30;
const REL_X: usize = 0;
const REL_Y: usize = 1;

fn print_hex(value: u32, digits: u32) {
    const HEX: &[u8] = b"0123456789abcdef";
    for digit in (0..digits).rev() {
        uart::byte(HEX[((value >> (digit * 4)) & 15) as usize]);
    }
}

pub fn report() {
    let Some(devices) = virtio::devices() else {
        uart::text("IO_INVENTORY virtio-mmio unavailable\n");
        return;
    };
    for device in devices {
        let mut name = [0; 128];
        let mut name_len = 0;
        let (kind, driver) = match device.id {
            virtio::DEVICE_NET => ("network", "compiled"),
            virtio::DEVICE_BLOCK => ("block", "compiled"),
            virtio::DEVICE_ENTROPY => ("rng", "compiled"),
            virtio::DEVICE_GPU => ("gpu-2d", if cfg!(feature="desktop") {"compiled"} else {"none"}),
            virtio::DEVICE_SOUND => ("sound", if cfg!(feature="desktop-session") {"compiled"} else {"none"}),
            virtio::DEVICE_INPUT => {
                name_len = device.input_config(INPUT_NAME, 0, &mut name);
                let keyboard = device.input_has_event_bits(EV_KEY, [KEY_ENTER, KEY_A]);
                let mouse = device.input_has_event_bits(EV_REL, [REL_X, REL_Y]);
                let tablet = device.input_abs_axes().is_some();
                let kind = match (keyboard, mouse, tablet) {
                    (true, false, false) => "keyboard",
                    (false, true, false) => "mouse",
                    (false, _, true) => "tablet",
                    _ => "input",
                };
                let driver = if cfg!(feature = "local-input") { "compiled" } else { "none" };
                (kind, driver)
            }
            _ => ("unknown", "none"),
        };
        uart::locked(|| {
            uart::text("IO_DEVICE virtio-mmio slot=");
            print_hex(device.slot() as u32, 2);
            uart::text(" id=");
            print_hex(device.id, 8);
            uart::text(" kind=");
            uart::text(kind);
            uart::text(" driver=");
            uart::text(driver);
            if name_len != 0 {
                uart::text(" name=");
                for &byte in &name[..name_len] {
                    // Display names are device-supplied; never emit control or terminal escape bytes.
                    uart::byte(if (b' '..=b'~').contains(&byte) { byte } else { b'?' });
                }
            }
            uart::text("\n");
        });
    }
}
