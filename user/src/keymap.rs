//! Translate USB HID keyboard-page (0x07) positions into editor input.
//!
//! The caller tracks modifier state and supplies presses and repeats. Each keyboard
//! or input seat owns a Keymap. Language selection is independent of hardware and
//! mapping. The covered layouts are US QWERTY, US International with dead keys,
//! and legacy France AZERTY, including the ISO key next to left Shift.
//! Only the main typing block, Enter and Backspace generate output. Coverage is
//! based on XKB's `us(intl)` and `fr(basic)`. Unimplemented specialist AltGr
//! combinations are marked with NUL in the tables and produce no input.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Us,
    UsInternational,
    French,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Language {
    French,
    English,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub shift: bool,
    pub caps_lock: bool,
    pub alt_gr: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Output {
    None,
    Text(char),
    Pair(char, char),
    Backspace,
    Enter,
}

// Use the Unicode combining marks for the six dead keys this mapper recognizes.
const ACUTE: char = '\u{0301}';
const GRAVE: char = '\u{0300}';
const CIRCUMFLEX: char = '\u{0302}';
const DIAERESIS: char = '\u{0308}';
const TILDE: char = '\u{0303}';
const CEDILLA: char = '\u{0327}';

pub struct Keymap {
    layout: Layout,
    dead: Option<char>,
}

impl Keymap {
    pub const fn new(layout: Layout) -> Self {
        Self { layout, dead: None }
    }

    pub const fn layout(&self) -> Layout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
        self.dead = None;
    }

    /// Process a physical press or repeat. Modifier presses, releases, and
    /// repeat timing are handled by the caller.
    pub fn press(&mut self, usage: u8, modifiers: Modifiers) -> Output {
        match usage {
            0x28 | 0x58 => {
                self.dead = None;
                return Output::Enter;
            }
            0x29 => {
                self.dead = None;
                return Output::None;
            }
            0x2a if self.dead.take().is_some() => return Output::None,
            0x2a => return Output::Backspace,
            _ => {}
        }

        let symbols = match self.layout {
            Layout::Us => us(usage),
            Layout::UsInternational => international(usage),
            Layout::French => french(usage),
        };
        let Some([base, shifted, alternate, shifted_alternate]) = symbols else {
            return Output::None;
        };
        let (lower, upper, alphabetic) = if modifiers.alt_gr && self.layout != Layout::Us {
            (
                alternate,
                shifted_alternate,
                alternate_is_case_pair(alternate, shifted_alternate),
            )
        } else {
            (base, shifted, base.is_ascii_alphabetic())
        };
        let value = if modifiers.shift ^ (modifiers.caps_lock && alphabetic) {
            upper
        } else {
            lower
        };
        if value == '\0' {
            return Output::None;
        }
        if let Some(mark) = spacing_mark(value) {
            return match self.dead.replace(value) {
                Some(previous) if previous == value => {
                    self.dead = None;
                    Output::Text(mark)
                }
                Some(previous) => Output::Text(spacing_mark(previous).unwrap_or(previous)),
                None => Output::None,
            };
        }
        let Some(mark) = self.dead.take() else {
            return Output::Text(value);
        };
        let visible = spacing_mark(mark).unwrap_or(mark);
        if value == ' ' {
            return Output::Text(match mark {
                ACUTE => '\'',
                DIAERESIS => '"',
                _ => visible,
            });
        }
        compose(mark, value).map_or(Output::Pair(visible, value), Output::Text)
    }
}

type Levels = [char; 4];
const fn simple(base: char, shifted: char) -> Levels {
    [base, shifted, base, shifted]
}

fn us(usage: u8) -> Option<Levels> {
    Some(match usage {
        0x04..=0x1d => simple((b'a' + usage - 0x04) as char, (b'A' + usage - 0x04) as char),
        0x1e..=0x27 => {
            let index = (usage - 0x1e) as usize;
            simple(b"1234567890"[index] as char, b"!@#$%^&*()"[index] as char)
        }
        0x2c => simple(' ', ' '),
        0x2d => simple('-', '_'),
        0x2e => simple('=', '+'),
        0x2f => simple('[', '{'),
        0x30 => simple(']', '}'),
        0x31 | 0x64 => simple('\\', '|'),
        0x32 => simple('#', '~'),
        0x33 => simple(';', ':'),
        0x34 => simple('\'', '"'),
        0x35 => simple('`', '~'),
        0x36 => simple(',', '<'),
        0x37 => simple('.', '>'),
        0x38 => simple('/', '?'),
        _ => return None,
    })
}

fn international(usage: u8) -> Option<Levels> {
    Some(match usage {
        0x04 => ['a', 'A', 'á', 'Á'],
        0x06 => ['c', 'C', '©', '¢'],
        0x07 => ['d', 'D', 'ð', 'Ð'],
        0x08 => ['e', 'E', 'é', 'É'],
        0x09 => ['f', 'F', 'ë', 'Ë'],
        0x0c => ['i', 'I', 'í', 'Í'],
        0x0d => ['j', 'J', 'ï', 'Ï'],
        0x0e => ['k', 'K', 'œ', 'Œ'],
        0x0f => ['l', 'L', 'ø', 'Ø'],
        0x10 => ['m', 'M', 'µ', '±'],
        0x11 => ['n', 'N', 'ñ', 'Ñ'],
        0x12 => ['o', 'O', 'ó', 'Ó'],
        0x13 => ['p', 'P', 'ö', 'Ö'],
        0x14 => ['q', 'Q', 'ä', 'Ä'],
        0x15 => ['r', 'R', '®', '™'],
        0x16 => ['s', 'S', 'ß', '§'],
        0x17 => ['t', 'T', 'þ', 'Þ'],
        0x18 => ['u', 'U', 'ú', 'Ú'],
        0x1a => ['w', 'W', 'å', 'Å'],
        0x1b => ['x', 'X', '·', '\0'],
        0x1c => ['y', 'Y', 'ü', 'Ü'],
        0x1d => ['z', 'Z', 'æ', 'Æ'],
        0x1e => ['1', '!', '¡', '¹'],
        0x1f => ['2', '@', '²', '\0'],
        0x20 => ['3', '#', '³', '\0'],
        0x21 => ['4', '$', '¤', '£'],
        0x22 => ['5', '%', '€', CEDILLA],
        0x23 => ['6', CIRCUMFLEX, '¼', '^'],
        0x24 => ['7', '&', '½', '\0'],
        0x25 => ['8', '*', '¾', '\0'],
        0x26 => ['9', '(', '‘', '\0'],
        0x27 => ['0', ')', '’', '\0'],
        0x2d => ['-', '_', '¥', '\0'],
        0x2e => ['=', '+', '×', '÷'],
        0x2f => ['[', '{', '«', '“'],
        0x30 => [']', '}', '»', '”'],
        0x31 => ['\\', '|', '¬', '¦'],
        0x33 => [';', ':', '¶', '°'],
        0x34 => [ACUTE, DIAERESIS, '\'', '"'],
        0x35 => [GRAVE, TILDE, '`', '~'],
        0x36 => [',', '<', 'ç', 'Ç'],
        0x37 => ['.', '>', '\0', '\0'],
        0x38 => ['/', '?', '¿', '\0'],
        _ => return us(usage),
    })
}

fn french(usage: u8) -> Option<Levels> {
    Some(match usage {
        0x04 => ['q', 'Q', '@', 'Ω'],
        0x05 => ['b', 'B', '“', '‘'],
        0x06 => ['c', 'C', '¢', '©'],
        0x07 => ['d', 'D', 'ð', 'Ð'],
        0x08 => ['e', 'E', '€', '¢'],
        0x09 => ['f', 'F', 'đ', 'ª'],
        0x0a => ['g', 'G', 'ŋ', 'Ŋ'],
        0x0b => ['h', 'H', 'ħ', 'Ħ'],
        0x0c => ['i', 'I', '→', 'ı'],
        0x0d => ['j', 'J', '\0', '\0'],
        // Ivoire's French ligature shortcut, also present on US International.
        0x0e => ['k', 'K', 'œ', 'Œ'],
        0x0f => ['l', 'L', 'ł', 'Ł'],
        0x10 => [',', '?', ACUTE, '\0'],
        0x11 => ['n', 'N', '”', '’'],
        0x12 => ['o', 'O', 'ø', 'Ø'],
        0x13 => ['p', 'P', 'þ', 'Þ'],
        0x14 => ['a', 'A', 'æ', 'Æ'],
        0x15 => ['r', 'R', '¶', '®'],
        0x16 => ['s', 'S', 'ß', 'ẞ'],
        0x17 => ['t', 'T', 'ŧ', 'Ŧ'],
        0x18 => ['u', 'U', '↓', '↑'],
        0x19 => ['v', 'V', '„', '‚'],
        0x1a => ['z', 'Z', '«', '<'],
        0x1b => ['x', 'X', '»', '>'],
        0x1c => ['y', 'Y', '←', '¥'],
        0x1d => ['w', 'W', 'ł', 'Ł'],
        0x1e => ['&', '1', '¹', '¡'],
        0x1f => ['é', '2', '~', '⅛'],
        0x20 => ['"', '3', '#', '£'],
        0x21 => ['\'', '4', '{', '$'],
        0x22 => ['(', '5', '[', '⅜'],
        0x23 => ['-', '6', '|', '⅝'],
        0x24 => ['è', '7', '`', '⅞'],
        0x25 => ['_', '8', '\\', '™'],
        0x26 => ['ç', '9', '^', '±'],
        0x27 => ['à', '0', '@', '°'],
        0x2d => [')', '°', ']', '¿'],
        0x2e => ['=', '+', '}', '\0'],
        0x2f => [CIRCUMFLEX, DIAERESIS, DIAERESIS, '\0'],
        0x30 => ['$', '£', '¤', '\0'],
        0x31 | 0x32 => ['*', 'µ', GRAVE, '\0'],
        0x33 => ['m', 'M', 'µ', 'º'],
        0x34 => ['ù', '%', CIRCUMFLEX, '\0'],
        0x35 => ['²', '~', '¬', '¬'],
        0x36 => [';', '.', '•', '×'],
        0x37 => [':', '/', '·', '÷'],
        0x38 => ['!', '§', '\0', '\0'],
        0x64 => ['<', '>', '|', '¦'],
        _ => return us(usage),
    })
}

fn alternate_is_case_pair(lower: char, upper: char) -> bool {
    // The alternate level is often a symbol pair even on a letter key.
    lower.is_ascii_lowercase() && lower.to_ascii_uppercase() == upper
        || matches!(
            (lower, upper),
            ('á', 'Á')
                | ('ä', 'Ä')
                | ('å', 'Å')
                | ('æ', 'Æ')
                | ('ç', 'Ç')
                | ('ð', 'Ð')
                | ('đ', 'Đ')
                | ('é', 'É')
                | ('ë', 'Ë')
                | ('ħ', 'Ħ')
                | ('í', 'Í')
                | ('ï', 'Ï')
                | ('ł', 'Ł')
                | ('ñ', 'Ñ')
                | ('ŋ', 'Ŋ')
                | ('ó', 'Ó')
                | ('ö', 'Ö')
                | ('ø', 'Ø')
                | ('œ', 'Œ')
                | ('ß', 'ẞ')
                | ('þ', 'Þ')
                | ('ŧ', 'Ŧ')
                | ('ú', 'Ú')
                | ('ü', 'Ü')
        )
}

fn spacing_mark(mark: char) -> Option<char> {
    Some(match mark {
        ACUTE => '´',
        GRAVE => '`',
        CIRCUMFLEX => '^',
        DIAERESIS => '¨',
        TILDE => '~',
        CEDILLA => '¸',
        _ => return None,
    })
}

fn compose(mark: char, value: char) -> Option<char> {
    let (plain, accented) = match mark {
        ACUTE => ("acegilnorsuyzACEGILNORSUYZ", "áćéǵíĺńóŕśúýźÁĆÉǴÍĹŃÓŔŚÚÝŹ"),
        GRAVE => ("aeinouwyAEINOUWY", "àèìǹòùẁỳÀÈÌǸÒÙẀỲ"),
        CIRCUMFLEX => ("aceghijosuwyACEGHIJOSUWY", "âĉêĝĥîĵôŝûŵŷÂĈÊĜĤÎĴÔŜÛŴŶ"),
        DIAERESIS => ("aehiotuwxyAEHIOUWXY", "äëḧïöẗüẅẍÿÄËḦÏÖÜẄẌŸ"),
        TILDE => ("aeinouvyAEINOUVY", "ãẽĩñõũṽỹÃẼĨÑÕŨṼỸ"),
        CEDILLA => ("cdeghklnrstCDEGHKLNRST", "çḑȩģḩķļņŗşţÇḐȨĢḨĶĻŅŖŞŢ"),
        _ => return None,
    };
    plain
        .chars()
        .zip(accented.chars())
        .find_map(|(base, output)| (base == value).then_some(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Output::{Backspace, Enter, None, Pair, Text};

    const NORMAL: Modifiers = Modifiers {
        shift: false,
        caps_lock: false,
        alt_gr: false,
    };
    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..NORMAL
    };
    const CAPS: Modifiers = Modifiers {
        caps_lock: true,
        ..NORMAL
    };
    const ALT_GR: Modifiers = Modifiers {
        alt_gr: true,
        ..NORMAL
    };

    #[test]
    fn physical_positions_and_controls_in_us_qwerty() {
        let mut keys = Keymap::new(Layout::Us);
        assert_eq!(keys.press(0x04, NORMAL), Text('a'));
        assert_eq!(keys.press(0x04, CAPS), Text('A'));
        assert_eq!(
            keys.press(
                0x04,
                Modifiers {
                    shift: true,
                    ..CAPS
                }
            ),
            Text('a')
        );
        assert_eq!(keys.press(0x1f, SHIFT), Text('@'));
        assert_eq!(keys.press(0x34, NORMAL), Text('\''));
        assert_eq!(keys.press(0x34, NORMAL), Text('\''));
        assert_eq!(keys.press(0x2c, ALT_GR), Text(' '));
        assert_eq!(keys.press(0x2a, NORMAL), Backspace);
        assert_eq!(keys.press(0x58, NORMAL), Enter);
        assert_eq!(keys.press(0x3a, NORMAL), None);
    }

    #[test]
    fn international_dead_keys_and_spacing() {
        let mut keys = Keymap::new(Layout::UsInternational);
        assert_eq!(keys.press(0x34, NORMAL), None);
        assert_eq!(keys.press(0x08, NORMAL), Text('é'));
        assert_eq!(keys.press(0x34, SHIFT), None);
        assert_eq!(keys.press(0x18, CAPS), Text('Ü'));
        assert_eq!(keys.press(0x35, SHIFT), None);
        assert_eq!(keys.press(0x11, NORMAL), Text('ñ'));
        assert_eq!(keys.press(0x35, NORMAL), None);
        assert_eq!(keys.press(0x04, NORMAL), Text('à'));
        assert_eq!(keys.press(0x23, SHIFT), None);
        assert_eq!(keys.press(0x08, NORMAL), Text('ê'));
        assert_eq!(
            keys.press(
                0x22,
                Modifiers {
                    shift: true,
                    ..ALT_GR
                }
            ),
            None
        );
        assert_eq!(keys.press(0x06, NORMAL), Text('ç'));
        assert_eq!(keys.press(0x34, NORMAL), None);
        assert_eq!(keys.press(0x2c, NORMAL), Text('\''));
        assert_eq!(keys.press(0x34, NORMAL), None);
        assert_eq!(keys.press(0x34, NORMAL), Text('´'));
        assert_eq!(keys.press(0x34, NORMAL), None);
        assert_eq!(keys.press(0x05, NORMAL), Pair('´', 'b'));
        assert_eq!(keys.press(0x08, ALT_GR), Text('é'));
    }

    #[test]
    fn french_letter_digit_iso_and_altgr_positions() {
        let mut keys = Keymap::new(Layout::French);
        assert_eq!(keys.press(0x14, NORMAL), Text('a'));
        assert_eq!(keys.press(0x04, NORMAL), Text('q'));
        assert_eq!(keys.press(0x1a, NORMAL), Text('z'));
        assert_eq!(keys.press(0x1d, NORMAL), Text('w'));
        assert_eq!(keys.press(0x33, CAPS), Text('M'));
        assert_eq!(keys.press(0x10, NORMAL), Text(','));
        assert_eq!(keys.press(0x1f, NORMAL), Text('é'));
        assert_eq!(keys.press(0x1f, CAPS), Text('é'));
        assert_eq!(keys.press(0x1f, SHIFT), Text('2'));
        assert_eq!(keys.press(0x27, ALT_GR), Text('@'));
        assert_eq!(keys.press(0x08, ALT_GR), Text('€'));
        let alt_gr_caps = Modifiers {
            caps_lock: true,
            ..ALT_GR
        };
        assert_eq!(keys.press(0x08, alt_gr_caps), Text('€'));
        assert_eq!(keys.press(0x0e, alt_gr_caps), Text('Œ'));
        assert_eq!(keys.press(0x64, SHIFT), Text('>'));
        assert_eq!(keys.press(0x0e, ALT_GR), Text('œ'));
        assert_eq!(keys.press(0x2f, SHIFT), None);
        assert_eq!(keys.press(0x0c, NORMAL), Text('ï'));
    }

    #[test]
    fn edits_and_switching_layout_cancel_pending_composition() {
        let mut keys = Keymap::new(Layout::French);
        assert_eq!(keys.press(0x2f, NORMAL), None);
        assert_eq!(keys.press(0x2a, NORMAL), None);
        assert_eq!(keys.press(0x2a, NORMAL), Backspace);
        assert_eq!(keys.press(0x2f, NORMAL), None);
        assert_eq!(keys.press(0x28, NORMAL), Enter);
        assert_eq!(keys.press(0x08, NORMAL), Text('e'));
        assert_eq!(keys.press(0x2f, NORMAL), None);
        assert_eq!(keys.press(0x29, NORMAL), None);
        assert_eq!(keys.press(0x08, NORMAL), Text('e'));
        assert_eq!(keys.press(0x2f, NORMAL), None);
        keys.set_layout(Layout::Us);
        assert_eq!(keys.layout(), Layout::Us);
        assert_eq!(keys.press(0x08, NORMAL), Text('e'));
    }
}
