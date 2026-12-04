//! The echo service (TCP port 7): one child per connection. Capabilities: 0 = Console, 1 = Net, 2 = Spawner.
#![no_std]
#![no_main]

use libivoire::{accept, cap_close, initial_handle, listen, program, rights, socket, spawn};

const PORT: u16 = 7;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let (net, spawner) = (initial_handle(1), initial_handle(2));
    let server = socket(net);
    if server < 0 || listen(server as u64, PORT) != 0 {
        libivoire::service_log!("echod: cannot listen on {}", "echod : impossible de se mettre en attente sur {}", PORT);
        libivoire::exit(1);
    }
    libivoire::service_log!("echod: listening on {}", "echod : en attente sur {}", PORT);
    loop {
        let connection = accept(server as u64);
        if connection < 0 {
            libivoire::service_log!("echod: accept failed ({})", "echod : connexion entrante impossible ({})", connection);
            libivoire::exit(2);
        }
        let connection = connection as u64;
        // one process per connection, holding only that connection
        let child = spawn(spawner, program::ECHO_CONN, &[(connection, rights::READ | rights::WRITE)]);
        if child >= 0 {
            cap_close(child as u64); // nobody waits for it: its place in the budget returns when it ends
        } else {
            libivoire::service_log!("echod: cannot start a handler ({})", "echod : impossible de traiter la connexion ({})", child);
        }
        cap_close(connection); // the handler has its own reference; ours would keep the connection open
    }
}
