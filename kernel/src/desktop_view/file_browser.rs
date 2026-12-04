//! The file browser uses the same grid and sidebar geometry for painting and input.
use super::windows::{App, Windows};
use super::{Action, Canvas, Font, INK, MUTED, Page, Rect, WHITE, blend};

pub(crate) const COMPACT: Rect = Rect::new(113, 108, 574, 299);
const RAIL: usize = 170;
const CELL: usize = 85;
const TOOLS: [(&str, &str, Action); 5] = [
    ("Home", "Accueil", Action::FilePlace(0)),
    ("Documents", "Documents", Action::FilePlace(1)),
    ("Downloads", "Téléchargements", Action::FilePlace(2)),
    ("Clipboard", "Presse-papiers", Action::Clipboard),
    ("Bin", "Bac", Action::Bin),
];
pub(crate) const PATHS: [&str; 3] = ["", "Documents", "Téléchargements"];
const ICON_SIDE: usize = 64;
const PALETTE_BYTES: usize = 128 * 4;
const ICON_BYTES: usize = PALETTE_BYTES + ICON_SIDE * ICON_SIDE;
const ZIP_ART: usize = 8;
const ART: &[u8] = include_bytes!("../../assets/file-icons/gallery.idx");
pub(crate) const fn full_area() -> Rect {
    Rect::new(0, 0, super::WIDTH, super::HEIGHT)
}
pub(crate) const fn columns(area: Rect) -> usize {
    let n = (area.w - RAIL - 20) / 124;
    if n < 1 {
        1
    } else if n > 8 {
        8
    } else {
        n
    }
}
pub(crate) const fn capacity(area: Rect) -> usize {
    let n = (area.h - 78) / CELL;
    columns(area) * if n == 0 { 1 } else { n }
}
fn tile(area: Rect, i: usize) -> Rect {
    let n = columns(area);
    let w = (area.w - RAIL - 26) / n;
    Rect::new(
        area.x + RAIL + 13 + i % n * w,
        area.y + 65 + (i / n) * CELL,
        w - 5,
        CELL - 5,
    )
}
fn place(area: Rect, i: usize) -> Rect {
    Rect::new(area.x + 7, area.y + 48 + i * 34, RAIL - 14, 30)
}
fn search(area: Rect) -> Rect {
    Rect::new(area.x + area.w - 42, area.y + 8, 32, 30)
}
pub(crate) fn hit(area: Rect, x: i32, y: i32) -> Action {
    if search(area).contains(x, y) {
        return Action::Search;
    }
    for (i, &(_, _, act)) in TOOLS.iter().enumerate() {
        if place(area, i).contains(x, y) {
            return act;
        }
    }
    (0..capacity(area))
        .find(|&i| tile(area, i).contains(x, y))
        .map_or(Action::None, Action::Row)
}
impl Windows {
    pub(crate) fn file_area(&self) -> Rect {
        if self.immersive() {
            full_area()
        } else if self.maximized(App::Files) {
            let f = self.frame(App::Files);
            Rect::new(0, 38, f.w, f.h - 38)
        } else if self.tab_origin(App::Files).is_none() {
            Rect::new(COMPACT.x, COMPACT.y + 43, COMPACT.w, COMPACT.h - 43)
        } else {
            COMPACT
        }
    }
    pub(crate) fn file_hit(&self, x: i32, y: i32) -> Action {
        if self.fullscreen(App::Files) && self.top_revealed && y < 38 {
            return Action::None;
        }
        let f = self.frame(App::Files);
        let (nx, ny) = if self.maximized(App::Files) {
            (x - f.x as i32, y - f.y as i32)
        } else {
            self.native(App::Files, x, y)
        };
        hit(self.file_area(), nx, ny)
    }
}
pub(super) fn zip_target(
    windows: &Windows,
    rows: &[&str],
    pointer: (i32, i32),
) -> Option<(usize, Rect)> {
    let Action::Row(i) = windows.file_hit(pointer.0, pointer.1) else {
        return None;
    };
    let name = *rows.get(i)?;
    if !name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("zip"))
    {
        return None;
    }
    let r = tile(windows.file_area(), i);
    Some((i, Rect::new(r.x + (r.w - 37) / 2, r.y + 7, 37, 37)))
}

/// The approved APNG opens, pauses on the open zipper and closes once per entry.
pub(super) fn zip_frame(ms: u64) -> u8 {
    let index = match ms {
        0..60 => 0,
        60..572 => 1 + (ms - 60) / 32,
        572..802 => 17,
        802..1314 => 16 - (ms - 802) / 32,
        _ => 0,
    };
    ((index + 1) / 2) as u8
}

fn artwork(name: &str) -> usize {
    let ext = name.rsplit_once('.').map_or("", |(_, s)| s);
    let groups: &[&[&str]] = &[
        &["txt", "md", "log"],
        &["pdf"],
        &["csv", "xlsx", "ods"],
        &["ppt", "pptx", "odp"],
        &["png", "jpg", "jpeg", "webp", "gif", "bmp"],
        &["mp4", "webm", "mov"],
        &["wav", "mp3", "ogg", "flac"],
        &["zip", "gz", "tar", "7z"],
        &["rs", "c", "cpp", "h", "py", "js", "toml", "json", "sh"],
        &["ivo"],
    ];
    groups
        .iter()
        .position(|group| group.iter().any(|s| ext.eq_ignore_ascii_case(s)))
        .map_or(0, |i| i + 1)
}
impl Canvas {
    fn file_art(&self, index: usize, x: usize, y: usize, size: usize) {
        let data = &ART[index * ICON_BYTES..(index + 1) * ICON_BYTES];
        let side = size * self.scale;
        for dy in 0..side {
            let row = PALETTE_BYTES + (dy * ICON_SIDE / side) * ICON_SIDE;
            for dx in 0..side {
                let i = usize::from(data[row + dx * ICON_SIDE / side]) * 4;
                let alpha = u32::from(data[i + 3]);
                if alpha == 0 {
                    continue;
                }
                let color = u32::from_be_bytes([0, data[i], data[i + 1], data[i + 2]]);
                let (px, py) = (x * self.scale + dx, y * self.scale + dy);
                self.set(px, py, blend(self.get(px, py), color, alpha));
            }
        }
    }
    pub(super) fn zip_pose(&self, r: Rect, selected: bool, pose: u8) {
        const POSES: &[u8] = include_bytes!("../../assets/file-icons/zip-poses.idx");
        let bg = if selected { 0xe2e1f4 } else { 0xf7f7fc };
        self.fill(r, bg);
        self.file_art(ZIP_ART, r.x, r.y, r.w);
        if pose == 0 {
            return;
        }
        let offset =
            |n: usize| 20 + usize::from(u16::from_le_bytes([POSES[n * 2], POSES[n * 2 + 1]]));
        let mut runs = &POSES[offset(usize::from(pose) - 1)..offset(usize::from(pose))];
        let palette = &ART[ZIP_ART * ICON_BYTES..ZIP_ART * ICON_BYTES + PALETTE_BYTES];
        let size = r.w * self.scale;
        while !runs.is_empty() {
            let y = usize::from(runs[0]);
            let x = usize::from(runs[1]);
            let n = usize::from(runs[2]);
            let pixels = &runs[3..3 + n];
            for py in (y * size).div_ceil(ICON_SIDE)..((y + 1) * size).div_ceil(ICON_SIDE) {
                for px in (x * size).div_ceil(ICON_SIDE)..((x + n) * size).div_ceil(ICON_SIDE) {
                    let i = usize::from(pixels[px * ICON_SIDE / size - x]) * 4;
                    let rgb = u32::from_be_bytes([0, palette[i], palette[i + 1], palette[i + 2]]);
                    self.set(
                        r.x * self.scale + px,
                        r.y * self.scale + py,
                        blend(bg, rgb, u32::from(palette[i + 3])),
                    );
                }
            }
            runs = &runs[3 + n..];
        }
    }

    fn folder_art(&self, x: usize, y: usize, size: usize) {
        let u = |v| size * v / 40;
        self.dock_shape(
            Rect::new(x, y + u(4), u(19), u(15)),
            u(4),
            0x9197df,
            0x7881c9,
        );
        self.dock_shape(
            Rect::new(x, y + u(9), size, u(25)),
            u(5),
            0x727bcf,
            0x5967bc,
        );
        self.fill(Rect::new(x + u(3), y + u(11), size - u(6), 1), 0xb1b9f0);
    }
    pub(super) fn file_browser(
        &self,
        area: Rect,
        en: bool,
        rows: &[&str],
        selected: usize,
        path: &str,
    ) {
        let l = |a, b| if en { a } else { b };
        let home = l("Home", "Accueil");
        self.fill(area, 0xf7f7fc);
        self.fill(Rect::new(area.x, area.y, RAIL, area.h), 0xe9e8f3);
        self.fill(Rect::new(area.x + RAIL - 1, area.y, 1, area.h), 0xd7d6e5);
        self.label(
            area.x + 15,
            area.y + 32,
            l("Places", "Emplacements"),
            Font::Caption,
            MUTED,
        );
        for (i, &(eng, fr, _)) in TOOLS.iter().enumerate() {
            let r = place(area, i);
            if PATHS.get(i).is_some_and(|p| *p == path) {
                self.dock_shape(r, 7, 0xd7d5ec, 0xd7d5ec);
            }
            match i {
                0 | 1 => self.folder_art(r.x + 6, r.y + 5, 20),
                2 => self.file_art(11, r.x + 6, r.y + 5, 20),
                3 => self.file_art(12, r.x + 6, r.y + 5, 20),
                _ => self.dock_icon(Page::Bin, r.x + 3, r.y + 1, false),
            }
            self.text(
                r.x + 32,
                r.y + 20,
                l(eng, fr).chars(),
                Font::Caption,
                r.x + r.w - 2,
                INK,
            );
        }
        let left = area.x + RAIL + 16;
        let right = area.x + area.w;
        let path_label = if path.is_empty() {
            alloc::string::String::from(home)
        } else {
            alloc::format!("{}  /  {}", home, path.replace('/', "  /  "))
        };
        self.text(
            left,
            area.y + 28,
            path_label.chars(),
            Font::Body,
            right - 52,
            INK,
        );
        let find = search(area);
        self.dock_shape(find, 8, WHITE, 0xdad8e7);
        self.search_icon(find.x + 6, find.y + 4, 0x645b96);
        self.fill(
            Rect::new(area.x + RAIL, area.y + 42, area.w - RAIL, 1),
            0xdedce9,
        );
        self.label(
            left,
            area.y + 61,
            l("Contents", "Contenu"),
            Font::Caption,
            MUTED,
        );
        if rows.is_empty() {
            self.label(
                left,
                area.y + 108,
                l("This folder is empty", "Ce dossier est vide"),
                Font::Body,
                MUTED,
            );
        }
        for (i, &name) in rows.iter().take(capacity(area)).enumerate() {
            let r = tile(area, i);
            if i == selected {
                self.dock_shape(r, 9, 0xe2e1f4, 0xcac6e6);
            }
            let size = 37;
            let x = r.x + (r.w - size) / 2;
            if name.ends_with('/') {
                self.folder_art(x, r.y + 7, size);
            } else {
                self.file_art(artwork(name), x, r.y + 7, size);
            }
            let name = name.trim_end_matches('/');
            let font = self.font_for(name, Font::Caption);
            let atlas = font.atlas(self.scale);
            let width: usize = name.chars().map(|c| atlas.glyph(c).advance).sum();
            let limit = r.w - 3;
            if width <= limit * self.scale {
                self.text(
                    r.x + (r.w - width.div_ceil(self.scale)) / 2,
                    r.y + 64,
                    name.chars(),
                    font,
                    r.x + r.w - 3,
                    INK,
                );
            } else {
                let mut pixels = 0;
                let split = name
                    .char_indices()
                    .find_map(|(i, c)| {
                        pixels += atlas.glyph(c).advance;
                        (pixels > width.div_ceil(2).min(limit * self.scale)).then_some(i)
                    })
                    .unwrap_or(name.len());
                let (first, last) = name.split_at(split);
                for (line, y) in [(first, r.y + 58), (last, r.y + 73)] {
                    let width: usize = line.chars().map(|c| atlas.glyph(c).advance).sum();
                    if width > limit * self.scale {
                        let end = self.text(r.x + 5, y, line.chars(), font, r.x + r.w - 17, INK);
                        self.text(end, y, "...".chars(), font, r.x + r.w - 1, INK);
                    } else {
                        self.text(
                            r.x + (r.w - width.div_ceil(self.scale)) / 2,
                            y,
                            line.chars(),
                            font,
                            r.x + r.w - 3,
                            INK,
                        );
                    }
                }
            }
        }
    }
}
