//! Run packaged file commands as EL0 processes, confined to the personal directory.
use alloc::{string::String, vec::Vec};
use crate::caps::{Object, rights};
use crate::pipes::{PipeId, Read, Write};
use crate::process;
#[path = "../../user/src/shparse.rs"]
#[allow(dead_code)]
mod shparse;

struct Pipe {
    id: PipeId,
    held: u32,
}

impl Pipe {
    fn new() -> Result<Self, ()> {
        let id = process::with_pipes(|p| p.create()).ok_or(())?;
        Ok(Self { id, held: rights::READ | rights::WRITE })
    }
    fn object(&self) -> Object {
        Object::Pipe { slot: self.id.slot, serial: self.id.serial }
    }
    fn end_input(&mut self) {
        process::release(self.object(), rights::WRITE);
        self.held &= !rights::WRITE;
    }
}

impl Drop for Pipe {
    fn drop(&mut self) { process::release(self.object(), self.held); }
}

pub const COMMANDS: &[&str] = &["zip", "unzip", "cp", "mv", "mkdir", "stat", "wc", "lire"];

pub struct Job {
    tid: Option<crate::sched_core::Tid>,
    output: Pipe,
    bytes: Vec<u8>,
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(tid) = self.tid.take() { crate::sched::detach(tid); }
    }
}

pub fn start(line: &str) -> Result<Job, ()> {
    let raw = line.trim().as_bytes();
    let (pipeline, _) = shparse::next_pipeline(raw, 0).map_err(|_| ())?.ok_or(())?;
    let [stage] = pipeline.stages() else { return Err(()) };
    if stage.redirc != 0 || pipeline.next != shparse::Connector::End { return Err(()); }
    let mut args = Vec::new();
    for word in stage.args() {
        let mut bytes = [0; 256];
        let size = shparse::expand(word.raw(raw), &shparse::Vars::new(), 0, &mut bytes).map_err(|_| ())?;
        args.extend_from_slice(&bytes[..size]);
        args.push(0);
    }
    let name = line.split_ascii_whitespace().next().ok_or(())?;
    if !COMMANDS.contains(&name) { return Err(()); }
    let (_, image) = crate::programs::all().find(|(program, _)| *program == name).ok_or(())?;
    let home = crate::vfs::with_fs(|fs| fs.lookup(fs.root(), b"home")).map_err(|_| ())?;
    let directory = Object::Node { slot: home.slot, serial: home.serial };
    let access = rights::READ | rights::DUP | if matches!(name, "zip" | "unzip" | "cp" | "mv" | "mkdir") { rights::WRITE } else { 0 };
    let mut input = Pipe::new()?;
    input.end_input();
    let mut argv = Pipe::new()?;
    if !matches!(process::with_pipes(|p| p.write(argv.id, &args)), Some((Write::Wrote(n), _)) if n == args.len()) { return Err(()); }
    argv.end_input();
    let mut output = Pipe::new()?;
    let dest = (output.object(), rights::WRITE);
    let tid = crate::loader::spawn_with(image, &[(input.object(), rights::READ), dest, dest,
        (argv.object(), rights::READ), (directory, access), (directory, access)]).map_err(|_| ())?;
    output.end_input();
    Ok(Job { tid: Some(tid), output, bytes: Vec::new() })
}

impl Job {
    pub fn poll(&mut self) -> Option<(String, process::Exit)> {
        let id = self.output.id;
        // Limit each pass so the input worker can continue to present pointer events.
        for _ in 0..16 {
            let mut block = [0; 256];
            match process::with_pipes(|p| p.read(id, &mut block)) {
                Some((Read::Got(n), wake)) => {
                    process::wake_pipe(id.slot, wake);
                    let keep = n.min(4096usize.saturating_sub(self.bytes.len()));
                    self.bytes.extend_from_slice(&block[..keep]);
                }
                Some((Read::Empty, _)) => return None,
                _ => {
                    let exit = process::wait(self.tid.take()?)?;
                    return Some((String::from_utf8_lossy(&self.bytes).into_owned(), exit));
                }
            }
        }
        None
    }
}
