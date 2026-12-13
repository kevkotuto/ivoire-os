//! Native desktop controls and overlays in logical display coordinates.
use super::{Action, Canvas, Font, INK, MUTED, Page, Rect, WHITE};
use super::file_browser::{APRICOT, BAR, BASE, EDGE, INK as IVORY, SURFACE};
use alloc::string::String;

pub(super) const APPS: Rect = Rect::new(12, 432, 80, 36);
pub(super) const QUICK: Rect = super::system_drop::TRAY;
const APPS_PANEL: Rect = Rect::new(115, 202, 570, 207);
const QUICK_PANEL: Rect = Rect::new(428, 34, 360, 382);
const CONTROLS: Rect = Rect::new(442, 371, 168, 33);
const CLEAR: Rect = Rect::new(618, 371, 156, 33);
const CLOSE: Rect = Rect::new(744, 46, 30, 30);
type Message = (&'static str, &'static str);

#[derive(Clone, PartialEq)]
pub(crate) struct Feed {
    entries: alloc::vec::Vec<(Page,Message,Option<u64>)>,
    controls: bool,
    offset: usize,
    unread: bool,
}

impl Feed {
    pub(crate) const fn new() -> Self {
        Self {entries:alloc::vec::Vec::new(),controls:false,offset:0,unread:false}
    }
    pub(crate) fn push(&mut self, page: Page, message: Message) {
        self.entries.truncate(23);
        self.entries.insert(0,(page,message,crate::desktop_clock::minute()));
        self.offset=0;
        self.unread=true;
    }
    fn shift(&mut self,down:bool) {
        self.offset = if down {(self.offset+1).min(self.entries.len().saturating_sub(4))}else{self.offset.saturating_sub(1)};
    }
    pub(crate) fn scroll(&mut self,x:i32,y:i32,down:bool)->bool {
        if self.controls || !QUICK_PANEL.contains(x-(super::ui_width()-800) as i32,y-(super::ui_height()-480) as i32){return false}
        let before=self.offset;
        self.shift(down);
        self.offset!=before
    }
    fn inset(&self)->usize { (4-self.entries.len().clamp(1,4))*69 }
    fn draw(&self,c:&Canvas,en:bool){
        let l=|e,f|if en{e}else{f};
        let inset=self.inset();
        c.frosted(Rect::new(428,34+inset,360,382-inset),25,0x191819,202);
        let header=c.translated(0,inset);
        header.label(448,68,"Notifications",Font::Heading,IVORY);
        let n=self.entries.len();
        let position=if n>4 {alloc::format!("{}–{} / {}",self.offset+1,self.offset+4,n)}else{alloc::format!("{}",n)};
        header.centered(686,65,&position,Font::Caption,0xd8d2c8);
        header.dock_shape(CLOSE,15,SURFACE,EDGE);
        header.centered(759,66,"×",Font::Body,IVORY);
        if n==0 {header.centered(608,123,l("No notifications","Aucune notification"),Font::Body,IVORY);}
        for (i,&(page,(fr,eng),time)) in self.entries.iter().skip(self.offset).take(4).enumerate(){
            let y=86+inset+69*i;
            c.dock_shape(Rect::new(440,y,336,62),17,0x393635,0x494644);
            c.dock_sprite(page,453,y+18,false,0,26,APRICOT);
            c.label(491,y+24,match page {Page::Files=>"Navi",Page::Bin=>"Reprise",_=>"ivOS"},Font::Body,IVORY);
            if let Some(m)=time {
                let stamp=crate::desktop_clock::short_stamp(m,en);
                c.label(688,y+23,stamp.split_once("  ").map_or("--:--",|v|v.1),Font::Caption,0xd1cbc1);
            }
            c.centered(756,y+23,"×",Font::Body,0xd1cbc1);
            c.text(491,y+46,l(eng,fr).chars(),Font::Caption,762,IVORY);
        }
        for (r,title) in [(CONTROLS,l("Quick settings","Réglages rapides")),(CLEAR,l("Clear all","Tout effacer"))] {
            c.dock_shape(r,16,SURFACE,EDGE);
            c.centered(r.x+r.w/2,r.y+22,title,Font::Caption,if r.x==CLEAR.x && n>0{APRICOT}else{IVORY});
        }
    }
}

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
        let dy = (super::ui_height() - 480) as i32;
        let dx = (super::ui_width() - 800) as i32;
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

    pub fn click(&mut self, x: i32, y: i32, feed: &mut Feed) -> Action {
        let dx = (super::ui_width() - 800) as i32;
        let bottom_y = y - (super::ui_height() - 480) as i32;
        if APPS.contains(x, bottom_y) {
            self.apps();
            return Action::None;
        }
        if QUICK.contains(x - dx, bottom_y) {
            feed.controls=false;
            feed.unread=false;
            feed.offset=0;
            *self = if *self == Self::Quick {
                Self::None
            } else {
                Self::Quick
            };
            return Action::None;
        }
        if *self == Self::Quick && QUICK_PANEL.contains(x - dx, bottom_y) {
            let (x, y) = (x - dx, bottom_y);
            if !feed.controls {
                let row_y=y-feed.inset() as i32;
                if row_y<34 || CLOSE.contains(x,row_y){*self=Self::None;}
                else if CONTROLS.contains(x,y){feed.controls=true;}
                else if CLEAR.contains(x,y){feed.entries.clear();feed.offset=0;}
                else if (744..772).contains(&x) && (86..362).contains(&row_y) && (row_y-86)%69<34{
                    let idx=feed.offset+((row_y-86)/69) as usize;
                    if idx<feed.entries.len(){
                        feed.entries.remove(idx);
                        feed.offset=feed.offset.min(feed.entries.len().saturating_sub(4));
                    }
                }
                return Action::None;
            }
            if Rect::new(442,46,86,36).contains(x,y){feed.controls=false;return Action::None;}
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
            if MUSIC.contains(x,y){return Action::Sona;}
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

const MUSIC:Rect=Rect::new(544,211,124,28);

fn quick_row(i: usize) -> Rect {
    Rect::new(542, 248 + i * 39, 232, 34)
}
fn tile(i: usize) -> Rect {
    Rect::new(130 + i % 4 * 137, 247 + i / 4 * 78, 128, 70)
}

pub(crate) fn space_hit(x:i32,y:i32)->Option<u8>{
    Rect::new(98,super::ui_height()-46,60,30).contains(x,y).then(|| ((x-98)/20) as u8)
}

impl super::View {
    pub(crate) fn prepare_space(&mut self,space:u8){
        if self.space!=space{
            self.space=space;
            self.page=None;
        }
    }
}
impl Canvas {
    pub(super) fn home(&self, en: bool, overlay: Overlay, layout: &str, full_bin: bool,space:u8,feed:&Feed) {
        self.home_docks(en, overlay, layout, full_bin, true, true,space,feed);
    }

    pub(super) fn home_docks(
        &self,
        en: bool,
        overlay: Overlay,
        layout: &str,
        full_bin: bool,
        apps: bool,
        system: bool,
        space:u8,
        feed:&Feed,
    ) {
        let l = |e, f| if en { e } else { f };
        let glass = 0xfafaf8;
        if apps {
            let c = self.translated(0, super::ui_height() - 480);
            let open = overlay == Overlay::Apps;
            let glyph = if open { BAR } else { APRICOT };
            let (face, edge) = if open { (APRICOT, APRICOT) } else { (BAR, EDGE) };
            c.dock_shape(APPS, 18, face, edge);
            for j in 0..2 {
                for i in 0..2 {
                    c.dock_shape(
                        Rect::new(22 + i * 8, 443 + j * 8, 6, 6),
                        2,
                        glyph,
                        glyph,
                    );
                }
            }
            c.label(43, 455, "Apps", Font::Caption, if open { BAR } else { IVORY });
            c.dock_shape(Rect::new(98,434,60,30),15,BAR,EDGE);
            for i in 0..3{
                let active=i==space as usize;
                let w=if active{14}else{6};
                let color=if active{APRICOT}else{0xb5aea0};
                c.dock_shape(Rect::new(108+20*i-w/2,446,w,6),3,color,color);
            }
        }
        let ethernet = system && crate::net::observed_traffic().is_some();
        if system {
            let c = self.translated(super::ui_width() - 800, super::ui_height() - 480);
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
            if feed.unread { c.dock_shape(Rect::new(669,446,6,6),3,0xd37709,0xd37709); }
            // The tray only shows information the guest actually knows.
            let stamp =
                crate::desktop_clock::minute().map(|m| crate::desktop_clock::short_stamp(m, en));
            let (date, time) = stamp
                .as_deref()
                .and_then(|s| s.split_once("  "))
                .unwrap_or(("--/--", "--:--"));
            c.centered(698, 455, time, Font::Caption, INK);
            c.fill(Rect::new(726,443,1,14),0xd2d0cd);
            c.centered(755, 455, date, Font::Caption, MUTED);
        }
        match overlay {
            Overlay::None => {}
            Overlay::Apps if !apps => {}
            Overlay::Quick if !system => {}
            Overlay::Apps => {
                let c = self.translated((super::ui_width() - 800) / 2, super::ui_height() - 480);
                c.dock_shape(APPS_PANEL, 20, BASE, EDGE);
                c.label(138, 232, "Applications", Font::Heading, IVORY);
                c.dock_shape(MUSIC,14,APRICOT,APRICOT);
                c.dock_sprite(Page::Tasks,MUSIC.x+18,MUSIC.y+4,false,0,20,BAR);
                c.centered(MUSIC.x+74,MUSIC.y+19,"Sona",Font::Caption,BAR);
                for (i, (page, _)) in SHORTCUTS.iter().enumerate() {
                    let bounds = tile(i);
                    c.dock_shape(bounds, 14, SURFACE, SURFACE);
                    let center = bounds.x + bounds.w / 2;
                    c.dock_sprite(*page, center - 13, bounds.y + 10, full_bin, 0, 26, APRICOT);
                    c.centered(
                        center,
                        bounds.y + 57,
                        if *page == Page::Tasks {
                            l("Task manager", "Tâches")
                        } else {
                            super::shell::app_name(*page, en)
                        },
                        Font::Caption,
                        IVORY,
                    );
                }
            }
            Overlay::Quick => {
                let c = self.translated(super::ui_width() - 800, super::ui_height() - 480);
                if !feed.controls { feed.draw(&c,en);return; }
                c.dock_shape(QUICK_PANEL, 20, glass, WHITE);
                c.label(447,69,l("Back","Retour"),Font::Caption,INK);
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

    pub fn prepare_home(&mut self, overlay: Overlay, layout: &str, feed:&Feed) {
        if &self.feed != feed {
            self.feed.clone_from(feed);
            self.invalidate();
        }
        if self.home_overlay != overlay || self.home_layout != layout {
            self.home_overlay = overlay;
            self.home_layout = String::from(layout);
            self.invalidate();
        }
    }
}
