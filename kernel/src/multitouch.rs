//! Type B multitouch. One recognizer per transport, evaluated at SYN_REPORT.
//! Positions are in thousandths of the advertised touch surface.
const SLOT: u16 = 0x2f;
const X: u16 = 0x35;
const Y: u16 = 0x36;
const TRACKING: u16 = 0x39;
const UNKNOWN: i16 = -1;

#[derive(Clone, Copy)]
struct Finger {
    id: i32,
    x: i16,
    y: i16,
    start_x: i16,
    start_y: i16,
}

const EMPTY: Finger = Finger {
    id: -1,
    x: UNKNOWN,
    y: UNKNOWN,
    start_x: 0,
    start_y: 0,
};

pub(crate) struct Touch {
    axes: [(i32, i32); 2],
    fingers: [Finger; 32],
    last_slot: usize,
    slot: usize,
    tracking: bool,
    consumed: bool,
}

fn position((min, max): (i32, i32), value: i32) -> i16 {
    let offset = i64::from(value.clamp(min, max)) - i64::from(min);
    (offset * 1000 / (i64::from(max) - i64::from(min))) as i16
}

impl Touch {
    pub(crate) fn new((last_slot, axes): (usize, [(i32, i32); 2])) -> Self {
        Self {
            axes,
            last_slot,
            slot: 0,
            fingers: [EMPTY; 32],
            tracking: false,
            consumed: false,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.fingers.fill(EMPTY);
        // After SYN_DROPPED even the current slot is unknown.
        self.slot = usize::MAX;
        self.tracking = false;
        self.consumed = false;
    }

    fn update(&mut self, code: u16, value: i32) {
        if code == SLOT {
            self.slot = value as usize;
            if self.slot > self.last_slot {
                self.reset();
            }
            return;
        }
        let Some(f) = self.fingers.get_mut(self.slot) else {
            return;
        };
        match code {
            TRACKING if f.id != value => {
                // Linux can omit an unchanged coordinate even when reusing a slot.
                f.id = value;
                if self.tracking {
                    self.consumed = true;
                }
            }
            X => f.x = position(self.axes[0], value),
            Y => f.y = position(self.axes[1], value),
            _ => {}
        }
    }

    /// Suppress legacy ABS_X/Y cursor motion during and just after a swipe.
    /// Return the direction of the target desktop, opposite the fingers.
    pub(crate) fn report(&mut self, events: &[u64]) -> (bool, Option<bool>) {
        let suppress = self.tracking || self.consumed;
        for &event in events {
            if event as u16 == 3 {
                self.update((event >> 16) as u16, (event >> 32) as i32);
            }
        }
        let fingers = &mut self.fingers[..=self.last_slot];
        let count = fingers.iter().filter(|f| f.id >= 0).count();
        if count == 0 {
            self.tracking = false;
            self.consumed = false;
            return (suppress, None);
        }
        if count > 3 {
            self.consumed = true;
        }
        if self.consumed || count != 3 {
            return (self.consumed, None);
        }

        let mut ids = [-1; 3];
        let mut dx = 0;
        let mut dy = 0;
        let mut left = true;
        let mut right = true;
        for (i, f) in fingers.iter_mut().filter(|f| f.id >= 0).enumerate() {
            if f.x == UNKNOWN || f.y == UNKNOWN || ids[..i].contains(&f.id) {
                return (true, None);
            }
            ids[i] = f.id;
            if !self.tracking {
                f.start_x = f.x;
                f.start_y = f.y;
            }
            let x = f.x - f.start_x;
            dx += x;
            dy += (f.y - f.start_y).abs();
            left &= x <= -60;
            right &= x >= 60;
        }
        self.tracking = true;
        // Lock a vertical gesture out until every finger has lifted. Require
        // 12% centroid travel, and movement of all three in the same direction.
        if dy >= 300 && dy >= dx.abs() {
            self.consumed = true;
        }
        if (left || right) && dx.abs() >= 360 && dx.abs() >= 2 * dy {
            self.consumed = true;
            return (true, Some(left));
        }
        (true, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pad() -> Touch {
        Touch::new((9, [(-500, 1500), (0, 1000)]))
    }
    fn abs(code: u16, value: i32) -> u64 {
        ((value as u64) << 32) | ((code as u64) << 16) | 3
    }
    fn down(p: &mut Touch, n: i32) {
        for i in 0..n {
            assert_eq!(
                p.report(&[
                    abs(SLOT, i),
                    abs(TRACKING, 10 + i),
                    abs(X, 500),
                    abs(Y, 250)
                ])
                .1,
                None
            );
        }
    }
    fn slide(p: &mut Touch, x: i32) -> Option<bool> {
        p.report(&[
            abs(SLOT, 0),
            abs(X, x),
            abs(SLOT, 1),
            abs(X, x),
            abs(SLOT, 2),
            abs(X, x),
        ])
        .1
    }
    #[test]
    fn once_until_release_and_reverse() {
        let mut p = pad();
        down(&mut p, 3);
        assert_eq!(slide(&mut p, 300), None);
        assert_eq!(slide(&mut p, 240), Some(true));
        assert_eq!(slide(&mut p, 900), None);
        for i in 0..3 {
            p.report(&[abs(SLOT, i), abs(TRACKING, -1)]);
        }
        down(&mut p, 3);
        assert_eq!(slide(&mut p, 900), Some(false));
    }
    #[test]
    fn isolated_devices() {
        let (mut a, mut b) = (pad(), pad());
        down(&mut a, 2);
        down(&mut b, 1);
        assert_eq!(slide(&mut a, 900), None);
        assert_eq!(slide(&mut b, 900), None);
    }
    #[test]
    fn reject_vertical_pinch_and_four_fingers() {
        let mut p = pad();
        down(&mut p, 3);
        assert_eq!(p.report(&[abs(X, 1499)]).1, None);
        p.report(&[abs(Y, 950)]);
        assert_eq!(slide(&mut p, 900), None);
        let mut q = pad();
        down(&mut q, 4);
        q.report(&[abs(TRACKING, -1)]);
        assert_eq!(slide(&mut q, 900), None);
    }
    #[test]
    fn dropped_and_invalid_slot_discard_history() {
        let mut p = pad();
        down(&mut p, 3);
        p.reset();
        assert_eq!(slide(&mut p, 100), None);
        down(&mut p, 3);
        p.report(&[abs(SLOT, -1)]);
        assert_eq!(slide(&mut p, 900), None);
    }
}
