//! Native desktop controls and overlays in logical display coordinates.
use super::{Action, Canvas, Font, INK, MUTED, Page, Rect, WHITE};
use alloc::string::String;

pub(super) const APPS: Rect = Rect::new(12, 432, 154, 36);
pub(super) const QUICK: Rect = super::system_drop::TRAY;
const APPS_PANEL: Rect = Rect::new(115, 202, 570, 207);
const QUICK_PANEL: Rect = Rect::new(532, 75, 252, 340);
const SHORTCUTS: [(Page, Action); 7] = [
    (Page::Files, Action::Files),
    (Page::Search, Action::Search),
    (Page::Settings, Action::Settings),
    (Page::Bin, Action::Bin),
    (Page::Terminal, Action::Terminal),
    (Page::Tasks, Action::Tasks),
    (Page::Clipboard, Action::Clipboard),
];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Overlay {
    #[default]
    None,
    Apps,
    Quick,
}

impl Overlay {
    pub(crate) fn dock_target(self, x: i32, y: i32, apps: bool, system: bool) -> bool {
        let dy = (super::HEIGHT - 480) as i32;
        let dx = (super::WIDTH - 800) as i32;
        (apps
            && (APPS.contains(x, y - dy)
                || self == Self::Apps && APPS_PANEL.contains(x - dx / 2, y - dy)))
            || (system
                && (QUICK.contains(x - dx, y - dy)
                    || self == Self::Quick && QUICK_PANEL.contains(x - dx, y - dy)))
    }

    pub fn apps(&mut self) {
        *self = if *self == Self::Apps {
            Self::None
        } else {
            Self::Apps
        };
    }

    pub fn click(&mut self, x: i32, y: i32) -> Action {
        let dx = (super::WIDTH - 800) as i32;
        let bottom_y = y - (super::HEIGHT - 480) as i32;
        if APPS.contains(x, bottom_y) {
            self.apps();
            return Action::None;
        }
        if QUICK.contains(x - dx, bottom_y) {
            *self = if *self == Self::Quick {
                Self::None
            } else {
                Self::Quick
            };
            return Action::None;
        }
        if *self == Self::Quick && QUICK_PANEL.contains(x - dx, bottom_y) {
            let (x, y) = (x - dx, bottom_y);
            if Rect::new(542, 206, 232, 34).contains(x, y) {
                return Action::Tasks;
            }
            for (index, action) in [
                Action::Language,
                Action::Layout,
                Action::Settings,
                Action::Lock,
            ]
            .into_iter()
            .enumerate()
            {
                if quick_row(index).contains(x, y) {
                    return action;
                }
            }
            return Action::None;
        }
        if *self == Self::Apps && APPS_PANEL.contains(x - dx / 2, bottom_y) {
            let (x, y) = (x - dx / 2, bottom_y);
            for (index, (_, action)) in SHORTCUTS.iter().enumerate() {
                if tile(index).contains(x, y) {
                    return *action;
                }
            }
            return Action::None;
        }
        *self = Self::None;
        Action::None
    }
}

fn quick_row(i: usize) -> Rect {
    Rect::new(542, 248 + i * 39, 232, 34)
}
fn tile(i: usize) -> Rect {
    Rect::new(130 + i % 4 * 137, 247 + i / 4 * 78, 128, 70)
}

impl Canvas {
    pub(super) fn home(&self, en: bool, overlay: Overlay, layout: &str, full_bin: bool) {
        self.home_docks(en, overlay, layout, full_bin, true, true);
    }

    pub(super) fn home_docks(
        &self,
        en: bool,
        overlay: Overlay,
        layout: &str,
        full_bin: bool,
        apps: bool,
        system: bool,
    ) {
        let l = |e, f| if en { e } else { f };
        let glass = 0xeeeafa;
        if apps {
            let c = self.translated(0, super::HEIGHT - 480);
            c.dock_shape(APPS, 18, glass, WHITE);
            for j in 0..2 {
                for i in 0..2 {
                    c.dock_shape(
                        Rect::new(27 + i * 8, 441 + j * 8, 6, 6),
                        2,
                        0x5e5b92,
                        0x5e5b92,
                    );
                }
            }
            c.label(52, 455, "Applications", Font::Caption, INK);
        }
        let ethernet = system && crate::net::observed_traffic().is_some();
        if system {
            let c = self.translated(super::WIDTH - 800, super::HEIGHT - 480);
            c.dock_shape(
                QUICK,
                18,
                glass,
                if overlay == Overlay::Quick {
                    0x6967ad
                } else {
                    WHITE
                },
            );
            // No WLAN or battery telemetry driver is present on the supported boards.
            // A grey, crossed Wi-Fi symbol and the dash inside the cell denote unknown readings.
            let dim = 0x686780;
            c.chrome_stroke(682, 449, (-8, -3), (-4, -6), (0, 0));
            c.chrome_stroke(682, 449, (-4, -6), (2, -6), (0, 0));
            c.chrome_stroke(682, 449, (2, -6), (7, -3), (0, 0));
            c.chrome_stroke(682, 449, (-4, 0), (0, -2), (0, 0));
            c.chrome_stroke(682, 449, (0, -2), (4, 0), (0, 0));
            c.fill(Rect::new(681, 452, 3, 2), dim);
            c.chrome_stroke(682, 449, (-7, -8), (6, 6), (0, 0));
            c.dock_shape(Rect::new(697, 444, 18, 11), 3, glass, dim);
            c.fill(Rect::new(715, 447, 2, 5), dim);
            c.fill(Rect::new(703, 449, 6, 1), dim);
            c.fill(Rect::new(724, 439, 1, 22), 0xcac6db);
            let stamp =
                crate::desktop_clock::minute().map(|m| crate::desktop_clock::short_stamp(m, en));
            let (date, time) = stamp
                .as_deref()
                .and_then(|s| s.split_once("  "))
                .unwrap_or(("--/--", "--:--"));
            c.centered(754, 448, time, Font::Caption, INK);
            c.centered(754, 462, date, Font::Caption, MUTED);
        }
        match overlay {
            Overlay::None => {}
            Overlay::Apps if !apps => {}
            Overlay::Quick if !system => {}
            Overlay::Apps => {
                let c = self.translated((super::WIDTH - 800) / 2, super::HEIGHT - 480);
                c.dock_shape(APPS_PANEL, 20, glass, WHITE);
                c.label(138, 232, "Applications", Font::Heading, INK);
                for (i, (page, _)) in SHORTCUTS.iter().enumerate() {
                    let bounds = tile(i);
                    c.dock_shape(bounds, 12, 0xf9f8ff, 0xdbd8eb);
                    let center = bounds.x + bounds.w / 2;
                    c.dock_icon(*page, center - 13, bounds.y + 9, full_bin);
                    c.centered(
                        center,
                        bounds.y + 57,
                        if *page == Page::Tasks {
                            l("Task manager", "Tâches")
                        } else {
                            super::shell::app_name(*page, en)
                        },
                        Font::Caption,
                        INK,
                    );
                }
            }
            Overlay::Quick => {
                let c = self.translated(super::WIDTH - 800, super::HEIGHT - 480);
                c.dock_shape(QUICK_PANEL, 16, glass, WHITE);
                c.label(
                    548,
                    105,
                    l("Quick settings", "Réglages rapides"),
                    Font::Heading,
                    INK,
                );
                for (i, (name, value)) in [
                    ("Wi-Fi", l("Unavailable", "Indisponible")),
                    (l("Battery", "Batterie"), l("N/A", "N/D")),
                    (
                        "Ethernet",
                        if ethernet {
                            l("Detected", "Détecté")
                        } else {
                            l("Not detected", "Non détecté")
                        },
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    c.label(548, 130 + 23 * i, name, Font::Caption, MUTED);
                    c.label(672, 130 + 23 * i, value, Font::Caption, INK);
                }
                c.fill(Rect::new(547, 190, 221, 1), 0xd1cde0);
                c.dock_shape(Rect::new(542, 206, 232, 34), 9, 0xfcfbff, 0xd7d3e7);
                c.label(
                    554,
                    228,
                    l("Task manager", "Gestionnaire des tâches"),
                    Font::Caption,
                    INK,
                );
                c.label(749, 228, "T", Font::Caption, MUTED);
                for (i, (title, value)) in [
                    (l("Language", "Langue"), l("English", "Français")),
                    (l("Keyboard", "Clavier"), layout),
                    (l("Settings", "Réglages"), ""),
                    (l("Lock session", "Verrouiller"), ""),
                ]
                .into_iter()
                .enumerate()
                {
                    let rect = quick_row(i);
                    c.dock_shape(rect, 9, 0xfcfbff, 0xd7d3e7);
                    c.label(rect.x + 12, rect.y + 22, title, Font::Caption, INK);
                    let width = value
                        .chars()
                        .map(|ch| Font::Caption.atlas(c.scale).glyph(ch).advance)
                        .sum::<usize>()
                        .div_ceil(c.scale);
                    c.label(
                        rect.x + rect.w - 12 - width,
                        rect.y + 22,
                        value,
                        Font::Caption,
                        MUTED,
                    );
                }
            }
        }
    }
}

impl super::View {
    pub(crate) fn prepare_drop(&mut self, phase: u8) {
        self.drop_stamp.phase = phase;
    }

    pub fn prepare_home(&mut self, overlay: Overlay, layout: &str) {
        if self.home_overlay != overlay || self.home_layout != layout {
            self.home_overlay = overlay;
            self.home_layout = String::from(layout);
            self.invalidate();
        }
    }
}
