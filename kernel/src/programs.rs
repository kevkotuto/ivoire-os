//! The user programs the kernel carries: `spawn(program_id, ..)` starts one of them. Built by `tools/build_user.py`.
//! The numbers are part of the test ABI of lot 7.3b (a file system replaces this table later).

macro_rules! program {
    ($name:literal) => {
        include_bytes!(concat!(env!("IVOIRE_USER_DIR"), "/", $name, ".elf")) as &[u8]
    };
}

macro_rules! lab_program {
    ($name:literal) => {{
        #[cfg(feature = "lab-shell-insecure")]
        { program!($name) }
        #[cfg(not(feature = "lab-shell-insecure"))]
        { &[] }
    }};
}

macro_rules! ssh_program {
    ($name:literal) => {{
        #[cfg(feature = "ssh-admin")]
        { program!($name) }
        #[cfg(not(feature = "ssh-admin"))]
        { &[] }
    }};
}

pub const HELLO_EXIT: u64 = 0;
pub const CHILD_PROBE: u64 = 1;
pub const YIELD_THEN_EXIT: u64 = 2;
pub const SPIN: u64 = 3;
pub const WAIT_CAP0: u64 = 4;
pub const RECURSE: u64 = 5;
pub const PIPE_SOURCE: u64 = 6;
pub const PIPE_FILTER: u64 = 7;
pub const PIPE_SINK: u64 = 8;
pub const PIPE_READER: u64 = 9;
pub const FILE_FIRST_BYTE: u64 = 10;
pub const ECHO_CONN: u64 = 11;
pub const SLEEP_LONG: u64 = 14;
pub const INIT: u64 = 13;
#[cfg(feature = "lab-shell-insecure")]
pub const SH: u64 = 15;
#[cfg(feature = "lab-shell-insecure")]
pub const SHD: u64 = 16;
pub const LIRE: u64 = 46;
pub const EXPORTER: u64 = 49;

#[cfg(feature = "ssh-admin")]
pub const SSHD: u64 = 50;
#[cfg(feature = "ssh-admin")]
pub const SSH_SESSION: u64 = 51;

static TABLE: [&[u8]; 55] = [
    program!("hello_exit"),
    program!("child_probe"),
    program!("yield_then_exit"),
    program!("spin"),
    program!("wait_cap0"),
    program!("recurse"),
    program!("pipe_source"),
    program!("pipe_filter"),
    program!("pipe_sink"),
    program!("pipe_reader"),
    program!("file_first_byte"),
    program!("echo_conn"),
    program!("echod"),
    program!("init"),
    program!("sleep_long"),
    lab_program!("sh"),
    lab_program!("shd"),
    program!("hello_println"),
    program!("echo"),
    program!("cat"),
    program!("wc"),
    program!("grep"),
    program!("true"),
    program!("false"),
    program!("status"),
    program!("ls"),
    program!("sleep"),
    program!("write_rodata"),
    program!("bench_syscall"),
    program!("bench_yield"),
    program!("bench_pipe"),
    program!("bench_file"),
    program!("bench_mem"),
    program!("bench_spawn"),
    program!("head"),
    program!("tail"),
    program!("sort"),
    program!("uniq"),
    program!("cut"),
    program!("tr"),
    program!("tee"),
    program!("cp"),
    program!("mv"),
    program!("rm"),
    program!("mkdir"),
    program!("stat"),
    program!("lire"),
    program!("versions"),
    program!("taches"),
    program!("exporter"),
    ssh_program!("sshd"),
    ssh_program!("ssh_session"),
    program!("zip"),
    program!("unzip"),
    program!("mcp"),
];

/// `(file name, ELF bytes)` of every program, in id order: the initial file system holds them as `/bin/<name>`.
pub fn all() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    NAMES.iter().copied().zip(TABLE.iter().copied()).filter(|(_, bytes)| !bytes.is_empty())
}

static NAMES: [&str; 55] = ["hello_exit", "child_probe", "yield_then_exit", "spin", "wait_cap0", "recurse", "pipe_source", "pipe_filter", "pipe_sink", "pipe_reader", "file_first_byte", "echo_conn", "echod", "init", "sleep_long", "sh", "shd", "hello_println", "echo", "cat", "wc", "grep", "true", "false", "status", "ls", "sleep", "write_rodata", "bench_syscall", "bench_yield", "bench_pipe", "bench_file", "bench_mem", "bench_spawn", "head", "tail", "sort", "uniq", "cut", "tr", "tee", "cp", "mv", "rm", "mkdir", "stat", "lire", "versions", "taches", "exporter", "sshd", "ssh_session", "zip", "unzip", "mcp"];

pub fn program(id: u64) -> Option<&'static [u8]> {
    TABLE.get(usize::try_from(id).ok()?).copied().filter(|bytes| !bytes.is_empty())
}
