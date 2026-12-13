//! Native fullscreen layouts and their shared input rectangles.
use super::windows::App;
use super::{Canvas, Font, INK, PAPER, Rect, WHITE};

pub const FILE_ROWS: usize = super::file_browser::capacity(Rect::new(0,0,super::WIDTH,super::HEIGHT));
pub const TERMINAL_ROWS: usize = (super::HEIGHT - 51) / 28;
pub const PROCESS_ROWS: usize = (super::HEIGHT - 134) / 27;
pub const ROWS: usize = if FILE_ROWS > TERMINAL_ROWS {
    FILE_ROWS
} else {
    TERMINAL_ROWS
};
impl Canvas {
    pub(super) fn terminal_pane(&self, frame: Rect, rows: &[&str], query: &str, caret: usize, selected: bool, _en: bool, title:&str) {
        let (w,h) = (frame.w,frame.h);
        self.fill(Rect::new(0,0,w,38),super::file_browser::BAR);
        self.fill(Rect::new(0,38,w,h-38),0x201e1c);
        self.transcript(w,65,26,rows,query,caret,selected,title);
    }

    fn transcript(&self,w:usize,top:usize,pitch:usize,rows:&[&str],query:&str,caret:usize,selected:bool,prompt:&str) {
        for (i,line) in rows.iter().enumerate() {
            let y=top+i*pitch;
            let (prefix,text)=line.split_once(" % ").filter(|(p,_)|p.contains("@ivOS ")).map_or(("",*line),|(p,t)|(&line[..p.len()+3],t));
            let x=self.text(16,y,prefix.chars(),Font::Body,w-15,0xffba42);
            self.text(x,y,text.chars(),Font::Body,w-15,WHITE);
        }
        if prompt.is_empty(){return;}
        let y=top+rows.len()*pitch;
        let x=self.text(16,y,prompt.chars(),Font::Body,w-15,0xffba42);
        let x=if x+110>w {
            self.fill(Rect::new(16,y-19,w-30,24),0x201e1c);
            self.text(16,y,"% ".chars(),Font::Body,w-15,0xffba42)
        }else{x};
        self.terminal_line(x,y,w-16,query,caret,selected,WHITE,0xffba42);
    }

    pub(super) fn fullscreen_terminal(&self, rows: &[&str], query: &str, caret: usize, text_selected: bool,prompt:&str) {
        let w=super::ui_width();
        self.fill(Rect::new(0,0,w,super::ui_height()),0x201e1c);
        self.transcript(w,23,28,rows,query,caret,text_selected,prompt);
    }

    pub(super) fn full_layer(&self, app: App, pixels: &[u32]) {
        let mut src = app.source();
        let head = app.title_height();
        let stride = src.w * self.scale;
        src.h -= head;
        let dest = app.fitted_source(Rect::new(0, 0, super::ui_width(), super::ui_height()), src);
        for y in 0..dest.h * self.scale {
            let row = (head * self.scale + y * src.h / dest.h) * stride;
            for x in 0..dest.w * self.scale {
                self.set(
                    dest.x * self.scale + x,
                    dest.y * self.scale + y,
                    pixels[row + x * src.w / dest.w],
                );
            }
        }
    }
}
