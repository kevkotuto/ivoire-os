//! Credential form and early boot view for the local desktop.
use super::{
    BLUE, BUTTON, BUTTON_EDGE, Canvas, CursorBacking, Font, HEIGHT, INK, MUTED, PAPER, Placement,
    Rect, Shape, VisibleText, WHITE, WIDTH, WINDOW_EDGE, wallpaper_color,
};
use crate::desktop_auth::Error;

const WIDE: bool = WIDTH > 800;
const CENTER: usize = WIDTH / 2;
const SETUP_WIDTH: usize = if WIDE { 340 } else { 372 };
const SETUP_HEIGHT: usize = if WIDE { 356 } else { 394 };
const SETUP_CARD: Rect = Rect::new(
    CENTER - SETUP_WIDTH / 2,
    (HEIGHT - SETUP_HEIGHT) / 2,
    SETUP_WIDTH,
    SETUP_HEIGHT,
);
const X: usize = SETUP_CARD.x + if WIDE { 22 } else { 28 };
const FORM_WIDTH: usize = SETUP_WIDTH - (X - SETUP_CARD.x) * 2;
const RIGHT: usize = X + FORM_WIDTH;
const FIELD_HEIGHT: usize = if WIDE { 34 } else { 38 };
const FIRST_FIELD: usize = SETUP_CARD.y + if WIDE { 95 } else { 103 };
const ROW_STEP: usize = if WIDE { 57 } else { 69 };
const SETUP_BUTTON: Rect = Rect::new(
    X,
    SETUP_CARD.y + if WIDE { 267 } else { 312 },
    FORM_WIDTH,
    if WIDE { 36 } else { 40 },
);
const SETUP_FIELDS: &[(Field, Rect)] = &[
    (
        Field::Username,
        Rect::new(X, FIRST_FIELD, FORM_WIDTH, FIELD_HEIGHT),
    ),
    (
        Field::Password,
        Rect::new(X, FIRST_FIELD + ROW_STEP, FORM_WIDTH, FIELD_HEIGHT),
    ),
    (
        Field::Confirmation,
        Rect::new(X, FIRST_FIELD + ROW_STEP * 2, FORM_WIDTH, FIELD_HEIGHT),
    ),
];
const LOGIN_TOP: usize = if WIDE { HEIGHT / 2 - 18 } else { 269 };
const LOGIN_CARD: Rect = Rect::new(CENTER - 185, LOGIN_TOP, 370, 199);
const LOGIN_ROW: usize = LOGIN_TOP + 99;
const LOGIN_BUTTON: Rect = Rect::new(CENTER + 72, LOGIN_ROW, 40, 40);
const LOGIN_FIELDS: &[(Field, Rect)] =
    &[(Field::Password, Rect::new(CENTER - 112, LOGIN_ROW, 178, 40))];
const STATUS_CARD: Rect = Rect::new(CENTER - 186, (HEIGHT - 164) / 2 - 2, 372, 164);
const ERROR: u32 = 0xa02a33;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    Setup,
    Login,
    Unavailable,
    Corrupt,
}

impl Screen {
    fn card(self) -> Rect {
        match self {
            Self::Setup => SETUP_CARD,
            Self::Login => LOGIN_CARD,
            _ => STATUS_CARD,
        }
    }

    fn fields(self) -> &'static [(Field, Rect)] {
        match self {
            Self::Setup => SETUP_FIELDS,
            Self::Login => LOGIN_FIELDS,
            _ => &[],
        }
    }

    fn button(self) -> Option<Rect> {
        match self {
            Self::Setup => Some(SETUP_BUTTON),
            Self::Login => Some(LOGIN_BUTTON),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Username,
    Password,
    Confirmation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    None,
    WrongPassword,
    PasswordsDiffer,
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
                return (
                    local(
                        english,
                        "Checking password…",
                        "Vérification du mot de passe…",
                    ),
                    MUTED,
                );
            }
            Self::WrongPassword => local(english, "Incorrect password.", "Mot de passe incorrect."),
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
    Focus(Field),
    Submit,
}

pub fn click(screen: Screen, x: i32, y: i32) -> Option<Action> {
    if screen.button().is_some_and(|button| button.contains(x, y)) {
        return Some(Action::Submit);
    }
    screen
        .fields()
        .iter()
        .find_map(|&(field, rect)| rect.contains(x, y).then_some(Action::Focus(field)))
}

pub struct State<'a> {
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
    base: usize,
    scale: usize,
    form: Option<Form>,
    pointer: Option<Placement>,
    backing: CursorBacking,
}

impl View {
    pub const fn new() -> Self {
        Self {
            base: 0,
            scale: 0,
            form: None,
            pointer: None,
            backing: CursorBacking::EMPTY,
        }
    }

    pub fn update(&mut self, english: bool, state: State<'_>, pointer: (i32, i32)) {
        let Some(canvas) = Canvas::current() else {
            return;
        };
        let form = Form {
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
            None if matches!(
                click(form.screen, pointer.0, pointer.1),
                Some(Action::Focus(_))
            ) =>
            {
                Shape::Text
            }
            None => Shape::Arrow,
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
            canvas.wallpaper();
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
                    canvas.centered(CENTER, top + 26, &date, Font::Body, 0x494570);
                    canvas.centered(CENTER, top + 94, &time, Font::Clock, 0x3d386d);
                }
            }
            login(&canvas, &form);
        } else {
            draw(&canvas, &form);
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
    let badge = Rect::new(CENTER - 24, LOGIN_TOP + 6, 48, 48);
    canvas.dock_shape(badge, 24, 0xe2def8, 0xffffff);
    let initial = form
        .username
        .chars()
        .next()
        .unwrap_or('?')
        .to_ascii_uppercase();
    let mut utf8 = [0; 4];
    canvas.centered(
        CENTER,
        LOGIN_TOP + 38,
        initial.encode_utf8(&mut utf8),
        Font::Body,
        0x3c3869,
    );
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
        0x454879,
        0x757aa7,
    );
    canvas.text(
        CENTER - width / 2,
        LOGIN_TOP + 80,
        form.username.chars(),
        Font::Body,
        RIGHT,
        WHITE,
    );
    let field = LOGIN_FIELDS[0].1;
    let focused = form.focused == Field::Password && !form.busy;
    canvas.dock_shape(
        field,
        20,
        0xf6f3ff,
        if focused { BLUE } else { BUTTON_EDGE },
    );
    if form.password_len == 0 {
        canvas.label(
            field.x + 14,
            field.y + 25,
            local(form.english, "Password", "Mot de passe"),
            Font::Caption,
            0x524f70,
        );
    } else {
        for i in 0..form.password_len.min(16) {
            canvas.dock_shape(
                Rect::new(field.x + 15 + 9 * i, field.y + 18, 5, 5),
                2,
                INK,
                INK,
            );
        }
    }
    if focused {
        let caret = if form.password_len == 0 {
            10
        } else {
            15 + 9 * form.password_len.min(16)
        };
        canvas.fill(Rect::new(field.x + caret, field.y + 13, 1, 14), BLUE);
    }
    let button = LOGIN_BUTTON;
    let fill = if form.busy { 0x676685 } else { 0x474780 };
    canvas.dock_shape(button, 20, fill, 0xaaaada);
    canvas.fill(Rect::new(button.x + 12, button.y + 19, 14, 2), WHITE);
    for i in 0..7 {
        canvas.fill(Rect::new(button.x + 19 + i, button.y + 13 + i, 2, 2), WHITE);
        canvas.fill(Rect::new(button.x + 19 + i, button.y + 25 - i, 2, 2), WHITE);
    }
    let (notice, _) = form.message.label(form.english);
    if !notice.is_empty() {
        canvas.dock_shape(
            Rect::new(CENTER - 148, LOGIN_TOP + 148, 296, 28),
            14,
            0xf7f3ff,
            0xece6ff,
        );
        canvas.centered(
            CENTER,
            LOGIN_TOP + 167,
            notice,
            Font::Caption,
            if form.busy { MUTED } else { ERROR },
        );
    }
}

fn draw(canvas: &Canvas, form: &Form) {
    let card = form.screen.card();
    canvas.border(card, WINDOW_EDGE, PAPER);
    canvas.rounded_corners(card, 22, WINDOW_EDGE, [PAPER; 4], wallpaper_color);
    let english = form.english;
    let (heading, subtitle) = match form.screen {
        Screen::Setup => (
            local(english, "Create an account", "Créer un compte"),
            local(
                english,
                "Use at least 12 characters.",
                "Au moins 12 caractères.",
            ),
        ),
        Screen::Login => (local(english, "Sign in", "Connexion"), ""),
        Screen::Unavailable => (
            local(english, "Storage unavailable", "Stockage indisponible"),
            local(
                english,
                "The local account could not be loaded.",
                "Impossible de charger le compte local.",
            ),
        ),
        Screen::Corrupt => (
            local(english, "Account damaged", "Compte endommagé"),
            local(
                english,
                "The local account could not be read.",
                "Impossible de lire le compte local.",
            ),
        ),
    };
    let has_form = form.screen.button().is_some();
    let heading_y = match form.screen {
        Screen::Setup => card.y + if WIDE { 38 } else { 43 },
        Screen::Login => card.y + 59,
        _ => card.y + 85,
    };
    canvas.label(X, heading_y, heading, Font::Heading, INK);
    if form.screen == Screen::Login {
        canvas.text(
            X,
            heading_y + 28,
            form.username.chars(),
            Font::Body,
            RIGHT,
            MUTED,
        );
    } else {
        canvas.text(
            X,
            heading_y + 23,
            subtitle.chars(),
            Font::Body,
            RIGHT,
            MUTED,
        );
    }
    if !has_form {
        for (index, color) in [0xf57e20, BLUE, 0x07805b].into_iter().enumerate() {
            let mark = Rect::new(X + index * 13, card.y + 35, 8, 8);
            canvas.fill(mark, color);
            canvas.rounded_corners(mark, 3, color, [color; 4], |_, _| PAPER);
        }
    }
    for &(field, rect) in form.screen.fields() {
        draw_field(canvas, form, field, rect);
    }
    if let Some(button) = form.screen.button() {
        let label = if form.screen == Screen::Setup {
            local(english, "Create account", "Créer le compte")
        } else {
            local(english, "Sign in", "Se connecter")
        };
        let (fill, text) = if form.busy {
            (BUTTON, MUTED)
        } else {
            (BLUE, WHITE)
        };
        canvas.rounded_control(button, fill, fill);
        let width: usize = label
            .chars()
            .map(|ch| Font::Body.atlas(canvas.scale).glyph(ch).advance)
            .sum();
        canvas.label(
            button.x + (button.w - width.div_ceil(canvas.scale)) / 2,
            button.y + 25,
            label,
            Font::Body,
            text,
        );
        let (notice, color) = form.message.label(english);
        canvas.text(
            X,
            button.y + button.h + 23,
            notice.chars(),
            Font::Caption,
            RIGHT,
            color,
        );
    }
}

fn draw_field(canvas: &Canvas, form: &Form, field: Field, rect: Rect) {
    let text_start = rect.x + 13;
    let text_right = rect.x + rect.w - 13;
    let baseline = rect.y + 25;
    let focused = form.focused == field && !form.busy;
    let label = match field {
        Field::Username => local(form.english, "Username", "Nom d’utilisateur"),
        Field::Password => local(form.english, "Password", "Mot de passe"),
        Field::Confirmation => local(
            form.english,
            "Confirm password",
            "Confirmer le mot de passe",
        ),
    };
    canvas.label(rect.x, rect.y - 8, label, Font::Caption, MUTED);
    canvas.rounded_control(rect, if focused { BLUE } else { BUTTON_EDGE }, WHITE);
    let end = if field == Field::Username {
        canvas.text(
            text_start,
            baseline,
            form.username.chars(),
            Font::Body,
            text_right,
            INK,
        )
    } else {
        let len = if field == Field::Password {
            form.password_len
        } else {
            form.confirmation_len
        };
        let mut at = text_start;
        for _ in 0..len.min((text_right - text_start - 3) / 9) {
            canvas.fill(Rect::new(at, rect.y + 17, 5, 5), INK);
            at += 9;
        }
        at
    };
    if focused && end + 1 < text_right {
        canvas.fill(Rect::new(end + 1, rect.y + 11, 1, 17), BLUE);
    }
}
