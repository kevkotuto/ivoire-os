//! Program arguments as bytes: every word followed by a NUL. Pure (`core` only); tested on the host.
//!
//! There is no `argv` in the system-call ABI. A parent that wants to give arguments fills a pipe with `encode`, closes the
//! write end and passes the read end as the child's capability `stdio::ARGS`; the child reads it to the end and walks it
//! with `Argv`. An empty word is a lone NUL, so it survives. Nothing here ever truncates: too much is an error.
#![allow(dead_code)]

/// Largest encoded argument block (all words and their NULs). A pipe holds 4096 bytes, so the block always fits in one.
pub const ARGS_MAX: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeError {
    /// The block would be longer than `ARGS_MAX` (or than the output buffer).
    TooLong,
    /// A word contains a NUL byte: it could not be told apart from the separator.
    Nul,
}

/// Writes `words` into `out`; returns the length used.
pub fn encode(words: &[&[u8]], out: &mut [u8]) -> Result<usize, EncodeError> {
    let limit = out.len().min(ARGS_MAX);
    let mut at = 0;
    for word in words {
        if word.contains(&0) {
            return Err(EncodeError::Nul);
        }
        if at + word.len() + 1 > limit {
            return Err(EncodeError::TooLong);
        }
        out[at..at + word.len()].copy_from_slice(word);
        out[at + word.len()] = 0;
        at += word.len() + 1;
    }
    Ok(at)
}

/// The words of an encoded block. A block that does not end with a NUL is not valid (`new` refuses it): a cut-off block must
/// not be taken for a shorter, complete one.
#[derive(Clone, Copy)]
pub struct Argv<'a> {
    rest: &'a [u8],
}

impl<'a> Argv<'a> {
    pub fn new(block: &'a [u8]) -> Option<Argv<'a>> {
        if block.len() > ARGS_MAX || block.last().is_some_and(|&b| b != 0) {
            return None;
        }
        Some(Argv { rest: block })
    }

    pub fn count(&self) -> usize {
        self.rest.iter().filter(|&&b| b == 0).count()
    }

    pub fn get(&self, index: usize) -> Option<&'a [u8]> {
        let mut copy = *self;
        copy.nth(index)
    }
}

impl<'a> Iterator for Argv<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.rest.is_empty() {
            return None;
        }
        let end = self.rest.iter().position(|&b| b == 0)?;
        let word = &self.rest[..end];
        self.rest = &self.rest[end + 1..];
        Some(word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(words: &[&[u8]]) -> std::vec::Vec<std::vec::Vec<u8>> {
        let mut block = [0u8; ARGS_MAX];
        let len = encode(words, &mut block).unwrap();
        Argv::new(&block[..len]).unwrap().map(|w| w.to_vec()).collect()
    }

    #[test]
    fn words_come_back_in_order() {
        assert_eq!(roundtrip(&[b"echo", b"a b", b"c"]), [b"echo".to_vec(), b"a b".to_vec(), b"c".to_vec()]);
        assert_eq!(roundtrip(&[]), std::vec::Vec::<std::vec::Vec<u8>>::new());
    }

    #[test]
    fn empty_words_survive() {
        assert_eq!(roundtrip(&[b"", b"x", b"", b""]), [b"".to_vec(), b"x".to_vec(), b"".to_vec(), b"".to_vec()]);
        let mut block = [0u8; 8];
        assert_eq!(encode(&[b""], &mut block), Ok(1));
        assert_eq!(Argv::new(&block[..1]).unwrap().count(), 1);
    }

    #[test]
    fn a_nul_inside_a_word_is_refused() {
        let mut block = [0u8; 16];
        assert_eq!(encode(&[b"a\0b"], &mut block), Err(EncodeError::Nul));
    }

    #[test]
    fn too_long_is_an_error_not_a_truncation() {
        let mut block = [0u8; ARGS_MAX + 10];
        let word = [b'x'; ARGS_MAX - 1];
        assert_eq!(encode(&[&word], &mut block), Ok(ARGS_MAX)); // exactly the limit
        assert_eq!(encode(&[&word, b""], &mut block), Err(EncodeError::TooLong));
        let long = [b'x'; ARGS_MAX];
        assert_eq!(encode(&[&long], &mut block), Err(EncodeError::TooLong));
        let mut small = [0u8; 4];
        assert_eq!(encode(&[b"abc"], &mut small), Ok(4));
        assert_eq!(encode(&[b"abcd"], &mut small), Err(EncodeError::TooLong));
        assert_eq!(encode(&[b"ab", b"cd"], &mut small), Err(EncodeError::TooLong));
    }

    #[test]
    fn a_cut_off_block_is_refused() {
        assert!(Argv::new(b"echo\0hel").is_none());
        assert!(Argv::new(b"echo\0hello\0").is_some());
        assert!(Argv::new(b"").is_some());
        assert!(Argv::new(&[b'x'; ARGS_MAX + 1]).is_none());
    }

    #[test]
    fn count_and_get() {
        let block = b"a\0\0bc\0";
        let argv = Argv::new(block).unwrap();
        assert_eq!(argv.count(), 3);
        assert_eq!(argv.get(0), Some(&b"a"[..]));
        assert_eq!(argv.get(1), Some(&b""[..]));
        assert_eq!(argv.get(2), Some(&b"bc"[..]));
        assert_eq!(argv.get(3), None);
    }
}
