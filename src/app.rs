//! Window, keyboard / mouse input and application state.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::actions;
use crate::apps::App;
use crate::icons::{cache_key, Pixels};
use crate::index::{FileHit, FileIndex};
use crate::render::{self, MenuView, Renderer, Theme, View};
use crate::results::{self, Context, Item, Kind};
use crate::settings::{self, Settings};
use crate::shell;
use crate::sources::{self, Bookmark, OpenWindow};
use crate::store::{self, Clip, Recent, Usage};
use crate::workers::{self, Event, IndexCommand, SearchRequest, Ui};

pub const CLASS: PCWSTR = w!("BlinkseekWindow");
pub const WM_APP_SHOW: u32 = WM_APP + 1;
const WM_APP_EVENT: u32 = WM_APP + 2;
const WM_APP_TRAY: u32 = WM_APP + 3;
const WM_APP_HOOK: u32 = WM_APP + 4;
const TIMER_CARET: usize = 1;
const TIMER_PASTE: usize = 3;
const TIMER_ANIM: usize = 4;
const FADE_MS: f32 = 120.0;
const HOTKEY_SEARCH: usize = 1;
const HOTKEY_CLIPBOARD: usize = 2;

/// Win32 calls that can re-enter the window procedure, run after the state borrow is released.
enum Effect {
    Show(&'static str),
    Hide,
    Launch { target: String, args: String, admin: bool },
    Reveal(String),
    System(String),
    Command(String),
    Registry(String),
    Service(String, String),
    Copy(String),
    Paste(String),
    Preferences,
    Switch(isize),
    Quit,
}

struct State {
    hwnd: HWND,
    settings: Settings,
    usage: Usage,
    clips: Vec<Clip>,
    apps: Vec<App>,
    apps_scanned: Instant,
    index: Arc<FileIndex>,
    autostart: bool,
    first_run: bool,

    query: Vec<char>,
    caret: usize,
    anchor: usize,
    caret_visible: bool,
    items: Vec<Item>,
    active: usize,
    scroll: f32,
    confirm: Option<String>,
    menu: Option<usize>,
    files: Vec<FileHit>,
    services: Vec<(String, String, bool)>,
    hashes: (String, String),
    size_of: Option<(String, u64)>,

    visible: bool,
    shown_at: Instant,
    previous: HWND,
    pending_paste: HWND,
    mouse: (i32, i32),
    surrogate: Option<u16>,

    renderer: Renderer,
    target: Option<ID2D1HwndRenderTarget>,
    icons: HashMap<String, Option<Rc<Pixels>>>,
    requested: HashSet<String>,

    ui: Ui,
    events: Receiver<Event>,
    search_tx: Sender<SearchRequest>,
    apps_tx: Sender<()>,
    icons_tx: Sender<(String, String)>,
    index_tx: Sender<IndexCommand>,
    search_id: u64,
    hotkey: String,
    taskbar_created: u32,

    windows: Vec<OpenWindow>,
    bookmarks: Vec<Bookmark>,
    bookmarks_tx: Sender<()>,
    contents: Vec<FileHit>,
    contents_busy: bool,
    contents_tx: Sender<(u64, String)>,

    /// Current window height and highlight position; the timer moves them to where they belong.
    height: f32,
    highlight: f32,
    fade: Option<Instant>,
    animating: std::cell::Cell<bool>,
}

fn system_animations() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut BOOL as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

fn set_alpha(hwnd: HWND, alpha: u8) {
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

fn system_dark() -> bool {
    let mut value = 1u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    ok.0 != 0 || value == 0
}

fn theme_for(setting: &str) -> Theme {
    match setting {
        "dark" => render::DARK,
        "light" => render::LIGHT,
        _ if system_dark() => render::DARK,
        _ => render::LIGHT,
    }
}

fn apply_frame(hwnd: HWND, theme: &Theme) {
    unsafe {
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
        let dark = BOOL::from(theme.dark);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        let line = theme.line;
        let border = COLORREF(((line & 0xFF) << 16) | (line & 0xFF00) | (line >> 16));
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
    }
}

fn status_text(index: &FileIndex) -> String {
    let n = index.count();
    let count = if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{}K", n / 1_000)
    } else {
        n.to_string()
    };
    if !index.ready.load(Ordering::SeqCst) {
        "Indexing your drives…".into()
    } else if index.building.load(Ordering::SeqCst) {
        format!("{count} items · refreshing")
    } else {
        format!("{count} items indexed")
    }
}

impl State {
    fn invalidate(&self) {
        if self.visible {
            let moving = self.fade.is_some()
                || self.height != self.wanted_height()
                || self.highlight != render::row_top(&self.items, self.active);
            unsafe {
                if moving && !self.animating.replace(true) {
                    SetTimer(self.hwnd, TIMER_ANIM, 15, None);
                }
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn wanted_height(&self) -> f32 {
        render::wanted_height(&self.items, self.active, self.menu.is_some())
    }

    fn animations(&self) -> bool {
        self.settings.animations && system_animations()
    }

    /// One animation frame. Returns the new height; the caller resizes the window outside the state borrow.
    fn step(&mut self) -> f32 {
        let smooth = self.animations();
        let approach = |from: f32, to: f32| if !smooth || (to - from).abs() < 1.0 { to } else { from + (to - from) * 0.4 };
        let (height, highlight) = (self.wanted_height(), render::row_top(&self.items, self.active));
        self.height = approach(self.height, height);
        self.highlight = approach(self.highlight, highlight);
        if let Some(started) = self.fade {
            let t = if smooth { (started.elapsed().as_millis() as f32 / FADE_MS).min(1.0) } else { 1.0 };
            set_alpha(self.hwnd, (t * 255.0) as u8);
            if t >= 1.0 {
                self.fade = None;
            }
        }
        if self.fade.is_none() && self.height == height && self.highlight == highlight {
            self.animating.set(false);
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_ANIM);
            }
        }
        self.height
    }

    fn resized(&mut self, width: u32, height: u32) {
        if let Some(target) = &self.target {
            if unsafe { target.Resize(&D2D_SIZE_U { width: width.max(1), height: height.max(1) }) }.is_err() {
                self.target = None;
            }
        }
        self.invalidate();
    }

    fn query_text(&self) -> String {
        self.query.iter().collect()
    }

    /// (text, limit, recent, folders only) the host should search files for.
    fn file_request(&self) -> Option<(String, usize, bool, bool)> {
        let q = self.query_text();
        let q = q.trim();
        if let Some(rest) = q.strip_prefix('<') {
            let rest = rest.trim();
            return Some(if rest.is_empty() { (String::new(), 40, true, false) } else { (rest.into(), 150, false, false) });
        }
        if q.starts_with(['.', '!', '>', ':', '#', '%', '$', '=', '*', '?', '/', '@', '^', '"']) || q.chars().count() < 2 {
            return None;
        }
        Some((q.into(), 60, false, false))
    }

    fn request_files(&mut self) {
        self.search_id += 1;
        self.index.generation.store(self.search_id, Ordering::SeqCst);
        match self.file_request() {
            Some((query, limit, recent, folders_only)) => {
                let _ = self.search_tx.send(SearchRequest { id: self.search_id, query, limit, recent, folders_only });
            }
            None => self.files.clear(),
        }
    }

    fn query_changed(&mut self) {
        self.active = 0;
        self.scroll = 0.0;
        self.confirm = None;
        self.menu = None;
        self.caret_visible = true;
        if !self.query.is_empty() {
            self.first_run = false;
        }
        let q = self.query_text();
        if q.starts_with('!') && !q.starts_with("!!") && self.services.is_empty() {
            workers::services(self.ui.clone());
        } else if !q.starts_with('!') {
            self.services = Vec::new();
        }
        if let Some(text) = q.trim().strip_prefix('#') {
            self.hashes = actions::hashes(text.trim());
        }
        self.request_files();
        self.contents.clear();
        self.contents_busy = false;
        if let Some(text) = q.trim().strip_prefix('"') {
            if text.trim().chars().count() >= 3 {
                self.contents_busy = true;
                let _ = self.contents_tx.send((self.search_id, text.trim().to_string()));
            }
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let query = self.query_text();
        let selected = self.items.get(self.active).map(|i| (i.title.clone(), i.subtitle.clone()));
        self.items = results::build(&Context {
            query: &query,
            apps: &self.apps,
            files: &self.files,
            services: &self.services,
            clips: &self.clips,
            usage: &self.usage,
            settings: &self.settings,
            autostart: self.autostart,
            hashes: (&self.hashes.0, &self.hashes.1),
            first_run: self.first_run,
            windows: &self.windows,
            bookmarks: &self.bookmarks,
            contents: &self.contents,
            contents_busy: self.contents_busy,
            period: store::period_of(results::local_hour(crate::index::now_unix())),
        });
        // Results that arrive late must not move a selection the user already made.
        if self.active > 0 {
            if let Some((title, sub)) = selected {
                if let Some(i) = self.items.iter().position(|i| i.title == title && i.subtitle == sub) {
                    self.active = i;
                }
            }
        }
        self.active = self.active.min(self.items.len().saturating_sub(1));
        self.selection_changed();
    }

    fn selection_changed(&mut self) {
        self.scroll = render::scroll_to(&self.items, self.active, self.scroll);
        self.size_of = self.items.get(self.active).and_then(|i| match &i.kind {
            Kind::File { path, is_dir: false, .. } => match &self.size_of {
                Some((p, s)) if p == path => Some((p.clone(), *s)),
                _ => std::fs::metadata(path).ok().map(|m| (path.clone(), m.len())),
            },
            _ => None,
        });
        // Ask for icons of the rows near the selection only.
        let from = self.active.saturating_sub(10);
        for source in self.items.iter().skip(from).take(24).filter_map(Item::icon_source) {
            // Network paths could block; they keep the generic glyph.
            if source.starts_with("\\\\") {
                continue;
            }
            let key = cache_key(source);
            if !self.icons.contains_key(&key) && self.requested.insert(key.clone()) {
                let _ = self.icons_tx.send((key, source.to_string()));
            }
        }
        self.invalidate();
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(self.hwnd, &mut ps);
            if self.target.is_none() {
                let dpi = GetDpiForWindow(self.hwnd) as f32;
                self.renderer.forget_bitmaps();
                self.target = self.renderer.window_target(self.hwnd, dpi).ok();
            }
            if let Some(target) = self.target.clone() {
                self.renderer.add_icons(&target, &self.items, &self.icons);
                let actions = self.items.get(self.active).map(Item::actions).unwrap_or_default();
                let status = status_text(&self.index);
                let view = View {
                    theme: theme_for(&self.settings.theme),
                    query: &self.query,
                    caret: self.caret,
                    anchor: self.anchor,
                    caret_visible: self.caret_visible,
                    items: &self.items,
                    active: self.active,
                    scroll: self.scroll,
                    confirming: self.confirm.is_some(),
                    menu: self.menu.map(|active| MenuView { actions: &actions, active }),
                    status: &status,
                    preview_size: self.size_of.as_ref().map(|s| s.1),
                    height: self.height,
                    highlight: self.highlight,
                };
                target.BeginDraw();
                let drawn = self.renderer.draw(&target, &view);
                if target.EndDraw(None, None).is_err() || drawn.is_err() {
                    self.target = None;
                }
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn show(&mut self, mode: &str) {
        if !self.visible {
            self.previous = unsafe { GetForegroundWindow() };
        }
        self.visible = true;
        self.shown_at = Instant::now();
        self.query = mode.chars().collect();
        self.caret = self.query.len();
        self.anchor = self.caret;
        self.files.clear();
        self.items.clear();
        self.autostart = shell::autostart_enabled();
        self.windows = sources::open_windows();
        if self.settings.bookmarks {
            let _ = self.bookmarks_tx.send(());
        }
        self.query_changed();
        // Open at the right size, then fade in.
        self.height = self.wanted_height();
        self.highlight = render::row_top(&self.items, self.active);
        self.fade = self.animations().then(Instant::now);
        set_alpha(self.hwnd, if self.fade.is_some() { 0 } else { 255 });
        self.invalidate();
        if self.apps_scanned.elapsed().as_secs() > 15 * 60 {
            self.apps_scanned = Instant::now();
            let _ = self.apps_tx.send(());
        }
        unsafe {
            SetTimer(self.hwnd, TIMER_CARET, GetCaretBlinkTime().clamp(300, 1200), None);
        }
    }

    /// Releases the surface and bitmaps so a hidden launcher holds as little as possible.
    fn hidden(&mut self) {
        self.visible = false;
        self.menu = None;
        self.target = None;
        self.renderer.forget_bitmaps();
        self.items = Vec::new();
        self.files = Vec::new();
        self.services = Vec::new();
        self.windows = Vec::new();
        self.contents = Vec::new();
        self.size_of = None;
        self.first_run = false;
        self.fade = None;
        self.animating.set(false);
        if self.icons.len() > 200 {
            self.icons.clear();
            self.requested.clear();
        }
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_CARET);
            let _ = KillTimer(self.hwnd, TIMER_ANIM);
        }
    }

    fn toggle(&mut self, id: &str) {
        match id {
            "autostart" => self.autostart = shell::set_autostart(!self.autostart),
            "clipboard" => {
                self.settings.clipboard_history = !self.settings.clipboard_history;
                if !self.settings.clipboard_history {
                    self.clips.clear();
                    settings::write_json("clipboard.json", &self.clips);
                }
            }
            "bookmarks" => {
                self.settings.bookmarks = !self.settings.bookmarks;
                let _ = self.bookmarks_tx.send(());
            }
            "animations" => self.settings.animations = !self.settings.animations,
            "dotfolders" => self.settings.index_dot_folders = !self.settings.index_dot_folders,
            "removable" => self.settings.index_removable_drives = !self.settings.index_removable_drives,
            "network" => self.settings.index_network_drives = !self.settings.index_network_drives,
            "theme" => {
                self.settings.theme = match self.settings.theme.as_str() {
                    "system" => "dark",
                    "dark" => "light",
                    _ => "system",
                }
                .into();
                apply_frame(self.hwnd, &theme_for(&self.settings.theme));
            }
            _ => {}
        }
        if id != "autostart" {
            settings::save(&self.settings);
        }
        if matches!(id, "removable" | "network" | "dotfolders" | "folders" | "reindex") {
            let _ = self.index_tx.send(IndexCommand::Rebuild(Box::new(self.settings.clone())));
        }
        if self.visible {
            self.rebuild();
        }
    }

    fn bindings(&self) -> Vec<(String, usize)> {
        let s = &self.settings;
        s.search_hotkeys
            .iter()
            .map(|k| (k.clone(), HOTKEY_SEARCH))
            .chain(s.clipboard_hotkeys.iter().map(|k| (k.clone(), HOTKEY_CLIPBOARD)))
            .collect()
    }

    /// (Re)binds the shortcuts and refreshes everything that names them.
    fn bind_hotkeys(&mut self) {
        let active = crate::hotkey::register(self.hwnd, &self.bindings(), WM_APP_HOOK);
        self.hotkey = self.settings.search_hotkeys.iter().find(|k| active.contains(k)).cloned().unwrap_or_else(|| "no shortcut".into());
        shell::set_tray_tip(self.hwnd, &format!("Blinkseek ({})", self.hotkey));
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            settings: self.settings.clone(),
            theme: theme_for(&self.settings.theme),
            autostart: self.autostart,
            status: status_text(&self.index),
            clips: self.clips.len(),
        }
    }

    fn set_query(&mut self, text: &str) {
        self.query = text.chars().collect();
        self.caret = self.query.len();
        self.anchor = self.caret;
        self.query_changed();
    }

    fn execute(&mut self, action: &str, effects: &mut Vec<Effect>) {
        let Some(item) = self.items.get(self.active).cloned() else { return };
        self.menu = None;
        if let Kind::System { id, confirm: true } = &item.kind {
            if action == "open" && self.confirm.as_deref() != Some(id) {
                self.confirm = Some(id.clone());
                self.invalidate();
                return;
            }
        }
        if action == "open" {
            if let Some(key) = item.usage_key() {
                self.usage.record(&key, &self.query_text());
                let recent = match &item.kind {
                    Kind::App { target, args, .. } => Some(("app", target.clone(), args.clone())),
                    Kind::File { path, is_dir, .. } => Some(("file", path.clone(), if *is_dir { "dir".into() } else { String::new() })),
                    Kind::System { id, .. } => Some(("system", id.clone(), String::new())),
                    Kind::Url { url } if item.section == "Bookmarks" => Some(("url", url.clone(), String::new())),
                    _ => None,
                };
                if let Some((kind, target, args)) = recent {
                    self.usage.remember(Recent { kind: kind.into(), name: item.title.clone(), target, args });
                }
                settings::write_json("usage.json", &self.usage);
            }
        }

        let hide_then = |effects: &mut Vec<Effect>, e: Effect| {
            effects.push(Effect::Hide);
            effects.push(e);
        };
        let copy = |effects: &mut Vec<Effect>, text: String| {
            effects.push(Effect::Copy(text));
            effects.push(Effect::Hide);
        };
        match (&item.kind, action) {
            (Kind::App { path, .. }, "copy_path") => copy(effects, path.clone()),
            (Kind::Url { url }, "copy_path") => copy(effects, url.clone()),
            (Kind::Window { hwnd, .. }, "close") => {
                sources::close_window(*hwnd);
                self.windows.retain(|w| w.hwnd != *hwnd);
                self.rebuild();
            }
            (Kind::Window { hwnd, .. }, _) => hide_then(effects, Effect::Switch(*hwnd)),
            (Kind::File { path, .. }, "copy_path") => copy(effects, path.clone()),
            (Kind::File { .. }, "copy_name") => copy(effects, item.title.clone()),
            (Kind::Cmd { command }, "copy_path") => copy(effects, command.clone()),
            (Kind::Registry { path }, "copy_path") => copy(effects, path.clone()),
            (Kind::App { path, .. } | Kind::File { path, .. }, "reveal") => hide_then(effects, Effect::Reveal(path.clone())),
            (Kind::App { target, args, path }, _) => {
                let admin = action == "admin";
                // Elevation needs the real program, not the shell alias.
                let target = if admin && !path.is_empty() { path.clone() } else { target.clone() };
                hide_then(effects, Effect::Launch { target, args: args.clone(), admin });
            }
            (Kind::File { path, .. } | Kind::OpenPath { path }, _) => {
                hide_then(effects, Effect::Launch { target: path.clone(), args: String::new(), admin: false })
            }
            (Kind::Url { url }, _) => hide_then(effects, Effect::Launch { target: url.clone(), args: String::new(), admin: false }),
            (Kind::System { id, .. }, _) => hide_then(effects, Effect::System(id.clone())),
            (Kind::Value { value, .. }, _) => copy(effects, value.clone()),
            (Kind::Cmd { command }, _) => hide_then(effects, Effect::Command(command.clone())),
            (Kind::Registry { path }, _) => hide_then(effects, Effect::Registry(path.clone())),
            (Kind::Service { name, running }, _) => {
                let verb = match action {
                    "open" if *running => "stop",
                    "open" => "start",
                    other => other,
                };
                hide_then(effects, Effect::Service(name.clone(), verb.into()));
            }
            (Kind::Clip { text, .. }, "copy_text") => copy(effects, text.clone()),
            (Kind::Clip { text, .. }, "delete") => {
                self.clips.retain(|c| &c.text != text);
                settings::write_json("clipboard.json", &self.clips);
                self.rebuild();
            }
            (Kind::Clip { .. }, "clear") => {
                self.clips.clear();
                settings::write_json("clipboard.json", &self.clips);
                self.rebuild();
            }
            (Kind::Clip { text, .. }, _) => effects.push(Effect::Paste(text.clone())),
            (Kind::Toggle { id, .. }, _) => self.toggle(id),
            (Kind::Action { id }, _) => match id.as_str() {
                "quit" => effects.push(Effect::Quit),
                "open_settings" => hide_then(effects, Effect::Preferences),
                "theme" | "reindex" => self.toggle(id),
                other => {
                    if let Some(q) = other.strip_prefix("query:") {
                        self.set_query(q);
                    }
                }
            },
            (Kind::Info, _) => {}
        }
    }

    // -------------------------------------------------------------- input

    fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    fn insert(&mut self, text: &str) {
        let (a, b) = self.selection();
        let clean: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        let room = 600usize.saturating_sub(self.query.len() - (b - a));
        let clean = &clean[..clean.len().min(room)];
        self.query.splice(a..b, clean.iter().copied());
        self.caret = a + clean.len();
        self.anchor = self.caret;
        self.query_changed();
    }

    fn word_left(&self, mut i: usize) -> usize {
        while i > 0 && !self.query[i - 1].is_alphanumeric() {
            i -= 1;
        }
        while i > 0 && self.query[i - 1].is_alphanumeric() {
            i -= 1;
        }
        i
    }

    fn word_right(&self, mut i: usize) -> usize {
        let n = self.query.len();
        while i < n && self.query[i].is_alphanumeric() {
            i += 1;
        }
        while i < n && !self.query[i].is_alphanumeric() {
            i += 1;
        }
        i
    }

    fn move_selection(&mut self, delta: isize) {
        let n = self.items.len() as isize;
        if n == 0 {
            return;
        }
        let next = self.active as isize + delta;
        // Arrows wrap around, paging stops at the ends.
        self.active = if delta.abs() == 1 { next.rem_euclid(n) } else { next.clamp(0, n - 1) } as usize;
        self.confirm = None;
        self.selection_changed();
    }

    fn key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool, effects: &mut Vec<Effect>) {
        self.caret_visible = true;
        if let Some(active) = self.menu {
            let actions = self.items.get(self.active).map(Item::actions).unwrap_or_default();
            let n = actions.len().max(1);
            match vk {
                VK_ESCAPE => self.menu = None,
                VK_K if ctrl => self.menu = None,
                VK_DOWN => self.menu = Some((active + 1) % n),
                VK_UP => self.menu = Some((active + n - 1) % n),
                VK_RETURN => {
                    if let Some(a) = actions.get(active) {
                        self.execute(a.0, effects);
                    }
                }
                _ if ctrl => {
                    let pressed = char::from_u32(u32::from(vk.0));
                    if let Some(a) = actions.iter().find(|a| a.2.is_some() && a.2 == pressed) {
                        self.execute(a.0, effects);
                    }
                }
                _ => {}
            }
            self.invalidate();
            return;
        }

        let len = self.query.len();
        let (a, b) = self.selection();
        let mut moved = None;
        match vk {
            VK_ESCAPE => {
                if self.query.is_empty() {
                    effects.push(Effect::Hide);
                } else {
                    self.set_query("");
                }
            }
            VK_RETURN => {
                if ctrl {
                    let secondary = match self.items.get(self.active).map(|i| &i.kind) {
                        Some(Kind::File { .. }) => "reveal",
                        Some(Kind::App { path, .. }) if !path.is_empty() => if shift { "admin" } else { "reveal" },
                        Some(Kind::Cmd { .. } | Kind::Registry { .. }) => "copy_path",
                        _ => "open",
                    };
                    self.execute(secondary, effects);
                } else {
                    self.execute("open", effects);
                }
            }
            VK_DOWN => self.move_selection(1),
            VK_UP => self.move_selection(-1),
            VK_TAB => self.move_selection(if shift { -1 } else { 1 }),
            VK_N if ctrl => self.move_selection(1),
            VK_P if ctrl => self.move_selection(-1),
            VK_NEXT => self.move_selection(6),
            VK_PRIOR => self.move_selection(-6),
            VK_OEM_COMMA if ctrl => {
                effects.push(Effect::Hide);
                effects.push(Effect::Preferences);
            }
            VK_K if ctrl => {
                if self.items.get(self.active).is_some_and(|i| !i.actions().is_empty()) {
                    self.menu = Some(0);
                }
            }
            VK_BACK => {
                if a == b && a > 0 {
                    self.anchor = if ctrl { self.word_left(a) } else { a - 1 };
                }
                if self.anchor != self.caret {
                    self.insert("");
                }
            }
            VK_DELETE => {
                if a == b && b < len {
                    self.anchor = if ctrl { self.word_right(b) } else { b + 1 };
                }
                if self.anchor != self.caret {
                    self.insert("");
                }
            }
            VK_LEFT => moved = Some(if ctrl { self.word_left(self.caret) } else if a != b && !shift { a } else { self.caret.saturating_sub(1) }),
            VK_RIGHT => moved = Some(if ctrl { self.word_right(self.caret) } else if a != b && !shift { b } else { (self.caret + 1).min(len) }),
            VK_HOME => moved = Some(0),
            VK_END => moved = Some(len),
            VK_A if ctrl => {
                self.anchor = 0;
                self.caret = len;
            }
            VK_C | VK_X if ctrl && a != b => {
                actions::set_clipboard(self.hwnd, &self.query[a..b].iter().collect::<String>());
                if vk == VK_X {
                    self.insert("");
                }
            }
            VK_V if ctrl => {
                if let Some(text) = actions::get_clipboard(self.hwnd, false) {
                    self.insert(&text.replace(['\r', '\n', '\t'], " "));
                }
            }
            _ => {}
        }
        if let Some(to) = moved {
            self.caret = to;
            if !shift {
                self.anchor = to;
            }
        }
        self.invalidate();
    }

    fn drain_events(&mut self) {
        let mut rebuild = false;
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Files { id, hits } if id == self.search_id && self.visible => {
                    self.files = hits;
                    rebuild = true;
                }
                Event::Files { .. } => {}
                Event::Contents { id, hits } if id == self.search_id && self.visible => {
                    self.contents = hits;
                    self.contents_busy = false;
                    rebuild = true;
                }
                Event::Contents { .. } => {}
                Event::Bookmarks(list) => {
                    self.bookmarks = list;
                    rebuild = true;
                }
                Event::Apps(apps) => {
                    self.apps = apps;
                    rebuild = true;
                }
                Event::Icon { key, pixels } => {
                    self.requested.remove(&key);
                    self.icons.insert(key, pixels.map(Rc::new));
                    self.invalidate();
                }
                Event::IndexStatus => {
                    if self.visible && !self.index.building.load(Ordering::SeqCst) {
                        self.request_files();
                    }
                    self.invalidate();
                }
                Event::Services(list) => {
                    self.services = list;
                    rebuild = true;
                }
            }
        }
        if rebuild && self.visible {
            self.rebuild();
        }
    }
}

/// What the settings window draws from.
pub struct Snapshot {
    pub settings: Settings,
    pub theme: Theme,
    pub autostart: bool,
    pub status: String,
    pub clips: usize,
}

pub fn snapshot() -> Option<Snapshot> {
    with(|s| s.snapshot())
}

pub fn toggle_setting(id: &str) {
    with(|s| s.toggle(id));
}

/// Changes that are not a simple toggle. `reindex` rebuilds the file index afterwards.
pub fn change_settings(reindex: bool, change: impl FnOnce(&mut Settings)) {
    with(|s| {
        change(&mut s.settings);
        s.toggle(if reindex { "folders" } else { "saved" });
        apply_frame(s.hwnd, &theme_for(&s.settings.theme));
    });
}

pub fn clear_clipboard() {
    with(|s| {
        s.clips.clear();
        settings::write_json("clipboard.json", &s.clips);
    });
}

pub fn refresh_autostart() {
    with(|s| s.autostart = shell::autostart_enabled());
}

/// Released while the settings window records, so pressing a current shortcut records it instead.
pub fn suspend_hotkeys() {
    with(|s| crate::hotkey::unregister(s.hwnd));
}

pub fn resume_hotkeys() {
    with(State::bind_hotkeys);
}

pub fn quit() {
    if let Some(hwnd) = with(|s| s.hwnd) {
        apply(hwnd, vec![Effect::Quit]);
    }
}

/// Centres the launcher near the top of the monitor that holds the mouse pointer.
fn place(hwnd: HWND) {
    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let area = info.rcWork;
        // Move onto the monitor first so the window picks up its DPI.
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, area.left + 1, area.top + 1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (w, h) = ((render::WIDTH * scale).round() as i32, (render::HEIGHT * scale).round() as i32);
        let x = area.left + (area.right - area.left - w) / 2;
        let y = area.top + ((area.bottom - area.top) as f32 * 0.16) as i32;
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y.min(area.bottom - h).max(area.top), w, h, SWP_NOACTIVATE);
    }
}

fn force_foreground(hwnd: HWND) {
    unsafe {
        if !SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() != hwnd {
            // A neutral key tap lets this process take the foreground when the shortcut came through the hook.
            let input = [INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), ..Default::default() } },
            }];
            SendInput(&input, std::mem::size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = SetFocus(hwnd);
    }
}

fn apply(hwnd: HWND, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Show(mode) => {
                place(hwnd);
                let height = with(|s| {
                    apply_frame(hwnd, &theme_for(&s.settings.theme));
                    s.show(mode);
                    s.height
                });
                if let Some(height) = height {
                    set_height(hwnd, height);
                }
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                force_foreground(hwnd);
            }
            Effect::Hide => {
                with(State::hidden);
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            Effect::Launch { target, args, admin } => actions::launch(&target, &args, admin),
            Effect::Reveal(path) => actions::reveal(&path),
            Effect::System(id) => actions::system(&id),
            Effect::Command(c) => actions::run_command(&c),
            Effect::Registry(p) => actions::open_registry(&p),
            Effect::Service(name, action) => actions::control_service(&name, &action),
            Effect::Copy(text) => actions::set_clipboard(hwnd, &text),
            Effect::Paste(text) => {
                actions::set_clipboard(hwnd, &text);
                let previous = with(|s| {
                    s.pending_paste = s.previous;
                    s.previous
                });
                apply(hwnd, vec![Effect::Hide]);
                unsafe {
                    if let Some(p) = previous {
                        let _ = SetForegroundWindow(p);
                    }
                    SetTimer(hwnd, TIMER_PASTE, 150, None);
                }
            }
            Effect::Preferences => crate::prefs::open(),
            Effect::Switch(window) => sources::switch_to(window),
            Effect::Quit => unsafe {
                let _ = DestroyWindow(hwnd);
            },
        }
    }
}

/// Never call while the state is borrowed: resizing sends WM_SIZE straight back.
fn set_height(hwnd: HWND, height: f32) {
    unsafe {
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (w, h) = ((render::WIDTH * scale).round() as i32, (height * scale).round() as i32);
        let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn run_effects(hwnd: HWND, f: impl FnOnce(&mut State, &mut Vec<Effect>)) {
    let mut effects = Vec::new();
    with(|s| f(s, &mut effects));
    apply(hwnd, effects);
}

fn point(lparam: LPARAM) -> (i32, i32) {
    (i32::from((lparam.0 & 0xFFFF) as i16), i32::from(((lparam.0 >> 16) & 0xFFFF) as i16))
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let toggle = |kind: usize| {
        let (visible, foreground) = (IsWindowVisible(hwnd).as_bool(), GetForegroundWindow() == hwnd);
        if kind == HOTKEY_CLIPBOARD {
            apply(hwnd, vec![Effect::Show("*")]);
        } else if visible && foreground {
            apply(hwnd, vec![Effect::Hide]);
        } else {
            apply(hwnd, vec![Effect::Show("")]);
        }
    };
    match message {
        WM_PAINT => {
            if with(State::paint).is_none() {
                return DefWindowProcW(hwnd, message, wparam, lparam);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            let (w, h) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            with(|s| s.resized(w, h));
        }
        WM_APP_EVENT => {
            with(State::drain_events);
            crate::prefs::refresh();
        }
        // wParam 1 comes from a second launch with --settings.
        WM_APP_SHOW if wparam.0 == 1 => apply(hwnd, vec![Effect::Preferences]),
        WM_APP_SHOW => apply(hwnd, vec![Effect::Show("")]),
        WM_HOTKEY => toggle(wparam.0 / 100),
        WM_APP_HOOK => toggle(wparam.0),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Ignore the focus churn in the first instants after being summoned.
                let hide = with(|s| s.visible && s.shown_at.elapsed().as_millis() > 200).unwrap_or(false);
                if hide {
                    apply(hwnd, vec![Effect::Hide]);
                }
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if wparam.0 != VK_F4.0 as usize => {
            let down = |k: VIRTUAL_KEY| GetKeyState(i32::from(k.0)) < 0;
            // AltGr reports Ctrl+Alt; it types characters and must not trigger shortcuts.
            let ctrl = down(VK_CONTROL) && !down(VK_MENU);
            run_effects(hwnd, |s, e| s.key(VIRTUAL_KEY(wparam.0 as u16), ctrl, down(VK_SHIFT), e));
        }
        WM_CHAR => {
            with(|s| {
                let unit = wparam.0 as u16;
                if s.menu.is_some() {
                    return;
                }
                if (0xD800..0xDC00).contains(&unit) {
                    s.surrogate = Some(unit);
                    return;
                }
                let units: Vec<u16> = s.surrogate.take().into_iter().chain([unit]).collect();
                let text = String::from_utf16_lossy(&units);
                if text.chars().all(|c| !c.is_control()) {
                    s.insert(&text);
                }
            });
        }
        WM_MOUSEMOVE => {
            let p = point(lparam);
            with(|s| {
                if s.mouse == p {
                    return;
                }
                s.mouse = p;
                let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
                let (x, y) = (p.0 as f32 / scale, p.1 as f32 / scale);
                if s.menu.is_some() {
                    let n = s.items.get(s.active).map_or(0, |i| i.actions().len());
                    if let Some(i) = render::menu_at(n, x, y) {
                        if s.menu != Some(i) {
                            s.menu = Some(i);
                            s.invalidate();
                        }
                    }
                } else if let Some(i) = render::row_at(&s.items, s.scroll, x, y, s.active) {
                    if i != s.active {
                        s.active = i;
                        s.confirm = None;
                        s.selection_changed();
                    }
                }
            });
        }
        WM_LBUTTONUP => {
            let p = point(lparam);
            run_effects(hwnd, |s, effects| {
                let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
                let (x, y) = (p.0 as f32 / scale, p.1 as f32 / scale);
                if s.menu.is_some() {
                    let actions = s.items.get(s.active).map(Item::actions).unwrap_or_default();
                    match render::menu_at(actions.len(), x, y) {
                        Some(i) => s.execute(actions[i].0, effects),
                        None => {
                            s.menu = None;
                            s.invalidate();
                        }
                    }
                } else if render::on_footer(s.height, y) {
                    if x > render::WIDTH - 130.0 && !s.items.is_empty() {
                        s.menu = Some(0);
                        s.invalidate();
                    }
                } else if let Some(i) = render::row_at(&s.items, s.scroll, x, y, s.active) {
                    s.active = i;
                    s.selection_changed();
                    s.execute("open", effects);
                }
            });
        }
        WM_MOUSEWHEEL => {
            let up = ((wparam.0 >> 16) & 0xFFFF) as i16 > 0;
            with(|s| {
                if s.menu.is_none() && !s.items.is_empty() {
                    let next = if up { s.active.saturating_sub(1) } else { (s.active + 1).min(s.items.len() - 1) };
                    s.active = next;
                    s.confirm = None;
                    s.selection_changed();
                }
            });
        }
        WM_TIMER => match wparam.0 {
            TIMER_ANIM => {
                if let Some(height) = with(State::step) {
                    set_height(hwnd, height);
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            TIMER_CARET => {
                with(|s| {
                    s.caret_visible = !s.caret_visible;
                    s.invalidate();
                });
            }
            TIMER_PASTE => {
                let _ = KillTimer(hwnd, TIMER_PASTE);
                // Only type into the window the user came from.
                if with(|s| s.pending_paste == GetForegroundWindow()).unwrap_or(false) {
                    actions::paste_keystroke();
                }
            }
            _ => {}
        },
        WM_CLIPBOARDUPDATE => {
            with(|s| {
                if !s.settings.clipboard_history {
                    return;
                }
                if let Some(text) = actions::get_clipboard(hwnd, true) {
                    if store::add_clip(&mut s.clips, &text) {
                        settings::write_json("clipboard.json", &s.clips);
                    }
                }
            });
        }
        WM_APP_TRAY => match lparam.0 as u32 {
            WM_LBUTTONUP => apply(hwnd, vec![Effect::Show("")]),
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let hotkey = with(|s| s.hotkey.clone()).unwrap_or_default();
                match shell::tray_menu(hwnd, &hotkey) {
                    shell::TRAY_OPEN => apply(hwnd, vec![Effect::Show("")]),
                    shell::TRAY_CLIPBOARD => apply(hwnd, vec![Effect::Show("*")]),
                    shell::TRAY_SETTINGS => apply(hwnd, vec![Effect::Preferences]),
                    shell::TRAY_QUIT => apply(hwnd, vec![Effect::Quit]),
                    _ => {}
                }
            }
            _ => {}
        },
        WM_DEVICECHANGE => {
            const ARRIVAL: usize = 0x8000;
            const REMOVED: usize = 0x8004;
            if wparam.0 == ARRIVAL || wparam.0 == REMOVED {
                with(|s| {
                    let _ = s.index_tx.send(IndexCommand::Rebuild(Box::new(s.settings.clone())));
                });
            }
            return LRESULT(1);
        }
        WM_SETTINGCHANGE => {
            with(|s| {
                apply_frame(hwnd, &theme_for(&s.settings.theme));
                s.invalidate();
            });
            crate::prefs::refresh();
        }
        WM_DPICHANGED => {
            with(|s| s.target = None);
        }
        WM_CLOSE => apply(hwnd, vec![Effect::Hide]),
        WM_DESTROY => {
            shell::remove_tray(hwnd);
            let _ = RemoveClipboardFormatListener(hwnd);
            PostQuitMessage(0);
        }
        _ => {
            // Explorer restarted: put the tray icon back.
            if with(|s| s.taskbar_created == message).unwrap_or(false) {
                let tip = with(|s| format!("Blinkseek ({})", s.hotkey)).unwrap_or_default();
                shell::add_tray(hwnd, WM_APP_TRAY, &tip);
            }
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
    }
    LRESULT(0)
}

pub fn run() -> windows::core::Result<()> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            style: CS_DROPSHADOW,
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            CLASS,
            w!("Blinkseek"),
            WS_POPUP,
            0,
            0,
            render::WIDTH as i32,
            render::HEIGHT as i32,
            None,
            None,
            module,
            None,
        )?;

        let first_start = !settings::path().exists();
        let mut config = settings::load();
        let welcome = !config.welcomed;
        if welcome {
            config.welcomed = true;
            settings::save(&config);
        }
        if first_start && !settings::is_packaged() && std::env::var_os("BLINKSEEK_HOME").is_none() {
            shell::set_autostart(true);
        }

        let (ui, events) = Ui::new(hwnd, WM_APP_EVENT);
        let index = Arc::new(FileIndex::default());
        let search_tx = workers::search(ui.clone(), index.clone());
        let apps_tx = workers::apps(ui.clone());
        let icons_tx = workers::icons(ui.clone());
        let index_tx = workers::indexer(ui.clone(), index.clone(), config.clone());
        let _ = apps_tx.send(());
        let bookmarks_tx = workers::bookmarks(ui.clone());
        let contents_tx = workers::contents(ui.clone());
        if config.bookmarks {
            let _ = bookmarks_tx.send(());
        }
        set_alpha(hwnd, 255);

        let state = State {
            hwnd,
            usage: settings::read_json("usage.json"),
            clips: settings::read_json("clipboard.json"),
            apps: settings::read_json("apps.json"),
            apps_scanned: Instant::now(),
            index,
            autostart: false,
            first_run: welcome,
            settings: config,
            query: Vec::new(),
            caret: 0,
            anchor: 0,
            caret_visible: true,
            items: Vec::new(),
            active: 0,
            scroll: 0.0,
            confirm: None,
            menu: None,
            files: Vec::new(),
            services: Vec::new(),
            hashes: Default::default(),
            size_of: None,
            visible: false,
            shown_at: Instant::now(),
            previous: HWND::default(),
            pending_paste: HWND::default(),
            mouse: (0, 0),
            surrogate: None,
            renderer: Renderer::new()?,
            target: None,
            icons: HashMap::new(),
            requested: HashSet::new(),
            ui,
            events,
            search_tx,
            apps_tx,
            icons_tx,
            index_tx,
            search_id: 0,
            hotkey: String::new(),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            windows: Vec::new(),
            bookmarks: Vec::new(),
            bookmarks_tx,
            contents: Vec::new(),
            contents_busy: false,
            contents_tx,
            height: render::HEIGHT,
            highlight: 0.0,
            fade: None,
            animating: Default::default(),
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));
        // Events sent before the state existed are still queued.
        with(State::drain_events);

        let hotkey = with(|s| {
            s.bind_hotkeys();
            s.hotkey.clone()
        })
        .unwrap_or_default();
        shell::add_tray(hwnd, WM_APP_TRAY, &format!("Blinkseek ({hotkey})"));
        let _ = AddClipboardFormatListener(hwnd);
        if std::env::args().any(|a| a == "--settings") {
            apply(hwnd, vec![Effect::Preferences]);
        } else if !shell::launched_at_startup() {
            apply(hwnd, vec![Effect::Show("")]);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        STATE.with(|s| *s.borrow_mut() = None);
    }
    Ok(())
}
