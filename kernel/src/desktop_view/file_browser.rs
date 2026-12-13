//! The file browser uses the same grid and sidebar geometry for painting and input.
use super::windows::{App, Windows};
use super::{Action, Canvas, Font, Rect, blend};

pub(super) const INK: u32 = 0xfaf7ef;
pub(super) const MUTED: u32 = 0xb5aea0;
pub(super) const BAR: u32 = 0x1d1b19;
pub(super) const BASE: u32 = 0x201e1c;
pub(super) const SURFACE: u32 = 0x35312e;
pub(super) const EDGE: u32 = 0x433d35;
pub(super) const APRICOT: u32 = 0xffba42;
const PEARL: u32 = 0x181715;
const MINT: u32 = 0x433522;
const LEAF: u32 = 0xffb537;

pub(crate) const COMPACT: Rect = Rect::new(113, 108, 574, 299);
const fn rail(area: Rect) -> usize { if area.w < 520 { 0 } else { 170 } }
const CELL: usize = 85;
const TOOLS: [(&str, &str, Action); 5] = [
    ("Home", "Accueil", Action::FilePlace(0)),
    ("Documents", "Documents", Action::FilePlace(1)),
    ("Downloads", "Téléchargements", Action::FilePlace(2)),
    ("Clipboard", "Presse-papiers", Action::Clipboard),
    ("Reprise", "Reprise", Action::Bin),
];
pub(crate) const PATHS: [&str; 3] = ["", "Documents", "Téléchargements"];
const ICON_SIDE: usize = 64;
const PALETTE_BYTES: usize = 128 * 4;

const ZIP_ART: usize = 8;
const ART: &[u8] = include_bytes!("../../assets/file-icons/gallery.rle");

fn unpack(index: usize, pixels: &mut alloc::vec::Vec<u8>) -> &'static [u8] {
    let at = |i: usize| 72 + u32::from_le_bytes(ART[i*4..i*4+4].try_into().unwrap()) as usize;
    let (palette, runs) = ART[at(index)..at(index+1)].split_at(PALETTE_BYTES);
    pixels.reserve(ICON_SIDE * ICON_SIDE);
    for run in runs.chunks_exact(2) {
        pixels.resize(pixels.len()+run[0] as usize, run[1]);
    }
    palette
}
pub(crate) fn full_area() -> Rect {
    Rect::new(0, 0, super::ui_width(), super::ui_height())
}
pub(crate) const fn columns(area: Rect) -> usize {
    let n = (area.w - rail(area) - 20) / 124;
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
fn cell(area:Rect,i:usize,list:bool)->Rect {
    if !list{return tile(area,i)}
    Rect::new(area.x+rail(area)+12,area.y+54+i*36,area.w-rail(area)-24,34)
}

fn switch(area:Rect,list:bool)->Rect{
    Rect::new(area.x+area.w-158+usize::from(list)*34,area.y+8,34,30)
}

fn tile(area: Rect, i: usize) -> Rect {
    let n = columns(area);
    let w = (area.w - rail(area) - 26) / n;
    Rect::new(
        area.x + rail(area) + 13 + i % n * w,
        area.y + 65 + (i / n) * CELL,
        w - 5,
        CELL - 5,
    )
}
fn place(area: Rect, i: usize) -> Rect {
    // Leave a group heading between folders and tools. The original row
    // centres remain inside each target, including in the compact window.
    let y = if i < 3 { 41 + i * 32 } else { 161 + (i - 3) * 32 };
    Rect::new(area.x + 7, area.y + y, rail(area) - 14, 30)
}
fn search(area: Rect) -> Rect {
    Rect::new(area.x + area.w - 42, area.y + 8, 32, 30)
}
fn terminal(area: Rect) -> Rect {
    Rect::new(area.x + area.w - 81, area.y + 8, 32, 30)
}
fn hit(area: Rect, list:bool,x: i32, y: i32) -> Action {
    for mode in [false,true]{
        if switch(area,mode).contains(x,y){return Action::FileList(mode)}
    }
    if Rect::new(area.x+rail(area)+10,area.y+7,34,31).contains(x,y){return Action::ParentFolder}
    if terminal(area).contains(x, y) {
        return Action::DockPair;
    }
    if search(area).contains(x, y) {
        return Action::Search;
    }
    for (i, &(_, _, act)) in TOOLS.iter().enumerate().take(if rail(area)>0 { TOOLS.len() } else { 0 }) {
        if place(area, i).contains(x, y) {
            return act;
        }
    }
    (0..count(area,list))
        .find(|&i| cell(area,i,list).contains(x, y))
        .map_or(Action::None, Action::Row)
}
fn count(area:Rect,list:bool)->usize{
    if list{(area.h.saturating_sub(81)/36).max(1)}else{capacity(area)}
}
impl Windows {
    pub(crate) fn file_columns(&self)->usize{if self.list{1}else{columns(self.file_area())}}
    pub(crate) fn file_capacity(&self)->usize{count(self.file_area(),self.list)}
    pub(crate) fn file_area(&self) -> Rect {
        if self.immersive() {
            full_area()
        } else if self.tiled(App::Files) {
            let f = self.frame(App::Files);
            Rect::new(0, 77, f.w, f.h - 77)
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
        let (nx, ny) = if self.maximized(App::Files) || self.tiled(App::Files) {
            (x - f.x as i32, y - f.y as i32)
        } else {
            self.native(App::Files, x, y)
        };
        hit(self.file_area(),self.list, nx, ny)
    }
}
// Hover uses the same hit-test rectangles as clicks. Empty cells and the
// header path never acquire the appearance of a selectable file.
pub(super) fn hover_cell(area: Rect,list:bool, x: i32, y: i32, count: usize) -> Option<Rect> {
    if rail(area) > 0 {
        for i in 0..TOOLS.len() {
            let r = place(area, i);
            if r.contains(x, y) { return Some(r); }
        }
    }
    match hit(area,list, x, y) {
        Action::Row(i) if i < count => Some(cell(area,i,list)),
        _ => None,
    }
}

pub(super) fn icon_target(
    windows: &Windows,
    rows: &[&str],
    pointer: (i32, i32),
) -> Option<(usize, Rect, usize)> {
    if windows.list{return None}
    let Action::Row(i) = windows.file_hit(pointer.0, pointer.1) else {
        return None;
    };
    let name = *rows.get(i)?;
    if name.ends_with('/') { return None; }
    let r = tile(windows.file_area(), i);
    Some((i, Rect::new(r.x + (r.w - 37) / 2, r.y + 7, 37, 37), artwork(name)))
}

/// The approved APNG opens, pauses on the open zipper and closes once per entry.
pub(super) fn icon_frame(ms: u64, art: usize) -> u8 {
    if art != ZIP_ART {
        return match ms { 100..1300 => (1 + (ms-100)/200) as u8, _ => 0 };
    }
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
        &["png", "jpg", "jpeg", "webp", "avif", "heic", "raw", "dng", "cr2", "nef", "arw", "gif", "bmp"],
        &["mp4", "webm", "mov", "mkv", "m4v"],
        &["wav", "wave", "mp3", "m4a", "aac", "opus", "ogg", "flac"],
        &["zip", "gz", "tar", "7z"],
        &["rs", "c", "cpp", "h", "py", "js", "html", "css", "ts", "jsx", "toml", "json", "sh"],
        &["ivo"],
    ];
    groups
        .iter()
        .position(|group| group.iter().any(|s| ext.eq_ignore_ascii_case(s)))
        .map_or(0, |i| i + 1)
}
impl Canvas {
    pub(super) fn file_art(&self, index: usize, x: usize, y: usize, size: usize) {
        let mut pixels = alloc::vec::Vec::new();
        let palette = unpack(index, &mut pixels);
        self.filtered_art(Rect::new(x, y, size, size), palette, &pixels);
    }

    // Interpolate at pixel centers. Composite each sample before filtering so
    // transparent palette entries cannot introduce a dark rim on pale surfaces.
    #[inline(never)]
    fn filtered_art(&self, r: Rect, palette: &[u8], pixels: &[u8]) {
        // Tone the 128 swatches once per icon, including motion frames.
        // Preserve the hue of file types against the warm paper highlights.
        let mut colors = [0u32; 128];
        for (color, p) in colors.iter_mut().zip(palette.chunks_exact(4)) {
            let light = (u32::from(p[0]) + 2 * u32::from(p[1]) + u32::from(p[2])) / 4;
            *color = blend(blend(0x292623, INK, light), u32::from_be_bytes([0,p[0],p[1],p[2]]), 92);
        }
        let side = r.w * self.scale;
        let axis = |d: usize| {
            let p = ((2 * d + 1) * ICON_SIDE * 128 / side)
                .saturating_sub(128).min((ICON_SIDE - 1) * 256 - 1);
            (p >> 8, (p & 255) as u32)
        };
        for dy in 0..side {
            let (sy, fy) = axis(dy);
            for dx in 0..side {
                let (sx, fx) = axis(dx);
                let (x, y) = (r.x * self.scale + dx, r.y * self.scale + dy);
                let bg = self.get(x, y);
                let sample = |pos: usize| {
                    let i = usize::from(pixels[pos]);
                    blend(bg, colors[i], u32::from(palette[i * 4 + 3]))
                };
                let row = |i| blend(sample(i), sample(i + 1), fx);
                let at = sy * ICON_SIDE + sx;
                self.set(x, y, blend(row(at), row(at + ICON_SIDE), fy));
            }
        }
    }

    pub(super) fn icon_pose(&self, r: Rect, selected: bool, art: usize, pose: u8) {
        let bg = if selected { MINT } else { BASE };
        self.fill(r, bg);
        // Apply animation deltas in source space, then filter the entire frame
        // identically to its resting pose. Keep the 4 KiB scratch off the stack.
        let mut frame = alloc::vec::Vec::new();
        if pose == 0 || frame.try_reserve_exact(ICON_SIDE * ICON_SIDE).is_err() {
            return self.file_art(art, r.x, r.y, r.w);
        }
        let palette = unpack(art, &mut frame);
        let (poses, header): (&[u8], usize) = if art == ZIP_ART {
            (include_bytes!("../../assets/file-icons/zip-poses.idx"),20)
        } else {
            let data = include_bytes!("../../assets/file-icons/motion.idx");
            let offset = u32::from_le_bytes(data[art*4..art*4+4].try_into().unwrap()) as usize;
            (&data[44+offset..],14)
        };
        let offset = |n: usize| header + usize::from(u16::from_le_bytes([poses[n*2], poses[n*2+1]]));
        let mut runs = &poses[offset(usize::from(pose)-1)..offset(usize::from(pose))];
        while !runs.is_empty() {
            let at = usize::from(runs[0]) * ICON_SIDE + usize::from(runs[1]);
            let n = usize::from(runs[2]);
            frame[at..at + n].copy_from_slice(&runs[3..3 + n]);
            runs = &runs[3 + n..];
        }
        self.filtered_art(r, palette, &frame);
    }

    // The sidebar uses one weight for all five symbols and the terminal key.
    fn navi_symbol(&self, r: Rect, i: usize, color: u32) {
        let strokes: &[(i8,i8)] = match i {
            0 => &[(-8,0),(0,-7),(8,0),(6,-2),(6,7),(1,7),(1,2),(-2,2),(-2,7),(-6,7),(-6,-2)],
            1 => &[(-6,-8),(2,-8),(6,-4),(6,8),(-6,8),(-6,-8),(99,0),(-3,0),(3,0),(99,0),(-3,4),(1,4)],
            2 => &[(0,-8),(0,3),(-4,-1),(0,3),(4,-1),(99,0),(-7,3),(-7,7),(7,7),(7,3)],
            3 => &[(-3,-6),(-6,-6),(-6,8),(6,8),(6,-6),(3,-6),(3,-4),(-3,-4),(-3,-8),(3,-8),(3,-6)],
            4 => &[(-7,-5),(7,-5),(99,0),(-5,-5),(-4,7),(4,7),(5,-5),(99,0),(-2,-8),(2,-8)],
            _ => &[(-6,-5),(-1,0),(-6,5),(99,0),(0,5),(6,5)],
        };
        for pair in strokes.windows(2) {
            let ((a,b),(c,d)) = (pair[0], pair[1]);
            if a != 99 && c != 99 {
                self.tinted_stroke((r.x+16) as i32, (r.y+15) as i32,
                    (a as i32,b as i32),(c as i32,d as i32),(0,0),color);
            }
        }
    }

    pub(super) fn file_browser(
        &self,
        area: Rect,
        en: bool,
        rows: &[&str],
        selected: usize,
        path: &str,list:bool,
    ) {
        let l = |a, b| if en { a } else { b };

        self.fill(area, BASE);
        if rail(area) > 0 {
            self.fill(Rect::new(area.x, area.y, rail(area), area.h), PEARL);
            self.fill(Rect::new(area.x + rail(area) - 1, area.y, 1, area.h), EDGE);
            for (y, title) in [(26, l("Favorites", "Favoris")), (153, l("Tools", "Outils"))] {
                self.label(area.x + 15, area.y + y, title, Font::Caption, MUTED);
                self.fill(Rect::new(area.x + 87, area.y + y - 5, 68, 1), EDGE);
            }
            for (i, &(eng, fr, _)) in TOOLS.iter().enumerate() {
                let r = place(area, i);
                let chosen = PATHS.get(i).is_some_and(|p| *p == path);
                if chosen {
                    self.dock_shape(r, 8, MINT, MINT);
                    self.fill(Rect::new(r.x, r.y + 8, 2, 14), APRICOT);
                }
                self.navi_symbol(r,i,if chosen{APRICOT}else{MUTED});
                self.text(r.x + 33, r.y + 20, l(eng, fr).chars(), Font::Caption, r.x + r.w - 2, if chosen { APRICOT } else { INK });
            }
        }
        let left = area.x + rail(area) + 16;
        let right = area.x + area.w;
        let top=area.y;
        let cx=(left+10) as i32;
        let up=if path.is_empty(){MUTED}else{LEAF};
        for end in [(-5,0),(5,0),(0,6)]{
            self.tinted_stroke(cx,(top+23) as i32,(0,-5),end,(0,0),up);
        }
        let title=if path.is_empty(){l("My files","Mes fichiers")}else{path};
        let prefix=if path.is_empty(){""}else{"~/"};
        self.text(left+29,top+29,prefix.chars().chain(title.chars()),Font::Caption,right-165,INK);
        let grid=switch(area,false);
        self.dock_shape(Rect::new(grid.x,grid.y,68,30),9,PEARL,PEARL);
        let active=switch(area,list);
        self.dock_shape(active,8,SURFACE,EDGE);
        for n in 0..4{
            let x=grid.x+10+(n%2)*8;
            let y=grid.y+8+(n/2)*8;
            self.dock_shape(Rect::new(x,y,6,6),2,if list{MUTED}else{LEAF},if list{MUTED}else{LEAF});
        }
        for n in 0..3{
            let ink=if list{LEAF}else{MUTED};
            self.fill(Rect::new(grid.x+44,grid.y+9+n*5,2,2),ink);
            self.fill(Rect::new(grid.x+49,grid.y+9+n*5,10,2),ink);
        }
        let find=search(area);
        let term=terminal(area);
        self.dock_sprite(super::Page::Search,find.x+5,find.y+4,false,0,22,INK);
        self.dock_sprite(super::Page::Terminal,term.x+5,term.y+4,false,0,22,INK);
        self.fill(Rect::new(left-4,top+46,right-left-6,1),EDGE);
        let bottom=top+area.h;
        let visible=count(area,list);
        let last=cell(area,visible-1,list);
        let mid=(left+right-12)/2;
        if bottom>=last.y+last.h+22 && !rows.is_empty(){
            let count=alloc::format!("{} {}",rows.len(),match (en,rows.len()){(true,1)=>"item",(true,_)=>"items",(false,1)=>"élément",(false,_)=>"éléments"});
            self.fill(Rect::new(left-16,bottom-24,right-left+16,1),EDGE);
            self.centered(mid,bottom-7,&count,Font::Caption,MUTED);
        }
        if rows.is_empty(){
            let y=top+46+(area.h-46)/2;
            self.dock_sprite(super::Page::Files,mid-27,y.saturating_sub(46),false,0,54,LEAF);
            self.centered(mid,y+29,l("Empty folder","Dossier vide"),Font::Body,INK);
        }
        for (i, &name) in rows.iter().take(visible).enumerate() {
            let r = cell(area,i,list);
            if i == selected {
                self.dock_shape(r, 8, MINT, MINT);
            } else if list && i % 2 == 1 {
                self.dock_shape(r, 6, 0x272522, 0x272522);
            }
            if list {
                let folder=name.ends_with('/');
                if folder{self.dock_sprite(super::Page::Files,r.x+7,r.y+5,false,0,24,LEAF)}
                else{self.file_art(artwork(name),r.x+9,r.y+7,20)}
                self.text(r.x+40,r.y+22,name.trim_end_matches('/').chars(),Font::Caption,r.x+r.w-10,INK);
                continue
            }
            let size = 37;
            let x = r.x + (r.w - size) / 2;
            if name.ends_with('/') {
                self.dock_sprite(super::Page::Files, x, r.y + 7, false, 0, size, APRICOT);
            } else {
                self.file_art(artwork(name), x, r.y + 7, size);
            }
            let folder = name.ends_with('/');
            let name = name.trim_end_matches('/');
            let font = self.font_for(name, Font::Caption);
            let atlas = font.atlas(self.scale);
            let measure = |text: &str| text.chars().map(|c| atlas.glyph(c).advance).sum::<usize>();
            let limit = (r.w - 4) * self.scale;
            let center = r.x + r.w / 2;
            let width = measure(name);
            if width <= limit {
                self.centered(center, r.y + 64, name, font, INK);
                continue;
            }

            // Prefer the full stem over a mid-word break. Otherwise wrap at
            // a word boundary when both lines fit, keeping the suffix intact.
            let mut split = 0;
            let mut natural = 0;
            let mut used = 0;
            for (i, c) in name.char_indices() {
                if c == '.' && !folder && i > 0 && width - used <= limit {
                    natural = i;
                }
                used += atlas.glyph(c).advance;
                if used > limit { break; }
                split = i + c.len_utf8();
                if matches!(c, ' ' | '-' | '_') && width - used <= limit {
                    natural = split;
                }
            }
            let (first, last) = name.split_at(if natural > 0 { natural } else { split });
            self.centered(center, r.y + 58, first, font, INK);
            if measure(last) <= limit {
                self.centered(center, r.y + 73, last, font, INK);
            } else {
                let mut suffix = last.len();
                let mut used = measure("...");
                for (i, c) in last.char_indices().rev() {
                    used += atlas.glyph(c).advance;
                    if used > limit { break; }
                    suffix = i;
                }
                let tail = &last[suffix..];
                let w = (measure("...") + measure(tail)).div_ceil(self.scale);
                let end = self.text(center - w / 2, r.y + 73, "...".chars(), font, r.x + r.w, INK);
                self.label(end, r.y + 73, tail, font, INK);
            }
        }
    }
}
