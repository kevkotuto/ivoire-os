//! Desktop display preferences. The VM has one virtual monitor, independent
//! of the refresh rate or DPI of the host window.
use super::{Canvas, Font, INK, MUTED, Rect, WHITE, blend};
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering::Relaxed};

const FILE: &[u8] = b"desktop.display";
static ZOOM: AtomicU8 = AtomicU8::new(0);
static SPACE: AtomicUsize = AtomicUsize::new(super::WIDTH);
static THEME: AtomicU8 = AtomicU8::new(0);
static LIVE: AtomicU8 = AtomicU8::new(0);
static OUTPUT: AtomicU8 = AtomicU8::new(0);
const MODES:[usize;3] = [2400,2000,1600];
pub(crate) fn workspace() -> usize { SPACE.load(Relaxed) }
pub(crate) fn enter(open:bool) {
    let w = if open && adjustable() { MODES[ZOOM.load(Relaxed) as usize]/2 } else { super::WIDTH };
    SPACE.store(w,Relaxed);
}
fn adjustable() -> bool { cfg!(feature="desktop-3x") && crate::virtio_gpu::active() }
pub(crate) fn load() {
    if let Ok(bytes) = crate::vfs::desktop_preference(FILE)
        && let [1,theme @ 0..=3,live @ 0..=1,zoom @ 0..=2,mode @ 0..=2] = bytes[..] {
        THEME.store(theme,Relaxed);
        LIVE.store(live,Relaxed);
        ZOOM.store(zoom,Relaxed);
        OUTPUT.store(mode,Relaxed);
    }
}
pub(crate) fn output() -> usize { MODES[OUTPUT.load(Relaxed) as usize] }
pub(crate) fn needs_scaler() -> bool { OUTPUT.load(Relaxed)!=0 || ZOOM.load(Relaxed)!=0 }
pub(super) fn theme() -> usize { THEME.load(Relaxed) as usize }
pub(crate) fn animated() -> bool { LIVE.load(Relaxed)!=0 }

#[derive(Clone,Copy)]
pub(super) struct Preferences { zoom:u8, output:u8, error:bool }
impl Preferences {
    pub(super) fn current() -> Self {
        Self {zoom:ZOOM.load(Relaxed),output:OUTPUT.load(Relaxed),error:false}
    }
    pub(super) fn click(&mut self,x:usize,y:usize) {
        let (mut theme,mut live,mut next) = (theme() as u8, LIVE.load(Relaxed),*self);
        match y {
            0..=51 => theme = (x*4/402).min(3) as u8,
            54..=84 => live ^= 1,
            89..=119 if adjustable() && x>=123 => next.zoom = ((x-123)/93).min(2) as u8,
            124..=154 if adjustable() && x>=123 => next.output = ((x-123)/93).min(2) as u8,
            _ => return,
        }
        if crate::vfs::set_desktop_preference(FILE,&[1,theme,live,next.zoom,next.output]).is_err() {
            self.error=true;
            return;
        }
        THEME.store(theme,Relaxed);
        LIVE.store(live,Relaxed);
        next.error=false;
        *self=next;
        crate::uart::text("DESKTOP_DISPLAY_SAVED\n");
    }
}

pub(super) const COLORS:[[u32;6];4]=[
    [0xe2e6ed,0xffdcc8,0xd2e8de,0xdee2f0,0xf4ecdd,0xe2dbef],
    [0x331a56,0xf88073,0xffdaa0,0xb34576,0xffa1c3,0x7e366f],
    [0x09394a,0x17a38f,0x94fbd1,0x06617b,0x99e3e2,0x168871],
    [0x10152f,0x444391,0xb798ff,0x242365,0x70bfff,0x292868],
];
impl Canvas {
    pub(super) fn display_panel(&self, r:Rect, prefs:Preferences,en:bool) {
        let (x,y)=(r.x,r.y);
        let w=r.w;
        let l=|a,b|if en {a}else{b};
        let names=[l("Pearl","Perle"),"Aurore","Forêt","Minuit"];
        for (i,c) in COLORS.iter().enumerate() {
            let tile=Rect::new(x+i*w/4,y,w/4-5,48);
            self.dock_shape(tile,10,c[0],if i==theme(){0x30bdf4}else{c[1]});
            for j in 0..15 {
                self.fill(Rect::new(tile.x+5,y+3+j,tile.w-10,1),blend(c[0],c[1],j as u32*17));
            }
            self.centered(tile.x+tile.w/2,y+37,names[i],Font::Caption,if i==0{INK}else{WHITE});
            if i==theme() { self.fill(Rect::new(tile.x+10,y+49,tile.w-20,2),0x1588ce); }
        }
        self.label(x+3,y+75,l("Live wallpaper","Fond animé"),Font::Caption,INK);
        let live=animated();
        self.dock_shape(Rect::new(x+w-49,y+58,42,23),11,if live{0x355f49}else{0x879bad},0x7d9bae);
        self.dock_shape(Rect::new(x+w-if live{28}else{46},y+61,17,17),8,WHITE,WHITE);
        let start=x+w*123/402;
        let step=(x+w-start)/3;
        for (j,(title,options,chosen)) in [
            (l("Interface","Interface"),["100 %","120 %","150 %"],prefs.zoom),
            (l("Resolution","Résolution"),["2400x1440","2000x1200","1600x960"],prefs.output)
        ].into_iter().enumerate() {
            let top=y+89+j*35;
            self.label(x+3,top+21,title,Font::Caption,INK);
            if !adjustable() {
                let size = if self.scale==1 {"800 x 480"}else if super::WIDTH==1200 {"2400 x 1440"}else{"1600 x 960"};
                self.label(start,top+21,if j==0 {l("Fixed profile","Profil fixe")}else{size},Font::Caption,MUTED);
                continue;
            }
            for (i,option) in options.into_iter().enumerate() {
                let selected=i==chosen as usize;
                let box_x=start+step*i;
                self.dock_shape(Rect::new(box_x,top,step-4,30),8,if selected{0x355f49}else{WHITE},0xb9d9e8);
                self.centered(box_x+step/2-2,top+20,option,Font::Caption,if selected{WHITE}else{INK});
            }
        }
        let note=if prefs.error {l("Could not save","Échec de l’enregistrement")}
            else if adjustable() && (prefs.zoom!=ZOOM.load(Relaxed)||prefs.output!=OUTPUT.load(Relaxed)) {
                l("Restart the VM to apply","Relancez la VM pour appliquer")
            } else if crate::virtio_gpu::active() {l("VirtIO 2D   ·   Host refresh rate","VirtIO 2D   ·   Fréquence gérée par l’hôte")}
            else {"RAM framebuffer"};
        self.text(x+3,y+177,note.chars(),Font::Caption,x+w,MUTED);
    }
}


pub(super) struct Backdrop {
    image: alloc::vec::Vec<u32>,
    pub(super) theme: usize,
    last: u64,
}
impl Backdrop {
    pub(super) const fn new() -> Self {
        Self { image: alloc::vec::Vec::new(),theme:usize::MAX,last:0 }
    }

    // Cache only a clean wallpaper, never a composited screen or an input field.
    pub(super) fn draw(&mut self,c:&Canvas) {
        let w=super::ui_width()*c.scale;
        let h=super::ui_height()*c.scale;
        if self.theme!=theme() || self.image.len()!=w*h {
            self.image.clear();
            if self.image.try_reserve_exact(w*h).is_err() { c.wallpaper(); return; }
            self.theme=theme();
            // Interpolate small horizontal spans in the smooth wallpaper.
            for y in 0..h {
                let mut left=super::wallpaper_sample(0,y,c.scale);
                for x in (0..w).step_by(8) {
                    let right=super::wallpaper_sample(x+8,y,c.scale);
                    for i in 0..8 {self.image.push(blend(left,right,i*32));}
                    left=right;
                }
            }
        }
        c.native_full_layer(&self.image);

    }

    pub(super) fn delay(&self) -> u64 {
        (self.last + 5).saturating_sub(crate::sched::now_ticks())
    }

    // Send a small band, rather than redrawing the wallpaper at every tick.
    pub(super) fn wave(&mut self,c:&Canvas) -> Rect {
        let w=super::ui_width()*c.scale;
        let h=super::ui_height()*c.scale;
        let now=crate::sched::now_ticks();
        self.last=now;
        let y0=h*5/8;
        let rows=38*c.scale;
        let rect=Rect::new(0,y0,w,rows);
        if self.image.len()!=w*h { return rect; }
        // Light travels along two crossing, shallow swells.
        let swell=|p:usize| {
            let a=(p%1024) as i32-512;
            let t=512-a.abs();
            t*t*(1536-2*t)/262144
        };
        for x in 0..w {
            let u=x*1024/w;
            let crest=swell(u+now as usize/2);
            let other=swell(u*2+now as usize/3+307);
            let center=(5+(crest*20+other*6)/512)*c.scale as i32;
            let strength=(swell(u+now as usize+410)*85/512) as u32;
            for j in 0..rows {
                let d=(j as i32-center).unsigned_abs()/c.scale as u32;
                let alpha=strength*6u32.saturating_sub(d)/6;
                let original=self.image[(y0+j)*w+x];
                c.set(x,y0+j,if alpha==0 {original}else{blend(original,0xe0ffff,alpha)});
            }
        }
        rect
    }
}
impl super::View {
    pub(crate) fn wallpaper_delay(&self) -> Option<u64> {
        (animated() && self.page==Some(super::Page::Desktop)
            && self.home_overlay==super::home::Overlay::None && self.menu.is_none())
            .then(||self.backdrop.delay())
    }
}
