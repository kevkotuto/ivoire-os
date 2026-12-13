//! Reveal the task monitor from the status dock, keeping a pointer corridor to the detached button.
use super::{Canvas, Rect};
use alloc::vec::Vec;

pub(crate) const TRAY: Rect = Rect::new(662, 432, 126, 36);
const DAMAGE: Rect = Rect::new(617, 431, 61, 38);
const CORRIDOR: Rect = Rect::new(618, 425, 170, 48);
const DURATION: u8 = 24; // 240 ms, measured by the native 100 Hz clock.
const BREAK: u8 = 16;
fn bubble(phase: u8) -> (usize, usize) {
    let p = usize::from(phase);
    let n = usize::from(DURATION);
    let travel = 36 * p * p * (3 * n - 2 * p) / (n * n * n);
    (673 - travel, 6 + 9 * p / n)
}

pub(crate) struct Motion {
    pub(crate) phase: u8,
    goal: u8,
    tick: u64,
}
impl Motion {
    pub(crate) const fn new() -> Self {
        Self {
            phase: 0,
            goal: 0,
            tick: 0,
        }
    }
    pub(crate) fn sample(&mut self, x: i32, y: i32, enabled: bool) {
        let (x, y) = (
            x - (super::ui_width() - 800) as i32,
            y - (super::ui_height() - 480) as i32,
        );
        let now = crate::sched::now_ticks();
        let dt = now.saturating_sub(self.tick).min(u64::from(DURATION)) as u8;
        self.tick = now;
        if !enabled {
            self.phase = 0;
            self.goal = 0;
            return;
        }
        self.phase = if self.goal > 0 {
            self.phase.saturating_add(dt).min(DURATION)
        } else {
            self.phase.saturating_sub(dt)
        };
        let hot = TRAY.contains(x, y) || self.goal > 0 && CORRIDOR.contains(x, y);
        self.goal = if hot { DURATION } else { 0 };
    }
    pub(crate) fn running(&self) -> bool {
        self.phase != self.goal
    }
    pub(crate) fn hit(&self, x: i32, y: i32) -> bool {
        let (x, y) = (
            x - (super::ui_width() - 800) as i32,
            y - (super::ui_height() - 480) as i32,
        );
        let (center, radius) = bubble(self.phase);
        let hit = radius + 2;
        self.goal != 0
            && self.phase >= BREAK
            && Rect::new(center - hit, 450 - hit, 2 * hit + 1, 2 * hit + 1).contains(x, y)
    }
}

pub(super) struct Stamp {
    pub(super) phase: u8,
    drawn: u8,
    visible: bool,
    pixels: Vec<u32>,
}
impl Stamp {
    pub(super) const fn new() -> Self {
        Self {
            phase: 0,
            drawn: 0,
            visible: false,
            pixels: Vec::new(),
        }
    }
    pub(super) fn changed(&self) -> bool {
        self.phase != self.drawn
    }
    pub(super) fn restore(&self, c: &Canvas) {
        let c = c.translated(super::ui_width() - 800, super::ui_height() - 480);
        if self.drawn == 0 || self.pixels.is_empty() {
            return;
        }
        let w = DAMAGE.w * c.scale;
        for (i, pixel) in self.pixels.iter().copied().enumerate() {
            c.set(
                DAMAGE.x * c.scale + i % w,
                DAMAGE.y * c.scale + i / w,
                pixel,
            );
        }
    }
    pub(super) fn capture(&mut self, c: &Canvas, visible: bool) {
        self.drawn = 0;
        self.pixels.clear();
        self.visible = visible;
        self.paint(c);
    }
    pub(super) fn paint(&mut self, c: &Canvas) {
        self.restore(c);
        let c = c.translated(super::ui_width() - 800, super::ui_height() - 480);
        self.drawn = self.phase;
        if self.phase == 0 || !self.visible {
            return;
        }
        // Only an actually visible drop needs saved background pixels.
        if self.pixels.is_empty() {
            self.pixels.reserve(DAMAGE.w * DAMAGE.h * c.scale * c.scale);
            for y in DAMAGE.y * c.scale..(DAMAGE.y + DAMAGE.h) * c.scale {
                for x in DAMAGE.x * c.scale..(DAMAGE.x + DAMAGE.w) * c.scale {
                    self.pixels.push(c.get(x, y));
                }
            }
        }
        let p = usize::from(self.phase);
        let n = usize::from(DURATION);
        let (cx, radius) = bubble(self.phase);
        let glass = 0xe1f3fe;
        if self.phase < BREAK && cx < 673 {
            let span = 673 - cx;
            for x in cx..673 {
                let d = (2 * (x - cx)).abs_diff(span);
                let waist = (usize::from(BREAK) - p) * 5 / usize::from(BREAK);
                let height = waist + 6 * d * d / (span * span);
                if height > 0 {
                    c.fill(Rect::new(x, 450 - height, 1, 2 * height), glass);
                }
            }
        }
        c.dock_shape(
            Rect::new(cx - radius, 450 - radius, 2 * radius, 2 * radius),
            radius,
            glass,
            0xdbd7ea,
        );
        if self.phase >= BREAK {
            // Grow the monitor trace as the neck separates.
            let size = 10 + 10 * (p - usize::from(BREAK)) / (n - usize::from(BREAK));
            c.task_icon(cx - size / 2, 450 - size / 2, size);
        }
    }
}
