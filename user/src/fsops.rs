//! The file-system glue of `cp`, `mv`, `rm`, `mkdir` and `stat`: paths resolved against the working directory or the root (the
//! capabilities of the stdio convention), and a whole-file copy. Included by those programs with `#[path]`; the pure parts
//! (names, limits, the text of `stat`) live in `fsutil.rs` and are tested on the host.
//!
//! These operations change the tree, so they need a directory capability that carries `WRITE`: a command started with a
//! read-only working directory gets "permission denied" from the kernel, and says so.
#![allow(dead_code)]

use libivoire::{cap_close, error_text, fstat, ftruncate, open, open_node, pread, pwrite, stdio, unlink};

pub const ENOENT: i64 = -2;
pub const EISDIR: i64 = -21;

/// The text of an error for a person: `error_text`'s, plus the errors only these commands meet.
pub fn describe(errno: i64) -> &'static [u8] {
    match errno {
        -17 => b"file exists",
        -39 => b"directory not empty",
        _ => error_text(errno),
    }
}

/// The directory capability and the path below it for `path`: the root for `/x`, the working directory otherwise. `/` alone and
/// the empty path name no entry (`-EINVAL`).
pub fn resolve(path: &[u8]) -> Result<(u64, &[u8]), i64> {
    let (dir, rest) = match path.strip_prefix(b"/") {
        Some(rest) => (stdio::ROOT, rest),
        None => (stdio::CWD, path),
    };
    if rest.iter().all(|&b| b == b'/') {
        return Err(libivoire::EINVAL);
    }
    Ok((dir, rest))
}

pub fn make_dir(path: &[u8]) -> i64 {
    match resolve(path) {
        Ok((dir, rest)) => libivoire::mkdir(dir, rest),
        Err(errno) => errno,
    }
}

pub fn remove(path: &[u8]) -> i64 {
    match resolve(path) {
        Ok((dir, rest)) => unlink(dir, rest),
        Err(errno) => errno,
    }
}

/// `[kind, size, links]` of `path` (kind 1 = file, 2 = directory), or `-errno`.
pub fn stat(path: &[u8]) -> Result<[u64; 3], i64> {
    let node = open_node(path, open::READ);
    if node < 0 {
        return Err(node);
    }
    let mut out = [0u64; 3];
    let result = fstat(node as u64, &mut out);
    cap_close(node as u64);
    if result < 0 { Err(result) } else { Ok(out) }
}

pub fn is_dir(path: &[u8]) -> bool {
    matches!(stat(path), Ok([2, ..]))
}

/// Which of the two names a copy failed on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Source,
    Target,
}

/// Copies the file `src` over `dst` (created if missing). The target is written in place and cut to the copied length at the end,
/// never emptied first: copying a file onto itself leaves it as it was. A directory on either side is refused. If the copy fails
/// half-way a target that did not exist is removed; an existing one may hold a mix of old and new bytes.
pub fn copy(src: &[u8], dst: &[u8]) -> Result<(), (Side, i64)> {
    let source = open_node(src, open::READ);
    if source < 0 {
        return Err((Side::Source, source));
    }
    let result = copy_from(source as u64, dst);
    cap_close(source as u64);
    result
}

fn copy_from(source: u64, dst: &[u8]) -> Result<(), (Side, i64)> {
    let mut info = [0u64; 3];
    let got = fstat(source, &mut info);
    if got < 0 {
        return Err((Side::Source, got));
    }
    if info[0] == 2 {
        return Err((Side::Source, EISDIR));
    }
    let mut created = false;
    let mut target = open_node(dst, open::WRITE);
    if target == ENOENT {
        target = open_node(dst, open::WRITE | open::CREATE);
        created = true;
    }
    if target < 0 {
        return Err((Side::Target, target));
    }
    let target = target as u64;
    let mut result = Ok(());
    if fstat(target, &mut info) >= 0 && info[0] == 2 {
        result = Err((Side::Target, EISDIR));
    } else {
        result = result.and_then(|()| pump(source, target));
    }
    cap_close(target);
    if result.is_err() && created {
        let _ = remove(dst);
    }
    result
}

fn pump(source: u64, target: u64) -> Result<(), (Side, i64)> {
    let mut buffer = [0u8; 256];
    let mut offset = 0u64;
    loop {
        let got = pread(source, &mut buffer, offset);
        if got < 0 {
            return Err((Side::Source, got));
        }
        if got == 0 {
            break;
        }
        let mut done = 0usize;
        while done < got as usize {
            let wrote = pwrite(target, &buffer[done..got as usize], offset + done as u64);
            if wrote <= 0 {
                return Err((Side::Target, if wrote < 0 { wrote } else { libivoire::EINVAL }));
            }
            done += wrote as usize;
        }
        offset += got as u64;
    }
    let cut = ftruncate(target, offset);
    if cut < 0 { Err((Side::Target, cut)) } else { Ok(()) }
}

/// Are `src` and `dst` the same file? There is no file identity in the system calls, so this grows `dst` by one byte, looks
/// whether `src` grew too, and restores the size. `Ok(false)` when `dst` does not exist. Any failure is an error: the caller must
/// not go on as if the files were different.
pub fn same_file(src: &[u8], dst: &[u8]) -> Result<bool, i64> {
    let target = open_node(dst, open::READ | open::WRITE);
    if target == ENOENT {
        return Ok(false);
    }
    if target < 0 {
        return Err(target);
    }
    let source = open_node(src, open::READ);
    if source < 0 {
        cap_close(target as u64);
        return Err(source);
    }
    let result = probe(source as u64, target as u64);
    cap_close(source as u64);
    cap_close(target as u64);
    result
}

fn probe(source: u64, target: u64) -> Result<bool, i64> {
    let (mut before, mut own, mut after) = ([0u64; 3], [0u64; 3], [0u64; 3]);
    for (handle, info) in [(source, &mut before), (target, &mut own)] {
        let got = fstat(handle, info);
        if got < 0 {
            return Err(got);
        }
    }
    let grown = ftruncate(target, own[1] + 1);
    if grown < 0 {
        return Err(grown);
    }
    let seen = fstat(source, &mut after);
    let restored = ftruncate(target, own[1]);
    if seen < 0 {
        return Err(seen);
    }
    if restored < 0 {
        return Err(restored);
    }
    Ok(after[1] != before[1])
}
