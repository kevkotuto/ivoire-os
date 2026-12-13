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

// Pixel centres map to pixel centres, including when a source dimension is one.
#[inline]
pub(crate) fn sample_axis(i: usize, src: usize, dst: usize) -> usize {
    (((2*i+1)*src*128 + dst/2) / dst).saturating_sub(128).min((src-1)*256)
}

// Two packed byte pairs in parallel. The 8-bit interpolation weight and
// half-step bias fit in each 16-bit lane without carrying into its neighbour.
#[inline]
pub(crate) fn mix_pixels(a: u32, b: u32, t: u32) -> u32 {
    let lanes = |u: u32,v: u32| {
        (((u & 0xff00ff)*(256-t)+(v & 0xff00ff)*t+0x800080)>>8)&0xff00ff
    };
    lanes(a,b) | (lanes(a>>8,b>>8)<<8)
}
pub(super) fn dock_rect() -> Rect { Rect::new((super::ui_width()-432)/2-78, super::ui_height()-60,536,56) }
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
const DOCK_ITEMS: [(Page, Action); 7] = [
    (Page::Files, Action::Files),
    (Page::Terminal, Action::Terminal),
    (Page::Search, Action::Search),
    (Page::Tasks, Action::Tasks),
    (Page::Settings, Action::Settings),
    (Page::Clipboard, Action::Clipboard),
    (Page::Bin, Action::Bin),
];

const AMBER_INK: u32 = 0x854210;

const fn row(index: usize) -> Rect {
    Rect::new(134, ROW_TOP + ROW_STEP * index, 532, 30)
}

#[cfg(feature="desktop-session")]
pub(super) fn list_hover(x:i32, y:i32, count:usize) -> Option<Rect> {
    (0..count.min(SHELL_ROWS)).map(row).find(|r| r.contains(x,y))
}

#[cfg(feature="desktop-session")]
impl Canvas {
    // A transient glaze over the final surface. Selection and cursor backing
    // stay independent of hover, including in the dark search palette.
    pub(super) fn hover_glaze(&self, r: Rect, dark: bool) {
        let tint = if dark { WHITE } else { 0x41755b };
        self.glass(r, 9.min(r.h / 2).min(r.w / 2), |x,y,coverage,rim| {
            let weight = (if dark { 21 } else { 17 }) + rim / 4;
            blend(self.get(x,y),tint,weight * coverage / 255)
        });
    }
}

const fn filter_button(index: usize) -> Rect { Rect::new(134 + 133 * index, 364, 129, 29) }

fn dock_item(index: usize) -> Rect {
    let r = dock_rect();
    Rect::new(super::ui_width()/2-182+52*index,r.y,52,54)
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
    #[cfg(feature="desktop-session")]
    dock_back: alloc::vec::Vec<u32>,
    #[cfg(feature="desktop-session")]
    dock_open: u8,
    title: CachedText,
    rows: alloc::vec::Vec<CachedText>,
    query: CachedText,
    len: usize,
    selected: usize,
}

impl Content {
    pub(super) const EMPTY: Self = Self {
        #[cfg(feature="desktop-session")]
        dock_back: alloc::vec::Vec::new(),
        #[cfg(feature="desktop-session")]
        dock_open: 0,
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
        canvas.fullscreen_terminal(&lines[..self.rows.len().min(lines.len())], self.query.as_str(), self.selected, selected,self.title());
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
    (Action::Trash, "Move to Reprise", "Vers Reprise"),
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
    (Action::Files, "Navi", "Navi"),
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
    bar: bool,
    width: usize,
}

impl ContextMenu {
    #[cfg(feature="desktop-session")]
    pub fn dock(page:Page,open:bool,x:i32)->Option<Self>{
        use Action::*;
        macro_rules! commands {
            ($page:expr,$launch:expr,$en:literal,$fr:literal,$extra:expr,$ex_en:literal,$ex_fr:literal) => {
                &[($launch,$en,$fr),($extra,$ex_en,$ex_fr),(DockHide($page),"Hide","Masquer"),(DockClose($page),"Close window","Fermer la fenêtre")]
            }
        }
        let items:&'static [(Action,&str,&str)]=match page{
            Page::Files=>commands!(Page::Files,Files,"Open Navi","Ouvrir Navi",DockPair,"With Terminal","Avec le Terminal"),
            Page::Terminal=>commands!(Page::Terminal,Terminal,"Open Terminal","Ouvrir le Terminal",DockPair,"With Navi","Avec Navi"),
            Page::Bin=>commands!(Page::Bin,Bin,"Open Recovery","Ouvrir Reprise",Files,"Open Navi","Ouvrir Navi"),
            Page::Search=>commands!(Page::Search,Search,"Search","Rechercher",Clipboard,"Clipboard","Presse-papiers"),
            Page::Settings=>commands!(Page::Settings,Settings,"Settings","Réglages",Tasks,"Activity","Activité"),
            _=>return Option::None,
        };
        let items=if open {items}else{&items[..2]};
        Some(Self{x:(x-MENU_WIDTH as i32/2).clamp(0,(super::ui_width()-MENU_WIDTH) as i32) as usize,
          y:dock_rect().y-22-items.len()*MENU_ROW,items,bar:false,width:MENU_WIDTH,can_paste:false})
    }

    pub fn at(page: Page, file: bool, can_paste: bool, x: i32, y: i32) -> Option<Self> {
        let items = match (page, file) {
            (Page::Files, true) => FILE_MENU,
            (Page::Files, false) => FOLDER_MENU,
            (Page::Desktop, _) => DESKTOP_MENU,
            _ => return None,
        };
        let height = 12 + items.len() * MENU_ROW;
        Some(Self {
            x: x.clamp(0, (super::ui_width() - MENU_WIDTH) as i32) as usize,
            y: y.clamp(0, (super::ui_height() - height) as i32) as usize,
            items,
            can_paste,bar:false,width:MENU_WIDTH,
        })
    }

    fn line(self, row: usize) -> Rect {
        Rect::new(
            self.x + 5,
            self.y + 6 + row * MENU_ROW,
            self.width - 10,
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
            || self.menu != menu
            || menu.is_some_and(|m|m.bar && m.hit(pointer.0,pointer.1)!=self.menu_hover);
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
            #[cfg(feature="desktop-session")]
            None if dock_click(pointer.0,pointer.1)!=Action::None || self.home_overlay.dock_target(pointer.0,pointer.1,true,true) => Shape::Hand,
            None => self.contextual_arrow(pointer.0),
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
            #[cfg(feature="desktop-session")]
            if self.wallpaper_delay()==Some(0) && old==placement {
                self.pointer_backing.restore(&canvas,old);
                let r=self.backdrop.wave(&canvas);
                self.pointer_backing.draw(&canvas,old,|x,y|canvas.get(x,y));
                crate::virtio_gpu::cursor_damage(0,r.y as u16,r.w as u16,r.h as u16);
                return;
            }
            #[cfg(feature="desktop")]
            if old==placement { crate::virtio_gpu::unchanged(); }
            if old != placement {
                self.pointer_backing.move_to(&canvas, old, placement);
                self.pointer = Some(placement);
            }
            return;
        }
        if new_scene {
            #[cfg(feature="desktop-session")]
            self.backdrop.draw(&canvas);
            #[cfg(not(feature="desktop-session"))]
            canvas.wallpaper();
        } else if let Some(old) = self.pointer {
            self.pointer_backing.restore(&canvas, old);
            #[cfg(feature="desktop-session")]
            self.drop_stamp.restore(&canvas);
        }
        #[cfg(feature = "desktop-session")]
        if draw_home {
            if !new_scene {
                canvas.restore_wallpaper(Rect::new(super::ui_width()/2-170, 44, 340, 107));
            }
            if super::display::animated() && self.home_overlay==super::home::Overlay::None {
                self.backdrop.wave(&canvas);
            }

            canvas.home(english,self.home_overlay,&self.home_layout,full_bin,self.space,&self.feed);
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
            #[cfg(not(feature="desktop-session"))]
            canvas.dock(page, english, full_bin,self.dock_motion);
            #[cfg(feature="desktop-session")]
            {
                self.shell.dock_open = self.compositor.hidden;
                if new_scene || !self.restore_shelf(&canvas) {
                    self.prepare_shelf(&canvas);
                }
                self.shelf_apps(&canvas, page, english, full_bin, pointer.0.max(0) as usize);
            }
            #[cfg(feature="desktop-session")]
            canvas.minimized(self.compositor.hidden,english);
        }

        #[cfg(feature="desktop-session")]
        self.drop_stamp.capture(&canvas,page==Page::Desktop);
        #[cfg(feature="desktop-session")]
        if draw_home {canvas.global_bar(page,english,0,menu);}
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
        Page::Files => "Navi",
        Page::Bin => "Reprise",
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
    pub(super) fn workspace_dock(&mut self, canvas: &Canvas, windows: &super::windows::Windows,
                                 page: Page, en: bool, full: bool) {
        self.shell.dock_open = windows.visible().fold(windows.hidden_mask(), |mask, app| {
            mask | (1 << app as usize)
        });
        self.prepare_shelf(canvas);
        self.shelf_apps(canvas, page, en, full, self.pointer.map_or(0, |p| p.point.0));
    }

    fn shelf_apps(&self, canvas: &Canvas, page: Page, en: bool, full: bool, px: usize) {
        let motion = if self.home_overlay == super::home::Overlay::None {
            self.dock_motion
        } else { (None, 0) };
        let t=if self.home_overlay==super::home::Overlay::None{self.reveal}else{0};
        canvas.shelf_icons(page,en,full,motion,t,self.shell.dock_open,(self.previous_dock,px));
    }

    // Cache the actual composited scene behind the glass but excluding the
    // pointer, tooltip and icons. A magnified icon can cross a window boundary.
    fn shelf_area(scale: usize) -> Rect {
        let r = dock_rect();
        Rect::new(r.x * scale, (r.y - 12) * scale, r.w * scale, (r.h + 12) * scale)
    }

    fn prepare_shelf(&mut self, canvas: &Canvas) {

        let r = Self::shelf_area(canvas.scale);
        let saved = &mut self.shell.dock_back;
        saved.resize(r.w * r.h, 0);
        for (j, row) in saved.chunks_exact_mut(r.w).enumerate() {
            for (i, pixel) in row.iter_mut().enumerate() {
                *pixel = canvas.get(r.x + i, r.y + j);
            }
        }
    }

    fn restore_shelf(&self, canvas: &Canvas) -> bool {
        let r = Self::shelf_area(canvas.scale);
        let saved = &self.shell.dock_back;
        if saved.len() != r.w * r.h { return false; }
        for (j, row) in saved.chunks_exact(r.w).enumerate() {
            for (i, &pixel) in row.iter().enumerate() {
                canvas.set(r.x + i, r.y + j, pixel);
            }
        }
        true
    }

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
        if !self.restore_shelf(canvas) { return false; }
        self.shelf_apps(canvas, self.page.unwrap_or(Page::Desktop), self.english, full, placement.point.0);
        canvas.minimized(self.compositor.hidden, self.english);
        let r = Self::shelf_area(scale);
        left = left.min(r.x);
        top = top.min(r.y);
        right = right.max(r.x + r.w);
        bottom = bottom.max(r.y + r.h);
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
        #[cfg(feature="desktop-session")]
        if menu.bar {
            let bounds=Rect::new(menu.x,menu.y,menu.width,menu.items.len()*MENU_ROW+12);
            self.frosted(bounds,13,0x24232b,196);
            for (i,&(action,en,fr)) in menu.items.iter().enumerate(){
                let r=menu.line(i);
                let hot=action==hovered;
                if hot {self.dock_shape(r,8,0x625245,0x625245);}
                let key=shortcut(action,english);
                let right=r.x+r.w-10;
                self.text(r.x+10,r.y+18,label(english,en,fr).chars(),Font::Caption,right,
                    if action==Action::Paste && !menu.can_paste {0xaaa7aa}else{WHITE});
                if !key.is_empty(){
                    self.text(right-caption_width(key,self.scale),r.y+18,key.chars(),Font::Caption,right,0xd2cdd0);
                }
                if i+1<menu.items.len() && matches!(action,Action::ClearTerminal|Action::FileList(true)|Action::Tasks|Action::Recall|Action::Zoom|Action::Rename){
                    self.fill(Rect::new(r.x+10,r.y+r.h-1,r.w-20,1),0x656169);
                }
            }
            return;
        }
        let fill=0xfbfaf7;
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
            if !hot && matches!(action, Action::Trash | Action::Info | Action::Copy | Action::DockHide(_)) {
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

        self.shelf_icons(page, english, full_bin, motion, 0, 0, (None,0));
    }

    fn shelf_glass(&self,r:Rect) {
        let scale = self.scale;
        // Frost the actual wallpaper or window underneath. Collect all taps
        // before painting to prevent streaks. Hover reuses the completed shelf.
        const COLS: usize = 64;
        const ROWS: usize = 7;
        let mut frost = [0u32; COLS * ROWS];
        for (i, cell) in frost.iter_mut().enumerate() {
            let x = (r.x + (r.w-6) * (i % COLS)/(COLS-1)) * scale;
            let y = (r.y + 8 * (i / COLS)) * scale;
            let pair = |dy: usize| mix_pixels(self.get(x + scale, y + dy),
                                       self.get(x + 5 * scale, y + dy), 128);
            *cell = mix_pixels(pair(2 * scale), pair(6 * scale), 128);
        }
        let (w, h) = (r.w * scale, r.h * scale);
        let step_x=(COLS<<16)/w;
        let step_y=(ROWS<<16)/h;
        self.glass(r, 28, |x, y, inside, edge| {
            let (u, v) = (x - r.x * scale, y - r.y * scale);
            let sx=((u*step_x+step_x/2)>>8).saturating_sub(128);
            let sy=((v*step_y+step_y/2)>>8).saturating_sub(128);
            let row = |j: usize| {
                let i = sx >> 8;
                let line = &frost[j * COLS..][..COLS];
                mix_pixels(line[i], line[(i+1).min(COLS-1)], (sx & 255) as u32)
            };
            let j = sy >> 8;
            let scene = mix_pixels(row(j), row((j+1).min(ROWS-1)), (sy & 255) as u32);
            let t = (v * 256 / h) as u32;
            let tint = mix_pixels(0x201f1e, 0x090908, t);
            let smoke = mix_pixels(scene, tint, 227 + t/15);
            let gloss = mix_pixels(smoke, 0xeaf9ff, 6u32.saturating_sub(t/2));
            // One physical pixel on straight edges, softened around corners.
            let border = u.min(w-1-u).min(v.min(h-1-v));
            let strength = if border == 1 { 0 } else if border == 0 { 52 } else { 35 };
            let color = mix_pixels(gloss, 0xeaf9ff, edge * strength / 255);
            if inside==255{color}else{blend(self.get(x,y), color, inside)}
        });
    }

    fn shelf_icons(&self,page:Page,_en:bool,full:bool,motion:(Option<Page>,usize),
                   step:usize,mask:u8,(last,px):(Option<Page>,usize)){
        let r=dock_rect();
        let mid=super::ui_width()/2;
        let ease=[0,3,11,23,39,58,78,95,108,118,124,127,128][step];
        let spread=(ease*13+64)/128;
        self.shelf_glass(Rect::new(mid-190-spread,r.y,380+2*spread,56));
        for (i,(item,_)) in DOCK_ITEMS.into_iter().enumerate(){
            let anchor=dock_item(i).x+26;
            let distance=px as isize-anchor as isize;
            let active=motion.0==Some(item);
            let phase=if active{motion.1}else{0};
            let near=if motion.0.is_some(){62-distance.unsigned_abs().min(62)}
                else if last==Some(item){62}else{0};
            let gain=near*near*ease/(62*62);
            let shift=(i as isize-3)*spread as isize/3;
            let pull=if active{distance*ease as isize/640}else{0};
            let center=anchor.saturating_add_signed(shift+pull);
            let cy=r.y+28-(gain*3+64)/128;
            let highlight=if last==Some(item){ease}else{0};
            if highlight>0{
                let radius=15+highlight*6/128;
                let bg=mix_pixels(0x2a2826,0xffb638,(highlight*2) as u32);
                self.dock_shape(Rect::new(center-radius,cy-radius,2*radius,2*radius),radius,bg,bg);
            }
            let size=26+2*((gain+25)/50);
            let ink=mix_pixels(0xf7f6f2,0x221b11,(highlight*2) as u32);
            self.dock_sprite(item,center-size/2,cy-size/2,full,phase,size,ink);
            let current=item==page || (matches!(page,Page::Preview|Page::Rename)&&item==Page::Files);
            #[cfg(feature="desktop-session")]
            let open=item!=Page::Clipboard && super::windows::App::from_page(item).is_some_and(|a|mask&(1<<a as usize)!=0);
            #[cfg(not(feature="desktop-session"))]
            let open=mask!=0;
            if current||open{
                let dot=if current{0xffbc54}else{0xbdbab5};
                self.dock_shape(Rect::new(center-2,r.y+48,4,4),2,dot,dot);
            }
        }
    }

    // Sample the shape at the framebuffer density before compositing each pixel.
    fn glass(&self, rect: Rect, radius: usize, paint: impl Fn(usize, usize, u32, u32) -> u32) {
        let radius = radius * self.scale;
        let width = rect.w * self.scale;
        let height = rect.h * self.scale;
        // Linear coverage across the one-pixel band at each circle edge.
        let coverage=|r:usize,d:usize| {
            if r==0{return 0}
            (((2*r+1).pow(2).saturating_sub(d)*255)/(8*r)).min(255) as u32
        };
        for v in 0..height {
            for u in 0..width {
                let x = rect.x * self.scale + u;
                let y = rect.y * self.scale + v;
                let col = u.min(width - 1 - u);
                let row = v.min(height - 1 - v);
                let (inside, rim) = if col < radius && row < radius {
                    let d=(2*(radius-col)-1).pow(2)+(2*(radius-row)-1).pow(2);
                    let a=coverage(radius,d);
                    let b=coverage(radius-self.scale,d);
                    (a,if b==0{255}else{a.saturating_sub(b)})
                } else {
                    (255,255*u32::from(col<self.scale||row<self.scale))
                };
                if inside!=0 {
                    self.set(x, y, paint(x, y, inside, rim));
                }
            }
        }
    }

    pub(super) fn dock_shape(&self, rect: Rect, radius: usize, fill: u32, edge: u32) {
        self.glass(rect, radius, |x, y, alpha, rim| {
            let fg=if rim==0{fill}else{blend(fill,edge,rim)};
            if alpha==255{fg}else{blend(self.get(x,y),fg,alpha)}
        });
    }

    pub(super) fn dock_icon(&self, item: Page, x: usize, y: usize, full: bool) {
        self.dock_sprite(item,x,y,full,0,26,INK);
    }

    pub(super) fn dock_sprite(&self, item: Page, x: usize, y: usize, full: bool, phase: usize, size: usize, ink:u32) {
        let index = match item {
            Page::Files => phase, Page::Search => 4+phase, Page::Settings => 8+phase,
            Page::Bin => 12+phase, Page::Terminal => 16, Page::Tasks => 17,
            Page::Clipboard => 18, _ => return,
        };
        let bytes = include_bytes!("../../assets/dock/gallery.rle");
        let offset = |i: usize| 80 + u32::from_le_bytes(bytes[i*4..i*4+4].try_into().unwrap()) as usize;
        let data = &bytes[offset(index)..offset(index+1)];
        // Decode the palette indices into a compact scratch buffer, then
        // resample in premultiplied colour to preserve translucent outlines.
        let mut palette = [0u32;64];
        for (entry, rgba) in palette.iter_mut().zip(data[..256].chunks_exact(4)) {
            let alpha = u32::from(rgba[3]);
            let rgb=ink;
            *entry = (alpha << 24) | blend(0,rgb,alpha);
        }
        const SIDE: usize = 78; // tools/build_dock_icons.py, 26 pt at 3x
        let mut indices = alloc::vec![0u8; SIDE*SIDE];
        let mut pos = 0usize;
        for run in data[256..].chunks_exact(2) {
            let end = pos + run[0] as usize;
            indices[pos..end].fill(run[1]);
            pos = end;
        }
        let n = size*self.scale;
        // Reuse one horizontal map for every scanline. Magnified tiles are
        // filtered in premultiplied RGBA before the single background read.
        let mut columns = [0u16; 72*2];
        for (i, col) in columns.iter_mut().take(n).enumerate() {
            *col = sample_axis(i,SIDE,n) as u16;
        }
        let at = |k: usize| palette[indices[k] as usize];
        for j in 0..n {
            let sy = sample_axis(j,SIDE,n);
            let v = (sy>>8)*SIDE;
            let v2 = (v+SIDE).min((SIDE-1)*SIDE);
            for (i, &coord) in columns[..n].iter().enumerate() {
                let sx = coord as usize;
                let u = sx>>8;
                let u2 = (u+1).min(SIDE-1);
                let t = (sx%256) as u32;
                let top = mix_pixels(at(v+u),at(v+u2),t);
                let bottom = mix_pixels(at(v2+u),at(v2+u2),t);
                let rgba = mix_pixels(top,bottom,(sy%256) as u32);
                let alpha = rgba >> 24;
                if alpha == 0 { continue; }
                let (px,py) = (x*self.scale+i, y*self.scale+j);
                let rgb = rgba & 0xffffff;
                let color = if alpha == 255 { rgb } else { rgb + blend(self.get(px,py),0,alpha) };
                self.set(px,py,color);
            }
        }
        if full && item==Page::Bin {
            let badge = if size > 30 { 10 } else { 6 };
            self.dock_shape(Rect::new(x+size-badge,y+2,badge,badge),badge/2,0xef8137,WHITE);
        }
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
        // Desktop corners are clipped once at their real screen location.
        #[cfg(not(feature="desktop-session"))]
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
            self.file_browser(super::file_browser::COMPACT, english, rows, selected, query,false);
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
            } else { label(english, "Tasks and services", "Tâches et services") }, Font::Caption, MUTED);
            for (index, text) in rows.iter().enumerate() {
                self.text(142, 173 + 30 * index, text.chars(), Font::Body, 658, INK);
            }
            if terminal {
                self.rounded_control(Rect::new(134, 356, 532, 34), BUTTON_EDGE, WHITE);
                self.label(146, 379, "›", Font::Body, BLUE);
                self.terminal_line(167, 379, 649, query, selected, text_selected, INK, BLUE);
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
                #[cfg(feature="desktop-session")]
                if super::html::paint(self,index,text){continue;}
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
                Page::Bin => label(english, "Reprise is empty", "Reprise est vide"),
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
                    label(english, "Move to Reprise", "Vers Reprise"),
                    enabled,
                    true,
                );
            }
            Page::Bin => {
                self.fill(Rect::new(134, 355, 532, 1), DIVIDER);
                self.window_command(
                    PURGE,
                    label(english, "Delete permanently", "Effacer pour de bon"),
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
            (BUTTON_EDGE, 0xdceddf, BLUE)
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

    // Measure in physical glyph advances, including fractional logical pixels.
    // Keep context to the right when editing a long command in a narrow pane.
    pub(super) fn terminal_line(&self, x: usize, baseline: usize, right: usize,
        line: &str, caret: usize, selected: bool, ink: u32, accent: u32) {
        let caret = if line.is_char_boundary(caret) { caret } else { line.len() };
        let atlas = Font::Body.atlas(self.scale);
        let room = right.saturating_sub(x + 3) * self.scale;
        let suffix = line[caret..].chars().map(|c| atlas.glyph(c).advance).sum::<usize>();
        let mut width = 0;
        let mut start = caret;
        for (i, c) in line[..caret].char_indices().rev() {
            let advance = atlas.glyph(c).advance;
            if width + advance > room - suffix.min(room / 3) { break; }
            start = i;
            width += advance;
        }
        let mut used = width;
        let mut end = caret;
        for c in line[caret..].chars() {
            used += atlas.glyph(c).advance;
            if used > room { break; }
            end += c.len_utf8();
        }
        let visible = &line[start..end];
        if selected { self.selection(x, baseline, visible.chars()); }
        self.text(x, baseline, visible.chars(), Font::Body, right, if selected { WHITE } else { ink });
        if !selected {
            self.fill(Rect::new(x + width.div_ceil(self.scale), baseline - 15, 2, 18), accent);
        }
    }

    pub(super) fn selection(&self, x: usize, baseline: usize, chars: impl Iterator<Item = char>) {
        let atlas = Font::Body.atlas(self.scale);
        let width = chars.map(|ch| atlas.glyph(ch).advance).sum::<usize>().div_ceil(self.scale);
        self.fill(Rect::new(x, baseline - 17, width, 22), 0x5445a5);
    }

    /// Sample the underlying scene before painting the glass. A coarse grid
    /// suffices for the low-frequency backdrop and keeps glyphs above it sharp.
    #[cfg(feature = "desktop-session")]
    pub(super) fn frosted(&self, rect: Rect, radius: usize, tint: u32, opacity: u32) {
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
        let count = content.rows.len().min(SHELL_ROWS);
        let results = search_results(count);
        let bounds = Rect::new(results.x, SEARCH_FIELD.y - 4, results.w,
            results.y + results.h - SEARCH_FIELD.y + 4);
        self.frosted(bounds, 20, 0x161412, 244);
        self.search_text(en,content.query.as_str(),selected);
        self.fill(Rect::new(bounds.x+17,154,bounds.w-34,1),0x423d37);
        for (i,entry) in content.rows.iter().take(count).enumerate() {
            let r = row(i);
            let active = i == content.selected;
            if active { panel(r,12,0xffba42,44); }
            let text = entry.as_str();
            let ink = if active { 0xffba42 } else { 0xc2bbb0 };
            let icon = match text.split("  ·  ").next().unwrap_or(text) {
                "Navi" | "Files" | "Fichiers" => Page::Files,
                "Terminal" => Page::Terminal,
                "Reprise" | "Trash" => Page::Bin,
                "Clipboard" | "Presse-papiers" => Page::Clipboard,
                "Settings" | "Réglages" | "Actions" => Page::Settings,
                "Applications" | "Tâches" | "Task manager" => Page::Tasks,
                _ => Page::Search,
            };
            self.dock_sprite(icon,r.x+12,r.y+5,false,0,20,ink);
            self.text(r.x+42,r.y+21,text.chars(),Font::Body,r.x+r.w-65,0xfaf7ef);
            if active { self.label(r.x+r.w-56,r.y+20,label(en,"Enter","Entrée"),Font::Caption,ink); }
        }
        if count == 0 {self.label(148,184,label(en,"No results","Aucun résultat"),Font::Body,WHITE);}
    }

    fn search_field(&self, english: bool, query: &str, selected: bool) {
        self.rounded_control(SEARCH_FIELD, 0x777590, 0x28283c);
        self.search_text(english,query,selected);
    }

    fn search_text(&self, english: bool, query: &str, selected: bool) {
        self.dock_sprite(Page::Search, SEARCH_FIELD.x + 10, SEARCH_FIELD.y + 7, false, 0, 22, 0xffba42);
        let x = SEARCH_FIELD.x + 38;
        let baseline = SEARCH_FIELD.y + 24;
        let right = SEARCH_FIELD.x + SEARCH_FIELD.w - 12;
        if query.is_empty() {
            let placeholder = label(english, "Search ivOS…", "Rechercher dans ivOS…");
            self.fill(Rect::new(x, baseline - 14, 2, 18), 0xffba42);
            self.text(
                x + 7,
                baseline,
                placeholder.chars(),
                Font::Body,
                right,
                0xc2bbb0,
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
            if !selected { self.fill(Rect::new(caret + 1, baseline - 14, 2, 18), 0xffba42); }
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

#[cfg(feature="desktop-session")]
fn bar_layout(page:Page,en:bool,scale:usize)->[(&'static str,usize,usize);5] {
    let section=match page {
        Page::Files=>label(en,"View","Affichage"),
        Page::Terminal=>label(en,"Edit","Édition"),
        _=>label(en,"Go","Aller"),
    };
    let app=match page {Page::Terminal=>"Shell",Page::Tasks=>label(en,"Activity","Activité"),_=>app_name(page,en)};
    let mut x=6;
    ["ivOS",app,section,label(en,"Window","Fenêtre"),label(en,"Help","Aide")].map(|name|{
        let w=caption_width(name,scale)+22;
        let left=x;
        x+=w;
        (name,left,w)
    })
}

#[cfg(feature="desktop-session")]
fn caption_width(text:&str,scale:usize)->usize {
    let atlas=Font::Caption.atlas(scale);
    text.chars().map(|ch|atlas.glyph(ch).advance).sum::<usize>().div_ceil(scale)
}

#[cfg(feature="desktop-session")]
fn shortcut(action:Action,english:bool)->&'static str {
    match action {
        Action::ClearTerminal=>"Ctrl+L",Action::Complete=>"Tab",Action::Recall=>"Ctrl+R",
        Action::Zoom=>label(english,"Ctrl+Enter","Ctrl+Entrée"),Action::Search=>"F4",Action::Terminal=>"Ctrl+T",
        Action::Copy=>"Ctrl+C",Action::Cut=>"Ctrl+X",Action::Paste=>"Ctrl+V",_=>""
    }
}

#[cfg(feature="desktop-session")]
impl ContextMenu {
    pub(crate) fn is_global(self)->bool{self.bar}
    pub(crate) fn bar(page: Page, en:bool, x:i32, y:usize, file:bool, can_paste:bool)->Option<Self>{
        use Action::*;
        let scale=Canvas::current()?.scale;
        let layout=bar_layout(page,en,scale);
        let i=layout.iter().position(|&(_,left,w)|x>=left as i32 && x<(left+w) as i32)?;
        let items:&'static [(Action,&str,&str)]=match (i,page){
            (0,_)=>&[(Settings,"Settings","Réglages"),(Tasks,"Activity","Activité"),(Lock,"Lock","Verrouiller")],
            (1,Page::Terminal)=>&[(ClearTerminal,"Clear screen","Effacer l’écran"),(Help,"Commands","Commandes"),(DockPair,"With Navi","Avec Navi")],
            (1,Page::Files) if file=>FILE_MENU,
            (1,Page::Files)=>FOLDER_MENU,
            (1,Page::Tasks)=>&[(TaskProcesses,"Processes","Processus"),(TaskPerformance,"Performance","Performances")],
            (2,Page::Files)=>&[(FileList(false),"Grid","Grille"),(FileList(true),"List","Liste"),(DockPair,"With Terminal","Avec le Terminal")],
            (2,Page::Terminal)=>&[(Complete,"Complete","Compléter"),(Recall,"History","Historique"),(Clipboard,"Clipboard","Presse-papiers")],
            (1,Page::Desktop)=>&[(Settings,"Settings","Réglages"),(Tasks,"Activity","Activité")],
            (3,Page::Desktop|Page::Search)=>DESKTOP_MENU,
            (3,_)=>&[(Arrange,"Arrange","Organiser"),(Zoom,"Zoom / restore","Agrandir ou rétablir"),(DockPair,"Navi and Terminal","Navi et Terminal")],
            (4,_)=>&[(Help,"Terminal commands","Commandes du terminal"),(Search,"Search","Rechercher")],
            _=>DESKTOP_MENU,
        };
        let width=items.iter().map(|&(a,e,f)|{
            let key=shortcut(a,en);
            caption_width(label(en,e,f),scale)+32+if key.is_empty(){0}else{18+caption_width(key,scale)}
        }).max().unwrap_or(0).max(164);
        Some(Self{x:layout[i].1,y:y+34,items,can_paste,bar:true,width})
    }
}

#[cfg(feature="desktop-session")]
impl Canvas {
    pub(super) fn global_bar(&self,page:Page,en:bool,y:usize,menu:Option<ContextMenu>){
        self.fill(Rect::new(0,y,super::ui_width(),32),0x211f1e);
        self.fill(Rect::new(0,y+31,super::ui_width(),1),0x393533);
        for (i,(name,x,w)) in bar_layout(page,en,self.scale).into_iter().enumerate(){
            let active=menu.is_some_and(|m|m.bar && m.x==x && m.y==y+34);
            if active { self.dock_shape(Rect::new(x,y+3,w,26),13,0x464442,0x464442); }
            let ink=if i==0 {0xffba42}else{WHITE};
            self.text(x+11,y+21,name.chars(),Font::Caption,x+w,ink);
            if i==1 {self.text(x+12,y+21,name.chars(),Font::Caption,x+w,ink);}
        }
    }
}
