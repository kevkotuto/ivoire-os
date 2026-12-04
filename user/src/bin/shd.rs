//! The remote shell service (TCP port 2222): one `sh` process per connection. Capabilities: 0 = Console, 1 = Net, 2 = Spawner,
//! 3 = the root directory.
#![no_std]
#![no_main]

use libivoire::{accept, cap_close, initial_handle, initial_volume, listen, program, rights, socket, spawn, spawn_file, open, openat};

const PORT: u16 = 2222;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let (net, spawner, root) = (initial_handle(1), initial_handle(2), initial_handle(3));
    let volume = initial_volume(4);
    let shell = openat(root, b"bin/sh", open::READ | open::EXEC);
    let server = socket(net);
    if shell < 0 || server < 0 || listen(server as u64, PORT) != 0 {
        libivoire::service_log!("shd: cannot start ({})", "shd : lancement impossible ({})", shell.min(server));
        libivoire::exit(1);
    }
    libivoire::service_log!("shd: listening on {}", "shd : en attente sur {}", PORT);
    loop {
        let connection = accept(server as u64);
        if connection < 0 {
            libivoire::service_log!("shd: accept failed ({})", "shd : connexion entrante impossible ({})", connection);
            libivoire::exit(2);
        }
        let connection = connection as u64;
        let all = rights::READ | rights::WRITE | rights::EXEC | rights::DUP;
        let caps = [(connection, rights::READ | rights::WRITE | rights::DUP), (root, all), (spawner, rights::SPAWN | rights::DUP)];
        let child = if let Some(volume) = volume {
            spawn(spawner, program::SH, &[caps[0], caps[1], caps[2], (volume, libivoire::volume_service_rights(volume))])
        } else {
            spawn_file(spawner, shell as u64, &caps)
        };
        if child >= 0 {
            cap_close(child as u64);
        } else {
            libivoire::service_log!("shd: cannot start a shell ({})", "shd : impossible de lancer une console ({})", child);
        }
        cap_close(connection);
    }
}
