//! Text entry on the local-input profile. No text events are delivered to SSH or to the network shell.
use crate::uart;

#[path = "../../user/src/keymap.rs"]
mod keymap;
use keymap::{Keymap, Language, Layout, Modifiers, Output};

// Linux evdev key codes reported by virtio-input are distinct from HID page 7 usages.
#[cfg(feature = "local-input")]
fn usage(code: u16) -> Option<u8> {
    Some(match code {
        1 => 0x29,
        2..=11 => 30 + (code - 2) as u8,
        12..=15 => [45, 46, 42, 43][usize::from(code - 12)],
        16..=27 => [20, 26, 8, 21, 23, 28, 24, 12, 18, 19, 47, 48][usize::from(code - 16)],
        28 => 0x28,
        30..=41 => [4, 22, 7, 9, 10, 11, 13, 14, 15, 51, 52, 53][usize::from(code - 30)],
        43..=53 => [49, 29, 27, 6, 25, 5, 17, 16, 54, 55, 56][usize::from(code - 43)],
        42 => 0xe1,
        54 => 0xe5,
        57 => 0x2c,
        58..=64 => 0x39 + (code - 58) as u8,
        86 => 0x64,
        87 => 0x44, // F11
        29 | 97 => 0xe0,
        102 => 0x4a, // Home
        103 => 0x52,
        105 => 0x50,
        106 => 0x4f,
        108 => 0x51,
        107 => 0x4d, // End
        111 => 0x4c,
        96 => 0x58,
        100 => 0xe6,
        56 => 0xe2,
        125 | 126 => 0xe3,
        217 => 0xf0, // Consumer Search mapped by virtio-input.
        _ => return None,
    })
}

#[cfg(feature = "desktop")]
pub(crate) fn pointer_width() -> i32 { crate::desktop_view::ui_width() as i32 }
#[cfg(feature = "desktop")]
pub(crate) fn pointer_height() -> i32 { crate::desktop_view::ui_height() as i32 }
#[cfg(not(feature = "desktop"))]
pub(crate) fn pointer_width() -> i32 { 800 }
#[cfg(not(feature = "desktop"))]
pub(crate) fn pointer_height() -> i32 { 480 }

struct Pointer {
    x: i32,
    y: i32,
}

// Cocoa already supplies momentum events. Retain at most two extra rows
// after the immediate step, and never synthesize more distance on a timer.
#[cfg(feature = "desktop-session")]
#[derive(Default)]
struct Wheel {
    pending: i8,
    next: u64,
    held: u32,
}

#[cfg(feature = "desktop-session")]
impl Wheel {
    fn queue(&mut self, delta: i32) {
        if delta == 0 || self.held != 0 { return; }
        let delta = delta.clamp(-3, 3) as i8;
        if self.pending.signum() != delta.signum() {
            self.pending = 0;
        }
        let bound = if crate::sched::now_ticks() >= self.next { 3 } else { 2 };
        self.pending = (self.pending + delta).clamp(-bound, bound);
    }

    fn delay(&self) -> Option<u64> {
        (self.pending != 0).then(|| self.next.saturating_sub(crate::sched::now_ticks()))
    }

    fn cancel(&mut self) {
        self.pending = 0;
        self.next = 0;
    }
}

pub struct Console {
    lang: Language,
    keys: Keymap,
    // Separate left shift, right shift, AltGr for each physical keyboard.
    modifiers: [u8; 32],
    caps: bool,
    pointer: Pointer,
    // None for a timer-only update. Releases and free pointer motion can
    // keep using the captured scene. Presses, drags and scrolling cannot.
    #[cfg(feature="desktop-session")]
    passive_batch: Option<bool>,
    #[cfg(feature = "desktop-session")]
    wheel: Wheel,
    #[cfg(feature="desktop-session")]
    selection: Option<crate::desktop_view::selection::Selection>,
    #[cfg(any(feature = "desktop", feature = "pi4-bureau"))]
    view: crate::desktop_view::View,
    #[cfg(feature = "desktop-session")]
    session: alloc::boxed::Box<crate::desktop_session::Session>,
    #[cfg(feature = "desktop-session")]
    recovery_result: alloc::string::String,
    line: [u8; 256],
    len: usize,
}

impl Console {
    pub fn new() -> Self {
        #[cfg(feature = "local-input")]
        let lang = Self::native_language();
        #[cfg(not(feature = "local-input"))]
        let lang = Language::French;
        let mut result = Self {
            lang,
            #[cfg(feature="desktop-session")]
            selection: None,
            #[cfg(feature="desktop-session")]
            passive_batch: None,
            #[cfg(feature = "desktop-session")]
            wheel: Wheel::default(),
            keys: Keymap::new(Layout::French),
            modifiers: [0; 32],
            caps: false,
            pointer: if cfg!(any(feature = "desktop", feature = "pi4-bureau")) {
                Pointer { x: pointer_width()/2, y: pointer_height()/2 }
            } else {
                Pointer { x: 0, y: 0 }
            },
            #[cfg(any(feature = "desktop", feature = "pi4-bureau"))]
            view: crate::desktop_view::View::new(),
            #[cfg(feature = "desktop-session")]
            session: alloc::boxed::Box::new(crate::desktop_session::Session::new()),
            #[cfg(feature = "desktop-session")]
            recovery_result: alloc::string::String::new(),
            line: [0; 256],
            len: 0,
        };
        #[cfg(feature="desktop-session")]
        if let Some((_,profile))=result.session.profile() && profile.us {result.keys.set_layout(Layout::Us);}
        result.settings();
        #[cfg(feature = "desktop-session")]
        crate::desktop_view::boot_splash(3);
        #[cfg(any(feature = "desktop", feature = "pi4-bureau"))]
        result.redraw();
        result
    }

    #[cfg(feature = "local-input")]
    fn native_language() -> Language {
        match crate::locale::system() {
            crate::locale::Language::English => Language::English,
            crate::locale::Language::French => Language::French,
        }
    }

    fn label(&self, fr: &'static str, en: &'static str) -> &'static str {
        match self.lang {
            Language::French => fr,
            Language::English => en,
        }
    }

    fn layout_name(&self) -> &'static str {
        match self.keys.layout() {
            Layout::Us => "US QWERTY",
            Layout::UsInternational => "US International",
            Layout::French => "FR AZERTY",
        }
    }

    fn contents(&self) -> &str {
        core::str::from_utf8(&self.line[..self.len]).unwrap_or("")
    }

    fn settings(&self) {
        uart::locked(|| {
            uart::text(self.label(
                "Console locale | Langue : français | Clavier : ",
                "Local console | Language: English | Keyboard: ",
            ));
            uart::text(self.layout_name());
            uart::text(self.label(
                "\nF1 langue  F2 clavier  F3 position de la souris\n> ",
                "\nF1 language  F2 keyboard  F3 pointer position\n> ",
            ));
            uart::text(self.contents());
        });
    }

    #[cfg(any(feature = "desktop", feature = "pi4-bureau"))]
    fn redraw(&mut self) {
        #[cfg(feature = "desktop")]
        crate::virtio_gpu::begin_frame();
        #[cfg(feature="desktop-session")]
        let interrupted=self.view.finish_transition();
        #[cfg(feature="desktop-session")]
        if let Some(selection)=self.selection.as_mut() {
            if selection.draw(self.pointer.x as usize,self.pointer.y as usize) {crate::virtio_gpu::present();}
            return;
        }
        #[cfg(feature="desktop-session")]
        if let Some((true,profile))=self.session.profile(){
            self.lang=if profile.english{Language::English}else{Language::French};
            let layout=if profile.us{Layout::Us}else{Layout::French};
            if self.keys.layout()!=layout {self.keys.set_layout(layout);}
        }
        let english = self.lang == Language::English;
        let layout = self.layout_name();
        let text = core::str::from_utf8(&self.line[..self.len]).unwrap_or("");
        #[cfg(feature = "desktop-session")]
        if crate::boot_mode::menu() || crate::boot_mode::mode() == crate::boot_mode::TERMINAL {
            crate::desktop_view::recovery_screen(crate::boot_mode::menu(), text, &self.recovery_result);
        } else {
            self.session.draw(&mut self.view, english, layout, text, (self.pointer.x, self.pointer.y));
        }
        #[cfg(not(feature = "desktop-session"))]
        self.view
            .update(english, layout, text, (self.pointer.x, self.pointer.y));
        #[cfg(feature="desktop-session")]
        if interrupted {crate::virtio_gpu::begin_frame();}
        #[cfg(feature="desktop")]
        crate::virtio_gpu::present();
    }
    #[cfg(feature="desktop-session")]
    pub(crate) fn transition_tick(&mut self)->bool{
        if !self.view.in_transition() {return false}
        self.view.step_transition((self.pointer.x, self.pointer.y));
        true
    }

    /// The input task remains the sole writer. The operation calls back only as its work progresses.
    #[cfg(any(feature = "desktop", feature = "pi4-bureau"))]
    pub(crate) fn with_busy<R>(
        &mut self,
        now: fn() -> u64,
        ticks_per_frame: u64,
        operation: impl FnOnce(&mut dyn FnMut()) -> R,
    ) -> R {
        let start = now();
        let frame = ticks_per_frame.max(1);
        let mut phase = 0u8;
        self.view.set_busy(Some(phase));
        self.redraw();
        let outcome = operation(&mut || {
            let elapsed_frames = now().wrapping_sub(start) / frame;
            let next = (elapsed_frames as u8).wrapping_mul(10);
            if next != phase {
                phase = next;
                self.view.set_busy(Some(phase));
                self.redraw();
            }
        });
        self.view.set_busy(None);
        self.redraw();
        outcome
    }

    fn next_language(&mut self) {
        let next = match self.lang {
            Language::French => Language::English,
            Language::English => Language::French,
        };
        #[cfg(feature = "desktop")]
        {
            let language = match next {
                Language::English => crate::locale::Language::English,
                Language::French => crate::locale::Language::French,
            };
            let saved = self.with_busy(
                crate::arch::timer::counter,
                crate::arch::timer::frequency() / 60,
                |progress| crate::vfs::set_desktop_language(language, progress),
            );
            if saved.is_err() {
                uart::text(self.label(
                    "\nImpossible d’enregistrer la langue du système.\n> ",
                    "\nCannot save the system language.\n> ",
                ));
                return;
            }
        }
        self.lang = next;
        self.settings();
    }

    fn next_layout(&mut self) {
        let layout = match self.keys.layout() {
            Layout::French => Layout::Us,
            Layout::Us => Layout::UsInternational,
            Layout::UsInternational => Layout::French,
        };
        self.keys.set_layout(layout);
        self.settings();
    }

    fn text(&mut self, ch: char) {
        #[cfg(feature = "desktop-session")]
        if crate::boot_mode::mode() != crate::boot_mode::TERMINAL && self.session.text(ch) { return; }
        let mut buf = [0; 4];
        let bytes = ch.encode_utf8(&mut buf);
        if self.len + bytes.len() <= self.line.len() {
            self.line[self.len..self.len + bytes.len()].copy_from_slice(bytes.as_bytes());
            self.len += bytes.len();
            uart::text(bytes);
        }
    }

    fn erase(&mut self) {
        #[cfg(feature = "desktop-session")]
        if crate::boot_mode::mode() != crate::boot_mode::TERMINAL && self.session.backspace() { return; }
        if let Some((index, _)) = core::str::from_utf8(&self.line[..self.len])
            .ok()
            .and_then(|s| s.char_indices().next_back())
        {
            self.len = index;
            uart::text("\x08 \x08");
        }
    }

    fn submit(&mut self) {
        #[cfg(feature = "desktop-session")]
        if crate::boot_mode::mode() == crate::boot_mode::TERMINAL {
            self.recovery_result = crate::boot_mode::diagnostic(self.contents());
            uart::text("\n");
            uart::text(&self.recovery_result);
            uart::text("\n> ");
            self.len = 0;
            return;
        }
        #[cfg(feature = "desktop-session")]
        if self.session.enter(self.lang == Language::English) { return; }
        uart::locked(|| {
            uart::text(self.label("\nTexte saisi : ", "\nText entered: "));
            uart::text(core::str::from_utf8(&self.line[..self.len]).unwrap_or(""));
            uart::text("\n> ");
        });
        self.len = 0;
    }

    fn move_pointer(&mut self, dx: i32, dy: i32) {
        self.pointer.x = self.pointer.x.saturating_add(dx);
        self.pointer.y = self.pointer.y.saturating_add(dy);
        #[cfg(any(feature = "desktop", feature = "pi4-bureau"))]
        {
            self.pointer.x = self.pointer.x.clamp(0, pointer_width() - 1);
            self.pointer.y = self.pointer.y.clamp(0, pointer_height() - 1);
        }
    }

    fn click(&mut self) {
        #[cfg(feature = "desktop-session")]
        if crate::boot_mode::menu() || crate::boot_mode::mode() == crate::boot_mode::TERMINAL { return; }
        #[cfg(feature = "desktop-session")]
        {
            use crate::desktop_view::Action;
            match self.session.click(self.pointer.x, self.pointer.y, self.lang == Language::English) {
                Action::Language => self.next_language(),
                Action::Layout => self.next_layout(),
                _ => {}
            }
        }
        #[cfg(not(feature = "desktop-session"))]
        uart::text(self.label("\nClic gauche\n> ", "\nLeft click\n> "));
        #[cfg(all(not(feature = "desktop-session"), any(feature = "desktop", feature = "pi4-bureau")))]
        match crate::desktop_view::click(self.pointer.x, self.pointer.y) {
            Some(crate::desktop_view::Action::Language) => self.next_language(),
            Some(crate::desktop_view::Action::Layout) => self.next_layout(),
            _ => {}
        }
    }

    fn key(&mut self, device: usize, usage: u8, value: i32) {
        #[cfg(feature = "desktop-session")]
        if value == 1 && crate::boot_mode::key(usage) { return; }
        let modifier = match usage {
            0xe1 => 1,
            0xe5 => 2,
            0xe6 => 4,
            0xe2 => 16,
            0xe3 => 32,
            0xe0 => 8,
            _ => 0,
        };
        if modifier != 0 {
            if value == 0 {
                self.modifiers[device] &= !modifier;
            } else {
                self.modifiers[device] |= modifier;
            }
            return;
        }
        if value == 0 || value == 2 && usage == 0x44 {
            return;
        }
        #[cfg(feature = "desktop-session")]
        {
            let mods = self.modifiers.iter().fold(0, |a, b| a | b);
            if self.selection.is_some() {
                if value==1 && usage==0x29 {
                    self.selection=None;
                    self.view.invalidate();
                }
                return;
            }
            if value==1 && usage==0x21 && matches!(mods & !3,32 | 8) && mods & 3 != 0 && self.session.unlocked() {
                self.session.pointer_release();
                self.selection=crate::desktop_view::selection::Selection::begin(&mut self.view);
                if self.selection.is_some() {uart::text("IVOS_CAPTURE_SELECT\n");}
                else {self.session.capture_result(Err(crate::sysabi::ENOMEM));}
                return;
            }
            // HID reports physical keys. AZERTY's A is at the QWERTY Q position.
            let shortcut = if self.keys.layout() == Layout::French && matches!(mods & !3, 8 | 32) {
                match usage { 0x14 => 0x04, 0x04 => 0x14, 0x1a => 0x1d, 0x1d => 0x1a, _ => usage }
            } else { usage };
            if crate::boot_mode::mode() != crate::boot_mode::TERMINAL && self.session.special(shortcut, mods, self.lang == Language::English) {
                self.keys.set_layout(self.keys.layout());
                return;
            }
        }
        match usage {
            0x39 if value == 1 => self.caps = !self.caps,
            0x3a if value == 1 => self.next_language(),
            0x3b if value == 1 => self.next_layout(),
            0x3c if value == 1 => {
                use core::fmt::Write;
                struct Serial;
                impl core::fmt::Write for Serial {
                    fn write_str(&mut self, s: &str) -> core::fmt::Result {
                        uart::text(s);
                        Ok(())
                    }
                }
                uart::locked(|| {
                    let _ = write!(
                        Serial,
                        "\n{} ({}, {})\n> ",
                        self.label("Souris", "Pointer"),
                        self.pointer.x,
                        self.pointer.y
                    );
                });
            }
            _ => {
                let modifiers = self.modifiers.iter().fold(0, |a, b| a | b);
                match self.keys.press(
                    usage,
                    Modifiers {
                        shift: modifiers & 3 != 0,
                        alt_gr: modifiers & 4 != 0,
                        caps_lock: self.caps,
                    },
                ) {
                    Output::None => {}
                    Output::Text(c) => self.text(c),
                    Output::Pair(a, b) => {
                        self.text(a);
                        self.text(b);
                    }
                    Output::Backspace => self.erase(),
                    Output::Enter => self.submit(),
                }
            }
        }
    }

    #[cfg(feature = "desktop-session")]
    pub(crate) fn chrome_animating(&self) -> bool { self.wheel.delay() == Some(0) || self.view.in_transition() || self.view.transition_hover_due() || self.session.greeting_delay()==Some(0) || self.session.media_delay()==Some(0) || self.session.unlocked() && self.view.wallpaper_delay()==Some(0) || self.view.dock_frame_due() || self.session.drop_animating() || self.session.shows_windows() && self.view.chrome_animating() }

    #[cfg(feature = "desktop-session")]
    pub(crate) fn dock_delay(&self) -> Option<u64> { self.view.dock_delay().into_iter().chain(self.wheel.delay()).chain(self.session.media_delay()).chain(self.session.greeting_delay()).chain(self.view.wallpaper_delay().filter(|_|self.session.unlocked())).min() }

    #[cfg(feature = "desktop-session")]
    pub(crate) fn command_running(&self) -> bool { self.session.command_running() }

    #[cfg(feature = "desktop-session")]
    pub(crate) fn poll_command(&mut self) -> bool { self.session.poll_command() }

    #[cfg(feature = "desktop-session")]
    pub(crate) fn monitor_is_open(&self) -> bool {
        self.session.monitor_is_open() || self.session.settings_sampling()
    }

    #[cfg(feature = "desktop-session")]
    pub(crate) fn sample_monitor(&mut self) -> bool {
        self.session.sample_monitor(&mut self.view, self.lang == Language::English)
    }

    #[cfg(feature = "desktop-session")]
    pub(crate) fn swipe_space(&mut self, right: bool) {
        if self.selection.is_none() && self.session.unlocked() && !crate::boot_mode::menu()
            && crate::boot_mode::mode() != crate::boot_mode::TERMINAL {
            self.passive_batch = Some(false);
            self.session.switch_space(right);
        }
    }

    /// Present the final state of all complete reports in this worker pass.
    #[cfg(feature = "desktop")]
    pub(crate) fn present_input(&mut self) {
        // A free pointer moves independently of the transition. Process real
        // scene changes through redraw(), including pending wheel steps.
        #[cfg(feature="desktop-session")]
        if self.passive_batch.take() == Some(true) && self.session.unlocked()
            && self.selection.is_none() && self.wheel.pending == 0 && self.transition_tick() {
            return;
        }
        #[cfg(feature = "desktop-session")]
        if self.wheel.delay() == Some(0) {
            let step = self.wheel.pending.signum();
            if self.session.scroll(self.pointer.x, self.pointer.y, step < 0) {
                self.wheel.pending -= step;
                self.wheel.next = crate::sched::now_ticks().saturating_add(3);
            } else {
                self.wheel.cancel();
            }
        }
        self.lang = Self::native_language();
        #[cfg(feature = "desktop-session")]
        if self.selection.is_none() {self.session.pointer_motion(self.pointer.x,self.pointer.y);}
        self.redraw();
    }

    #[cfg(feature = "local-input")]
    pub fn event(&mut self, device: usize, kind: u16, code: u16, value: i32) {
        #[cfg(feature="desktop-session")]
        {
            let passive = match (kind, code) {
                (2, 0 | 1) => self.wheel.held == 0 || value == 0,
                (3, 0) => self.wheel.held == 0 || value == self.pointer.x,
                (3, 1) => self.wheel.held == 0 || value == self.pointer.y,
                (1, _) | (2, _) => value == 0,
                _ => false,
            };
            // A single active event wins, including in multi-device batches.
            *self.passive_batch.get_or_insert(true) &= passive;
        }
        match (kind, code) {
            (2, 0) => self.move_pointer(value, 0),
            (2, 1) => self.move_pointer(0, value),
            #[cfg(feature = "desktop-session")]
            (2, 8) if self.selection.is_none() && !crate::boot_mode::menu()
                && crate::boot_mode::mode() != crate::boot_mode::TERMINAL => {
                self.wheel.queue(value); // EV_REL / REL_WHEEL, positive is up
            }
            (3, 0) => self.pointer.x = value,
            (3, 1) => self.pointer.y = value,
            (1, _) if (0..=2).contains(&value) && device < self.modifiers.len() => {
                #[cfg(feature = "desktop-session")]
                {
                    if value != 0 { self.wheel.cancel(); }
                    if code == 272 {
                        if value == 0 { self.wheel.held &= !(1 << device); }
                        else { self.wheel.held |= 1 << device; }
                    }
                }
                #[cfg(feature = "desktop")]
                {
                    self.lang = Self::native_language();
                }
                #[cfg(feature = "desktop-session")]
                if self.selection.is_some() && matches!(code,272..=274) {
                    let (x,y)=(self.pointer.x as usize,self.pointer.y as usize);
                    if code==272 && value==1 {self.selection.as_mut().unwrap().press(x,y);}
                    if code==272 && value==0 {
                        let result=self.selection.take().unwrap().finish(x,y);
                        self.view.invalidate();
                        if let Some(r)=result {
                            uart::text(if r.is_ok() {"IVOS_CAPTURE_SAVED\n"} else {"IVOS_CAPTURE_FAILED\n"});
                            self.session.capture_result(r);
                        }
                    }
                    return;
                }
                #[cfg(feature="desktop-session")]
                if code == 272 && value == 0 {
                    self.session.pointer_motion(self.pointer.x,self.pointer.y);
                    self.session.pointer_release();
                }
                if code == 272 && value == 1 {
                    self.click();
                } else if code == 273 && value == 1 {
                    #[cfg(feature = "desktop-session")]
                    self.session.context_click(self.pointer.x, self.pointer.y);
                } else if let Some(usage) = usage(code) {
                    self.key(device, usage, value);
                }
            }
            _ => {}
        }
    }

    #[cfg(feature="desktop-session")]
    pub fn pointer_sample(&mut self){
        if self.selection.is_none() {self.session.pointer_motion(self.pointer.x,self.pointer.y);}
    }

    #[cfg(feature = "local-input")]
    pub fn disconnect(&mut self, device: usize) {
        #[cfg(feature = "desktop-session")]
        {self.session.pointer_release(); if self.selection.take().is_some(){self.view.invalidate();self.redraw();}}
        if let Some(modifiers) = self.modifiers.get_mut(device) {
            #[cfg(feature = "desktop-session")]
            {
                self.wheel.cancel();
                self.wheel.held &= !(1 << device);
            }
            *modifiers = 0;
        }
    }

    #[cfg(feature = "pi4-bureau")]
    pub fn physical_key(&mut self, usage: u8, down: bool, usb_modifiers: u8) {
        // The boot report includes the entire modifier state, even when only one usage changed.
        self.modifiers[0] = u8::from(usb_modifiers & 0x02 != 0)
            | (u8::from(usb_modifiers & 0x20 != 0) << 1)
            | (u8::from(usb_modifiers & 0x40 != 0) << 2);
        self.key(0, usage, i32::from(down));
        self.redraw();
    }

    #[cfg(feature = "pi4-bureau")]
    pub fn physical_pointer(&mut self, dx: i32, dy: i32, left_pressed: bool) {
        self.move_pointer(dx, dy);
        if left_pressed {
            self.click();
        }
        self.redraw();
    }
}
