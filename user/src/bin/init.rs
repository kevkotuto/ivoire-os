//! The first process: starts the services and keeps them alive (a service that ends is started again).
//! Capabilities: 0 = Console, 1 = Net, 2 = Spawner, 3 = root directory.
#![no_std]
#![no_main]

use libivoire::{clock_ticks, fsync, initial_handle, open, openat, rights, sleep_ticks, spawn_file, try_wait, yield_now};
#[cfg(feature = "lab-shell-insecure")]
use libivoire::{initial_volume, program, spawn};

struct Service {
    name: &'static str,
    path: &'static [u8],
    /// Capability to the running instance, or -1.
    handle: i64,
    /// Does it get the root directory?
    #[cfg(feature = "lab-shell-insecure")]
    needs_root: bool,
}

fn start(
    service: &mut Service,
    console: u64,
    net: u64,
    spawner: u64,
    root: u64,
    #[cfg(feature = "lab-shell-insecure")] volume: Option<u64>,
) {
    let file = openat(root, service.path, open::READ | open::EXEC);
    if file < 0 {
        libivoire::service_log!("init: no {} ({})", "init : {} introuvable ({})", service.name, file);
        return;
    }
    let caps = [(console, rights::WRITE), (net, rights::NET), (spawner, rights::SPAWN | rights::DUP)];
    let handle = match service {
        #[cfg(feature = "lab-shell-insecure")]
        Service { needs_root: true, .. } => {
            let root = (root, rights::READ | rights::WRITE | rights::EXEC | rights::DUP);
            if let Some(volume) = volume {
                let volume = (volume, libivoire::volume_service_rights(volume));
                spawn(spawner, program::SHD, &[caps[0], caps[1], caps[2], root, volume])
            } else {
                spawn_file(spawner, file as u64, &[caps[0], caps[1], caps[2], root])
            }
        }
        _ => spawn_file(spawner, file as u64, &caps),
    };
    libivoire::cap_close(file as u64);
    if handle < 0 {
        libivoire::service_log!("init: cannot start {} ({})", "init : lancement de {} impossible ({})", service.name, handle);
    } else {
        libivoire::service_log!("init: {} started", "init : {} en service", service.name);
        service.handle = handle;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let (console, net, spawner, root) = (initial_handle(0), initial_handle(1), initial_handle(2), initial_handle(3));
    #[cfg(feature = "lab-shell-insecure")]
    let volume = initial_volume(4);
    libivoire::service_log!("init: starting", "init : mise en route");
    let mut services = [
        Service {
            name: "echod", path: b"bin/echod", handle: -1,
            #[cfg(feature = "lab-shell-insecure")]
            needs_root: false,
        },
        #[cfg(feature = "lab-shell-insecure")]
        Service { name: "shd", path: b"bin/shd", handle: -1, needs_root: true },
    ];
    let mut next_sync = clock_ticks() as u64 + 3000;
    loop {
        // every 30 s the file system is made durable (the shell's `sync` does it on demand)
        if clock_ticks() as u64 >= next_sync {
            let generation = fsync(root);
            if generation < 0 {
                libivoire::service_log!("init: sync failed ({})", "init : synchronisation impossible ({})", generation);
            }
            next_sync = clock_ticks() as u64 + 3000;
        }
        for service in services.iter_mut() {
            if service.handle < 0 {
                start(
                    service, console, net, spawner, root,
                    #[cfg(feature = "lab-shell-insecure")]
                    volume,
                );
                continue;
            }
            let mut status = 0i64;
            if try_wait(service.handle as u64, &mut status) == 0 {
                libivoire::service_log!("init: {} ended with {}, restarting", "init : {} quitte avec le code {}, relance", service.name, status);
                libivoire::cap_close(service.handle as u64);
                service.handle = -1;
            }
        }
        if sleep_ticks(100) < 0 {
            yield_now(); // no timer tick (only in the self-tests): just give way
        }
    }
}
