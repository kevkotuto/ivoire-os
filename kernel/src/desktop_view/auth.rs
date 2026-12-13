//! Credential form and early boot view for the local desktop.
use super::{
    BLUE, BUTTON_EDGE, Canvas, CursorBacking, Font, HEIGHT, INK, MUTED, PAPER, Placement, Rect,
    Shape, VisibleText, WHITE, WIDTH, WINDOW_EDGE, wallpaper_color,
};
use crate::desktop_auth::{Error, Mode};
const SWITCH: Rect = Rect::new(CENTER - 112, LOGIN_TOP + 144, 224, 25);

const WIDE: bool = WIDTH > 800;
const CENTER: usize = WIDTH / 2;
const SW: usize = if WIDE { 664 } else { 570 };
const SH: usize = if WIDE { 476 } else { 398 };
const TOP: usize = (HEIGHT - SH) / 2;
const LEFT: usize = CENTER - SW / 2;
const SETUP_CARD: Rect = Rect::new(LEFT, TOP, SW, SH);
const MID: usize = HEIGHT / 2;
const FORM_WIDTH: usize = 340;
const RIGHT: usize = CENTER + 170;
const NEXT: Rect = Rect::new(LEFT + SW - 70, TOP + SH - 62, 42, 42);
const PREV: Rect = Rect::new(LEFT + 28, TOP + SH - 62, 42, 42);
const INPUT: Rect = Rect::new(CENTER - 170, MID + 4, 340, 48);
const ACCENT: u32 = 0x355f49;
fn option(i: usize) -> Rect {
    Rect::new(CENTER - 146, MID - 14 + i * 49, 292, 43)
}
fn portrait(i: usize) -> Rect {
    Rect::new(CENTER - 228 + i * 78, MID + 4, 66, 66)
}
const LOGIN_TOP: usize = if WIDE { HEIGHT / 2 - 18 } else { 269 };
const LOGIN_CARD: Rect = Rect::new(CENTER - 185, LOGIN_TOP, 370, 199);
const LOGIN_ROW: usize = LOGIN_TOP + 99;
const LOGIN_FIELD: Rect = Rect::new(CENTER - 112, LOGIN_ROW, 224, 40);
const LOGIN_BUTTON: Rect = Rect::new(LOGIN_FIELD.x + LOGIN_FIELD.w - 36, LOGIN_ROW + 4, 32, 32);
const STATUS_CARD: Rect = Rect::new(CENTER - 186, (HEIGHT - 164) / 2 - 2, 372, 164);
const ERROR: u32 = 0xa02a33;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    Setup,
    Login,
    Unavailable,
    Corrupt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Language,
    Keyboard,
    Username,
    Password,
    Confirmation,
    Pin,
    ConfirmPin,
    Avatar,
    Finish,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    None,
    WrongPassword,
    PasswordsDiffer,
    PinsDiffer,
    Preparing,
    Verifying,
    Error(Error),
}

impl Message {
    fn label(self, english: bool) -> (&'static str, u32) {
        let text = match self {
            Self::None => return ("", MUTED),
            Self::Preparing => {
                return (
                    local(english, "Creating account…", "Création du compte…"),
                    MUTED,
                );
            }
            Self::Verifying => {
                return (local(english, "Checking…", "Vérification…"), MUTED);
            }
            Self::WrongPassword => local(
                english,
                "Check your credentials.",
                "Vérifiez vos identifiants.",
            ),
            Self::PinsDiffer => local(english, "PINs do not match.", "Les codes PIN diffèrent."),
            Self::Error(Error::InvalidPin) => {
                local(english, "Use 6 to 12 digits.", "Utilisez 6 à 12 chiffres.")
            }
            Self::PasswordsDiffer => local(
                english,
                "Passwords do not match.",
                "Les mots de passe diffèrent.",
            ),
            Self::Error(Error::InvalidUsername) => local(
                english,
                "Use A-Z, 0-9, dot, - or _.",
                "Utilisez A-Z, 0-9, point, - ou _.",
            ),
            Self::Error(Error::InvalidPassword) => local(
                english,
                "Use at least 12 characters.",
                "Utilisez au moins 12 caractères.",
            ),
            Self::Error(Error::EntropyUnavailable) => local(
                english,
                "Secure random source unavailable.",
                "Source aléatoire sécurisée indisponible.",
            ),
            Self::Error(Error::StorageUnavailable) => local(
                english,
                "Could not save the account.",
                "Impossible d’enregistrer le compte.",
            ),
            Self::Error(Error::AlreadyEnrolled) => local(
                english,
                "An account already exists.",
                "Un compte existe déjà.",
            ),
            Self::Error(Error::Corrupt) => local(
                english,
                "Account data is damaged.",
                "Les données du compte sont endommagées.",
            ),
        };
        (text, ERROR)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Switch,
    Focus,
    Choice(u8),
    Back,
    Submit,
}
pub fn click(screen: Screen, field: Field, mode: Mode, x: i32, y: i32) -> Option<Action> {
    match screen {
        Screen::Setup => {
            if NEXT.contains(x, y) {
                return Some(Action::Submit);
            }
            if field != Field::Language && PREV.contains(x, y) {
                return Some(Action::Back);
            }
            match field {
                Field::Language | Field::Keyboard => (0..2)
                    .find(|i| option(*i).contains(x, y))
                    .map(|i| Action::Choice(i as u8)),
                Field::Avatar => (0..6)
                    .find(|i| portrait(*i).contains(x, y))
                    .map(|i| Action::Choice(i as u8)),
                Field::Finish => None,
                _ => INPUT.contains(x, y).then_some(Action::Focus),
            }
        }
        Screen::Login if matches!(mode, Mode::Choice(_)) && SWITCH.contains(x, y) => {
            Some(Action::Switch)
        }
        Screen::Login if LOGIN_BUTTON.contains(x, y) => Some(Action::Submit),
        Screen::Login if LOGIN_FIELD.contains(x, y) => Some(Action::Focus),
        _ => None,
    }
}
pub struct State<'a> {
    pub mode: Mode,
    pub profile: crate::desktop_auth::Profile,
    pub screen: Screen,
    pub username: &'a str,
    pub password_len: usize,
    pub confirmation_len: usize,
    pub focused: Field,
    pub message: Message,
    pub busy: Option<u8>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Form {
    mode: Mode,
    profile: crate::desktop_auth::Profile,
    minute: Option<u64>,
    screen: Screen,
    english: bool,
    username: VisibleText,
    password_len: usize,
    confirmation_len: usize,
    focused: Field,
    message: Message,
    busy: bool,
}

pub struct View {
    intro: Option<u64>,
    due: u64,
    underlay: alloc::vec::Vec<u32>,
    base: usize,
    scale: usize,
    form: Option<Form>,
    pointer: Option<Placement>,
    backing: CursorBacking,
}

impl View {
    pub const fn new() -> Self {
        Self {
            intro: Some(0),
            due: 0,
            underlay: alloc::vec::Vec::new(),
            base: 0,
            scale: 0,
            form: None,
            pointer: None,
            backing: CursorBacking::EMPTY,
        }
    }

    // A single input task owns both the busy cursor and presentation.
    // Sample elapsed time during real work, never delay login to complete a turn.
    pub fn progress(&mut self) -> impl FnMut() + '_ {
        crate::virtio_gpu::begin_frame();
        crate::virtio_gpu::present();
        let start = super::performance::now_millis();
        let mut last = start;
        move || {
            let now = super::performance::now_millis();
            if now.saturating_sub(last) < 32 {
                return;
            }
            last = now;
            if let (Some(old), Some(canvas)) = (self.pointer, Canvas::current()) {
                let next = Placement {
                    shape: Shape::Busy((now.saturating_sub(start) / 3) as u8),
                    ..old
                };
                crate::virtio_gpu::begin_frame();
                self.backing.move_to(&canvas, old, next);
                self.pointer = Some(next);
                crate::virtio_gpu::present();
            }
        }
    }

    pub fn skip_greeting(&mut self) -> bool {
        self.intro.take().is_some()
    }
    pub fn greeting_delay(&self) -> Option<u64> {
        self.intro?;
        Some(
            self.due
                .saturating_sub(super::performance::now_millis())
                .div_ceil(10),
        )
    }
    fn greeting(&mut self, c: &Canvas) -> bool {
        let Some(start) = self.intro else {
            return false;
        };
        let mut now = super::performance::now_millis();
        if start == 0 {
            super::display::Backdrop::new().draw(c);
            let n = 560 * c.scale;
            self.underlay.resize(200 * c.scale * n, 0);
            for (y, row) in self.underlay.chunks_exact_mut(n).enumerate() {
                let idx = c
                    .index((CENTER - 280) * c.scale, (MID - 100) * c.scale + y)
                    .unwrap();
                // Current full screen, 560 columns and 200 rows fit at every supported scale.
                unsafe { core::ptr::copy_nonoverlapping(c.pixels.add(idx), row.as_mut_ptr(), n) }
            }
            now = super::performance::now_millis();
            self.intro = Some(now);
        }
        if now < self.due {
            return true;
        }
        let elapsed = now.saturating_sub(self.intro.unwrap());
        if elapsed >= 4200 {
            self.intro = None;
            return false;
        }
        let n = 560 * c.scale;
        for (y, row) in self.underlay.chunks_exact(n).enumerate() {
            let idx = c
                .index((CENTER - 280) * c.scale, (MID - 100) * c.scale + y)
                .unwrap();
            // Same full screen as the snapshot above. The scale is fixed during enrollment.
            unsafe { core::ptr::copy_nonoverlapping(row.as_ptr(), c.pixels.add(idx), n) }
        }
        c.greeting(
            elapsed >= 2200,
            ((if elapsed >= 2200 {
                elapsed - 2200
            } else {
                elapsed
            }) * 1000
                / 1560)
                .min(1000) as usize,
        );
        self.due = now + 32;
        true
    }
    pub fn update(&mut self, english: bool, state: State<'_>, pointer: (i32, i32)) {
        let Some(canvas) = Canvas::current() else {
            return;
        };
        if state.screen != Screen::Setup {
            self.intro = None;
        }
        if self.greeting(&canvas) {
            return;
        }
        let intro_drawn = !self.underlay.is_empty();
        if intro_drawn {
            self.underlay = alloc::vec::Vec::new();
        }
        let form = Form {
            mode: state.mode,
            profile: state.profile,
            minute: (state.screen == Screen::Login)
                .then(crate::desktop_clock::minute)
                .flatten(),
            screen: state.screen,
            english,
            username: VisibleText::tail(state.username, FORM_WIDTH - 28, &canvas),
            password_len: state.password_len,
            confirmation_len: state.confirmation_len,
            focused: state.focused,
            message: state.message,
            busy: state.busy.is_some(),
        };
        let shape = match state.busy {
            Some(phase) => Shape::Busy(phase),
            None => match click(form.screen, form.focused, form.mode, pointer.0, pointer.1) {
                Some(Action::Focus) => Shape::Text,
                Some(_) => Shape::Hand,
                None => Shape::Arrow,
            },
        };
        let placement = Some(Placement::at(pointer, shape));
        let new_surface = self.base != canvas.pixels.addr() || self.scale != canvas.scale;
        let new_screen = self.form.is_none_or(|old| old.screen != form.screen);
        if !new_surface && self.form == Some(form) {
            if self.pointer == placement {
                return;
            }
            if let (Some(old), Some(next)) = (self.pointer, placement) {
                self.backing.move_to(&canvas, old, next);
                self.pointer = placement;
                return;
            }
        }
        if new_surface || new_screen {
            // The wizard covers the entire 560 x 200 lettering region.
            if !intro_drawn {
                super::display::Backdrop::new().draw(&canvas);
            }
            self.base = canvas.pixels.addr();
            self.scale = canvas.scale;
        } else if let Some(old) = self.pointer {
            self.backing.restore(&canvas, old);
        }
        if form.screen == Screen::Login {
            if new_surface
                || new_screen
                || self
                    .form
                    .is_none_or(|old| old.minute != form.minute || old.english != english)
            {
                let top = if WIDE { LOGIN_TOP - 150 } else { 44 };
                canvas.restore_wallpaper(Rect::new(CENTER - 170, top, 340, 107));
                if let Some(minute) = form.minute {
                    let (time, date) = crate::desktop_clock::labels(minute, english);
                    canvas.centered(CENTER, top + 26, &date, Font::Body, super::wallpaper_ink());
                    canvas.centered(CENTER, top + 94, &time, Font::Clock, super::wallpaper_ink());
                }
            }
            login(&canvas, &form);
        } else {
            if form.screen == Screen::Setup
                && matches!(
                    form.focused,
                    Field::Username
                        | Field::Password
                        | Field::Confirmation
                        | Field::Pin
                        | Field::ConfirmPin
                )
                && !new_surface
                && self.form.is_some_and(|old| {
                    old.focused == form.focused
                        && old.message == form.message
                        && old.english == form.english
                })
            {
                canvas.fill(INPUT, 0xfbfaf7);
                input(&canvas, &form);
            } else {
                draw(&canvas, &form);
            }
        }
        self.form = Some(form);
        self.pointer = placement;
        if let Some(next) = placement {
            self.backing.draw(&canvas, next, |x, y| canvas.get(x, y));
        }
    }
}

fn local(english: bool, en: &'static str, fr: &'static str) -> &'static str {
    if english { en } else { fr }
}

fn login(canvas: &Canvas, form: &Form) {
    canvas.restore_wallpaper(LOGIN_CARD);
    canvas.avatar(CENTER - 26, LOGIN_TOP + 2, 52, form.profile.avatar);
    let width = form
        .username
        .chars()
        .map(|ch| Font::Body.atlas(canvas.scale).glyph(ch).advance)
        .sum::<usize>()
        .div_ceil(canvas.scale);
    // Pale lettering stays legible over both middle and lower wallpaper folds.
    canvas.dock_shape(
        Rect::new(CENTER - 10 - width / 2, LOGIN_TOP + 58, width + 20, 32),
        16,
        0x252727,
        0x454945,
    );
    canvas.text(
        CENTER - width / 2,
        LOGIN_TOP + 80,
        form.username.chars(),
        Font::Body,
        RIGHT,
        WHITE,
    );
    let field = LOGIN_FIELD;
    canvas.dock_shape(
        field,
        20,
        0xfffffe,
        if form.busy { BUTTON_EDGE } else { BLUE },
    );
    let mid = field.y + field.h / 2;
    // Balance the submit button with a lock. Keep both prompt and dots on the avatar axis.
    let lock = field.x + 20;
    canvas.dock_shape(Rect::new(lock - 5, mid - 9, 10, 13), 5, MUTED, MUTED);
    canvas.dock_shape(Rect::new(lock - 3, mid - 7, 6, 10), 3, 0xfffffe, 0xfffffe);
    canvas.dock_shape(Rect::new(lock - 7, mid - 2, 14, 11), 3, MUTED, MUTED);
    canvas.fill(Rect::new(lock - 1, mid + 2, 2, 4), WHITE);

    let caret = if form.password_len == 0 {
        let prompt = if form.focused == Field::Pin {
            "PIN"
        } else {
            local(form.english, "Password", "Mot de passe")
        };
        let width = prompt
            .chars()
            .map(|ch| Font::Caption.atlas(canvas.scale).glyph(ch).advance)
            .sum::<usize>()
            .div_ceil(canvas.scale);
        canvas.centered(CENTER, mid + 5, prompt, Font::Caption, MUTED);
        CENTER - width / 2 - 4
    } else {
        let n = form.password_len.min(16);
        let left = CENTER - n * 4;
        for i in 0..n {
            canvas.dock_shape(Rect::new(left + 2 + i * 8, mid - 2, 4, 4), 2, INK, INK);
        }
        CENTER + n * 4 + 2
    };
    if !form.busy {
        canvas.fill(Rect::new(caret, mid - 7, 1, 14), BLUE);
    }
    let button = LOGIN_BUTTON;
    let fill = if form.busy { MUTED } else { BLUE };
    canvas.dock_shape(button, 16, fill, fill);
    let cx = (button.x + 16) as i32;
    for (a, b) in [((-6, 0), (6, 0)), ((1, -5), (6, 0)), ((1, 5), (6, 0))] {
        canvas.tinted_stroke(cx, mid as i32, a, b, (0, 0), WHITE);
    }
    let en = form.english;
    let choice = matches!(form.mode, Mode::Choice(_));
    if choice {
        let label = if form.focused == Field::Pin {
            local(en, "Use password   ·   Tab", "Mot de passe   ·   Tab")
        } else {
            local(en, "Use PIN   ·   Tab", "Code PIN   ·   Tab")
        };
        canvas.dock_shape(SWITCH, 12, BLUE, BLUE);
        canvas.centered(CENTER, SWITCH.y + 17, label, Font::Caption, WHITE);
    }
    let mut notice = form.message.label(en).0;
    let mut color = if form.busy { MUTED } else { ERROR };
    if !form.busy {
        match form.mode {
            Mode::Upgrade if notice.is_empty() => {
                color = MUTED;
                notice = if form.focused == Field::Pin {
                    local(
                        en,
                        "Update 2/2 · Current PIN",
                        "Mise à jour 2/2 · PIN actuel",
                    )
                } else {
                    local(
                        en,
                        "Update 1/2 · Password",
                        "Mise à jour 1/2 · Mot de passe",
                    )
                };
            }
            Mode::Blocked if notice.is_empty() => {
                notice = local(
                    en,
                    "PIN locked · Use password",
                    "PIN bloqué · Mot de passe requis",
                )
            }
            Mode::Choice(left)
                if form.focused == Field::Pin && form.message == Message::WrongPassword =>
            {
                notice = match left {
                    1 => local(en, "PIN · One try left", "PIN · Dernier essai"),
                    2 => local(en, "PIN · 2 tries left", "PIN · 2 essais restants"),
                    3 => local(en, "PIN · 3 tries left", "PIN · 3 essais restants"),
                    _ => local(en, "PIN · 4 tries left", "PIN · 4 essais restants"),
                }
            }
            _ => {}
        }
    }
    let y = LOGIN_TOP + if choice { 171 } else { 148 };
    if !notice.is_empty() {
        canvas.dock_shape(Rect::new(CENTER - 148, y, 296, 28), 14, 0xfff8f3, 0xebdad1);
        canvas.centered(CENTER, y + 19, notice, Font::Caption, color);
    }
}

fn icon(c: &Canvas, field: Field, y: usize) {
    use Field::*;
    let x = CENTER;
    if field == Language {
        let s = c.scale as i32;
        for b in -31 * s..=31 * s {
            for a in -31 * s..=31 * s {
                let d = a * a + b * b;
                if d > (31 * s).pow(2) {
                    continue;
                }
                let line = d >= (29 * s).pow(2)
                    || (4 * a * a + b * b - (30 * s).pow(2)).abs() < 76 * s * s
                    || a.abs() < s
                    || b.abs() < s
                    || (b.abs() - 14 * s).abs() < s;
                if line {
                    c.set(
                        (x as i32 * s + a) as usize,
                        (y as i32 * s + b) as usize,
                        ACCENT,
                    );
                }
            }
        }
    } else if field == Keyboard {
        c.dock_shape(Rect::new(x - 43, y - 25, 86, 50), 8, ACCENT, ACCENT);
        for row in 0..3 {
            for i in 0..8 {
                c.fill(Rect::new(x - 35 + i * 9, y - 17 + row * 9, 6, 6), WHITE)
            }
        }
        c.fill(Rect::new(x - 21, y + 11, 42, 6), WHITE)
    } else if field == Username {
        c.dock_shape(Rect::new(x - 14, y - 31, 28, 28), 14, ACCENT, ACCENT);
        c.dock_shape(Rect::new(x - 28, y + 2, 56, 26), 12, ACCENT, ACCENT);
    } else {
        c.dock_shape(Rect::new(x - 17, y - 31, 34, 43), 17, ACCENT, ACCENT);
        c.dock_shape(Rect::new(x - 11, y - 25, 22, 36), 11, 0xfbfaf7, 0xfbfaf7);
        c.dock_shape(Rect::new(x - 25, y - 7, 50, 37), 9, ACCENT, ACCENT);
        c.dock_shape(Rect::new(x - 3, y + 5, 6, 13), 3, WHITE, WHITE);
    }
}
fn arrow(c: &Canvas, r: Rect, next: bool) {
    let (bg, ink) = if next {
        (ACCENT, WHITE)
    } else {
        (0xdceddf, 0x232522)
    };
    c.dock_shape(r, 21, bg, bg);
    c.fill(Rect::new(r.x + 12, r.y + 20, 18, 2), ink);
    for i in 0..9 {
        let x = r.x + if next { 20 + i } else { 20 - i };
        c.fill(Rect::new(x, r.y + 12 + i, 2, 2), ink);
        c.fill(Rect::new(x, r.y + 28 - i, 2, 2), ink);
    }
}
fn draw(c: &Canvas, f: &Form) {
    use Field::*;
    let l = |en, fr| local(f.english, en, fr);
    if f.screen != Screen::Setup {
        let r = STATUS_CARD;
        c.border(r, WINDOW_EDGE, PAPER);
        c.rounded_corners(r, 22, WINDOW_EDGE, [PAPER; 4], wallpaper_color);
        c.centered(
            CENTER,
            r.y + 74,
            if f.screen == Screen::Corrupt {
                l("Account damaged", "Compte endommagé")
            } else {
                l("Storage unavailable", "Stockage indisponible")
            },
            Font::Heading,
            INK,
        );
        c.centered(
            CENTER,
            r.y + 106,
            l(
                "Cannot read the local account.",
                "Impossible de lire le compte local.",
            ),
            Font::Body,
            MUTED,
        );
        return;
    }
    let field = f.focused;
    let (step, title, hint) = match field {
        Language => (
            0,
            l("Language", "Langue"),
            l(
                "Choose a language for ivOS.",
                "Choisissez la langue d’ivOS.",
            ),
        ),
        Keyboard => (
            1,
            l("Keyboard", "Clavier"),
            l(
                "Choose your keyboard layout.",
                "Choisissez la disposition des touches.",
            ),
        ),
        Username => (
            2,
            l("Account name", "Votre nom de compte"),
            l(
                "Letters, digits, dot, hyphen or underscore.",
                "Lettres sans accent, chiffres, point ou tiret.",
            ),
        ),
        Password => (
            3,
            l("Password", "Mot de passe"),
            l(
                "Use at least 12 characters.",
                "Utilisez au moins 12 caractères.",
            ),
        ),
        Confirmation => (
            3,
            l("Confirm your password", "Confirmez le mot de passe"),
            l(
                "Enter your password again.",
                "Saisissez votre mot de passe à nouveau.",
            ),
        ),
        Pin => (
            4,
            l("Add a PIN", "Ajouter un code PIN"),
            l(
                "6 to 12 digits instead of your password. Optional.",
                "6 à 12 chiffres à la place du mot de passe. Facultatif.",
            ),
        ),
        ConfirmPin => (
            4,
            l("Confirm your PIN", "Confirmez le code PIN"),
            l("Enter your PIN again.", "Saisissez votre code à nouveau."),
        ),
        Avatar => (
            5,
            l("Your avatar", "Votre avatar"),
            super::avatars::name(f.profile.avatar, f.english),
        ),
        Finish => (
            6,
            l("Welcome to ivOS", "Bienvenue sur ivOS"),
            if f.profile.us {
                "US QWERTY"
            } else {
                "FR AZERTY"
            },
        ),
    };
    c.fill(SETUP_CARD, 0xfbfaf7);
    c.rounded_corners(SETUP_CARD, 22, 0xdedfd9, [0xfbfaf7; 4], wallpaper_color);
    let y = MID - 119;
    if matches!(field, Avatar | Finish) {
        c.avatar(CENTER - 42, y - 42, 84, f.profile.avatar)
    } else {
        icon(c, field, y)
    }
    c.centered(CENTER, MID - 50, title, Font::Heading, INK);
    c.centered(CENTER, MID - 25, hint, Font::Caption, MUTED);
    match field {
        Language | Keyboard => {
            let (sel, items) = if field == Language {
                (f.profile.english, ["Français", "English"])
            } else {
                (f.profile.us, ["Français   ·   AZERTY", "US   ·   QWERTY"])
            };
            for (i, text) in items.iter().enumerate() {
                let r = option(i);
                let active = i == sel as usize;
                let (bg, fg) = if active {
                    (ACCENT, WHITE)
                } else {
                    (WHITE, INK)
                };
                c.dock_shape(r, 10, bg, if active { bg } else { 0xdedfd9 });
                c.label(r.x + 18, r.y + 28, text, Font::Body, fg);
                if active {
                    let x = r.x + r.w - 35;
                    for j in 0..6 {
                        c.fill(Rect::new(x + j, r.y + 21 + j, 2, 2), fg)
                    }
                    for j in 0..12 {
                        c.fill(Rect::new(x + 5 + j, r.y + 26 - j, 2, 2), fg)
                    }
                }
            }
        }
        Avatar => {
            for i in 0..6 {
                let r = portrait(i);
                if i == f.profile.avatar as usize {
                    c.dock_shape(Rect::new(r.x - 5, r.y - 5, 76, 76), 38, ACCENT, ACCENT);
                    c.dock_shape(Rect::new(r.x - 2, r.y - 2, 70, 70), 35, WHITE, WHITE);
                }
                c.avatar(r.x, r.y, r.w, i as u8);
            }
        }
        Finish => {
            let width = f
                .username
                .chars()
                .map(|ch| Font::Body.atlas(c.scale).glyph(ch).advance)
                .sum::<usize>()
                / c.scale;
            c.text(
                CENTER - width / 2,
                MID + 23,
                f.username.chars(),
                Font::Body,
                RIGHT,
                INK,
            );
            if !f.busy {
                c.centered(
                    CENTER,
                    MID + 65,
                    l(
                        "Press Enter to create your account.",
                        "Appuyez sur Entrée pour créer votre compte.",
                    ),
                    Font::Body,
                    ACCENT,
                );
            }
        }
        _ => {
            input(c, f);
        }
    }
    let (message, color) = f.message.label(f.english);
    if !message.is_empty() {
        c.centered(CENTER, MID + 89, message, Font::Caption, color)
    }
    if field != Language {
        arrow(c, PREV, false)
    }
    arrow(c, NEXT, true);
    for i in 0..7 {
        let fill = if i <= step { ACCENT } else { 0xd4d9d4 };
        c.dock_shape(
            Rect::new(
                CENTER - 64 + i * 20,
                NEXT.y + 17,
                if i == step { 14 } else { 8 },
                8,
            ),
            4,
            fill,
            fill,
        );
    }
}

fn input(c: &Canvas, f: &Form) {
    use Field::*;
    let field = f.focused;
    let r = INPUT;
    c.dock_shape(r, 12, WHITE, ACCENT);
    let caret = if field == Username {
        c.text(
            r.x + 14,
            r.y + 31,
            f.username.chars(),
            Font::Body,
            RIGHT - 12,
            INK,
        )
    } else {
        let n = if matches!(field, Confirmation | ConfirmPin) {
            f.confirmation_len
        } else {
            f.password_len
        }
        .min(29);
        for i in 0..n {
            c.dock_shape(Rect::new(r.x + 14 + i * 10, r.y + 21, 6, 6), 3, INK, INK)
        }
        r.x + 14 + n * 10
    };
    c.fill(Rect::new(caret, r.y + 13, 1, 22), ACCENT);
}
