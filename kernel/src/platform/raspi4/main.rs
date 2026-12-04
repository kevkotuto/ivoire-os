#![no_std]
#![no_main]

#[path = "mod.rs"]
mod platform;

#[cfg(feature = "pi4-bureau")]
#[path = "../../desktop_view.rs"]
mod desktop_view;
#[cfg(feature = "pi4-bureau")]
#[path = "../../input_console.rs"]
mod input_console;

#[cfg(feature = "pi4-bureau")]
mod ramfb {
    pub(crate) use crate::platform::desktop_surface as surface;
}

#[cfg(feature = "pi4-bureau")]
mod uart {
    pub fn text(value: &str) {
        crate::platform::console_text(value);
    }

    pub fn locked<F: FnOnce()>(write: F) {
        // Every other core is parked and the Pi boot profile leaves IRQs masked.
        write();
    }
}
