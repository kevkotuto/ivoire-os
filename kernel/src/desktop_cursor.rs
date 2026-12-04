//! Cursor geometry in sixteenths of a logical pixel.
const UNIT: i32 = 16;
pub(super) const EXTENT: usize = 22;
const COMPACT: usize = 18;
const CENTER: i32 = COMPACT as i32 * UNIT / 2;
const COLORS: [u32; 4] = [0xf57e20, 0xffffff, 0x07805b, 0x666970];
const INK: usize = 3;
const ORANGE: usize = 0;
const WHITE: usize = 1;
const GREEN: usize = 2;
const SAMPLES: usize = 16;
const PIXELS_1X: usize = COMPACT * COMPACT;
const PIXELS_2X: usize = PIXELS_1X * 4;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Shape {
    Arrow,
    Text,
    Busy(u8),
}

impl Shape {
    pub(super) const fn extent(self) -> usize {
        match self { Self::Arrow => EXTENT, _ => COMPACT }
    }

    pub(super) const fn offset(self) -> i32 {
        match self {
            Self::Arrow => 0,
            Self::Text | Self::Busy(_) => -(COMPACT as i32 / 2),
        }
    }

    pub(super) fn coverage(self, column: usize, row: usize, scale: usize) -> Coverage {
        let index = row * self.extent() * scale + column;
        match (self, scale) {
            (Self::Arrow, 1) => ARROW_1X[index],
            (Self::Arrow, _) => ARROW_2X[index],
            (Self::Text, 1) => TEXT_1X[index],
            (Self::Text, _) => TEXT_2X[index],
            (Self::Busy(phase), 1) => wheel_coverage(&WHEEL_1X[index], phase),
            (Self::Busy(phase), _) => wheel_coverage(&WHEEL_2X[index], phase),
        }
    }
}

static ARROW_1X: [Coverage; EXTENT * EXTENT] = static_mask(Shape::Arrow, 1);
static ARROW_2X: [Coverage; EXTENT * EXTENT * 4] = static_mask(Shape::Arrow, 2);
static TEXT_1X: [Coverage; PIXELS_1X] = static_mask(Shape::Text, 1);
static TEXT_2X: [Coverage; PIXELS_2X] = static_mask(Shape::Text, 2);
static WHEEL_1X: [[u16; SAMPLES]; PIXELS_1X] = wheel_mask(1);
static WHEEL_2X: [[u16; SAMPLES]; PIXELS_2X] = wheel_mask(2);

// Four-by-four samples per physical pixel, taken from the logical geometry at
// the target density. Cache stationary shapes and the wheel's curved blades.
const fn sample_point(index: usize, sample: usize, scale: usize, extent: usize) -> (i32, i32) {
    let stride = extent * scale;
    let step = UNIT / scale as i32;
    let x = (index % stride) as i32 * step;
    let y = (index / stride) as i32 * step;
    (
        x + (1 + 2 * (sample % 4) as i32) * step / 8,
        y + (1 + 2 * (sample / 4) as i32) * step / 8,
    )
}

const fn static_mask<const N: usize>(shape: Shape, scale: usize) -> [Coverage; N] {
    let mut mask = [Coverage(0); N];
    let mut index = 0;
    while index < N {
        let mut sample = 0;
        let mut weights = [0; 4];
        while sample < SAMPLES {
            let (x, y) = sample_point(index, sample, scale, shape.extent());
            let ink = match shape {
                Shape::Arrow => arrow((x * 5 + 2) / 6, (y * 5 + 2) / 6),
                Shape::Text => text(x - CENTER, y - CENTER),
                Shape::Busy(_) => None,
            };
            if let Some(ink) = ink {
                weights[ink] += 1;
            }
            sample += 1;
        }
        mask[index] = Coverage::with_ink(weights, if matches!(shape, Shape::Text) { 0x242428 } else { COLORS[INK] });
        index += 1;
    }
    mask
}

const fn wheel_mask<const N: usize>(scale: usize) -> [[u16; SAMPLES]; N] {
    let mut mask = [[0; SAMPLES]; N];
    let mut index = 0;
    while index < N {
        let mut sample = 0;
        while sample < SAMPLES {
            let (x, y) = sample_point(index, sample, scale, COMPACT);
            mask[index][sample] = wheel_sample(x - CENTER, y - CENTER);
            sample += 1;
        }
        index += 1;
    }
    mask
}

// Store a group's RGB and 0..16 opacity together. Stationary sprites are composited
// at compile time, so fully covered pixels in a moving arrow need only one store.
#[derive(Clone, Copy)]
pub(super) struct Coverage(u32);

impl Coverage {
    const fn from_weights(weights: [u32; 4]) -> Self {
        Self::with_ink(weights, COLORS[INK])
    }

    const fn with_ink(weights: [u32; 4], ink: u32) -> Self {
        let count = weights[0] + weights[1] + weights[2] + weights[3];
        if count == 0 {
            return Self(0);
        }
        let mut color = 0;
        let mut shift = 0;
        while shift < 24 {
            let mut sum = 0;
            let mut i = 0;
            while i < COLORS.len() {
                let source = if i == INK { ink } else { COLORS[i] };
                sum += ((source >> shift) & 255) * weights[i];
                i += 1;
            }
            color |= ((sum + count / 2) / count) << shift;
            shift += 8;
        }
        Self(color | count << 24)
    }

    pub(super) fn is_clear(&self) -> bool {
        self.0 == 0
    }

    pub(super) fn over(self, background: u32) -> u32 {
        let alpha = self.0 >> 24;
        let color = self.0 & 0xffffff;
        if alpha == SAMPLES as u32 {
            return color;
        }
        let inverse = SAMPLES as u32 - alpha;
        let rb = ((background & 0xff00ff) * inverse + (color & 0xff00ff) * alpha + 0x080008) >> 4;
        let g = ((background & 0xff00) * inverse + (color & 0xff00) * alpha + 0x0800) >> 4;
        (rb & 0xff00ff) | (g & 0xff00)
    }
}

// Outline of the compact four-corner pointer. Its upper-left vertex is the hotspot.
const ARROW: [(i32, i32); 4] = [(25, 25), (235, 116), (135, 141), (85, 243)];

const fn arrow(x: i32, y: i32) -> Option<usize> {
    let mut inside = false;
    let mut near_outline = false;
    let mut near_fill = false;
    let mut index = 0;
    while index < ARROW.len() {
        let (ax, ay) = ARROW[index];
        let (bx, by) = ARROW[(index + 1) % ARROW.len()];
        let (dx, dy) = (bx - ax, by - ay);
        let (vx, vy) = (x - ax, y - ay);
        let cross = dx * vy - dy * vx;
        if (ay > y) != (by > y) && (cross > 0) == (dy > 0) {
            inside = !inside;
        }

        // Distance to a segment, including both rounded end caps. Compare
        // squared distances against the thresholds without a square root.
        let length = dx * dx + dy * dy;
        let projected = dx * vx + dy * vy;
        let (distance, scale) = if projected <= 0 {
            ((vx * vx + vy * vy) as i64, 1)
        } else if projected >= length {
            let (tx, ty) = (x - bx, y - by);
            ((tx * tx + ty * ty) as i64, 1)
        } else {
            (cross as i64 * cross as i64, length as i64)
        };
        near_fill |= distance <= 8 * 8 * scale;
        near_outline |= distance <= 27 * 27 * scale;
        index += 1;
    }
    if inside || near_fill {
        Some(INK)
    } else if near_outline {
        Some(WHITE)
    } else {
        None
    }
}

const fn text(x: i32, y: i32) -> Option<usize> {
    let x = x.abs();
    let y = y.abs();
    // Two flared tips join the hairline stem. The small hollow square
    // marks the exact insertion point even over a dark glyph.
    let square = if x > y { x } else { y };
    if square <= 23 { return Some(if square >= 10 { INK } else { WHITE }); }
    let ring = (x - 58) * (x - 58) + (y - 70) * (y - 70);
    let arc = x <= 58 && y >= 70;
    if (x <= 8 && y <= 72) || (arc && ring >= 49*49 && ring <= 67*67) {
        Some(INK)
    } else if (x <= 17 && y <= 75) || square <= 30 || (arc && ring >= 42*42 && ring <= 74*74) {
        Some(WHITE)
    } else { None }
}

// atan(i/32), in units of a 256-step revolution, rounded to the nearest step.
const OCTANT: [u8; 33] = [
    0, 1, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 25, 26, 27,
    28, 29, 29, 30, 31, 31, 32,
];

// Store each in-disc sample's twisted angle. Turning this fixed angular field
// rotates six continuous blades. The high bit distinguishes ink from transparent pixels.
const fn wheel_sample(x: i32, y: i32) -> u16 {
    const RADIUS: i32 = 137;
    let distance = x * x + y * y;
    if distance > RADIUS * RADIUS {
        return 0;
    }
    let (ax, ay) = (x.abs(), y.abs());
    let (minor, major) = if ax < ay { (ax, ay) } else { (ay, ax) };
    let small = OCTANT[((minor * 32 + major / 2) / if major == 0 { 1 } else { major }) as usize];
    let quadrant = if ax >= ay { small } else { 64 - small };
    let angle = match (x < 0, y < 0) {
        (false, false) => quadrant,
        (true, false) => 128 - quadrant,
        (true, true) => 128 + quadrant,
        (false, true) => 0u8.wrapping_sub(quadrant),
    };
    let bend = (38 * distance / (RADIUS * RADIUS)) as u8;
    0x100 | angle.wrapping_add(bend) as u16
}

fn wheel_coverage(samples: &[u16; SAMPLES], phase: u8) -> Coverage {
    let mut weights = [0; 4];
    for &sample in samples {
        if sample != 0 {
            let angle = (sample as u8).wrapping_sub(phase);
            let blade = usize::from(angle) * 6 / 256;
            weights[blade % 3] += 1;
        }
    }
    Coverage::from_weights(weights)
}
