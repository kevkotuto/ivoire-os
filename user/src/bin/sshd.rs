//! Listen for SSH administration sessions, with a fixed concurrency and lifetime.
#![no_std]
#![no_main]

#[path = "../ssh_admin.rs"]
mod ssh_admin;

use libivoire::{
    EAGAIN, accept, cap_close, exit, initial_handle, kill, listen, program, rights,
    sleep_ticks, socket, spawn, try_wait,
};

const PORT: u16 = 22;
const MAX_SESSIONS: usize = 4;
const SESSION_TICKS: u64 = 1500; // 15 seconds, including key exchange and command execution.

struct Session {
    worker: u64,
    watchdog: u64,
}

fn reap(sessions: &mut [Option<Session>; MAX_SESSIONS]) {
    for slot in sessions {
        let Some(session) = slot.as_ref() else {
            continue;
        };
        let mut status = 0;
        if try_wait(session.worker, &mut status) != EAGAIN {
            kill(session.watchdog);
            cap_close(session.watchdog);
            cap_close(session.worker);
            *slot = None;
        } else if try_wait(session.watchdog, &mut status) != EAGAIN {
            kill(session.worker);
        }
    }
}

/// A watchdog has only a WAIT|KILL capability for its worker, with no listener, config or spawner.
fn watchdog(target: u64) -> ! {
    let mut status = 0;
    if try_wait(target, &mut status) == EAGAIN {
        sleep_ticks(SESSION_TICKS);
        kill(target);
    }
    exit(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut status = 0;
    let first = initial_handle(0);
    if matches!(try_wait(first, &mut status), 0 | EAGAIN) {
        watchdog(first);
    }

    let (net, spawner, config) = (initial_handle(1), initial_handle(2), initial_handle(3));
    let Some(validated) = ssh_admin::Config::read(config) else {
        libivoire::service_log!("sshd: invalid configuration", "sshd : configuration invalide");
        exit(1);
    };
    drop(validated);
    let listener = socket(net);
    if listener < 0 || listen(listener as u64, PORT) != 0 {
        libivoire::service_log!("sshd: cannot listen on {}", "sshd : impossible de se mettre en attente sur {}", PORT);
        exit(1);
    }
    libivoire::service_log!("sshd: listening on {}", "sshd : en attente sur {}", PORT);

    let mut sessions = [const { None }; MAX_SESSIONS];
    loop {
        reap(&mut sessions);
        let Some(slot) = sessions.iter_mut().find(|session| session.is_none()) else {
            if sleep_ticks(1) < 0 {
                for session in sessions.iter().flatten() {
                    kill(session.worker);
                    kill(session.watchdog);
                }
                exit(1);
            }
            continue;
        };
        let connection = accept(listener as u64);
        if connection < 0 {
            exit(1);
        }
        let worker = spawn(
            spawner,
            program::SSH_SESSION,
            &[
                (connection as u64, rights::READ | rights::WRITE),
                (config, rights::READ),
            ],
        );
        cap_close(connection as u64);
        if worker < 0 {
            continue;
        }
        let worker = worker as u64;
        let watchdog = spawn(
            spawner,
            program::SSHD,
            &[(worker, rights::WAIT | rights::KILL)],
        );
        if watchdog < 0 {
            kill(worker);
            cap_close(worker);
            continue;
        }
        *slot = Some(Session {
            worker,
            watchdog: watchdog as u64,
        });
    }
}
