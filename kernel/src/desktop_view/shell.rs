//! The launcher and its application windows share hit targets with the renderer.
use super::{
    Action, BLUE, BUTTON_EDGE, Canvas, DIVIDER, Font, INK, MUTED, PAPER, Placement, Rect, Shape,
    WHITE, blend, wallpaper_color,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Terminal,
    Tasks,
    Desktop,
    Files,
    Bin,
    Search,
    Settings,
    Preview,
    Clipboard,
    Rename,
}

pub const SHELL_ROWS: usize = 6;
pub(super) const DOCK: Rect = Rect::new((super::WIDTH-432)/2, super::HEIGHT-60, 432, 56);
pub(super) const SETTINGS_CLOSE: Rect = Rect::new(684, 71, 32, 24);
pub(super) const APP_WINDOW: Rect = Rect::new(112, 66, 576, 342);
const BACK: Rect = Rect::new(128, 76, 32, 24);
const CLOSE: Rect = Rect::new(642, 76, 32, 24);
const SEARCH_FIELD: Rect = Rect::new(134, 115, 532, 36);
fn search_results(count: usize) -> Rect {
    Rect::new(130, 156, 540, 12 + ROW_STEP * count.clamp(1, SHELL_ROWS))
}

pub fn search_hit(x:i32,y:i32,count:usize) -> bool {
    SEARCH_FIELD.contains(x,y) || search_results(count).contains(x,y)
}

const ROW_TOP: usize = 162;
const ROW_STEP: usize = 32;
const COMMAND: Rect = Rect::new(490, 364, 176, 32);
const TRANSFERS: [(Action, Rect, &str, &str); 3] = [
    (Action::Copy, Rect::new(134, 364, 105, 32), "Copy", "Copier"),
    (Action::Cut, Rect::new(249, 364, 105, 32), "Cut", "Couper"),
    (
        Action::Paste,
        Rect::new(364, 364, 105, 32),
        "Paste",
        "Coller",
    ),
];
const HISTORY: Rect = Rect::new(494, 113, 172, 32);
const PURGE: Rect = Rect::new(304, 364, 176, 32);
const DOCK_ITEMS: [(Page, Action); 4] = [
    (Page::Files, Action::Files),
    (Page::Search, Action::Search),
    (Page::Settings, Action::Settings),
    (Page::Bin, Action::Bin),
];
const GLASS: u32 = 0xece9ff;
const GLASS_EDGE: u32 = 0xe6f6ff;
const AMBER_INK: u32 = 0x854210;

const fn row(index: usize) -> Rect {
    Rect::new(134, ROW_TOP + ROW_STEP * index, 532, 30)
}

const fn filter_button(index: usize) -> Rect { Rect::new(134 + 133 * index, 364, 129, 29) }

const fn dock_item(index: usize) -> Rect {
    Rect::new(DOCK.x+8+104*index,DOCK.y+10,104,36)
}

pub fn dock_click(x: i32, y: i32) -> Action {
    DOCK_ITEMS.iter().enumerate().find_map(|(index, &(_, action))|
        dock_item(index).contains(x,y).then_some(action)
    ).unwrap_or(Action::None)
}

pub fn shell_click(page: Page, x: u16, y: u16) -> Action {
    let hit = |rect: Rect| rect.contains(i32::from(x), i32::from(y));
    match page {
        Page::Desktop => return Action::None,
        #[cfg(feature = "desktop-session")]
        Page::Settings => return Action::None,
        #[cfg(not(feature = "desktop-session"))]
        Page::Settings => {
            return if hit(super::settings_rect(SETTINGS_CLOSE)) {
                Action::Desktop
            } else {
                Action::None
            };
        }
        _ => {}
    }
    #[cfg(not(feature = "desktop-session"))]
    if hit(CLOSE) {
        return Action::Desktop;
    }
    #[cfg(not(feature = "desktop-session"))]
    if hit(BACK) {
        return Action::Back;
    }
    if page == Page::Search && let Some(scope) = (0..4).find(|&i| hit(filter_button(i))) { return Action::SearchScope(scope); }
    if page == Page::Files {
        if hit(HISTORY) {
            return Action::Clipboard;
        }
        for (action, rect, _, _) in TRANSFERS {
            if hit(rect) {
                return action;
            }
        }
    }
    if page == Page::Clipboard && hit(PURGE) {
        return Action::ClearClips;
    }
    if page == Page::Bin && hit(PURGE) {
        return Action::Purge;
    }
    if hit(COMMAND) {
        match page {
            Page::Files => return Action::Trash,
            Page::Clipboard => return Action::ChooseClip,
            Page::Rename => return Action::Rename,
            Page::Bin => return Action::Restore,
            _ => {}
        }
    }
    if page == Page::Preview {
        return Action::None;
    }
    (0..SHELL_ROWS)
        .find(|&index| hit(row(index)))
        .map_or(Action::None, Action::Row)
}

const TEXT_BYTES: usize = 192;

struct CachedText {
    bytes: [u8; TEXT_BYTES],
    len: usize,
}

impl CachedText {
    const EMPTY: Self = Self {
        bytes: [0; TEXT_BYTES],
        len: 0,
    };

    fn as_str(&self) -> &str { core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("") }

    fn visible_prefix(text: &str) -> &str {
        let mut end = text.len().min(TEXT_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    }

    fn visible_tail(text: &str) -> &str {
        let mut start = text.len().saturating_sub(TEXT_BYTES);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        &text[start..]
    }

    fn matches(&self, text: &str) -> bool {
        self.bytes[..self.len] == *text.as_bytes()
    }

    fn set(&mut self, text: &str) {
        self.len = text.len();
        self.bytes[..self.len].copy_from_slice(text.as_bytes());
    }
}

pub(super) struct Content {
    title: CachedText,
    rows: alloc::vec::Vec<CachedText>,
    query: CachedText,
    len: usize,
    selected: usize,
}

impl Content {
    pub(super) const EMPTY: Self = Self {
        title: CachedText::EMPTY,
        rows: alloc::vec::Vec::new(),
        query: CachedText::EMPTY,
        len: 0,
        selected: usize::MAX,
    };

    #[cfg(feature = "desktop-session")]
    pub(super) fn paint_terminal(&self, canvas: &Canvas, selected: bool) {
        let mut lines = [""; super::fullscreen::TERMINAL_ROWS];
        for (line,cached) in lines.iter_mut().zip(&self.rows) {*line = cached.as_str();}
        canvas.fullscreen_terminal(&lines[..self.rows.len().min(lines.len())], self.query.as_str(), selected);
    }

    pub(super) fn title(&self) -> &str {
        core::str::from_utf8(&self.title.bytes[..self.title.len]).unwrap_or("")
    }

    pub(super) fn matches(&self, title: &str, rows: &[&str], selected: usize, query: &str) -> bool {
        self.selected == selected
            && self.len == rows.len()
            && self.title.matches(CachedText::visible_prefix(title))
            && self.query.matches(CachedText::visible_tail(query))
            && self
                .rows
                .iter()
                .zip(rows)
                .all(|(cached, text)| cached.matches(CachedText::visible_prefix(text)))
    }

    pub(super) fn set(&mut self, title: &str, rows: &[&str], selected: usize, query: &str) {
        self.selected = selected;
        self.len = rows.len();
        self.title.set(CachedText::visible_prefix(title));
        self.query.set(CachedText::visible_tail(query));
        self.rows.resize_with(rows.len(), || CachedText::EMPTY);
        for (cached, text) in self.rows.iter_mut().zip(rows) {
            cached.set(CachedText::visible_prefix(text));
        }
    }
}

const FILE_MENU: &[(Action, &str, &str)] = &[
    (Action::Open, "Open", "Ouvrir"),
    (Action::Trash, "Move to bin", "Mettre au bac"),
    (Action::Info, "Get info", "Lire les informations"),
    (Action::Rename, "Rename", "Renommer"),
    (Action::Duplicate, "Duplicate", "Dupliquer"),
    (Action::Copy, "Copy", "Copier"),
    (Action::Cut, "Cut", "Couper"),
    (Action::Paste, "Paste here", "Coller ici"),
];
const FOLDER_MENU: &[(Action, &str, &str)] = &[
    (Action::Paste, "Paste here", "Coller ici"),
    (Action::Clipboard, "Clipboard", "Presse-papiers"),
];
const DESKTOP_MENU: &[(Action, &str, &str)] = &[
    (Action::Files, "Files", "Classeur"),
    (Action::Terminal, "Terminal", "Terminal"),
    (Action::Tasks, "Task manager", "Gestionnaire des tâches"),
    (Action::Search, "Search", "Recherche"),
    (Action::Settings, "Settings", "Réglages"),
];
const MENU_WIDTH: usize = 216;
const MENU_ROW: usize = 26;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ContextMenu {
    x: usize,
    y: usize,
    items: &'static [(Action, &'static str, &'static str)],
    can_paste: bool,
}

impl ContextMenu {
    pub fn at(page: Page, file: bool, can_paste: bool, x: i32, y: i32) -> Option<Self> {
        let items = match (page, file) {
            (Page::Files, true) => FILE_MENU,
            (Page::Files, false) => FOLDER_MENU,
            (Page::Desktop, _) => DESKTOP_MENU,
            _ => return None,
        };
        let height = 12 + items.len() * MENU_ROW;
        Some(Self {
            x: x.clamp(0, (super::WIDTH - MENU_WIDTH) as i32) as usize,
            y: y.clamp(0, (super::HEIGHT - height) as i32) as usize,
            items,
            can_paste,
        })
    }

    fn line(self, row: usize) -> Rect {
        Rect::new(
            self.x + 5,
            self.y + 6 + row * MENU_ROW,
            MENU_WIDTH - 10,
            MENU_ROW,
        )
    }

    pub fn hit(self, x: i32, y: i32) -> Action {
        self.items
            .iter()
            .enumerate()
            .find_map(|(row, &(action, _, _))| {
                (self.line(row).contains(x, y) && (action != Action::Paste || self.can_paste))
                    .then_some(action)
            })
            .unwrap_or(Action::None)
    }
}

impl super::View {
    /// The settings page uses title for the keyboard layout and query for its typing test.
    /// A list supplies up to SHELL_ROWS visible entries and a selection relative to that slice.
    #[allow(clippy::too_many_arguments)]
    pub fn shell(
        &mut self,
        page: Page,
        english: bool,
        title: &str,
        rows: &[&str],
        selected: usize,
        query: &str,
        full_bin: bool,
        menu: Option<ContextMenu>,
        pointer: (i32, i32),
    ) {
        if page == Page::Settings {
            self.update_settings(english, title, query, pointer, Some(full_bin));
            return;
        }

        let Some(canvas) = Canvas::current() else {
            return;
        };
        let new_scene = self.base != canvas.pixels.addr()
            || self.scale != canvas.scale
            || self.page != Some(page)
            || self.menu != menu;
        let new_language = self.english != english;
        let title = CachedText::visible_prefix(title);
        let query = if page == Page::Search {
            CachedText::visible_tail(query)
        } else {
            CachedText::visible_prefix(query)
        };
        let rows = &rows[..rows.len().min(SHELL_ROWS)];
        let selected = if selected < rows.len() {
            selected
        } else {
            usize::MAX
        };
        #[cfg(feature = "desktop-session")]
        let minute = crate::desktop_clock::minute();
        #[cfg(feature = "desktop-session")]
        let draw_home =
            page == Page::Desktop && (new_scene || new_language || self.clock_minute != minute);
        #[cfg(not(feature = "desktop-session"))]
        let draw_home = false;
        let draw_window = page != Page::Desktop
            && (new_scene || new_language || !self.shell.matches(title, rows, selected, query));
        let draw_dock = new_scene || new_language || self.full_bin != full_bin || self.dock_changed;
        let shape = match self.busy {
            Some(phase) => Shape::Busy(phase),
            None if page == Page::Search && SEARCH_FIELD.contains(pointer.0, pointer.1) => {
                Shape::Text
            }
            None => Shape::Arrow,
        };
        let placement = Placement::at(pointer, shape);

        let hovered = menu.map_or(Action::None, |overlay| overlay.hit(pointer.0, pointer.1));
        #[cfg(feature = "desktop-session")]
        if self.dock_changed && !new_scene && !new_language && !draw_home && !draw_window
            && self.full_bin == full_bin && menu.is_none() && !self.drop_stamp.changed()
            && self.home_overlay == super::home::Overlay::None && self.dock_frame(&canvas, placement, full_bin) {
            return;
        }
        let draw_menu_frame = new_scene || new_language || draw_home || draw_window || draw_dock;
        let draw_menu = menu.is_some() && (draw_menu_frame || hovered != self.menu_hover);
        if !draw_menu
            && !draw_home
            && !draw_window
            && !draw_dock
            && let Some(old) = self.pointer
        {
            #[cfg(feature="desktop-session")]
            if self.drop_stamp.changed() {
                self.pointer_backing.restore(&canvas,old);
                self.drop_stamp.paint(&canvas);
                self.pointer_backing.draw(&canvas,placement,|x,y|canvas.get(x,y));
                self.pointer=Some(placement);
                return;
            }
            if old != placement {
                self.pointer_backing.move_to(&canvas, old, placement);
                self.pointer = Some(placement);
            }
            return;
        }
        if new_scene {
            canvas.wallpaper();
        } else if let Some(old) = self.pointer {
            self.pointer_backing.restore(&canvas, old);
            #[cfg(feature="desktop-session")]
            self.drop_stamp.restore(&canvas);
        }
        #[cfg(feature = "desktop-session")]
        if draw_home {
            if !new_scene {
                canvas.restore_wallpaper(Rect::new(super::WIDTH/2-170, 44, 340, 107));
            }
            canvas.clock(minute, english);
            canvas.home(english,self.home_overlay,&self.home_layout,full_bin);
            self.clock_minute = minute;
        }
        if draw_window {
            canvas.shell_window(page, english, title, rows, selected, query, false,
                #[cfg(feature = "desktop-session")]
                &self.performance,
            );
            self.shell.set(title, rows, selected, query);
        }
        if draw_dock {
            canvas.dock(page, english, full_bin,self.dock_motion);
            #[cfg(feature="desktop-session")]
            canvas.minimized(self.compositor.hidden,english);
        }

        #[cfg(feature="desktop-session")]
        self.drop_stamp.capture(&canvas,page==Page::Desktop);
        if draw_menu && let Some(overlay) = menu {
            canvas.context_menu(overlay, hovered, english, draw_menu_frame);
        }
        self.menu = menu;
        self.menu_hover = hovered;
        self.base = canvas.pixels.addr();
        self.scale = canvas.scale;
        self.page = Some(page);
        self.english = english;
        self.full_bin = full_bin;
        self.pointer = Some(placement);
        self.pointer_backing
            .draw(&canvas, placement, |x, y| canvas.get(x, y));
    }
}

fn label(english: bool, en: &'static str, fr: &'static str) -> &'static str {
    if english { en } else { fr }
}

pub(super) fn app_name(page: Page, english: bool) -> &'static str {
    match page {
        Page::Desktop => label(english, "Desktop", "Bureau"),
        Page::Files => label(english, "Files", "Classeur"),
        Page::Bin => label(english, "Bin", "Bac"),
        Page::Search => label(english, "Search", "Recherche"),
        Page::Settings => label(english, "Settings", "Réglages"),
        Page::Clipboard => label(english, "Clipboard", "Presse-papiers"),
        Page::Rename => label(english, "Rename", "Renommer"),
        Page::Terminal => "Terminal",
        Page::Tasks => label(english, "Task manager", "Gestionnaire des tâches"),
        Page::Preview => label(english, "Preview", "Aperçu"),
    }
}

#[cfg(feature = "desktop-session")]
impl super::View {
    pub(super) fn dock_frame(&mut self, canvas: &Canvas, placement: Placement, full: bool) -> bool {
        let Some(old) = self.pointer else {
            return false;
        };
        self.pointer_backing.restore(canvas, old);
        let scale = canvas.scale;
        let old_bounds = old.bounds(scale);
        let new_bounds = placement.bounds(scale);
        let mut left = (old_bounds.left.min(new_bounds.left)) as usize;
        let mut top = (old_bounds.top.min(new_bounds.top)) as usize;
        let mut right = (old_bounds.left as usize + old_bounds.extent)
            .max(new_bounds.left as usize + new_bounds.extent);
        let mut bottom = (old_bounds.top as usize + old_bounds.extent)
            .max(new_bounds.top as usize + new_bounds.extent);
        for (index, (page, _)) in DOCK_ITEMS.iter().enumerate() {
            if Some(*page) != self.previous_dock && Some(*page) != self.dock_motion.0 {
                continue;
            }
            let tile = dock_item(index);
            let (x, y) = (tile.x + tile.w / 2 - 13, DOCK.y + 6);
            // Every icon lies in the fully opaque inner part of the dock glass shape.
            for py in y * scale..(y + 26) * scale {
                for px in x * scale..(x + 26) * scale {
                    canvas.set(
                        px,
                        py,
                        blend(wallpaper_color(px / scale, py / scale), GLASS, 202),
                    );
                }
            }
            canvas.dock_sprite(
                *page,
                x,
                y,
                full,
                if Some(*page) == self.dock_motion.0 {
                    self.dock_motion.1
                } else {
                    0
                },
            );
            left = left.min(x * scale);
            top = top.min(y * scale);
            right = right.max((x + 26) * scale);
            bottom = bottom.max((y + 26) * scale);
        }
        self.pointer_backing
            .draw(canvas, placement, |x, y| canvas.get(x, y));
        self.pointer = Some(placement);
        crate::virtio_gpu::cursor_damage(
            left as u16,
            top as u16,
            (right - left) as u16,
            (bottom - top) as u16,
        );
        true
    }
}

impl Canvas {
    pub(super) fn context_menu(&self, menu: ContextMenu, hovered: Action, english: bool, frame: bool) {
        let fill = 0xf3f0fa;
        if frame {
            let rect = Rect::new(menu.x, menu.y, MENU_WIDTH, menu.items.len() * MENU_ROW + 12);
            self.glass(rect, 10, |x, y, alpha, edge| {
                blend(self.get(x, y), blend(fill, 0xb8b3ce, edge), alpha)
            });
        }
        for (row, &(action, en, fr)) in menu.items.iter().enumerate() {
            let rect = menu.line(row);
            let hot = action == hovered;
            self.fill(rect, if hot { BLUE } else { fill });
            if !hot && matches!(action, Action::Trash | Action::Info | Action::Copy) {
                self.fill(Rect::new(rect.x + 9, rect.y, rect.w - 18, 1), DIVIDER);
            }
            let color = if hot {
                WHITE
            } else if action == Action::Paste && !menu.can_paste {
                MUTED
            } else {
                INK
            };
            self.label(
                rect.x + 11,
                rect.y + 18,
                label(english, en, fr),
                Font::Body,
                color,
            );
        }
    }

    pub(super) fn dock(&self, page: Page, english: bool, full_bin: bool, motion: (Option<Page>, usize)) {
        self.glass(DOCK, 24, |x, y, inside, edge| {
            let base = wallpaper_color(x / self.scale, y / self.scale);
            let glass = blend(base, GLASS, 202);
            let rim = blend(glass, GLASS_EDGE, 208);
            blend(base, blend(glass, rim, edge), inside)
        });

        let bin = dock_item(DOCK_ITEMS.len() - 1);
        self.fill(Rect::new(bin.x, DOCK.y + 12, 1, DOCK.h - 24), 0x89a9c2);

        for (index, (item, _)) in DOCK_ITEMS.into_iter().enumerate() {
            let tile = dock_item(index);
            let center = tile.x + tile.w / 2;
            let caption = app_name(item, english);
            let atlas = Font::Caption.atlas(self.scale);
            let caption_width = caption
                .chars()
                .map(|ch| atlas.glyph(ch).advance)
                .sum::<usize>()
                .div_ceil(self.scale);
            self.dock_sprite(item, center - 13, DOCK.y + 6, full_bin, if motion.0==Some(item){motion.1}else{0});
            self.text(
                center - caption_width / 2,
                DOCK.y + 45,
                caption.chars(),
                Font::Caption,
                tile.x + tile.w,
                INK,
            );
            if item == page || (page == Page::Preview && item == Page::Files) {
                self.dock_shape(Rect::new(center - 3, DOCK.y + 50, 6, 3), 1, BLUE, BLUE);
            }
        }
    }

    // Sample the shape at the framebuffer density before compositing each pixel.
    fn glass(&self, rect: Rect, radius: usize, paint: impl Fn(usize, usize, u32, u32) -> u32) {
        let radius = radius * self.scale;
        let width = rect.w * self.scale;
        let height = rect.h * self.scale;
        let outer = (radius * 4).pow(2);
        let inner = ((radius - self.scale) * 4).pow(2);
        for v in 0..height {
            for u in 0..width {
                let x = rect.x * self.scale + u;
                let y = rect.y * self.scale + v;
                let col = u.min(width - 1 - u);
                let row = v.min(height - 1 - v);
                let (inside, rim) = if col < radius && row < radius {
                    let mut inside = 0;
                    let mut rim = 0;
                    for sy in 0..4 {
                        for sx in 0..4 {
                            let dx = (radius - col) * 4 - sx - 1;
                            let dy = (radius - row) * 4 - sy - 1;
                            let distance = dx * dx + dy * dy;
                            inside += u32::from(distance <= outer);
                            rim += u32::from(distance <= outer && distance > inner);
                        }
                    }
                    (inside, rim)
                } else {
                    (16, 16 * u32::from(col < self.scale || row < self.scale))
                };
                if inside != 0 {
                    self.set(x, y, paint(x, y, inside * 255 / 16, rim * 255 / inside));
                }
            }
        }
    }

    pub(super) fn dock_shape(&self, rect: Rect, radius: usize, fill: u32, edge: u32) {
        self.glass(rect, radius, |x, y, alpha, rim| {
            blend(self.get(x, y), blend(fill, edge, rim), alpha)
        });
    }

    pub(super) fn dock_icon(&self, item: Page, x: usize, y: usize, full: bool) {
        self.dock_sprite(item,x,y,full,0);
    }

    fn dock_sprite(&self, item: Page, x: usize, y: usize, full: bool, phase: usize) {
        let index = match item {
            Page::Files => phase, Page::Search => 4+phase, Page::Settings => 8+phase,
            Page::Bin => 12+phase, Page::Terminal => 16, Page::Tasks => 17,
            Page::Clipboard => 18, _ => return,
        };
        let bytes = include_bytes!("../../assets/dock/gallery.rle");
        let offset = |i: usize| 80 + u32::from_le_bytes(bytes[i*4..i*4+4].try_into().unwrap()) as usize;
        let data = &bytes[offset(index)..offset(index+1)];
        let mut pos = 0usize;
        for run in data[256..].chunks_exact(2) {
            let j = usize::from(run[1])*4;
            let color = u32::from_be_bytes([0,data[j],data[j+1],data[j+2]]);
            let alpha = u32::from(data[j+3]);
            let end = pos+usize::from(run[0]);
            if alpha != 0 {
                for n in pos..end {
                    let (sx,sy) = (n%52,n/52);
                    if self.scale==1 && (sx%2!=0 || sy%2!=0) {continue;}
                    let (px,py) = (x*self.scale+sx*self.scale/2,y*self.scale+sy*self.scale/2);
                    self.set(px,py,if alpha==255 {color} else {blend(self.get(px,py),color,alpha)});
                }
            }
            pos=end;
        }
        if full && item==Page::Bin {self.dock_shape(Rect::new(x+20,y+2,6,6),3,0xd28e3e,WHITE);}
    }

    pub(super) fn shell_close(&self, rect: Rect) {
        let x = rect.x + rect.w / 2 - 4;
        let y = rect.y + rect.h / 2 - 4;
        for i in 0..8 {
            self.fill(Rect::new(x + i, y + i, 2, 2), MUTED);
            self.fill(Rect::new(x + 7 - i, y + i, 2, 2), MUTED);
        }
    }

    pub(super) fn shell_window(
        &self,
        page: Page,
        english: bool,
        _title: &str,
        rows: &[&str],
        selected: usize,
        query: &str,
        text_selected: bool,
        #[cfg(feature = "desktop-session")] performance: &super::performance::Performance,
    ) {
        self.border(APP_WINDOW, super::WINDOW_EDGE, PAPER);
        self.fill(Rect::new(113, 67, 574, 40), super::TITLE_BAR);
        self.fill(Rect::new(113, 107, 574, 1), DIVIDER);
        self.rounded_corners(
            APP_WINDOW,
            22,
            super::WINDOW_EDGE,
            [super::TITLE_BAR, super::TITLE_BAR, PAPER, PAPER],
            wallpaper_color,
        );
        #[cfg(not(feature = "desktop-session"))]
        self.shell_close(CLOSE);

        #[cfg(not(feature = "desktop-session"))]
        {
        for i in 0..6 {
            self.fill(Rect::new(BACK.x + 10 + i, BACK.y + 11 - i, 2, 2), BLUE);
            self.fill(Rect::new(BACK.x + 10 + i, BACK.y + 11 + i, 2, 2), BLUE);
        }
        self.fill(Rect::new(BACK.x + 11, BACK.y + 11, 12, 2), BLUE);
        }
        #[cfg(not(feature = "desktop-session"))]
        {
            let title = if _title.is_empty() { app_name(page, english) } else { _title };
            self.text(170, 94, title.chars(), self.font_for(title, Font::Heading), CLOSE.x - 10, INK);
        }

        #[cfg(feature = "desktop-session")]
        if page == Page::Files {
            self.file_browser(super::file_browser::COMPACT, english, rows, selected, query);
            return;
        }
        #[cfg(feature = "desktop-session")]
        if page == Page::Tasks {
            self.task_tabs(english, performance.metric.is_some(), false);
            if let Some(metric) = performance.metric {
                self.task_graph(performance, metric, english, false);
                return;
            }
            for (index, text) in rows.iter().enumerate() {
                self.text(145, 179 + 31 * index, text.chars(), Font::Body, 652, INK);
            }
            return;
        }

        if matches!(page, Page::Terminal | Page::Tasks) {
            let terminal = page == Page::Terminal;
            self.label(142, 139, if terminal {
                label(english, "Local console · type help", "Console locale · tapez aide")
            } else { label(english, "User processes", "Processus utilisateur") }, Font::Caption, MUTED);
            for (index, text) in rows.iter().enumerate() {
                self.text(142, 173 + 30 * index, text.chars(), Font::Body, 658, INK);
            }
            if terminal {
                self.rounded_control(Rect::new(134, 356, 532, 34), BUTTON_EDGE, WHITE);
                self.label(146, 379, "›", Font::Body, BLUE);
                let visible = super::VisibleText::tail(query, 467, self);
                if text_selected { self.selection(167, 379, visible.chars()); }
                self.text(167, 379, visible.chars(), Font::Body, 649, if text_selected { WHITE } else { INK });
            }
            return;
        }
        if page == Page::Search {
            self.rounded_control(Rect::new(128, 156, 544, 201), 0x46455f, 0x30324e);
            self.search_field(english, query, text_selected);
            for (i, name) in ["Applications", label(english, "Files", "Fichiers"), "Actions", label(english, "Clipboard", "Presse-papiers")].iter().enumerate() {
                self.window_command(filter_button(i), name, true, false);
            }
            for (index, result) in rows.iter().enumerate() {
                let rect = row(index);
                let fill = if selected == index { 0x43456c } else { 0x30324e };
                self.rounded_control(rect, fill, fill);
                self.text(rect.x + 14, rect.y + 21, result.chars(), Font::Body, rect.x + rect.w - 60, WHITE);
                if selected == index {
                    self.label(rect.x + rect.w - 53, rect.y + 20, label(english,"Enter","Entrée"), Font::Caption, 0xe6e3fc);
                }
            }
            if rows.is_empty() { self.label(147,191,label(english,"No results","Aucun résultat"),Font::Body,WHITE); }
            return;
        }
        if page == Page::Rename {
            self.rounded_control(SEARCH_FIELD, BLUE, WHITE);
            let start = SEARCH_FIELD.x + 12;
            let right = SEARCH_FIELD.x + SEARCH_FIELD.w - 14;
            let visible = super::VisibleText::tail(query, right - start - 3, self);
            let end = self.text(
                start,
                SEARCH_FIELD.y + 25,
                visible.chars(),
                Font::Body,
                right,
                INK,
            );
            self.fill(Rect::new(end + 1, SEARCH_FIELD.y + 8, 1, 19), BLUE);
            self.label(
                146,
                182,
                label(
                    english,
                    "Enter to save, Escape to cancel",
                    "Entrée pour valider, Échap pour annuler",
                ),
                Font::Caption,
                MUTED,
            );
            self.window_command(
                COMMAND,
                label(english, "Save", "Valider"),
                !query.is_empty(),
                false,
            );
            return;
        }
        if page == Page::Search {
            self.search_field(english, query, text_selected);
        } else if page == Page::Preview {
            for (index, text) in rows.iter().enumerate() {
                let text = CachedText::visible_prefix(text);
                self.text(145, 137 + index * 30, text.chars(), Font::Body, 655, INK);
            }
            return;
        } else {
            if page == Page::Files {
                self.window_command(
                    HISTORY,
                    label(english, "Clipboard", "Presse-papiers"),
                    true,
                    false,
                );
            }
            let subtitle = if page == Page::Clipboard {
                label(
                    english,
                    "Choose a file to paste",
                    "Choisissez un élément à coller",
                )
            } else if page == Page::Bin && !query.is_empty() {
                query
            } else {
                label(english, "Name", "Nom")
            };
            let face = self.font_for(subtitle, Font::Caption);
            self.text(147, 144, subtitle.chars(), face, 654, MUTED);
            self.fill(Rect::new(134, 152, 532, 1), DIVIDER);
        }

        if rows.is_empty() {
            let message = match page {
                Page::Search if query.is_empty() => label(
                    english,
                    "Start typing to search",
                    "Saisissez un nom pour rechercher",
                ),
                Page::Search => label(english, "No results", "Aucun résultat"),
                Page::Clipboard => label(
                    english,
                    "The clipboard is empty",
                    "Le presse-papiers est vide",
                ),
                Page::Bin => label(english, "The bin is empty", "Le bac est vide"),
                _ => label(english, "This folder is empty", "Ce dossier est vide"),
            };
            self.label(146, 191, message, Font::Body, MUTED);
        }
        for (index, name) in rows.iter().enumerate() {
            let name = CachedText::visible_prefix(name);
            let line = row(index);
            if selected == index {
                self.fill(line, 0xdcecff);
                self.fill(Rect::new(line.x, line.y + 5, 3, line.h - 10), BLUE);
            } else {
                self.fill(Rect::new(line.x, line.y + line.h - 1, line.w, 1), DIVIDER);
            }
            self.document_icon(line.x + 12, line.y + 6, BLUE);
            self.text(
                line.x + 38,
                line.y + 21,
                name.chars(),
                Font::Body,
                line.x + line.w - 10,
                INK,
            );
        }

        let enabled = selected < rows.len();
        match page {
            Page::Clipboard => {
                self.window_command(
                    PURGE,
                    label(english, "Clear history", "Vider l’historique"),
                    enabled,
                    false,
                );
                self.window_command(COMMAND, label(english, "Choose", "Choisir"), enabled, false);
            }
            Page::Files => {
                for (action, rect, en, fr) in TRANSFERS {
                    let available = if action == Action::Paste {
                        !query.is_empty()
                    } else {
                        enabled
                    };
                    self.window_command(rect, label(english, en, fr), available, false);
                }
                self.fill(Rect::new(134, 355, 532, 1), DIVIDER);
                self.window_command(
                    COMMAND,
                    label(english, "Move to bin", "Mettre au bac"),
                    enabled,
                    true,
                );
            }
            Page::Bin => {
                self.fill(Rect::new(134, 355, 532, 1), DIVIDER);
                self.window_command(
                    PURGE,
                    label(english, "Delete permanently", "Supprimer du bac"),
                    enabled,
                    true,
                );
                self.window_command(
                    COMMAND,
                    label(english, "Restore", "Restaurer"),
                    enabled,
                    false,
                );
            }
            _ => {}
        }
    }

    pub(super) fn font_for(&self, text: &str, preferred: Font) -> Font {
        let atlas = preferred.atlas(self.scale);
        if text.chars().all(|ch| atlas.find(ch).is_some()) {
            preferred
        } else {
            Font::Body
        }
    }

    fn window_command(&self, rect: Rect, label: &str, enabled: bool, destructive: bool) {
        let (edge, fill, text) = if !enabled {
            (DIVIDER, PAPER, MUTED)
        } else if destructive {
            (0xe4b990, 0xffeedc, AMBER_INK)
        } else {
            (BUTTON_EDGE, 0xe3effe, BLUE)
        };
        self.rounded_control(rect, edge, fill);
        let atlas = Font::Caption.atlas(self.scale);
        let width = label
            .chars()
            .map(|ch| atlas.glyph(ch).advance)
            .sum::<usize>()
            .div_ceil(self.scale);
        let x = rect.x + rect.w.saturating_sub(width) / 2;
        self.text(
            x,
            rect.y + 21,
            label.chars(),
            Font::Caption,
            rect.x + rect.w - 8,
            text,
        );
    }

    pub(super) fn selection(&self, x: usize, baseline: usize, chars: impl Iterator<Item = char>) {
        let atlas = Font::Body.atlas(self.scale);
        let width = chars.map(|ch| atlas.glyph(ch).advance).sum::<usize>().div_ceil(self.scale);
        self.fill(Rect::new(x, baseline - 17, width, 22), 0x5445a5);
    }

    /// Sample the underlying scene before painting the glass. A coarse grid
    /// suffices for the low-frequency backdrop and keeps glyphs above it sharp.
    #[cfg(feature = "desktop-session")]
    fn frosted(&self, rect: Rect, radius: usize, tint: u32, opacity: u32) {
        let step = 8*self.scale;
        let width = (rect.w*self.scale).div_ceil(step)+1;
        let height = (rect.h*self.scale).div_ceil(step)+1;
        let mut samples = alloc::vec::Vec::with_capacity(width*height);
        for gy in 0..height {
            for gx in 0..width {
                let (mut r,mut g,mut b) = (0,0,0);
                for dy in [-8isize,-4,0,4,8] {
                    for dx in [-8isize,-4,0,4,8] {
                        let x = (rect.x*self.scale+gx*step).saturating_add_signed(dx*self.scale as isize);
                        let y = (rect.y*self.scale+gy*step).saturating_add_signed(dy*self.scale as isize);
                        let c = self.get(x.min(self.clip.x+self.clip.w-1),y.min(self.clip.y+self.clip.h-1));
                        r += (c>>16)&255; g += (c>>8)&255; b += c&255;
                    }
                }
                samples.push(blend((r/25)<<16|(g/25)<<8|(b/25),tint,opacity));
            }
        }
        self.glass(rect,radius,|x,y,coverage,rim| {
            let (u,v) = (x-rect.x*self.scale,y-rect.y*self.scale);
            let i = v/step*width+u/step;
            let frac = (u%step*255/step) as u32;
            let top = blend(samples[i],samples[i+1],frac);
            let bottom = blend(samples[i+width],samples[i+width+1],frac);
            let color = blend(top,bottom,(v%step*255/step) as u32);
            blend(self.get(x,y),blend(color,WHITE,rim/4),coverage)
        });
    }

    #[cfg(feature = "desktop-session")]
    pub(super) fn search_palette(&self, content: &Content, en: bool, selected: bool) {
        let panel = |bounds, radius, tint, opacity: u32| {
            self.glass(bounds, radius, |x,y,inside,rim| {
                let base = self.get(x,y);
                let glass = blend(base,tint,opacity);
                blend(base,blend(glass,WHITE,rim/4),inside)
            });
        };
        self.frosted(SEARCH_FIELD,18,0x181728,218);
        self.search_text(en,content.query.as_str(),selected);
        let count = content.rows.len().min(SHELL_ROWS);
        self.frosted(search_results(count),17,0x252436,196);
        for (i,entry) in content.rows.iter().take(count).enumerate() {
            let r = row(i);
            if i == content.selected { panel(r,12,WHITE,39); }
            self.text(r.x+14,r.y+21,entry.as_str().chars(),Font::Body,r.x+r.w-65,WHITE);
            if i == content.selected { self.label(r.x+r.w-56,r.y+20,label(en,"Enter","Entrée"),Font::Caption,0xe7e5f3); }
        }
        if count == 0 {self.label(148,184,label(en,"No results","Aucun résultat"),Font::Body,WHITE);}
    }

    fn search_field(&self, english: bool, query: &str, selected: bool) {
        self.rounded_control(SEARCH_FIELD, 0x777590, 0x28283c);
        self.search_text(english,query,selected);
    }

    fn search_text(&self, english: bool, query: &str, selected: bool) {
        self.search_icon(SEARCH_FIELD.x + 11, SEARCH_FIELD.y + 8, 0xeae6ff);
        let x = SEARCH_FIELD.x + 38;
        let baseline = SEARCH_FIELD.y + 24;
        let right = SEARCH_FIELD.x + SEARCH_FIELD.w - 12;
        if query.is_empty() {
            let placeholder = label(english, "Search ivOS…", "Rechercher dans ivOS…");
            self.fill(Rect::new(x, baseline - 14, 2, 18), 0xe1dcf3);
            self.text(
                x + 7,
                baseline,
                placeholder.chars(),
                Font::Body,
                right,
                0xe1dcf3,
            );
        } else {
            let atlas = Font::Body.atlas(self.scale);
            let mut width = 0;
            let mut start = query.len();
            for (index, ch) in query.char_indices().rev() {
                width += atlas.glyph(ch).advance;
                if width > (right - x - 4) * self.scale {
                    break;
                }
                start = index;
            }
            if selected { self.selection(x, baseline, query[start..].chars()); }
            let caret = self.text(x, baseline, query[start..].chars(), Font::Body, right, WHITE);
            if !selected { self.fill(Rect::new(caret + 1, baseline - 14, 2, 18), 0xe1dcf3); }
        }
    }

    fn document_icon(&self, x: usize, y: usize, ink: u32) {
        self.border(Rect::new(x, y, 14, 18), ink, WHITE);
        for iy in [5, 8, 11] {
            self.fill(Rect::new(x + 3, y + iy, 8, 1), ink);
        }
    }

    pub(super) fn search_icon(&self, x: usize, y: usize, ink: u32) {
        self.ring(x + 7, y + 7, 6, ink);
        for step in 11..17 {
            self.fill(Rect::new(x + step, y + step, 2, 2), ink);
        }
    }

    fn ring(&self, x: usize, y: usize, radius: usize, ink: u32) {
        let center_x = x * self.scale;
        let center_y = y * self.scale;
        let radius = radius * self.scale;
        let inner = radius - 2 * self.scale;
        let band = (inner * 4).pow(2)..=(radius * 4).pow(2);
        for row in center_y - radius..center_y + radius {
            for col in center_x - radius..center_x + radius {
                let mut covered = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let dx = (col * 4 + sx + 1).abs_diff(center_x * 4);
                        let dy = (row * 4 + sy + 1).abs_diff(center_y * 4);
                        if band.contains(&(dx * dx + dy * dy)) {
                            covered += 1;
                        }
                    }
                }
                if covered != 0 {
                    self.set(col, row, blend(self.get(col, row), ink, covered * 255 / 16));
                }
            }
        }
    }
}
