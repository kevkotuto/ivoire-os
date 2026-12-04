//! What `sort` computes, as a pure fixed-size structure: the lines are copied into one buffer, an array of indexes is sorted with a
//! stable merge sort. There are limits (`SORT_LINES` lines, `SORT_BYTES` bytes): going over either is an error value, never a
//! shorter result.
#![allow(dead_code)]

use core::cmp::Ordering;

pub const SORT_LINES: usize = 2048;
pub const SORT_BYTES: usize = 65536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortError {
    TooManyLines,
    TooBig,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Compare the leading integer of each line (blanks, an optional sign, digits; no digit means 0).
    pub numeric: bool,
    pub reverse: bool,
    /// Keep the first of each run of lines that compare equal.
    pub unique: bool,
}

pub struct SortBuf {
    data: [u8; SORT_BYTES],
    used: usize,
    start: [u32; SORT_LINES],
    len: [u16; SORT_LINES],
    order: [u16; SORT_LINES],
    scratch: [u16; SORT_LINES],
    count: usize,
}

/// The integer a line starts with, for `-n`. Huge numbers saturate at the largest `u64` magnitude.
pub fn numeric_key(line: &[u8]) -> i128 {
    let mut at = 0;
    while at < line.len() && (line[at] == b' ' || line[at] == b'\t') {
        at += 1;
    }
    let negative = line.get(at) == Some(&b'-');
    if negative || line.get(at) == Some(&b'+') {
        at += 1;
    }
    let mut magnitude: u64 = 0;
    while at < line.len() && line[at].is_ascii_digit() {
        magnitude = magnitude.saturating_mul(10).saturating_add(u64::from(line[at] - b'0'));
        at += 1;
    }
    if negative { -i128::from(magnitude) } else { i128::from(magnitude) }
}

/// The order of two lines. `last_resort`: lines with equal keys are then ordered by their bytes.
pub fn compare(a: &[u8], b: &[u8], options: Options, last_resort: bool) -> Ordering {
    let mut order = if options.numeric { numeric_key(a).cmp(&numeric_key(b)) } else { a.cmp(b) };
    if order == Ordering::Equal && options.numeric && last_resort {
        order = a.cmp(b);
    }
    if options.reverse { order.reverse() } else { order }
}

impl SortBuf {
    pub const fn new() -> SortBuf {
        SortBuf { data: [0; SORT_BYTES], used: 0, start: [0; SORT_LINES], len: [0; SORT_LINES], order: [0; SORT_LINES], scratch: [0; SORT_LINES], count: 0 }
    }

    pub fn clear(&mut self) {
        self.used = 0;
        self.count = 0;
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn add(&mut self, line: &[u8]) -> Result<(), SortError> {
        if self.count == SORT_LINES {
            return Err(SortError::TooManyLines);
        }
        if self.used + line.len() > SORT_BYTES {
            return Err(SortError::TooBig);
        }
        self.data[self.used..self.used + line.len()].copy_from_slice(line);
        self.start[self.count] = self.used as u32;
        self.len[self.count] = line.len() as u16;
        self.used += line.len();
        self.count += 1;
        Ok(())
    }

    fn line(&self, index: usize) -> &[u8] {
        let start = self.start[index] as usize;
        &self.data[start..start + self.len[index] as usize]
    }

    /// Sorts (stable). Equal lines keep their input order, unless the last-resort comparison (all but `-u`) tells them apart.
    pub fn sort(&mut self, options: Options) {
        let n = self.count;
        for i in 0..n {
            self.order[i] = i as u16;
        }
        let last_resort = !options.unique;
        let mut width = 1;
        while width < n {
            let mut from = 0;
            while from < n {
                let middle = (from + width).min(n);
                let to = (from + 2 * width).min(n);
                let (mut left, mut right, mut out) = (from, middle, from);
                while left < middle && right < to {
                    // take from the right only when strictly smaller: stability
                    let (l, r) = (self.order[left] as usize, self.order[right] as usize);
                    if compare(self.line(r), self.line(l), options, last_resort) == Ordering::Less {
                        self.scratch[out] = self.order[right];
                        right += 1;
                    } else {
                        self.scratch[out] = self.order[left];
                        left += 1;
                    }
                    out += 1;
                }
                while left < middle {
                    self.scratch[out] = self.order[left];
                    left += 1;
                    out += 1;
                }
                while right < to {
                    self.scratch[out] = self.order[right];
                    right += 1;
                    out += 1;
                }
                from = to;
            }
            self.order[..n].copy_from_slice(&self.scratch[..n]);
            width *= 2;
        }
    }

    /// The lines in sorted order (call `sort` first); with `unique`, the first of each run of equal lines.
    pub fn for_each(&self, options: Options, mut each: impl FnMut(&[u8])) {
        let mut previous: Option<usize> = None;
        for i in 0..self.count {
            let index = self.order[i] as usize;
            if options.unique {
                if let Some(p) = previous {
                    if compare(self.line(p), self.line(index), options, false) == Ordering::Equal {
                        continue;
                    }
                }
                previous = Some(index);
            }
            each(self.line(index));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(lines: &[&[u8]], options: Options) -> Vec<Vec<u8>> {
        let mut buffer = Box::new(SortBuf::new());
        for line in lines {
            buffer.add(line).unwrap();
        }
        buffer.sort(options);
        let mut out = Vec::new();
        buffer.for_each(options, |l| out.push(l.to_vec()));
        out
    }

    fn v(lines: &[&str]) -> Vec<Vec<u8>> {
        lines.iter().map(|l| l.as_bytes().to_vec()).collect()
    }

    #[test]
    fn bytewise_order() {
        let o = Options::default();
        assert_eq!(sorted(&[b"pear", b"apple", b"fig", b"", b"Apple", b"apple pie"], o), v(&["", "Apple", "apple", "apple pie", "fig", "pear"]));
        assert_eq!(sorted(&[], o), Vec::<Vec<u8>>::new());
        assert_eq!(sorted(&[b"only"], o), v(&["only"]));
        assert_eq!(sorted(&[&[0xff], &[0x01], &[0x80]], o), [vec![1], vec![0x80], vec![0xff]]); // bytes, not signed
    }

    #[test]
    fn reverse() {
        let o = Options { reverse: true, ..Options::default() };
        assert_eq!(sorted(&[b"b", b"c", b"a", b"b"], o), v(&["c", "b", "b", "a"]));
    }

    #[test]
    fn numeric_order_and_keys() {
        let o = Options { numeric: true, ..Options::default() };
        assert_eq!(sorted(&[b"10", b"9", b"100", b"-5", b"  7", b"+3", b"x", b"2abc"], o), v(&["-5", "x", "2abc", "+3", "  7", "9", "10", "100"]));
        // equal keys: ordered by bytes (last resort)
        assert_eq!(sorted(&[b"1 b", b"1 a", b"01"], o), v(&["01", "1 a", "1 b"]));
        assert_eq!(numeric_key(b"-0"), 0);
        assert_eq!(numeric_key(b""), 0);
        assert_eq!(numeric_key(b"-"), 0);
        assert_eq!(numeric_key(b"\t12"), 12);
        assert_eq!(numeric_key(b"18446744073709551615"), u64::MAX as i128);
        assert_eq!(numeric_key(b"99999999999999999999999999"), u64::MAX as i128); // saturates, no wrap
        assert_eq!(numeric_key(b"-99999999999999999999999999"), -(u64::MAX as i128));
        assert!(numeric_key(b"18446744073709551616") == numeric_key(b"18446744073709551615")); // documented saturation
        let r = Options { numeric: true, reverse: true, unique: false };
        assert_eq!(sorted(&[b"2", b"10", b"1"], r), v(&["10", "2", "1"]));
    }

    #[test]
    fn unique_keeps_the_first_of_each_run() {
        let u = Options { unique: true, ..Options::default() };
        assert_eq!(sorted(&[b"b", b"a", b"b", b"a", b"c"], u), v(&["a", "b", "c"]));
        assert_eq!(sorted(&[b"x", b"x", b"x"], u), v(&["x"]));
        assert_eq!(sorted(&[b"", b"", b"a"], u), v(&["", "a"]));
        // numeric: equal keys are duplicates, and the first one in the INPUT is the one kept
        let nu = Options { numeric: true, unique: true, reverse: false };
        assert_eq!(sorted(&[b"2 z", b"1 b", b"1 a", b"2 y"], nu), v(&["1 b", "2 z"]));
        // not adjacent in the input: still one
        assert_eq!(sorted(&[b"a", b"b", b"a"], u).len(), 2);
    }

    #[test]
    fn the_sort_is_stable() {
        // the numeric key ties; with -u there is no last resort, so the input order shows: and without -u it is the bytes
        let nu = Options { numeric: true, unique: false, reverse: false };
        assert_eq!(sorted(&[b"1 c", b"1 a", b"1 b"], nu), v(&["1 a", "1 b", "1 c"]));
        // reverse + unique keeps the first in input order among equals too
        let ru = Options { numeric: true, unique: true, reverse: true };
        assert_eq!(sorted(&[b"1 c", b"3 x", b"1 a"], ru), v(&["3 x", "1 c"]));
    }

    #[test]
    fn matches_the_standard_library_on_many_sizes() {
        let mut seed: u64 = 12345;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        for n in [0usize, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 100, 255, 256, 257, 1000, SORT_LINES] {
            let lines: Vec<Vec<u8>> = (0..n).map(|_| format!("{}", next() % 500).into_bytes()).collect();
            let refs: Vec<&[u8]> = lines.iter().map(|l| l.as_slice()).collect();
            let mut expected = lines.clone();
            expected.sort();
            assert_eq!(sorted(&refs, Options::default()), expected, "n = {n}");
            let mut by_number = lines.clone();
            by_number.sort_by_key(|l| (numeric_key(l), l.clone()));
            assert_eq!(sorted(&refs, Options { numeric: true, ..Options::default() }), by_number, "numeric n = {n}");
            let mut dedup = expected.clone();
            dedup.dedup();
            assert_eq!(sorted(&refs, Options { unique: true, ..Options::default() }), dedup, "unique n = {n}");
        }
    }

    #[test]
    fn limits_are_errors_at_the_exact_boundary() {
        let mut b = Box::new(SortBuf::new());
        for _ in 0..SORT_LINES {
            b.add(b"").unwrap();
        }
        assert_eq!(b.add(b""), Err(SortError::TooManyLines)); // one more line than allowed
        assert_eq!(b.count(), SORT_LINES);
        b.clear();
        assert_eq!(b.count(), 0);
        let chunk = [b'x'; 1000];
        let mut total = 0;
        while total + 1000 <= SORT_BYTES {
            b.add(&chunk).unwrap();
            total += 1000;
        }
        let rest = SORT_BYTES - total;
        assert_eq!(b.add(&vec![b'y'; rest]), Ok(())); // exactly full
        assert_eq!(b.add(b"z"), Err(SortError::TooBig)); // one byte too many
        assert_eq!(b.add(b""), Ok(())); // an empty line still fits in bytes (lines permitting)
        // the buffer is still sorted correctly after the refusal
        b.sort(Options::default());
        let mut n = 0;
        b.for_each(Options::default(), |_| n += 1);
        assert_eq!(n, b.count());
    }

    #[test]
    fn reuse_after_clear() {
        let mut b = Box::new(SortBuf::new());
        b.add(b"z").unwrap();
        b.add(b"a").unwrap();
        b.sort(Options::default());
        b.clear();
        b.add(b"m").unwrap();
        b.sort(Options::default());
        let mut out = Vec::new();
        b.for_each(Options::default(), |l| out.push(l.to_vec()));
        assert_eq!(out, v(&["m"]));
    }
}
