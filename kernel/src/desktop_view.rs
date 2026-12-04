//! Shared desktop with an 800×480 logical coordinate space at 1× or 2× density.
use core::ptr::{read_volatile, write_volatile};

#[path = "desktop_cursor.rs"]
mod cursor;
use cursor::Shape;
#[cfg(feature = "desktop-session")]
#[path = "desktop_view/auth.rs"]
pub(crate) mod auth;
#[path = "desktop_view/shell.rs"]
mod shell;
pub use shell::{Page, SHELL_ROWS, shell_click};

const WIDTH: usize = 800;
const HEIGHT: usize = 480;
const INK: u32 = 0x153254;
const MUTED: u32 = 0x405c79;
const PAPER: u32 = 0xf4f9ff;
const SIDEBAR: u32 = 0xe6f1fd;
const DIVIDER: u32 = 0xcee0ef;
const BUTTON: u32 = 0xe3effe;
const BUTTON_EDGE: u32 = 0xacc9e7;
const BLUE: u32 = 0x205da0;
const WHITE: u32 = 0xffffff;

#[derive(Clone, Copy)]
struct Rect {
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
    None,
    Desktop,
    Files,
    Bin,
    Search,
    Settings,
    Row(usize),
    Back,
    Trash,
    Restore,
    Purge,
    Language,
    Layout,
}

pub fn click(x: i32, y: i32) -> Option<Action> {
    if LANGUAGE_BUTTON.contains(x, y) {
        Some(Action::Language)
    } else if LAYOUT_BUTTON.contains(x, y) {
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
                pointer.0.clamp(0, WIDTH as i32 - 1) as usize,
                pointer.1.clamp(0, HEIGHT as i32 - 1) as usize,
            ),
            shape,
        }
    }

    fn bounds(self, scale: usize) -> RasterPlacement {
        let extent = cursor::EXTENT;
        let flip_x = self.shape == Shape::Arrow && self.point.0 + extent > WIDTH;
        let flip_y = self.shape == Shape::Arrow && self.point.1 + extent > HEIGHT;
        let origin = |pos, flip, limit| {
            let offset = if flip {
                1 - extent as i32
            } else {
                self.shape.offset()
            };
            (pos as i32 + offset).clamp(0, (limit - extent) as i32) * scale as i32
        };
        RasterPlacement {
            left: origin(self.point.0, flip_x, WIDTH),
            top: origin(self.point.1, flip_y, HEIGHT),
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
                (x < WIDTH * scale && y < HEIGHT * scale).then_some((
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
    const EMPTY: Self = Self {
        pixels: [0; BACKING_PIXELS],
        painted: [0; BACKING_WORDS],
    };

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

    // A scanout can read ramfb while the CPU is painting. Publish the new sprite
    // before restoring the old footprint. Overlapping pixels share their saved background.
    #[inline(never)]
    fn move_to(&mut self, canvas: &Canvas, old: Placement, new: Placement) {
        let old_bounds = old.bounds(canvas.scale);
        let new_bounds = new.bounds(canvas.scale);
        let mut next = Self::EMPTY;
        if old_bounds.left.abs_diff(new_bounds.left) >= old_bounds.extent as u32
            || old_bounds.top.abs_diff(new_bounds.top) >= old_bounds.extent as u32
        {
            next.draw(canvas, new, |x, y| canvas.get(x, y));
            self.restore(canvas, old);
            *self = next;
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
        *self = next;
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
    base: usize,
    scale: usize,
    page: Option<Page>,
    shell: shell::Content,
    full_bin: bool,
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
            base: 0,
            scale: 0,
            page: None,
            shell: shell::Content::EMPTY,
            full_bin: false,
            english: false,
            layout: VisibleText::EMPTY,
            text: VisibleText::EMPTY,
            pointer: None,
            busy: None,
            pointer_backing: CursorBacking::EMPTY,
        }
    }

    /// Repaint on the next update after another view owned the framebuffer.
    #[cfg(feature = "desktop-session")]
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
            None if FIELD.contains(pointer.0, pointer.1) => Shape::Text,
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
            || (new_dock && placement.overlaps(shell::DOCK))
            || (new_layout && placement.overlaps(LAYOUT_BUTTON))
            || (new_text && placement.overlaps(FIELD));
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
        if new_language {
            canvas.settings(english);
            if dock.is_some() {
                canvas.shell_close(shell::SETTINGS_CLOSE);
            }
        }
        if new_language || new_layout {
            canvas.button(LAYOUT_BUTTON, next_layout.chars());
        }
        if new_language {
            canvas.rounded_control(FIELD, BLUE, WHITE);
        }
        if new_language || new_text {
            canvas.field(english, &next_text);
        }
        if new_dock && let Some(full) = dock {
            canvas.dock(Page::Settings, english, full);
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

const WINDOW: Rect = Rect::new(70, 62, 660, 356);
const WINDOW_EDGE: u32 = 0x96b7d9;
const TITLE_BAR: u32 = 0xedf6ff;

fn wallpaper_color(x: usize, y: usize) -> u32 {
    let dy = (y as i32 - 210).unsigned_abs() as usize;
    let ridge = 636usize.saturating_sub(dy * dy / 360);
    let light = (x * 25 + y * 14) / WIDTH;
    let seam = 32usize.saturating_sub(x.abs_diff(ridge)) / 2;
    let band = usize::from(x > ridge) * 30;
    ((12 + light / 2 + seam) << 16 | (53 + light + seam + band) << 8 | (103 + light + seam + band))
        as u32
}

struct Canvas {
    pixels: *mut u32,
    stride: usize,
    scale: usize,
}

impl Canvas {
    fn current() -> Option<Self> {
        let (pixels, width, height, stride) = crate::ramfb::surface()?;
        let scale = match (width, height) {
            (WIDTH, HEIGHT) => 1,
            (1600, 960) => 2,
            _ => return None,
        };
        if pixels.is_null() || stride < width {
            return None;
        }
        Some(Self {
            pixels,
            stride,
            scale,
        })
    }

    fn set(&self, x: usize, y: usize, color: u32) {
        debug_assert!(x < WIDTH * self.scale && y < HEIGHT * self.scale);
        // Safety: RAMFB permanently maps these rows; callers clip to its advertised geometry.
        unsafe { write_volatile(self.pixels.add(y * self.stride + x), color) };
    }

    fn get(&self, x: usize, y: usize) -> u32 {
        debug_assert!(x < WIDTH * self.scale && y < HEIGHT * self.scale);
        // Safety: same mapping as set(); only the desktop task accesses the canvas.
        unsafe { read_volatile(self.pixels.add(y * self.stride + x)) }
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
            for row in 0..glyph.height {
                let y = (top + row as isize) as usize;
                if y >= HEIGHT * self.scale {
                    continue;
                }
                for column in 0..glyph.width {
                    let x = (left + column as isize) as usize;
                    let alpha = glyph.coverage[row * glyph.width + column];
                    if x >= right || alpha == 0 {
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
        self.text(x, baseline, label.chars(), font, WIDTH, color);
    }

    fn wallpaper(&self) {
        // Broad layers of blue, with a bright seam along the curve at the right.
        for row in 0..HEIGHT * self.scale {
            let y = row / self.scale;
            for column in 0..WIDTH * self.scale {
                self.set(column, row, wallpaper_color(column / self.scale, y));
            }
        }
        self.fill(Rect::new(70, 28, 5, 16), 0xff9a44);
        self.fill(Rect::new(75, 28, 5, 16), WHITE);
        self.fill(Rect::new(80, 28, 5, 16), 0x39ba86);
        self.label(96, 44, "Ivoire OS", Font::Heading, WHITE);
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
            wallpaper_color,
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
}

impl Font {
    fn atlas(self, scale: usize) -> Atlas {
        Atlas(match (self, scale) {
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
                        advance: usize::from(entry[10]),
                        left: entry[8] as i8 as isize,
                        top: entry[9] as i8 as isize,
                        width,
                        height,
                        coverage: &data[start..start + width * height],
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
