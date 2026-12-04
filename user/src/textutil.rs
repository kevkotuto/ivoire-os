//! What `wc` and `grep` compute, as pure functions: counting lines, words and bytes over chunks, and literal matching.
#![allow(dead_code)]

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub lines: u64,
    pub words: u64,
    pub bytes: u64,
    in_word: bool,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

impl Counts {
    /// Feeds the next chunk of the input: a word may span chunks, so the state is kept between calls.
    pub fn feed(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            if byte == b'\n' {
                self.lines += 1;
            }
            let space = is_space(byte);
            if !space && !self.in_word {
                self.words += 1;
            }
            self.in_word = !space;
        }
        self.bytes += chunk.len() as u64;
    }

    pub fn add(&mut self, other: &Counts) {
        self.lines += other.lines;
        self.words += other.words;
        self.bytes += other.bytes;
    }
}

/// Does `line` contain `pattern` as a literal substring? The empty pattern matches every line.
pub fn contains(line: &[u8], pattern: &[u8]) -> bool {
    pattern.is_empty() || line.windows(pattern.len()).any(|window| window == pattern)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(chunks: &[&[u8]]) -> (u64, u64, u64) {
        let mut c = Counts::default();
        for chunk in chunks {
            c.feed(chunk);
        }
        (c.lines, c.words, c.bytes)
    }

    #[test]
    fn basic_counts() {
        assert_eq!(counts(&[b""]), (0, 0, 0));
        assert_eq!(counts(&[b"hello world\n"]), (1, 2, 12));
        assert_eq!(counts(&[b"one\ntwo\nthree"]), (2, 3, 13)); // no final newline: two newlines, three words
        assert_eq!(counts(&[b"\n\n\n"]), (3, 0, 3));
        assert_eq!(counts(&[b"  a \t b\r\nc\x0b\x0cd"]), (1, 4, 13));
    }

    #[test]
    fn every_kind_of_white_space_separates_words() {
        for separator in [b' ', b'\t', b'\n', b'\r', 0x0b, 0x0c] {
            assert_eq!(counts(&[&[b'a', separator, b'b']]).1, 2, "{separator:#x}");
        }
        assert_eq!(counts(&[&[b'a', 0, b'b']]).1, 1); // NUL is not white space
    }

    #[test]
    fn a_word_split_across_chunks_counts_once() {
        assert_eq!(counts(&[b"hel", b"lo wor", b"ld"]), (0, 2, 11));
        assert_eq!(counts(&[b"a", b" ", b"b"]), (0, 2, 3));
        assert_eq!(counts(&[b"ab", b"", b"cd"]), (0, 1, 4));
    }

    #[test]
    fn binary_bytes_are_bytes() {
        assert_eq!(counts(&[&[0, 1, 2, 255]]), (0, 1, 4));
        assert_eq!(counts(&[&[0xe2, 0x82, 0xac, b' ', 0xe2]]), (0, 2, 5));
    }

    #[test]
    fn totals_add() {
        let mut total = Counts::default();
        let mut a = Counts::default();
        a.feed(b"a b\n");
        let mut b = Counts::default();
        b.feed(b"c\n\n");
        total.add(&a);
        total.add(&b);
        assert_eq!((total.lines, total.words, total.bytes), (3, 3, 7));
    }

    #[test]
    fn large_input() {
        let mut c = Counts::default();
        let chunk = b"the quick brown fox\n";
        for _ in 0..10_000 {
            c.feed(chunk);
        }
        assert_eq!((c.lines, c.words, c.bytes), (10_000, 40_000, 200_000));
    }

    #[test]
    fn literal_matching() {
        assert!(contains(b"hello world", b"o w"));
        assert!(contains(b"hello", b"hello"));
        assert!(contains(b"hello", b"h"));
        assert!(contains(b"hello", b"o"));
        assert!(!contains(b"hello", b"hellox"));
        assert!(!contains(b"", b"a"));
        assert!(contains(b"", b""));
        assert!(contains(b"abc", b""));
        assert!(!contains(b"abc", b"ac"));
        assert!(!contains(b"ABC", b"abc")); // case sensitive
        assert!(contains(b"a.c*", b".c*")); // no regular expressions: the pattern is text
        assert!(contains(&[0, 1, 2], &[1, 2]));
    }
}
