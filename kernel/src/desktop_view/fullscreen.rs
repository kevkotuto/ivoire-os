//! Native fullscreen layouts and their shared input rectangles.
use super::windows::App;
use super::{Canvas, Font, INK, PAPER, Rect, WHITE};

pub const FILE_ROWS: usize = super::file_browser::capacity(super::file_browser::full_area());
pub const TERMINAL_ROWS: usize = (super::HEIGHT - 51) / 28;
pub const PROCESS_ROWS: usize = (super::HEIGHT - 134) / 27;
pub const ROWS: usize = if FILE_ROWS > TERMINAL_ROWS {
    FILE_ROWS
} else {
    TERMINAL_ROWS
};
impl Canvas {
    pub(super) fn fullscreen_terminal(&self, rows: &[&str], query: &str, text_selected: bool) {
        self.fill(Rect::new(0, 0, super::WIDTH, super::HEIGHT), PAPER);
        for (i, line) in rows.iter().enumerate() {
            self.text(
                22,
                23 + 28 * i,
                line.chars(),
                Font::Body,
                super::WIDTH - 17,
                INK,
            );
        }
        self.rounded_control(
            Rect::new(12, super::HEIGHT - 47, super::WIDTH - 24, 36),
            super::BUTTON_EDGE,
            WHITE,
        );
        self.label(24, super::HEIGHT - 23, "›", Font::Body, super::BLUE);
        let visible = super::VisibleText::tail(query, super::WIDTH - 74, self);
        if text_selected {
            self.selection(44, super::HEIGHT - 23, visible.chars());
        }
        self.text(
            44,
            super::HEIGHT - 23,
            visible.chars(),
            Font::Body,
            super::WIDTH - 24,
            if text_selected { WHITE } else { INK },
        );
    }

    pub(super) fn full_layer(&self, app: App, pixels: &[u32]) {
        let mut src = app.source();
        let head = app.title_height();
        let stride = src.w * self.scale;
        src.h -= head;
        let dest = app.fitted_source(Rect::new(0, 0, super::WIDTH, super::HEIGHT), src);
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
