//! Interruptible desktop transitions. Capture only unlocked scenes, without the
//! software pointer. Free pointer motion never invalidates the snapshots.
use super::{
    Canvas, Page, Placement, Rect, View,
    compositor::union,
    performance::now_millis,
    shell::mix_pixels,
    windows::{App, Windows},
};
use alloc::vec::Vec;

#[derive(Clone, Copy)]
struct Scene {
    page: Page,
    id: usize,
    focus: Option<App>,
    frame: Option<Rect>,
    visible: u8,
    hidden: u8,
    managed: bool,
}

#[derive(Clone, Copy)]
enum Effect {
    Dissolve,
    Resize {
        old: Rect,
        new: Rect,
    },
    Window {
        frame: Rect,
        tile: Option<Rect>,
        closing: bool,
    },
}

fn physical(r: Rect, scale: usize) -> Rect {
    Rect::new(r.x * scale, r.y * scale, r.w * scale, r.h * scale)
}

fn target(mask: u8, app: App, scale: usize) -> Option<Rect> {
    App::hidden_tiles(mask)
        .find(|(id, _)| *id == app)
        .map(|(_, r)| physical(r, scale))
}

impl Scene {
    fn transition(self, next: Self, scale: usize) -> Option<(Rect, Effect)> {
        // A floating drag can also change the rail gutter at the left
        // edge. Animate only a change involving a managed layout.
        if self.focus == next.focus
            && (self.managed || next.managed)
            && let (Some(old), Some(new)) = (self.frame, next.frame)
            && old != new
        {
            return Some((union(old, new), Effect::Resize { old, new }));
        }
        if (self.page, self.id, self.focus) == (next.page, next.id, next.focus) {
            return None;
        }
        // Check the departing window first. Minimising can also raise a
        // different window, without that second window having been opened.
        let operation = if let (Some(app), Some(frame)) = (self.focus, self.frame)
            && next.visible & (1 << app as usize) == 0
        {
            Some((frame, target(next.hidden, app, scale), true))
        } else if let (Some(app), Some(frame)) = (next.focus, next.frame)
            && self.visible & (1 << app as usize) == 0
        {
            Some((frame, target(self.hidden, app, scale), false))
        } else {
            None
        };
        if let Some((frame, tile, closing)) = operation {
            let area = tile.map_or(frame, |r| union(frame, r));
            return Some((
                area,
                Effect::Window {
                    frame,
                    tile,
                    closing,
                },
            ));
        }
        // Existing windows change their stacking order, or an in-place page
        // changes. Only pixels that differ between the scenes need blending.
        let r = union(self.frame?, next.frame?);
        Some((r, Effect::Dissolve))
    }
}

pub(super) struct Motion {
    previous: Option<Scene>,
    area: Option<Rect>,
    effect: Effect,
    from: Vec<u32>,
    to: Vec<u32>,
    started: u64,
    last_phase: u32,
    last_slot: u32,
    refresh_hover: bool,
}

fn ease(t: u32) -> u32 {
    (t * t * (768 - 2 * t) + 32768) >> 16
}

fn lerp(a: usize, b: usize, t: usize) -> usize {
    (a * (256 - t) + b * t + 128) >> 8
}

impl Motion {
    pub(super) const fn new() -> Self {
        Self {
            previous: None,
            area: None,
            effect: Effect::Dissolve,
            from: Vec::new(),
            to: Vec::new(),
            started: 0,
            last_phase: 0,
            last_slot: 0,
            refresh_hover: false,
        }
    }

    fn duration(&self) -> u64 {
        match self.effect {
            Effect::Window { tile: Some(_), .. } => 260,
            Effect::Window { .. } => 175,
            Effect::Dissolve => 135,
            Effect::Resize { .. } => 220,
        }
    }

    fn fits(c: &Canvas, r: Rect) -> bool {
        c.clip.x == 0
            && c.clip.y == 0
            && c.stride >= c.clip.w
            && r.w > 0
            && r.h > 0
            && r.x + r.w <= c.clip.w
            && r.y + r.h <= c.clip.h
    }

    fn capture(dst: &mut Vec<u32>, c: &Canvas, r: Rect, half: bool) {
        dst.clear();
        // A large resize needs the old desktop only behind the travelling
        // frame. Store that background at half density. The final frame,
        // including the interrupted path, always retains every native pixel.
        if half {
            for y in (r.y..r.y + r.h).step_by(2) {
                for x in (r.x..r.x + r.w).step_by(2) {
                    dst.push(c.get(x, y));
                }
            }
            return;
        }
        for y in r.y..r.y + r.h {
            let offset = y * c.stride + r.x;
            // Full scanout verified by fits. Neither buffer aliases the scanout.
            unsafe {
                dst.extend_from_slice(core::slice::from_raw_parts(c.pixels.add(offset), r.w));
            }
        }
    }

    fn render(&mut self, c: &Canvas, t: u32) {
        let Some(r) = self.area else { return };
        let half = r.w * r.h > 1_700_000;
        let resized = matches!(self.effect, Effect::Resize { .. });
        let old_len = if half {
            r.w.div_ceil(2) * r.h.div_ceil(2)
        } else {
            r.w * r.h
        };
        if !Self::fits(c, r)
            || self.from.len() != old_len
            || self.to.len() != r.w * r.h
            || half && !resized
        {
            self.area = None;
            return;
        }
        let mut background = &self.from;
        let mut foreground = &self.to;
        let mut src = r;
        let mut dst = r;
        let mut contraction = 0;
        let mut alpha = t;
        let mut funnel = false;
        if let Effect::Window {
            frame,
            tile,
            closing,
        } = self.effect
        {
            src = frame;
            if closing {
                core::mem::swap(&mut background, &mut foreground);
            }
            contraction = if closing {
                t as usize
            } else {
                256 - t as usize
            };
            if let Some(icon) = tile {
                dst = icon;
                funnel = true;
                // Keep the image opaque along the curved path, fading only
                // over the final stretch as it meets its own shelf button.
                alpha = ((256 - contraction) * 4).min(256) as u32;
            } else {
                let (dx, dy) = (frame.w / 24, frame.h / 24);
                dst = Rect::new(
                    frame.x + dx,
                    frame.y + dy,
                    frame.w - 2 * dx,
                    frame.h - 2 * dy,
                );
                alpha = 256 - contraction as u32;
            }
        }
        if let Effect::Resize { old, new } = self.effect {
            src = new;
            dst = old;
            contraction = 256 - t as usize;
            alpha = 256;
            background = &self.to;
        }
        let top = lerp(src.y, dst.y, contraction);
        let height = lerp(src.h, dst.h, contraction).max(1);
        for row in 0..r.h {
            let y = r.y + row;
            let start = row * r.w;
            // All row spans were checked against the current scanout.
            let out =
                unsafe { core::slice::from_raw_parts_mut(c.pixels.add(y * c.stride + r.x), r.w) };
            if t == 256 {
                out.copy_from_slice(&self.to[start..start + r.w]);
                continue;
            }
            let base = &background[start..start + r.w];
            if matches!(self.effect, Effect::Dissolve) {
                for ((pixel, &a), &b) in out
                    .iter_mut()
                    .zip(base)
                    .zip(&foreground[start..start + r.w])
                {
                    *pixel = if a == b { b } else { mix_pixels(a, b, t) };
                }
                continue;
            }
            if resized {
                // Outside the destination the new scene is already correct.
                // Inside it, reveal the previous desktop until the moving
                // edge covers it. Their common interior is always covered.
                out.copy_from_slice(base);
                if y >= src.y && y < src.y + src.h {
                    let begin = src.x - r.x;
                    let end = begin + src.w;
                    if half {
                        let offset = (row / 2) * r.w.div_ceil(2);
                        for (col, pixel) in out[begin..end].iter_mut().enumerate() {
                            *pixel = self.from[offset + (begin + col) / 2];
                        }
                    } else {
                        out[begin..end].copy_from_slice(&self.from[start + begin..start + end]);
                    }
                }
            }
            if y < top || y >= top + height {
                if !resized {
                    out.copy_from_slice(base);
                }
                continue;
            }
            // Bottom rows are pulled toward the shelf first. The same curve
            // reverses for restore. Compute all geometry once per scanline.
            let v = y - top;
            let k = if funnel {
                let bend = ease((v * 256 / height) as u32) as i32 * 2 - 256;
                let p = contraction as i32;
                (p + ((p * (256 - p) * bend) >> 16)).clamp(0, 256) as usize
            } else {
                contraction
            };
            let x = lerp(src.x, dst.x, k) - r.x;
            let width = lerp(src.w, dst.w, k).max(1).min(r.w - x);
            let sample_y = super::shell::sample_axis(v, src.h, height);
            let sy = src.y - r.y + (sample_y >> 8);
            let fy = (sample_y & 255) as u32;
            let offset = sy * r.w + src.x - r.x;
            let source = &foreground[offset..offset + src.w];
            let below = if (sample_y >> 8) + 1 < src.h {
                &foreground[offset + r.w..offset + r.w + src.w]
            } else {
                source
            };
            if !resized {
                out[..x].copy_from_slice(&base[..x]);
                out[x + width..].copy_from_slice(&base[x + width..]);
            }
            // Fixed-point centre sampling. No division in the pixel loop.
            let step = (src.w << 16) / width;
            let mut phase = (step / 2).saturating_sub(32768);
            for (pixel, &under) in out[x..x + width].iter_mut().zip(&base[x..x + width]) {
                let i = phase >> 16;
                let j = (i + 1).min(src.w - 1);
                let fx = ((phase >> 8) & 255) as u32;
                let color =
                    if source[i] == source[j] && source[i] == below[i] && source[i] == below[j] {
                        source[i]
                    } else {
                        mix_pixels(
                            mix_pixels(source[i], source[j], fx),
                            mix_pixels(below[i], below[j], fx),
                            fy,
                        )
                    };
                *pixel = if alpha == 256 {
                    color
                } else {
                    mix_pixels(under, color, alpha)
                };
                phase += step;
            }
        }
        if t == 256 {
            self.area = None;
        }
    }
}

impl View {
    pub(crate) fn in_transition(&self) -> bool {
        self.motion.area.is_some()
    }

    fn compose_transition(&mut self, c: &Canvas, t: u32) {
        if let Some(old) = self.pointer {
            self.pointer_backing.restore(c, old);
        }
        self.motion.render(c, t);
        if let Some(cursor) = self.pointer {
            self.pointer_backing.draw(c, cursor, |x, y| c.get(x, y));
        }
    }

    pub(crate) fn finish_transition(&mut self) -> bool {
        if !self.in_transition() {
            return false;
        }
        if let Some(c) = Canvas::current()
            && self.base == c.pixels.addr()
            && self.scale == c.scale
        {
            self.compose_transition(&c, 256);
        }
        self.motion.area = None;
        true
    }

    pub(crate) fn transition_hover_due(&self) -> bool {
        self.motion.refresh_hover && !self.in_transition()
    }

    pub(crate) fn step_transition(&mut self, pointer: (i32, i32)) {
        let Some(r) = self.motion.area else { return };
        let Some(c) = Canvas::current() else {
            self.motion.area = None;
            return;
        };
        if self.base != c.pixels.addr() || self.scale != c.scale || !Motion::fits(&c, r) {
            self.motion = Motion::new();
            return;
        }
        // Post just the cursor footprints first. Even a long resize must not
        // keep an incoming pointer report waiting behind a full-frame blend.
        if let Some(old) = self.pointer
            && pointer != (old.point.0 as i32, old.point.1 as i32)
        {
            let next = Placement::at(pointer, self.contextual_arrow(pointer.0));
            crate::virtio_gpu::begin_frame();
            self.pointer_backing.move_to(&c, old, next);
            self.pointer = Some(next);
            self.motion.refresh_hover = true;
            crate::virtio_gpu::present();
        }
        let duration = self.motion.duration();
        let elapsed = now_millis()
            .saturating_sub(self.motion.started)
            .min(duration);
        // Limit CPU composition to one pass per 240 Hz time slice. Pointer
        // presentation above and the exact final image bypass this limit.
        let slot = (elapsed * 240 / 1000) as u32;
        if elapsed != duration && slot == self.motion.last_slot { return; }
        self.motion.last_slot = slot;
        let progress = if elapsed == duration {
            256
        } else {
            let mut u = (elapsed * 256 / duration) as u32;
            if matches!(self.motion.effect, Effect::Resize { .. }) {
                // Faster first half with a soft, monotonic landing.
                u += u * (256 - u) / 512;
            }
            ease(u).clamp(1, 255)
        };
        // Input can outpace the animation clock. Identical eased phases
        // produce the same pixels, including when the pointer just moved.
        if progress == self.motion.last_phase { return; }
        self.motion.last_phase = progress;
        crate::virtio_gpu::begin_frame();
        self.compose_transition(&c, progress);
        crate::virtio_gpu::cursor_damage(r.x as u16, r.y as u16, r.w as u16, r.h as u16);
        crate::virtio_gpu::present();
    }

    pub(crate) fn before_scene(&mut self, w: &Windows, page: Page, id: usize, unlocked: bool) {
        self.motion.refresh_hover = false;
        if !unlocked {
            self.motion = Motion::new();
            return;
        }
        let Some(c) = Canvas::current() else { return };
        let focus = w.focused();
        let next = Scene {
            page,
            id,
            focus,
            frame: focus.map(|a| physical(w.frame(a), c.scale)),
            visible: w.visible().fold(0, |bits, a| bits | (1 << a as usize)),
            hidden: w.hidden_mask(),
            managed: focus.is_some_and(|a| w.maximized(a) || w.tiled(a)),
        };
        let previous = self.motion.previous.replace(next);
        if w.dragging().is_some() || self.base != c.pixels.addr() || self.scale != c.scale {
            return;
        }
        // The first desktop paint follows the login guard, which deliberately
        // did not capture anything. Its first launch is already safe to animate.
        let previous = match previous {
            Some(scene) => scene,
            None if self.page == Some(Page::Desktop) => Scene {
                page: Page::Desktop,
                id: 0,
                focus: None,
                frame: None,
                visible: 0,
                hidden: 0,
                managed: false,
            },
            _ => return,
        };
        let Some((r, effect)) = previous.transition(next, c.scale) else {
            return;
        };
        let count = r.w * r.h;
        let half = count > 1_700_000;
        if !Motion::fits(&c, r)
            || count > 2400 * 1440
            || half && !matches!(effect, Effect::Resize { .. })
        {
            return;
        }
        let old_len = if half {
            r.w.div_ceil(2) * r.h.div_ceil(2)
        } else {
            count
        };
        for (buf, n) in [
            (&mut self.motion.from, old_len),
            (&mut self.motion.to, count),
        ] {
            buf.clear();
            if buf.try_reserve_exact(n).is_err() {
                return;
            }
        }
        if let Some(old) = self.pointer {
            self.pointer_backing.restore(&c, old);
        }
        Motion::capture(&mut self.motion.from, &c, r, half);
        self.motion.area = Some(r);
        self.motion.effect = effect;
    }

    pub(crate) fn after_scene(&mut self) {
        let Some(r) = self.motion.area else { return };
        let Some(c) = Canvas::current() else {
            self.motion.area = None;
            return;
        };
        if !Motion::fits(&c, r) || self.base != c.pixels.addr() || self.scale != c.scale {
            self.motion = Motion::new();
            return;
        }
        if let Some(cursor) = self.pointer {
            self.pointer_backing.restore(&c, cursor);
        }
        Motion::capture(&mut self.motion.to, &c, r, false);
        crate::virtio_gpu::begin_frame();
        self.motion.started = now_millis();
        self.motion.last_phase = 1;
        self.motion.last_slot = 0;
        self.compose_transition(&c, 1);
    }
}
