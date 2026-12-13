//! Each application owns a raster surface. Moving or focusing a window reuses
//! those pixels; keyboard input updates only the focused application's surface.
use super::file_browser as navi;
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
    media_stamp: Option<(u64,usize)>,
    icon_pose: Option<(Rect,bool,usize,u8)>,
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
        media_stamp:None,
        icon_pose:None,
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

pub(super) fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect::new(
        x,
        y,
        (a.x + a.w).max(b.x + b.w) - x,
        (a.y + a.h).max(b.y + b.h) - y,
    )
}

pub(super) fn footprint(windows: &Windows, app: App, scale: usize) -> Rect {
    let frame = windows.frame(app);
    let r = windows.rail(app).map_or(frame, |rail| union(frame, rail));
    Rect::new(r.x * scale, r.y * scale, r.w * scale, r.h * scale)
}

impl DragBackdrop {
    fn capture(canvas: &Canvas, app: App, last: Rect) -> Option<Self> {
        let (width, height) = (super::ui_width() * canvas.scale, super::ui_height() * canvas.scale);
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
        let width = super::ui_width() * canvas.scale;
        let height = super::ui_height() * canvas.scale;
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
    hot_row: Option<Rect>,
    icon_target: Option<(usize,Rect,usize)>,
    icon_start: u64,
    icon_playing: bool,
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
            hot_row:None,
            icon_target:None, icon_start:0, icon_playing:false,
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
        frame.x.saturating_sub(super::windows::RAIL_GUTTER),
        frame.y + (frame.h - 116) / 2,
        32,
        116,
    )
}

fn controls(frame: Rect) -> [(Chrome, Rect); 4] {
    let rail = side_rail(frame);
    let mut index = 0;
    [
        Chrome::Arrange,
        Chrome::Minimize,
        Chrome::Maximize,
        Chrome::Close,
    ]
    .map(|key| {
        // Only the edge-revealed fullscreen header uses horizontal controls.
        let rect = if frame.w == super::ui_width() {
            Rect::new(frame.x + 12 + 27 * index, frame.y + 6, 25, 22)
        } else {
            Rect::new(rail.x + 3, rail.y + 5 + 27 * index, 26, 25)
        };
        index += 1;
        (key, rect)
    })
}
fn back_button(frame: Rect, fullscreen: bool) -> Rect {
    Rect::new(
        frame.x + if fullscreen { 128 } else { 16 },
        frame.y + 7,
        32,
        24,
    )
}

impl Windows {
    pub fn tab_origin(&self, app: App) -> Option<(usize,usize)> {
        let r = self.frame(app);
        if app == App::Files && self.tiled(app) { return Some((r.x+3,r.y+37)); }
        (app == App::Files && r.w >= 555).then_some((r.x + if self.fullscreen(app) {164} else {54},r.y))
    }
    pub(crate) fn back_hit(&self, app: App, x: i32, y: i32) -> bool {
        app != App::Settings && (!self.fullscreen(app) || self.top_revealed) && back_button(self.frame(app), self.fullscreen(app)).contains(x, y)
    }
    pub(crate) fn rail_hit(&self, app: App, x: i32, y: i32) -> bool {
        self.rail(app).is_some_and(|r| r.contains(x, y))
    }

    pub(super) fn rail(&self, app: App) -> Option<Rect> {
        (app != App::Search && !self.fullscreen(app)).then(|| side_rail(self.frame(app)))
    }
    fn row_at(&self, app: App, page: Page, pos: (i32,i32), count: usize) -> Option<Rect> {
        let f = self.frame(app);
        if !f.contains(pos.0,pos.1) || self.fullscreen(app) && self.top_revealed && pos.1 < 38 {
            return None;
        }
        // Tiled and expanded Navi use native geometry. Other windows have
        // a fitted source surface, the inverse of Windows::native.
        if page == Page::Files && (self.tiled(app) || self.maximized(app)) {
            let r = navi::hover_cell(self.file_area(),self.list,pos.0-f.x as i32,pos.1-f.y as i32,count)?;
            return Some(Rect::new(f.x+r.x,f.y+r.y,r.w,r.h));
        }
        let (x,y) = self.native(app,pos.0,pos.1);
        let r = if page==Page::Files { navi::hover_cell(self.file_area(),self.list,x,y,count)? }
            else { super::shell::list_hover(x,y,count)? };
        let mut src = app.source();
        if self.fullscreen(app) { src.y += app.title_height(); src.h -= app.title_height(); }
        let dst = app.fitted_source(f,src);
        Some(Rect::new(dst.x+(r.x-src.x)*dst.w/src.w,dst.y+(r.y-src.y)*dst.h/src.h,
                       r.w*dst.w/src.w,r.h*dst.h/src.h))
    }

    pub fn chrome(&self, app: App, x: i32, y: i32) -> Option<Chrome> {
        if app == App::Search || self.fullscreen(app) && !self.top_revealed {return None;}
        controls(self.frame(app))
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
        self.layer(id, frame, surface, true);
        let is_navi = matches!(surface.page,Some(Page::Files|Page::Terminal)) || surface.media_stamp.is_some();
        if let Some(rail) = windows.rail(id) {
            let (fill, edge) = if is_navi { (navi::BAR, navi::EDGE) } else { (0xdedfd9, 0xb8d1df) };
            self.dock_shape(rail, 14, fill, edge);
        }
        self.window_title(frame, id, surface, en, false);
        if surface.page == Some(Page::Files) && let Some(origin) = windows.tab_origin(id) {
            file_tabs.draw(self, en, origin);
        }
        self.chrome(frame, windows.maximized(id), hover, phase, is_navi);
    }

    fn layer(&self, app: App, target: Rect, surface: &Surface, fresh: bool) {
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
            // Subpixel coverage of the two boundary samples. Retain the real
            // underlay, including any other windows, instead of baked wallpaper.
            let inset256=if edge<radius {
                let r=radius*256;
                let v=r-edge*256-128;
                r-(r*r-v*v).isqrt()
            }else{0};
            // A partial update already has an antialiased boundary in place.
            // Keep that single sample intact until a fresh underlay is available.
            let inset=if fresh {inset256/256}else{inset256.div_ceil(256)};
            let sides=[tx+inset,tx+dw-1-inset];
            let under=if fresh && inset256%256!=0 {sides.map(|x| self.get(x,ty+y))}else{[0;2]};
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
            if fresh && inset256%256!=0 {
                for (x,bg) in sides.into_iter().zip(under) {
                    self.set(x,ty+y,super::shell::mix_pixels(self.get(x,ty+y),bg,(inset256%256) as u32));
                }
            }
        }
    }

    /// Publish the completed native fullscreen surface in one row copy per scanline.
    pub(super) fn native_full_layer(&self, pixels:&[u32]) {
        let width=super::ui_width()*self.scale;
        let height=super::ui_height()*self.scale;
        if pixels.len()!=width*height || self.clip.x!=0 || self.clip.y!=0 || self.clip.w!=width || self.clip.h!=height || self.stride<width {return;}
        for (y,row) in pixels.chunks_exact(width).enumerate() {
            // Safety: the frame geometry above bounds this RAMFB write; the separately
            // owned compositor surface cannot overlap the physical scanout.
            unsafe { core::ptr::copy_nonoverlapping(row.as_ptr(),self.pixels.add(y*self.stride),width); }
        }
    }

    // Anti-aliased capsule in logical coordinates. All four glyphs share a black stroke.
    pub(super) fn chrome_stroke(&self, x: i32, y: i32, a: (i32, i32), b: (i32, i32), offset: (i32, i32)) {
        self.tinted_stroke(x,y,a,b,offset,0);
    }
    pub(super) fn tinted_stroke(&self,x:i32,y:i32,a:(i32,i32),b:(i32,i32),offset:(i32,i32),ink:u32) {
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
                        super::blend(self.get(px, py), ink, coverage as u32 * 255 / 8),
                    );
                }
            }
        }
    }

    fn chrome(&self, frame: Rect, maximized: bool, hover: Option<Chrome>, phase: u8, is_navi: bool) {
        let ink = if is_navi { navi::INK } else { 0 };
        for (key, rect) in controls(frame) {
            let h = i32::from(hover == Some(key));
            let x = (rect.x + rect.w / 2) as i32;
            let y = (rect.y + rect.h / 2) as i32;
            if frame.w != super::ui_width() {
                // Restore only the opaque interior behind this glyph. The anti-aliased
                // rail rim is blended once per scene, even during pointer animation.
                self.fill(Rect::new(x as usize - 8, y as usize - 8, 17, 17), if is_navi { navi::BAR } else { 0xdedfd9 });
            }
            let line = |a, b| self.tinted_stroke(x, y, a, b, (0, 0), ink);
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
                        let line = |a, b| self.tinted_stroke(x, y, a, b, (shift, -shift), ink);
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
        fullscreen: bool,
    ) {
        let title = surface.content.title();
        let title = if title.is_empty() || app == App::Settings {
            super::shell::app_name(surface.page.unwrap_or(app.page()), english)
        } else {
            title
        };
        let right = frame.x + frame.w - 14;
        let is_navi = matches!(surface.page,Some(Page::Files|Page::Terminal)) || surface.media_stamp.is_some();
        let title=if surface.page==Some(Page::Files){"Navi"}else{title};
        let back_ink = if is_navi { navi::INK } else { super::BLUE };
        let back = back_button(frame, fullscreen);
        let mut start = back.x;
        if app != App::Settings {
            for i in 0..6 {
                self.fill(
                    Rect::new(back.x + 10 + i, back.y + 11 - i, 2, 2),
                    back_ink,
                );
                self.fill(
                    Rect::new(back.x + 10 + i, back.y + 11 + i, 2, 2),
                    back_ink,
                );
            }
            self.fill(Rect::new(back.x + 11, back.y + 11, 12, 2), back_ink);
            start += back.w + 12;
            if frame.w == super::ui_width() && surface.page == Some(Page::Files) { return; }
            if app == App::Tasks {
                self.task_icon(start, frame.y + 6, 22);
                start += 32;
            }
        }
        if surface.page == Some(Page::Terminal) {
            self.centered(frame.x+frame.w/2,frame.y+25,"Terminal",Font::Body,navi::INK);
            return;
        }
        if surface.page == Some(Page::Files) && surface.header_tabs && frame.w >= 555 {
            start = start.max(frame.x + if fullscreen {516} else {406});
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
            if is_navi { navi::INK } else { INK },
        );
    }

    pub(super) fn minimized(&self, mask: u8, en: bool) {
        for (app, rect) in App::hidden_tiles(mask) {
            let name = match app {
                App::Files => "Navi",
                App::Preview=>if en{"Preview"}else{"Aperçu"},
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
                App::Bin => "Reprise",
                App::Terminal => "Terminal",
                App::Tasks => {
                    if en {
                        "Tasks"
                    } else {
                        "Tâches"
                    }
                }
            };
            self.dock_shape(rect, 9, 0xecece6, 0xd2d4ce);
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
        self.dock_shape(panel, 8, 0xf1faff, 0xb2d3e3);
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
                0x1677a8,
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
        self.compositor.icon_playing || self.compositor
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
            local.fill(Rect::new(0,0,super::ui_width(),38),super::TITLE_BAR);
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
        (self.dock_motion.0.is_some() && self.dock_step < 12 || self.dock_motion.0.is_none() && self.reveal>0) && crate::sched::now_ticks() >= self.dock_next_tick
    }

    pub(crate) fn dock_delay(&self) -> Option<u64> {
        ((self.dock_motion.0.is_some() && self.dock_step < 12 || self.dock_motion.0.is_none() && self.reveal>0))
            .then(|| self.dock_next_tick.saturating_sub(crate::sched::now_ticks()).max(1))
    }

    pub(crate) fn sample_dock(&mut self, pointer: (i32, i32), visible: bool) {
        let target = if visible {
            match super::dock_click(pointer.0,pointer.1) {
                Action::Tasks => Some(Page::Tasks),
                Action::Clipboard => Some(Page::Clipboard),
                Action::Terminal => Some(Page::Terminal),
                Action::Files => Some(Page::Files),
                Action::Search => Some(Page::Search),
                Action::Bin => Some(Page::Bin),
                Action::Settings => Some(Page::Settings),
                _ => None,
            }
        } else { None };
        let now = crate::sched::now_ticks();
        let old=self.reveal;
        if !visible { self.reveal=0; }
        if target != self.dock_motion.0 {
            self.dock_step=0;
            if target.is_some() && self.reveal==0{self.reveal=2;}
            self.dock_next_tick=now+1;
        } else if now>=self.dock_next_tick {
            // Integrate elapsed time, including time spent presenting to the GPU.
            let advance=(now-self.dock_next_tick+1).min(4) as usize;
            if target.is_some(){
                self.dock_step=(self.dock_step+advance).min(12);
                self.reveal=(self.reveal+advance).min(12);
            }else{
                self.reveal=self.reveal.saturating_sub(advance);
            }
            self.dock_next_tick=now+1;
        }
        let next=(target,[0,1,2,3,2,1,0][self.dock_step/2]);
        if target.is_some(){self.previous_dock=target}
        self.dock_changed=old!=self.reveal || next!=self.dock_motion || (target.is_some() && self.pointer.is_some_and(|p|p.point.0!=pointer.0 as usize));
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
        media: Option<&mut super::media::Preview>,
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
        let interactive = menu.is_none() && !windows.arrange && windows.dragging().is_none()
            && self.home_overlay==super::home::Overlay::None
            && windows.hit(pointer.0,pointer.1)==Some(app)
            && !(self.compositor.docks.apps && pointer.1 >= (super::ui_height()-82) as i32)
            && !(self.compositor.docks.system && pointer.1 >= (super::ui_height()-60) as i32);
        let hot = if interactive && matches!(page,Page::Files|Page::Search|Page::Clipboard|Page::Bin) {
            windows.row_at(app,page,pointer,rows.len())
        } else if interactive && page == Page::Settings {
            windows.settings_hover(settings, en, pointer)
        } else { None };
        let hover_changed = hot != self.compositor.hot_row;
        self.compositor.hot_row = hot;
        let target = if page==Page::Files && interactive {
            super::file_browser::icon_target(windows,rows,pointer)
        } else { None };
        let now=super::performance::now_millis();
        if target!=self.compositor.icon_target {
            self.compositor.icon_target=target;
            self.compositor.icon_start=now;
        }
        let elapsed=now.saturating_sub(self.compositor.icon_start);
        self.compositor.icon_playing=target.is_some() && elapsed<1314;
        let pose=target.map_or(0, |(_,_,art)| super::file_browser::icon_frame(elapsed,art));
        let next_icon=target.filter(|_|pose!=0).map(|(i,r,art)|(r,i==selected,art,pose));
        if app!=App::Files {
            let files=&mut self.compositor.surfaces[App::Files as usize];
            if let Some((r,sel,art,_))=files.icon_pose.take() {
                files.canvas(files.raster(App::Files),canvas.scale).icon_pose(r,sel,art,0);
                self.compositor.background_dirty=true;
            }
        }
        let surface = &mut self.compositor.surfaces[app as usize];
        let minute = crate::desktop_clock::minute();
        let selected = if page == Page::Terminal || selected < rows.len() {
            selected
        } else {
            usize::MAX
        };
        let immersive = windows.fullscreen(app);
        let header_tabs = windows.tab_origin(app).is_some();
        let native_size=if page==Page::Tasks {windows.task_area()}
            else if (matches!(page,Page::Files|Page::Settings) && windows.maximized(app))
                || (matches!(page,Page::Files|Page::Terminal) && windows.tiled(app))
                || (page==Page::Terminal && !immersive) { let r=windows.frame(app); Some((r.w,r.h)) }
            else {None};
        let mut media=media.filter(|_| page==Page::Preview);
        let stamp=media.as_deref_mut().map(super::media::Preview::stamp);
        let changed = surface.media_stamp!=stamp || surface.native_size != native_size || surface.header_tabs != header_tabs || surface.page != Some(page)
            || surface.text_selected != text_selected
            || page == Page::Files && surface.tabs_revision != file_tabs.revision
            || surface.english != en
            || !surface.content.matches(title, rows, selected, query)
            || page == Page::Settings
                && (surface.settings != settings.revision || surface.minute != minute)
            || page == Page::Tasks && (surface.process_count!=process_count || surface.task_metric != self.performance.metric || self.performance.metric.is_some() && surface.performance != self.performance.revision)
            || self.scale != canvas.scale;
        if changed {
            surface.media_stamp=stamp;
            surface.native_size=native_size;
            // The palette samples the scene underneath it at composition time.
            if page != Page::Search {
                let local = surface.canvas(surface.raster(app), canvas.scale);
                if page == Page::Settings {
                    if native_size.is_some() && !immersive { local.fill(Rect::new(0,0,windows.frame(app).w,38),super::TITLE_BAR); }
                    local.hub(settings,en,layout,minute,windows.settings_area());
                } else if page == Page::Terminal && native_size.is_some() {
                    local.terminal_pane(windows.frame(app),rows,query,selected,text_selected,en,title);
                } else if page == Page::Files {
                    if native_size.is_none() {
                        local.fill(app.source(),navi::BAR);
                        if !header_tabs { local.fill(Rect::new(113,108,574,43),navi::BAR); }
                    } else if !immersive {
                        local.fill(Rect::new(0,0,windows.frame(app).w,windows.file_area().y),navi::BAR);
                    }
                    local.file_browser(windows.file_area(),en,rows,selected,query,windows.list);
                } else if native_size.is_some() {
                    local.full_tasks(&self.performance,processes,process_count,en);
                    if !immersive {local.fill(Rect::new(0,0,super::ui_width(),38),super::TITLE_BAR);}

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
                if let Some(media)=media {
                    local.fill(Rect::new(113,67,574,41),navi::BAR);
                    media.paint(&local,en);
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
        if page != Page::Files { surface.icon_pose = None; }
        let prior_icon = surface.icon_pose;
        let icon_changed=page==Page::Files && surface.icon_pose!=next_icon;
        if page==Page::Files && (icon_changed || changed) {
            let old=surface.icon_pose.take();
            if old.is_some() || next_icon.is_some() {
                let local=surface.canvas(surface.raster(app),canvas.scale);
                if !changed && let Some((r,sel,art,_))=old {
                    local.icon_pose(r,sel,art,0);
                }
                if let Some((r,sel,art,p))=next_icon {local.icon_pose(r,sel,art,p);}
            }
            surface.icon_pose=next_icon;
        }
        let only_motion = !changed && !hover_changed;
        let changed = changed || icon_changed || hover_changed;
        let native = windows.native(app, pointer.0, pointer.1);
        let text_target = menu.is_none() && windows.hit(pointer.0, pointer.1) == Some(app) && match page {
            Page::Search | Page::Rename => Rect::new(134,115,532,36).contains(native.0,native.1),
            Page::Terminal if immersive => Rect::new(12, super::ui_height()-47, super::ui_width()-24,36).contains(pointer.0,pointer.1),
            Page::Terminal if native_size.is_some() => {
                let f=windows.frame(app);
                Rect::new(f.x+12,f.y+f.h-47,f.w-24,36).contains(pointer.0,pointer.1)
            }
            Page::Terminal => Rect::new(134,356,532,34).contains(native.0,native.1),
            Page::Settings => {let p=windows.settings_point(settings,pointer.0,pointer.1);settings.text_target(p.0,p.1)},
            _ => false,
        };
        let shape = if let Some(phase) = self.busy {
            Shape::Busy(phase)
        } else if windows.dragging().is_some() {
            Shape::Grab
        } else if self.dock_motion.0.is_some() || windows.hit(pointer.0,pointer.1).is_some_and(|id|
            windows.chrome(id,pointer.0,pointer.1).is_some() || windows.back_hit(id,pointer.0,pointer.1)) {
            Shape::Hand
        } else if text_target {
            Shape::Text
        } else {
            if hot.is_some() || page==Page::Files && windows.file_hit(pointer.0,pointer.1)!=Action::None {Shape::Hand}
            else {self.contextual_arrow(pointer.0)}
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
        let scene_unchanged = self.backdrop.theme == super::display::theme() && !self.compositor.background_dirty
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
        // A stationary hover changes only the artwork. Clip in physical pixels
        // and redraw the pointer on top, keeping its saved background current.
        if icon_changed && scene_unchanged && self.pointer == Some(placement)
            && !windows.arrange && !immersive && menu.is_none() && !self.dock_changed
            && !self.compositor.docks.apps && !self.compositor.docks.system
            && old_chrome == chrome && moved_arrows == 0 && !self.drop_stamp.changed()
            && self.home_overlay == super::home::Overlay::None
            && let Some((r,_,_,_)) = next_icon.or(prior_icon)
            && prior_icon.is_none_or(|old| old.0 == r)
            && let Some((_,_,art)) = target
            && prior_icon.is_none_or(|old| old.2 == art)
            && only_motion
        {
            let surface = &self.compositor.surfaces[app as usize];
            let src = surface.raster(app);
            let f = windows.frame(app);
            if f.w == src.w && f.h == src.h {
                let k = canvas.scale;
                let clip = Rect::new((f.x+r.x-src.x)*k,(f.y+r.y-src.y)*k,r.w*k,r.h*k);
                // Never erase the pointer before validating an offscreen patch.
                let Some(offset) = canvas.index(clip.x,clip.y) else { return };
                self.pointer_backing.restore(&canvas,placement);
                let patch = Canvas { pixels: canvas.pixels.wrapping_add(offset), clip, ..canvas };
                patch.layer(app,f,surface,false);
                if let Some(r)=hot { patch.hover_glaze(r,false); }
                self.pointer_backing.draw(&canvas,placement,|x,y|canvas.get(x,y));
                crate::virtio_gpu::cursor_damage(clip.x as u16,clip.y as u16,clip.w as u16,clip.h as u16);
                return;
            }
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
                    let controls = controls(windows.frame(app));
                    let area = union(controls[0].1, controls[3].1);
                    let mut damage = Rect::new(area.x*canvas.scale,area.y*canvas.scale,area.w*canvas.scale,area.h*canvas.scale);
                    for position in [old,placement] {
                        let b=position.bounds(canvas.scale);
                        damage=union(damage,Rect::new(b.left as usize,b.top as usize,b.extent,b.extent));
                    }
                    crate::virtio_gpu::cursor_damage(damage.x as u16,damage.y as u16,damage.w as u16,damage.h as u16);
                }
                self.pointer_backing.restore(&canvas, old);
                if self.drop_stamp.changed(){self.drop_stamp.paint(&canvas);}
                canvas.chrome(
                    windows.frame(app),
                    windows.maximized(app),
                    hover_for(app),
                    phases[app as usize],
                    page == Page::Files,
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
                let w = (damage.x + damage.w).min(super::ui_width() * canvas.scale) - damage.x;
                let h = (damage.y + damage.h).min(super::ui_height() * canvas.scale) - damage.y;
                crate::virtio_gpu::cursor_damage(
                    damage.x as u16,
                    damage.y as u16,
                    w as u16,
                    h as u16,
                );
                cache.last = current;
            } else {
                self.backdrop.draw(&canvas);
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
                canvas.fullscreen_terminal(rows,query,selected,text_selected,title);
            } else {
                canvas.fill(frame, super::PAPER);
                canvas.full_layer(app,&self.compositor.surfaces[app as usize].pixels);
            }
            if windows.top_revealed {
                let is_navi = matches!(page,Page::Files|Page::Terminal);
                canvas.fill(Rect::new(0,0,super::ui_width(),38),if is_navi { navi::BAR } else { super::TITLE_BAR });
                canvas.fill(Rect::new(0,37,super::ui_width(),1),if is_navi { navi::EDGE } else { super::DIVIDER });
                canvas.window_title(frame,app,&self.compositor.surfaces[app as usize],en,true);
                canvas.chrome(frame,true,hover_for(app),phases[app as usize],is_navi);
                if page == Page::Files {

                    file_tabs.draw(&canvas,en,windows.tab_origin(app).unwrap());
                }
            }
        } else if page != Page::Search && scene_unchanged && !self.compositor.docks.apps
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
            canvas.layer(app, frame, &self.compositor.surfaces[app as usize],false);
            canvas.window_title(
                frame,
                app,
                &self.compositor.surfaces[app as usize],
                en,
                false,
            );
            if page == Page::Files && let Some(origin) = windows.tab_origin(app) {file_tabs.draw(&canvas,en,origin);}
            canvas.chrome(
                frame,
                windows.maximized(app),
                hover_for(app),
                phases[app as usize],
                page == Page::Files,
            );
        } else {
            self.backdrop.draw(&canvas);
            for id in windows.visible() {
                canvas.window(windows, id, &self.compositor.surfaces[id as usize], en, hover_for(id), phases[id as usize], file_tabs);
            }
        }
        if let Some(r)=hot { canvas.hover_glaze(r,page==Page::Search); }
        let docks = self.compositor.docks;
        if docks.apps {
            self.workspace_dock(&canvas,windows,app.page(),en,full);
            canvas.minimized(self.compositor.hidden, en);
        }
        canvas.home_docks(
            en,
            self.home_overlay,
            layout,
            full,
            docks.apps,
            docks.system,
            self.space,
            &self.feed,
        );
        self.drop_stamp.capture(&canvas,docks.system && !immersive);
        if windows.arrange {
            canvas.tiles(windows, en);
        }
        if !immersive || windows.top_revealed {
            canvas.global_bar(page,en,if immersive{38}else{0},menu);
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
