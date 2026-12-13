//! Run packaged file commands as EL0 processes, confined to the personal directory.
use crate::caps::{Object, rights};
use crate::pipes::{PipeId, Read, Write};
use crate::process;
use alloc::{string::String, vec::Vec};
struct Pipe {
    id: PipeId,
    held: u32,
}

impl Pipe {
    fn new() -> Result<Self, ()> {
        let id = process::with_pipes(|p| p.create()).ok_or(())?;
        Ok(Self {
            id,
            held: rights::READ | rights::WRITE,
        })
    }
    fn object(&self) -> Object {
        Object::Pipe {
            slot: self.id.slot,
            serial: self.id.serial,
        }
    }
    fn end_input(&mut self) {
        process::release(self.object(), rights::WRITE);
        self.held &= !rights::WRITE;
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        process::release(self.object(), self.held);
    }
}

pub const COMMANDS: &[&str] = &[
    "zip", "unzip", "cp", "mv", "mkdir", "stat", "wc", "lire", "grep", "head", "tail", "sort",
    "uniq", "cut", "tr", "tee", "rm", "sleep", "true", "false", "status", "echo", "ls", "cat",
    "js", "web",
];

pub struct Stage {
    pub words: Vec<String>,
    pub input: Option<String>,
    pub output: Option<(String, bool)>,
}

struct File(Object, u32);
impl File {
    fn open(path: &str, write: bool, append: bool) -> Result<Self, ()> {
        Ok(Self(
            crate::vfs::shell_file(path.as_bytes(), write, append)?,
            if write { rights::WRITE } else { rights::READ },
        ))
    }
}
impl Drop for File {
    fn drop(&mut self) {
        process::release(self.0, self.1);
    }
}

pub struct Job {
    children: Vec<crate::sched_core::Tid>,
    output: Pipe,
    bytes: Vec<u8>,
    persist: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        for tid in self.children.drain(..) {
            process::interrupt_child(tid);
            crate::sched::detach(tid);
        }
    }
}

fn writer(name: &str) -> bool {
    matches!(name, "zip" | "unzip" | "cp" | "mv" | "mkdir" | "rm" | "tee")
}

pub fn start(stages: &[Stage], cwd: &[u8]) -> Result<Job, ()> {
    // Validate all commands and argument budgets before opening a target.
    for s in stages {
        let name = s.words.first().ok_or(())?;
        if (matches!(name.as_str(), "js" | "web") && s.words.len() != 1)
            || !COMMANDS.contains(&name.as_str())
            || s.words.iter().map(|w| w.len() + 1).sum::<usize>() > 1024
        {
            return Err(());
        }
    }
    let node = |path: &[u8]| {
        let n = crate::desktop_files::personal_node(path).map_err(|_| ())?;
        Ok::<_, ()>(Object::Node {
            slot: n.slot,
            serial: n.serial,
        })
    };
    let root = node(b"")?;
    let dir = node(cwd)?;
    let mut job = Job {
        children: Vec::new(),
        output: Pipe::new()?,
        bytes: Vec::new(),
        persist: false,
    };
    let mut prev = Pipe::new()?;
    prev.end_input();
    let mut files = Vec::new();
    for s in stages {
        let input = s
            .input
            .as_ref()
            .map(|p| File::open(p, false, false))
            .transpose()?;
        let output = s
            .output
            .as_ref()
            .map(|(p, a)| File::open(p, true, *a))
            .transpose()?;
        files.push((input, output));
    }
    for (k, (stage, (input, output))) in stages.iter().zip(files).enumerate() {
        let name = stage.words[0].as_str();
        let image: &[u8] = if matches!(name, "js" | "web") {
            include_bytes!(env!("IVOIRE_JS_ELF"))
        } else {
            crate::programs::all()
                .find(|(program, _)| *program == name)
                .ok_or(())?
                .1
        };
        let mut args = Vec::new();
        // EL0 sees the personal directory as its root. Translate only file operands.
        for (i, w) in stage.words.iter().enumerate() {
            let path = match stage.words[0].as_str() {
                "cp" | "mv" | "rm" | "mkdir" | "stat" | "lire" | "tee" | "zip" | "unzip"
                | "cat" | "ls" | "wc" | "sort" | "uniq" => i > 0,
                "head" | "tail" | "grep" | "cut" => i > 1,
                _ => false,
            };
            let value = if path && w.starts_with("/home/") {
                &w[5..]
            } else if path && w.starts_with("~/") {
                &w[1..]
            } else {
                w.as_str()
            };
            args.extend_from_slice(value.as_bytes());
            args.push(0);
        }
        let mut argv = Pipe::new()?;
        if !matches!(process::with_pipes(|p|p.write(argv.id,&args)),Some((Write::Wrote(n),_)) if n==args.len())
        {
            return Err(());
        }
        argv.end_input();
        let mut next = if k + 1 < stages.len() {
            Some(Pipe::new()?)
        } else {
            None
        };
        let src = input.as_ref().map_or(prev.object(), |f| f.0);
        let dst = output
            .as_ref()
            .map_or_else(|| next.as_ref().unwrap_or(&job.output).object(), |f| f.0);
        let access = rights::READ | rights::DUP | if writer(name) { rights::WRITE } else { 0 };
        job.persist |= writer(name) || output.is_some();
        let caps = [
            (src, rights::READ),
            (dst, rights::WRITE),
            (job.output.object(), rights::WRITE),
            (argv.object(), rights::READ),
            (dir, access),
            (root, access),
        ];
        // JS has no directory handles, argv or console. Only explicitly
        // supplied standard streams cross this boundary.
        let tid = crate::loader::spawn_with(
            image,
            match name {
                "web" => &caps[..4],
                "js" => &caps[..3],
                _ => &caps,
            },
        )
        .map_err(|_| ())?;
        job.children.push(tid);
        if let Some(mut pipe) = next.take() {
            pipe.end_input();
            prev = pipe;
        }
    }
    job.output.end_input();
    Ok(job)
}

/// Single-use document renderer. The reader receives no path or directory
/// capability. Its entire input fits in one pipe before it starts.
pub fn render_html(data: &[u8]) -> Result<Job, ()> {
    if data.len() > crate::pipes::CAPACITY {
        return Err(());
    }
    let mut input = Pipe::new()?;
    if !data.is_empty()
        && !matches!(process::with_pipes(|p| p.write(input.id,data)),Some((Write::Wrote(n),_)) if n==data.len())
    {
        return Err(());
    }
    input.end_input();
    let mut output = Pipe::new()?;
    let tid = crate::loader::spawn_with(
        include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/ivweb.elf")),
        &[
            (input.object(), rights::READ),
            (output.object(), rights::WRITE),
        ],
    )
    .map_err(|_| ())?;
    output.end_input();
    Ok(Job {
        children: alloc::vec![tid],
        output,
        bytes: Vec::new(),
        persist: false,
    })
}

impl Job {
    pub fn poll_html(&mut self) -> Option<Option<Vec<String>>> {
        let exit = self.drain()?;
        Some(if matches!(exit, process::Exit::Code(0)) {
            crate::desktop_view::html::validate(&self.bytes)
        } else {
            None
        })
    }

    pub fn poll(&mut self) -> Option<(String, process::Exit)> {
        let exit = self.drain()?;
        Some((String::from_utf8_lossy(&self.bytes).into_owned(), exit))
    }
    fn drain(&mut self) -> Option<process::Exit> {
        let id = self.output.id;
        for _ in 0..16 {
            let mut block = [0; 512];
            match process::with_pipes(|p| p.read(id, &mut block)) {
                Some((Read::Got(n), wake)) => {
                    process::wake_pipe(id.slot, wake);
                    self.bytes.extend_from_slice(&block[..n]);
                    if self.bytes.len() > 65536 {
                        self.bytes.drain(..16384);
                    }
                }
                Some((Read::Empty, _)) => return None,
                _ => {
                    // EOF can precede thread exit. Never sleep the desktop in join.
                    if !self.children.iter().all(|&tid| crate::sched::exited(tid)) {
                        return None;
                    }
                    let mut exit = process::Exit::Code(1);
                    for tid in self.children.drain(..) {
                        exit = process::wait(tid).unwrap_or(process::Exit::Code(1));
                    }
                    if self.persist && crate::vfs::sync().is_err() {
                        self.bytes.extend_from_slice(b"\n[ivOS] sync failed\n");
                        exit = process::Exit::Code(1);
                    }
                    return Some(exit);
                }
            }
        }
        None
    }
}
