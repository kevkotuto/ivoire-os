//! Local desktop session. The input worker owns the credentials and the current view.
use crate::desktop_auth::{self, Status};
use crate::desktop_files::{self as files, Entry};
use crate::desktop_view::{
    self, Action, Page, View,
    auth::{self, Field, Message, Screen, State},
};
use crate::tmpfs::Kind;
use alloc::{
    boxed::Box,
    string::{String, ToString},
    vec::Vec,
};
use zeroize::Zeroize;

pub fn splash() {
    auth::View::new().update(
        false,
        State {
            screen: Screen::Loading,
            username: "",
            password_len: 0,
            confirmation_len: 0,
            focused: Field::Username,
            message: Message::None,
            busy: Some(0),
        },
        (400, 240),
    );
}

struct Secret {
    bytes: [u8; desktop_auth::MAX_PASSWORD_LEN],
    len: usize,
}

impl Secret {
    fn new() -> Self {
        Self {
            bytes: [0; desktop_auth::MAX_PASSWORD_LEN],
            len: 0,
        }
    }
    fn slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
    fn value(&self) -> &str {
        core::str::from_utf8(self.slice()).unwrap_or("")
    }
    fn push(&mut self, ch: char) {
        if self.len + ch.len_utf8() <= self.bytes.len() {
            ch.encode_utf8(&mut self.bytes[self.len..]);
            self.len += ch.len_utf8();
        }
    }
    fn pop(&mut self) {
        if let Some((i, _)) = self.value().char_indices().next_back() {
            self.bytes[i..self.len].zeroize();
            self.len = i;
        }
    }
    fn clear(&mut self) {
        self.bytes.zeroize();
        self.len = 0;
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}

struct Gate {
    view: Box<auth::View>,
    status: Status,
    field: Field,
    message: Message,
    username: String,
    password: Secret,
    confirmation: Secret,
}

impl Gate {
    fn new() -> Self {
        let status = desktop_auth::status();
        let field = if matches!(status, Status::Absent) {
            Field::Username
        } else {
            Field::Password
        };
        Self {
            view: Box::new(auth::View::new()),
            status,
            field,
            message: Message::None,
            username: String::new(),
            password: Secret::new(),
            confirmation: Secret::new(),
        }
    }

    fn screen(&self) -> Screen {
        match self.status {
            Status::Absent => Screen::Setup,
            Status::Enrolled(_) => Screen::Login,
            Status::Corrupt => Screen::Corrupt,
            Status::StorageUnavailable => Screen::Unavailable,
        }
    }

    fn draw(&mut self, english: bool, pointer: (i32, i32), busy: bool) {
        let state = State {
            screen: self.screen(),
            username: match &self.status {
                Status::Enrolled(account) => account.username(),
                _ => &self.username,
            },
            password_len: self.password.value().chars().count(),
            confirmation_len: self.confirmation.value().chars().count(),
            focused: self.field,
            message: self.message,
            busy: busy.then_some(0),
        };
        self.view.update(english, state, pointer);
    }

    fn cycle(&mut self, reverse: bool) {
        if !matches!(self.status, Status::Absent) {
            return;
        }
        self.field = match (self.field, reverse) {
            (Field::Username, false) | (Field::Confirmation, true) => Field::Password,
            (Field::Password, false) | (Field::Username, true) => Field::Confirmation,
            _ => Field::Username,
        };
    }

    fn submit(&mut self, english: bool, pointer: (i32, i32)) -> bool {
        match self.status {
            Status::Absent if self.password.slice() != self.confirmation.slice() => {
                self.confirmation.clear();
                self.field = Field::Confirmation;
                self.message = Message::PasswordsDiffer;
            }
            Status::Absent => {
                self.message = Message::Preparing;
                self.draw(english, pointer, true);
                let result = desktop_auth::enroll(&self.username, self.password.slice());
                self.password.clear();
                self.confirmation.clear();
                match result {
                    Ok(_) => return true,
                    Err(error) => {
                        self.message = Message::Error(error);
                        self.field = if matches!(error, desktop_auth::Error::InvalidUsername) {
                            Field::Username
                        } else {
                            Field::Password
                        };
                    }
                }
            }
            Status::Enrolled(_) => {
                self.message = Message::Verifying;
                self.draw(english, pointer, true);
                let Status::Enrolled(account) = &self.status else {
                    return false;
                };
                let verified = account.verify(self.password.slice());
                self.password.clear();
                if verified {
                    return true;
                }
                self.message = Message::WrongPassword;
            }
            _ => {}
        }
        false
    }
}

enum Item {
    Place(Page),
    Node(Entry),
}

struct Row {
    label: String,
    item: Item,
}

pub struct Session {
    gate: Option<Box<Gate>>,
    page: Page,
    entered: bool,
    return_page: Page,
    preview_parent: Page,
    directory: Vec<u8>,
    query: String,
    index: files::Index,
    rows: Vec<Row>,
    preview: Vec<String>,
    preview_name: String,
    selected: usize,
    last_click: Option<(usize, u64)>,
    offset: usize,
    full_bin: bool,
    pending_purge: bool,
    notice: Option<(&'static str, &'static str)>,
    english: bool,
    pointer: (i32, i32),
}

const VISIBLE: usize = 6;

fn label(en: bool, fr: &'static str, eng: &'static str) -> &'static str {
    if en { eng } else { fr }
}

fn app_name(page: Page, en: bool) -> &'static str {
    match page {
        Page::Files => label(en, "Classeur", "Classeur"),
        Page::Bin => label(en, "Bac", "Bac"),
        Page::Settings => label(en, "Réglages", "Settings"),
        _ => "",
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            gate: Some(Box::new(Gate::new())),
            page: Page::Desktop,
            entered: false,
            return_page: Page::Desktop,
            preview_parent: Page::Files,
            directory: Vec::new(),
            query: String::new(),
            index: files::Index::new(),
            rows: Vec::new(),
            preview: Vec::new(),
            preview_name: String::new(),
            selected: 0,
            last_click: None,
            offset: 0,
            full_bin: false,
            pending_purge: false,
            notice: None,
            english: false,
            pointer: (400, 240),
        }
    }

    pub fn draw(
        &mut self,
        view: &mut View,
        english: bool,
        layout: &str,
        text: &str,
        pointer: (i32, i32),
    ) {
        self.pointer = pointer;
        if let Some(gate) = self.gate.as_mut() {
            gate.draw(english, pointer, false);
            return;
        }
        if !self.entered {
            view.invalidate();
            self.entered = true;
        }
        if self.english != english && self.page == Page::Search {
            self.english = english;
            self.refresh();
        }
        self.english = english;
        let mut lines = [""; VISIBLE];
        let count = if self.page == Page::Preview {
            let slice = &self.preview[self.offset.min(self.preview.len())..];
            for (line, s) in lines.iter_mut().zip(slice) {
                *line = s;
            }
            slice.len().min(VISIBLE)
        } else {
            let slice = &self.rows[self.offset.min(self.rows.len())..];
            for (line, row) in lines.iter_mut().zip(slice) {
                *line = &row.label;
            }
            slice.len().min(VISIBLE)
        };
        let directory = core::str::from_utf8(&self.directory).unwrap_or("");
        let mut title = match self.page {
            Page::Settings => layout,
            Page::Preview => &self.preview_name,
            Page::Files if !directory.is_empty() => {
                directory.rsplit('/').next().unwrap_or(directory)
            }
            page => app_name(page, english),
        };
        if let Some((fr, en)) = self.notice {
            title = label(english, fr, en);
        }
        let mut field = match self.page {
            Page::Settings => text,
            Page::Search => &self.query,
            _ => "",
        };
        if self.pending_purge {
            title = label(english, "Supprimer définitivement ?", "Delete permanently?");
            field = label(
                english,
                "Entrée pour confirmer, Échap pour annuler.",
                "Enter to confirm, Escape to cancel.",
            );
        }
        view.shell(
            self.page,
            english,
            title,
            &lines[..count],
            self.selected.saturating_sub(self.offset),
            field,
            self.full_bin,
            pointer,
        );
    }

    fn after_login(&mut self) {
        self.gate = None;
        self.page = Page::Desktop;
        if files::home().is_err() {
            self.notice = Some(("Dossier personnel indisponible", "Home folder unavailable"));
        }
        self.full_bin = files::bin().is_ok_and(|v| !v.is_empty());
        crate::uart::text("DESKTOP_SESSION_OPEN\n");
    }

    fn refresh(&mut self) {
        self.rows.clear();
        let listing = match self.page {
            Page::Files => files::list(&self.directory),
            Page::Bin => files::bin(),
            Page::Search => {
                let filter = files::folded(self.query.trim());
                for (page, aliases) in [
                    (Page::Files, "classeur fichiers files folders dossiers"),
                    (
                        Page::Settings,
                        "reglages settings parametres langue language clavier keyboard",
                    ),
                    (Page::Bin, "bac corbeille trash bin"),
                ] {
                    if filter.is_empty()
                        || aliases.split_whitespace().any(|s| s.starts_with(&filter))
                    {
                        self.rows.push(Row {
                            label: app_name(page, self.english).to_string(),
                            item: Item::Place(page),
                        });
                    }
                }
                if self.query.is_empty() {
                    Ok(Vec::new())
                } else {
                    self.index.search(&self.query)
                }
            }
            _ => Ok(Vec::new()),
        };
        match listing {
            Ok(entries) => {
                for node in entries {
                    let bytes = if self.page == Page::Search {
                        &node.path
                    } else {
                        &node.name
                    };
                    let mut name = String::from_utf8_lossy(bytes).into_owned();
                    if node.kind == Kind::Dir {
                        name.push('/');
                    }
                    self.rows.push(Row {
                        label: name,
                        item: Item::Node(node),
                    });
                }
            }
            Err(_) => self.notice = Some(("Lecture impossible", "Unable to read folder")),
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        self.offset = self.offset.min(self.selected);
    }

    fn open(&mut self, page: Page) {
        if page == Page::Search
            && self.page != page
            && !(self.page == Page::Preview && self.preview_parent == Page::Search)
        {
            self.return_page = self.page;
            self.query.clear();
        }
        self.page = page;
        crate::uart::text(match page {
            Page::Desktop => "DESKTOP_VIEW=desktop\n",
            Page::Bin => "DESKTOP_VIEW=bin\n",
            Page::Files => "DESKTOP_VIEW=files\n",
            Page::Preview => "DESKTOP_VIEW=preview\n",
            Page::Settings => "DESKTOP_VIEW=settings\n",
            Page::Search => "DESKTOP_VIEW=search\n",
        });
        self.last_click = None;
        self.selected = 0;
        self.offset = 0;
        self.notice = None;
        self.pending_purge = false;
        self.refresh();
    }

    fn back(&mut self) {
        if self.pending_purge {
            self.pending_purge = false;
            return;
        }
        match self.page {
            Page::Preview => self.open(self.preview_parent),
            Page::Files if !self.directory.is_empty() => {
                self.directory
                    .truncate(self.directory.iter().rposition(|&c| c == b'/').unwrap_or(0));
                self.open(Page::Files);
            }
            Page::Search => self.open(self.return_page),
            _ => self.open(Page::Desktop),
        }
    }

    fn activate(&mut self) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        match &row.item {
            Item::Place(page) => self.open(*page),
            Item::Node(_) if self.page == Page::Bin => {}
            Item::Node(node) if node.kind == Kind::Dir => {
                self.directory.clone_from(&node.path);
                self.open(Page::Files);
            }
            Item::Node(node) => {
                let data = files::preview(&node.path);
                let name = String::from_utf8_lossy(&node.name).into_owned();
                self.preview.clear();
                if let Ok(data) = data {
                    match core::str::from_utf8(&data) {
                        Ok(s) if !s.contains('\0') => {
                            for line in s.lines() {
                                let mut piece = String::new();
                                let mut width = 0;
                                for ch in line.chars().filter(|c| !c.is_control()) {
                                    if width == 48 {
                                        self.preview.push(core::mem::take(&mut piece));
                                        width = 0;
                                    }
                                    piece.push(ch);
                                    width += 1;
                                }
                                self.preview.push(piece);
                            }
                        }
                        _ => self.preview.push(
                            label(
                                self.english,
                                "Aperçu texte indisponible",
                                "Text preview unavailable",
                            )
                            .into(),
                        ),
                    }
                    self.preview_name = name;
                    self.preview_parent = self.page;
                    self.open(Page::Preview);
                } else {
                    self.notice = Some(("Impossible d’ouvrir le fichier", "Unable to open file"));
                }
            }
        }
    }

    fn file_action(&mut self, action: Action) {
        let Some(Row {
            item: Item::Node(entry),
            ..
        }) = self.rows.get(self.selected)
        else {
            return;
        };
        if action == Action::Purge && !self.pending_purge {
            self.pending_purge = true;
            return;
        }
        let result = match (self.page, action) {
            (Page::Files, Action::Trash) => files::trash(&entry.path),
            (Page::Bin, Action::Restore) => files::restore(&entry.path),
            (Page::Bin, Action::Purge) => files::purge(&entry.path),
            _ => return,
        };
        self.pending_purge = false;
        self.notice = match result {
            Ok(()) => {
                crate::uart::text(match action {
                    Action::Trash => "DESKTOP_TRASHED\n",
                    Action::Restore => "DESKTOP_RESTORED\n",
                    Action::Purge => "DESKTOP_PURGED\n",
                    _ => "",
                });
                None
            }
            Err(crate::sysabi::EEXIST) => Some(("Ce nom existe déjà", "This name already exists")),
            Err(_) => Some(("Opération impossible", "Operation failed")),
        };
        self.refresh();
        self.full_bin = files::bin().is_ok_and(|v| !v.is_empty());
    }

    fn move_selection(&mut self, down: bool) {
        self.last_click = None;
        if self.page == Page::Preview {
            self.offset = if down {
                (self.offset + 1).min(self.preview.len().saturating_sub(VISIBLE))
            } else {
                self.offset.saturating_sub(1)
            };
            return;
        }
        self.selected = if down {
            (self.selected + 1).min(self.rows.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
        self.offset = self
            .offset
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(VISIBLE));
        self.pending_purge = false;
    }

    pub fn click(&mut self, x: i32, y: i32, en: bool) -> Action {
        self.english = en;
        if let Some(gate) = self.gate.as_mut() {
            match auth::click(gate.screen(), x, y) {
                Some(auth::Action::Focus(field)) => gate.field = field,
                Some(auth::Action::Submit) if gate.submit(en, (x, y)) => self.after_login(),
                _ => {}
            }
            return Action::None;
        }
        let action = desktop_view::shell_click(self.page, x as u16, y as u16);
        match action {
            Action::Desktop => self.open(Page::Desktop),
            Action::Files => self.open(Page::Files),
            Action::Bin => self.open(Page::Bin),
            Action::Search => self.open(Page::Search),
            Action::Settings => self.open(Page::Settings),
            Action::Back => self.back(),
            Action::Row(i) if self.offset + i < self.rows.len() => {
                self.pending_purge = false;
                self.selected = self.offset + i;
                let now = crate::arch::timer::counter();
                let double = self.last_click.is_some_and(|(index, last)| {
                    index == self.selected
                        && now.wrapping_sub(last) <= crate::arch::timer::frequency() / 2
                });
                self.last_click = Some((self.selected, now));
                if self.page == Page::Search || double {
                    self.activate();
                }
            }
            Action::Trash | Action::Restore | Action::Purge => self.file_action(action),
            _ => {}
        }
        action
    }

    pub fn text(&mut self, ch: char) -> bool {
        if let Some(gate) = self.gate.as_mut() {
            if !matches!(gate.status, Status::Absent | Status::Enrolled(_)) {
                return true;
            }
            gate.message = Message::None;
            match gate.field {
                Field::Username
                    if gate.username.len() + ch.len_utf8() <= desktop_auth::MAX_USERNAME_LEN =>
                {
                    gate.username.push(ch)
                }
                Field::Password => gate.password.push(ch),
                Field::Confirmation => gate.confirmation.push(ch),
                _ => {}
            }
            return true;
        }
        if self.page == Page::Search && self.query.len() + ch.len_utf8() <= 128 {
            self.query.push(ch);
            self.selected = 0;
            self.offset = 0;
            self.refresh();
        }
        self.page != Page::Settings
    }

    pub fn backspace(&mut self) -> bool {
        if let Some(gate) = self.gate.as_mut() {
            match gate.field {
                Field::Username => {
                    gate.username.pop();
                }
                Field::Password => gate.password.pop(),
                Field::Confirmation => gate.confirmation.pop(),
            }
            return true;
        }
        if self.page == Page::Search {
            self.query.pop();
            self.selected = 0;
            self.offset = 0;
            self.refresh();
        }
        self.page != Page::Settings
    }

    pub fn enter(&mut self, en: bool) -> bool {
        if let Some(gate) = self.gate.as_mut() {
            if matches!(gate.status, Status::Absent) && !matches!(gate.field, Field::Confirmation) {
                gate.cycle(false);
            } else if gate.submit(en, self.pointer) {
                self.after_login();
            }
            return true;
        }
        if self.pending_purge {
            self.file_action(Action::Purge);
        } else {
            self.activate();
        }
        self.page != Page::Settings
    }

    pub fn special(&mut self, usage: u8, mods: u8, en: bool) -> bool {
        self.english = en;
        if let Some(gate) = self.gate.as_mut() {
            if usage == 0x2b {
                gate.cycle(mods & 3 != 0);
                return true;
            }
            return false;
        }
        match usage {
            0x2c if mods & 8 != 0 && mods & 3 != 0 => self.open(Page::Search),
            0x0f if mods & 8 != 0 => {
                *self = Self::new();
            }
            0x29 => self.back(),
            0x52 | 0x51 if self.page != Page::Settings => self.move_selection(usage == 0x51),
            0x4c if self.page == Page::Files => self.file_action(Action::Trash),
            _ => return false,
        }
        true
    }
}
