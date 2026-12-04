//! Local desktop session. The input worker owns the credentials and the current view.
use crate::desktop_auth::{self, Status};
use crate::desktop_files::{self as files, Entry};
use crate::desktop_view::{
    self, Action, ContextMenu, Page, View,
    auth::{self, Field, Message, Screen, State},
};
use crate::tmpfs::Kind;
use desktop_view::file_tabs::{FileTabs, TabHit};
use desktop_view::windows::{App, Layout as WindowLayout, Windows};
use alloc::{
    boxed::Box,
    string::{String, ToString},
    vec::Vec,
};
use zeroize::Zeroize;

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

#[derive(Copy, Clone, Eq, PartialEq)]
enum Scope { All, Apps, Files, Actions, Clips }

impl Scope {
    const PICKS: [Self; 4] = [Self::Apps, Self::Files, Self::Actions, Self::Clips];
    fn name(self, en: bool) -> &'static str {
        match self {
            Self::Apps => "Applications",
            Self::Files => label(en, "Fichiers", "Files"),
            Self::Actions => "Actions",
            Self::Clips => label(en, "Presse-papiers", "Clipboard"),
            Self::All => label(en, "Recherche", "Search"),
        }
    }
}

enum Clip {
    File(files::FileClip),
    Text(String),
}

impl Clip {
    fn content(&self) -> alloc::borrow::Cow<'_, str> {
        match self {
            Self::File(file) => String::from_utf8_lossy(&file.path),
            Self::Text(text) => alloc::borrow::Cow::Borrowed(text),
        }
    }

    fn kind(&self, english: bool) -> &'static str {
        match self {
            Self::File(file) if file.mode == files::Transfer::Cut => label(english, "Couper", "Cut"),
            Self::File(_) => label(english, "Copier", "Copy"),
            Self::Text(_) => label(english, "Texte", "Text"),
        }
    }

    fn storage_bytes(&self) -> usize {
        core::mem::size_of::<Self>() + match self {
            Self::File(file) => file.storage_bytes(),
            Self::Text(text) => text.capacity(),
        }
    }

    fn same_item(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            _ => false,
        }
    }
}

enum Item {
    Scope(Scope),
    Installed(String),
    Lock,
    Clip(usize),
    Place(Page),
    Node(Entry),
}

struct Row {
    label: String,
    item: Item,
}

#[derive(Clone, Copy)]
struct Navigation {
    page: Page,
    selected: usize,
    offset: usize,
    notice: Option<(&'static str, &'static str)>,
    pending_purge: bool,
}
impl Navigation {
    const EMPTY: Self = Self {
        page: Page::Desktop,
        selected: 0,
        offset: 0,
        notice: None,
        pending_purge: false,
    };
}

pub struct Session {
    windows:Windows,
    docks:desktop_view::windows::DockVisibility,
    navigation:[Navigation;desktop_view::windows::COUNT],
    gate: Option<Box<Gate>>,
    applications: crate::desktop_tools::Applications,
    terminal: crate::desktop_tools::Terminal,
    task_metric: Option<usize>,
    tasks: Vec<crate::desktop_tools::Process>,
    settings: desktop_view::settings_hub::Settings,
    home_overlay: desktop_view::home::Overlay,
    system_drop: desktop_view::system_drop::Motion,
    page: Page,
    entered: bool,
    preview_parent: Page,
    menu: Option<ContextMenu>,
    rename_target: Option<files::FileClip>,
    rename_text: String,
    clipboard: Vec<Clip>,
    text_selected: bool,
    directory: Vec<u8>,
    file_tabs: FileTabs,
    query: String,
    scope: Scope,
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
// Budget the history independently of the live filesystem. Refuse new entries
// when full so older snapshots never disappear behind the user’s back.
const CLIP_STORAGE_BYTES: usize = 8 << 20;
const CLIP_HISTORY_LIMIT: usize = 512;

fn label(en: bool, fr: &'static str, eng: &'static str) -> &'static str {
    if en { eng } else { fr }
}

fn app_name(page: Page, en: bool) -> &'static str {
    match page {
        Page::Terminal => "Terminal",
        Page::Tasks => label(en, "Gestionnaire des tâches", "Task manager"),
        Page::Files => label(en, "Classeur", "Classeur"),
        Page::Bin => label(en, "Bac", "Bac"),
        Page::Settings => label(en, "Réglages", "Settings"),
        _ => "",
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            windows:Windows::new(),
            docks:desktop_view::windows::DockVisibility::SHOWN,
            navigation:[Navigation::EMPTY;desktop_view::windows::COUNT],
            gate: Some(Box::new(Gate::new())),
            applications: crate::desktop_tools::Applications::default(),
            terminal: crate::desktop_tools::Terminal::new(),
            task_metric: None,
            tasks: Vec::new(),
            settings: desktop_view::settings_hub::Settings::new(),
            home_overlay: desktop_view::home::Overlay::None,
            system_drop: desktop_view::system_drop::Motion::new(),
            page: Page::Desktop,
            entered: false,
            preview_parent: Page::Files,
            menu: None,
            rename_target: None,
            rename_text: String::new(),
            clipboard: Vec::new(),
            text_selected: false,
            directory: Vec::new(),
            file_tabs: FileTabs::new(),
            query: String::new(),
            scope: Scope::All,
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
            pointer: (desktop_view::WIDTH as i32/2,desktop_view::HEIGHT as i32/2),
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
            view.performance = desktop_view::performance::Performance::new();
            self.entered = true;
        }
        if self.english != english && matches!(self.page, Page::Search | Page::Clipboard) {
            self.english = english;
            self.refresh();
        }
        self.sample_monitor(view, english);
        self.english = english;
        self.docks.sample(pointer.0,pointer.1,&self.windows,self.home_overlay);
        self.system_drop.sample(pointer.0,pointer.1,self.docks.system && self.menu.is_none() && self.home_overlay==desktop_view::home::Overlay::None);
        view.prepare_drop(self.system_drop.phase);
        view.sample_dock(pointer,self.docks.apps && self.menu.is_none());
        view.prepare_docks(self.docks);
        view.prepare_minimized(&self.windows);
        view.prepare_home(self.home_overlay,layout);

        let visible = self.visible_rows();
        let mut lines = [""; desktop_view::fullscreen::ROWS];
        let task_rows=&self.tasks[self.offset.min(self.tasks.len())..];
        let count = if self.page == Page::Tasks {
            for (line,item) in lines.iter_mut().zip(task_rows) { *line=&item.label; }
            task_rows.len().min(visible)
        } else if self.page == Page::Terminal {
            let output=&self.terminal.output;
            let slice=&output[output.len().saturating_sub(visible)..];
            for (line,item) in lines.iter_mut().zip(slice) { *line=item; }
            slice.len()
        } else if self.page == Page::Preview {
            let slice = &self.preview[self.offset.min(self.preview.len())..];
            for (line, s) in lines.iter_mut().zip(slice) {
                *line = s;
            }
            slice.len().min(visible)
        } else {
            let slice = &self.rows[self.offset.min(self.rows.len())..];
            for (line, row) in lines.iter_mut().zip(slice) {
                *line = &row.label;
            }
            slice.len().min(visible)
        };
        let directory = core::str::from_utf8(&self.directory).unwrap_or("");
        let mut title = match self.page {
            Page::Settings => layout,
            Page::Search => self.scope.name(english),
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
            Page::Terminal => &self.terminal.input,
            Page::Settings => text,
            Page::Rename => &self.rename_text,
            Page::Search => &self.query,
            Page::Files => directory,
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
        if self.windows.focused().is_some() {
            if self.page == Page::Files { self.file_tabs.save(&self.directory, self.selected, self.offset); }
            view.workspace(&self.windows,&self.settings,&self.file_tabs,&task_rows[..task_rows.len().min(visible)],self.tasks.len(),self.page,english,title,&lines[..count],
                self.selected.saturating_sub(self.offset),field,self.text_selected,layout,self.full_bin,self.menu,pointer);
            return;
        }
        view.shell(
            self.page,
            english,
            title,
            &lines[..count],
            self.selected.saturating_sub(self.offset),
            field,
            self.full_bin,
            self.menu,
            pointer,
        );
    }

    pub(crate) fn unlocked(&self) -> bool { self.gate.is_none() }

    pub(crate) fn capture_result(&mut self, result: Result<(), u64>) {
        if result.is_err() {
            self.open(Page::Files);
            self.notice=Some(("Capture impossible : mémoire ou disque insuffisant", "Capture failed: check memory and storage"));
        } else if matches!(self.page,Page::Files | Page::Search) { self.refresh(); }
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
            Page::Clipboard => {
                for (index, clip) in self.clipboard.iter().enumerate() {
                    let operation = clip.kind(self.english);
                    let path = clip.content();
                    self.rows.push(Row {
                        label: alloc::format!("{operation}  ·  {path}"),
                        item: Item::Clip(index),
                    });
                }
                Ok(Vec::new())
            }
            Page::Files => files::list(&self.directory),
            Page::Bin => files::bin(),
            Page::Search => {
                let filter = files::folded(self.query.trim());
                if self.scope == Scope::All && filter.is_empty() {
                    for scope in Scope::PICKS {
                        self.rows.push(Row { label: scope.name(self.english).into(), item: Item::Scope(scope) });
                    }
                } else {
                    let matches = |text: &str| files::folded(text).contains(&filter);
                    if matches!(self.scope, Scope::All | Scope::Apps) {
                        for (page, aliases) in [
                            (Page::Files, "classeur files dossiers fichiers"),
                            (Page::Settings, "réglages settings paramètres clavier langue"),
                            (Page::Bin, "bac corbeille trash bin"),
                            (Page::Terminal, "terminal console shell"),
                            (Page::Tasks, "gestionnaire des tâches processus task manager"),
                        ] {
                            if matches(aliases) {
                                self.rows.push(Row { label: alloc::format!("{}  ·  App", app_name(page, self.english)), item: Item::Place(page) });
                            }
                        }
                    }
                    if matches!(self.scope, Scope::All | Scope::Apps) {
                        for selector in self.applications.entries().iter().filter(|s| matches(s)) {
                            let (name, version) = selector.split_once('@').unwrap_or((selector, ""));
                            self.rows.push(Row { label: alloc::format!("{name}  ·  {version}"), item: Item::Installed(selector.clone()) });
                        }
                    }
                    if matches!(self.scope, Scope::All | Scope::Actions) && matches("verrouiller la session lock screen") {
                        self.rows.push(Row { label: label(self.english,"Verrouiller la session","Lock session").into(), item: Item::Lock });
                    }
                    if matches!(self.scope, Scope::All | Scope::Clips) {
                        for (index, clip) in self.clipboard.iter().enumerate() {
                            let path = clip.content();
                            if matches(&path) {
                                self.rows.push(Row { label: alloc::format!("{}  ·  {}", path, Scope::Clips.name(self.english)), item: Item::Clip(index) });
                            }
                        }
                    }
                }
                if self.scope == Scope::Files && filter.is_empty() { files::list(b"") }
                else if matches!(self.scope, Scope::All | Scope::Files) && !filter.is_empty() {
                    self.index.search(&self.query)
                } else { Ok(Vec::new()) }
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

    fn remember(&mut self) {
        self.file_tabs.dismiss();
        if let Some(app)=self.windows.focused() {
            self.navigation[app as usize]=Navigation {page:self.page,selected:self.selected,
                offset:self.offset,notice:self.notice,pending_purge:self.pending_purge};
        }
    }

    fn resume(&mut self,app:App) {
        self.text_selected = false;
        let state=self.navigation[app as usize];
        self.page=if state.page==Page::Desktop {app.page()}else{state.page};
        self.selected=state.selected; self.offset=state.offset;
        self.notice=state.notice; self.pending_purge=state.pending_purge;
        self.menu=None;self.last_click=None;
        if matches!(self.page,Page::Preview | Page::Terminal | Page::Tasks | Page::Settings){
            self.rows.clear();
        }else{self.refresh();}
        self.announce();
    }

    fn raise(&mut self,app:App) {
        if self.windows.focused().is_none(){self.docks=desktop_view::windows::DockVisibility::HIDDEN;}
        if self.windows.focused()!=Some(app) {
            self.remember();
            self.windows.raise(app);
            self.resume(app);
        }
    }

    fn dismiss(&mut self,close:bool) {
        self.remember();
        if let Some(app)=self.windows.focused() && close{
            self.navigation[app as usize]=Navigation::EMPTY;
            if app==App::Search{self.query.clear();}
            if app==App::Files{self.directory.clear();self.file_tabs=FileTabs::new();self.rename_target=None;}
        }
        self.windows.hide(close);
        if let Some(next)=self.windows.focused(){self.resume(next)}else{
            self.page=Page::Desktop;self.last_click=None;self.menu=None;self.notice=None;self.pending_purge=false;
            self.announce();
        }
    }

    fn open(&mut self, page: Page) {
        self.file_tabs.dismiss();
        self.text_selected = false;
        if page==Page::Desktop {self.dismiss(true);return}
        if self.page == Page::Search && page != Page::Search { self.dismiss(true); }
        let app=App::from_page(page).unwrap();
        let old=self.windows.focused();
        let reopened=self.windows.is_open(app) && old!=Some(app);
        if page==Page::Search && !self.windows.is_open(app) {
            self.scope=Scope::All;
            self.query.clear();
        }
        self.home_overlay=desktop_view::home::Overlay::None;
        self.raise(app);
        if reopened && self.page==page{return}
        self.menu = None;
        self.page = page;
        self.last_click = None;
        self.selected = 0;
        self.offset = 0;
        self.notice = None;
        self.pending_purge = false;
        self.refresh();
        self.announce();
    }

    fn announce(&self) {
        let page=self.page;
        crate::uart::text(match page {
            Page::Tasks => "DESKTOP_VIEW=tasks\n",
            Page::Terminal => "DESKTOP_VIEW=terminal\n",
            Page::Rename => "DESKTOP_VIEW=rename\n",
            Page::Clipboard => "DESKTOP_VIEW=clipboard\n",
            Page::Desktop => "DESKTOP_VIEW=desktop\n",
            Page::Bin => "DESKTOP_VIEW=bin\n",
            Page::Files => "DESKTOP_VIEW=files\n",
            Page::Preview => "DESKTOP_VIEW=preview\n",
            Page::Settings => "DESKTOP_VIEW=settings\n",
            Page::Search => "DESKTOP_VIEW=search\n",
        });
    }

    fn back(&mut self) {
        if self.pending_purge {
            self.pending_purge = false;
            return;
        }
        match self.page {
            Page::Clipboard | Page::Rename => self.open(Page::Files),
            Page::Preview => self.open(self.preview_parent),
            Page::Files if !self.directory.is_empty() => {
                self.directory
                    .truncate(self.directory.iter().rposition(|&c| c == b'/').unwrap_or(0));
                self.open(Page::Files);
            }
            Page::Search => self.dismiss(true),
            _ => self.open(Page::Desktop),
        }
    }

    fn activate(&mut self) {
        use crate::desktop_tools::{Application, launch};

        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        match &row.item {
            Item::Clip(index) => {
                let clip = self.clipboard.remove(*index);
                let text = matches!(clip, Clip::Text(_));
                self.clipboard.insert(0, clip);
                if self.page == Page::Search && text {
                    self.selected = 0;
                    self.offset = 0;
                    self.refresh();
                    self.notice = Some(("Texte copié", "Text copied"));
                } else {
                    self.open(Page::Files);
                }
            }
            Item::Installed(selector) => {
                let launched = launch(Application::Installed(selector)).is_ok();
                self.application_notice(launched);
            }
            Item::Scope(scope) => { self.scope = *scope; self.selected = 0; self.offset = 0; self.refresh(); }
            Item::Lock => { *self = Self::new(); }
            Item::Place(page) => self.open(*page),
            Item::Node(_) if self.page == Page::Bin => {}
            Item::Node(node) if node.kind == Kind::Dir => {
                self.directory.clone_from(&node.path);
                self.open(Page::Files);
            }
            Item::Node(node) if node.name.last_chunk::<4>()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(b".ivo")) => {
                let launched = launch(Application::PersonalFile(&node.path)).is_ok();
                self.application_notice(launched);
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

    fn application_notice(&mut self, launched: bool) {
        if launched {
            crate::uart::text("DESKTOP_APP_LAUNCHED\n");
            self.notice = Some(("Application lancée", "Application launched"));
        } else {
            crate::uart::text("DESKTOP_APP_REJECTED\n");
            self.notice = Some(("Exécutable incompatible", "Incompatible executable"));
        }
    }

    fn store_clip(&mut self, clip: Clip) -> Result<(), u64> {
        if let Some(index) = self.clipboard.iter().position(|old| old.same_item(&clip)) {
            let existing = self.clipboard.remove(index);
            self.clipboard.insert(0, existing);
            return Ok(());
        }
        let used = self.clipboard.iter().map(Clip::storage_bytes).sum::<usize>();
        if self.clipboard.len() == CLIP_HISTORY_LIMIT || used + clip.storage_bytes() > CLIP_STORAGE_BYTES {
            return Err(crate::sysabi::ENOMEM);
        }
        self.clipboard.try_reserve(1).map_err(|_| crate::sysabi::ENOMEM)?;
        self.clipboard.insert(0, clip);
        Ok(())
    }

    /// Only the two authenticated single-line editors can reach this function.
    fn edit_field(&mut self) -> &mut String {
        debug_assert!(matches!(self.page, Page::Terminal | Page::Search));
        if self.page == Page::Terminal { &mut self.terminal.input } else { &mut self.query }
    }

    fn edited(&mut self) {
        self.text_selected = false;
        self.notice = None;
        if self.page == Page::Search {
            self.selected = 0;
            self.offset = 0;
            self.refresh();
        }
    }

    fn insert_text(&mut self, text: &str) {
        let limit = if self.page == Page::Terminal { 192 } else { 128 };
        let replace = self.text_selected;
        let field = self.edit_field();
        let length = if replace { 0 } else { field.len() };
        if length + text.len() > limit {
            self.notice = Some(("Texte trop long", "Text is too long"));
            return;
        }
        if replace { field.clear(); }
        field.push_str(text);
        self.edited();
    }

    fn text_shortcut(&mut self, usage: u8) {
        match usage {
            0x04 => self.text_selected = !self.edit_field().is_empty(),
            0x06 | 0x1b if self.text_selected => {
                let value = self.edit_field().clone();
                if self.store_clip(Clip::Text(value)).is_err() {
                    self.notice = Some(("Historique plein", "Clipboard history full"));
                    return;
                }
                if usage == 0x1b {
                    self.edit_field().clear();
                    self.edited();
                } else if self.page == Page::Search {
                    self.refresh();
                }
            }
            0x19 => {
                if let Some(Clip::Text(value)) = self.clipboard.first() {
                    let value = value.clone();
                    self.insert_text(&value);
                }
            }
            _ => {}
        }
    }

    fn transfer(&mut self, action: Action) {
        if self.page != Page::Files {
            return;
        }
        self.last_click = None;
        let result = match action {
            Action::Duplicate => {
                let Some(Row {
                    item: Item::Node(entry),
                    ..
                }) = self.rows.get(self.selected)
                else {
                    return;
                };
                files::capture(&entry.path, files::Transfer::Copy)
                    .and_then(|clip| files::paste(&clip, &self.directory))
                    .map(|()| {
                        self.refresh();
                        ("Élément dupliqué", "Item duplicated")
                    })
            }
            Action::Copy | Action::Cut => {
                let Some(Row {
                    item: Item::Node(entry),
                    ..
                }) = self.rows.get(self.selected)
                else {
                    return;
                };
                let mode = if action == Action::Cut {
                    files::Transfer::Cut
                } else {
                    files::Transfer::Copy
                };
                files::capture(&entry.path, mode).and_then(|clip| self.store_clip(Clip::File(clip))).map(|()| {
                    if mode == files::Transfer::Cut {
                        ("Prêt à déplacer", "Ready to move")
                    } else {
                        ("Prêt à copier", "Ready to copy")
                    }
                })
            }
            Action::Paste => {
                let Some(Clip::File(clip)) = self.clipboard.first() else {
                    return;
                };
                let cut = clip.mode == files::Transfer::Cut;
                files::paste(clip, &self.directory).map(|()| {
                    self.refresh();
                    if cut {
                        self.clipboard.remove(0);
                        ("Élément déplacé", "Item moved")
                    } else {
                        ("Élément copié", "Item copied")
                    }
                })
            }
            _ => return,
        };
        self.notice = Some(match result {
            Ok(message) => {
                crate::uart::text(match action {
                    Action::Copy => "DESKTOP_COPY_READY\n",
                    Action::Cut => "DESKTOP_CUT_READY\n",
                    Action::Paste => "DESKTOP_PASTED\n",
                    Action::Duplicate => "DESKTOP_DUPLICATED\n",
                    _ => "",
                });
                message
            }
            Err(crate::sysabi::ENOMEM) => ("Historique plein", "Clipboard history full"),
            Err(crate::sysabi::EEXIST) => ("Ce nom existe déjà", "This name already exists"),
            Err(crate::sysabi::ENOENT) => ("Source introuvable", "Source unavailable"),
            Err(crate::sysabi::ENOSPC) => ("Espace insuffisant", "Not enough space"),
            Err(_) => ("Transfert impossible", "Transfer failed"),
        });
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

    fn place_window(&mut self, layout: WindowLayout) {
        self.windows.place(layout);
        if self.page == Page::Files {
            self.offset = self.offset.min(self.selected).max((self.selected+1).saturating_sub(self.visible_rows()));
        } else if self.page == Page::Tasks {
            self.offset = self.offset.min(self.tasks.len().saturating_sub(self.visible_rows()));
        }
    }

    fn visible_rows(&self) -> usize {
        if self.page == Page::Files { return desktop_view::file_browser::capacity(self.windows.file_area()); }
        if self.page == Page::Tasks && self.windows.task_area().is_some() {return desktop_view::fullscreen::PROCESS_ROWS;}
        if !self.windows.immersive() { return VISIBLE; }
        match self.page {
            Page::Files => desktop_view::fullscreen::FILE_ROWS,
            Page::Terminal => desktop_view::fullscreen::TERMINAL_ROWS,
            Page::Tasks => desktop_view::fullscreen::PROCESS_ROWS,
            _ => VISIBLE,
        }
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
            .max((self.selected + 1).saturating_sub(self.visible_rows()));
        self.pending_purge = false;
    }

    pub fn pointer_motion(&mut self,x:i32,y:i32){
        self.windows.motion(x,y);
        self.windows.sample_top(y, !self.file_tabs.destinations.is_empty());
        if self.gate.is_none(){self.docks.sample(x,y,&self.windows,self.home_overlay);}
    }
    pub fn pointer_release(&mut self){self.windows.release();}

    pub(crate) fn drop_animating(&self) -> bool {self.gate.is_none() && self.system_drop.running()}

    pub(crate) fn shows_windows(&self) -> bool { self.gate.is_none() && self.windows.focused().is_some() }

    pub fn command_running(&self) -> bool { self.terminal.running() }

    pub fn poll_command(&mut self) -> bool {
        self.terminal.poll(self.english) && self.page == Page::Terminal
    }

    pub fn context_click(&mut self, x: i32, y: i32) {
        self.file_tabs.dismiss();
        if self.gate.is_some() {
            return;
        }
        if self.home_overlay != desktop_view::home::Overlay::None
            || self.home_overlay.dock_target(x, y, self.docks.apps, self.docks.system)
            || self.docks.apps && (desktop_view::dock_click(x, y) != Action::None
                || self.windows.restore_target(x, y).is_some())
        {
            return;
        }
        self.last_click = None;
        let hit=self.windows.hit(x,y);
        if let Some(app)=hit {
            self.raise(app);
            if self.windows.rail_hit(app,x,y) || self.windows.chrome(app,x,y).is_some(){ return; }
        }
        let (local_x,local_y)=hit.map_or((x,y),|app|self.windows.native(app,x,y));
        let page=if hit.is_some(){self.page}else{Page::Desktop};
        let hit_row = if page == Page::Files {
            self.windows.file_hit(x,y)
        } else { desktop_view::shell_click(page,local_x as u16,local_y as u16) };
        let file = if let Action::Row(row) = hit_row
            && self.offset + row < self.rows.len()
        {
            self.selected = self.offset + row;
            true
        } else {
            false
        };
        self.menu = ContextMenu::at(page, file, matches!(self.clipboard.first(), Some(Clip::File(_))), x, y);
    }

    fn rename(&mut self) {
        if self.page == Page::Rename {
            if let Some(clip) = &self.rename_target {
                match files::rename(clip, self.rename_text.as_bytes()) {
                    Ok(()) => self.open(Page::Files),
                    Err(crate::sysabi::EEXIST) => {
                        self.notice = Some(("Ce nom existe déjà", "Name already exists"))
                    }
                    Err(_) => self.notice = Some(("Renommage impossible", "Unable to rename")),
                }
            }
            return;
        }
        let Some(Row {
            item: Item::Node(entry),
            ..
        }) = self.rows.get(self.selected)
        else {
            return;
        };
        match files::capture(&entry.path, files::Transfer::Cut) {
            Ok(clip) => {
                self.rename_text = String::from_utf8_lossy(&entry.name).into_owned();
                self.rename_target = Some(clip);
                self.open(Page::Rename);
            }
            Err(_) => self.notice = Some(("Source introuvable", "Source unavailable")),
        }
    }

    fn info(&mut self) {
        let Some(Row {
            item: Item::Node(entry),
            ..
        }) = self.rows.get(self.selected)
        else {
            return;
        };
        match files::stat(&entry.path) {
            Ok(stat) => {
                self.preview_name = label(self.english, "Informations", "Get info").into();
                let path = String::from_utf8_lossy(&entry.path);
                let unit = match stat.kind {
                    Kind::Dir => label(self.english, "élément(s)", "item(s)"),
                    Kind::File => label(self.english, "octet(s)", "byte(s)"),
                };
                self.preview =
                    alloc::vec![path.into_owned(), alloc::format!("{} {unit}", stat.size),];
                self.preview_parent = Page::Files;
                self.open(Page::Preview);
            }
            Err(_) => self.notice = Some(("Source introuvable", "Source unavailable")),
        }
    }

    fn file_tab_action(&mut self, action: TabHit) {
        self.file_tabs.save(&self.directory, self.selected, self.offset);
        self.last_click = None;
        match action {
            TabHit::Dismiss => { self.file_tabs.dismiss(); return; }
            TabHit::Add => {
                let mut destinations = alloc::vec![Vec::new()];
                if let Ok(entries) = files::list(b"") {
                    for name in ["Documents", "Images", "Téléchargements"] {
                        if let Some(entry) = entries.iter().find(|entry| entry.kind == Kind::Dir && entry.name == name.as_bytes()) {
                            destinations.push(entry.path.clone());
                        }
                    }
                }
                self.file_tabs.menu(destinations);
                return;
            }
            TabHit::Close => {
                if !self.file_tabs.close() { self.dismiss(true); return; }
            }
            TabHit::Destination(index) => {
                let path = self.file_tabs.destinations[index].clone();
                self.file_tabs.add(path);
            }
            TabHit::Switch(index) => self.file_tabs.switch(index),
        }
        let current = self.file_tabs.current();
        self.directory.clone_from(&current.path);
        self.selected = current.selected;
        self.offset = current.offset;
        self.notice = None;
        self.refresh();
    }

    pub fn click(&mut self, x: i32, y: i32, en: bool) -> Action {
        self.text_selected = false;
        self.english = en;
        if let Some(gate) = self.gate.as_mut() {
            match auth::click(gate.screen(), x, y) {
                Some(auth::Action::Focus(field)) => gate.field = field,
                Some(auth::Action::Submit) if gate.submit(en, (x, y)) => self.after_login(),
                _ => {}
            }
            return Action::None;
        }
        if self.page == Page::Search {
            let (sx, sy) = self.windows.native(App::Search,x,y);
            if !desktop_view::search_hit(sx,sy,self.rows.len().saturating_sub(self.offset)) {self.dismiss(true);}
        }
        self.docks.sample(x,y,&self.windows,self.home_overlay);
        let action=if let Some(menu)=self.menu.take(){
            menu.hit(x,y)
        }else if self.windows.arrange {
            if let Some(layout)=self.windows.pick_layout(x,y){self.place_window(layout);}
            else {self.windows.toggle_arrange();}
            return Action::None;
        }else if self.docks.system && self.home_overlay==desktop_view::home::Overlay::None && self.system_drop.hit(x,y) {Action::Tasks
        }else if self.home_overlay.dock_target(x,y,self.docks.apps,self.docks.system){
            self.home_overlay.click(x,y)
        }else if self.home_overlay!=desktop_view::home::Overlay::None {
            self.home_overlay=desktop_view::home::Overlay::None;
            return Action::None
        }else if self.docks.apps && let Some(app)=self.windows.restore_target(x,y){
            self.raise(app);return Action::None
        }else if self.docks.apps && let action @ (Action::Files|Action::Bin|Action::Settings|Action::Search|Action::Terminal|Action::Tasks)
            =desktop_view::dock_click(x,y) {action}
        else if let Some(app)=self.windows.hit(x,y) {
            self.raise(app);
            if let Some(key)=self.windows.chrome(app,x,y){
                match key {
                    desktop_view::Chrome::Close=>self.dismiss(true),
                    desktop_view::Chrome::Maximize=>self.place_window(WindowLayout::Max),
                    desktop_view::Chrome::Minimize=>self.dismiss(false),
                    desktop_view::Chrome::Arrange=>self.windows.toggle_arrange(),
                }
                return Action::None
            }
            if self.windows.rail_hit(app,x,y) { return Action::None; }
            if self.windows.back_hit(app,x,y) {
                self.back();
                return Action::None;
            }
            let (local_x,local_y)=self.windows.native(app,x,y);
            let immersive=self.windows.fullscreen(app);
            let (tab_x,tab_y)=self.windows.tab_origin(app).map_or((local_x,local_y),|(ox,oy)| (x-ox as i32+129,y-oy as i32+110));
            if self.page == Page::Files && (!immersive || self.windows.top_revealed)
                && let Some(hit) = self.file_tabs.hit(tab_x,tab_y) {
                self.file_tab_action(hit);
                return Action::None;
            }
            let mut action = if self.page == Page::Files {
                self.windows.file_hit(x,y)
            } else if immersive && self.page == Page::Terminal {
                Action::None
            } else if immersive && self.windows.top_revealed && y < 38 {
                Action::None
            } else {desktop_view::shell_click(self.page,local_x as u16,local_y as u16)};
            if self.page == Page::Tasks {
                let (tx,ty)=self.windows.task_point(x,y);
                let task = desktop_view::performance::command(tx, ty, self.task_metric.is_some(),self.windows.task_area().is_some());
                if task != Action::None { action = task; }
            }
            if action==Action::None && self.windows.title_hit(app,x,y) {
                self.windows.start_drag(app,x,y);
                return Action::None
            }
            if self.page==Page::Settings && action==Action::None {
                let p=self.windows.settings_point(&self.settings,x,y);
                return self.settings.click(en,p.0,p.1)
            }
            action
        }else{
            Action::None
        };
        match action {
            Action::Lock => *self=Self::new(),
            Action::Desktop => self.open(Page::Desktop),
            Action::FilePlace(index) => {
                if let Some(path) = desktop_view::file_browser::PATHS.get(index) {
                    if files::list(path.as_bytes()).is_ok() {
                        self.directory = path.as_bytes().to_vec();
                        self.open(Page::Files);
                    } else {
                        self.notice = Some(("Dossier indisponible", "Folder unavailable"));
                    }
                }
            }
            Action::Files => self.open(Page::Files),
            Action::Bin => self.open(Page::Bin),
            Action::Search => self.open(Page::Search),
            Action::Terminal => self.open(Page::Terminal),
            Action::SearchScope(i) => { if let Some(scope) = Scope::PICKS.get(i) { self.scope = *scope; self.selected = 0; self.offset = 0; self.refresh(); } }
            Action::Tasks => self.open(Page::Tasks),
            Action::TaskProcesses => self.task_metric = None,
            Action::TaskPerformance => {
                self.task_metric = Some(self.task_metric.unwrap_or(0));
                crate::uart::text("DESKTOP_TASK_PERFORMANCE\n");
            }
            Action::TaskMetric(metric) => self.task_metric = Some(metric),
            Action::Settings => self.open(Page::Settings),
            Action::Clipboard => self.open(Page::Clipboard),
            Action::ChooseClip | Action::Open => self.activate(),
            Action::Info => self.info(),
            Action::Rename => self.rename(),
            Action::ClearClips => {
                self.clipboard.clear();
                self.refresh();
            }
            Action::Copy | Action::Cut | Action::Paste | Action::Duplicate => self.transfer(action),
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
        if matches!(self.page, Page::Terminal | Page::Search) {
            if !ch.is_control() { self.insert_text(ch.encode_utf8(&mut [0; 4])); }
            return true;
        }
        if self.page == Page::Rename {
            if !ch.is_control()
                && ch != '/'
                && self.rename_text.len() + ch.len_utf8() <= crate::tmpfs::NAME_MAX
            {
                self.rename_text.push(ch);
            }
            self.notice = None;
            return true;
        }
        if self.page == Page::Settings { self.settings.type_char(ch); return true; }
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
        if matches!(self.page, Page::Terminal | Page::Search) {
            if self.text_selected { self.edit_field().clear(); } else { self.edit_field().pop(); }
            self.edited();
            return true;
        }
        if self.page == Page::Rename {
            self.rename_text.pop();
            self.notice = None;
            return true;
        }
        if self.page == Page::Settings { self.settings.erase(); return true; }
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
        self.text_selected = false;
        if self.page == Page::Terminal { self.terminal.submit(en); return true; }
        if self.page == Page::Settings {self.settings.enter(en);return true;}
        if self.page == Page::Rename {
            self.rename();
        } else if self.pending_purge {
            self.file_action(Action::Purge);
        } else {
            self.activate();
        }
        self.page != Page::Settings
    }

    pub(crate) fn monitor_is_open(&self) -> bool {
        self.gate.is_none() && self.windows.is_open(App::Tasks)
    }

    /// A minimized or fully covered window still takes a sample, without painting.
    pub(crate) fn sample_monitor(&mut self, view: &mut View, english: bool) -> bool {
        let network_changed=self.page==Page::Settings && self.settings.refresh_network();
        if !self.monitor_is_open() { return network_changed; }
        let sampled = view.performance.update(self.task_metric);
        if !self.windows.exposed(App::Tasks) { return network_changed; }
        let mut changed = sampled && self.task_metric.is_some();
        if self.task_metric.is_none() && (sampled || self.tasks.is_empty() || self.english != english) {
            let processes = crate::desktop_tools::processes(english);
            changed = self.tasks != processes;
            if changed { self.tasks = processes; }
            if self.page == Page::Tasks {
                self.offset = self.offset.min(self.tasks.len().saturating_sub(self.visible_rows()));
            } else {
                let nav = &mut self.navigation[App::Tasks as usize];
                let visible=if self.windows.task_area().is_some(){desktop_view::fullscreen::PROCESS_ROWS}else{VISIBLE};
                nav.offset = nav.offset.min(self.tasks.len().saturating_sub(visible));
            }
        }
        if self.page != Page::Tasks {
            let offset = self.navigation[App::Tasks as usize].offset.min(self.tasks.len());
            let area = self.windows.task_area();
            let visible = if area.is_some() {desktop_view::fullscreen::PROCESS_ROWS} else {VISIBLE};
            let mut rows = [""; desktop_view::fullscreen::ROWS];
            let count = (self.tasks.len() - offset).min(visible);
            for (row, task) in rows.iter_mut().zip(&self.tasks[offset..]) { *row = &task.label; }
            view.background_monitor(&rows[..count], &self.tasks[offset..offset+count],self.tasks.len(),area,english);
        }
        changed || network_changed
    }

    pub(crate) fn settings_sampling(&self)->bool {self.page==Page::Settings && self.settings.network_visible()}

    pub fn special(&mut self, usage: u8, mods: u8, en: bool) -> bool {
        self.english = en;
        if let Some(gate) = self.gate.as_mut() {
            // A clipboard chord must neither copy credentials nor type its final letter.
            if mods & (8 | 32) != 0 { return true; }
            if usage == 0x2b {
                gate.cycle(mods & 3 != 0);
                return true;
            }
            return false;
        }
        if mods == 0 && (usage == 0x44 || usage == 0x29 && self.windows.immersive()) {
            if self.windows.focused().is_some() {
                self.place_window(WindowLayout::Fullscreen);
                self.file_tabs.dismiss();
                self.menu = None;
                return true;
            }
        }
        if usage == 0x04 && mods & 8 != 0 && mods & 3 != 0 && !self.windows.immersive() {
            self.home_overlay = if self.home_overlay==desktop_view::home::Overlay::Quick {desktop_view::home::Overlay::None} else {desktop_view::home::Overlay::Quick};
            return true;
        }
        if self.home_overlay==desktop_view::home::Overlay::Quick && usage==0x17 && mods==0 {
            self.open(Page::Tasks);return true;
        }
        if usage == 0x29 && mods == 0 && self.home_overlay != desktop_view::home::Overlay::None {
            self.home_overlay = desktop_view::home::Overlay::None;
            return true;
        }
        if usage == 0x19 && mods == 32 {
            self.menu = None;
            self.open(Page::Clipboard);
            return true;
        }
        if !self.file_tabs.destinations.is_empty() {
            self.file_tabs.dismiss();
            if usage == 0x29 { return true; }
        }
        if self.menu.is_some() {
            self.menu = None;
            return true;
        }
        if matches!(self.page, Page::Terminal | Page::Search) && matches!(mods, 8 | 32)
            && matches!(usage, 0x04 | 0x06 | 0x1b | 0x19) {
            self.text_shortcut(usage);
            return true;
        }
        match usage {
            0x2b | 0x4f | 0x50 | 0x51 | 0x52 if self.page==Page::Settings && mods & !3==0 && self.settings.network_key(usage, mods & 3 != 0) => {}
            0x09 if matches!(mods,8 | 32) && self.page == Page::Settings => self.settings.focus_search(),
            0x3d | 0xf0 => self.open(Page::Search),
            0x2c if mods == 32 => self.open(Page::Search),
            0x1e..=0x21 if self.page == Page::Search && matches!(mods, 8 | 32) => {
                self.scope = Scope::PICKS[(usage - 0x1e) as usize]; self.selected = 0; self.offset = 0; self.refresh();
            }
            0x29 if self.page == Page::Search && self.scope != Scope::All => {
                self.scope = Scope::All; self.selected = 0; self.offset = 0; self.refresh();
            }
            0x2b if mods == 16 || mods == 8 => {
                let next=self.windows.next_visible();
                if let Some(app)=next{self.raise(app);}
            }
            0x10 if mods == 8 && self.windows.focused().is_some() => self.dismiss(false),
            0x1a if mods == 8 && self.windows.focused().is_some() => self.dismiss(true),
            0x28 if mods == 8 => self.place_window(WindowLayout::Max),
            0x50 if mods == 8 => self.place_window(WindowLayout::Left),
            0x4f if mods == 8 => self.place_window(WindowLayout::Right),
            0x17 if mods == 8 => self.open(Page::Terminal),
            0x29 if mods & 8 != 0 && mods & 3 != 0 => self.open(Page::Tasks),
            0x2b if self.page == Page::Tasks => self.task_metric = if self.task_metric.is_none() { Some(0) } else { None },
            0x4f | 0x50 if self.page == Page::Tasks && self.task_metric.is_some() => {
                let step = if usage == 0x4f { 1 } else { 3 };
                self.task_metric = Some((self.task_metric.unwrap_or(0) + step) % 4);
            }
            0x51 if self.page == Page::Tasks && self.task_metric.is_none() => self.offset = (self.offset + 1).min(self.tasks.len().saturating_sub(self.visible_rows())),
            0x52 if self.page == Page::Tasks && self.task_metric.is_none() => self.offset = self.offset.saturating_sub(1),
            0x51 | 0x52 if self.page == Page::Tasks => {},
            0x2c if mods & 8 != 0 && mods & 3 != 0 => self.open(Page::Search),
            0x2c if mods == 8 => {
                self.home_overlay.apps();
            }
            0x0f if mods & 8 != 0 => {
                *self = Self::new();
            }
            0x19 if self.page == Page::Files && mods & 8 != 0 && mods & 3 != 0 => {
                self.open(Page::Clipboard)
            }
            0x06 | 0x1b | 0x19 if self.page == Page::Files && mods == 8 => {
                self.transfer(match usage {
                    0x06 => Action::Copy,
                    0x1b => Action::Cut,
                    _ => Action::Paste,
                })
            }
            0x29 if self.page == Page::Settings && self.settings.escape() => {}
            0x29 => self.back(),
            0x50 | 0x4f | 0x51 | 0x52 if self.page == Page::Files => {
                let down = matches!(usage, 0x4f | 0x51);
                let steps = if matches!(usage,0x51|0x52) { desktop_view::file_browser::columns(self.windows.file_area()) } else { 1 };
                for _ in 0..steps { self.move_selection(down); }
            }
            0x52 | 0x51 if self.page != Page::Settings => self.move_selection(usage == 0x51),
            0x4c if self.page == Page::Files => self.file_action(Action::Trash),
            _ => return false,
        }
        true
    }
}
