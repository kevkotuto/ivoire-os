//! Each application owns a raster surface. Moving or focusing a window reuses
//! those pixels; keyboard input updates only the focused application's surface.
use super::settings_hub::Settings;
use super::windows::{App, COUNT, DockVisibility, Layout, Windows};
use super::{
    Action, Canvas, ContextMenu, Font, INK, MUTED, Page, Placement, Rect, Shape, View, WHITE,
};
use alloc::vec::Vec;

struct Surface {
    pixels: Vec<u32>,
    page: Option<Page>,
    content: super::shell::Content,
    english: bool,
    performance: u64,
    task_metric: Option<usize>,
    process_count: usize,
    native_size: Option<(usize,usize)>,
    zip_pose: Option<(Rect,bool,u8)>,
    tabs_revision: u64,
    header_tabs: bool,
    text_selected: bool,
    settings: u64,
    minute: Option<u64>,
}
impl Surface {
    const EMPTY: Self = Self {
        pixels: Vec::new(),
        page: None,
        content: super::shell::Content::EMPTY,
        english: false,
        performance: 0,
        task_metric: None,
        process_count: 0,
        native_size: None,
        zip_pose:None,
        tabs_revision: 0,
        header_tabs: false,
        text_selected: false,
        settings: 0,
        minute: None,
    };

    fn raster(&self,app:App) -> Rect {
        self.native_size.map_or_else(||app.source(),|(w,h)| Rect::new(0,0,w,h))
    }

    fn canvas(&mut self, src: Rect, scale: usize) -> Canvas {
        let width = src.w * scale;
        let height = src.h * scale;
        self.pixels.resize(width * height, 0);
        Canvas {
            pixels: self.pixels.as_mut_ptr(),
            stride: width,
            scale,
            clip: Rect::new(src.x * scale, src.y * scale, width, height),
        }
    }
}
/// Clean scanout underneath the topmost dragged window, captured once per grab.
struct DragBackdrop {
    app: App,
    last: Rect,
    pixels: Vec<u32>,
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect::new(
        x,
        y,
        (a.x + a.w).max(b.x + b.w) - x,
        (a.y + a.h).max(b.y + b.h) - y,
    )
}

fn footprint(windows: &Windows, app: App, scale: usize) -> Rect {
    let frame = windows.frame(app);
    let r = windows.rail(app).map_or(frame, |rail| union(frame, rail));
    Rect::new(r.x * scale, r.y * scale, r.w * scale, r.h * scale)
}

impl DragBackdrop {
    fn capture(canvas: &Canvas, app: App, last: Rect) -> Option<Self> {
        let (width, height) = (super::WIDTH * canvas.scale, super::HEIGHT * canvas.scale);
        if canvas.clip != Rect::new(0, 0, width, height) || canvas.stride < width {
            return None;
        }
        let mut pixels: Vec<u32> = Vec::new();
        pixels.try_reserve_exact(width * height).ok()?;
        // Each valid source row is copied to its own reserved range before publishing the length.
        unsafe {
            for y in 0..height {
                core::ptr::copy_nonoverlapping(
                    canvas.pixels.add(y * canvas.stride),
                    pixels.as_mut_ptr().add(y * width),
                    width,
                );
            }
            pixels.set_len(width * height);
        }
        Some(Self { app, last, pixels })
    }

    fn restore(&self, canvas: &Canvas) {
        let width = super::WIDTH * canvas.scale;
        let height = super::HEIGHT * canvas.scale;
        let r = self.last;
        let right = (r.x + r.w).min(width);
        let bottom = (r.y + r.h).min(height);
        for y in r.y..bottom {
            let row = &self.pixels[y * width + r.x..y * width + right];
            // Both surfaces have been verified to hold the complete physical desktop.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    row.as_ptr(),
                    canvas.pixels.add(y * canvas.stride + r.x),
                    row.len(),
                );
            }
        }
    }
}

pub(super) struct Compositor {
    surfaces: Vec<Surface>,
    revision: u64,
    pub(super) hidden: u8,
    docks: DockVisibility,
    chrome_hover: Option<(App, Chrome)>,
    arrow_phases: [u8; COUNT],
    last_motion_tick: u64,
    background_dirty: bool,
    drag: Option<DragBackdrop>,
    zip_target: Option<(usize,Rect)>,
    zip_start: u64,
    zip_playing: bool,
}

impl Compositor {
    pub const fn new() -> Self {
        Self {
            surfaces: Vec::new(),
            revision: 0,
            hidden: 0,
            docks: DockVisibility::SHOWN,
            chrome_hover: None,
            arrow_phases: [0; COUNT],
            last_motion_tick: 0,
            background_dirty: false,
            drag: None,
            zip_target:None, zip_start:0, zip_playing:false,
        }
    }
}

const ARROW_TICKS: u8 = 20; // Scheduler ticks at 100 Hz.

impl Compositor {
    fn arrow_target(&self, index: usize) -> u8 {
        if self
            .chrome_hover
            .is_some_and(|(app, button)| app as usize == index && button == Chrome::Maximize)
        {
            ARROW_TICKS
        } else {
            0
        }
    }

    fn advance_arrows(&mut self) -> u8 {
        let now = crate::sched::now_ticks();
        let elapsed = now
            .saturating_sub(self.last_motion_tick)
            .min(4) as u8;
        self.last_motion_tick = now;
        let mut changed = 0;
        for index in 0..COUNT {
            let target = self.arrow_target(index);
            let phase = &mut self.arrow_phases[index];
            let old = *phase;
            *phase = if old < target {
                old.saturating_add(elapsed).min(target)
            } else {
                old.saturating_sub(elapsed).max(target)
            };
            if old != *phase {
                changed |= 1 << index;
            }
        }
        changed
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chrome {
    Arrange,
    Minimize,
    Maximize,
    Close,
}

fn side_rail(frame: Rect) -> Rect {
    Rect::new(
        frame.x.saturating_sub(40),
        frame.y + (frame.h - 116) / 2,
        32,
        116,
    )
}

fn controls(frame: Rect, maximized: bool) -> [(Chrome, Rect); 4] {
    let rail = side_rail(frame);
    let mut index = 0;
    [
        Chrome::Arrange,
        Chrome::Minimize,
        Chrome::Maximize,
        Chrome::Close,
    ]
    .map(|key| {
        let rect = if maximized {
            Rect::new(frame.x + 12 + 27 * index, frame.y + 6, 25, 22)
        } else {
            Rect::new(rail.x + 3, rail.y + 5 + 27 * index, 26, 25)
        };
        index += 1;
        (key, rect)
    })
}
fn back_button(frame: Rect, maximized: bool) -> Rect {
    Rect::new(
        frame.x + if maximized { 128 } else { 16 },
        frame.y + 7,
        32,
        24,
    )
}

impl Windows {
    pub fn tab_origin(&self, app: App) -> Option<(usize,usize)> {
        let r = self.frame(app);
        (app == App::Files && r.w >= 555).then_some((r.x + if self.maximized(app) {164} else {54},r.y))
    }
    pub(crate) fn back_hit(&self, app: App, x: i32, y: i32) -> bool {
        app != App::Settings && (!self.fullscreen(app) || self.top_revealed) && back_button(self.frame(app), self.maximized(app)).contains(x, y)
    }
    pub(crate) fn rail_hit(&self, app: App, x: i32, y: i32) -> bool {
        self.rail(app).is_some_and(|r| r.contains(x, y))
    }

    pub(super) fn rail(&self, app: App) -> Option<Rect> {
        (app != App::Search && !self.maximized(app)).then(|| side_rail(self.frame(app)))
    }
    pub fn chrome(&self, app: App, x: i32, y: i32) -> Option<Chrome> {
        if app == App::Search || self.fullscreen(app) && !self.top_revealed {return None;}
        controls(self.frame(app), self.maximized(app))
            .into_iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(key, _)| key)
    }
}

impl Canvas {
    fn window(&self, windows: &Windows, id: App, surface: &Surface, en: bool, hover: Option<Chrome>, phase: u8, file_tabs: &super::file_tabs::FileTabs) {
        let frame = windows.frame(id);
        if id == App::Search {
            let src = id.source();
            self.translated(frame.x-src.x, frame.y-src.y)
                .search_palette(&surface.content,en,surface.text_selected);
            return;
        }
        if windows.fullscreen(id) {
            if surface.native_size.is_some() {
                self.native_full_layer(&surface.pixels);
            } else if id == App::Terminal {
                surface.content.paint_terminal(self,surface.text_selected);
            } else {
                self.fill(frame,super::PAPER);
                self.full_layer(id,&surface.pixels);
            }
            return;
        }
        self.layer(id, frame, surface);
        if let Some(rail) = windows.rail(id) {
            self.dock_shape(rail, 14, 0xe9e6f2, 0xc9c5d8);
        }
        self.window_title(frame, id, surface, en, windows.maximized(id));
        if surface.page == Some(Page::Files) && let Some(origin) = windows.tab_origin(id) {
            file_tabs.draw(self, en, origin);
        }
        self.chrome(frame, windows.maximized(id), hover, phase);
    }

    fn layer(&self, app: App, target: Rect, surface: &Surface) {
        let pixels=&surface.pixels;
        let src = surface.raster(app);
        let (sw, sh) = (src.w * self.scale, src.h * self.scale);
        if pixels.len() != sw * sh {
            return;
        }
        let fit=if surface.native_size.is_some() {target} else {app.fitted(target)};
        let (dw,dh)=(target.w*self.scale,target.h*self.scale);
        let (iw,ih)=(fit.w*self.scale,fit.h*self.scale);
        let left=(fit.x-target.x)*self.scale;
        let (tx,ty)=(target.x*self.scale,target.y*self.scale);
        for y in 0..dh {
            let edge=y.min(dh-1-y);
            let radius=12*self.scale;
            let inset=if edge<radius {radius-(radius*radius-(radius-1-edge).pow(2)).isqrt()}else{0};
            let row=&pixels[(y.min(ih-1)*sh/ih)*sw..][..sw];
            if dw==sw && iw==dw && y<ih {
                // Floating windows retain native resolution. Clip once and blit a complete scanline.
                let x0=(tx+inset).max(self.clip.x);
                let x1=(tx+dw-inset).min(self.clip.x+self.clip.w);
                if x0<x1 && let Some(to)=self.index(x0,ty+y) {
                    let src=&row[x0-tx..x1-tx];
                    unsafe {core::ptr::copy_nonoverlapping(src.as_ptr(),self.pixels.add(to),src.len());}
                }
            } else {
                for x in inset..dw-inset {
                    let pixel=if x>=left && x<left+iw && y<ih {row[(x-left)*sw/iw]}
                        else if y<34*self.scale {super::TITLE_BAR}
                        else {super::PAPER};
                    self.set(tx+x,ty+y,pixel);
                }
            }
        }
    }

    /// Publish the completed native fullscreen surface in one row copy per scanline.
    fn native_full_layer(&self, pixels:&[u32]) {
        let width=super::WIDTH*self.scale;
        let height=super::HEIGHT*self.scale;
        if pixels.len()!=width*height || self.clip.x!=0 || self.clip.y!=0 || self.clip.w!=width || self.clip.h!=height || self.stride<width {return;}
        for (y,row) in pixels.chunks_exact(width).enumerate() {
            // Safety: the frame geometry above bounds this RAMFB write; the separately
            // owned compositor surface cannot overlap the physical scanout.
            unsafe { core::ptr::copy_nonoverlapping(row.as_ptr(),self.pixels.add(y*self.stride),width); }
        }
    }

    // Anti-aliased capsule in logical coordinates. All four glyphs share a black stroke.
    pub(super) fn chrome_stroke(&self, x: i32, y: i32, a: (i32, i32), b: (i32, i32), offset: (i32, i32)) {
        let scale = self.scale as i32;
        let (ax, ay) = (
            ((x + a.0) * 8 + offset.0) * scale,
            ((y + a.1) * 8 + offset.1) * scale,
        );
        let (dx, dy) = ((b.0 - a.0) * scale * 8, (b.1 - a.1) * scale * 8);
        let length = (dx * dx + dy * dy).max(1);
        for py in (y + a.1.min(b.1) - 4) * scale..=(y + a.1.max(b.1) + 4) * scale {
            for px in (x + a.0.min(b.0) - 4) * scale..=(x + a.0.max(b.0) + 4) * scale {
                let (u, v) = (px * 8 + 4 - ax, py * 8 + 4 - ay);
                let t = (u * dx + v * dy).clamp(0, length);
                let (ex, ey) = (u - t * dx / length, v - t * dy / length);
                let distance = ((ex * ex + ey * ey) as u32).isqrt() as i32;
                let coverage = (7 * scale + 4 - distance).clamp(0, 8);
                if coverage > 0 {
                    let (px, py) = (px as usize, py as usize);
                    self.set(
                        px,
                        py,
                        super::blend(self.get(px, py), 0, coverage as u32 * 255 / 8),
                    );
                }
            }
        }
    }

    fn chrome(&self, frame: Rect, maximized: bool, hover: Option<Chrome>, phase: u8) {
        for (key, rect) in controls(frame, maximized) {
            let h = i32::from(hover == Some(key));
            let x = (rect.x + rect.w / 2) as i32;
            let y = (rect.y + rect.h / 2) as i32;
            if !maximized {
                // Restore only the opaque interior behind this glyph. The anti-aliased
                // rail rim is blended once per scene, even during pointer animation.
                self.fill(Rect::new(x as usize - 8, y as usize - 8, 17, 17), 0xe9e6f2);
            }
            let line = |a, b| self.chrome_stroke(x, y, a, b, (0, 0));
            match key {
                Chrome::Close => {
                    let d = 4 + h;
                    line((-d, -d), (d, d));
                    line((-d, d), (d, -d));
                }
                Chrome::Minimize => line((-5 - h, 3 + h), (5 + h, 3 + h)),
                Chrome::Maximize => {
                    for s in [-1, 1] {
                        // Smoothstep, yielding an offset of 0..2 logical pixels in eighths.
                        let p = i32::from(phase);
                        let n = i32::from(ARROW_TICKS);
                        let shift =
                            s * (16 * p * p * (3 * n - 2 * p) + n * n * n / 2) / (n * n * n);
                        let line = |a, b| self.chrome_stroke(x, y, a, b, (shift, -shift));
                        let far = s * 5;
                        let near = s;
                        let (tip, tail, wing) = if maximized {
                            (near, far, 3 * s)
                        } else {
                            (far, near, -3 * s)
                        };
                        line((tail, -tail), (tip, -tip));
                        line((tip, -tip), (tip + wing, -tip));
                        line((tip, -tip), (tip, -tip - wing));
                    }
                }
                Chrome::Arrange => {
                    let d = 5 + h;
                    line((-d, -5), (d, -5));
                    line((d, -5), (d, 5));
                    line((d, 5), (-d, 5));
                    line((-d, 5), (-d, -5));
                    line((0, -5), (0, 5));
                    line((0, 0), (d, 0));
                }
            }
        }
    }

    fn window_title(
        &self,
        frame: Rect,
        app: App,
        surface: &Surface,
        english: bool,
        maximized: bool,
    ) {
        let title = surface.content.title();
        let title = if title.is_empty() || app == App::Settings {
            super::shell::app_name(surface.page.unwrap_or(app.page()), english)
        } else {
            title
        };
        let right = frame.x + frame.w - 14;
        let back = back_button(frame, maximized);
        let mut start = back.x;
        if app != App::Settings {
            for i in 0..6 {
                self.fill(
                    Rect::new(back.x + 10 + i, back.y + 11 - i, 2, 2),
                    super::BLUE,
                );
                self.fill(
                    Rect::new(back.x + 10 + i, back.y + 11 + i, 2, 2),
                    super::BLUE,
                );
            }
            self.fill(Rect::new(back.x + 11, back.y + 11, 12, 2), super::BLUE);
            start += back.w + 12;
            if frame.w == super::WIDTH && surface.page == Some(Page::Files) { return; }
            if app == App::Tasks {
                self.task_icon(start, frame.y + 6, 22);
                start += 32;
            }
        }
        if surface.page == Some(Page::Files) && surface.header_tabs {
            start = start.max(frame.x + if maximized {516} else {406});
        }
        let room = right.saturating_sub(start) * self.scale;
        let font = self.font_for(title, Font::Body);
        let atlas = font.atlas(self.scale);
        let measure = |text: &str| {
            text.chars()
                .map(|ch| atlas.glyph(ch).advance)
                .sum::<usize>()
        };
        let mut width = measure(title);
        let mut end = title.len();
        let mut suffix = "";
        if width > room {
            suffix = "...";
            let tail = measure(suffix);
            width = tail;
            end = 0;
            for (i, ch) in title.char_indices() {
                let advance = atlas.glyph(ch).advance;
                if width + advance > room {
                    break;
                }
                width += advance;
                end = i + ch.len_utf8();
            }
        }
        self.text(
            right.saturating_sub(width.div_ceil(self.scale)),
            frame.y + 23,
            title[..end].chars().chain(suffix.chars()),
            font,
            right,
            INK,
        );
    }

    fn restore_chrome(&self, app: App, frame: Rect, surface:&Surface) {
        let pixels=&surface.pixels;
        let src = surface.raster(app);
        let fit=if surface.native_size.is_some(){frame}else{app.fitted(frame)};
        let scale = self.scale;
        for (_, area) in controls(frame, true) {
            let (cx, cy) = (area.x + area.w / 2, area.y + area.h / 2);
            for y in (cy - 9) * scale..(cy + 10) * scale {
                let row = (y - fit.y * scale) * src.h / fit.h * src.w * scale;
                for x in (cx - 9) * scale..(cx + 10) * scale {
                    let color=if (fit.x*scale..(fit.x+fit.w)*scale).contains(&x) {
                        pixels[row+(x-fit.x*scale)*src.w/fit.w]
                    } else { super::TITLE_BAR };
                    self.set(x,y,color);
                }
            }
        }
    }

    pub(super) fn minimized(&self, mask: u8, en: bool) {
        for (app, rect) in App::hidden_tiles(mask) {
            let name = match app {
                App::Files => {
                    if en {
                        "Files"
                    } else {
                        "Classeur"
                    }
                }
                App::Settings => {
                    if en {
                        "Settings"
                    } else {
                        "Réglages"
                    }
                }
                App::Search => {
                    if en {
                        "Search"
                    } else {
                        "Recherche"
                    }
                }
                App::Bin => {
                    if en {
                        "Bin"
                    } else {
                        "Bac"
                    }
                }
                App::Terminal => "Terminal",
                App::Tasks => {
                    if en {
                        "Tasks"
                    } else {
                        "Tâches"
                    }
                }
            };
            self.dock_shape(rect, 9, 0xe6e1f4, 0xbcb6d4);
            self.fill(Rect::new(rect.x + 9, rect.y + 13, 7, 2), MUTED);
            self.text(
                rect.x + 20,
                rect.y + 15,
                name.chars(),
                Font::Caption,
                rect.x + rect.w - 3,
                INK,
            );
        }
    }

    fn tiles(&self, windows: &Windows, en: bool) {
        let Some(panel) = windows.panel() else { return };
        self.dock_shape(panel, 8, 0xf4eff9, 0xc5bdd4);
        for (index, (layout, eng, fr)) in Layout::TILES.into_iter().enumerate() {
            let y = panel.y + 4 + index * 24;
            self.border(Rect::new(panel.x + 10, y + 6, 19, 13), MUTED, WHITE);
            let right = matches!(
                layout,
                Layout::Right | Layout::TopRight | Layout::BottomRight
            );
            let bottom = matches!(layout, Layout::BottomLeft | Layout::BottomRight);
            let half = matches!(layout, Layout::Left | Layout::Right);
            self.fill(
                Rect::new(
                    panel.x + 11 + usize::from(right) * 8,
                    y + 7 + usize::from(bottom) * 5,
                    8,
                    if half { 11 } else { 6 },
                ),
                0x7771b4,
            );
            self.label(
                panel.x + 40,
                y + 16,
                if en { eng } else { fr },
                Font::Caption,
                INK,
            );
        }
    }
}

impl View {
    pub(crate) fn chrome_animating(&self) -> bool {
        self.compositor.zip_playing || self.compositor
            .arrow_phases
            .iter()
            .enumerate()
            .any(|(i, phase)| *phase != self.compositor.arrow_target(i))
    }

    pub(crate) fn background_monitor(&mut self, rows: &[&str], processes: &[crate::desktop_tools::Process], total:usize, task_area:Option<(usize,usize)>, en: bool) {
        let Some(screen) = Canvas::current() else {
            return;
        };
        let Some(surface) = self.compositor.surfaces.get_mut(App::Tasks as usize) else {
            return;
        };
        if surface.task_metric == self.performance.metric && surface.process_count==total && surface.english == en && surface.native_size == task_area
            && if self.performance.metric.is_some() {surface.performance == self.performance.revision} else {surface.content.matches("",rows,usize::MAX,"")} {
            return;
        }
        surface.native_size=task_area;
        let local = surface.canvas(surface.raster(App::Tasks), screen.scale);
        if task_area.is_some() {
            local.full_tasks(&self.performance,processes,total,en);
            local.fill(Rect::new(0,0,super::WIDTH,38),super::TITLE_BAR);
        } else {local.shell_window(
            Page::Tasks,
            en,
            "",
            rows,
            usize::MAX,
            "",
            false,
            &self.performance,
        );
        }
        surface.content.set("", rows, usize::MAX, "");
        surface.process_count=total;
        surface.page = Some(Page::Tasks);
        surface.performance = self.performance.revision;
        surface.task_metric=self.performance.metric;
        surface.english = en;
        self.compositor.background_dirty = true;
    }

    pub(crate) fn dock_frame_due(&self) -> bool {
        self.dock_motion.0.is_some() && self.dock_step < 6 && crate::sched::now_ticks() >= self.dock_next_tick
    }

    pub(crate) fn dock_delay(&self) -> Option<u64> {
        (self.dock_motion.0.is_some() && self.dock_step < 6)
            .then(|| self.dock_next_tick.saturating_sub(crate::sched::now_ticks()).max(1))
    }

    pub(crate) fn sample_dock(&mut self, pointer: (i32, i32), visible: bool) {
        let target = if visible {
            match super::dock_click(pointer.0,pointer.1) {
                Action::Files => Some(Page::Files),
                Action::Search => Some(Page::Search),
                Action::Bin => Some(Page::Bin),
                Action::Settings => Some(Page::Settings),
                _ => None,
            }
        } else { None };
        let now = crate::sched::now_ticks();
        if target != self.dock_motion.0 {
            self.dock_step = 0;
            self.dock_next_tick = now + 4;
        } else if target.is_some() && self.dock_step < 6 && now >= self.dock_next_tick {
            // Advance one artwork frame even when another application delayed rendering.
            self.dock_step += 1;
            self.dock_next_tick = now + 4;
        }
        let next = (target, [0, 1, 2, 3, 2, 1, 0][self.dock_step]);
        self.previous_dock = self.dock_motion.0;
        self.dock_changed = next != self.dock_motion;
        self.dock_motion = next;
    }

    pub(crate) fn prepare_docks(&mut self, docks: DockVisibility) {
        if self.compositor.docks != docks {
            self.compositor.docks = docks;
            self.compositor.background_dirty = true;
        }
    }

    pub(crate) fn prepare_minimized(&mut self, windows: &Windows) {
        let mask = windows.hidden_mask();
        if self.compositor.hidden != mask {
            self.compositor.hidden = mask;
            self.invalidate();
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn workspace(
        &mut self,
        windows: &Windows,
        settings: &Settings,
        file_tabs: &super::file_tabs::FileTabs,
        processes: &[crate::desktop_tools::Process],
        process_count: usize,
        page: Page,
        en: bool,
        title: &str,
        rows: &[&str],
        selected: usize,
        query: &str,
        text_selected: bool,
        layout: &str,
        full: bool,
        menu: Option<ContextMenu>,
        pointer: (i32, i32),
    ) {
        let Some(canvas) = Canvas::current() else {
            return;
        };
        let Some(app) = windows.focused() else { return };
        if self.compositor.surfaces.is_empty() {
            self.compositor
                .surfaces
                .resize_with(COUNT, || Surface::EMPTY);
        }
        let target = if page==Page::Files && menu.is_none() && !windows.arrange && windows.dragging().is_none()
            && self.home_overlay==super::home::Overlay::None && windows.hit(pointer.0,pointer.1)==Some(app) {
            super::file_browser::zip_target(windows,rows,pointer)
        } else { None };
        let now=super::performance::now_millis();
        if target!=self.compositor.zip_target {
            self.compositor.zip_target=target;
            self.compositor.zip_start=now;
        }
        let elapsed=now.saturating_sub(self.compositor.zip_start);
        self.compositor.zip_playing=target.is_some() && elapsed<1314;
        let pose=super::file_browser::zip_frame(elapsed);
        let next_zip=target.filter(|_|pose!=0).map(|(i,r)|(r,i==selected,pose));
        if app!=App::Files {
            let files=&mut self.compositor.surfaces[App::Files as usize];
            if let Some((r,sel,_))=files.zip_pose.take() {
                files.canvas(files.raster(App::Files),canvas.scale).zip_pose(r,sel,0);
                self.compositor.background_dirty=true;
            }
        }
        let surface = &mut self.compositor.surfaces[app as usize];
        let minute = crate::desktop_clock::minute();
        let selected = if selected < rows.len() {
            selected
        } else {
            usize::MAX
        };
        let immersive = windows.fullscreen(app);
        let header_tabs = windows.tab_origin(app).is_some();
        let native_size=if page==Page::Tasks {windows.task_area()}
            else if matches!(page,Page::Files|Page::Settings) && windows.maximized(app) { let r=windows.frame(app); Some((r.w,r.h)) }
            else {None};
        let changed = surface.native_size != native_size || surface.header_tabs != header_tabs || surface.page != Some(page)
            || surface.text_selected != text_selected
            || page == Page::Files && surface.tabs_revision != file_tabs.revision
            || surface.english != en
            || !surface.content.matches(title, rows, selected, query)
            || page == Page::Settings
                && (surface.settings != settings.revision || surface.minute != minute)
            || page == Page::Tasks && (surface.process_count!=process_count || surface.task_metric != self.performance.metric || self.performance.metric.is_some() && surface.performance != self.performance.revision)
            || self.scale != canvas.scale;
        if changed {
            surface.native_size=native_size;
            // The palette samples the scene underneath it at composition time.
            if page != Page::Search {
                let local = surface.canvas(surface.raster(app), canvas.scale);
                if page == Page::Settings {
                    if native_size.is_some() && !immersive { local.fill(Rect::new(0,0,windows.frame(app).w,38),super::TITLE_BAR); }
                    local.hub(settings,en,layout,minute,windows.settings_area());
                } else if page == Page::Files {
                    if native_size.is_none() {
                        local.fill(app.source(),super::TITLE_BAR);
                        if !header_tabs { local.fill(Rect::new(113,108,574,43),super::PAPER); }
                    } else if !immersive {
                        local.fill(Rect::new(0,0,windows.frame(app).w,38),super::TITLE_BAR);
                    }
                    local.file_browser(windows.file_area(),en,rows,selected,query);
                } else if native_size.is_some() {
                    local.full_tasks(&self.performance,processes,process_count,en);
                    if !immersive {local.fill(Rect::new(0,0,super::WIDTH,38),super::TITLE_BAR);}

                } else {
                    local.shell_window(
                        page,
                        en,
                        title,
                        &rows[..rows.len().min(super::SHELL_ROWS)],
                        selected,
                        query,
                        text_selected,
                        &self.performance,
                    );
                }
                if page == Page::Files {
                    if !header_tabs { file_tabs.draw(&local, en, (129,110)); }
                    surface.tabs_revision = file_tabs.revision;
                }
            }
            surface.header_tabs = header_tabs;
            surface.content.set(title, rows, selected, query);
            surface.process_count=process_count;
            surface.page = Some(page);
            surface.performance = self.performance.revision;
        surface.task_metric=self.performance.metric;
            surface.text_selected = text_selected;
            surface.settings = settings.revision;
            surface.minute = minute;
            surface.english = en;
        }
        let zip_changed=page==Page::Files && surface.zip_pose!=next_zip;
        if page==Page::Files && (zip_changed || changed) {
            let old=surface.zip_pose.take();
            if old.is_some() || next_zip.is_some() {
                let local=surface.canvas(surface.raster(app),canvas.scale);
                if !changed && let Some((r,sel,_))=old {
                    local.zip_pose(r,sel,0);
                }
                if let Some((r,sel,p))=next_zip {local.zip_pose(r,sel,p);}
            }
            surface.zip_pose=next_zip;
        }
        let changed = changed || zip_changed;
        let native = windows.native(app, pointer.0, pointer.1);
        let text_target = menu.is_none() && windows.hit(pointer.0, pointer.1) == Some(app) && match page {
            Page::Search | Page::Rename => Rect::new(134,115,532,36).contains(native.0,native.1),
            Page::Terminal if immersive => Rect::new(12, super::HEIGHT-47, super::WIDTH-24,36).contains(pointer.0,pointer.1),
            Page::Terminal => Rect::new(134,356,532,34).contains(native.0,native.1),
            Page::Settings => {let p=windows.settings_point(settings,pointer.0,pointer.1);settings.text_target(p.0,p.1)},
            _ => false,
        };
        let shape = if let Some(phase) = self.busy {
            Shape::Busy(phase)
        } else if text_target {
            Shape::Text
        } else {
            Shape::Arrow
        };
        let placement = Placement::at(pointer, shape);
        let hovered = menu.map_or(Action::None, |m| m.hit(pointer.0, pointer.1));
        let moved_arrows = self.compositor.advance_arrows();
        let phases = self.compositor.arrow_phases;
        let old_chrome = self.compositor.chrome_hover;
        let chrome = if menu.is_none()
            && !windows.arrange
            && self.home_overlay == super::home::Overlay::None
        {
            windows.hit(pointer.0, pointer.1).and_then(|id| {
                windows
                    .chrome(id, pointer.0, pointer.1)
                    .map(|button| (id, button))
            })
        } else {
            None
        };
        let hover_for = |id| {
            chrome
                .filter(|(window, _)| *window == id)
                .map(|(_, button)| button)
        };
        let background_hover_changed = moved_arrows & !(1 << app as usize) != 0
            || old_chrome != chrome
                && [old_chrome, chrome]
                    .iter()
                    .flatten()
                    .any(|(id, _)| *id != app);
        let scene_unchanged = !self.compositor.background_dirty
            && self.page == Some(page)
            && self.base == canvas.pixels.addr()
            && self.compositor.revision == windows.revision
            && self.full_bin == full
            && self.menu == menu
            && self.english == en
            && self.clock_minute == minute;
        let drag = windows.dragging() == Some(app) && !immersive && !windows.arrange && menu.is_none()
            && self.home_overlay == super::home::Overlay::None && !self.compositor.docks.apps && !self.compositor.docks.system;
        if !drag || self.compositor.background_dirty || self.clock_minute != minute
            || self.base != canvas.pixels.addr() || self.page != Some(page) || self.english != en
            || self.compositor.drag.as_ref().is_some_and(|cache| cache.app != app) {
            self.compositor.drag = None;
        }
        if !changed && scene_unchanged && self.dock_changed && self.compositor.docks.apps
            && !windows.arrange && !immersive && old_chrome == chrome && moved_arrows == 0
            && menu.is_none() && self.home_overlay == super::home::Overlay::None && !self.drop_stamp.changed()
            && self.dock_frame(&canvas, placement, full) {
            return;
        }
        if !changed && !self.dock_changed
            && (!drag || self.compositor.drag.is_some())
            && (!immersive || (old_chrome == chrome && moved_arrows == 0))
            && scene_unchanged
            && self.menu_hover == hovered
            && let Some(old) = self.pointer
        {
            if self.drop_stamp.changed() && old_chrome==chrome && moved_arrows==0 {
                self.pointer_backing.restore(&canvas,old);
                self.drop_stamp.paint(&canvas);
                self.pointer_backing.draw(&canvas,placement,|x,y| canvas.get(x,y));
                self.pointer=Some(placement);
                return;
            }
            if (old_chrome != chrome || moved_arrows != 0) && !background_hover_changed {
                if !self.drop_stamp.changed() {
                    // A rail hover only changes its controls and the two pointer footprints.
                    let controls = controls(windows.frame(app), windows.maximized(app));
                    let area = union(controls[0].1, controls[3].1);
                    let mut damage = Rect::new(area.x*canvas.scale,area.y*canvas.scale,area.w*canvas.scale,area.h*canvas.scale);
                    for position in [old,placement] {
                        let b=position.bounds(canvas.scale);
                        damage=union(damage,Rect::new(b.left as usize,b.top as usize,b.extent,b.extent));
                    }
                    crate::virtio_gpu::cursor_damage(damage.x as u16,damage.y as u16,damage.w as u16,damage.h as u16);
                }
                self.pointer_backing.restore(&canvas, old);
                if windows.maximized(app) {
                    canvas.restore_chrome(
                        app,
                        windows.frame(app),
                        &self.compositor.surfaces[app as usize],
                    );
                }
                if self.drop_stamp.changed(){self.drop_stamp.paint(&canvas);}
                canvas.chrome(
                    windows.frame(app),
                    windows.maximized(app),
                    hover_for(app),
                    phases[app as usize],
                );
                self.pointer_backing
                    .draw(&canvas, placement, |x, y| canvas.get(x, y));
                self.compositor.chrome_hover = chrome;
                self.pointer = Some(placement);
                return;
            }
            if !background_hover_changed && old != placement {
                self.pointer_backing.move_to(&canvas, old, placement);
                self.pointer = Some(placement);
            }
            if !background_hover_changed {
                if old == placement { crate::virtio_gpu::unchanged(); }
                return;
            }
        }
        if drag {
            let current = footprint(windows, app, canvas.scale);
            if let Some(cache) = self.compositor.drag.as_mut() {
                if let Some(old) = self.pointer {
                    self.pointer_backing.restore(&canvas, old);
                }
                cache.restore(&canvas);
                let mut damage = union(cache.last, current);
                for p in [self.pointer, Some(placement)].into_iter().flatten() {
                    let b = p.bounds(canvas.scale);
                    damage = union(
                        damage,
                        Rect::new(
                            b.left as usize,
                            b.top as usize,
                            b.extent as usize,
                            b.extent as usize,
                        ),
                    );
                }
                let w = (damage.x + damage.w).min(super::WIDTH * canvas.scale) - damage.x;
                let h = (damage.y + damage.h).min(super::HEIGHT * canvas.scale) - damage.y;
                crate::virtio_gpu::cursor_damage(
                    damage.x as u16,
                    damage.y as u16,
                    w as u16,
                    h as u16,
                );
                cache.last = current;
            } else {
                canvas.wallpaper();
                canvas.clock(minute, en);
                for id in windows.visible().filter(|id| *id != app) {
                    canvas.window(
                        windows,
                        id,
                        &self.compositor.surfaces[id as usize],
                        en,
                        hover_for(id),
                        phases[id as usize],
                        file_tabs,
                    );
                }
                self.compositor.drag = DragBackdrop::capture(&canvas, app, current);
            }
            canvas.window(
                windows,
                app,
                &self.compositor.surfaces[app as usize],
                en,
                hover_for(app),
                phases[app as usize],
                file_tabs,
            );
        } else if immersive {
            let frame = windows.frame(app);
            if matches!(page,Page::Tasks|Page::Files|Page::Settings) {
                canvas.native_full_layer(&self.compositor.surfaces[app as usize].pixels);
            } else if page == Page::Terminal {
                canvas.fullscreen_terminal(rows,query,text_selected);
            } else {
                canvas.fill(frame, super::PAPER);
                canvas.full_layer(app,&self.compositor.surfaces[app as usize].pixels);
            }
            if windows.top_revealed {
                canvas.fill(Rect::new(0,0,super::WIDTH,38),super::TITLE_BAR);
                canvas.fill(Rect::new(0,37,super::WIDTH,1),super::DIVIDER);
                canvas.window_title(frame,app,&self.compositor.surfaces[app as usize],en,true);
                canvas.chrome(frame,true,hover_for(app),phases[app as usize]);
                if page == Page::Files {

                    file_tabs.draw(&canvas,en,windows.tab_origin(app).unwrap());
                }
            }
        } else if page != Page::Search && scene_unchanged
            && !background_hover_changed
            && !windows.arrange
            && menu.is_none()
            && self.home_overlay == super::home::Overlay::None
        {
            if let Some(old) = self.pointer {
                self.pointer_backing.restore(&canvas, old);
            }
            self.drop_stamp.restore(&canvas);
            let frame = windows.frame(app);
            canvas.layer(app, frame, &self.compositor.surfaces[app as usize]);
            canvas.window_title(
                frame,
                app,
                &self.compositor.surfaces[app as usize],
                en,
                windows.maximized(app),
            );
            if page == Page::Files && let Some(origin) = windows.tab_origin(app) {file_tabs.draw(&canvas,en,origin);}
            canvas.chrome(
                frame,
                windows.maximized(app),
                hover_for(app),
                phases[app as usize],
            );
        } else {
            canvas.wallpaper();
            canvas.clock(minute, en);
            for id in windows.visible() {
                canvas.window(windows, id, &self.compositor.surfaces[id as usize], en, hover_for(id), phases[id as usize], file_tabs);
            }
        }
        let docks = self.compositor.docks;
        if docks.apps {
            canvas.dock(app.page(), en, full,self.dock_motion);
            canvas.minimized(self.compositor.hidden, en);
        }
        canvas.home_docks(
            en,
            self.home_overlay,
            layout,
            full,
            docks.apps,
            docks.system,
        );
        self.drop_stamp.capture(&canvas,docks.system && !immersive);
        if windows.arrange {
            canvas.tiles(windows, en);
        }
        if let Some(overlay) = menu {
            canvas.context_menu(overlay, hovered, en, true);
        }
        self.compositor.chrome_hover = chrome;
        self.compositor.background_dirty = false;
        self.compositor.revision = windows.revision;
        self.base = canvas.pixels.addr();
        self.scale = canvas.scale;
        self.page = Some(page);
        self.full_bin = full;
        self.clock_minute = minute;
        self.menu = menu;
        self.menu_hover = hovered;
        self.english = en;
        self.pointer = Some(placement);
        self.pointer_backing
            .draw(&canvas, placement, |x, y| canvas.get(x, y));
    }
}
