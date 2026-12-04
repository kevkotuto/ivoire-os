//! Local terminal and process inspector for an authenticated desktop session.
use alloc::{format, string::String, vec::Vec};
use crate::{desktop_files as files, sched};

#[derive(PartialEq, Eq)]
pub struct Process {
    pub pid: usize,
    pub state: &'static str,
    pub label: String,
}

pub fn processes(english: bool) -> Vec<Process> {
    let names = if english { ["ready", "running", "blocked", "sleeping"] }
                else { ["prêt", "en cours", "bloqué", "en veille"] };
    sched::task_states().iter().enumerate().filter_map(|(pid, &state)| {
        let index = state.checked_sub(1)?;
        let state = *names.get(index as usize)?;
        Some(Process { pid, state, label: format!("PID {pid:<4}   {state}") })
    }).collect()
}

pub struct Terminal {
    pub job: Option<crate::desktop_command::Job>,
    dns: Option<crate::desktop_network::Query>,
    pub input: String,
    pub output: Vec<String>,
}

impl Terminal {
    pub fn new() -> Self {
        Self { job: None, dns: None, input: String::new(), output: Vec::new() }
    }

    pub fn running(&self) -> bool { self.job.is_some() || self.dns.is_some() }

    pub fn submit(&mut self, english: bool) {
        if self.running() { return; }
        let line = core::mem::take(&mut self.input);
        let (command, args) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        self.output.push(format!("› {line}"));
        match command {
            "" => {}
            "aide" | "help" => self.output.push("help pwd ls cat echo ps netinfo dns dns6 clear | zip unzip cp mv mkdir stat wc lire".into()),
            "dns" | "dns6" => match crate::desktop_network::resolve(args.trim(), if command=="dns6" { smoltcp::wire::DnsQueryType::Aaaa } else { smoltcp::wire::DnsQueryType::A }) {
                Ok(query) => self.dns = Some(query),
                Err(message) => self.output.push(message.into()),
            },
            "netinfo" => {
                let active = crate::net::active_index();
                for i in 0..crate::net::interface_count() {
                    let link = match crate::net::interface_link(i) {
                        Some(true) => if english { "link up" } else { "liaison active" },
                        Some(false) => if english { "link down" } else { "liaison coupée" },
                        None => if english { "link unknown" } else { "porteuse inconnue" },
                    };
                    let selected = if active == Some(i) { " *" } else { "" };
                    self.output.push(format!("eth{i}  Ethernet · {link}{selected}"));
                }
                if let Some((rx,tx)) = crate::net::observed_traffic() {
                    self.output.push(format!("RX {rx}  TX {tx}  {}", if english { "frames" } else { "trames" }));
                }
                self.output.push(if english { "Wi-Fi: no 802.11 driver" } else { "Wi-Fi : pilote 802.11 indisponible" }.into());
            }
            "pwd" => self.output.push("/home".into()),
            "echo" => self.output.push(args.into()),
            "clear" => self.output.clear(),
            "ps" | "taches" => self.output.extend(processes(english).into_iter().map(|process| process.label)),
            "ls" => match files::list(args.trim().as_bytes()) {
                Ok(entries) => for entry in entries {
                    self.output.push(String::from_utf8_lossy(&entry.name).into_owned());
                },
                Err(_) => self.output.push(if english { "Directory unavailable" } else { "Dossier indisponible" }.into()),
            },
            "cat" => match files::preview(args.trim().as_bytes()) {
                Ok(data) if !data.contains(&0) => self.output.extend(String::from_utf8_lossy(&data)
                    .lines().take(80).map(String::from)),
                _ => self.output.push(if english { "Text unavailable" } else { "Texte indisponible" }.into()),
            },
            tool if crate::desktop_command::COMMANDS.contains(&tool) => match crate::desktop_command::start(&line) {
                Ok(job) => self.job = Some(job),
                Err(()) => self.output.push(if english { "Command unavailable" } else { "Commande indisponible" }.into()),
            },
            _ => self.output.push(if english { "Unknown command. Type help." } else { "Commande inconnue. Tapez aide." }.into()),
        }
        let discard = self.output.len().saturating_sub(96);
        self.output.drain(..discard);
    }

    pub fn poll(&mut self, english: bool) -> bool {
        if let Some(result) = self.dns.as_mut().and_then(|query| query.poll()) {
            self.dns = None;
            self.output.push(match result {
                Ok(address) => format!("{address}"),
                Err(message) => message.into(),
            });
            return true;
        }
        let Some((out, exit)) = self.job.as_mut().and_then(|j| j.poll()) else { return false };
        self.job = None;
        crate::uart::text("DESKTOP_COMMAND_FINISHED\n");
        self.output.extend(out.lines().map(String::from));
        match exit {
            crate::process::Exit::Code(code) => self.output.push(format!("{} {code}", if english { "Exit" } else { "Sortie" })),
            crate::process::Exit::Killed { .. } => self.output.push("Interruption".into()),
        }
        let discard = self.output.len().saturating_sub(96);
        self.output.drain(..discard);
        true
    }
}

#[path = "../../user/src/appversion.rs"]
mod appversion;

#[derive(Default)]
pub struct Applications {
    revision: Option<u64>,
    entries: Vec<String>,
}

impl Applications {
    pub fn entries(&mut self) -> &[String] {
        use crate::tmpfs::Kind;
        crate::vfs::with_fs(|fs| {
            let revision = fs.namespace_revision();
            if self.revision == Some(revision) { return; }
            self.entries.clear();
            if let Ok(root) = fs.lookup(fs.root(), b"apps") {
                let mut i = 0;
                while let Ok(Some((name, kind))) = fs.readdir(root, i) {
                    i += 1;
                    if kind != Kind::Dir { continue; }
                    let Ok(app) = fs.lookup(root, name) else { continue };
                    let mut j = 0;
                    while let Ok(Some((version, kind))) = fs.readdir(app, j) {
                        j += 1;
                        if kind != Kind::Dir { continue; }
                        let selector = format!("{}@{}", String::from_utf8_lossy(name), String::from_utf8_lossy(version));
                        let mut path = [0; appversion::PATH_MAX];
                        if let Some(path) = appversion::resolve(selector.as_bytes(), &mut path)
                            && fs.walk(fs.root(), &path[1..]).and_then(|id| fs.stat(id)).is_ok_and(|s| s.kind == Kind::File) {
                            self.entries.push(selector);
                        }
                    }
                }
            }
            self.entries.sort_unstable();
            self.revision = Some(revision);
        });
        &self.entries
    }
}

pub enum Application<'a> {
    Installed(&'a str),
    PersonalFile(&'a [u8]),
}

pub fn launch(application: Application<'_>) -> Result<crate::sched_core::Tid, ()> {
    let id = match application {
        Application::Installed(selector) => {
            let mut path = [0; appversion::PATH_MAX];
            let path = appversion::resolve(selector.as_bytes(), &mut path).ok_or(())?;
            crate::vfs::with_fs(|fs| fs.walk(fs.root(), &path[1..])).map_err(|_| ())?
        }
        Application::PersonalFile(path) => files::personal_node(path).map_err(|_| ())?,
    };
    let image = crate::vfs::read_whole(id).map_err(|_| ())?;
    let tid = crate::loader::spawn_with(&image, &[(crate::caps::Object::Console, crate::caps::rights::WRITE)]).map_err(|_| ())?;
    crate::sched::detach(tid);
    Ok(tid)
}
