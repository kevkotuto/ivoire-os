//! Bounded, passive HTML reader for local previews. No scripts, URLs, images,
//! imports, font downloads, event handlers or external stylesheets are loaded.
//! Only simple block typography is supported. The preview's scrollback stores
//! one style per line, including a private prefix stripped from ordinary text.
extern crate alloc;
use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy)]
struct Style {
    fg: u32,
    bg: u32,
    flags: u8,
}
const HEADING: u8 = 1;
const CENTER: u8 = 2;
const RIGHT: u8 = 4;
const HIDDEN: u8 = 8;
const BASE: Style = Style {
    fg: 0x232522,
    bg: 0xfbfaf7,
    flags: 0,
};

fn color(value: &str) -> Option<u32> {
    match value {
        "white" => Some(0xffffff),
        "black" => Some(0),
        _ => {
            let hex = value.strip_prefix('#')?;
            if !hex.bytes().all(|v| v.is_ascii_hexdigit()) {
                return None;
            }
            let c = u32::from_str_radix(hex, 16).ok()?;
            match hex.len() {
                3 => Some(((c & 0xf00) << 8 | (c & 0xf0) << 4 | (c & 15)) * 17),
                6 => Some(c),
                _ => None,
            }
        }
    }
}

fn apply(style: &mut Style, css: &str) {
    for decl in css.split(';') {
        let Some((key, value)) = decl.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "color" => style.fg = color(value).unwrap_or(style.fg),
            "background-color" | "background" => style.bg = color(value).unwrap_or(style.bg),
            "text-align" => {
                style.flags = style.flags & !(RIGHT | CENTER)
                    | match value {
                        "center" => CENTER,
                        "right" => RIGHT,
                        _ => 0,
                    }
            }
            "font-weight" if matches!(value, "bold" | "700" | "800" | "900") => {
                style.flags |= HEADING
            }
            "display" if value == "none" => style.flags |= HIDDEN,
            _ => {}
        }
    }
}

fn attrs(mut raw: &str) -> (&str, &str, &str) {
    let mut out = ("", "", "");
    while !raw.is_empty() {
        raw = raw.trim_start();
        let i = raw
            .find(|c: char| c == '=' || c.is_ascii_whitespace())
            .unwrap_or(raw.len());
        let key = &raw[..i];
        raw = raw[i..].trim_start();
        let Some(rest) = raw.strip_prefix('=') else {
            continue;
        };
        raw = rest.trim_start();
        let value;
        if let Some(&q @ (b'"' | b'\'')) = raw.as_bytes().first() {
            let Some((v, r)) = raw[1..].split_once(q as char) else {
                break;
            };
            value = v;
            raw = r;
        } else {
            let i = raw.find(char::is_whitespace).unwrap_or(raw.len());
            value = &raw[..i];
            raw = &raw[i..];
        }
        if key.eq_ignore_ascii_case("id") {
            out.0 = value
        } else if key.eq_ignore_ascii_case("class") {
            out.1 = value
        } else if key.eq_ignore_ascii_case("style") {
            out.2 = value
        }
    }
    out
}

fn style_for(mut style: Style, name: &str, raw: &str, rules: &[(&str, &str)]) -> Style {
    let (id, classes, inline) = attrs(raw);
    if matches!(name, "h1" | "h2" | "h3") {
        style.flags |= HEADING
    }
    if matches!(
        name,
        "head" | "title" | "template" | "iframe" | "object" | "svg"
    ) {
        style.flags |= HIDDEN
    }
    // Type, class and id rules, then inline properties. Unsupported selectors are ignored.
    for rank in 0..3 {
        for &(selector, css) in rules {
            let yes = match rank {
                0 => selector.eq_ignore_ascii_case(name),
                1 => selector
                    .strip_prefix('.')
                    .is_some_and(|c| classes.split_ascii_whitespace().any(|k| c == k)),
                _ => !id.is_empty() && selector.strip_prefix('#') == Some(id),
            };
            if yes {
                apply(&mut style, css);
            }
        }
    }
    apply(&mut style, inline);
    style
}

fn entity(key: &str) -> Option<char> {
    Some(match key {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        _ => {
            let digits = key.strip_prefix('#')?;
            let v = if let Some(hex) = digits.strip_prefix('x') {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                digits.parse().ok()?
            };
            char::from_u32(v)?
        }
    })
}

fn append(line: &mut String, mut text: &str) {
    while let Some(mut ch) = text.chars().next() {
        text = &text[ch.len_utf8()..];
        if ch == '&'
            && let Some((key, rest)) = text.split_once(';')
            && key.len() <= 10
            && let Some(decoded) = entity(key)
        {
            ch = decoded;
            text = rest;
        }
        if ch.is_whitespace() {
            if !line.is_empty() && !line.ends_with(' ') {
                line.push(' ');
            }
        } else if !ch.is_control() {
            line.push(ch);
        }
    }
}

// Keep only the compact advance tables. No raster pixels are linked into ivweb.
// Match the 11-byte records generated by tools/build_desktop_font.py.
const fn widths(a: &[u8], b: &[u8]) -> [u8; 256] {
    let mut widths = [0u8; 256];
    let mut scale = 1;
    while scale <= 2 {
        let bytes = if scale == 1 { a } else { b };
        let count = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        let mut index = 0;
        while index < count {
            let at = 2 + 11 * index;
            let ch = u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize;
            let advance = bytes[at + 10].div_ceil(scale);
            if ch < 256 && widths[ch] < advance {
                widths[ch] = advance;
            }
            index += 1;
        }
        scale += 1;
    }
    widths
}
const BODY_WIDTHS: [u8; 256] = widths(
    include_bytes!("../../kernel/assets/desktop-font/body-1x.bin"),
    include_bytes!("../../kernel/assets/desktop-font/body-2x.bin"),
);
const HEAD_WIDTHS: [u8; 256] = widths(
    include_bytes!("../../kernel/assets/desktop-font/heading-1x.bin"),
    include_bytes!("../../kernel/assets/desktop-font/heading-2x.bin"),
);
fn flush(rows: &mut Vec<String>, text: &mut String, style: Style) {
    let mut rest = text.trim();
    let widths = if style.flags & HEADING != 0 {
        &HEAD_WIDTHS
    } else {
        &BODY_WIDTHS
    };
    while !rest.is_empty() && rows.len() < 256 {
        let mut width = 0;
        let mut n = 0;
        let mut boundary = 0;
        for (i, ch) in rest.char_indices() {
            let advance = widths
                .get(ch as usize)
                .copied()
                .filter(|n| *n != 0)
                .unwrap_or(26) as usize;
            if ch == ' ' {
                boundary = i
            }
            if (width + advance > 505 || i + ch.len_utf8() > 172) && i > 0 {
                if boundary != 0 {
                    n = boundary;
                }
                break;
            }
            width += advance;
            n = i + ch.len_utf8();
        }
        // The shell's cache stores 192 UTF-8 bytes per row.
        let mut line = String::with_capacity(n + 14);
        line.push('\x1f');
        let packed = ((style.flags as u64) << 48) | ((style.bg as u64) << 24) | style.fg as u64;
        for i in (0..13).rev() {
            line.push((b'A' + ((packed >> (4 * i)) & 15) as u8) as char);
        }
        line.push_str(rest[..n].trim_end());
        rows.push(line);
        rest = rest[n..].trim_start();
    }
    text.clear();
}

pub(crate) fn render(source: &str) -> Vec<String> {
    let mut rows = Vec::new();
    let mut rules = Vec::new();
    let mut stack: Vec<(String, Style, bool)> = Vec::new();
    let mut line = String::new();
    let mut raw = &source[..source.floor_char_boundary(4096)];
    while !raw.is_empty() && rows.len() < 256 {
        let style = stack.last().map_or(BASE, |t| t.1);
        let Some((text, tail)) = raw.split_once('<') else {
            if style.flags & HIDDEN == 0 {
                append(&mut line, raw);
            }
            break;
        };
        if style.flags & HIDDEN == 0 {
            append(&mut line, text);
        }
        if let Some(comment) = tail.strip_prefix("!--") {
            raw = comment.split_once("-->").map_or("", |p| p.1);
            continue;
        }
        let mut quote = None;
        let Some(end) = tail.find(|ch: char| {
            if quote == Some(ch) {
                quote = None;
            } else if quote.is_none() && matches!(ch, '\'' | '"') {
                quote = Some(ch);
            }
            ch == '>' && quote.is_none()
        }) else {
            break;
        };
        let tag = tail[..end].trim();
        raw = &tail[end + 1..];
        if tag.is_empty() || tag.starts_with(['!', '?']) {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            if let Some(i) = stack
                .iter()
                .rposition(|t| t.0.eq_ignore_ascii_case(name.trim()))
            {
                if stack[i..].iter().any(|t| t.2) {
                    flush(&mut rows, &mut line, style);
                }
                stack.truncate(i);
            }
            continue;
        }
        let name = tag
            .split([' ', '/', '\t', '\n', '\r'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = name.as_str();
        if matches!(name, "script" | "style") {
            let close: &[u8] = if name == "style" {
                b"</style>"
            } else {
                b"</script>"
            };
            let Some(pos) = raw
                .as_bytes()
                .windows(close.len())
                .position(|p| p.eq_ignore_ascii_case(close))
            else {
                break;
            };
            if name == "style" {
                for rule in raw[..pos].split('}') {
                    if let Some((selectors, css)) = rule.split_once('{') {
                        for sel in selectors.split(',') {
                            if rules.len() < 32 {
                                rules.push((sel.trim(), css));
                            }
                        }
                    }
                }
            }
            raw = raw[pos..].split_once('>').map_or("", |p| p.1);
            continue;
        }
        let block = matches!(
            name,
            "p" | "div"
                | "section"
                | "article"
                | "main"
                | "h1"
                | "h2"
                | "h3"
                | "li"
                | "br"
                | "header"
                | "footer"
                | "aside"
                | "nav"
                | "blockquote"
                | "tr"
                | "pre"
                | "body"
                | "hr"
        );
        if block {
            flush(&mut rows, &mut line, style);
        }
        if tag.ends_with('/')
            || matches!(
                name,
                "br" | "hr" | "link" | "img" | "input" | "meta" | "source" | "wbr" | "base"
            )
        {
            continue;
        }
        if stack.len() >= 32 {
            break;
        }
        let child = style_for(style, name, &tag[name.len()..], &rules);
        if name == "li" && child.flags & HIDDEN == 0 {
            line.push_str("• ");
        }
        stack.push((name.into(), child, block));
    }
    flush(&mut rows, &mut line, stack.last().map_or(BASE, |t| t.1));
    rows
}

#[cfg(test)]
#[path = "../../kernel/src/desktop_html.rs"]
mod decoder;
#[cfg(test)]
mod tests {
    use super::decoder::accepts;
    use super::decoder::unpack;
    use super::*;

    #[test]
    fn accepts_only_text_html_files() {
        assert!(accepts("04-Page.HTML", "bonjour"));
        assert!(accepts("page.htm", "bonjour"));
        assert!(!accepts("bonjour.js", "<p>Text</p>"));
        assert!(!accepts("page.html", "a\0b"));
    }

    #[test]
    fn block_typography_and_css_precedence() {
        let rows = render(
            r#"<html><head><title>Invisible</title><style>
            #hero {color:#345678} .bright {color:#abc; text-align:center}
            h1 {color:black} p {color:white}
            </style></head><body style="background:#123">
            <h1 id=hero class="first bright">Bienvenue &amp; bonjour</h1>
            <p style='color:#789'>Côte d&#39;Ivoire</p>
            <li>Un</li></body></html>"#,
        );
        assert_eq!(rows.len(), 3);
        let (style, s) = unpack(&rows[0]).unwrap();
        assert_eq!(
            (s, style.fg, style.bg, style.flags),
            ("Bienvenue & bonjour", 0x345678, 0x112233, HEADING | CENTER)
        );
        let (style, s) = unpack(&rows[1]).unwrap();
        assert_eq!(
            (s, style.fg, style.bg, style.flags),
            ("Côte d'Ivoire", 0x778899, 0x112233, 0)
        );
        assert_eq!(unpack(&rows[2]).unwrap().1, "• Un");
    }

    #[test]
    fn never_prints_script_style_comments_or_hidden_text() {
        let rows = render(
            r#"<p onclick='alert("bad>")'>Un <span>deux</span></p>
        <script>location="bad";</script><!-- hidden --> <iframe src="bad">hidden</iframe>
        <div style='display:none'><h2>hidden</h2></div><style>.bad{display:none}</style>
        <div class=bad>hidden</div><img src="bad"><p>trois</p><script>hidden"#,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(unpack(&rows[0]).unwrap().1, "Un deux");
        assert_eq!(unpack(&rows[1]).unwrap().1, "trois");
    }

    #[test]
    fn protocol_accepts_maximum_rows_and_empty_result() {
        for source in [
            "<script>hidden</script>",
            &"A<br>".repeat(700),
            &"🍊".repeat(1024),
            "<p>Été &amp; thé</p>",
        ] {
            let rows = render(source);
            let mut wire = Vec::new();
            for row in &rows {
                wire.extend_from_slice(row.as_bytes());
                wire.push(b'\n');
            }
            assert_eq!(super::decoder::validate(&wire).unwrap(), rows);
        }
    }

    #[test]
    fn bounded_utf8_and_untrusted_input() {
        let rows = render(&"🍊".repeat(2048));
        let mut count = 0;
        for line in &rows {
            assert!(line.len() <= 192);
            count += unpack(line).unwrap().1.chars().count();
        }
        assert_eq!(count, 1024);
        assert!(render(&"<div>".repeat(900)).is_empty());
        assert_eq!(render(&"A<br>".repeat(1100)).len(), 256);
        for s in [
            "<",
            "<äü🐾 é== ? ? >",
            "<p style='>",
            "><br>",
            "<h1>☀️<!--",
            "<p ==>>",
            "\x1f",
        ] {
            for row in render(s) {
                assert!(unpack(&row).is_some());
            }
        }
    }
}
