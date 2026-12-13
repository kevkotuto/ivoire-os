//! Read-only IVP1 filmstrips. No container parser or script engine runs here.
use super::shell::{mix_pixels, sample_axis};
use super::{Canvas, Font, Rect, performance::now_millis};
use alloc::vec::Vec;

#[inline]
fn rgb565(row: &[u8], col: usize) -> u32 {
    let i = col * 2;
    let p = u16::from_le_bytes([row[i], row[i + 1]]) as u32;
    let rgb = ((p & 0xf800) << 8) | ((p & 0x7e0) << 5) | ((p & 31) << 3);
    rgb | ((rgb >> 5) & 0x070007) | ((rgb >> 6) & 0x300)
}

const HEADER: usize = 76;
pub(crate) struct Preview {
    bytes: Vec<u8>,
    width: usize,
    height: usize,
    count: usize,
    period: u64,
    start: u64,
    frame: usize,
    // Only two filtered scanlines are live, even for a multi-frame clip.
    lines: Vec<u32>,
    columns: Vec<u32>,
}
impl Preview {
    pub(crate) fn parse(bytes: Vec<u8>) -> Option<Self> {
        if bytes.len() < HEADER || &bytes[..4] != b"IVP1" {
            return None;
        }
        let field = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
        let (width, height, count, fps) = (field(4), field(6), field(8), field(10));
        if !(1..=640).contains(&width)
            || !(1..=360).contains(&height)
            || !(1..=12).contains(&count)
            || !(1..=12).contains(&fps)
            || bytes.len() != HEADER + 2 * width * height * count
        {
            return None;
        }
        Some(Self {
            bytes,
            width,
            height,
            count,
            period: 1000 / fps as u64,
            start: now_millis(),
            frame: 0,
            lines: Vec::new(),
            columns: Vec::new(),
        })
    }
    pub(crate) fn empty_audio() -> Self {
        Self {
            bytes: Vec::new(),
            width: 0,
            height: 0,
            count: 1,
            period: 1000,
            start: now_millis(),
            frame: 0,
            lines: Vec::new(),
            columns: Vec::new(),
        }
    }

    pub(crate) fn wav() -> Self {
        Self {
            height: 1,
            ..Self::empty_audio()
        }
    }

    pub(crate) fn audio(&self) -> bool {
        self.width == 0 || matches!(self.bytes.get(12..15), Some(b"WAV" | b"MP3" | b"M4A"))
    }

    fn index(&self, now: u64) -> usize {
        if self.audio() {
            return crate::virtio_sound::state() as usize;
        }
        ((now - self.start) / self.period) as usize % self.count
    }
    pub(crate) fn delay(&self) -> Option<u64> {
        if self.count == 1 {
            return (self.audio() && self.index(0) != self.frame).then_some(0);
        }
        let now = now_millis();
        Some(if self.index(now) != self.frame {
            0
        } else {
            (self.period - (now - self.start) % self.period).div_ceil(10)
        })
    }
    pub(super) fn stamp(&mut self) -> (u64, usize) {
        self.frame = self.index(now_millis());
        (self.start, self.frame)
    }
    fn sona(&self, c: &Canvas,en:bool) {
        let amber = 0xffbc39;
        let ink = 0x211c18;
        c.fill(Rect::new(113, 108, 574, 299), ink);
        // A record sleeve drawn at the display density. Its centre mark
        // echoes the five strokes of the Sona wordmark.
        c.dock_shape(Rect::new(136, 136, 198, 198), 17, amber, amber);
        for (r, bg) in [(79, ink), (39, amber), (34, ink)] {
            c.dock_shape(Rect::new(235 - r, 235 - r, 2 * r, 2 * r), r, bg, 0xc58a2f);
        }
        for (i, h) in [5, 13, 22, 16, 7].into_iter().enumerate() {
            c.fill(Rect::new(215 + i * 9, 235 - h, 5, 2 * h), amber);
        }
        c.label(356, 170, "Sona", Font::Heading, super::WHITE);
        if self.height == 0 {
            c.label(356, 224, if en {"Open a WAV file"}else{"Ouvrez un fichier WAV"}, Font::Body, amber);
            c.label(356, 249, if en {"from Navi."}else{"depuis Navi."}, Font::Body, super::WHITE);
            return;
        }
        if self.width == 0 {
            c.label(356, 198, "WAV  /  PCM", Font::Caption, amber);
        } else {
            let title = core::str::from_utf8(&self.bytes[12..HEADER])
                .unwrap_or("")
                .trim_end_matches('\0');
            c.text(356, 198, title.chars(), Font::Caption, 667, amber);
            // Extract an amplitude envelope from the supplied IVP1 waveform.
            for i in 0..75 {
                let x = i * self.width / 75;
                let mut h = 1;
                for y in 0..self.height / 2 {
                    if self.bytes[HEADER + 2 * (y * self.width + x) + 1] != 0 {
                        h += 76 * (self.height / 2 - y) / self.height;
                        break;
                    }
                }
                c.fill(Rect::new(356 + 4 * i, 262 - h, 3, 2 * h), amber);
            }
        }
        c.label(
            356,
            332,
            match self.frame {
                1 => "P   Pause",
                2 => if en {"P   Resume"}else{"P   Reprendre"},
                _ => if en {"Audio preview"}else{"Aperçu audio"},
            },
            Font::Body,
            super::WHITE,
        );
        c.label(139, 384, if en {"Space   Close"}else{"Espace   Fermer"}, Font::Caption, 0xdecdb1);
    }
    pub(super) fn paint(&mut self, c: &Canvas,en:bool) {
        if self.audio() {
            return self.sona(c,en);
        }
        c.fill(Rect::new(113, 108, 574, 259), 0x0b1829);
        let w = 574.min(259 * self.width / self.height).max(1);
        let h = 259.min(574 * self.height / self.width).max(1);
        let (dw, dh) = (w * c.scale, h * c.scale);
        let (left, top) = (
            (400 * c.scale - dw / 2),
            108 * c.scale + (259 * c.scale - dh) / 2,
        );
        let base = HEADER + 2 * self.frame * self.width * self.height;
        if self.columns.len() != dw {
            self.columns.clear();
            self.columns
                .extend((0..dw).map(|x| sample_axis(x, self.width, dw) as u32));
            self.lines.resize(2 * dw, 0);
        }
        let mut cached = [usize::MAX; 2];
        for y in 0..dh {
            let sy = sample_axis(y, self.height, dh);
            let a = sy >> 8;
            let b = (a + 1).min(self.height - 1);
            // Alternate even/odd rows so adjacent output lines can reuse both.
            for line in [a, b] {
                let slot = line & 1;
                if cached[slot] == line {
                    continue;
                }
                let start = base + 2 * line * self.width;
                let row = &self.bytes[start..start + 2 * self.width];
                let output = &mut self.lines[slot * dw..(slot + 1) * dw];
                for (pixel, &sx) in output.iter_mut().zip(&self.columns) {
                    let col = (sx >> 8) as usize;
                    *pixel = mix_pixels(
                        rgb565(row, col),
                        rgb565(row, (col + 1).min(self.width - 1)),
                        sx & 255,
                    );
                }
                cached[slot] = line;
            }
            let t = (sy & 255) as u32;
            let upper = &self.lines[(a & 1) * dw..][..dw];
            let lower = &self.lines[(b & 1) * dw..][..dw];
            for (x, (&u, &v)) in upper.iter().zip(lower).enumerate() {
                c.set(left + x, top + y, mix_pixels(u, v, t));
            }
        }
        let caption = self.bytes[12..HEADER]
            .iter()
            .copied()
            .take_while(|&b| b != 0)
            .filter(|b| b.is_ascii_graphic() || *b == 32)
            .map(char::from);
        c.text(133, 391, caption, Font::Caption, 664, super::INK);
        if self.count > 1 {
            c.fill(
                Rect::new(113, 365, 574 * (self.frame + 1) / self.count, 2),
                0x58dcf6,
            );
        }
    }
}
