//! Placement and stacking of native desktop windows in logical pixels.
use super::{Page, Rect};

pub const COUNT: usize = 7;
// A 32-point command rail with 8 points of separation from its window.
pub(super) const RAIL_GUTTER: usize = 40;
const LEFT_STOP: usize = 4 + RAIL_GUTTER;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum App {
    Files,
    Search,
    Bin,
    Settings,
    Terminal,
    Tasks,
    Preview,
}

impl App {
    const ALL: [Self; COUNT] = [
        Self::Files,
        Self::Search,
        Self::Bin,
        Self::Settings,
        Self::Terminal,
        Self::Tasks,
        Self::Preview,
    ];
    pub(super) fn hidden_tiles(mask: u8) -> impl Iterator<Item = (Self, Rect)> {
        let total = mask.count_ones() as usize;
        Self::ALL
            .into_iter()
            .filter(move |a| mask & (1 << *a as usize) != 0)
            .enumerate()
            .map(move |(i, app)| (app, Rect::new(super::ui_width()/2 - total * 49 + i * 98, super::ui_height()-82, 94, 21)))
    }

    pub fn from_page(page: Page) -> Option<Self> {
        Some(match page {
            Page::Desktop => return None,
            Page::Settings => Self::Settings,
            Page::Search => Self::Search,
            Page::Bin => Self::Bin,
            Page::Terminal => Self::Terminal,
            Page::Tasks => Self::Tasks,
            Page::Preview => Self::Preview,
            _ => Self::Files,
        })
    }

    pub fn page(self) -> Page {
        match self {
            Self::Files => Page::Files,
            Self::Search => Page::Search,
            Self::Bin => Page::Bin,
            Self::Settings => Page::Settings,
            Self::Terminal => Page::Terminal,
            Self::Tasks => Page::Tasks,
            Self::Preview => Page::Preview,
        }
    }
    pub(super) fn source(self) -> Rect {
        if self == Self::Settings {
            super::WINDOW
        } else {
            super::shell::APP_WINDOW
        }
    }
    pub(super) fn title_height(self) -> usize { if self == Self::Settings {48} else {42} }
    /// Fixed-layout apps keep native text and control size when a frame expands.
    /// Smaller panes scale down uniformly so drawing and pointer projection agree.
    pub(super) fn fitted(self, frame:Rect)->Rect {
        self.fitted_source(frame,self.source())
    }

    pub(super) fn fitted_source(self,frame:Rect,src:Rect)->Rect {
        if super::ui_width()==800{return frame}
        let w=frame.w.min(src.w).min(frame.h*src.w/src.h);
        let h=frame.h.min(src.h).min(frame.w*src.h/src.w);
        Rect::new(frame.x+(frame.w-w)/2,frame.y,w,h)
    }
    fn initial(self) -> Rect {
        let mut rect = self.source();
        let delta = match self {
            Self::Search => 0,
            Self::Bin => -30,
            Self::Tasks => -18,
            Self::Terminal => 65,
            Self::Preview => {
                rect.y += 46;
                ((super::ui_width()-800)/2+88).min(235) as i32
            },
            _ => 0,
        };
        rect.x = (rect.x as i32 + delta) as usize + (super::ui_width()-800)/2;
        rect.y += (super::ui_height()-480)/2;
        rect
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Floating,
    Max,
    Fullscreen,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Layout {
    pub(super) const TILES: [(Self, &'static str, &'static str); 7] = [
        (Self::Left, "Left half", "Moitié gauche"),
        (Self::Right, "Right half", "Moitié droite"),
        (Self::TopLeft, "Top left", "Haut gauche"),
        (Self::TopRight, "Top right", "Haut droite"),
        (Self::BottomLeft, "Bottom left", "Bas gauche"),
        (Self::BottomRight, "Bottom right", "Bas droite"),
        (Self::Fullscreen, "Full screen", "Plein écran"),
    ];

    fn frame(self, saved: Rect) -> Rect {
        let workspace = Rect::new(4,36,super::ui_width()-8,super::ui_height()-40);
        let w = (workspace.w - 4) / 2;
        let h = (workspace.h - 4) / 2;
        let right = workspace.x + w + 4;
        let bottom = workspace.y + h + 4;
        match self {
            Self::Floating => saved,
            Self::Max => workspace,
            Self::Fullscreen => Rect::new(0, 0, super::ui_width(), super::ui_height()),
            Self::Left => Rect::new(4, workspace.y, w, workspace.h),
            Self::Right => Rect::new(right, workspace.y, w, workspace.h),
            Self::TopLeft => Rect::new(4, workspace.y, w, h),
            Self::TopRight => Rect::new(right, workspace.y, w, h),
            Self::BottomLeft => Rect::new(4, bottom, w, h),
            Self::BottomRight => Rect::new(right, bottom, w, h),
        }
    }
}

#[derive(Clone, Copy)]
struct Window {
    saved: Rect,
    layout: Layout,
    previous: Layout,
    before_max: Layout,
    space:u8,
    open: bool,
    hidden: bool,
}

const EMPTY: Window = Window {
    saved: Rect::new(0, 0, 0, 0),
    layout: Layout::Floating,
    previous: Layout::Floating,
    before_max: Layout::Floating,
    space:0,
    open: false,
    hidden: false,
};

pub struct Windows {
    pub(crate) space:u8,
    pub(crate) list:bool,
    slots: [Window; COUNT],
    order: [App; COUNT],
    drag: Option<(App, i32, i32)>,
    pub arrange: bool,
    pub top_revealed: bool,
    pub revision: u64,
}

impl Windows {
    pub const fn new() -> Self {
        Self {
            list:false,space:0,
            slots: [EMPTY; COUNT],
            order: [
                App::Files,
                App::Search,
                App::Bin,
                App::Settings,
                App::Terminal,
                App::Tasks,
                App::Preview,
            ],
            drag: None,
            arrange: false,
            top_revealed: false,
            revision: 1,
        }
    }

    pub fn visible(&self) -> impl DoubleEndedIterator<Item = App> + '_ {
        let front = self.order.iter().copied().rev().find(|&app| {
            let slot = self.slots[app as usize]; slot.space==self.space && slot.open && !slot.hidden
        });
        let base = if matches!(front,Some(App::Search|App::Preview)) {
            self.order.iter().copied().rev().find(|&app| {
                let slot = self.slots[app as usize];
                Some(app)!=front && slot.space==self.space && slot.open && !slot.hidden
            })
        } else { front };
        let immersive = base.filter(|&app| self.fullscreen(app));
        self.order.iter().copied().filter(move |&app| {
            let slot = self.slots[app as usize];
            slot.space==self.space && slot.open && !slot.hidden && match immersive {
                Some(full) => full == app || Some(app) == front,
                None => !self.fullscreen(app),
            }
        })
    }
    /// Test the window rectangle against the union of all windows above it.
    /// Coverage changes only at a window's top or bottom edge.
    pub fn exposed(&self, app: App) -> bool {
        let slot = self.slots[app as usize];
        if !slot.open || slot.hidden || !self.visible().any(|id|id == app) {
            return false;
        }
        if self.focused() == Some(app) {
            return true;
        }
        let frame = self.frame(app);
        let bottom = frame.y + frame.h;
        let right = frame.x + frame.w;
        let mut y = frame.y;
        while y < bottom {
            let mut next_y = bottom;
            let mut intervals = [(0, 0); COUNT];
            let mut count = 0;
            for above in self.visible().skip_while(|&id| id != app).skip(1) {
                let other = self.frame(above);
                if other.y > y {
                    next_y = next_y.min(other.y);
                }
                if other.y <= y && y < other.y + other.h {
                    next_y = next_y.min(other.y + other.h);
                    intervals[count] = (other.x, other.x + other.w);
                    count += 1;
                }
            }
            intervals[..count].sort_unstable();
            let mut covered = frame.x;
            for &(start, end) in &intervals[..count] {
                if start > covered {
                    break;
                }
                covered = covered.max(end);
            }
            if covered < right {
                return true;
            }
            y = next_y;
        }
        false
    }

    pub fn focused(&self) -> Option<App> {
        self.visible().next_back()
    }
    pub fn next_visible(&self) -> Option<App> {
        self.cycle(false)
    }
    pub fn previous_visible(&self) -> Option<App> { self.cycle(true) }
    fn cycle(&self, reverse: bool) -> Option<App> {
        let active = self.focused()? as usize;
        (1..COUNT)
            .map(|offset| App::ALL[(active + if reverse {COUNT-offset} else {offset}) % COUNT])
            .find(|app| {
                let w = self.slots[*app as usize];
                w.space==self.space && w.open && !w.hidden
            })
    }
    pub fn hidden_mask(&self) -> u8 {
        App::ALL.into_iter().fold(0, |mask, app| {
            let slot = self.slots[app as usize];
            mask | ((u8::from(slot.space==self.space && slot.open && slot.hidden)) << (app as usize))
        })
    }
    pub fn restore_target(&self, x: i32, y: i32) -> Option<App> {
        App::hidden_tiles(self.hidden_mask())
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(app, _)| app)
    }
    pub fn is_open(&self, app: App) -> bool {
        self.slots[app as usize].open
    }
    pub fn fullscreen(&self, app: App) -> bool { self.slots[app as usize].layout == Layout::Fullscreen }
    pub fn immersive(&self) -> bool { self.focused().is_some_and(|app| self.fullscreen(app)) }
    pub fn sample_top(&mut self, y: i32, menu: bool) {
        if !self.immersive() { return; }
        let shown = y <= 2 || self.top_revealed && (y < 72 || menu || self.arrange);
        if self.top_revealed != shown {
            self.top_revealed = shown;
            self.revision = self.revision.wrapping_add(1);
        }
    }
    pub fn task_area(&self) -> Option<(usize,usize)> {
        self.maximized(App::Tasks).then(|| {
            let frame=self.frame(App::Tasks);
            (frame.w,frame.h)
        })
    }

    pub fn task_point(&self,x:i32,y:i32) -> (i32,i32) {
        if self.task_area().is_some() {
            let frame=self.frame(App::Tasks);
            (x-frame.x as i32,y-frame.y as i32)
        } else {self.native(App::Tasks,x,y)}
    }

    pub(crate) fn terminal_rows(&self) -> usize {
        (self.frame(App::Terminal).h - 81)/26
    }
    pub(crate) fn tiled(&self, app: App) -> bool {
        !self.maximized(app) && self.slots[app as usize].layout != Layout::Floating
    }

    pub(crate) fn paired(&mut self) {
        self.slots[App::Files as usize].layout = Layout::Left;
        self.slots[App::Terminal as usize].layout = Layout::Right;
        self.top_revealed = false;
        self.changed();
    }

    pub(crate) fn maximized(&self, app: App) -> bool {
        matches!(self.slots[app as usize].layout, Layout::Max | Layout::Fullscreen)
    }
    pub(super) fn frame(&self, app: App) -> Rect {
        let w = self.slots[app as usize];
        let mut frame = w.layout.frame(w.saved);
        // Fixed layouts own their gutter. A floating window already has a
        // constrained origin: never shrink its raster as it reaches the edge.
        if !matches!(w.layout, Layout::Floating | Layout::Fullscreen) {
            frame.x += RAIL_GUTTER;
            frame.w -= RAIL_GUTTER;
        }
        frame
    }
    pub fn hit(&self, x: i32, y: i32) -> Option<App> {
        self.visible().rev().find(|&app| {
            self.frame(app).contains(x, y) || self.rail(app).is_some_and(|r| r.contains(x, y))
        })
    }
    pub(crate) fn title_hit(&self,app:App,x:i32,y:i32)->bool{
        let frame=self.frame(app);
        if self.maximized(app) {
            return (!self.fullscreen(app)||self.top_revealed) && y < (frame.y+38) as i32;
        }
        self.native(app,x,y).1 < if app==App::Settings {109} else {107}
    }
    pub fn native(&self, app: App, x: i32, y: i32) -> (i32, i32) {
        let (mut frame, mut src) = (self.frame(app), app.source());
        if self.fullscreen(app) { let head=app.title_height(); src.y+=head; src.h-=head; }
        frame=app.fitted_source(frame,src);
        (
            src.x as i32 + (x - frame.x as i32) * src.w as i32 / frame.w as i32,
            src.y as i32 + (y - frame.y as i32) * src.h as i32 / frame.h as i32,
        )
    }

    pub fn switch_space(&mut self,space:u8){
        self.space=space;
        self.top_revealed=false;
        self.changed();
    }

    pub fn raise(&mut self, app: App) {
        if self.focused() == Some(app) {
            return;
        }
        let w = &mut self.slots[app as usize];
        if !w.open {
            w.saved = app.initial();
            w.layout = Layout::Floating;
        }
        w.space=self.space;
        w.open = true;
        w.hidden = false;
        let i = self.order.iter().position(|a| *a == app).unwrap();
        self.order[i..].rotate_left(1);
        self.changed();
    }

    pub fn hide(&mut self, close: bool) {
        if let Some(app) = self.focused() {
            let slot = &mut self.slots[app as usize];
            slot.hidden = true;
            if close {
                slot.open = false;
            }
            self.changed();
        }
    }

    pub fn place(&mut self, layout: Layout) {
        if let Some(app) = self.focused() {
            if app == App::Search { return; }
            let w = &mut self.slots[app as usize];
            self.top_revealed = false;
            // Keep fullscreen and maximize independent: a tile can be
            // maximized, taken fullscreen, then restored in reverse order.
            w.layout = match (w.layout, layout) {
                (Layout::Fullscreen, Layout::Fullscreen | Layout::Max) => w.previous,
                (old, Layout::Fullscreen) => { w.previous = old; Layout::Fullscreen }
                (Layout::Max, Layout::Max) => w.before_max,
                (old, Layout::Max) => { w.before_max = old; Layout::Max }
                (old, next) if old == next => Layout::Floating,
                (_, next) => next,
            };
            self.changed();
        }
    }
    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.drag = None;
        self.arrange = false;
    }
    pub(super) fn dragging(&self) -> Option<App> { self.drag.map(|(app, _, _)| app) }

    pub fn start_drag(&mut self, app: App, x: i32, y: i32) {
        if app == App::Search { return; }
        let w = self.slots[app as usize];
        self.drag = match w.layout {
            Layout::Fullscreen => None,
            Layout::Floating => Some((app, x - w.saved.x as i32, y - w.saved.y as i32)),
            _ => Some((app, x, y)), // pending detach until genuine motion
        };
    }
    pub fn motion(&mut self, x: i32, y: i32) {
        if let Some((app, mut ox, mut oy)) = self.drag {
            let frame = self.frame(app);
            let slot = &mut self.slots[app as usize];
            let r = &mut slot.saved;
            if slot.layout != Layout::Floating {
                if x.abs_diff(ox).max(y.abs_diff(oy)) < 4 { return; }
                // Detach a tile or maximized window under the same fraction
                // of its title bar, retaining the original floating size.
                ox = (ox - frame.x as i32) * r.w as i32 / frame.w as i32;
                oy = (oy - frame.y as i32).clamp(0, 37);
                slot.layout = Layout::Floating;
                self.drag = Some((app, ox, oy));
                self.revision = self.revision.wrapping_add(1);
            }
            let nx = (x - ox).clamp(LEFT_STOP as i32, (super::ui_width() - r.w) as i32) as usize;
            let ny = (y - oy).clamp(32.min((super::ui_height()-r.h) as i32), (super::ui_height() - r.h) as i32) as usize;
            if (r.x, r.y) != (nx, ny) {
                r.x = nx;
                r.y = ny;
                self.revision = self.revision.wrapping_add(1);
            }
        }
    }
    pub fn release(&mut self) {
        self.drag = None;
    }
    pub fn toggle_arrange(&mut self) {
        self.arrange = !self.arrange;
        self.revision = self.revision.wrapping_add(1);
    }
    pub(super) fn panel(&self) -> Option<Rect> {
        let app = self.focused()?;
        let frame = self.frame(app);
        let (x, y) = if let Some(rail) = self.rail(app) {
            let right = rail.x + rail.w + 6;
            let x = if right + 188 <= super::ui_width() - 4 {
                right
            } else {
                rail.x.saturating_sub(194)
            };
            (x, rail.y)
        } else {
            (frame.x + 12, frame.y + 32)
        };
        Some(Rect::new(x, y.min(super::ui_height() - 180), 188, 176))
    }
    pub fn pick_layout(&self, x: i32, y: i32) -> Option<Layout> {
        let r = self.panel()?;
        if !r.contains(x, y) || y < r.y as i32 + 4 {
            return None;
        }
        Layout::TILES
            .get((y as usize - r.y - 4) / 24)
            .map(|row| row.0)
    }
}

/// The apps strip and status strip each own a segment of the bottom edge.
/// Entering an old button position alone does not reactivate a hidden strip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DockVisibility {
    pub apps: bool,
    pub system: bool,
}

impl DockVisibility {
    pub const SHOWN: Self = Self {
        apps: true,
        system: true,
    };
    pub const HIDDEN: Self = Self {
        apps: false,
        system: false,
    };

    pub fn sample(&mut self, x: i32, y: i32, windows: &Windows, overlay: super::home::Overlay) {
        if windows.focused().is_none() {
            *self = Self::SHOWN;
            return;
        }
        // Reserve the shelf while there is room. Keep a wider exit zone
        // than the activation edge so pointer travel between items is stable.
        let h=super::ui_height();
        if windows.drag.is_some() { *self=Self::HIDDEN; return; }
        let clear=!windows.immersive() && windows.visible().all(|id|{
            let f=windows.frame(id);
            f.y+f.h+if windows.hidden_mask()==0 {76}else{94} <= h
        });
        let edge=y>=h as i32-5;
        let stay=y>=h as i32-94;
        let status=x>=(super::ui_width()-183) as i32;
        self.apps=clear || overlay==super::home::Overlay::Apps || !status && (edge || stay && self.apps);
        self.system=clear || overlay==super::home::Overlay::Quick || status && (edge || stay && self.system);
    }
}
