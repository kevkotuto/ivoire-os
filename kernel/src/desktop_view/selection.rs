//! A region capture freezes the clean scanout. Only the previous sight and
//! four narrow border strips are restored as the pointer moves.
use super::{Canvas, Font, Rect, View};
use alloc::{format, vec::Vec};

type Point = (usize, usize);

pub(crate) struct Selection {
    frame: Vec<u32>,
    scale: usize,
    start: Option<Point>,
    painted: Option<(Point, Option<Rect>)>,
}

fn rectangle(a: Point, b: Point) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        a.0.abs_diff(b.0) + 1,
        a.1.abs_diff(b.1) + 1,
    )
}

fn strips(r: Rect) -> [Rect; 4] {
    let (w, h) = (r.w.min(2), r.h.min(2));
    [
        Rect::new(r.x, r.y, r.w, h),
        Rect::new(r.x, r.y + r.h - h, r.w, h),
        Rect::new(r.x, r.y, w, r.h),
        Rect::new(r.x + r.w - w, r.y, w, r.h),
    ]
}

fn label_origin((x, y): Point) -> Point {
    (
        if x + 52 < super::ui_width() {
            x + 9
        } else {
            x.saturating_sub(49)
        },
        if y + 36 < super::ui_height() {
            y + 4
        } else {
            y.saturating_sub(33)
        },
    )
}

impl Selection {
    pub(crate) fn begin(view: &mut View) -> Option<Self> {
        view.finish_transition();
        let c = Canvas::current()?;
        let width = super::ui_width() * c.scale;
        let height = super::ui_height() * c.scale;
        let mut frame = Vec::new();
        frame.try_reserve_exact(width * height).ok()?;
        if let Some(cursor) = view.pointer.take() {
            view.pointer_backing.restore(&c, cursor);
        }
        for y in 0..height {
            for x in 0..width {
                frame.push(c.get(x, y));
            }
        }
        Some(Self {
            frame,
            scale: c.scale,
            start: None,
            painted: None,
        })
    }

    pub(crate) fn press(&mut self, x: usize, y: usize) {
        self.start = Some((x, y));
    }

    fn restore(&self, c: &Canvas, r: Rect) {
        let width = super::ui_width() * self.scale;
        for y in r.y * self.scale..(r.y + r.h).min(super::ui_height()) * self.scale {
            for x in r.x * self.scale..(r.x + r.w).min(super::ui_width()) * self.scale {
                c.set(x, y, self.frame[y * width + x]);
            }
        }
    }

    pub(crate) fn draw(&mut self, x: usize, y: usize) -> bool {
        let Some(c) = Canvas::current() else {
            return false;
        };
        let point = (x, y);
        let selection = self.start.map(|a| rectangle(a, point));
        if self.painted == Some((point, selection)) {
            return false;
        }
        if let Some((old, previous)) = self.painted {
            self.restore(
                &c,
                Rect::new(old.0.saturating_sub(13), old.1.saturating_sub(13), 27, 27),
            );
            let (lx, ly) = label_origin(old);
            self.restore(
                &c,
                Rect::new(lx.saturating_sub(2), ly.saturating_sub(2), 47, 35),
            );
            if let Some(r) = previous {
                for edge in strips(r) {
                    self.restore(&c, edge);
                }
            }
        }
        if let Some(r) = selection {
            for edge in strips(r) {
                c.fill(edge, 0x39393d);
            }
            c.fill(Rect::new(r.x, r.y, r.w, 1), 0xffffff);
            c.fill(Rect::new(r.x, r.y, 1, r.h), 0xffffff);
            c.fill(Rect::new(r.x + r.w - 1, r.y, 1, r.h), 0xffffff);
            c.fill(Rect::new(r.x, r.y + r.h - 1, r.w, 1), 0xffffff);
        }
        let s = c.scale as i32;
        let cx = x as i32 * s;
        let cy = y as i32 * s;
        for dy in -12 * s..=12 * s {
            for dx in -12 * s..=12 * s {
                let (px, py) = (cx + dx, cy + dy);
                if px < 0 || py < 0 || px >= super::ui_width() as i32 * s || py >= super::ui_height() as i32 * s {
                    continue;
                }
                let dist = dx * dx + dy * dy;
                let axis = dx.abs().min(dy.abs());
                let ring = (dist - 36 * s * s).abs();
                let color = if (axis * 2 < s + 1 || ring < 6 * s * s) && dist > s * s {
                    0x28282b
                } else if axis <= s || ring < 13 * s * s {
                    0xffffff
                } else {
                    continue;
                };
                c.set(px as usize, py as usize, color);
            }
        }
        let (lx, ly) = label_origin(point);
        let (a, b) = selection.map_or((x, y), |r| (r.w, r.h));
        for (v, baseline) in [(a, ly + 12), (b, ly + 25)] {
            let value = format!("{}", v * self.scale);
            for (ox, oy) in [(0, 1), (2, 1), (1, 0), (1, 2)] {
                c.label(lx + ox, baseline + oy, &value, Font::Caption, 0xffffff);
            }
            c.label(lx + 1, baseline + 1, &value, Font::Caption, 0x242428);
        }
        if let Some((old, _)) = self.painted {
            let anchor = self.start.unwrap_or(point);
            let left = x.min(old.0).min(anchor.0).saturating_sub(52);
            let top = y.min(old.1).min(anchor.1).saturating_sub(38);
            let right = (x.max(old.0).max(anchor.0) + 54).min(super::ui_width());
            let bottom = (y.max(old.1).max(anchor.1) + 40).min(super::ui_height());
            let s = self.scale;
            crate::virtio_gpu::cursor_damage(
                (left * s) as u16,
                (top * s) as u16,
                ((right - left) * s) as u16,
                ((bottom - top) * s) as u16,
            );
        }
        self.painted = Some((point, selection));
        true
    }

    pub(crate) fn finish(self, x: usize, y: usize) -> Option<Result<(), u64>> {
        let a = self.start?;
        if a == (x, y) {
            return None;
        }
        let r = rectangle(a, (x, y));
        Some(crate::desktop_capture::save(
            r.x * self.scale,
            r.y * self.scale,
            r.w * self.scale,
            r.h * self.scale,
            super::ui_width() * self.scale,
            &self.frame,
        ))
    }
}
