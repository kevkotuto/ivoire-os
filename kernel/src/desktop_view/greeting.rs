//! Connected copperplate lettering in a 560 x 200 logical frame. Each cubic
//! carries a final pen radius (tenths of a point), so upstrokes stay light.
use super::{Canvas, HEIGHT, WIDTH, blend};

type Stroke = ((i16, i16, i16), &'static [[i16; 7]]);
const BONJOUR: &[Stroke] = &[
    // Stem and the two bowls of the capital.
    (
        (95, 38, 12),
        &[
            [83, 50, 72, 92, 59, 116, 59],
            [40, 151, 6, 135, 29, 116, 12],
        ],
    ),
    (
        (38, 67, 10),
        &[
            [2, 83, 32, 24, 101, 24, 20],
            [162, 24, 130, 74, 84, 76, 22],
            [69, 77, 94, 70, 111, 82, 38],
            [146, 106, 82, 152, 64, 124, 27],
            [54, 108, 105, 132, 141, 90, 14],
        ],
    ),
    // o
    (
        (170, 83, 13),
        &[
            [159, 60, 130, 92, 131, 115, 55],
            [133, 150, 175, 117, 173, 87, 29],
            [170, 66, 147, 103, 188, 90, 14],
            [196, 87, 205, 69, 199, 85, 35],
            // n
            [194, 100, 189, 114, 184, 127, 53],
            [189, 113, 216, 70, 230, 78, 20],
            [245, 86, 211, 117, 227, 128, 47],
            [241, 138, 266, 100, 282, 78, 14],
            // j
            [272, 105, 258, 150, 245, 170, 55],
            [227, 198, 203, 178, 235, 154, 14],
            [256, 138, 288, 115, 309, 87, 16],
        ],
    ),
    ((290, 56, 15), &[[291, 54, 293, 51, 294, 50, 62]]),
    // o
    (
        (341, 83, 15),
        &[
            [330, 62, 299, 93, 301, 115, 55],
            [303, 150, 345, 116, 343, 87, 29],
            [340, 67, 317, 104, 357, 90, 14],
            [365, 87, 376, 69, 370, 85, 37],
            // u
            [361, 106, 349, 128, 366, 129, 46],
            [380, 130, 401, 99, 408, 78, 15],
            [402, 95, 383, 133, 403, 129, 46],
            // r
            [419, 126, 445, 82, 441, 75, 16],
            [436, 66, 425, 88, 450, 87, 27],
            [463, 87, 466, 80, 460, 90, 32],
            [451, 104, 441, 126, 456, 130, 44],
            [476, 136, 510, 92, 541, 88, 6],
        ],
    ),
];

const HELLO: &[Stroke] = &[
    // Entry flourish, first downstroke and crossbar of the H.
    (
        (28, 79, 8),
        &[
            [62, 75, 68, 29, 105, 29, 24],
            [124, 29, 89, 99, 76, 132, 60],
            [60, 171, 31, 149, 57, 124, 16],
            [90, 93, 162, 113, 202, 48, 18],
            [222, 14, 199, 12, 182, 53, 54],
            [170, 80, 144, 139, 170, 140, 44],
            [193, 141, 233, 110, 239, 90, 17],
            // e
            [245, 66, 213, 80, 205, 115, 54],
            [197, 153, 239, 144, 266, 109, 19],
            // l
            [347, 4, 293, 8, 275, 57, 35],
            [254, 113, 242, 173, 303, 121, 48],
            // l
            [390, 47, 365, -1, 338, 52, 35],
            [310, 109, 298, 185, 384, 92, 15],
        ],
    ),
    // o and exit flourish
    (
        (423, 86, 13),
        &[
            [411, 63, 375, 93, 375, 122, 61],
            [375, 170, 432, 122, 426, 90, 35],
            [422, 68, 401, 97, 427, 103, 19],
            [456, 110, 505, 69, 530, 77, 7],
        ],
    ),
];

fn distance(x: i32, y: i32) -> i32 {
    let (x, y) = (x.abs(), y.abs());
    x.max(y) + x.min(y) * 3 / 8
}

fn length(x: i32, y: i32, curve: [i16; 7]) -> i32 {
    let [a, b, c, d, e, f, _] = curve.map(i32::from);
    (distance(x - e, y - f)
        + distance(x - a, y - b)
        + distance(a - c, b - d)
        + distance(c - e, d - f))
        / 2
}

impl Canvas {
    pub(super) fn greeting(&self, english: bool, progress: usize) {
        if progress == 0 {
            return;
        }
        let paths = if english { HELLO } else { BONJOUR };
        let scale = self.scale as i32;
        let mut total = 0;
        for &((x, y, _), curves) in paths {
            let (mut x, mut y) = (i32::from(x), i32::from(y));
            for &curve in curves {
                total += length(x, y, curve);
                x = curve[4].into();
                y = curve[5].into();
            }
        }
        let mut left = total * progress.min(1000) as i32 / 1000;
        for &((x, y, r), curves) in paths {
            let (mut x, mut y, mut r) = (i32::from(x), i32::from(y), i32::from(r));
            for &curve in curves {
                let [a, b, c, d, e, f, end_r] = curve.map(i32::from);
                let len = length(x, y, curve).max(1);
                // 32 samples per curve. Interpolate the pen between them at
                // native pixel density to avoid gaps, even during a fast sweep.
                let mut prev = (x * 16 * scale, y * 16 * scale);
                for t in 1..=32 {
                    let u = 32 - t;
                    let bezier = |p, q, s, z| {
                        (p * u * u * u + 3 * q * u * u * t + 3 * s * u * t * t + z * t * t * t)
                            * scale
                            / 2048
                    };
                    let next = (bezier(x, a, c, e), bezier(y, b, d, f));
                    let (dx, dy) = (next.0 - prev.0, next.1 - prev.1);
                    let steps = (distance(dx, dy) / 20).max(1);
                    for i in 1..=steps {
                        let offset = (t - 1) * steps + i;
                        if offset * len > left * 32 * steps {
                            return;
                        }
                        let radius = (r * 32 * steps + (end_r - r) * offset) * scale / (20 * steps);
                        self.ink_dot(prev.0 + dx * i / steps, prev.1 + dy * i / steps, radius);
                    }
                    prev = next;
                }
                left -= len;
                (x, y, r) = (e, f, end_r);
            }
        }
    }

    // Signed 1/16 pixel coordinates, with edge coverage over one native pixel.
    fn ink_dot(&self, x: i32, y: i32, r: i32) {
        let ink=super::wallpaper_ink();
        let ox = (WIDTH / 2 - 280) * self.scale;
        let oy = (HEIGHT / 2 - 100) * self.scale;
        let inside = (r - 8).max(0).pow(2);
        let outside = (r + 8).pow(2);
        for v in (y - r - 8).max(0) / 16..=((y + r + 8) / 16).min(200 * self.scale as i32 - 1) {
            let dy2 = (v * 16 + 8 - y).pow(2);
            for u in (x - r - 8).max(0) / 16..=((x + r + 8) / 16).min(560 * self.scale as i32 - 1) {
                let d = dy2 + (u * 16 + 8 - x).pow(2);
                if d >= outside {
                    continue;
                }
                let (px, py) = (ox + u as usize, oy + v as usize);
                let color = if d <= inside {
                    ink
                } else {
                    blend(
                        self.get(px, py),
                        ink,
                        ((outside - d) * 255 / (outside - inside)) as u32,
                    )
                };
                self.set(px, py, color);
            }
        }
    }
}
