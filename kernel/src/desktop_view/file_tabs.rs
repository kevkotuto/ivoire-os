//! File window tab strip. Hit testing uses the same native rectangles as painting.
use super::{Canvas, Font, Rect};
use super::file_browser::{APRICOT, BASE, BAR, EDGE, INK, MUTED, SURFACE};
use alloc::{string::String, vec::Vec};

#[derive(Default)]
pub(crate) struct Tab {
    pub path: Vec<u8>,
    pub selected: usize,
    pub offset: usize,
}

pub(crate) struct FileTabs {
    tabs: Vec<Tab>,
    active: usize,
    pub destinations: Vec<Vec<u8>>,
    pub revision: u64,
}

pub(crate) enum TabHit {
    Switch(usize),
    Close,
    Add,
    Destination(usize),
    Dismiss,
}

const PREV: Rect = Rect::new(134, 115, 22, 29);
const NEXT: Rect = Rect::new(416, 115, 22, 29);
const VISIBLE: usize = 3;

impl FileTabs {
    pub fn new() -> Self {
        Self {
            tabs: alloc::vec![Tab::default()],
            active: 0,
            destinations: Vec::new(),
            revision: 0,
        }
    }

    pub fn save(&mut self, path: &[u8], selected: usize, offset: usize) {
        let tab = &mut self.tabs[self.active];
        if tab.path != path {
            tab.path.clear();
            tab.path.extend_from_slice(path);
            self.revision = self.revision.wrapping_add(1);
        }
        tab.selected = selected;
        tab.offset = offset;
    }

    pub fn current(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn switch(&mut self, index: usize) {
        self.active = index;
        self.dismiss();
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn add(&mut self, path: Vec<u8>) {
        self.tabs.push(Tab {
            path,
            ..Tab::default()
        });
        self.switch(self.tabs.len() - 1);
    }

    pub fn close(&mut self) -> bool {
        if self.tabs.len() == 1 {
            return false;
        }
        self.tabs.remove(self.active);
        self.switch(self.active.min(self.tabs.len() - 1));
        true
    }

    pub fn dismiss(&mut self) {
        if !self.destinations.is_empty() {
            self.destinations.clear();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn menu(&mut self, destinations: Vec<Vec<u8>>) {
        self.destinations = destinations;
        self.revision = self.revision.wrapping_add(1);
    }

    fn visible(&self) -> core::ops::Range<usize> {
        let start = self
            .active
            .saturating_sub(1)
            .min(self.tabs.len().saturating_sub(VISIBLE));
        start..(start + VISIBLE).min(self.tabs.len())
    }

    fn rect(&self, index: usize) -> Rect {
        let pager = self.tabs.len() > VISIBLE;
        let width = if pager {
            86
        } else {
            (304 / self.tabs.len()).min(150)
        };
        let x = if pager { 157 } else { 134 };
        Rect::new(
            x + (index - self.visible().start) * width,
            115,
            width - 2,
            29,
        )
    }

    fn close_rect(rect: Rect) -> Rect {
        Rect::new(rect.x + rect.w - 21, rect.y, 21, rect.h)
    }
    fn option(i: usize) -> Rect {
        Rect::new(303, 150 + 28 * i, 168, 28)
    }

    fn plus(&self) -> Rect {
        Rect::new(if self.tabs.len() == 1 { 288 } else { 441 }, 115, 34, 29)
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<TabHit> {
        if !self.destinations.is_empty() {
            return Some(
                (0..self.destinations.len())
                    .find(|&i| Self::option(i).contains(x, y))
                    .map(TabHit::Destination)
                    .unwrap_or(TabHit::Dismiss),
            );
        }
        if self.plus().contains(x, y) {
            return Some(TabHit::Add);
        }
        if self.tabs.len() > VISIBLE {
            if PREV.contains(x, y) {
                return Some(TabHit::Switch(self.active.saturating_sub(1)));
            }
            if NEXT.contains(x, y) {
                return Some(TabHit::Switch((self.active + 1).min(self.tabs.len() - 1)));
            }
        }
        for index in self.visible() {
            let rect = self.rect(index);
            if rect.contains(x, y) {
                return Some(
                    if index == self.active && Self::close_rect(rect).contains(x, y) {
                        TabHit::Close
                    } else {
                        TabHit::Switch(index)
                    },
                );
            }
        }
        None
    }

    pub(super) fn draw(&self, c: &Canvas, english: bool, origin: (usize, usize)) {
        let shift = |r: Rect| Rect::new(origin.0 + (r.x - 129), origin.1 + (r.y - 110), r.w, r.h);
        if origin == (129, 110) {
            c.fill(Rect::new(129, 110, 352, 40), BAR);
        }
        for i in self.visible() {
            let rect = shift(self.rect(i));
            let active = i == self.active;
            let ink = if active { INK } else { MUTED };
            if active {
                c.dock_shape(rect, 7, SURFACE, SURFACE);
                c.fill(Rect::new(rect.x + 9, rect.y + 27, rect.w - 18, 2), APRICOT);
            }
            let name = self.tabs[i]
                .path
                .rsplit(|&b| b == b'/')
                .next()
                .unwrap_or_default();
            let text = String::from_utf8_lossy(name);
            let text = if text.is_empty() {
                if english { "Home" } else { "Accueil" }
            } else {
                &text
            };
            let limit = rect.x + rect.w - if active { 21 } else { 5 };
            let x = rect.x + 7;
            let font = c.font_for(text, Font::Caption);
            let atlas = font.atlas(c.scale);
            let width: usize = text.chars().map(|ch| atlas.glyph(ch).advance).sum();
            if width > (limit - x) * c.scale {
                let dots = (3 * atlas.glyph('.').advance).div_ceil(c.scale);
                let end = c.text(
                    x,
                    rect.y + 19,
                    text.chars(),
                    font,
                    limit.saturating_sub(dots),
                    ink,
                );
                c.text(end, rect.y + 19, "...".chars(), font, limit, ink);
            } else {
                c.text(x, rect.y + 19, text.chars(), font, limit, ink);
            }
            if active {
                let close = Self::close_rect(rect);
                let x = close.x + 7;
                for d in [-3, 3] {
                    c.tinted_stroke((x+3) as i32,(rect.y+14) as i32,(-3,d),(3,-d),(0,0),MUTED);
                }
            }
        }
        if self.tabs.len() > VISIBLE {
            for (rect, right) in [(PREV, false), (NEXT, true)] {
                let rect = shift(rect);
                for i in 0..5 {
                    let x = rect.x + 7 + if right { i } else { 4 - i };
                    c.fill(Rect::new(x, rect.y + 9 + i, 2, 2), MUTED);
                    c.fill(Rect::new(x, rect.y + 17 - i, 2, 2), MUTED);
                }
            }
        }
        let plus = shift(self.plus());
        c.dock_shape(plus, 9, BASE, BASE);
        c.fill(Rect::new(plus.x + 11, plus.y + 14, 12, 2), APRICOT);
        c.fill(Rect::new(plus.x + 16, plus.y + 9, 2, 12), APRICOT);
        if !self.destinations.is_empty() {
            c.dock_shape(
                shift(Rect::new(299, 146, 176, 8 + 28 * self.destinations.len())),
                9,
                SURFACE,
                EDGE,
            );
            for (i, path) in self.destinations.iter().enumerate() {
                let rect = shift(Self::option(i));
                let name = String::from_utf8_lossy(path);
                let name = if name.is_empty() {
                    if english { "Home" } else { "Accueil" }
                } else {
                    &name
                };
                c.text(
                    rect.x + 10,
                    rect.y + 19,
                    name.chars(),
                    c.font_for(name, Font::Caption),
                    rect.x + rect.w - 4,
                    INK,
                );
            }
        }
    }
}
