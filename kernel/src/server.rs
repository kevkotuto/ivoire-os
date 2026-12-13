//! Server mode (cargo feature `server`): after the boot checks the kernel starts the network thread and the first process (`/bin/init`),
//! then stays alive scheduling. The boot self-tests are not run in this mode (they have their own scenario).
use crate::caps::{rights, Object};
use crate::loader;
use crate::process::{self, Exit};
use crate::{arch, sched, sockets, uart, vfs};

#[cfg(any(feature = "desktop", feature = "ssh-admin"))]
#[path = "fw_cfg.rs"]
pub mod fw_cfg;

#[path = "io_devices.rs"]
mod io_devices;

#[cfg(feature = "ssh-admin")]
fn ssh_entropy_ready() -> bool {
    let start = sched::now_ticks();
    loop {
        match crate::rng::read(32, |_| true) {
            Ok(count) => return count != 0,
            Err(crate::rng::Error::Pending) if sched::now_ticks().wrapping_sub(start) < 100 => {
                if !sched::sleep_ticks(1) {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
}

#[cfg(feature = "ssh-admin")]
fn start_ssh_admin() {
    use crate::{programs, ssh_admin};

    match ssh_admin::provision() {
        Ok(()) => {}
        Err(ssh_admin::Error::Missing) => { uart::text("SSH_ADMIN=missing\n"); return; }
        Err(ssh_admin::Error::Invalid) => { uart::text("SSH_ADMIN=invalid\n"); return; }
    }
    if !ssh_entropy_ready() {
        ssh_admin::wipe();
        uart::text("SSH_ADMIN=no_entropy\n");
        return;
    }
    let caps = [
        (Object::Console, rights::WRITE),
        (Object::Net, rights::NET),
        (Object::Spawner, rights::SPAWN),
        (Object::SshAdminConfig, rights::READ | rights::DUP),
    ];
    // Each of the four admitted connections uses a worker and its watchdog.
    let started = programs::program(programs::SSHD)
        .and_then(|image| loader::spawn_with_budget(image, &caps, 8).ok());
    if let Some(tid) = started {
        sched::detach(tid);
        uart::text("SSH_ADMIN=started\n");
    } else {
        ssh_admin::wipe();
        uart::text("SSH_ADMIN=spawn_failed\n");
    }
}

pub fn run() -> ! {
    #[cfg(feature="desktop-session")]
    crate::desktop_view::display::load();
    #[cfg(feature = "desktop-session")]
    if crate::ramfb::init() {
        uart::text(if crate::virtio_gpu::active() { "DISPLAY=virtio-gpu-2d\n" } else { "RAMFB=ready\n" });
        crate::desktop_view::boot_splash(1);
    } else {
        uart::text("RAMFB=unavailable\n");
        crate::boot_mode::force_terminal();
    }
    // Restore the system preferences before starting local input or the first service.
    let (root, _) = vfs::root_cap();
    io_devices::report();
    #[cfg(all(feature = "desktop", not(feature = "desktop-session")))]
    uart::text(if !crate::ramfb::init() {"RAMFB=unavailable\n"} else if crate::virtio_gpu::active() {"DISPLAY=virtio-gpu-2d\n"} else {"RAMFB=ready\n"});
    sched::start_ticks();
    #[cfg(feature = "desktop-session")]
    crate::desktop_view::boot_splash(2);
    #[cfg(feature = "local-input")]
    crate::input::start();
    #[cfg(feature = "desktop-session")]
    {
        let mode = crate::boot_mode::choose();
        if mode != crate::boot_mode::NORMAL {
            uart::text(match mode {
                crate::boot_mode::NETWORK => "IVOS_BOOT=safe-network\n",
                crate::boot_mode::OFFLINE => "IVOS_BOOT=safe-offline\n",
                _ => "IVOS_BOOT=terminal\n",
            });
            if mode == crate::boot_mode::NETWORK { crate::desktop_network::restore(); }
            if mode == crate::boot_mode::NETWORK && sched::spawn_detached(sockets::netd, 0).is_err() {
                crate::fatal_panic("netd_not_started");
            }
            if mode == crate::boot_mode::TERMINAL { crate::boot_mode::serial_terminal(); }
            // Local input owns the desktop or recovery console. Skip autostart services.
            loop { sched::sleep_ticks(1000); }
        }
        crate::desktop_network::restore();
        uart::text("IVOS_BOOT=normal\n");
    }
    #[cfg(not(feature = "desktop-session"))]
    crate::net::restore_interface();
    #[cfg(feature = "test-rng")]
    crate::rng::test_probe();
    if sched::spawn_detached(sockets::netd, 0).is_err() {
        crate::fatal_panic("netd_not_started");
    }
    #[cfg(feature = "test-desktop-network")]
    crate::desktop_network::test_configuration();
    #[cfg(feature = "test-connect6")]
    if crate::net::mac().ok() == Some([0x52, 0x54, 0, 0, 0, 2]) {
        let before = sched::now_ticks();
        while crate::desktop_ipv6::snapshot().link_local.is_none() && sched::now_ticks() - before < 500 {
            sched::sleep_ticks(1);
        }
        let probe = include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/sock6_probe.elf"));
        let caps = [(Object::Console, rights::WRITE), (Object::Net, rights::NET)];
        let code = loader::spawn_with(probe, &caps).ok().and_then(crate::process::wait);
        if code == Some(crate::process::Exit::Code(0)) { uart::text("IVOS_CONNECT6_ECHO_OK\n"); }
        else { uart::text("IVOS_CONNECT6_FAILED "); uart::text(&alloc::format!("{code:?}\n")); }
    }
    #[cfg(feature = "ssh-admin")]
    start_ssh_admin();
    let diagnostic_volume = cfg!(feature = "lab-volume") && vfs::lab_volume_size().is_ok_and(|size| size != 0);
    let caps = [
        (Object::Console, rights::WRITE | rights::DUP),
        (Object::Net, rights::NET | rights::DUP),
        (Object::Spawner, rights::SPAWN | rights::DUP),
        (root, rights::READ | rights::WRITE | rights::EXEC | rights::DUP),
        (Object::Volume, rights::READ | rights::DUP | rights::EJECT |
            if cfg!(feature = "lab-volume-write") && crate::blk::durable_writes(crate::blk::LAB_VOLUME) { rights::WRITE } else { 0 }),
    ];
    let result = if diagnostic_volume {
        let image = crate::programs::program(crate::programs::INIT).expect("init incorpore");
        loader::spawn_with_budget(image, &caps, 200)
    } else {
        let init = vfs::with_fs(|fs| fs.walk(fs.root(), b"bin/init").ok())
            .and_then(|bin| vfs::read_whole(bin).ok());
        let Some(image) = init else { crate::fatal_panic("no_init") };
        loader::spawn_with_budget(&image, &caps[..4], 200)
    };
    let tid = match result {
        Ok(tid) => tid,
        Err(_) => crate::fatal_panic("init_not_started"),
    };
    uart::text("SERVER_STARTED\n");
    // The boot thread waits for init: if the first process ever ends, the system has nothing left to do.
    match process::wait(tid) {
        Some(Exit::Code(code)) => uart::number("init_exit_code", code as u64),
        Some(Exit::Killed { ec }) => uart::number("init_killed_ec", ec),
        None => uart::text("init_wait_failed\n"),
    }
    uart::text("INIT_EXITED\n");
    arch::halt()
}
