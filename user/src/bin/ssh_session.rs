//! One authenticated SSH transport. The only command is a read-only kernel status snapshot.
#![no_std]
#![no_main]

#[path = "../ssh_admin.rs"]
mod ssh_admin;

use core::fmt::{self, Write};
use libivoire::{
    EAGAIN, SYS_GETRANDOM, exit, initial_handle, read, sleep_ticks, syscall2, sysinfo, write_all,
};
use sunset::{ChanData, ChanFail, Event, PubKey, Runner, ServEvent, Server, SignKey};

const PACKET_BUFFER: usize = 8192;
const MAX_INPUT: usize = 64 * 1024;

/// getrandom 0.4's custom ABI can provide an uninitialized destination.
#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(
    dest: *mut u8,
    len: usize,
) -> Result<(), getrandom::Error> {
    let mut filled = 0;
    let mut retries = 100;
    while filled < len {
        // Safety: the caller supplies a writable range of len bytes. The syscall initializes bytes directly.
        let pointer = unsafe { dest.add(filled) };
        let result = syscall2(SYS_GETRANDOM, pointer as u64, (len - filled) as u64);
        if result > 0 && result as usize <= len - filled {
            filled += result as usize;
        } else if result == EAGAIN && retries > 0 && sleep_ticks(1) == 0 {
            retries -= 1;
        } else {
            return Err(getrandom::Error::UNEXPECTED);
        }
    }
    Ok(())
}

struct Failure;

impl From<sunset::Error> for Failure {
    fn from(_: sunset::Error) -> Self {
        Self
    }
}

struct Report {
    bytes: [u8; 320],
    len: usize,
    code: u32,
}

impl Write for Report {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.len + value.len();
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(value.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl Report {
    fn capture() -> Result<Self, Failure> {
        let mut counters = [0; 8];
        let mut report = Self {
            bytes: [0; 320],
            len: 0,
            code: 0,
        };
        if sysinfo(&mut counters) == 0 {
            let [
                free,
                total,
                threads,
                processes,
                pipes,
                sockets,
                nodes,
                ticks,
            ] = counters;
            writeln!(report,
                "IVOIRE OS\nframes_free={free} frames_total={total}\nthreads={threads} processes={processes}\npipes={pipes} sockets={sockets} fs_nodes={nodes} ticks={ticks}")
                .map_err(|_| Failure)?;
        } else {
            report.code = 1;
            writeln!(report, "{}", match libivoire::locale::language() {
                libivoire::locale::Language::French => "statut indisponible",
                libivoire::locale::Language::English => "status unavailable",
            }).map_err(|_| Failure)?;
        }
        Ok(report)
    }
}

fn flush(runner: &mut Runner<'_, Server>, socket: u64) -> Result<bool, Failure> {
    let mut flushed = false;
    loop {
        let packet = runner.output_buf();
        let count = packet.len();
        if count == 0 {
            return Ok(flushed);
        }
        if !write_all(socket, packet) {
            return Err(Failure);
        }
        runner.consume_output(count);
        flushed = true;
    }
}

fn serve(socket: u64, host: &SignKey, admins: &[u8]) -> Result<(), Failure> {
    let mut input = [0; PACKET_BUFFER];
    let mut output = [0; PACKET_BUFFER];
    let mut runner = Runner::new_server(&mut input, &mut output);
    runner.set_auth_methods(false, true)?;

    let mut buffer = [0; 256];
    let (mut start, mut end, mut received) = (0, 0, 0);
    let mut authenticated = false;
    let mut channel = None;
    let mut report = None;
    let mut sent = 0;

    loop {
        flush(&mut runner, socket)?;
        let progressed = match runner.progress()? {
            Event::Serv(ServEvent::Hostkeys(request)) => {
                request.hostkeys(&[host])?;
                true
            }
            Event::Serv(ServEvent::FirstAuth(request)) => {
                request.reject()?;
                true
            }
            Event::Serv(ServEvent::PasswordAuth(request)) => {
                request.reject()?;
                true
            }
            Event::Serv(ServEvent::PubkeyAuth(request)) => {
                let allowed = match (request.raw_username(), request.pubkey()) {
                    (Ok(user), Ok(PubKey::Ed25519(key))) => {
                        ssh_admin::authorized(admins, user.0, &key.key.0)
                    }
                    _ => false,
                };
                if allowed {
                    request.allow()?;
                } else {
                    request.reject()?;
                }
                true
            }
            Event::Serv(ServEvent::Authenticated) => {
                authenticated = true;
                true
            }
            Event::Serv(ServEvent::OpenSession(request)) => {
                if authenticated && channel.is_none() {
                    channel = Some(request.accept()?);
                } else {
                    request.reject(ChanFail::SSH_OPEN_ADMINISTRATIVELY_PROHIBITED)?;
                }
                true
            }
            Event::Serv(ServEvent::SessionExec(request)) => {
                if authenticated
                    && report.is_none()
                    && channel
                        .as_ref()
                        .is_some_and(|handle| handle.num() == request.channel())
                    && matches!(request.command().ok(), Some("statut" | "status"))
                {
                    report = Some(Report::capture()?);
                    request.succeed()?;
                } else {
                    request.fail()?;
                }
                true
            }
            Event::Serv(ServEvent::SessionShell(request)) => {
                request.fail()?;
                true
            }
            Event::Serv(ServEvent::SessionPty(request)) => {
                request.fail()?;
                true
            }
            Event::Serv(ServEvent::SessionSubsystem(request)) => {
                request.fail()?;
                true
            }
            Event::Serv(ServEvent::SessionEnv(request)) => {
                request.fail()?;
                true
            }
            Event::Serv(ServEvent::Defunct) | Event::Cli(_) => return Err(Failure),
            Event::Progressed | Event::Serv(ServEvent::PollAgain) => true,
            Event::None => false,
        };
        let flushed = flush(&mut runner, socket)?;

        if let Some(handle) = channel.as_ref() {
            if runner.is_channel_closed(handle) {
                return Err(Failure);
            }
            if runner.read_channel_ready().is_some() {
                runner.discard_read_channel(handle)?;
                continue;
            }
            if let Some(result) = &report {
                if sent == result.len {
                    runner.finish_session(channel.take().ok_or(Failure)?, result.code)?;
                    flush(&mut runner, socket)?;
                    return Ok(());
                }
                let count = runner.write_channel(
                    handle,
                    ChanData::Normal,
                    &result.bytes[sent..result.len],
                )?;
                if count != 0 {
                    sent += count;
                    continue;
                }
            }
        }

        // Drain application events before feeding another packet. In particular, acknowledging
        // Authenticated on the next progress() also retires the current input payload.
        if progressed || flushed {
            continue;
        }
        if !runner.is_input_ready() {
            return Err(Failure);
        }
        if start == end {
            let count = read(socket, &mut buffer);
            if count <= 0 {
                return Err(Failure);
            }
            end = count as usize;
            start = 0;
            received += end;
            if received > MAX_INPUT {
                return Err(Failure);
            }
        }
        let used = runner.input(&buffer[start..end])?;
        if used == 0 {
            return Err(Failure);
        }
        start += used;
    }
}

fn run() -> Result<(), Failure> {
    let mut config = ssh_admin::Config::read(initial_handle(1)).ok_or(Failure)?;
    let (key, admins) = config.signer_and_admins().ok_or(Failure)?;
    serve(initial_handle(0), &key, admins)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    exit(if run().is_ok() { 0 } else { 1 })
}
