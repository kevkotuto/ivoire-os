//! What `head`, `tail`, `uniq`, `cut` and `tr` compute, as pure functions over fixed buffers (no allocation). Nothing here ever
//! truncates silently: a limit that is exceeded is an error value the program reports.
#![allow(dead_code)]

/// A decimal number made only of digits (at least one) that fits in a `u32`; anything else is `None`.
pub fn parse_count(word: &[u8]) -> Option<u32> {
    if word.is_empty() {
        return None;
    }
    let mut value: u32 = 0;
    for &byte in word {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

/// The digits of `value` at the start of `out`; returns how many.
pub fn put_decimal(mut value: u64, out: &mut [u8; 20]) -> usize {
    let mut at = 20;
    loop {
        at -= 1;
        out[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    out.copy_within(at.., 0);
    20 - at
}

/// `uniq -c` prefix: the count right-aligned on 7 columns, then a space (a count of 10 million or more simply widens it).
pub fn put_count_prefix(count: u64, out: &mut [u8; 32]) -> usize {
    let mut digits = [0u8; 20];
    let len = put_decimal(count, &mut digits);
    let pad = 7usize.saturating_sub(len);
    out[..pad].fill(b' ');
    out[pad..pad + len].copy_from_slice(&digits[..len]);
    out[pad + len] = b' ';
    pad + len + 1
}

// ---------------------------------------------------------------- tail

pub const TAIL_LINES: usize = 256;
pub const TAIL_BYTES: usize = 16384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailError {
    /// More lines were asked for than `TAIL_LINES`.
    TooMany,
    /// The last lines asked for do not fit in `TAIL_BYTES`.
    TooBig,
}

/// The last `keep` lines seen so far. The oldest line leaves only when the buffer already holds `keep` lines.
pub struct TailBuf {
    keep: usize,
    data: [u8; TAIL_BYTES],
    used: usize,
    lens: [u16; TAIL_LINES],
    first: usize,
    count: usize,
}

impl TailBuf {
    pub fn new(keep: u32) -> Result<TailBuf, TailError> {
        if keep as usize > TAIL_LINES {
            return Err(TailError::TooMany);
        }
        Ok(TailBuf { keep: keep as usize, data: [0; TAIL_BYTES], used: 0, lens: [0; TAIL_LINES], first: 0, count: 0 })
    }

    pub fn clear(&mut self) {
        self.used = 0;
        self.first = 0;
        self.count = 0;
    }

    pub fn push(&mut self, line: &[u8]) -> Result<(), TailError> {
        if self.keep == 0 {
            return Ok(());
        }
        if self.count == self.keep {
            let oldest = self.lens[self.first] as usize;
            self.data.copy_within(oldest..self.used, 0);
            self.used -= oldest;
            self.first = (self.first + 1) % TAIL_LINES;
            self.count -= 1;
        }
        if self.used + line.len() > TAIL_BYTES {
            return Err(TailError::TooBig);
        }
        self.data[self.used..self.used + line.len()].copy_from_slice(line);
        self.used += line.len();
        self.lens[(self.first + self.count) % TAIL_LINES] = line.len() as u16;
        self.count += 1;
        Ok(())
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// The kept lines, oldest first.
    pub fn for_each(&self, mut each: impl FnMut(&[u8])) {
        let mut at = 0;
        for i in 0..self.count {
            let len = self.lens[(self.first + i) % TAIL_LINES] as usize;
            each(&self.data[at..at + len]);
            at += len;
        }
    }
}

// ---------------------------------------------------------------- uniq

pub const UNIQ_LINE_MAX: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UniqError {
    TooLong,
}

/// Groups of adjacent equal lines: `emit(line, how many)` is called when a group ends.
pub struct Uniq {
    previous: [u8; UNIQ_LINE_MAX],
    len: usize,
    count: u64,
    have: bool,
}

impl Uniq {
    pub fn new() -> Uniq {
        Uniq { previous: [0; UNIQ_LINE_MAX], len: 0, count: 0, have: false }
    }

    pub fn feed(&mut self, line: &[u8], mut emit: impl FnMut(&[u8], u64)) -> Result<(), UniqError> {
        if line.len() > UNIQ_LINE_MAX {
            return Err(UniqError::TooLong);
        }
        if self.have && &self.previous[..self.len] == line {
            self.count += 1;
            return Ok(());
        }
        if self.have {
            emit(&self.previous[..self.len], self.count);
        }
        self.previous[..line.len()].copy_from_slice(line);
        self.len = line.len();
        self.count = 1;
        self.have = true;
        Ok(())
    }

    pub fn finish(&mut self, mut emit: impl FnMut(&[u8], u64)) {
        if self.have {
            emit(&self.previous[..self.len], self.count);
            self.have = false;
        }
    }
}

// ---------------------------------------------------------------- cut

pub const MAX_RANGES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListError {
    Empty,
    Syntax,
    /// Positions start at 1.
    Zero,
    Backwards,
    TooMany,
}

/// A list such as `1,3-5,7-` of 1-based positions.
#[derive(Clone, Copy, Debug)]
pub struct Ranges {
    low: [u32; MAX_RANGES],
    high: [u32; MAX_RANGES],
    count: usize,
}

impl Ranges {
    pub fn parse(list: &[u8]) -> Result<Ranges, ListError> {
        if list.is_empty() {
            return Err(ListError::Empty);
        }
        let mut ranges = Ranges { low: [0; MAX_RANGES], high: [0; MAX_RANGES], count: 0 };
        for item in list.split(|&b| b == b',') {
            if ranges.count == MAX_RANGES {
                return Err(ListError::TooMany);
            }
            let (low, high) = match item.iter().position(|&b| b == b'-') {
                None => {
                    let n = parse_count(item).ok_or(ListError::Syntax)?;
                    (n, n)
                }
                Some(at) => {
                    let (left, right) = (&item[..at], &item[at + 1..]);
                    if left.is_empty() && right.is_empty() {
                        return Err(ListError::Syntax);
                    }
                    let low = if left.is_empty() { 1 } else { parse_count(left).ok_or(ListError::Syntax)? };
                    let high = if right.is_empty() { u32::MAX } else { parse_count(right).ok_or(ListError::Syntax)? };
                    (low, high)
                }
            };
            if low == 0 || high == 0 {
                return Err(ListError::Zero);
            }
            if low > high {
                return Err(ListError::Backwards);
            }
            ranges.low[ranges.count] = low;
            ranges.high[ranges.count] = high;
            ranges.count += 1;
        }
        Ok(ranges)
    }

    pub fn contains(&self, position: u32) -> bool {
        (0..self.count).any(|i| self.low[i] <= position && position <= self.high[i])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutMode {
    Bytes,
    /// UTF-8 characters: a byte `10xxxxxx` continues the character before it.
    Chars,
    /// Fields separated by this byte.
    Fields(u8),
}

/// The selected part of `line` written to `out` (which must be at least as long as `line`: the result never is longer).
/// With `Fields`, a line without the delimiter is copied whole, or skipped (`None`) when `only_delimited`.
pub fn cut_line(mode: CutMode, ranges: &Ranges, only_delimited: bool, line: &[u8], out: &mut [u8]) -> Option<usize> {
    assert!(out.len() >= line.len());
    let mut n = 0;
    match mode {
        CutMode::Bytes => {
            for (i, &b) in line.iter().enumerate() {
                if ranges.contains(i as u32 + 1) {
                    out[n] = b;
                    n += 1;
                }
            }
        }
        CutMode::Chars => {
            let mut index = 0u32;
            for &b in line {
                if b & 0xC0 != 0x80 {
                    index += 1;
                }
                if ranges.contains(index) {
                    out[n] = b;
                    n += 1;
                }
            }
        }
        CutMode::Fields(delimiter) => {
            if !line.contains(&delimiter) {
                if only_delimited {
                    return None;
                }
                out[..line.len()].copy_from_slice(line);
                return Some(line.len());
            }
            let mut wrote = false;
            for (i, field) in line.split(|&b| b == delimiter).enumerate() {
                if ranges.contains(i as u32 + 1) {
                    if wrote {
                        out[n] = delimiter;
                        n += 1;
                    }
                    out[n..n + field.len()].copy_from_slice(field);
                    n += field.len();
                    wrote = true;
                }
            }
        }
    }
    Some(n)
}

// ---------------------------------------------------------------- tr

pub const SET_MAX: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrError {
    /// A set with no character.
    EmptySet,
    /// `z-a`.
    BadRange,
    /// A backslash followed by nothing, or by a letter that means nothing.
    BadEscape,
    /// A set that expands to more than `SET_MAX` characters.
    SetTooLong,
    /// Translation needs a second set.
    MissingSet,
    /// A second set where none is wanted (`-d` alone).
    ExtraSet,
}

fn escape(set: &[u8], at: usize) -> Result<(u8, usize), TrError> {
    // `set[at]` is the backslash: returns the byte and the position after the escape
    match set.get(at + 1) {
        None => Err(TrError::BadEscape),
        Some(b'n') => Ok((b'\n', at + 2)),
        Some(b't') => Ok((b'\t', at + 2)),
        Some(b'r') => Ok((b'\r', at + 2)),
        Some(b'\\') => Ok((b'\\', at + 2)),
        Some(b'-') => Ok((b'-', at + 2)),
        Some(d) if (b'0'..=b'7').contains(d) => {
            let digits = &set[at + 1..(at + 4).min(set.len())];
            let used = digits.iter().take_while(|b| (b'0'..=b'7').contains(b)).count();
            let value = digits[..used].iter().fold(0u32, |n, &b| n * 8 + u32::from(b - b'0'));
            if value > 255 {
                return Err(TrError::BadEscape);
            }
            Ok((value as u8, at + 1 + used))
        }
        Some(_) => Err(TrError::BadEscape),
    }
}

/// Expands `a-z` ranges and the escapes `\n \t \r \\ \- \NNN` (octal, one to three digits) into `out`; returns the length.
pub fn expand(set: &[u8], out: &mut [u8; SET_MAX]) -> Result<usize, TrError> {
    let mut n = 0;
    let mut at = 0;
    while at < set.len() {
        let (first, next) = if set[at] == b'\\' { escape(set, at)? } else { (set[at], at + 1) };
        at = next;
        // a range: `-` between two characters (a `-` first or last is itself)
        if at + 1 < set.len() && set[at] == b'-' {
            let (last, after) = if set[at + 1] == b'\\' { escape(set, at + 1)? } else { (set[at + 1], at + 2) };
            if last < first {
                return Err(TrError::BadRange);
            }
            for b in first..=last {
                if n == SET_MAX {
                    return Err(TrError::SetTooLong);
                }
                out[n] = b;
                n += 1;
            }
            at = after;
        } else {
            if n == SET_MAX {
                return Err(TrError::SetTooLong);
            }
            out[n] = first;
            n += 1;
        }
    }
    if n == 0 {
        return Err(TrError::EmptySet);
    }
    Ok(n)
}

/// `tr [-d] [-s] SET1 [SET2]` as a byte filter.
pub struct Tr {
    map: [u8; 256],
    delete: [bool; 256],
    squeeze: [bool; 256],
    last: Option<u8>,
}

impl Tr {
    pub fn new(delete: bool, squeeze: bool, set1: &[u8], set2: Option<&[u8]>) -> Result<Tr, TrError> {
        let (mut a, mut b) = ([0u8; SET_MAX], [0u8; SET_MAX]);
        let alen = expand(set1, &mut a)?;
        let blen = match set2 {
            Some(set) => expand(set, &mut b)?,
            None => 0,
        };
        let mut tr = Tr { map: [0; 256], delete: [false; 256], squeeze: [false; 256], last: None };
        for (i, slot) in tr.map.iter_mut().enumerate() {
            *slot = i as u8;
        }
        if delete {
            if set2.is_some() && !squeeze {
                return Err(TrError::ExtraSet);
            }
            for &c in &a[..alen] {
                tr.delete[c as usize] = true;
            }
        } else if set2.is_some() {
            for (i, &c) in a[..alen].iter().enumerate() {
                tr.map[c as usize] = b[i.min(blen - 1)]; // a short SET2 repeats its last character
            }
        } else if !squeeze {
            return Err(TrError::MissingSet);
        }
        let (squeezed, squeezed_len) = if set2.is_some() { (&b, blen) } else { (&a, alen) };
        if squeeze {
            for &c in &squeezed[..squeezed_len] {
                tr.squeeze[c as usize] = true;
            }
        }
        Ok(tr)
    }

    /// The output for one input byte, if any.
    pub fn step(&mut self, byte: u8) -> Option<u8> {
        if self.delete[byte as usize] {
            return None;
        }
        let out = self.map[byte as usize];
        if self.squeeze[out as usize] && self.last == Some(out) {
            return None;
        }
        self.last = Some(out);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_plain_digits() {
        assert_eq!(parse_count(b"0"), Some(0));
        assert_eq!(parse_count(b"10"), Some(10));
        assert_eq!(parse_count(b"4294967295"), Some(u32::MAX));
        assert_eq!(parse_count(b"4294967296"), None); // overflow is refused, not wrapped
        assert_eq!(parse_count(b""), None);
        assert_eq!(parse_count(b"-1"), None);
        assert_eq!(parse_count(b"+1"), None);
        assert_eq!(parse_count(b"1x"), None);
        assert_eq!(parse_count(b"99999999999999999999"), None);
    }

    #[test]
    fn decimal_and_count_prefix() {
        let mut d = [0u8; 20];
        let n = put_decimal(0, &mut d);
        assert_eq!(&d[..n], b"0");
        let n = put_decimal(1234567890123, &mut d);
        assert_eq!(&d[..n], b"1234567890123");
        let n = put_decimal(u64::MAX, &mut d);
        assert_eq!(&d[..n], b"18446744073709551615");
        let mut p = [0u8; 32];
        let n = put_count_prefix(3, &mut p);
        assert_eq!(&p[..n], b"      3 ");
        let n = put_count_prefix(1234567, &mut p);
        assert_eq!(&p[..n], b"1234567 ");
        let n = put_count_prefix(12345678, &mut p);
        assert_eq!(&p[..n], b"12345678 ");
    }

    fn tail(keep: u32, lines: &[&[u8]]) -> Result<std::vec::Vec<std::vec::Vec<u8>>, TailError> {
        let mut t = TailBuf::new(keep)?;
        for line in lines {
            t.push(line)?;
        }
        let mut out = std::vec::Vec::new();
        t.for_each(|l| out.push(l.to_vec()));
        Ok(out)
    }

    #[test]
    fn tail_keeps_the_last_lines_in_order() {
        let input: [&[u8]; 5] = [b"a", b"bb", b"", b"dddd", b"e"];
        assert_eq!(tail(2, &input).unwrap(), [b"dddd".to_vec(), b"e".to_vec()]);
        assert_eq!(tail(3, &input).unwrap(), [b"".to_vec(), b"dddd".to_vec(), b"e".to_vec()]); // an empty line counts
        assert_eq!(tail(5, &input).unwrap().len(), 5);
        assert_eq!(tail(9, &input).unwrap().len(), 5); // fewer lines than asked: all of them
        assert_eq!(tail(0, &input).unwrap().len(), 0);
        assert_eq!(tail(1, &[]).unwrap().len(), 0);
    }

    #[test]
    fn tail_ring_wraps_many_times() {
        let mut t = TailBuf::new(3).unwrap();
        for i in 0..1000u32 {
            t.push(format!("line {i}").as_bytes()).unwrap();
        }
        let mut out = std::vec::Vec::new();
        t.for_each(|l| out.push(String::from_utf8(l.to_vec()).unwrap()));
        assert_eq!(out, ["line 997", "line 998", "line 999"]);
        assert_eq!(t.count(), 3);
        t.clear();
        assert_eq!(t.count(), 0);
        t.push(b"x").unwrap();
        let mut out = std::vec::Vec::new();
        t.for_each(|l| out.push(l.to_vec()));
        assert_eq!(out, [b"x".to_vec()]);
    }

    #[test]
    fn tail_limits_are_errors() {
        assert_eq!(TailBuf::new(TAIL_LINES as u32).map(|_| ()), Ok(()));
        assert_eq!(TailBuf::new(TAIL_LINES as u32 + 1).map(|_| ()), Err(TailError::TooMany));
        // lines that cannot all be kept: an error, never a shorter answer
        let big = [b'x'; 1000];
        let mut t = TailBuf::new(100).unwrap();
        let mut failed = false;
        for _ in 0..100 {
            if t.push(&big) == Err(TailError::TooBig) {
                failed = true;
                break;
            }
        }
        assert!(failed);
        // old lines that must leave anyway make room: a long run through a one-line tail never fails
        let mut t = TailBuf::new(1).unwrap();
        for _ in 0..50 {
            t.push(&big).unwrap();
        }
        // exactly the capacity
        let mut t = TailBuf::new(2).unwrap();
        let half = [b'z'; TAIL_BYTES / 2];
        assert_eq!(t.push(&half), Ok(()));
        assert_eq!(t.push(&half), Ok(()));
        assert_eq!(t.push(b"q"), Ok(())); // the oldest leaves, then it fits
        let mut t = TailBuf::new(3).unwrap();
        t.push(&half).unwrap();
        t.push(&half).unwrap();
        assert_eq!(t.push(b"q"), Err(TailError::TooBig)); // three lines wanted, one byte too many
    }

    #[test]
    fn uniq_groups_adjacent_lines_only() {
        let mut u = Uniq::new();
        let mut groups: std::vec::Vec<(std::vec::Vec<u8>, u64)> = std::vec::Vec::new();
        for line in [&b"a"[..], b"a", b"b", b"a", b"a", b"a", b""] {
            u.feed(line, |l, c| groups.push((l.to_vec(), c))).unwrap();
        }
        u.finish(|l, c| groups.push((l.to_vec(), c)));
        assert_eq!(groups, [(b"a".to_vec(), 2), (b"b".to_vec(), 1), (b"a".to_vec(), 3), (b"".to_vec(), 1)]);
        // finish twice emits once
        u.finish(|_, _| panic!("emitted twice"));
        // a second run on the same object starts clean
        let mut groups = std::vec::Vec::new();
        u.feed(b"z", |l, c| groups.push((l.to_vec(), c))).unwrap();
        u.finish(|l, c| groups.push((l.to_vec(), c)));
        assert_eq!(groups, [(b"z".to_vec(), 1)]);
    }

    #[test]
    fn uniq_empty_input_and_long_lines() {
        let mut u = Uniq::new();
        u.finish(|_, _| panic!("nothing to emit"));
        let long = [b'x'; UNIQ_LINE_MAX];
        assert_eq!(u.feed(&long, |_, _| {}), Ok(()));
        assert_eq!(u.feed(&long, |_, _| panic!("same line")), Ok(()));
        let mut seen = 0;
        u.finish(|l, c| {
            assert_eq!((l.len(), c), (UNIQ_LINE_MAX, 2));
            seen += 1;
        });
        assert_eq!(seen, 1);
        assert_eq!(u.feed(&[b'x'; UNIQ_LINE_MAX + 1], |_, _| {}), Err(UniqError::TooLong));
    }

    #[test]
    fn uniq_lines_that_share_a_prefix_differ() {
        let mut u = Uniq::new();
        let mut n = 0;
        u.feed(b"abc", |_, _| n += 1).unwrap();
        u.feed(b"ab", |_, _| n += 1).unwrap();
        u.feed(b"abc", |_, _| n += 1).unwrap();
        assert_eq!(n, 2);
    }

    #[test]
    fn range_lists() {
        let r = Ranges::parse(b"1,3-5,8-").unwrap();
        let picked: std::vec::Vec<u32> = (1..=10).filter(|&i| r.contains(i)).collect();
        assert_eq!(picked, [1, 3, 4, 5, 8, 9, 10]);
        let upto2 = Ranges::parse(b"-2").unwrap();
        assert!(upto2.contains(1) && upto2.contains(2) && !upto2.contains(3));
        assert!(Ranges::parse(b"4294967295").unwrap().contains(u32::MAX));
        assert!(Ranges::parse(b"2-").unwrap().contains(u32::MAX));
        assert_eq!(Ranges::parse(b"").unwrap_err(), ListError::Empty);
        assert_eq!(Ranges::parse(b"0").unwrap_err(), ListError::Zero);
        assert_eq!(Ranges::parse(b"0-3").unwrap_err(), ListError::Zero);
        assert_eq!(Ranges::parse(b"5-3").unwrap_err(), ListError::Backwards);
        assert_eq!(Ranges::parse(b"a").unwrap_err(), ListError::Syntax);
        assert_eq!(Ranges::parse(b"-").unwrap_err(), ListError::Syntax);
        assert_eq!(Ranges::parse(b"1,,2").unwrap_err(), ListError::Syntax);
        assert_eq!(Ranges::parse(b"1,").unwrap_err(), ListError::Syntax);
        assert_eq!(Ranges::parse(b"1-2-3").unwrap_err(), ListError::Syntax);
        assert!(Ranges::parse(b"1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16").is_ok());
        assert_eq!(Ranges::parse(b"1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17").unwrap_err(), ListError::TooMany);
    }

    fn cut(mode: CutMode, list: &[u8], s: bool, line: &[u8]) -> Option<std::vec::Vec<u8>> {
        let ranges = Ranges::parse(list).unwrap();
        let mut out = vec![0u8; line.len()];
        cut_line(mode, &ranges, s, line, &mut out).map(|n| out[..n].to_vec())
    }

    #[test]
    fn cut_bytes_and_chars() {
        assert_eq!(cut(CutMode::Bytes, b"2-4", false, b"abcdef").unwrap(), b"bcd");
        assert_eq!(cut(CutMode::Bytes, b"1,6", false, b"abcdef").unwrap(), b"af");
        assert_eq!(cut(CutMode::Bytes, b"9", false, b"abc").unwrap(), b"");
        assert_eq!(cut(CutMode::Bytes, b"3-", false, b"abcdef").unwrap(), b"cdef");
        assert_eq!(cut(CutMode::Bytes, b"-2", false, b"abcdef").unwrap(), b"ab");
        assert_eq!(cut(CutMode::Bytes, b"1", false, b"").unwrap(), b"");
        // "é" is two bytes and one character
        let text = "aéb€c".as_bytes();
        assert_eq!(cut(CutMode::Chars, b"2", false, text).unwrap(), "é".as_bytes());
        assert_eq!(cut(CutMode::Chars, b"2-4", false, text).unwrap(), "éb€".as_bytes());
        assert_eq!(cut(CutMode::Chars, b"5", false, text).unwrap(), b"c");
        assert_eq!(cut(CutMode::Bytes, b"2", false, text).unwrap(), &"é".as_bytes()[..1]); // bytes cut inside the character
        // a stray continuation byte at the start belongs to no character
        assert_eq!(cut(CutMode::Chars, b"1", false, &[0x80, b'a']).unwrap(), b"a");
    }

    #[test]
    fn cut_fields() {
        let tab = CutMode::Fields(b'\t');
        assert_eq!(cut(tab, b"2", false, b"a\tb\tc").unwrap(), b"b");
        assert_eq!(cut(tab, b"1,3", false, b"a\tb\tc").unwrap(), b"a\tc");
        assert_eq!(cut(tab, b"3,1", false, b"a\tb\tc").unwrap(), b"a\tc"); // always in the order of the line
        assert_eq!(cut(tab, b"2-", false, b"a\tb\tc").unwrap(), b"b\tc");
        let colon = CutMode::Fields(b':');
        assert_eq!(cut(colon, b"2", false, b"a::c").unwrap(), b""); // an empty field
        assert_eq!(cut(colon, b"1,2", false, b"a::c").unwrap(), b"a:");
        assert_eq!(cut(colon, b"5", false, b"a:b").unwrap(), b""); // beyond the last field
        assert_eq!(cut(colon, b"1", false, b"abc").unwrap(), b"abc"); // no delimiter: the whole line
        assert!(cut(colon, b"1", true, b"abc").is_none()); // ...unless -s
        assert_eq!(cut(colon, b"1", true, b"a:b").unwrap(), b"a");
        assert_eq!(cut(colon, b"2", false, b":").unwrap(), b"");
        assert_eq!(cut(colon, b"1-2", false, b"::").unwrap(), b":");
    }

    #[test]
    fn cut_never_overflows_the_output() {
        // the result is never longer than the line, whatever the selection
        let line = b"a:b:c:d:e";
        for list in [&b"1-"[..], b"1,2,3,4,5", b"5,4,3,2,1", b"1-2,2-3,3-4"] {
            let ranges = Ranges::parse(list).unwrap();
            let mut out = vec![0u8; line.len()];
            let n = cut_line(CutMode::Fields(b':'), &ranges, false, line, &mut out).unwrap();
            assert!(n <= line.len());
        }
    }

    fn expanded(set: &[u8]) -> Result<std::vec::Vec<u8>, TrError> {
        let mut out = [0u8; SET_MAX];
        expand(set, &mut out).map(|n| out[..n].to_vec())
    }

    #[test]
    fn sets_expand() {
        assert_eq!(expanded(b"abc").unwrap(), b"abc");
        assert_eq!(expanded(b"a-e").unwrap(), b"abcde");
        assert_eq!(expanded(b"a-cx-z").unwrap(), b"abcxyz");
        assert_eq!(expanded(b"-a").unwrap(), b"-a"); // a leading dash is itself
        assert_eq!(expanded(b"a-").unwrap(), b"a-");
        assert_eq!(expanded(b"a\\-z").unwrap(), b"a-z");
        assert_eq!(expanded(b"\\n\\t\\\\").unwrap(), b"\n\t\\");
        assert_eq!(expanded(b"\\101\\60").unwrap(), b"A0");
        assert_eq!(expanded(b"\\0-\\3").unwrap(), [0, 1, 2, 3]);
        assert_eq!(expanded(b"\\377").unwrap(), [255]);
        assert_eq!(expanded(b"\\400").unwrap_err(), TrError::BadEscape);
        assert_eq!(expanded(b"\\q").unwrap_err(), TrError::BadEscape);
        assert_eq!(expanded(b"abc\\").unwrap_err(), TrError::BadEscape);
        assert_eq!(expanded(b"z-a").unwrap_err(), TrError::BadRange);
        assert_eq!(expanded(b"").unwrap_err(), TrError::EmptySet);
        assert_eq!(expanded(b"a-a").unwrap(), b"a");
    }

    #[test]
    fn set_size_limit_is_an_error() {
        assert_eq!(expanded(b"\\0-\\377").unwrap().len(), 256); // exactly the limit
        assert_eq!(expanded(b"\\0-\\377a").unwrap_err(), TrError::SetTooLong);
        assert_eq!(expanded(b"\\0-\\377\\0-\\377").unwrap_err(), TrError::SetTooLong);
    }

    fn run(tr: &mut Tr, input: &[u8]) -> std::vec::Vec<u8> {
        input.iter().filter_map(|&b| tr.step(b)).collect()
    }

    #[test]
    fn tr_translates() {
        let mut t = Tr::new(false, false, b"a-c", Some(b"A-C")).unwrap();
        assert_eq!(run(&mut t, b"abcabcd"), b"ABCABCd");
        let mut t = Tr::new(false, false, b"abc", Some(b"x")).unwrap(); // short SET2 repeats its last character
        assert_eq!(run(&mut t, b"abcd"), b"xxxd");
        let mut t = Tr::new(false, false, b"abcd", Some(b"xy")).unwrap(); // not cycled: the last byte, not "xyxy"
        assert_eq!(run(&mut t, b"abcd"), b"xyyy");
        let mut t = Tr::new(false, false, b"ab", Some(b"xyz")).unwrap(); // long SET2: the rest is ignored
        assert_eq!(run(&mut t, b"abz"), b"xyz");
        let mut t = Tr::new(false, false, b"aa", Some(b"xy")).unwrap(); // the later pair wins
        assert_eq!(run(&mut t, b"a"), b"y");
        let mut t = Tr::new(false, false, b"\\n", Some(b" ")).unwrap();
        assert_eq!(run(&mut t, b"a\nb\n"), b"a b ");
        let mut t = Tr::new(false, false, b"a-z", Some(b"A-Z")).unwrap();
        assert_eq!(run(&mut t, &[0, 255, b'q']), [0, 255, b'Q']); // binary bytes pass
    }

    #[test]
    fn tr_deletes() {
        let mut t = Tr::new(true, false, b"aeiou", None).unwrap();
        assert_eq!(run(&mut t, b"education"), b"dctn");
        let mut t = Tr::new(true, false, b"\\n", None).unwrap();
        assert_eq!(run(&mut t, b"a\nb\n"), b"ab");
    }

    #[test]
    fn tr_squeezes() {
        let mut t = Tr::new(false, true, b" ", None).unwrap();
        assert_eq!(run(&mut t, b"a   b  c"), b"a b c");
        let mut t = Tr::new(false, true, b"ab", None).unwrap();
        assert_eq!(run(&mut t, b"aabbaab"), b"abab");
        assert_eq!(run(&mut t, b"cc"), b"cc"); // not in the set
        // the state carries over chunks: a run split in two is still one run
        let mut t = Tr::new(false, true, b" ", None).unwrap();
        let mut out = run(&mut t, b"a  ");
        out.extend(run(&mut t, b"  b"));
        assert_eq!(out, b"a b");
        // translate and squeeze: the squeeze set is SET2
        let mut t = Tr::new(false, true, b"a-z", Some(b"x")).unwrap();
        assert_eq!(run(&mut t, b"abc d"), b"x x");
        // delete and squeeze: squeeze SET2 after deleting SET1
        let mut t = Tr::new(true, true, b"0-9", Some(b"-")).unwrap();
        assert_eq!(run(&mut t, b"1--2--3"), b"-");
    }

    #[test]
    fn tr_argument_errors() {
        assert_eq!(Tr::new(false, false, b"a", None).err(), Some(TrError::MissingSet));
        assert_eq!(Tr::new(true, false, b"a", Some(b"b")).err(), Some(TrError::ExtraSet));
        assert_eq!(Tr::new(false, false, b"", Some(b"b")).err(), Some(TrError::EmptySet));
        assert_eq!(Tr::new(false, false, b"a", Some(b"")).err(), Some(TrError::EmptySet));
        assert_eq!(Tr::new(false, false, b"z-a", Some(b"b")).err(), Some(TrError::BadRange));
    }
}
