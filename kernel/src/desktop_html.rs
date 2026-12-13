//! Validate the untrusted ivweb reply before adding it to the preview surface.
extern crate alloc;
use alloc::{string::String, vec::Vec};
pub(crate) fn accepts(name: &str, data: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
        && !data.contains('\0')
}

#[derive(Clone, Copy)]
pub(crate) struct Style {
    pub(crate) fg: u32,
    pub(crate) bg: u32,
    pub(crate) flags: u8,
}
const HEADING: u8 = 1;
const CENTER: u8 = 2;
const RIGHT: u8 = 4;
#[cfg(not(test))]
fn font(flags: u8) -> super::Font {
    if flags & HEADING != 0 {
        super::Font::Heading
    } else {
        super::Font::Body
    }
}

pub(crate) fn unpack(row: &str) -> Option<(Style, &str)> {
    let raw = row.strip_prefix('\x1f')?;
    let h = raw.get(..13)?;
    let mut value = 0u64;
    for ch in h.bytes() {
        if !(b'A'..=b'P').contains(&ch) {
            return None;
        }
        value = value << 4 | u64::from(ch - b'A');
    }
    Some((
        Style {
            flags: (value >> 48) as u8,
            fg: value as u32 & 0xffffff,
            bg: (value >> 24) as u32 & 0xffffff,
        },
        &raw[13..],
    ))
}

#[cfg(not(test))]
pub(super) fn paint(c: &super::Canvas, index: usize, row: &str) -> bool {
    let Some((style, text)) = unpack(row) else {
        return false;
    };
    let y = 114 + index * 30;
    let font = font(style.flags);
    let atlas = font.atlas(c.scale);
    let width = text
        .chars()
        .map(|ch| atlas.glyph(ch).advance)
        .sum::<usize>()
        .div_ceil(c.scale);
    let gap = 510usize.saturating_sub(width);
    let dx = if style.flags & CENTER != 0 {
        gap / 2
    } else if style.flags & RIGHT != 0 {
        gap
    } else {
        0
    };
    c.fill(super::Rect::new(133, y, 534, 30), style.bg);
    c.text(145 + dx, y + 22, text.chars(), font, 655, style.fg);
    true
}

/// A row contains a marker, 13 palette/flags nibbles and at most 172 text bytes.
/// The final LF is mandatory so a short read cannot turn into a valid last row.
pub(crate) fn validate(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() > 48 * 1024 || (!bytes.is_empty() && !bytes.ends_with(b"\n")) {
        return None;
    }
    let mut rows = Vec::new();
    for row in core::str::from_utf8(bytes).ok()?.split_terminator('\n') {
        if rows.len() >= 256 || row.len() > 186 {
            return None;
        }
        let (style, text) = unpack(row)?;
        if style.flags & !(HEADING | CENTER | RIGHT) != 0
            || style.flags & (CENTER | RIGHT) == (CENTER | RIGHT)
            || text.is_empty()
            || text.chars().any(char::is_control)
        {
            return None;
        }
        rows.push(row.into());
    }
    Some(rows)
}
#[cfg(test)]
#[test]
fn reject_invalid_replies() {
    let good = "\x1fAAAAAAAAAAAAAok\n";
    assert!(validate(good.as_bytes()).is_some());
    for item in [
        "bad\n",
        "\x1fPAAAAAAAAAAAAx\n",
        "\x1fAAAAAAAAAAAAA\0x\n",
        good.trim_end(),
    ] {
        assert!(validate(item.as_bytes()).is_none());
    }
    assert!(validate(good.repeat(257).as_bytes()).is_none());
    assert!(validate(&[0xff, 10]).is_none());
    assert!(validate(&[0; 49153]).is_none());
}
