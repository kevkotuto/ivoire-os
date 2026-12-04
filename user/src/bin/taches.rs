//! Instantané des processus utilisateurs vivants et des ressources globales.
#![no_std]
#![no_main]

use core::fmt::{self, Write};
use libivoire::locale::{Language, language};
use libivoire::{argv, complain, error_text, stdio, task_snapshot, write_all};

struct Sortie;

impl Write for Sortie {
    fn write_str(&mut self, texte: &str) -> fmt::Result {
        if write_all(stdio::STDOUT, texte.as_bytes()) {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let locale = language();
    let mut arguments = [0u8; libivoire::argv::ARGS_MAX];
    if argv(&mut arguments).nth(1).is_some() {
        let usage: &[u8] = match locale {
            Language::French => b"usage : taches",
            Language::English => b"usage: taches",
        };
        complain(b"taches", usage);
        libivoire::exit(2);
    }

    let mut snapshot = [0; libivoire::TASK_SNAPSHOT_BYTES];
    let result = task_snapshot(&mut snapshot);
    if result < 0 {
        complain(b"taches", error_text(result));
        libivoire::exit(1);
    }
    let (counters, states) = snapshot.split_at(64);
    let mut values = [0; 8];
    for (value, bytes) in values.iter_mut().zip(counters.chunks_exact(8)) {
        let mut word = [0; 8];
        word.copy_from_slice(bytes);
        *value = u64::from_le_bytes(word);
    }
    let [free, total, threads, _, pipes, sockets, nodes, ticks] = values;
    let live = states.iter().filter(|&&state| state != 0).count();
    let mut output = Sortie;
    let printed = match locale {
        Language::French => writeln!(output,
            "TÂCHES : {live} processus utilisateur(s), {threads} threads, tick {ticks}\n\
             Mémoire physique : {free}/{total} pages libres\n\
             Ressources : {pipes} tubes, {sockets} sockets, {nodes} nœuds\nPID ÉTAT"),
        Language::English => writeln!(output,
            "TASKS: {live} user process(es), {threads} threads, tick {ticks}\n\
             Physical memory: {free}/{total} free pages\n\
             Resources: {pipes} pipes, {sockets} sockets, {nodes} nodes\nPID STATE"),
    };
    if printed.is_err() {
        libivoire::exit(1);
    }
    for (pid, state) in states.iter().copied().enumerate() {
        if state == 0 { continue; }
        let labels = match locale {
            Language::French => ["prêt", "en cours", "bloqué", "endormi", "inconnu"],
            Language::English => ["ready", "running", "blocked", "sleeping", "unknown"],
        };
        let label = labels[usize::from((state - 1).min(4))];
        if writeln!(output, "{pid} {label}").is_err() {
            libivoire::exit(1);
        }
    }
    libivoire::exit(0)
}
