//! A line reader over any byte source (a closure: a `read` system call in the programs, a slice in the tests). Pure.
//!
//! A line ends at `\n` (the `\n` is not part of it); the last line may lack it. A line of `LINE_MAX` bytes or more is an error,
//! never silently cut or split: the caller reports it. A source error is an error, not an end of file.
#![allow(dead_code)]

pub const LINE_MAX: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineError {
    TooLong,
    /// The source returned a negative value (its errno).
    Source(i64),
}

pub struct Lines<R: FnMut(&mut [u8]) -> i64> {
    source: R,
    buffer: [u8; LINE_MAX],
    start: usize,
    end: usize,
    eof: bool,
}

impl<R: FnMut(&mut [u8]) -> i64> Lines<R> {
    pub fn new(source: R) -> Lines<R> {
        Lines { source, buffer: [0; LINE_MAX], start: 0, end: 0, eof: false }
    }

    /// The next line, `Ok(None)` at the end of the input.
    pub fn next_line(&mut self) -> Result<Option<&[u8]>, LineError> {
        loop {
            if let Some(at) = self.buffer[self.start..self.end].iter().position(|&b| b == b'\n') {
                let line = self.start..self.start + at;
                self.start += at + 1;
                return Ok(Some(&self.buffer[line]));
            }
            if self.eof {
                if self.start == self.end {
                    return Ok(None);
                }
                let line = self.start..self.end;
                self.start = self.end;
                return Ok(Some(&self.buffer[line]));
            }
            if self.start > 0 {
                self.buffer.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            if self.end == LINE_MAX {
                return Err(LineError::TooLong);
            }
            let got = (self.source)(&mut self.buffer[self.end..]);
            if got < 0 {
                return Err(LineError::Source(got));
            }
            if got == 0 {
                self.eof = true;
            }
            self.end += got as usize;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source that hands out `data` in pieces of at most `piece` bytes.
    fn source(data: &[u8], piece: usize) -> impl FnMut(&mut [u8]) -> i64 + '_ {
        let mut at = 0;
        move |out: &mut [u8]| {
            let n = piece.min(out.len()).min(data.len() - at);
            out[..n].copy_from_slice(&data[at..at + n]);
            at += n;
            n as i64
        }
    }

    fn all(data: &[u8], piece: usize) -> Result<std::vec::Vec<std::vec::Vec<u8>>, LineError> {
        let mut lines = Lines::new(source(data, piece));
        let mut found = std::vec::Vec::new();
        while let Some(line) = lines.next_line()? {
            found.push(line.to_vec());
        }
        Ok(found)
    }

    #[test]
    fn lines_whatever_the_piece_size() {
        for piece in [1, 2, 3, 7, 100, 4096] {
            assert_eq!(all(b"ab\ncd\n\nef\n", piece).unwrap(), [b"ab".to_vec(), b"cd".to_vec(), b"".to_vec(), b"ef".to_vec()], "piece {piece}");
        }
    }

    #[test]
    fn the_last_line_may_lack_its_newline() {
        assert_eq!(all(b"ab\ncd", 2).unwrap(), [b"ab".to_vec(), b"cd".to_vec()]);
        assert_eq!(all(b"x", 1).unwrap(), [b"x".to_vec()]);
    }

    #[test]
    fn empty_input_has_no_lines_and_a_lone_newline_has_one() {
        assert_eq!(all(b"", 8).unwrap().len(), 0);
        assert_eq!(all(b"\n", 8).unwrap(), [b"".to_vec()]);
        assert_eq!(all(b"\n\n", 8).unwrap().len(), 2);
    }

    #[test]
    fn binary_bytes_pass_through() {
        assert_eq!(all(&[0, 255, b'\n', 1, 2], 2).unwrap(), [vec![0, 255], vec![1, 2]]);
    }

    #[test]
    fn a_line_of_exactly_the_maximum_is_fine_one_more_is_not() {
        let mut ok = vec![b'x'; LINE_MAX - 1];
        ok.push(b'\n');
        assert_eq!(all(&ok, 100).unwrap()[0].len(), LINE_MAX - 1);
        let full = vec![b'x'; LINE_MAX]; // the window is full before the end of the input is seen: too long, newline or not
        assert_eq!(all(&full, 100), Err(LineError::TooLong));
        assert_eq!(all(&vec![b'x'; LINE_MAX - 1], 100).unwrap()[0].len(), LINE_MAX - 1);
        let mut too_long = vec![b'x'; LINE_MAX];
        too_long.push(b'\n');
        assert_eq!(all(&too_long, 100), Err(LineError::TooLong));
        assert_eq!(all(&vec![b'x'; LINE_MAX + 50], 100), Err(LineError::TooLong));
    }

    #[test]
    fn many_lines_through_a_small_window() {
        let mut data = std::vec::Vec::new();
        for i in 0..5000 {
            data.extend_from_slice(format!("line {i}\n").as_bytes());
        }
        let lines = all(&data, 37).unwrap();
        assert_eq!(lines.len(), 5000);
        assert_eq!(lines[4999], b"line 4999");
    }

    #[test]
    fn a_source_error_is_an_error() {
        let mut calls = 0;
        let mut lines = Lines::new(|out: &mut [u8]| {
            calls += 1;
            if calls == 1 {
                out[..3].copy_from_slice(b"ab\n");
                3
            } else {
                -9
            }
        });
        assert_eq!(lines.next_line().unwrap(), Some(&b"ab"[..]));
        assert_eq!(lines.next_line(), Err(LineError::Source(-9)));
    }
}
