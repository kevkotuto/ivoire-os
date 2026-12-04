//! What `cp`, `mv`, `rm`, `mkdir` and `stat` compute about names, as pure functions: base names, joining a directory and a name,
//! the components of a path (for `mkdir -p`) and the text of a `stat` line. Nothing is truncated: a path that does not fit is an
//! error value.
#![allow(dead_code)]

/// The longest path the file system accepts (the same bound as the kernel's).
pub const PATH_MAX: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    TooLong,
}

/// `path` without its trailing slashes; a path made only of slashes is the single `/`, and the empty path stays empty.
pub fn trim_slashes(path: &[u8]) -> &[u8] {
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    &path[..end]
}

/// The last component: `b` for `a/b`, `a/b/` and `b`. Empty for `/`, for the empty path and for `.` and `..` (which name no
/// file to copy).
pub fn basename(path: &[u8]) -> &[u8] {
    let trimmed = trim_slashes(path);
    let name = match trimmed.iter().rposition(|&b| b == b'/') {
        Some(at) => &trimmed[at + 1..],
        None => trimmed,
    };
    if name == b"." || name == b".." { b"" } else { name }
}

/// `dir/name` into `out`: no doubled slash after a `/` or a trailing slash, no leading slash for an empty `dir`.
pub fn join(dir: &[u8], name: &[u8], out: &mut [u8; PATH_MAX]) -> Result<usize, PathError> {
    let dir = trim_slashes(dir);
    let separator = !(dir.is_empty() || dir == b"/");
    let total = dir.len() + usize::from(separator) + name.len();
    if total > PATH_MAX {
        return Err(PathError::TooLong);
    }
    out[..dir.len()].copy_from_slice(dir);
    let mut at = dir.len();
    if separator {
        out[at] = b'/';
        at += 1;
    }
    out[at..at + name.len()].copy_from_slice(name);
    Ok(total)
}

/// The end positions of the successive prefixes of `path` that name a component: for `a/b//c` they are 1, 3 and 6 (`a`, `a/b`,
/// `a/b//c`); for `/a/b` 2 and 4. Empty components and `.` are skipped; the root alone has none.
pub struct Prefixes<'a> {
    path: &'a [u8],
    at: usize,
}

impl<'a> Prefixes<'a> {
    pub fn new(path: &'a [u8]) -> Prefixes<'a> {
        Prefixes { path, at: 0 }
    }
}

impl Iterator for Prefixes<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        loop {
            while self.at < self.path.len() && self.path[self.at] == b'/' {
                self.at += 1;
            }
            if self.at >= self.path.len() {
                return None;
            }
            let start = self.at;
            while self.at < self.path.len() && self.path[self.at] != b'/' {
                self.at += 1;
            }
            if &self.path[start..self.at] != b"." {
                return Some(self.at);
            }
        }
    }
}

/// The text after `name: ` on a `stat` line: `file, 12 bytes, 1 link` or `directory, 3 entries, 2 links`. `kind` is the kernel's
/// (1 = file, 2 = directory). Returns the length used in `out`.
pub fn format_stat(kind: u64, size: u64, links: u64, french: bool, out: &mut [u8; 96]) -> usize {
    let mut n = 0;
    let mut put = |bytes: &[u8], out: &mut [u8; 96]| {
        out[n..n + bytes.len()].copy_from_slice(bytes);
        n += bytes.len();
    };
    let number = |value: u64| {
        let mut digits = [0u8; 20];
        let mut at = 20;
        let mut v = value;
        loop {
            at -= 1;
            digits[at] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        (digits, at)
    };
    let (label, unit, units) = match (kind == 2, french) {
        (true, true) => ("répertoire, ", " entrée, ", " entrées, "),
        (false, true) => ("fichier, ", " octet, ", " octets, "),
        (true, false) => ("directory, ", " entry, ", " entries, "),
        (false, false) => ("file, ", " byte, ", " bytes, "),
    };
    put(label.as_bytes(), out);
    let (digits, at) = number(size);
    put(&digits[at..], out);
    put(if size == 1 { unit } else { units }.as_bytes(), out);
    let (digits, at) = number(links);
    put(&digits[at..], out);
    let label = match (french, links == 1) {
        (true, true) => " lien",
        (true, false) => " liens",
        (false, true) => " link",
        (false, false) => " links",
    };
    put(label.as_bytes(), out);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_slashes() {
        assert_eq!(trim_slashes(b"a/b/"), b"a/b");
        assert_eq!(trim_slashes(b"a//"), b"a");
        assert_eq!(trim_slashes(b"/"), b"/");
        assert_eq!(trim_slashes(b"///"), b"/");
        assert_eq!(trim_slashes(b""), b"");
        assert_eq!(trim_slashes(b"a"), b"a");
        assert_eq!(trim_slashes(b"/a"), b"/a");
    }

    #[test]
    fn base_names() {
        assert_eq!(basename(b"a/b"), b"b");
        assert_eq!(basename(b"a/b/"), b"b");
        assert_eq!(basename(b"b"), b"b");
        assert_eq!(basename(b"/b"), b"b");
        assert_eq!(basename(b"/a/b//"), b"b");
        assert_eq!(basename(b"/"), b"");
        assert_eq!(basename(b""), b"");
        assert_eq!(basename(b"."), b"");
        assert_eq!(basename(b"a/.."), b"");
        assert_eq!(basename(b"a/.b"), b".b");
    }

    fn joined(dir: &[u8], name: &[u8]) -> Result<std::vec::Vec<u8>, PathError> {
        let mut out = [0u8; PATH_MAX];
        join(dir, name, &mut out).map(|n| out[..n].to_vec())
    }

    #[test]
    fn joining() {
        assert_eq!(joined(b"tmp", b"x").unwrap(), b"tmp/x");
        assert_eq!(joined(b"tmp/", b"x").unwrap(), b"tmp/x");
        assert_eq!(joined(b"/", b"x").unwrap(), b"/x");
        assert_eq!(joined(b"/tmp", b"x").unwrap(), b"/tmp/x");
        assert_eq!(joined(b"", b"x").unwrap(), b"x");
        assert_eq!(joined(b"a", b"").unwrap(), b"a/");
    }

    #[test]
    fn joining_has_an_exact_limit() {
        let dir = [b'd'; 200];
        let name = [b'n'; PATH_MAX - 201];
        assert_eq!(joined(&dir, &name).unwrap().len(), PATH_MAX); // exactly full
        let name = [b'n'; PATH_MAX - 200];
        assert_eq!(joined(&dir, &name), Err(PathError::TooLong)); // one byte more
        let big = [b'x'; PATH_MAX];
        assert_eq!(joined(b"", &big).unwrap().len(), PATH_MAX);
        assert_eq!(joined(b"", &[b'x'; PATH_MAX + 1]), Err(PathError::TooLong));
        assert_eq!(joined(b"/", &big), Err(PathError::TooLong)); // "/" + 255
    }

    fn prefixes(path: &[u8]) -> std::vec::Vec<std::vec::Vec<u8>> {
        Prefixes::new(path).map(|end| path[..end].to_vec()).collect()
    }

    #[test]
    fn prefixes_of_a_path() {
        assert_eq!(prefixes(b"a/b//c"), [b"a".to_vec(), b"a/b".to_vec(), b"a/b//c".to_vec()]);
        assert_eq!(prefixes(b"/a/b"), [b"/a".to_vec(), b"/a/b".to_vec()]);
        assert_eq!(prefixes(b"a/b/"), [b"a".to_vec(), b"a/b".to_vec()]);
        assert_eq!(prefixes(b"./a/./b"), [b"./a".to_vec(), b"./a/./b".to_vec()]);
        assert_eq!(prefixes(b"/").len(), 0);
        assert_eq!(prefixes(b"").len(), 0);
        assert_eq!(prefixes(b".").len(), 0);
        assert_eq!(prefixes(b"x"), [b"x".to_vec()]);
        assert_eq!(prefixes(b"a/.hidden"), [b"a".to_vec(), b"a/.hidden".to_vec()]);
    }

    fn stat(kind: u64, size: u64, links: u64) -> std::string::String {
        let mut out = [0u8; 96];
        let n = format_stat(kind, size, links, false, &mut out);
        std::string::String::from_utf8(out[..n].to_vec()).unwrap()
    }

    #[test]
    fn stat_lines() {
        assert_eq!(stat(1, 12, 1), "file, 12 bytes, 1 link");
        assert_eq!(stat(1, 1, 1), "file, 1 byte, 1 link");
        assert_eq!(stat(1, 0, 2), "file, 0 bytes, 2 links");
        assert_eq!(stat(2, 3, 1), "directory, 3 entries, 1 link");
        assert_eq!(stat(2, 1, 2), "directory, 1 entry, 2 links");
        assert_eq!(stat(2, 0, 1), "directory, 0 entries, 1 link");
        assert_eq!(stat(1, u64::MAX, u64::MAX), "file, 18446744073709551615 bytes, 18446744073709551615 links"); // fits in 96
    }
}
