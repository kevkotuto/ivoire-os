//! Local terminal and process inspector for an authenticated desktop session.
use crate::{desktop_files as files, sched};
use alloc::{format, string::String, vec::Vec};

#[derive(PartialEq, Eq)]
pub struct Process {
    pub pid: usize,
    pub state: &'static str,
    pub label: String,
    pub service: String,
}

pub fn processes(english: bool) -> Vec<Process> {
    let names = if english {
        ["ready", "running", "blocked", "sleeping"]
    } else {
        ["prêt", "en cours", "bloqué", "en veille"]
    };
    let mut rows = Vec::new();
    #[cfg(feature = "desktop-session")]
    for (pid, info) in sched::service_snapshot().into_iter().enumerate() {
        let Some((role, wakes, index)) = info else {
            continue;
        };
        let state = names[index as usize - 1];
        let name = match role {
            crate::sched_core::Service::Input => {
                if english {
                    "Input + display"
                } else {
                    "Entrée + affichage"
                }
            }
            crate::sched_core::Service::Network => "netd",
        };
        let unit = if english { "wakes" } else { "réveils" };
        let service = format!("{name} · {wakes} {unit}");
        rows.push(Process {
            pid,
            state,
            label: format!("{pid}   {state}   {service}"),
            service,
        });
    }
    rows.extend(
        sched::task_states()
            .iter()
            .enumerate()
            .filter_map(|(pid, &state)| {
                let index = state.checked_sub(1)?;
                let state = *names.get(index as usize)?;
                Some(Process {
                    pid,
                    state,
                    service: String::new(),
                    label: format!("PID {pid:<4}   {state}"),
                })
            }),
    );
    rows
}

#[path = "../../user/src/shparse.rs"]
mod shparse;
use crate::desktop_command::Stage;
use alloc::boxed::Box;
use shparse::{Connector, RedirKind};

pub struct Terminal {
    pub user: String,
    vars: Box<shparse::Vars>,
    status: i64,
    pending: Option<(String, usize, Connector)>,
    previous_dir: Option<String>,
    pub job: Option<crate::desktop_command::Job>,
    dns: Option<crate::desktop_network::Query>,
    history: Vec<String>,
    position: Option<usize>,
    draft: String,
    pub(crate) cwd: String,
    pub input: String,
    pub output: Vec<String>,
    pub top: Option<Vec<String>>,
    web_title: Option<String>,
    pub document: Option<(String, String)>,
}

impl Terminal {
    pub fn new() -> Self {
        let mut vars = Box::new(shparse::Vars::new());
        let _ = vars.set(b"HOME", b"/home");
        let _ = vars.set(b"PWD", b"/home");
        Self {
            user: String::new(),
            vars,
            status: 0,
            pending: None,
            previous_dir: None,
            cwd: String::new(),
            history: Vec::new(),
            position: None,
            draft: String::new(),
            job: None,
            dns: None,
            input: String::new(),
            output: Vec::new(),
            top: None,
            web_title: None,
            document: None,
        }
    }

    pub fn prompt(&self) -> String {
        let dir = if self.cwd.is_empty() {
            "~"
        } else {
            self.cwd.rsplit('/').next().unwrap_or("~")
        };
        format!("{}@ivOS {} % ", self.user, dir)
    }

    pub fn help(&mut self, english: bool) {
        for line in [
            if english {
                "Tab   Complete or list choices"
            } else {
                "Tab   Compléter ou voir les choix"
            },
            if english {
                "Ctrl+R   Search history    Ctrl+L   Clear"
            } else {
                "Ctrl+R   Historique    Ctrl+L   Effacer"
            },
            if english {
                "Ctrl+C   Interrupt    Ctrl+D   Close empty prompt"
            } else {
                "Ctrl+C   Interrompre    Ctrl+D   Fermer à vide"
            },
            "cd  pwd  ls  cat  history  clear  sync  ps  top  netinfo",
            "echo  grep  wc  head  tail  sort  uniq  cut  tr  tee",
            "cp  mv  rm  mkdir  stat  zip  unzip  lire  dns  dns6",
            "sleep  true  false  status  help  aide  js  web",
            "echo hello | grep hello > test.txt && cat test.txt",
        ] {
            self.output.push(line.into());
        }
        self.output.drain(..self.output.len().saturating_sub(512));
    }

    pub fn running(&self) -> bool {
        self.job.is_some() || self.dns.is_some()
    }

    /// Resolve against the private desktop root. Never pass a parent component
    /// to VFS. Exact spelling wins if two names have the same folded form.
    fn path(&self, arg: &str, prefixes: bool) -> Option<String> {
        let mut path = self.cwd.clone();
        let mut parts = arg.split('/');
        if arg.starts_with('/') || arg == "~" || arg.starts_with("~/") {
            path.clear();
            parts.next();
            if let Some(rest) = arg.strip_prefix("/home/") {
                parts = rest.split('/');
            }
            if arg == "/home" {
                return Some(path);
            }
        }
        for part in parts {
            match part {
                "" | "." => continue,
                ".." => {
                    path.truncate(path.rfind('/').unwrap_or(0));
                    continue;
                }
                _ => {}
            }
            let names = files::list(path.as_bytes()).ok()?;
            let mut chosen = part;
            if !names.iter().any(|e| e.name == part.as_bytes()) {
                let target = files::folded(part);
                let mut matches = names
                    .iter()
                    .filter_map(|e| core::str::from_utf8(&e.name).ok())
                    .filter(|name| {
                        let key = files::folded(name);
                        if prefixes {
                            key.starts_with(&target)
                        } else {
                            key == target
                        }
                    });
                chosen = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
            }
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(chosen);
            if path.len() > crate::tmpfs::PATH_MAX {
                return None;
            }
        }
        Some(path)
    }

    pub fn complete(&mut self) {
        if self.top.is_some() || self.running() {
            return;
        }
        let line = self
            .input
            .rsplit(['|', ';', '&'])
            .next()
            .unwrap_or("")
            .trim_start();
        let head = &self.input[..self.input.len() - line.len()];
        let tools = crate::desktop_command::COMMANDS;
        let mut choices = Vec::<String>::new();
        let mut replacement = String::new();
        if let Some((command, args)) = line.split_once(' ') {
            let builtin = matches!(command, "cd" | "ls" | "cat");
            if !builtin && !tools.contains(&command) {
                return;
            }
            let arg = if builtin {
                args.trim_start()
            } else {
                args.rsplit(' ').next().unwrap_or("")
            };
            let leaf = arg.rsplit('/').next().unwrap_or("");
            let dir = &arg[..arg.len() - leaf.len()];
            let Some(parent) = self.path(dir, true) else {
                return;
            };
            let Ok(entries) = files::list(parent.as_bytes()) else {
                return;
            };
            let key = files::folded(leaf);
            for entry in entries {
                if command == "cd" && entry.kind != crate::tmpfs::Kind::Dir {
                    continue;
                }
                let Ok(name) = String::from_utf8(entry.name) else {
                    continue;
                };
                if !files::folded(&name).starts_with(&key) || name.chars().any(char::is_control) {
                    continue;
                }
                choices.push(name);
            }
            if choices.len() == 1 {
                replacement.push_str(&self.input[..self.input.len() - arg.len()]);
                // Rebuild the parent from the actual spelling in the VFS. A
                // completion such as "do/ete" can expand both components.
                let relative = !dir.starts_with('/')
                    && !dir.starts_with("~/")
                    && (self.cwd.is_empty()
                        || parent
                            .strip_prefix(&self.cwd)
                            .is_some_and(|s| s.is_empty() || s.starts_with('/')));
                let parent = if relative {
                    parent[self.cwd.len()..].trim_start_matches('/')
                } else {
                    replacement.push_str("/home/");
                    &parent
                };
                // The packaged commands parse shell syntax. Escape the entire
                // inserted path, including names from intermediate directories.
                let name = &mut choices[0];
                for ch in parent
                    .chars()
                    .chain((!parent.is_empty()).then_some('/'))
                    .chain(name.chars())
                {
                    if !ch.is_alphanumeric() && !"-._/".contains(ch) {
                        replacement.push('\\');
                    }
                    replacement.push(ch);
                }
                name.clear();
            }
        } else {
            let key = files::folded(line);
            replacement.push_str(head);
            for command in
                "cd pwd help aide ps top taches clear netinfo dns dns6 history sync ls cat echo"
                    .split(' ')
                    .chain(tools.iter().copied())
            {
                if command.starts_with(&key) && !choices.iter().any(|old| old == command) {
                    choices.push(command.into());
                }
            }
        }
        if choices.len() == 1 {
            replacement.push_str(&choices[0]);
            if replacement.len() <= 192 {
                self.input = replacement;
                self.position = None;
            }
        } else if !choices.is_empty() {
            if line.is_empty() {
                choices.sort();
                for group in choices.chunks(6) {
                    self.output.push(group.join("   "));
                }
            } else {
                self.output.extend(choices);
            }
            self.output.drain(..self.output.len().saturating_sub(512));
        }
    }

    pub fn reverse_history(&mut self) {
        let end = match self.position {
            Some(i) if self.history.get(i) == Some(&self.input) => i,
            _ => {
                self.draft.clone_from(&self.input);
                self.history.len()
            }
        };
        if let Some(i) = self.history[..end]
            .iter()
            .rposition(|s| s.contains(&self.draft))
        {
            self.position = Some(i);
            self.input.clone_from(&self.history[i]);
        }
    }

    pub fn recall(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let pos = match (self.position, older) {
            (None, false) => return,
            (None, true) => {
                self.draft.clone_from(&self.input);
                self.history.len() - 1
            }
            (Some(i), true) => i.saturating_sub(1),
            (Some(i), false) => i + 1,
        };
        self.position = (pos < self.history.len()).then_some(pos);
        self.input
            .clone_from(self.history.get(pos).unwrap_or(&self.draft));
    }

    pub fn submit(&mut self, english: bool) {
        if self.top.is_some() || self.running() {
            return;
        }
        let line = core::mem::take(&mut self.input);
        self.position = None;
        self.draft.clear();
        if !line.trim().is_empty() && self.history.last() != Some(&line) {
            if self.history.len() == 128 {
                self.history.remove(0);
            }
            self.history.push(line.clone());
        }
        self.output.push(format!("{}{line}", self.prompt()));
        if line.trim() == "top" {
            self.trim_output();
            self.top = Some(Vec::new());
            self.status = 0;
            return;
        }
        if shparse::validate(line.as_bytes()).is_err() {
            self.status = 2;
            self.output.push(
                if english {
                    "Syntax error"
                } else {
                    "Erreur de syntaxe"
                }
                .into(),
            );
        } else {
            self.pending = Some((line, 0, Connector::Seq));
        }
        self.advance(english);
    }

    fn trim_output(&mut self) {
        let discard = self.output.len().saturating_sub(512);
        self.output.drain(..discard);
    }

    pub fn interrupt(&mut self) {
        self.top = None;
        self.web_title = None;
        self.pending = None;
        self.job = None;
        self.dns = None;
        self.input.clear();
        self.position = None;
        self.draft.clear();
        self.status = 130;
        self.output.push("^C".into());
        self.trim_output();
        crate::uart::text("DESKTOP_SHELL_ERROR\n");
    }

    fn advance(&mut self, english: bool) {
        while let Some((line, at, gate)) = self.pending.take() {
            if gate == Connector::End {
                break;
            }
            let Ok(Some((pipeline, next))) = shparse::next_pipeline(line.as_bytes(), at) else {
                break;
            };
            if !(gate == Connector::And && self.status != 0
                || gate == Connector::Or && self.status == 0)
            {
                if let Err(code) = self.execute(line.as_bytes(), &pipeline, english) {
                    self.status = code;
                    self.output.push(
                        match (code, english) {
                            (127, true) => "Command not found",
                            (127, false) => "Commande introuvable",
                            (2, true) => "Invalid arguments or redirection",
                            (2, false) => "Arguments ou redirection invalides",
                            (_, true) => "Command unavailable",
                            (_, false) => "Commande indisponible",
                        }
                        .into(),
                    );
                }
            }
            self.pending = Some((line, next, pipeline.next));
            self.trim_output();
            if self.top.is_some() || self.running() {
                return;
            }
        }
        self.trim_output();
        crate::uart::text(if self.status == 0 {
            "DESKTOP_SHELL_OK\n"
        } else {
            "DESKTOP_SHELL_ERROR\n"
        });
    }

    fn expand(&self, word: &[u8]) -> Result<String, i64> {
        let mut buf = [0; 1024];
        let size = shparse::expand(word, &self.vars, self.status, &mut buf).map_err(|_| 2i64)?;
        let value = core::str::from_utf8(&buf[..size]).map_err(|_| 2i64)?;
        if value.contains('\0') {
            return Err(2);
        }
        Ok(value.into())
    }

    fn redirect(&self, name: &str) -> Result<String, i64> {
        let (parent, leaf) = name
            .rsplit_once('/')
            .map_or(("", name), |(p, f)| (&name[..p.len() + 1], f));
        if matches!(leaf, "" | "." | "..") {
            return Err(2);
        }
        let mut path = self.path(parent, false).ok_or(2i64)?;
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(leaf);
        Ok(path)
    }

    fn execute(
        &mut self,
        line: &[u8],
        pipeline: &shparse::Pipeline,
        english: bool,
    ) -> Result<(), i64> {
        if let [stage] = pipeline.stages()
            && stage.redirc == 0
            && let [word] = stage.args()
            && let Some((name, raw)) = shparse::split_assignment(word.raw(line))
        {
            let value = self.expand(raw)?;
            self.vars.set(name, value.as_bytes()).map_err(|_| 2i64)?;
            self.status = 0;
            return Ok(());
        }
        let mut stages = Vec::new();
        for part in pipeline.stages() {
            let mut stage = Stage {
                words: Vec::new(),
                input: None,
                output: None,
            };
            for w in part.args() {
                stage.words.push(self.expand(w.raw(line))?);
            }
            if stage.words.is_empty() {
                return Err(2);
            }
            for r in part.redirs() {
                let path = self.redirect(&self.expand(r.target.raw(line))?)?;
                match r.kind {
                    RedirKind::In if stage.input.is_none() => stage.input = Some(path),
                    RedirKind::Out | RedirKind::Append if stage.output.is_none() => {
                        stage.output = Some((path, r.kind == RedirKind::Append))
                    }
                    _ => return Err(2),
                }
            }
            if matches!(stage.words[0].as_str(), "js" | "web") && stage.words.len() > 1 {
                if stage.words.len() != 2 || stage.input.is_some() {
                    return Err(2);
                }
                let path = self.path(&stage.words[1], false).ok_or(2i64)?;
                if stage.output.as_ref().is_some_and(|(name, _)| *name == path) {
                    return Err(2);
                }
                stage.input = Some(path);
                stage.words.pop();
            }
            stages.push(stage);
        }
        let command = stages[0].words[0].as_str();
        let local = stages.len() == 1 && stages[0].input.is_none() && stages[0].output.is_none();
        if !local
            || crate::desktop_command::COMMANDS.contains(&command)
                && !matches!(command, "echo" | "ls" | "cat")
        {
            if stages
                .iter()
                .any(|s| !crate::desktop_command::COMMANDS.contains(&s.words[0].as_str()))
            {
                return Err(127);
            }
            self.job = Some(
                crate::desktop_command::start(&stages, self.cwd.as_bytes()).map_err(|_| 1i64)?,
            );
            if command == "web" && stages.len() == 1 && stages[0].output.is_none() {
                self.web_title = Some(
                    stages[0]
                        .input
                        .as_deref()
                        .unwrap_or("Web")
                        .rsplit('/')
                        .next()
                        .unwrap_or("Web")
                        .into(),
                );
            }
            return Ok(());
        }
        let args = stages[0].words[1..].join(" ");
        self.status = 0;
        match command {
            "help" | "aide" => self.help(english),
            "sync" => {
                crate::vfs::sync().map_err(|_| 1i64)?;
            }
            "history" => {
                for (i, item) in self.history.iter().enumerate() {
                    self.output.push(format!("{}  {}", i + 1, item));
                }
            }
            "dns" | "dns6" => match crate::desktop_network::resolve(
                args.trim(),
                if command == "dns6" {
                    smoltcp::wire::DnsQueryType::Aaaa
                } else {
                    smoltcp::wire::DnsQueryType::A
                },
            ) {
                Ok(query) => self.dns = Some(query),
                Err(message) => {
                    self.status = 1;
                    self.output.push(message.into());
                }
            },
            "netinfo" => {
                let active = crate::net::active_index();
                for i in 0..crate::net::interface_count() {
                    let link = match crate::net::interface_link(i) {
                        Some(true) => {
                            if english {
                                "link up"
                            } else {
                                "liaison active"
                            }
                        }
                        Some(false) => {
                            if english {
                                "link down"
                            } else {
                                "liaison coupée"
                            }
                        }
                        None => {
                            if english {
                                "link unknown"
                            } else {
                                "porteuse inconnue"
                            }
                        }
                    };
                    let selected = if active == Some(i) { " *" } else { "" };
                    self.output
                        .push(format!("eth{i}  Ethernet · {link}{selected}"));
                }
                if let Some((rx, tx)) = crate::net::observed_traffic() {
                    self.output.push(format!(
                        "RX {rx}  TX {tx}  {}",
                        if english { "frames" } else { "trames" }
                    ));
                }
                self.output.push(
                    if english {
                        "Wi-Fi: no 802.11 driver"
                    } else {
                        "Wi-Fi : pilote 802.11 indisponible"
                    }
                    .into(),
                );
            }
            "pwd" => self.output.push(self.full_path()),
            "cd" => {
                let dest = match args.as_str() {
                    "-" => self.previous_dir.clone(),
                    "" => Some(String::new()),
                    other => self.path(other, false),
                };
                if let Some(path) = dest.filter(|p| {
                    files::stat(p.as_bytes()).is_ok_and(|s| s.kind == crate::tmpfs::Kind::Dir)
                }) {
                    self.previous_dir = Some(core::mem::replace(&mut self.cwd, path));
                    let pwd = self.full_path();
                    let _ = self.vars.set(
                        b"PWD",
                        if pwd.len() <= shparse::VALUE_MAX {
                            pwd.as_bytes()
                        } else {
                            b""
                        },
                    );
                    if args == "-" {
                        self.output.push(pwd);
                    }
                } else {
                    self.status = 1;
                    self.output.push(
                        if english {
                            "Directory unavailable"
                        } else {
                            "Dossier indisponible"
                        }
                        .into(),
                    );
                }
            }
            "echo" => self.output.push(args),
            "clear" | "/clear" => self.output.clear(),
            "ps" | "taches" => self
                .output
                .extend(processes(english).into_iter().map(|p| p.label)),
            "ls" => match self
                .path(&args, false)
                .and_then(|p| files::list(p.as_bytes()).ok())
            {
                Some(entries) => {
                    for entry in entries {
                        self.output
                            .push(String::from_utf8_lossy(&entry.name).into_owned());
                    }
                }
                None => {
                    self.status = 1;
                    self.output.push(
                        if english {
                            "Directory unavailable"
                        } else {
                            "Dossier indisponible"
                        }
                        .into(),
                    );
                }
            },
            "cat" => match self
                .path(&args, false)
                .and_then(|p| files::preview(p.as_bytes()).ok())
            {
                Some(data) if !data.contains(&0) => self.output.extend(
                    String::from_utf8_lossy(&data)
                        .lines()
                        .take(512)
                        .map(String::from),
                ),
                _ => {
                    self.status = 1;
                    self.output.push(
                        if english {
                            "Text unavailable"
                        } else {
                            "Texte indisponible"
                        }
                        .into(),
                    );
                }
            },
            _ => return Err(127),
        }
        Ok(())
    }

    fn full_path(&self) -> String {
        if self.cwd.is_empty() {
            "/home".into()
        } else {
            format!("/home/{}", self.cwd)
        }
    }

    pub fn poll(&mut self, english: bool) -> bool {
        if let Some(result) = self.dns.as_mut().and_then(|q| q.poll()) {
            self.dns = None;
            self.status = i64::from(result.is_err());
            self.output.push(match result {
                Ok(address) => format!("{address}"),
                Err(message) => message.into(),
            });
        } else if let Some((out, exit)) = self.job.as_mut().and_then(|j| j.poll()) {
            self.job = None;
            crate::uart::text("DESKTOP_COMMAND_FINISHED\n");
            self.status = match exit {
                crate::process::Exit::Code(code) => i64::from(code),
                crate::process::Exit::Killed { .. } => 130,
            };
            if let Some(title) = self.web_title.take()
                && self.status == 0
            {
                self.document = Some((title, out));
            } else {
                self.output.extend(out.lines().map(String::from));
                if self.status == 124 {
                    self.output.push(
                        if english {
                            "Execution limit reached"
                        } else {
                            "Limite d’exécution atteinte"
                        }
                        .into(),
                    );
                }
            }
        } else {
            return false;
        }
        self.advance(english);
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
            if self.revision == Some(revision) {
                return;
            }
            self.entries.clear();
            if let Ok(root) = fs.lookup(fs.root(), b"apps") {
                let mut i = 0;
                while let Ok(Some((name, kind))) = fs.readdir(root, i) {
                    i += 1;
                    if kind != Kind::Dir {
                        continue;
                    }
                    let Ok(app) = fs.lookup(root, name) else {
                        continue;
                    };
                    let mut j = 0;
                    while let Ok(Some((version, kind))) = fs.readdir(app, j) {
                        j += 1;
                        if kind != Kind::Dir {
                            continue;
                        }
                        let selector = format!(
                            "{}@{}",
                            String::from_utf8_lossy(name),
                            String::from_utf8_lossy(version)
                        );
                        let mut path = [0; appversion::PATH_MAX];
                        if let Some(path) = appversion::resolve(selector.as_bytes(), &mut path)
                            && fs
                                .walk(fs.root(), &path[1..])
                                .and_then(|id| fs.stat(id))
                                .is_ok_and(|s| s.kind == Kind::File)
                        {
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
    let tid = crate::loader::spawn_with(
        &image,
        &[(crate::caps::Object::Console, crate::caps::rights::WRITE)],
    )
    .map_err(|_| ())?;
    crate::sched::detach(tid);
    Ok(tid)
}
