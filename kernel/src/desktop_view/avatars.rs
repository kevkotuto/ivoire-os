//! Tiny vector portraits for the account picker. All dimensions are percentages
//! of the medallion diameter. Each layer is rasterised at the canvas density.
use super::{Canvas, blend};

pub(super) fn name(id: u8, en: bool) -> &'static str {
    let (fr, english) = match id {
        1 => ("Lion", "Lion"),
        2 => ("Martin-pêcheur", "Kingfisher"),
        3 => ("Léopard", "Leopard"),
        4 => ("Hippopotame", "Hippo"),
        5 => ("Chimpanzé", "Chimpanzee"),
        _ => ("Éléphant", "Elephant"),
    };
    if en { english } else { fr }
}

const EYE: u32 = 0x192338;
const IVORY: u32 = 0xfff7dc;
type Oval = (u8, u8, u8, u8, u32);

struct Portrait<'a> {
    surface: &'a Canvas,
    x: usize,
    y: usize,
    n: usize,
}

impl Portrait<'_> {
    // Coordinates normalised to a radius of 4096. A one-pixel transition
    // follows the edge; no floating point, scratch bitmap or heap allocation.
    fn oval(&self, (cx, cy, rx, ry, top): Oval, bottom: u32) {
        let (cx, cy, rx, ry) = (cx as usize, cy as usize, rx as usize, ry as usize);
        let n = self.n;
        let start = |c: usize, r: usize| (c - r) * n / 100;
        let end = |c: usize, r: usize| ((c + r) * n).div_ceil(100);
        let coord = |p: usize, c: usize, r: usize| {
            (((p * 100 + 50) as i32 - (c * n) as i32) * 4096) / (r * n) as i32
        };
        let edge = (13_158_600 / (n * rx.min(ry)) as i32).max(1);
        let left = start(cx, rx);
        let right = end(cx, rx);
        for row in start(cy, ry)..end(cy, ry) {
            let v = coord(row, cy, ry);
            if v.abs() > 8192 {
                continue;
            }
            let color = if top == bottom {
                top
            } else {
                blend(top, bottom, ((v + 4096) / 32).clamp(0, 255) as u32)
            };
            let span = 4096 * 4096 - v * v;
            for col in left..right {
                let u = coord(col, cx, rx);
                if u.abs() > 8192 {
                    continue;
                }
                let d = span - u * u;
                if d <= -128 * edge {
                    continue;
                }
                let (x, y) = (self.x + col, self.y + row);
                let pixel = if d >= 127 * edge {
                    color
                } else {
                    blend(self.surface.get(x, y), color, (128 + d / edge) as u32)
                };
                self.surface.set(x, y, pixel);
            }
        }
    }

    fn paint(&self, parts: &[Oval]) {
        for &part in parts {
            self.oval(part, part.4);
        }
    }

    fn pair(&self, parts: &[Oval]) {
        for &(x, y, w, h, c) in parts {
            self.oval((x, y, w, h, c), c);
            self.oval((100 - x, y, w, h, c), c);
        }
    }

    fn eyes(&self, x: u8, y: u8) {
        self.pair(&[(x, y, 5, 6, EYE)]);
        self.paint(&[
            (x - 1, y - 2, 2, 2, 0xffffff),
            (99 - x, y - 2, 2, 2, 0xffffff),
        ]);
    }

    fn elephant(&self) {
        self.pair(&[
            (24, 46, 19, 25, 0x355889),
            (23, 46, 15, 20, 0x7397ca),
            (22, 46, 12, 16, 0xe99fac),
            (23, 49, 10, 14, 0xd687a0),
        ]);
        self.oval((50, 46, 26, 30, 0xa1ccf2), 0x527ab5);
        self.pair(&[
            (34, 63, 5, 11, IVORY),
            (30, 59, 6, 3, 0xecabb8),
            (37, 37, 5, 2, 0x476fa0),
        ]);
        self.eyes(37, 48);
        self.paint(&[
            (50, 64, 10, 19, 0x486ba2),
            (56, 78, 13, 9, 0x486ba2),
            (50, 63, 9, 18, 0x80a7d6),
            (57, 77, 12, 8, 0x80a7d6),
            (65, 74, 6, 8, 0x80a7d6),
            (65, 69, 6, 4, 0xa4c7ee),
            (65, 69, 3, 2, 0x385985),
            (50, 60, 5, 1, 0x527ab5),
            (50, 66, 4, 1, 0x527ab5),
            (51, 72, 4, 1, 0x527ab5),
        ]);
    }

    fn feline(&self, lion: bool) {
        if lion {
            self.pair(&[
                (38, 28, 17, 17, 0xb74221),
                (26, 40, 16, 16, 0xbc431e),
                (25, 59, 16, 16, 0xad361d),
                (36, 73, 15, 15, 0x9d301c),
            ]);
            self.paint(&[(50, 24, 17, 16, 0xd65c23), (50, 78, 16, 15, 0x932b21)]);
            self.oval((50, 48, 36, 37, 0xef7c22), 0xbe421d);
        }
        let fur = if lion { 0xf69723 } else { 0xe88329 };
        self.pair(&[(29, 30, 11, 12, fur), (29, 30, 7, 8, 0x733928)]);
        self.oval((50, 53, 29, 29, 0xffce50), fur);
        if !lion {
            self.pair(&[
                (32, 37, 4, 3, 0x653222),
                (40, 32, 3, 3, 0x653222),
                (26, 49, 3, 4, 0x653222),
                (29, 58, 3, 2, 0x653222),
                (34, 64, 2, 2, 0x653222),
                (39, 51, 9, 10, IVORY),
            ]);
            self.paint(&[(50, 30, 4, 3, 0x653222), (50, 38, 3, 2, 0x653222)]);
        } else {
            self.paint(&[(43, 26, 11, 5, 0xd6591d), (55, 24, 10, 5, 0xd6591d)]);
            self.pair(&[(38, 42, 5, 2, 0x924222)]);
        }
        self.eyes(38, 51);
        self.paint(&[(50, 68, 9, 9, 0x642f25), (50, 72, 6, 4, 0xf47d76)]);
        self.pair(&[
            (42, 64, 10, 8, IVORY),
            (39, 63, 1, 1, 0x91502f),
            (43, 66, 1, 1, 0x91502f),
        ]);
        self.paint(&[
            (50, 60, 7, 4, 0x582c26),
            (50, 62, 4, 4, 0x582c26),
            (48, 59, 3, 1, 0xb97755),
        ]);
    }

    fn bird(&self) {
        // Three-quarter profile with a cobalt crest, coral bill and white bib.
        self.paint(&[
            (46, 63, 26, 27, 0x105788),
            (52, 67, 20, 22, 0xff8a2c),
            (30, 63, 14, 20, 0x0a4179),
            (29, 60, 11, 15, 0x087ca3),
            (28, 56, 8, 10, 0x12b9ce),
            (50, 52, 22, 14, IVORY),
            (33, 27, 15, 4, 0x0c76ac),
            (31, 35, 17, 5, 0x11548b),
        ]);
        self.oval((44, 38, 26, 23, 0x14c9dc), 0x123976);
        self.paint(&[
            (40, 23, 12, 3, 0x68ebed),
            (29, 34, 7, 2, 0x6de5dc),
            (49, 44, 19, 13, IVORY),
            (40, 45, 12, 10, 0xfc8b33),
            (59, 39, 11, 11, 0x133566),
            (58, 39, 8, 8, EYE),
            (56, 36, 3, 3, 0xffffff),
            (76, 49, 17, 6, 0xa63822),
            (76, 46, 18, 5, 0xff6d23),
            (74, 44, 13, 2, 0xffb64c),
        ]);
    }

    fn hippo(&self) {
        self.pair(&[(27, 28, 9, 11, 0x76509c), (27, 28, 5, 7, 0xf79ab7)]);
        self.oval((50, 53, 32, 30, 0xc3a4ee), 0x8061ab);
        self.pair(&[(36, 31, 6, 2, 0x815baf)]);
        self.eyes(36, 42);
        self.paint(&[(50, 70, 23, 15, 0x673c75), (50, 76, 13, 6, 0xed82a8)]);
        self.pair(&[(35, 73, 5, 7, IVORY)]);
        self.oval((50, 61, 34, 15, 0xffbbcb), 0xe380a6);
        self.pair(&[(33, 59, 5, 6, 0x914b76), (33, 57, 3, 2, 0x753962)]);
    }

    fn chimp(&self) {
        self.pair(&[(19, 53, 13, 15, 0x372641), (19, 53, 9, 10, 0xdb8668)]);
        self.paint(&[(44, 22, 8, 12, 0x47354c), (55, 24, 9, 10, 0x47354c)]);
        self.oval((50, 49, 32, 33, 0x523c50), 0x241d34);
        self.pair(&[(38, 46, 15, 16, 0xffce94)]);
        self.paint(&[
            (50, 66, 25, 18, 0xffce94),
            (50, 68, 14, 9, 0x512739),
            (50, 73, 8, 3, 0xef7873),
            (50, 62, 17, 7, 0xffce94),
        ]);
        self.pair(&[(46, 59, 2, 2, 0x59303b), (29, 56, 5, 3, 0xf09b73)]);
        self.eyes(38, 46);
    }
}

impl Canvas {
    pub(super) fn avatar(&self, x: usize, y: usize, size: usize, id: u8) {
        if size == 0 {
            return;
        }
        let p = Portrait {
            surface: self,
            x: x * self.scale,
            y: y * self.scale,
            n: size * self.scale,
        };
        let (top, bottom) = match id {
            1 => (0xffea9b, 0xffac50),
            2 => (0xb9f9ca, 0x51d1b6),
            3 => (0xb9eaff, 0x5896eb),
            4 => (0xffdfeb, 0xf28bb7),
            5 => (0xf4f39e, 0x8ace83),
            _ => (0xb3f4ff, 0x41b6d4),
        };
        p.oval((50, 50, 50, 50, top), bottom);
        match id {
            1 => p.feline(true),
            2 => p.bird(),
            3 => p.feline(false),
            4 => p.hippo(),
            5 => p.chimp(),
            _ => p.elephant(),
        }
    }
}
