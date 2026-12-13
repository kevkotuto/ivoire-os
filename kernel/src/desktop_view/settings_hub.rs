//! Desktop-session settings navigation. The diagnostic input screen remains independently usable.
use super::{
    Action, Canvas, Font, INK, MUTED, PAPER, Rect, VisibleText, WHITE, WINDOW, WINDOW_EDGE,
    wallpaper_color,
};
use alloc::string::String;
#[path = "settings_network.rs"]
mod network;

const SEARCH: Rect = Rect::new(86, 118, 182, 34);
const SIDE: Rect = Rect::new(82, 166, 191, 212);
const CONTENT: Rect = Rect::new(298, 183, 402, 186);
const DETAIL: Rect = Rect::new(298, 116, 402, 58);
#[derive(Clone, Copy)]
struct Geometry {
    side: Rect,
    search: Rect,
    nav: Rect,
    detail: Rect,
    rows: Rect,
}
impl Geometry {
    fn new(frame: Option<Rect>) -> Self {
        let Some(area) = frame else {
            return Self {
                side: Rect::new(71, 63, 210, 354),
                search: SEARCH,
                nav: SIDE,
                detail: DETAIL,
                rows: CONTENT,
            };
        };
        let rail = (area.w / 4).clamp(202, 260);
        let margin = (area.w / 32).clamp(22, 38);
        let x = area.x + rail + margin;
        let y = area.y + 24;
        let w = area.w - rail - 2 * margin;
        Self {
            side: Rect::new(area.x, area.y, rail, area.h),
            search: Rect::new(area.x + 14, y, rail - 28, 34),
            nav: Rect::new(area.x + 10, y + 48, rail - 20, 212),
            detail: Rect::new(x, y, w, 58),
            rows: Rect::new(x, y + 67, w, 208),
        }
    }
    fn network_width(self) -> usize {
        self.detail.w.min(super::ui_width() - 298)
    }
    fn sample(self) -> Rect {
        Rect::new(self.rows.x + 1, self.rows.y + 141, self.rows.w - 2, 38)
    }
    fn canonical(self, state: &Settings, x: i32, y: i32) -> (i32, i32) {
        if self.search.contains(x, y) {
            return (SEARCH.x as i32 + 1, SEARCH.y as i32 + 1);
        }
        if self.nav.contains(x, y) {
            return (SIDE.x as i32 + 1, SIDE.y as i32 + y - self.nav.y as i32);
        }
        if state.network_visible() {
            return (
                298 + (x - self.detail.x as i32) * 402 / self.network_width() as i32,
                116 + y - self.detail.y as i32,
            );
        }
        if state.section == Section::Input && self.sample().contains(x, y) {
            return (301, 327);
        }
        if self.rows.contains(x, y) {
            return (
                CONTENT.x as i32 + (x-self.rows.x as i32)*402/self.rows.w as i32,
                CONTENT.y as i32 + y - self.rows.y as i32,
            );
        }
        (-1, -1)
    }
}
impl super::windows::Windows {
    pub(super) fn settings_area(&self) -> Option<Rect> {
        let app = super::windows::App::Settings;
        if !self.maximized(app) {
            return None;
        }
        let f = self.frame(app);
        let head = if self.fullscreen(app) { 0 } else { 38 };
        Some(Rect::new(0, head, f.w, f.h - head))
    }
    /// Return the actual painted bounds, including any fit applied to a tiled pane.
    pub(super) fn settings_hover(&self, state: &Settings, en: bool, (x, y): (i32, i32)) -> Option<Rect> {
        let app = super::windows::App::Settings;
        let frame = self.frame(app);
        if !frame.contains(x, y) || self.fullscreen(app) && self.top_revealed && y < 70 {
            return None;
        }
        let area = self.settings_area();
        let geo = Geometry::new(area);
        let (px, py) = self.settings_point(state, x, y);
        let r = if SIDE.contains(px, py) {
            let i = (py as usize - SIDE.y) / 42;
            // Match the filtered list. Keep the active section's highlight unchanged.
            if state.sections(en).nth(i)? == state.section {
                return None;
            }
            Rect::new(geo.nav.x, geo.nav.y + i * 42, geo.nav.w, 38)
        } else if CONTENT.contains(px, py) {
            let offset = py as usize - CONTENT.y;
            let rows = geo.rows;
            match state.section {
                Section::General if offset < 156 => Rect::new(rows.x, rows.y + offset / 52 * 52, rows.w, 47),
                Section::Input if offset < 104 => Rect::new(rows.x, rows.y + offset / 52 * 52, rows.w, 47),
                Section::Display if offset < 52 => {
                    let tile = (px as usize - CONTENT.x) * 4 / CONTENT.w;
                    Rect::new(rows.x + tile * rows.w / 4, rows.y, rows.w / 4 - 5, 48)
                }
                Section::Display if (54..=84).contains(&offset) => Rect::new(rows.x, rows.y + 54, rows.w, 31),
                _ => return None,
            }
        } else {
            return None;
        };
        let bounds = if area.is_some() {
            Rect::new(frame.x + r.x, frame.y + r.y, r.w, r.h)
        } else {
            let dst = app.fitted(frame);
            Rect::new(
                dst.x + (r.x - WINDOW.x) * dst.w / WINDOW.w,
                dst.y + (r.y - WINDOW.y) * dst.h / WINDOW.h,
                r.w * dst.w / WINDOW.w,
                r.h * dst.h / WINDOW.h,
            )
        };
        bounds.contains(x, y).then_some(bounds)
    }

    pub(crate) fn settings_point(&self, state: &Settings, x: i32, y: i32) -> (i32, i32) {
        let app = super::windows::App::Settings;
        let Some(area) = self.settings_area() else {
            return self.native(app, x, y);
        };
        let frame = self.frame(app);
        Geometry::new(Some(area)).canonical(state, x - frame.x as i32, y - frame.y as i32)
    }
}
const SECTIONS: [Section; 5] = [
    Section::General,
    Section::Input,
    Section::Display,
    Section::Clock,
    Section::Network,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Input,
    Display,
    Clock,
    Network,
}

impl Section {
    fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Network, true) => "Network",
            (Self::Network, false) => "Réseau",
            (Self::General, true) => "General",
            (Self::General, false) => "Général",
            (Self::Input, true) => "Language & input",
            (Self::Input, false) => "Langue et saisie",
            (Self::Display, true) => "Display",
            (Self::Display, false) => "Affichage",
            (Self::Clock, true) => "Date and time",
            (Self::Clock, false) => "Date et heure",
        }
    }
}

pub struct Settings {
    display: super::display::Preferences,
    section: Section,
    network: network::Network,
    query: String,
    sample: String,
    typing: bool,
    searching: bool,
    pub(super) revision: u64,
}

impl Settings {
    pub(crate) fn panel_id(&self)->usize { self.section as usize }
    pub fn new() -> Self {
        Self {
            display: super::display::Preferences::current(),
            section: Section::General,
            network: network::Network::new(),
            query: String::new(),
            sample: String::new(),
            typing: false,
            searching: false,
            revision: 0,
        }
    }

    fn sections(&self, en: bool) -> impl Iterator<Item = Section> {
        let query = self.query.to_lowercase();
        SECTIONS.into_iter().filter(move |section| {
            let terms = match (section, en) {
                (Section::Network, _) => "réseau reseau network wan ethernet wlan wifi wi-fi ip ipv4 ipv6 slaac dhcp dns proxy vpn priorité priority multiplexage agrégation bonding pont bridge partage sharing",
                (Section::General, _) => "",
                (Section::Input, true) => "keyboard typing language input",
                (Section::Input, false) => "clavier disposition langue saisie",
                (Section::Display, true) => "resolution scale screen gpu wallpaper background animated motion",
                (Section::Display, false) => {
                    "résolution resolution échelle ecran écran moniteur gpu fond animé anime personnalisation"
                }
                (Section::Clock, true) => "clock utc date time",
                (Section::Clock, false) => "horloge utc date heure",
            };
            query.is_empty()
                || section.label(en).to_lowercase().contains(&query)
                || terms.contains(&query)
        })
    }

    pub fn text_target(&self, x: i32, y: i32) -> bool {
        SEARCH.contains(x, y)
            || (self.section == Section::Input && Rect::new(299, 324, 400, 38).contains(x, y))
            || (self.network_visible() && self.network.text_target(x, y))
    }
    pub fn network_visible(&self) -> bool {
        self.section == Section::Network
    }
    pub fn refresh_network(&mut self) -> bool {
        let changed = self.network_visible() && self.network.sample();
        if changed {
            self.revision += 1;
        }
        changed
    }
    pub fn network_key(&mut self, key: u8, reverse: bool) -> bool {
        let handled =
            self.network_visible() && !self.searching && self.network.navigate(key, reverse);
        if handled {
            self.revision += 1;
        }
        handled
    }
    pub fn focus_search(&mut self) {
        self.typing = false;
        self.searching = true;
        self.revision += 1;
    }

    pub fn type_char(&mut self, ch: char) -> bool {
        if self.network_visible() && !self.searching && self.network.type_char(ch) {
            self.revision += 1;
            return true;
        }
        if self.typing {
            if self.sample.len() + ch.len_utf8() <= 128 {
                self.sample.push(ch);
                self.revision += 1;
            }
            return true;
        }
        if !self.searching {
            return false;
        }
        if self.query.chars().count() < 18 {
            self.query.push(ch);
            self.revision += 1;
        }
        true
    }

    pub fn erase(&mut self) -> bool {
        if self.network_visible() && !self.searching && self.network.erase() {
            self.revision += 1;
            return true;
        }
        if self.typing {
            self.sample.pop();
            self.revision += 1;
            return true;
        }
        if !self.searching {
            return false;
        }
        if self.query.pop().is_some() {
            self.revision += 1;
        }
        true
    }

    pub fn enter(&mut self, en: bool) -> bool {
        if self.network_visible() && !self.searching && self.network.enter() {
            self.revision += 1;
            return true;
        }
        if self.typing {
            self.sample.clear();
            self.revision += 1;
            return true;
        }
        if !self.searching {
            return false;
        }
        let selected = self.sections(en).next();
        if let Some(section) = selected {
            self.select(section);
        }
        true
    }

    pub fn escape(&mut self) -> bool {
        if self.network_visible() && !self.searching && self.network.back() {
            self.revision += 1;
            return true;
        }
        if !self.searching && self.query.is_empty() {
            return false;
        }
        self.query.clear();
        self.searching = false;
        self.revision += 1;
        true
    }

    fn select(&mut self, section: Section) {
        self.section = section;
        if section == Section::Network {
            self.network.enter_section();
        }
        self.typing = section == Section::Input;
        self.query.clear();
        self.searching = false;
        self.revision += 1;
    }

    pub fn click(&mut self, en: bool, x: i32, y: i32) -> Action {
        if SEARCH.contains(x, y) {
            self.focus_search();
            return Action::None;
        }
        if SIDE.contains(x, y) {
            let selected = self.sections(en).nth((y as usize - SIDE.y) / 42);
            if let Some(section) = selected {
                self.select(section);
            }
            return Action::None;
        }
        self.searching = false;
        self.typing = self.section == Section::Input;
        self.revision += 1;
        if self.network_visible() {
            self.network.click(x, y);
            return Action::None;
        }
        if CONTENT.contains(x, y) {
            let index = (y as usize - CONTENT.y) / 52;
            match self.section {
                Section::Display => self.display.click(x as usize-CONTENT.x,y as usize-CONTENT.y),
                Section::General if index < 3 => self.select(SECTIONS[1 + index]),
                Section::Input if index == 0 => return Action::Language,
                Section::Input if index == 1 => return Action::Layout,
                _ => {}
            }
        }
        Action::None
    }
}

impl Canvas {
    fn section_icon(&self, section: Section, x: usize, y: usize) {
        let art = match section {
            Section::General => 13,
            Section::Input => 14,
            Section::Display => 15,
            Section::Network => 16,
            Section::Clock => {
                self.dock_shape(Rect::new(x,y,24,24),12,WHITE,0x5398ad);
                self.fill(Rect::new(x+11,y+5,2,8),INK);
                self.fill(Rect::new(x+12,y+12,6,2),INK);
                return;
            }
        };
        self.file_art(art,x+1,y+1,22);
    }

    pub(super) fn hub(
        &self,
        state: &Settings,
        en: bool,
        layout: &str,
        minute: Option<u64>,
        area: Option<Rect>,
    ) {
        let l = |en_text, fr_text| if en { en_text } else { fr_text };
        let sidebar = 0xdedfd9;
        let geo = Geometry::new(area);
        if let Some(frame) = area {
            self.fill(frame, PAPER);
            self.fill(geo.side, sidebar);
            self.fill(
                Rect::new(geo.side.x + geo.side.w - 1, geo.side.y, 1, geo.side.h),
                0xbed8e8,
            );
        } else {
            self.border(WINDOW, WINDOW_EDGE, PAPER);
            self.fill(Rect::new(71, 63, 210, 354), sidebar);
            self.rounded_corners(
                WINDOW,
                22,
                WINDOW_EDGE,
                [sidebar, PAPER, sidebar, PAPER],
                wallpaper_color,
            );
        }
        self.dock_shape(
            geo.search,
            13,
            WHITE,
            if state.searching { 0x217bb4 } else { 0xb9d6e8 },
        );
        let search_text = if state.query.is_empty() {
            l("Search", "Rechercher")
        } else {
            &state.query
        };
        self.text(
            geo.search.x + 12,
            geo.search.y + 22,
            search_text.chars(),
            Font::Caption,
            geo.search.x + geo.search.w - 7,
            MUTED,
        );
        for (i, section) in state.sections(en).enumerate() {
            let y = geo.nav.y + i * 42;
            if section == state.section {
                self.dock_shape(
                    Rect::new(geo.nav.x, y, geo.nav.w, 38),
                    9,
                    0xfbfaf7,
                    0xfbfaf7,
                );
            }
            self.section_icon(section, geo.nav.x + 8, y + 7);
            self.label(
                geo.nav.x + 40,
                y + 25,
                section.label(en),
                Font::Caption,
                INK,
            );
        }
        if state.sections(en).next().is_none() {
            self.label(
                geo.nav.x + 10,
                geo.nav.y + 27,
                l("No results", "Aucun résultat"),
                Font::Caption,
                MUTED,
            );
        }
        self.dock_shape(geo.detail, 13, 0xf4f4f1, 0xf4f4f1);
        self.section_icon(state.section, geo.detail.x + 16, geo.detail.y + 17);
        if state.network_visible() {
            self.label(
                geo.detail.x + 52,
                geo.detail.y + 38,
                state.network.title(en),
                Font::Body,
                INK,
            );
            if area.is_some() {
                // Paint the network editor in its own logical space. The picker and field
                // hit tests project through the same origin in Geometry::canonical.
                let x = geo.detail.x * self.scale;
                let y = geo.detail.y * self.scale;
                let offset = y * self.stride + x;
                let panel = Canvas {
                    pixels: unsafe { self.pixels.add(offset) },
                    stride: self.stride,
                    scale: self.scale,
                    clip: Rect::new(
                        298 * self.scale,
                        116 * self.scale,
                        geo.network_width() * self.scale,
                        299 * self.scale,
                    ),
                };
                panel.network(&state.network, en);
            } else {
                self.network(&state.network, en);
            }
            return;
        }
        self.label(
            geo.detail.x + 52,
            geo.detail.y + 38,
            state.section.label(en),
            Font::Body,
            INK,
        );
        let date = minute.map(|m| crate::desktop_clock::labels(m, en));
        let rows: &[(&str, &str)] = match state.section {
            Section::Network => &[],
            Section::General => &[
                (Section::Input.label(en), ""),
                (Section::Display.label(en), ""),
                (Section::Clock.label(en), ""),
            ],
            Section::Input => &[
                (l("Language", "Langue"), l("English", "Français")),
                (l("Keyboard", "Clavier"), layout),
            ],
            Section::Display => return self.display_panel(geo.rows,state.display,en),
            Section::Clock => &[
                (
                    l("Time (UTC)", "Heure (UTC)"),
                    date.as_ref().map_or("—", |v| v.0.as_str()),
                ),
                (
                    l("Date", "Date"),
                    date.as_ref().map_or("—", |v| v.1.as_str()),
                ),
            ],
        };
        for (i, (title, value)) in rows.iter().enumerate() {
            let y = geo.rows.y + i * 52;
            self.dock_shape(
                Rect::new(geo.rows.x, y, geo.rows.w, 47),
                10,
                0xf0f8fc,
                0xcfe4ef,
            );
            self.label(geo.rows.x + 16, y + 29, title, Font::Body, INK);
            let width = value
                .chars()
                .map(|c| Font::Caption.atlas(self.scale).glyph(c).advance)
                .sum::<usize>()
                .div_ceil(self.scale);
            self.label(
                (geo.rows.x + geo.rows.w - 32).saturating_sub(width),
                y + 28,
                value,
                Font::Caption,
                MUTED,
            );
            if matches!(state.section, Section::General | Section::Input) {
                for j in 0..5 {
                    self.fill(
                        Rect::new(geo.rows.x + geo.rows.w - 19 + j, y + 19 + j, 2, 2),
                        MUTED,
                    );
                    self.fill(
                        Rect::new(geo.rows.x + geo.rows.w - 19 + j, y + 27 - j, 2, 2),
                        MUTED,
                    );
                }
            }
        }
        if state.section == Section::Input {
            self.label(
                geo.rows.x + 7,
                geo.rows.y + 133,
                l("Typing test", "Essai de saisie"),
                Font::Caption,
                MUTED,
            );
            self.dock_shape(
                geo.sample(),
                11,
                WHITE,
                if state.typing { 0x2c82b0 } else { 0xbbd8e6 },
            );
            let sample = VisibleText::tail(&state.sample, geo.rows.w - 30, self);
            self.text(
                geo.rows.x + 15,
                geo.rows.y + 166,
                sample.chars(),
                Font::Body,
                geo.rows.x + geo.rows.w - 14,
                INK,
            );
        }
    }
}
