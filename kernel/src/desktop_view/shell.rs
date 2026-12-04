//! The launcher and its application windows share hit targets with the renderer.
use super::{
    Action, BLUE, BUTTON_EDGE, Canvas, DIVIDER, Font, INK, MUTED, PAPER, Placement, Rect, Shape,
    WHITE, blend, wallpaper_color,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Desktop,
    Files,
    Bin,
    Search,
    Settings,
    Preview,
}

pub const SHELL_ROWS: usize = 6;
pub(super) const DOCK: Rect = Rect::new(184, 420, 432, 56);
pub(super) const SETTINGS_CLOSE: Rect = Rect::new(684, 71, 32, 24);
const APP_WINDOW: Rect = Rect::new(112, 66, 576, 342);
const BACK: Rect = Rect::new(128, 76, 32, 24);
const CLOSE: Rect = Rect::new(642, 76, 32, 24);
const SEARCH_FIELD: Rect = Rect::new(134, 115, 532, 36);
const ROW_TOP: usize = 162;
const ROW_STEP: usize = 32;
const COMMAND: Rect = Rect::new(490, 364, 176, 32);
const PURGE: Rect = Rect::new(304, 364, 176, 32);
const DOCK_ITEMS: [(Page, Action); 4] = [
    (Page::Files, Action::Files),
    (Page::Search, Action::Search),
    (Page::Settings, Action::Settings),
    (Page::Bin, Action::Bin),
];
const GLASS: u32 = 0xeaf6ff;
const GLASS_EDGE: u32 = 0xe6f6ff;
const AMBER_INK: u32 = 0x854210;

const fn row(index: usize) -> Rect {
    Rect::new(134, ROW_TOP + ROW_STEP * index, 532, 30)
}

const fn dock_item(index: usize) -> Rect {
    Rect::new(192 + 104 * index, 430, 104, 36)
}

pub fn shell_click(page: Page, x: u16, y: u16) -> Action {
    let hit = |rect: Rect| rect.contains(i32::from(x), i32::from(y));
    for (index, (_, action)) in DOCK_ITEMS.into_iter().enumerate() {
        if hit(dock_item(index)) {
            return action;
        }
    }
    match page {
        Page::Desktop => return Action::None,
        Page::Settings => {
            return if hit(SETTINGS_CLOSE) {
                Action::Desktop
            } else {
                Action::None
            };
        }
        _ => {}
    }
    if hit(CLOSE) {
        return Action::Desktop;
    }
    if hit(BACK) {
        return Action::Back;
    }
    if page == Page::Bin && hit(PURGE) {
        return Action::Purge;
    }
    if hit(COMMAND) {
        match page {
            Page::Files => return Action::Trash,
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
    rows: [CachedText; SHELL_ROWS],
    query: CachedText,
    len: usize,
    selected: usize,
}

impl Content {
    pub(super) const EMPTY: Self = Self {
        title: CachedText::EMPTY,
        rows: [const { CachedText::EMPTY }; SHELL_ROWS],
        query: CachedText::EMPTY,
        len: 0,
        selected: usize::MAX,
    };

    fn matches(&self, title: &str, rows: &[&str], selected: usize, query: &str) -> bool {
        self.selected == selected
            && self.len == rows.len()
            && self.title.matches(title)
            && self.query.matches(query)
            && self
                .rows
                .iter()
                .zip(rows)
                .all(|(cached, text)| cached.matches(CachedText::visible_prefix(text)))
    }

    fn set(&mut self, title: &str, rows: &[&str], selected: usize, query: &str) {
        self.selected = selected;
        self.len = rows.len();
        self.title.set(title);
        self.query.set(query);
        for (cached, text) in self.rows.iter_mut().zip(rows) {
            cached.set(CachedText::visible_prefix(text));
        }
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
            || self.page != Some(page);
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
        let draw_window = page != Page::Desktop
            && (new_scene || new_language || !self.shell.matches(title, rows, selected, query));
        let draw_dock = new_scene || new_language || self.full_bin != full_bin;
        let shape = match self.busy {
            Some(phase) => Shape::Busy(phase),
            None if page == Page::Search && SEARCH_FIELD.contains(pointer.0, pointer.1) => {
                Shape::Text
            }
            None => Shape::Arrow,
        };
        let placement = Placement::at(pointer, shape);

        if !draw_window
            && !draw_dock
            && let Some(old) = self.pointer
        {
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
        }
        if draw_window {
            canvas.shell_window(page, english, title, rows, selected, query);
            self.shell.set(title, rows, selected, query);
        }
        if draw_dock {
            canvas.dock(page, english, full_bin);
        }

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

fn app_name(page: Page, english: bool) -> &'static str {
    match page {
        Page::Desktop => label(english, "Desktop", "Bureau"),
        Page::Files => label(english, "Files", "Classeur"),
        Page::Bin => label(english, "Bin", "Bac"),
        Page::Search => label(english, "Search", "Recherche"),
        Page::Settings => label(english, "Settings", "Réglages"),
        Page::Preview => label(english, "Preview", "Aperçu"),
    }
}

impl Canvas {
    pub(super) fn dock(&self, page: Page, english: bool, full_bin: bool) {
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
            self.dock_icon(item, center - 13, DOCK.y + 6, full_bin);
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

    fn dock_shape(&self, rect: Rect, radius: usize, fill: u32, edge: u32) {
        self.glass(rect, radius, |x, y, alpha, rim| {
            blend(self.get(x, y), blend(fill, edge, rim), alpha)
        });
    }

    fn dock_icon(&self, item: Page, x: usize, y: usize, full: bool) {
        let shape = |dx, dy, w, h, radius, fill, edge| {
            self.dock_shape(Rect::new(x + dx, y + dy, w, h), radius, fill, edge)
        };
        let mark = |dx, dy, w, h, ink| self.fill(Rect::new(x + dx, y + dy, w, h), ink);
        match item {
            Page::Files => {
                shape(0, 3, 14, 12, 3, 0xe89c4b, 0xb9742f);
                shape(0, 7, 26, 16, 4, 0xffbc69, 0xc28245);
                mark(3, 9, 20, 1, 0xffd59f);
            }
            Page::Search => {
                shape(0, 0, 26, 26, 7, 0xebf7ff, 0x88aaca);
                self.search_icon(x + 3, y + 3, BLUE);
            }
            Page::Settings => {
                shape(0, 0, 26, 26, 7, 0x167863, 0x146651);
                for (row, knob) in [(6, 8), (12, 16), (18, 11)] {
                    mark(5, row + 1, 16, 1, 0xc0ecdf);
                    shape(knob, row - 1, 4, 5, 2, WHITE, WHITE);
                }
            }
            Page::Bin => {
                shape(4, 7, 18, 17, 4, 0xf1f9ff, 0x6687a9);
                mark(10, 2, 6, 2, 0x52779b);
                shape(2, 5, 22, 3, 1, 0x52779b, 0x52779b);
                if full {
                    shape(8, 10, 10, 11, 2, 0xffbf73, 0xd08a43);
                    mark(10, 13, 6, 1, 0xb87939);
                    mark(10, 16, 6, 1, 0xb87939);
                } else {
                    for column in [10, 15] {
                        mark(column, 11, 1, 9, 0x799ab7);
                    }
                }
            }
            _ => {}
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

    fn shell_window(
        &self,
        page: Page,
        english: bool,
        title: &str,
        rows: &[&str],
        selected: usize,
        query: &str,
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
        self.shell_close(CLOSE);

        for i in 0..6 {
            self.fill(Rect::new(BACK.x + 10 + i, BACK.y + 11 - i, 2, 2), BLUE);
            self.fill(Rect::new(BACK.x + 10 + i, BACK.y + 11 + i, 2, 2), BLUE);
        }
        self.fill(Rect::new(BACK.x + 11, BACK.y + 11, 12, 2), BLUE);
        let title = if title.is_empty() {
            app_name(page, english)
        } else {
            title
        };
        let face = self.font_for(title, Font::Heading);
        self.text(170, 94, title.chars(), face, CLOSE.x - 10, INK);

        if page == Page::Search {
            self.search_field(english, query);
        } else if page == Page::Preview {
            for (index, text) in rows.iter().enumerate() {
                let text = CachedText::visible_prefix(text);
                self.text(145, 137 + index * 30, text.chars(), Font::Body, 655, INK);
            }
            return;
        } else {
            let subtitle = if page == Page::Bin && !query.is_empty() {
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
            Page::Files => {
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

    fn font_for(&self, text: &str, preferred: Font) -> Font {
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

    fn search_field(&self, english: bool, query: &str) {
        self.rounded_control(SEARCH_FIELD, BLUE, WHITE);
        self.search_icon(SEARCH_FIELD.x + 11, SEARCH_FIELD.y + 8, BLUE);
        let x = SEARCH_FIELD.x + 38;
        let baseline = SEARCH_FIELD.y + 24;
        let right = SEARCH_FIELD.x + SEARCH_FIELD.w - 12;
        if query.is_empty() {
            let placeholder = label(english, "Search files…", "Rechercher des fichiers…");
            self.fill(Rect::new(x, baseline - 14, 2, 18), BLUE);
            self.text(
                x + 7,
                baseline,
                placeholder.chars(),
                Font::Body,
                right,
                MUTED,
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
            let caret = self.text(x, baseline, query[start..].chars(), Font::Body, right, INK);
            self.fill(Rect::new(caret + 1, baseline - 14, 2, 18), BLUE);
        }
    }

    fn document_icon(&self, x: usize, y: usize, ink: u32) {
        self.border(Rect::new(x, y, 14, 18), ink, WHITE);
        for iy in [5, 8, 11] {
            self.fill(Rect::new(x + 3, y + iy, 8, 1), ink);
        }
    }

    fn search_icon(&self, x: usize, y: usize, ink: u32) {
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
