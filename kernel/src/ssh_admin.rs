//! Boot-only, capability-protected SSH configuration store.
use core::ptr::write_volatile;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::server::fw_cfg::Firmware;
pub use crate::server::fw_cfg::Error;
use crate::ssh_admin_config;

pub const SIZE: usize = ssh_admin_config::SIZE;
static READY: AtomicBool = AtomicBool::new(false);
static mut CONFIG: [u8; SIZE] = [0; SIZE];

/// Start-up only, before a config capability can be granted.
pub fn provision() -> Result<(), Error> {
    let bus = Firmware::open()?;
    // Safety: called only by the boot thread before any capability exists.
    let config = unsafe { &mut *core::ptr::addr_of_mut!(CONFIG) };
    bus.read_ssh_config(config)?;
    if !ssh_admin_config::valid(config) {
        wipe();
        return Err(Error::Invalid);
    }
    READY.store(true, Ordering::Release);
    Ok(())
}

/// Used only when start-up fails, before any process could receive the capability.
pub fn wipe() {
    READY.store(false, Ordering::Release);
    let data = core::ptr::addr_of_mut!(CONFIG).cast::<u8>();
    for i in 0..SIZE {
        // Safety: in-bounds and only the boot thread has access on failure.
        unsafe { write_volatile(data.add(i), 0) };
    }
}

pub fn copy_to(space: &crate::aspace::AddressSpace, out: u64) -> u64 {
    use crate::sysabi::{err, EFAULT, ENODEV};
    if !READY.load(Ordering::Acquire) {
        return err(ENODEV);
    }
    // Safety: once published to a process, the boot thread never writes CONFIG again.
    let config = unsafe { &*core::ptr::addr_of!(CONFIG) };
    match crate::uaccess::copy_to_user(space, out, config) {
        Ok(()) => SIZE as u64,
        Err(_) => err(EFAULT),
    }
}
