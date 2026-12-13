//! Logical desktop geometry is independent of the native scanout density.
use core::ptr::{read_volatile, write_volatile};

#[cfg(feature="desktop-session")]
#[path="desktop_html.rs"]
pub(crate) mod html;
#[path = "desktop_cursor.rs"]
mod cursor;
#[cfg(feature="desktop-session")]
pub(crate) mod selection;
use cursor::Shape;
#[cfg(feature = "desktop-session")]
#[path = "desktop_view/auth.rs"]
pub(crate) mod auth;
#[path = "desktop_view/shell.rs"]
mod shell;
#[cfg(feature="desktop")]
pub(crate) use shell::{mix_pixels,sample_axis};
#[cfg(feature="desktop-session")]
#[path="desktop_view/windows.rs"]
pub(crate) mod windows;
#[cfg(feature="desktop-session")]
#[path="desktop_view/compositor.rs"]
mod compositor;
#[cfg(feature="desktop-session")]
pub(crate) use compositor::Chrome;
#[cfg(feature="desktop-session")]
#[path="desktop_view/settings_hub.rs"]
pub(crate) mod settings_hub;
#[cfg(feature="desktop-session")]
#[path="desktop_view/home.rs"]
pub(crate) mod home;
#[cfg(feature="desktop-session")]
pub(crate) mod system_drop;
pub use shell::{ContextMenu, Page, SHELL_ROWS, dock_click, shell_click, search_hit};

#[cfg(feature = "desktop-session")]
#[path = "desktop_view/file_tabs.rs"]
pub(crate) mod file_tabs;
#[cfg(feature="desktop-session")]
pub(crate) mod file_browser;
#[cfg(feature="desktop-session")]
#[path="desktop_view/fullscreen.rs"]
pub(crate) mod fullscreen;
#[cfg(feature = "desktop-session")]
#[path = "desktop_view/performance.rs"]
pub(crate) mod performance;

pub(crate) const WIDTH: usize = if cfg!(feature="desktop-3x"){1200}else{800};
pub(crate) const HEIGHT: usize = if cfg!(feature="desktop-3x"){720}else{480};
#[cfg(feature="desktop-session")]
pub(crate) mod display;
#[cfg(feature="desktop-session")]
pub(crate) mod media;
#[cfg(feature="desktop-session")]
mod avatars;
#[cfg(feature="desktop-session")]
mod greeting;
#[cfg(feature="desktop-session")]
mod motion;
pub(crate) fn ui_width() -> usize {
    #[cfg(feature="desktop-session")]
    { display::workspace() }
    #[cfg(not(feature="desktop-session"))]
    { WIDTH }
}
pub(crate) fn ui_height() -> usize { ui_width()*3/5 }
const INK: u32 = 0x232522;
const MUTED: u32 = 0x60655f;
const PAPER: u32 = 0xfbfaf7;
const SIDEBAR: u32 = 0xefefec;
const DIVIDER: u32 = 0xdedfd9;
const BUTTON: u32 = 0xdceddf;
const BUTTON_EDGE: u32 = 0xc7decc;
const BLUE: u32 = 0x355f49;
const WHITE: u32 = 0xffffff;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    const fn new(x: usize, y: usize, w: usize, h: usize) -> Self {
        Self { x, y, w, h }
    }

    fn contains(self, x: i32, y: i32) -> bool {
        (self.x as i32..(self.x + self.w) as i32).contains(&x)
            && (self.y as i32..(self.y + self.h) as i32).contains(&y)
    }

    fn inset(self) -> Self {
        Self::new(self.x + 1, self.y + 1, self.w - 2, self.h - 2)
    }
}

const SETTINGS_X: usize = (WIDTH - 800) / 2;
const SETTINGS_Y: usize = (HEIGHT - 480) / 2;

fn settings_rect(rect: Rect) -> Rect {
    Rect::new(rect.x + SETTINGS_X, rect.y + SETTINGS_Y, rect.w, rect.h)
}

const LANGUAGE_BUTTON: Rect = Rect::new(496, 135, 180, 38);
const LAYOUT_BUTTON: Rect = Rect::new(496, 195, 180, 38);
const FIELD: Rect = Rect::new(289, 285, 387, 48);
const FIELD_START: usize = FIELD.x + 14;
const FIELD_END: usize = FIELD.x + FIELD.w - 14;
const FIELD_BASELINE: usize = FIELD.y + 30;
const MAX_SCALE: usize = 2;
const BUTTON_LABEL_LEFT: usize = 12;
const BUTTON_LABEL_RIGHT: usize = 22;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Arrange, Zoom, Help, ClearTerminal, Complete, Recall,
    Sona,
    DockPair,
    DockHide(Page),
    DockClose(Page),
    SearchScope(usize),
    FilePlace(usize),
    FileList(bool),
    ParentFolder,
    TaskProcesses,
    TaskPerformance,
    TaskMetric(usize),
    Terminal,
    Tasks,
    None,
    Desktop,
    Files,
    Bin,
    Search,
    Settings,
    Row(usize),
    Back,
    Copy,
    Cut,
    Paste,
    Clipboard,
    Open,
    Duplicate,
    Rename,
    Info,
    ChooseClip,
    ClearClips,
    Trash,
    Restore,
    Purge,
    Lock,
    Language,
    Layout,
}

pub fn click(x: i32, y: i32) -> Option<Action> {
    if settings_rect(LANGUAGE_BUTTON).contains(x, y) {
        Some(Action::Language)
    } else if settings_rect(LAYOUT_BUTTON).contains(x, y) {
        Some(Action::Layout)
    } else {
        None
    }
}

const BACKING_PIXELS: usize = cursor::EXTENT * cursor::EXTENT * MAX_SCALE * MAX_SCALE;
const BACKING_WORDS: usize = BACKING_PIXELS.div_ceil(64);

#[derive(Clone, Copy, Eq, PartialEq)]
struct Placement {
    point: (usize, usize),
    shape: Shape,
}

impl Placement {
    fn at(pointer: (i32, i32), shape: Shape) -> Self {
        Self {
            point: (
                pointer.0.clamp(0, ui_width() as i32 - 1) as usize,
                pointer.1.clamp(0, ui_height() as i32 - 1) as usize,
            ),
            shape,
        }
    }

    fn bounds(self, scale: usize) -> RasterPlacement {
        let extent = self.shape.extent();
        let flip_x = self.shape.directional() && self.point.0 + extent > ui_width();
        let flip_y = self.shape.directional() && self.point.1 + extent > ui_height();
        let origin = |pos, flip, limit, vertical| {
            let offset = if flip {
                1 - extent as i32
            } else {
                if vertical && self.shape==Shape::Hand {0} else {self.shape.offset()}
            };
            (pos as i32 + offset).clamp(0, (limit - extent) as i32) * scale as i32
        };
        RasterPlacement {
            left: origin(self.point.0, flip_x, ui_width(),false),
            top: origin(self.point.1, flip_y, ui_height(),true),
            extent: extent * scale,
            flip_x,
            flip_y,
        }
    }

    fn overlaps(self, area: Rect) -> bool {
        let b = self.bounds(1);
        b.left < (area.x + area.w) as i32
            && b.left + b.extent as i32 > area.x as i32
            && b.top < (area.y + area.h) as i32
            && b.top + b.extent as i32 > area.y as i32
    }
}

#[derive(Clone, Copy)]
struct RasterPlacement {
    left: i32,
    top: i32,
    extent: usize,
    flip_x: bool,
    flip_y: bool,
}

impl RasterPlacement {
    fn index(self, x: usize, y: usize) -> Option<usize> {
        let col = (x as i32 - self.left) as usize;
        let row = (y as i32 - self.top) as usize;
        (col < self.extent && row < self.extent).then(|| row * self.extent + col)
    }

    fn pixels(self, scale: usize) -> impl Iterator<Item = (usize, usize, usize, usize, usize)> {
        (0..self.extent).flat_map(move |row| {
            (0..self.extent).filter_map(move |col| {
                let x = (self.left + col as i32) as usize;
                let y = (self.top + row as i32) as usize;
                let u = if self.flip_x {
                    self.extent - 1 - col
                } else {
                    col
                };
                let v = if self.flip_y {
                    self.extent - 1 - row
                } else {
                    row
                };
                (x < ui_width() * scale && y < ui_height() * scale).then_some((
                    row * self.extent + col,
                    x,
                    y,
                    u,
                    v,
                ))
            })
        })
    }
}

struct CursorBacking {
    pixels: [u32; BACKING_PIXELS],
    painted: [u64; BACKING_WORDS],
}
impl CursorBacking {
    const EMPTY: Self = Self { pixels:[0;BACKING_PIXELS], painted:[0;BACKING_WORDS] };

    fn restore(&self, canvas: &Canvas, placement: Placement) {
        for (index, x, y, _, _) in placement.bounds(canvas.scale).pixels(canvas.scale) {
            if self.painted[index / 64] & (1 << (index % 64)) != 0 {
                canvas.set(x, y, self.pixels[index]);
            }
        }
    }

    fn draw(
        &mut self,
        canvas: &Canvas,
        placement: Placement,
        background: impl Fn(usize, usize) -> u32,
    ) {
        #[cfg(feature="desktop")]
        {
            let b=placement.bounds(canvas.scale);
            crate::virtio_gpu::pointer_footprint(b.left as u16,b.top as u16,b.extent as u16);
        }
        self.painted.fill(0);
        for (index, x, y, column, row) in placement.bounds(canvas.scale).pixels(canvas.scale) {
            let coverage = placement.shape.coverage(column, row, canvas.scale);
            if !coverage.is_clear() {
                let original = background(x, y);
                self.pixels[index] = original;
                self.painted[index / 64] |= 1 << (index % 64);
                canvas.set(x, y, coverage.over(original));
            }
        }
    }
    fn has_pixel(&self, index: usize) -> bool {
        self.painted[index / 64] & (1 << (index % 64)) != 0
    }

    // Desktop scanout is staged. Reuse the backing in place on the guarded input stack.
    #[inline(never)]
    fn move_to(&mut self, canvas: &Canvas, old: Placement, new: Placement) {
        let old_bounds = old.bounds(canvas.scale);
        let new_bounds = new.bounds(canvas.scale);
        #[cfg(feature="desktop")]
        {
            crate::ramfb::pointer_only(old_bounds.left as u16,old_bounds.top as u16,old_bounds.extent as u16);
            // Only the pointer changed in this render pass. Both footprints must reach scanout.
            let left = old_bounds.left.min(new_bounds.left) as u16;
            let top = old_bounds.top.min(new_bounds.top) as u16;
            let width = (old_bounds.left as u16 + old_bounds.extent as u16).max(new_bounds.left as u16 + new_bounds.extent as u16) - left;
            let height = (old_bounds.top as u16 + old_bounds.extent as u16).max(new_bounds.top as u16 + new_bounds.extent as u16) - top;
            let square = |b: RasterPlacement| (b.left as u16,b.top as u16,b.extent as u16);
            // A fast move can be purely horizontal or vertical. Once the
            // squares separate, transfer the destination before the source.
            if crate::virtio_gpu::active()
                && usize::from(width.max(height)) >= old_bounds.extent + new_bounds.extent
            {
                crate::virtio_gpu::cursor_pair(square(new_bounds),square(old_bounds));
            } else {
                crate::virtio_gpu::cursor_damage(left,top,width,height);
            }
            self.restore(canvas,old);
            self.draw(canvas,new,|x,y| canvas.get(x,y));
        }
        #[cfg(not(feature="desktop"))]
        {
            let mut next = Self::EMPTY;
            if old_bounds.left.abs_diff(new_bounds.left) >= old_bounds.extent.max(new_bounds.extent) as u32
                || old_bounds.top.abs_diff(new_bounds.top) >= old_bounds.extent.max(new_bounds.extent) as u32
            {
                next.draw(canvas, new, |x, y| canvas.get(x, y));
                self.restore(canvas, old);
                *self=next;
                return;
            }
            next.draw(canvas, new, |x, y| match old_bounds.index(x, y) {
                Some(i) if self.has_pixel(i) => self.pixels[i],
                _ => canvas.get(x, y),
            });
            for (i, x, y, _, _) in old_bounds.pixels(canvas.scale) {
                if self.has_pixel(i) && !new_bounds.index(x, y).is_some_and(|j| next.has_pixel(j)) {
                    canvas.set(x, y, self.pixels[i]);
                }
            }
            *self=next;
        }
    }


}

#[derive(Clone, Copy, Eq, PartialEq)]
struct VisibleText {
    chars: [char; 44],
    start: usize,
}

impl VisibleText {
    const EMPTY: Self = Self {
        chars: ['\0'; 44],
        start: 44,
    };

    fn tail(text: &str, available: usize, canvas: &Canvas) -> Self {
        let mut result = Self::EMPTY;
        let mut width = 0;
        let atlas = Font::Body.atlas(canvas.scale);
        for ch in text.chars().rev().take(result.chars.len()) {
            width += atlas.glyph(ch).advance;
            if width > available * canvas.scale {
                break;
            }
            result.start -= 1;
            result.chars[result.start] = ch;
        }
        result
    }

    fn chars(&self) -> impl Iterator<Item = char> + '_ {
        self.chars[self.start..].iter().copied()
    }
}

pub struct View {
    space:u8,
    dock_motion: (Option<Page>,usize),
    previous_dock: Option<Page>,
    reveal:usize,
    dock_next_tick: u64,
    dock_step: usize,
    dock_changed: bool,
    base: usize,
    scale: usize,
    page: Option<Page>,
    shell: shell::Content,
    #[cfg(feature="desktop-session")]
    compositor: compositor::Compositor,
    #[cfg(feature = "desktop-session")]
    pub(crate) performance: performance::Performance,
    menu: Option<ContextMenu>,
    menu_hover: Action,
    full_bin: bool,
    #[cfg(feature = "desktop-session")]
    clock_minute: Option<u64>,
    #[cfg(feature="desktop-session")]
    feed: home::Feed,
    #[cfg(feature="desktop-session")]
    home_overlay: home::Overlay,
    #[cfg(feature="desktop-session")]
    drop_stamp: system_drop::Stamp,
    #[cfg(feature="desktop-session")]
    home_layout: alloc::string::String,
    #[cfg(feature="desktop-session")]
    backdrop: display::Backdrop,
    #[cfg(feature="desktop-session")]
    motion: motion::Motion,
    english: bool,
    layout: VisibleText,
    text: VisibleText,
    pointer: Option<Placement>,
    busy: Option<u8>,
    pointer_backing: CursorBacking,
}

impl View {
    pub const fn new() -> Self {
        Self {
            space:0,
            dock_motion: (None,0), previous_dock: None, reveal:0, dock_next_tick: 0, dock_step: 0, dock_changed: false,
            base: 0,
            scale: 0,
            page: None,
            shell: shell::Content::EMPTY,
            #[cfg(feature="desktop-session")]
            compositor: compositor::Compositor::new(),
            #[cfg(feature = "desktop-session")]
            performance: performance::Performance::new(),
            menu: None,
            menu_hover: Action::None,
            full_bin: false,
            #[cfg(feature = "desktop-session")]
            clock_minute: None,
            #[cfg(feature="desktop-session")]
            feed: home::Feed::new(),
            #[cfg(feature="desktop-session")]
            home_overlay: home::Overlay::None,
            #[cfg(feature="desktop-session")]
            drop_stamp: system_drop::Stamp::new(),
            #[cfg(feature="desktop-session")]
            home_layout: alloc::string::String::new(),
            #[cfg(feature="desktop-session")]
            backdrop: display::Backdrop::new(),
            #[cfg(feature="desktop-session")]
            motion: motion::Motion::new(),
            english: false,
            layout: VisibleText::EMPTY,
            text: VisibleText::EMPTY,
            pointer: None,
            busy: None,
            pointer_backing: CursorBacking::EMPTY,
        }
    }

    /// Repaint on the next update after another view owned the framebuffer.
    fn contextual_arrow(&self,x:i32) -> Shape {
        let Some(old)=self.pointer else {return Shape::Arrow};
        let dx=x-old.point.0 as i32;
        // Keep the tip still on small, alternating and stationary reports.
        let dir=dx.signum() as i8;
        match old.shape{
            Shape::Lean(prev) if dx.abs()>2 && dir==prev=>old.shape,
            Shape::Lean(_) => Shape::Arrow,
            Shape::Arrow if dx.abs()>=18=>Shape::Lean(dir),
            _=>Shape::Arrow,
        }
    }
    pub fn invalidate(&mut self) {
        self.base = 0;
        self.pointer = None;
        self.page = None;
    }

    /// Select the busy animation phase (0–255 per turn). The next update
    /// draws the requested phase; None restores the cursor for the hover target.
    pub fn set_busy(&mut self, phase: Option<u8>) {
        self.busy = phase;
    }

    pub fn update(&mut self, english: bool, layout: &str, text: &str, pointer: (i32, i32)) {
        self.update_settings(english, layout, text, pointer, None);
    }

    fn update_settings(
        &mut self,
        english: bool,
        layout: &str,
        text: &str,
        pointer: (i32, i32),
        dock: Option<bool>,
    ) {
        let Some(canvas) = Canvas::current() else {
            return;
        };
        let layout = match layout {
            "US International" => "US Intl.",
            other => other,
        };
        let next_layout = VisibleText::tail(
            layout,
            LAYOUT_BUTTON.w - BUTTON_LABEL_LEFT - BUTTON_LABEL_RIGHT,
            &canvas,
        );
        let next_text = VisibleText::tail(text, FIELD_END - FIELD_START - 4, &canvas);
        let shape = match self.busy {
            Some(phase) => Shape::Busy(phase),
            None if settings_rect(FIELD).contains(pointer.0, pointer.1) => Shape::Text,
            None => Shape::Arrow,
        };
        let placement = Placement::at(pointer, shape);

        let page = dock.map(|_| Page::Settings);
        let new_surface =
            self.base != canvas.pixels.addr() || self.scale != canvas.scale || self.page != page;
        let new_language = new_surface || self.english != english;
        let new_layout = self.layout != next_layout;
        let new_text = self.text != next_text;
        let new_dock = dock.is_some_and(|full| new_language || self.full_bin != full);
        let redraw_pointer = new_language
            || self.pointer != Some(placement)
            || (new_dock && placement.overlaps(shell::dock_rect()))
            || (new_layout && placement.overlaps(settings_rect(LAYOUT_BUTTON)))
            || (new_text && placement.overlaps(settings_rect(FIELD)));
        if !new_layout && !new_text && !new_dock && !redraw_pointer {
            return;
        }

        if !new_language
            && !new_layout
            && !new_text
            && !new_dock
            && let Some(old) = self.pointer
        {
            self.pointer_backing.move_to(&canvas, old, placement);
            self.pointer = Some(placement);
            return;
        }

        if new_surface {
            canvas.wallpaper();
            self.base = canvas.pixels.addr();
            self.scale = canvas.scale;
            self.page = page;
        } else if redraw_pointer && let Some(previous) = self.pointer {
            self.pointer_backing.restore(&canvas, previous);
        }
        let panel = canvas.translated(SETTINGS_X, SETTINGS_Y);
        if new_language {
            panel.settings(english);
            if dock.is_some() {
                panel.shell_close(shell::SETTINGS_CLOSE);
            }
        }
        if new_language || new_layout {
            panel.button(LAYOUT_BUTTON, next_layout.chars());
        }
        if new_language {
            panel.rounded_control(FIELD, BLUE, WHITE);
        }
        if new_language || new_text {
            panel.field(english, &next_text);
        }
        if new_dock && let Some(full) = dock {
            canvas.dock(Page::Settings, english, full,self.dock_motion);
            self.full_bin = full;
        }

        self.english = english;
        self.layout = next_layout;
        self.text = next_text;
        if redraw_pointer {
            self.pointer = Some(placement);
            self.pointer_backing
                .draw(&canvas, placement, |x, y| canvas.get(x, y));
        }
    }
}

/// Boot owns the scanout until it starts the local input worker. The worker
/// submits the last milestone immediately before presenting its initial view.
#[cfg(feature = "desktop-session")]
pub(crate) fn boot_splash(stage: u8) {
    let Some(canvas) = Canvas::current() else { return };
    let scale = canvas.scale;
    let bar = Rect::new(ui_width() / 2 - 56, ui_height() / 2 + 55, 112, 4);
    if stage == 1 {
        canvas.fill(Rect::new(0, 0, ui_width(), ui_height()), 0x0d2848);
        // Alpha coverage rasterized from kernel/assets/brand/ivoire.svg at 2×.
        let mask = include_bytes!("../assets/brand/ivoire-192.a8");
        let side = 96 * scale;
        for y in 0..side {
            for x in 0..side {
                let a = u32::from(mask[(y * 192 / side) * 192 + x * 192 / side]);
                canvas.set((ui_width() / 2 - 48) * scale + x, (ui_height() / 2 - 58) * scale + y,
                           blend(0x0d2848, WHITE, a));
            }
        }
        canvas.fill(bar, 0x294b6a);
    }
    let width = bar.w * usize::from(stage) / 3;
    canvas.fill(Rect::new(bar.x, bar.y, width, bar.h), 0x61dded);
    canvas.fill(Rect::new(bar.x + width - 7, bar.y, 7, bar.h), WHITE);
    if stage > 1 {
        crate::virtio_gpu::cursor_damage((bar.x*scale) as u16, (bar.y*scale) as u16,
            (bar.w*scale) as u16, (bar.h*scale) as u16);
    }
    crate::virtio_gpu::present();
}

const WINDOW: Rect = Rect::new(70, 62, 660, 356);
const WINDOW_EDGE: u32 = 0xd2d4ce;
const TITLE_BAR: u32 = 0xf4f4f1;

fn wallpaper_ink()->u32{
    #[cfg(feature="desktop-session")]
    if display::theme()==0{return INK}
    WHITE
}

fn wallpaper_color(x: usize, y: usize) -> u32 {
    wallpaper_sample(x,y,1)
}

// A continuous field of light along three curved folds. Keep it deterministic
// so that partially restored regions agree with the cached background.
fn wallpaper_sample(x:usize,y:usize,scale:usize) -> u32 {
    #[cfg(feature="desktop-session")]
    let c=display::COLORS[display::theme()];
    #[cfg(not(feature="desktop-session"))]
    let c=[0x102e68,0x239acc,0x42e2ee,0x3049ac,0x78bbff,0x007ea4];
    let u=(x*1600/(ui_width()*scale)) as i32;
    let v=(y*960/(ui_height()*scale)) as i32;
    let shade = |n:i32| {
        let f=n.clamp(0,255) as u32;
        f*f*(765-2*f)/65025
    };
    #[cfg(feature="desktop-session")]
    if display::theme()==0{
        // Soft pearl, mint and peach blooms. Fixed-point shading remains
        // deterministic when partial damage restores only a small rectangle.
        let glow=|x:i32,y:i32|shade(255-((u-x).pow(2)+(v-y).pow(2))/3400);
        let sky=blend(c[0],c[4],shade(u/6));
        let warm=blend(sky,c[1],glow(1530,880));
        let mint=blend(warm,c[2],glow(240,950));
        return blend(mint,c[5],glow(880,340)*2/3)
    }
    let base=blend(c[0],c[1],shade(v/4+(u-720).abs()/5));
    let ribbon=|bg, d:i32, light, dark| {
        let edge=shade(236-d.abs()*4);
        let glow=shade(235-d.abs());
        let under=blend(bg,dark,shade(192-d*2));
        blend(blend(under,light,glow*2/5),0xcaf8ff,edge*3/5)
    };
    let left=300-u+(v-270).pow(2)/790-v/2;
    let top=(u-1670).pow(2)/1100+(v+66).pow(2)/740-320;
    let lower=720-(u-420)*3/8+(u-1010).pow(2)/3700-v;
    let sky=ribbon(base,-left,c[4],c[3]);
    let water=ribbon(sky,top,c[2],c[5]);
    ribbon(water,lower,c[2],c[3])
}

struct Canvas {
    pixels: *mut u32,
    stride: usize,
    scale: usize,
    clip: Rect,
}

impl Canvas {
    fn current() -> Option<Self> {
        let (pixels, width, height, stride) = crate::ramfb::surface()?;
        let scale=width/ui_width();
        if !matches!(scale,1|2) || width!=ui_width()*scale || height!=ui_height()*scale || pixels.is_null() || stride<width {return None}
        Some(Self {
            pixels,
            stride,
            scale,
            clip: Rect::new(0, 0, width, height),
        })
    }

    // A screen-space drawing group retains local layout coordinates. Its pointer and
    // bounds move together, so even an out-of-range pixel stays outside the scanout.
    fn translated(&self, dx: usize, dy: usize) -> Self {
        let (dx, dy) = (dx * self.scale, dy * self.scale);
        let left = dx.max(self.clip.x);
        let top = dy.max(self.clip.y);
        let right = self.clip.x + self.clip.w;
        let bottom = self.clip.y + self.clip.h;
        if left >= right || top >= bottom {
            return Self { pixels: self.pixels, stride: self.stride, scale: self.scale, clip: Rect::new(0,0,0,0) };
        }
        let offset = (top - self.clip.y) * self.stride + left - self.clip.x;
        // Safety: (left, top) is inside the original clipped surface.
        Self { pixels: unsafe { self.pixels.add(offset) }, stride: self.stride, scale: self.scale,
            clip: Rect::new(left-dx, top-dy, right-left, bottom-top) }
    }

    fn set(&self, x: usize, y: usize, color: u32) {
        debug_assert!(x < ui_width() * self.scale && y < ui_height() * self.scale);
        // Safety: RAMFB permanently maps these rows; callers clip to its advertised geometry.
        if let Some(i) = self.index(x,y) {
            unsafe { write_volatile(self.pixels.add(i), color) };
        }
    }

    fn get(&self, x: usize, y: usize) -> u32 {
        debug_assert!(x < ui_width() * self.scale && y < ui_height() * self.scale);
        // Safety: same mapping as set(); only the desktop task accesses the canvas.
        self.index(x,y).map_or(0, |i| unsafe { read_volatile(self.pixels.add(i)) })
    }

    fn index(&self, x:usize, y:usize) -> Option<usize> {
        let x=x.wrapping_sub(self.clip.x);
        let y=y.wrapping_sub(self.clip.y);
        if x<self.clip.w && y<self.clip.h {Some(y*self.stride+x)} else {None}
    }

    fn fill(&self, rect: Rect, color: u32) {
        for y in rect.y * self.scale..(rect.y + rect.h) * self.scale {
            for x in rect.x * self.scale..(rect.x + rect.w) * self.scale {
                self.set(x, y, color);
            }
        }
    }

    fn border(&self, rect: Rect, border: u32, fill: u32) {
        self.fill(rect, border);
        self.fill(rect.inset(), fill);
    }

    fn text(
        &self,
        x: usize,
        baseline: usize,
        chars: impl Iterator<Item = char>,
        font: Font,
        right: usize,
        color: u32,
    ) -> usize {
        let mut pen = x * self.scale;
        let baseline = (baseline * self.scale) as isize;
        let right = right * self.scale;
        let atlas = font.atlas(self.scale);
        for ch in chars {
            let glyph = atlas.glyph(ch);
            let end = pen + glyph.advance;
            if end > right {
                break;
            }
            let left = pen as isize + glyph.left;
            let top = baseline + glyph.top;
            let mut coverage = Coverage::new(glyph.coverage);
            for row in 0..glyph.height {
                let y = (top + row as isize) as usize;
                for column in 0..glyph.width {
                    let x = (left + column as isize) as usize;
                    let alpha = coverage.pixel();
                    if y >= ui_height() * self.scale || x >= right || alpha == 0 {
                        continue;
                    }
                    let pixel = if alpha == 255 {
                        color
                    } else {
                        blend(self.get(x, y), color, u32::from(alpha))
                    };
                    self.set(x, y, pixel);
                }
            }
            pen = end;
        }
        pen.div_ceil(self.scale)
    }

    fn label(&self, x: usize, baseline: usize, label: &str, font: Font, color: u32) {
        self.text(x, baseline, label.chars(), font, ui_width(), color);
    }

    fn restore_wallpaper(&self, rect: Rect) {
        for row in rect.y * self.scale..(rect.y + rect.h) * self.scale {
            for column in rect.x * self.scale..(rect.x + rect.w) * self.scale {
                self.set(column, row, wallpaper_sample(column,row,self.scale));
            }
        }
    }

    fn wallpaper(&self) {
        self.restore_wallpaper(Rect::new(0, 0, ui_width(), ui_height()));
        self.wordmark();
    }

    fn wordmark(&self) {
        let base=if ui_width()==800{25}else{70};
        self.fill(Rect::new(base, 28, 5, 16), 0xff9a44);
        self.fill(Rect::new(base+5, 28, 5, 16), WHITE);
        self.fill(Rect::new(base+10, 28, 5, 16), 0x39ba86);
        self.label(base+26, 44, "ivOS", Font::Heading, wallpaper_ink());
    }

    #[cfg(feature = "desktop-session")]
    fn centered(&self, center: usize, baseline: usize, text: &str, font: Font, ink: u32) {
        let width = text.chars().map(|ch| font.atlas(self.scale).glyph(ch).advance)
            .sum::<usize>().div_ceil(self.scale);
        self.label(center.saturating_sub(width / 2), baseline, text, font, ink);
    }

    #[cfg(feature = "desktop-session")]
    fn clock(&self, minute: Option<u64>, english: bool) {
        let Some(minute) = minute else { return };
        let (time, date) = crate::desktop_clock::labels(minute, english);
        self.centered(ui_width()/2, 70, &date, Font::Body, wallpaper_ink());
        self.centered(ui_width()/2, 138, &time, Font::Clock, wallpaper_ink());
    }

    fn button(&self, rect: Rect, label: impl Iterator<Item = char>) {
        self.rounded_control(rect, BUTTON_EDGE, BUTTON);
        self.text(
            rect.x + BUTTON_LABEL_LEFT,
            rect.y + 25,
            label,
            Font::Body,
            rect.x + rect.w - BUTTON_LABEL_RIGHT,
            INK,
        );
        let x = rect.x + rect.w - 18;
        let y = rect.y + 16;
        for step in 0..4 {
            self.fill(Rect::new(x + step, y + step, 2, 2), BLUE);
            self.fill(Rect::new(x + 6 - step, y + step, 2, 2), BLUE);
        }
    }

    fn rounded_control(&self, rect: Rect, edge: u32, fill: u32) {
        self.border(rect, edge, fill);
        self.rounded_corners(rect, 12, edge, [fill; 4], |_, _| PAPER);
    }

    fn rounded_corners(
        &self,
        rect: Rect,
        radius: usize,
        edge: u32,
        fills: [u32; 4],
        background: impl Fn(usize, usize) -> u32,
    ) {
        // A cubic superellipse meets the straight edges with zero curvature.
        // Blend its two contours from subpixel coverage at the actual framebuffer density.
        let radius = radius * self.scale;
        let outer = (radius as i32 * 4).pow(3);
        let inner = ((radius - self.scale) as i32 * 4).pow(3);
        for row in 0..radius {
            for col in 0..radius {
                let (mut outside, mut border) = (0u32, 0u32);
                for sy in 0..4 {
                    for sx in 0..4 {
                        let dx = ((radius - col) * 4 - sx - 1) as i32;
                        let dy = ((radius - row) * 4 - sy - 1) as i32;
                        let d = dx.pow(3) + dy.pow(3);
                        if d > outer {
                            outside += 1;
                        } else if d > inner {
                            border += 1;
                        }
                    }
                }
                let left = rect.x * self.scale + col;
                let right = (rect.x + rect.w) * self.scale - 1 - col;
                let top = rect.y * self.scale + row;
                let bottom = (rect.y + rect.h) * self.scale - 1 - row;
                for (x, y, fill) in [
                    (left, top, fills[0]),
                    (right, top, fills[1]),
                    (left, bottom, fills[2]),
                    (right, bottom, fills[3]),
                ] {
                    let inside = 16 - outside;
                    let ink = if inside == 0 {
                        fill
                    } else {
                        blend(fill, edge, border * 255 / inside)
                    };
                    self.set(
                        x,
                        y,
                        blend(
                            background(x / self.scale, y / self.scale),
                            ink,
                            inside * 255 / 16,
                        ),
                    );
                }
            }
        }
    }

    fn settings(&self, english: bool) {
        let label = |en: &'static str, fr: &'static str| if english { en } else { fr };
        self.border(WINDOW, WINDOW_EDGE, PAPER);
        self.fill(Rect::new(71, 63, 658, 40), TITLE_BAR);
        self.fill(Rect::new(71, 103, 658, 1), DIVIDER);
        self.fill(Rect::new(71, 104, 181, 313), SIDEBAR);
        self.fill(Rect::new(252, 104, 1, 313), DIVIDER);

        self.rounded_corners(
            WINDOW,
            22,
            WINDOW_EDGE,
            [TITLE_BAR, TITLE_BAR, SIDEBAR, PAPER],
            |x, y| wallpaper_color(x + SETTINGS_X, y + SETTINGS_Y),
        );

        self.fill(Rect::new(90, 77, 13, 13), BLUE);
        for y in [80, 85] {
            self.fill(Rect::new(92, y, 9, 1), WHITE);
        }
        self.fill(Rect::new(94, 79, 2, 3), WHITE);
        self.fill(Rect::new(98, 84, 2, 3), WHITE);
        self.label(116, 91, label("Settings", "Paramètres"), Font::Heading, INK);

        self.label(91, 137, label("System", "Système"), Font::Caption, MUTED);
        self.fill(Rect::new(90, 146, 142, 40), 0xcde3fa);
        self.fill(Rect::new(90, 146, 3, 40), BLUE);
        self.label(107, 173, label("Input", "Saisie"), Font::Body, INK);

        self.label(289, 155, label("Language", "Langue"), Font::Body, INK);
        self.label(
            289,
            177,
            label("Desktop interface", "Interface du bureau"),
            Font::Caption,
            MUTED,
        );
        self.fill(Rect::new(289, 184, 387, 1), DIVIDER);
        self.label(289, 215, label("Keyboard", "Clavier"), Font::Body, INK);
        self.label(
            289,
            237,
            label("Physical key layout", "Disposition des touches"),
            Font::Caption,
            MUTED,
        );
        self.fill(Rect::new(289, 244, 387, 1), DIVIDER);
        self.label(
            289,
            276,
            label("Typing test", "Essai de saisie"),
            Font::Heading,
            INK,
        );
        self.button(LANGUAGE_BUTTON, label("English", "Français").chars());

        self.fill(Rect::new(289, 364, 387, 1), DIVIDER);
        self.border(Rect::new(289, 378, 29, 24), DIVIDER, WHITE);
        self.border(Rect::new(448, 378, 29, 24), DIVIDER, WHITE);
        self.label(296, 396, "F1", Font::Caption, BLUE);
        self.label(455, 396, "F2", Font::Caption, BLUE);
        self.label(327, 396, label("Language", "Langue"), Font::Caption, MUTED);
        self.label(486, 396, label("Keyboard", "Clavier"), Font::Caption, MUTED);
    }

    fn field(&self, english: bool, text: &VisibleText) {
        // Editing only invalidates the text band inside the rounded outline.
        self.fill(
            Rect::new(
                FIELD_START - 2,
                FIELD.y + 4,
                FIELD_END - FIELD_START + 6,
                FIELD.h - 8,
            ),
            WHITE,
        );
        // A steady caret avoids a timer and keeps the demo still when idle.
        if text.start == text.chars.len() {
            let placeholder = if english {
                "Type here…"
            } else {
                "Tapez ici…"
            };
            self.fill(Rect::new(FIELD_START, FIELD_BASELINE - 16, 2, 20), BLUE);
            self.text(
                FIELD_START + 7,
                FIELD_BASELINE,
                placeholder.chars(),
                Font::Body,
                FIELD_END,
                MUTED,
            );
        } else {
            let end = self.text(
                FIELD_START,
                FIELD_BASELINE,
                text.chars(),
                Font::Body,
                FIELD_END,
                INK,
            );
            self.fill(Rect::new(end + 1, FIELD_BASELINE - 16, 2, 20), BLUE);
        }
    }
}

fn blend(background: u32, foreground: u32, alpha: u32) -> u32 {
    let channel = |shift: u32| {
        let front = (foreground >> shift) & 0xff;
        let back = (background >> shift) & 0xff;
        ((front * alpha + back * (255 - alpha) + 127) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

#[derive(Clone, Copy)]
enum Font {
    Caption,
    Body,
    Heading,
    #[cfg(feature = "desktop-session")]
    Clock,
}

impl Font {
    fn atlas(self, scale: usize) -> Atlas {
        // The ARM desktop boots with a fixed scanout density. Link only its atlas.
        #[cfg(feature="desktop-session")]
        let scale = { let _ = scale; if cfg!(any(feature="desktop-hidpi",feature="desktop-3x")) { 2 } else { 1 } };
        Atlas(match (self, scale) {
            #[cfg(feature = "desktop-session")]
            (Self::Clock, 1) => include_bytes!("../assets/desktop-font/clock-1x.bin"),
            #[cfg(feature = "desktop-session")]
            (Self::Clock, _) => include_bytes!("../assets/desktop-font/clock-2x.bin"),
            (Self::Caption, 1) => include_bytes!("../assets/desktop-font/caption-1x.bin"),
            (Self::Caption, _) => include_bytes!("../assets/desktop-font/caption-2x.bin"),
            (Self::Body, 1) => include_bytes!("../assets/desktop-font/body-1x.bin"),
            (Self::Heading, 1) => include_bytes!("../assets/desktop-font/heading-1x.bin"),
            (Self::Body, _) => include_bytes!("../assets/desktop-font/body-2x.bin"),
            (Self::Heading, _) => include_bytes!("../assets/desktop-font/heading-2x.bin"),
        })
    }
}

struct Glyph {
    advance: usize,
    left: isize,
    top: isize,
    width: usize,
    height: usize,
    coverage: &'static [u8],
}

/// Decode a glyph sequentially. Every intermediate antialiasing value stays byte-exact.
struct Coverage<'a> {
    data: &'a [u8],
    at: usize,
    repeated: u8,
    left: u8,
}

impl<'a> Coverage<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0, repeated: 0, left: 0 }
    }

    #[inline]
    fn pixel(&mut self) -> u8 {
        if self.left != 0 {
            self.left -= 1;
            return self.repeated;
        }
        let alpha = self.data[self.at];
        self.at += 1;
        if alpha == 0 || alpha == 255 {
            self.repeated = alpha;
            self.left = self.data[self.at];
            self.at += 1;
        }
        alpha
    }
}

// tools/build_desktop_font.py emits sorted fixed-width metrics followed by
// the coverage pixels. Only generated, embedded atlases enter this reader.
struct Atlas(&'static [u8]);

impl Atlas {
    const RECORD: usize = 11;

    fn find(&self, ch: char) -> Option<Glyph> {
        let data = self.0;
        let count = u16::from_le_bytes([data[0], data[1]]) as usize;
        let mut low = 0;
        let mut high = count;
        while low < high {
            let middle = (low + high) / 2;
            let entry = &data[2 + middle * Self::RECORD..][..Self::RECORD];
            let code = u16::from_le_bytes([entry[0], entry[1]]) as u32;
            match code.cmp(&(ch as u32)) {
                core::cmp::Ordering::Less => low = middle + 1,
                core::cmp::Ordering::Greater => high = middle,
                core::cmp::Ordering::Equal => {
                    let width = usize::from(entry[6]);
                    let height = usize::from(entry[7]);
                    let offset =
                        u32::from_le_bytes([entry[2], entry[3], entry[4], entry[5]]) as usize;
                    let start = 2 + count * Self::RECORD + offset;
                    return Some(Glyph {
                        advance: usize::from(entry[Self::RECORD-1]),
                        left: entry[8] as i8 as isize,
                        top: entry[9] as i8 as isize,
                        width,
                        height,
                        coverage: &data[start..],
                    });
                }
            }
        }
        None
    }

    fn glyph(&self, ch: char) -> Glyph {
        self.find(ch)
            .unwrap_or_else(|| self.find('?').expect("built-in fallback glyph"))
    }
}


#[cfg(feature = "desktop-session")]
pub(crate) fn recovery_screen(menu: bool, line: &str, result: &str) {
    let Some(canvas) = Canvas::current() else { return };
    canvas.fill(Rect::new(0, 0, ui_width(), ui_height()), 0x161827);
    let title = if menu { "Démarrage ivOS" } else { "Terminal de réparation ivOS" };
    canvas.label(52, 76, title, Font::Heading, WHITE);
    if menu {
        for (i, label) in ["Entrée   Démarrage normal", "F4   Mode sans échec hors ligne",
            "F5   Mode sans échec avec réseau", "F6   Terminal de réparation"].iter().enumerate() {
            canvas.label(52, 147 + i * 48, label, Font::Body, WHITE);
        }
    } else {
        canvas.label(52, 123, "Commandes locales : aide, disque, verifier, vider-cache", Font::Body, WHITE);
        canvas.label(52, 190, result, Font::Body, 0xd1d1ff);
        canvas.label(52, 232, ">", Font::Body, WHITE);
        canvas.label(76, 232, line, Font::Body, WHITE);
    }
}
