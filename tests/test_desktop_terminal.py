"""Run the desktop terminal against the real ivOS in-memory filesystem."""
from pathlib import Path
import subprocess
import tempfile
import unittest

from tools.arm64 import ROOT


class DesktopTerminal(unittest.TestCase):
    def test_tab_cd_and_relative_commands(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            source = folder / "terminal.rs"
            source.write_text(r'''
#![allow(dead_code)]
extern crate alloc;
extern crate self as smoltcp;
extern crate self as sha2;
pub struct Sha256;
pub trait Digest {
    fn new() -> Self where Self: Sized { unreachable!() }
    fn update(&mut self, _: &[u8]) { unreachable!() }
    fn finalize(self) -> [u8;32] where Self: Sized { unreachable!() }
}
impl Digest for Sha256 {}
#[path="KERNEL/tmpfs.rs"] mod tmpfs;
#[path="KERNEL/desktop_files.rs"] mod desktop_files;
#[path="KERNEL/desktop_tools.rs"] mod desktop_tools;
mod vfs {
    use crate::tmpfs::*;
    thread_local! { static FS: std::cell::RefCell<Fs> = std::cell::RefCell::new(Fs::new()); }
    pub fn with_fs<R>(f: impl FnOnce(&mut Fs) -> R) -> R { FS.with_borrow_mut(f) }
    pub fn fs_errno(_: FsError) -> u64 { 1 }
    pub fn sync() -> Result<u64,u64> { Ok(1) }
    pub fn sync_fs(_: &Fs, _: Option<()>) -> Result<u64,u64> { unreachable!() }
    pub fn read_whole(_: NodeId) -> Result<Vec<u8>,u64> { unreachable!() }
}
mod sched_core { pub type Tid = u32; }
mod sched {
    pub fn task_states() -> [u8;0] { [] }
    pub fn detach(_:u32) {}
}
mod caps {
    pub enum Object { Console }
    pub mod rights { pub const WRITE:u32 = 1; }
}
mod loader { pub fn spawn_with(_: &[u8], _: &[(crate::caps::Object,u32)]) -> Result<u32,()> { unreachable!() } }
mod wire { pub enum DnsQueryType { A, Aaaa } }
mod desktop_network {
    pub struct Query;
    pub fn resolve(_: &str, _: crate::wire::DnsQueryType) -> Result<Query,&'static str> { unreachable!() }
    impl Query { pub fn poll(&mut self) -> Option<Result<String,&'static str>> { None } }
}
mod net {
    pub fn active_index() -> Option<usize> { None }
    pub fn interface_count() -> usize { 0 }
    pub fn interface_link(_:usize) -> Option<bool> { None }
    pub fn observed_traffic() -> Option<(u64,u64)> { None }
}
mod uart { pub fn text(_: &str) {} }
mod process { pub enum Exit { Code(u8), Killed {} } }
mod desktop_command {
    pub const COMMANDS: &[&str] = &[
        "zip","unzip","cp","mv","mkdir","stat","wc","lire","grep","head","tail","sort",
        "uniq","cut","tr","tee","rm","sleep","true","false","status","echo","ls","cat",
    ];

    pub struct Stage {
        pub words: Vec<String>,
        pub input: Option<String>,
        pub output: Option<(String,bool)>,
    }

    pub struct Job;
    impl Job { pub fn poll(&mut self) -> Option<(String,crate::process::Exit)> { None } }
    thread_local! { pub static CHECKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    pub fn start(stages: &[Stage], cwd: &[u8]) -> Result<Job,()> {
        assert_eq!(stages.len(), 1);
        assert_eq!(stages[0].words, ["stat", "."]);
        assert!(stages[0].input.is_none() && stages[0].output.is_none());
        CHECKED.set(true);
        assert_eq!(cwd, b"Documents");
        Err(())
    }
}
fn main() {
    use tmpfs::Kind::*;
    let mut t = desktop_tools::Terminal::new();
    t.user = "test".into();
    vfs::with_fs(|fs| {
        let home = desktop_files::ensure_home(fs).unwrap();
        let docs = fs.lookup(home, b"Documents").unwrap();
        let sub = fs.create(docs,"Été 2026".as_bytes(),Dir).unwrap();
        let note = fs.create(sub,b"note.txt",File).unwrap();
        fs.write(note,0,b"bonjour").unwrap();
        fs.create(docs,b"alpha;echo hacked",Dir).unwrap();
        fs.create(docs,b"notes",Dir).unwrap();
        fs.create(docs,b"nouveau",Dir).unwrap();
        fs.create(docs,b"notice.txt",File).unwrap();
    });
    macro_rules! tab { ($arg:expr, $want:expr) => {{
        t.input = $arg.into(); t.complete(); assert_eq!(t.input,$want);
    }}; }
    macro_rules! run { ($line:expr, $last:expr) => {{
        t.input = $line.into(); t.submit(true); assert_eq!(t.output.last().unwrap(),$last);
    }}; }
    tab!("mk","mkdir");
    tab!("ca","cat");
    tab!("echo hello | gr","echo hello | grep");
    tab!("pwd && cd do","pwd && cd Documents");
    tab!("cd tele","cd Téléchargements");
    tab!("cd do/ETE",r"cd Documents/Été\ 2026");
    tab!("stat do/ete/no",r"stat Documents/Été\ 2026/note.txt");
    tab!("cd do","cd Documents");
    t.submit(true);
    run!("pwd","/home/Documents");
    run!("echo $PWD","/home/Documents");
    run!("ls","notice.txt");
    t.input = "stat .".into();
    t.submit(true);
    assert!(desktop_command::CHECKED.get());
    tab!("cd alpha",r"cd alpha\;echo\ hacked");
    tab!("cd no","cd no");
    assert!(t.output.ends_with(&["notes".into(),"nouveau".into()]));
    tab!("cd notice","cd notice");
    run!("cd notice.txt","Directory unavailable");
    run!("pwd","/home/Documents");
    tab!("cd e\u{301}te",r"cd Été\ 2026");
    t.submit(true);
    run!("ls","note.txt");
    tab!("cat no","cat note.txt");
    t.submit(true);
    assert_eq!(t.output.last().unwrap(),"bonjour");
    run!("cd ..","test@ivOS Été 2026 % cd ..");
    run!("pwd","/home/Documents");
    run!("cd ../../..","test@ivOS Documents % cd ../../..");
    run!("pwd","/home");
    run!("cd /home/documents","test@ivOS ~ % cd /home/documents");
    run!("pwd","/home/Documents");
    t.input = "cd /home".into();
    t.reverse_history();
    assert_eq!(t.input,"cd /home/documents");
    t.recall(false);
    assert_eq!(t.input,"pwd");
    t.recall(false);
    assert_eq!(t.input,"cd /home");
    run!("cd","test@ivOS Documents % cd");
    run!("pwd","/home");
}
'''.replace("KERNEL", str(ROOT / "kernel/src")))
            binary = folder / "terminal"
            subprocess.run(["rustc", "--edition=2024", source, "-o", binary], check=True)
            subprocess.run([binary], cwd=folder, check=True)

    def test_tab_in_guest_and_directory_change(self):
        import time
        from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
        from tests.test_desktop_display import tablet
        from tests.test_desktop_performance import press_shortcut
        from tools import desktop
        from tools.bench_desktop import capture, key, region

        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, image, graphics="virtio-gpu")
            with run_guest(launcher, tablet) as (q, serial, guest):
                enroll(q)
                wait_for(serial, OPEN, guest)
                press_shortcut(q, "ctrl", "t")
                wait_for(serial, b"DESKTOP_VIEW=terminal", guest)
                time.sleep(.7)

                def type_keys(*codes):
                    for code in codes:
                        key(q, code)
                        time.sleep(.075)
                    time.sleep(.3)

                def frame():
                    return capture(q, folder / "terminal.ppm")

                def prompt():
                    return region(frame(), 393, 231, 460, 26)

                # Compare Tab with manually typed "cd Documents" on AZERTY.
                type_keys("c", "d", "spc")
                press_shortcut(q, "shift", "d")
                type_keys("o", "c", "u", "semicolon", "e", "n", "t", "s")
                expected = prompt()
                press_shortcut(q, "ctrl", "q")
                type_keys("c", "d", "spc", "d", "o")
                self.assertNotEqual(prompt(), expected)
                type_keys("tab")
                self.assertEqual(prompt(), expected)
                type_keys("ret", "l", "s", "ret", "c", "d", "ret", "l", "s", "ret")
                screen = frame()
                # Empty Documents emits no ls rows. Back home ls lists three names.
                for i in range(7):
                    line = region(screen, 393, 231 + 26*i, 180, 26)
                    self.assertIn(bytes.fromhex("ffba42" if i < 4 else "ffffff"), line)
