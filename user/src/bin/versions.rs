//! Affiche le catalogue du système ou la ligne du programme demandé.
#![no_std]
#![no_main]

#[path = "../lines.rs"]
mod lines;

use libivoire::locale::{Language, language};
use libivoire::{argv, cap_close, complain, error_text, open, open_path, read, stdio, write_all};

const CATALOGUE: &[u8] = b"/etc/app-versions.tsv";
const HEADER: &[u8] = b"nom\tid\tversion\tabi\tarchitecture\tsha256";

fn afficher(file: u64, name: Option<&[u8]>, locale: Language) -> Result<(), &'static [u8]> {
    let text = |fr: &'static str, en: &'static str| match locale {
        Language::French => fr.as_bytes(),
        Language::English => en.as_bytes(),
    };
    let mut lines = lines::Lines::new(|buffer| read(file, buffer));
    let get_error = |error| match error {
        lines::LineError::Source(errno) => error_text(errno),
        lines::LineError::TooLong => text("ligne du catalogue trop longue", "catalog line too long"),
    };
    if lines.next_line().map_err(get_error)? != Some(HEADER) {
        return Err(text("catalogue de versions invalide", "invalid version catalog"));
    }
    let output_error = text("sortie indisponible", "output unavailable");
    let print = |line: &[u8]| write_all(stdio::STDOUT, line) && write_all(stdio::STDOUT, b"\n");
    if name.is_none() && !print(HEADER) {
        return Err(output_error);
    }
    while let Some(line) = lines.next_line().map_err(get_error)? {
        let end = line
            .iter()
            .position(|&byte| byte == b'\t')
            .ok_or(text("entrée du catalogue invalide", "invalid catalog entry"))?;
        if name.is_none_or(|required| required == &line[..end]) {
            if !print(line) {
                return Err(output_error);
            }
            if name.is_some() {
                return Ok(());
            }
        }
    }
    if name.is_some() {
        return Err(text("programme inconnu", "unknown program"));
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let locale = language();
    let mut block = [0u8; libivoire::argv::ARGS_MAX];
    let mut words = argv(&mut block);
    words.next();
    let name = words.next();
    if words.next().is_some() || name.is_some_and(|name| name.is_empty()) {
        let usage = match locale {
            Language::French => "usage : versions [nom]",
            Language::English => "usage: versions [name]",
        };
        complain(b"versions", usage.as_bytes());
        libivoire::exit(2);
    }
    let file = open_path(CATALOGUE, open::READ);
    if file < 0 {
        complain(CATALOGUE, error_text(file));
        libivoire::exit(1);
    }
    let result = afficher(file as u64, name, locale);
    cap_close(file as u64);
    if let Err(error) = result {
        complain(name.unwrap_or(b"versions"), error);
        libivoire::exit(1);
    }
    libivoire::exit(0);
}
