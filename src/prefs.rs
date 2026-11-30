//! The settings window. Drawn with the launcher's renderer and theme; every change applies at once.
//! Each frame records its clickable areas, which mouse and keyboard then act on.

use std::cell::{Cell, RefCell};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1HwndRenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{self, Snapshot};
use crate::hotkey::{self, Combo, COPILOT, COPILOT_NAME};
use crate::render::{rect, width_of, Font, Painter, Renderer, Theme};
use crate::settings::{self, Custom, Settings};
use crate::actions;

const CLASS: PCWSTR = w!("BlinkseekSettings");
const WM_APP_RECORDED: u32 = WM_APP + 20;
const WIDTH: f32 = 720.0;
const HEIGHT: f32 = 540.0;
const SIDE: f32 = 180.0;
const LEFT: f32 = SIDE + 28.0;
const RIGHT: f32 = WIDTH - 28.0;
const TOP: f32 = 64.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    General,
    Shortcuts,
    Search,
    Custom,
    About,
}

/// Text boxes, as indexes into `Prefs::inputs`.
const SKIP: usize = 0;
const NAME: usize = 1;
const KEYWORD: usize = 2;
const TARGET: usize = 3;
const MAX_INPUT: usize = 400;

const PAGES: [(Page, &str, char); 5] = [
    (Page::General, "General", '\u{E713}'),
    (Page::Shortcuts, "Shortcuts", '\u{E765}'),
    (Page::Search, "Search", '\u{E721}'),
    (Page::Custom, "My entries", '\u{E734}'),
    (Page::About, "About", '\u{E946}'),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Search,
    Clipboard,
}

#[derive(Clone, PartialEq, Debug)]
enum Act {
    Page(Page),
    Toggle(&'static str),
    Theme(&'static str),
    Record(Slot),
    ResetKeys,
    Copilot,
    ClearClipboard,
    AddRoot,
    RemoveRoot(usize),
    Input(usize),
    AddCustom,
    RemoveCustom(usize),
    AddExcluded,
    RemoveExcluded(usize),
    DefaultExcluded,
    Rebuild,
    OpenData,
    Quit,
}

struct Prefs {
    renderer: Renderer,
    target: Option<ID2D1HwndRenderTarget>,
    page: Page,
    hits: Vec<(D2D_RECT_F, Act)>,
    focus: Option<usize>,
    /// Focus rings only show once the keyboard is used.
    keyboard: bool,
    hover: (f32, f32),
    scroll: f32,
    content: f32,
    recording: Option<Slot>,
    note: String,
    inputs: [String; 4],
    typing: Option<usize>,
}

thread_local! {
    static WINDOW: Cell<isize> = const { Cell::new(0) };
    static PREFS: RefCell<Option<Prefs>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Prefs) -> R) -> Option<R> {
    PREFS.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

fn window() -> Option<HWND> {
    let raw = WINDOW.get();
    (raw != 0).then_some(HWND(raw as *mut _))
}

/// Repaints if the window is open.
pub fn refresh() {
    if let Some(hwnd) = window() {
        if let Some(view) = app::snapshot() {
            frame_colors(hwnd, &view.theme);
        }
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | (rgb >> 16))
}

fn frame_colors(hwnd: HWND, theme: &Theme) {
    unsafe {
        let dark = BOOL::from(theme.dark);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
        for (attribute, rgb) in [(DWMWA_CAPTION_COLOR, theme.bg), (DWMWA_TEXT_COLOR, theme.text), (DWMWA_BORDER_COLOR, theme.line)] {
            let value = colorref(rgb);
            let _ = DwmSetWindowAttribute(hwnd, attribute, &value as *const _ as *const _, 4);
        }
    }
}

pub fn open() {
    app::refresh_autostart();
    unsafe {
        if let Some(hwnd) = window() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            return;
        }
        if let Err(e) = create() {
            settings::log(&format!("Could not open settings: {e}"));
        }
    }
}

unsafe fn create() -> windows::core::Result<()> {
    let module = GetModuleHandleW(None)?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: module.into(),
        lpszClassName: CLASS,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        // Resource 1 is the icon embedded by build.rs.
        hIcon: LoadIconW(module, PCWSTR(1 as *const u16)).unwrap_or_default(),
        ..Default::default()
    };
    // Fails harmlessly the second time.
    RegisterClassW(&class);
    let renderer = Renderer::new()?;
    PREFS.with(|s| {
        *s.borrow_mut() = Some(Prefs {
            renderer,
            target: None,
            page: Page::General,
            hits: Vec::new(),
            focus: None,
            keyboard: false,
            hover: (-1.0, -1.0),
            scroll: 0.0,
            content: 0.0,
            recording: None,
            note: String::new(),
            inputs: Default::default(),
            typing: None,
        })
    });
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        CLASS,
        w!("Blinkseek settings"),
        style,
        0,
        0,
        0,
        0,
        None,
        None,
        module,
        None,
    )?;
    WINDOW.set(hwnd.0 as isize);

    // Size and centre on the monitor that holds the mouse pointer.
    let mut point = POINT::default();
    let _ = GetCursorPos(&mut point);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), &mut info);
    let area = info.rcWork;
    let _ = SetWindowPos(hwnd, None, area.left + 1, area.top + 1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    let dpi = GetDpiForWindow(hwnd);
    let scale = dpi as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (WIDTH * scale).round() as i32, bottom: (HEIGHT * scale).round() as i32 };
    let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let x = area.left + (area.right - area.left - w) / 2;
    let y = area.top + ((area.bottom - area.top - h) / 2).max(0);
    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER);

    if let Some(view) = app::snapshot() {
        frame_colors(hwnd, &view.theme);
    }
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    Ok(())
}

// ------------------------------------------------------------------ changes

/// The shortcut shown for a slot: the first one that is not the Copilot key, else the Copilot key.
fn main_key(keys: &[String]) -> Option<&str> {
    keys.iter().find(|k| hotkey::parse(k) != Some(COPILOT)).or_else(|| keys.first()).map(String::as_str)
}

fn has_copilot(keys: &[String]) -> bool {
    keys.iter().any(|k| hotkey::parse(k) == Some(COPILOT))
}

fn set_copilot(s: &mut Settings, on: bool) {
    s.search_hotkeys.retain(|k| hotkey::parse(k) != Some(COPILOT));
    if on {
        s.clipboard_hotkeys.retain(|k| hotkey::parse(k) != Some(COPILOT));
        s.search_hotkeys.push(COPILOT_NAME.into());
    }
}

/// Puts a recorded shortcut in a slot. Fails when the other slot already uses it.
fn assign(s: &mut Settings, slot: Slot, combo: Combo) -> Result<(), String> {
    let text = hotkey::format(combo).ok_or("That key cannot be a shortcut")?;
    let same = |k: &String| hotkey::parse(k) == Some(combo);
    if combo == COPILOT {
        match slot {
            Slot::Search => set_copilot(s, true),
            Slot::Clipboard => {
                set_copilot(s, false);
                s.clipboard_hotkeys = vec![text];
            }
        }
        return Ok(());
    }
    let (mine, other, used) = match slot {
        Slot::Search => (&mut s.search_hotkeys, &s.clipboard_hotkeys, "clipboard history"),
        Slot::Clipboard => (&mut s.clipboard_hotkeys, &s.search_hotkeys, "opening Blinkseek"),
    };
    if other.iter().any(same) {
        return Err(format!("{text} is already used for {used}"));
    }
    // Replace the shortcut on show and keep the Copilot key if it is bound here.
    let replaced = mine.iter().position(|k| hotkey::parse(k) != Some(COPILOT));
    match replaced {
        Some(i) => mine[i] = text,
        None if slot == Slot::Search => mine.insert(0, text),
        None => *mine = vec![text],
    }
    let mut seen = Vec::new();
    mine.retain(|k| {
        let parsed = hotkey::parse(k);
        let new = !seen.contains(&parsed);
        seen.push(parsed);
        new
    });
    Ok(())
}

fn start_recording(hwnd: HWND, slot: Slot) {
    app::suspend_hotkeys();
    hotkey::record(hwnd, WM_APP_RECORDED);
    with(|p| {
        p.recording = Some(slot);
        p.note.clear();
    });
}

fn stop_recording() {
    if with(|p| p.recording.take()).flatten().is_some() {
        hotkey::stop_recording();
        app::resume_hotkeys();
    }
}

fn recorded(vk: u32, mods: u32) {
    let Some(slot) = with(|p| p.recording).flatten() else { return };
    let combo = Combo { mods, vk };
    let alt_only = mods == hotkey::MOD_ALT_;
    // Esc cancels; the window shortcuts keep their usual meaning.
    if (mods == 0 && vk == u32::from(VK_ESCAPE.0)) || (alt_only && (vk == u32::from(VK_TAB.0) || vk == u32::from(VK_F4.0))) {
        stop_recording();
        return;
    }
    // Shift alone would fire while typing capitals.
    let typing = mods == hotkey::MOD_SHIFT_ && vk < u32::from(VK_F1.0);
    if typing || hotkey::format(combo).is_none() {
        with(|p| p.note = "Hold Ctrl, Alt or Win together with a letter, number, Space or F key".into());
        return;
    }
    let mut result = Ok(());
    app::change_settings(false, |s| result = assign(s, slot, combo));
    stop_recording();
    with(|p| p.note = result.err().unwrap_or_default());
}

fn pick_folder(owner: HWND) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        dialog.Show(owner).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}

fn add_excluded() {
    let name = with(|p| std::mem::take(&mut p.inputs[SKIP])).unwrap_or_default();
    let name = name.trim().trim_matches(['\\', '/']).to_string();
    if name.is_empty() {
        return;
    }
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        with(|p| p.note = "Type a folder name only, such as build".into());
        return;
    }
    app::change_settings(true, |s| {
        if !s.excluded_folders.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
            s.excluded_folders.insert(0, name);
        }
    });
}

fn add_custom() {
    let Some((name, keyword, target)) = with(|p| {
        let get = |i: usize| p.inputs[i].trim().to_string();
        (get(NAME), get(KEYWORD), get(TARGET))
    }) else {
        return;
    };
    let problem = if target.is_empty() || (name.is_empty() && keyword.is_empty()) {
        Some("Give it a target, and a name or a keyword")
    } else if keyword.contains(char::is_whitespace) {
        Some("A keyword is one word")
    } else {
        None
    };
    if let Some(problem) = problem {
        with(|p| p.note = problem.into());
        return;
    }
    app::change_settings(false, |s| s.custom.push(Custom { name, keyword, target }));
    with(|p| {
        for i in [NAME, KEYWORD, TARGET] {
            p.inputs[i].clear();
        }
    });
}

fn perform(hwnd: HWND, act: Act) {
    if !matches!(act, Act::Input(_)) {
        with(|p| p.typing = None);
    }
    if !matches!(act, Act::Record(_)) {
        stop_recording();
        with(|p| p.note.clear());
    }
    match act {
        Act::Page(page) => {
            with(|p| {
                p.page = page;
                p.scroll = 0.0;
                p.focus = None;
            });
        }
        Act::Toggle(id) => app::toggle_setting(id),
        Act::Theme(theme) => app::change_settings(false, |s| s.theme = theme.into()),
        Act::Record(slot) => {
            let current = with(|p| p.recording).flatten();
            stop_recording();
            if current != Some(slot) {
                start_recording(hwnd, slot);
            }
        }
        Act::ResetKeys => {
            app::change_settings(false, |s| {
                let d = Settings::default();
                s.search_hotkeys = d.search_hotkeys;
                s.clipboard_hotkeys = d.clipboard_hotkeys;
            });
            app::resume_hotkeys();
        }
        Act::Copilot => {
            app::change_settings(false, |s| set_copilot(s, !has_copilot(&s.search_hotkeys)));
            app::resume_hotkeys();
        }
        Act::ClearClipboard => app::clear_clipboard(),
        Act::AddRoot => {
            if let Some(path) = pick_folder(hwnd) {
                app::change_settings(true, |s| {
                    if !s.index_roots.iter().any(|r| r.eq_ignore_ascii_case(&path)) {
                        s.index_roots.push(path);
                    }
                });
            }
        }
        Act::RemoveRoot(i) => app::change_settings(true, |s| {
            if i < s.index_roots.len() {
                s.index_roots.remove(i);
            }
        }),
        Act::Input(field) => {
            with(|p| p.typing = Some(field));
        }
        Act::AddCustom => add_custom(),
        Act::RemoveCustom(i) => app::change_settings(false, |s| {
            if i < s.custom.len() {
                s.custom.remove(i);
            }
        }),
        Act::AddExcluded => add_excluded(),
        Act::RemoveExcluded(i) => app::change_settings(true, |s| {
            if i < s.excluded_folders.len() {
                s.excluded_folders.remove(i);
            }
        }),
        Act::DefaultExcluded => app::change_settings(true, |s| s.excluded_folders = Settings::default().excluded_folders),
        Act::Rebuild => app::toggle_setting("reindex"),
        Act::OpenData => actions::launch(&settings::data_dir().to_string_lossy(), "", false),
        Act::Quit => app::quit(),
    }
    refresh();
}

// ------------------------------------------------------------------ drawing

/// One frame being drawn. `y` is the top of the next block, already scrolled.
struct Frame<'a, 'b> {
    p: &'a Painter<'b>,
    th: Theme,
    hover: (f32, f32),
    focus: Option<usize>,
    hits: Vec<(D2D_RECT_F, Act)>,
    y: f32,
}

fn inside(r: &D2D_RECT_F, (x, y): (f32, f32)) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

impl Frame<'_, '_> {
    /// Registers a clickable area; true when the pointer is over it.
    fn hit(&mut self, r: D2D_RECT_F, act: Act) -> bool {
        if self.focus == Some(self.hits.len()) {
            let ring = rect(r.left - 2.0, r.top - 2.0, r.right - r.left + 4.0, r.bottom - r.top + 4.0);
            self.p.outline(ring, 8.0, self.th.accent);
        }
        self.hits.push((r, act));
        inside(&r, self.hover)
    }

    fn text_width(&self, text: &str, font: Font) -> f32 {
        self.p.layout(text, font, 400.0, 20.0).map_or(0.0, |l| width_of(&l))
    }

    /// A button ending at `right`; returns its left edge.
    fn button(&mut self, label: &str, right: f32, y: f32, act: Act, primary: bool) -> f32 {
        let w = self.text_width(label, Font::Body) + 28.0;
        let r = rect(right - w, y, w, 30.0);
        let over = inside(&r, self.hover);
        let fill = if primary { self.th.accent } else if over { self.th.selected } else { self.th.panel };
        self.p.round(r, 7.0, fill, 1.0);
        if !primary {
            self.p.outline(r, 7.0, self.th.line);
        }
        let ink = if primary { self.th.bg } else { self.th.text };
        self.p.centered(label, Font::Body, r, ink);
        self.hit(r, act);
        r.left
    }

    /// A button starting at the left edge of the page.
    fn left_button(&mut self, label: &str, act: Act) {
        let right = LEFT + self.text_width(label, Font::Body) + 28.0;
        self.button(label, right, self.y, act, false);
    }

    /// A text box ending at `right`.
    fn field(&mut self, field: usize, text: &str, hint: &str, right: f32, typing: bool) {
        let r = rect(LEFT, self.y, right - LEFT, 30.0);
        self.p.round(r, 7.0, self.th.panel, 1.0);
        self.p.outline(r, 7.0, if typing { self.th.accent } else { self.th.line });
        let inner = rect(LEFT + 12.0, self.y, right - LEFT - 24.0, 30.0);
        if text.is_empty() && !typing {
            self.p.text(hint, Font::Body, inner, self.th.faint);
        } else {
            // Long text keeps its end, where the typing happens, in view.
            let mut shown = text;
            while self.text_width(shown, Font::Body) > inner.right - inner.left - 12.0 {
                let Some((i, _)) = shown.char_indices().nth(1) else { break };
                shown = &shown[i..];
            }
            let w = self.p.text(shown, Font::Body, inner, self.th.text);
            if typing {
                self.p.fill(rect(inner.left + w + 1.0, self.y + 7.0, 1.4, 16.0), self.th.accent, 1.0);
            }
        }
        self.hit(r, Act::Input(field));
    }

    fn section(&mut self, title: &str) {
        self.y += 8.0;
        self.p.text(title, Font::Header, rect(LEFT, self.y, RIGHT - LEFT, 24.0), self.th.faint);
        self.y += 28.0;
    }

    /// Title and explanation with room on the right for a control. Returns the row's top.
    fn label(&mut self, title: &str, sub: &str, room: f32) -> f32 {
        let y = self.y;
        let w = RIGHT - LEFT - room;
        self.p.text(title, Font::Title, rect(LEFT, y + 4.0, w, 20.0), self.th.text);
        self.p.text(sub, Font::Small, rect(LEFT, y + 24.0, w, 18.0), self.th.muted);
        self.p.fill(rect(LEFT, y + 51.0, RIGHT - LEFT, 1.0), self.th.line, 0.7);
        self.y += 56.0;
        y
    }

    fn toggle(&mut self, title: &str, sub: &str, on: bool, act: Act) {
        let y = self.label(title, sub, 60.0);
        let r = rect(RIGHT - 40.0, y + 14.0, 40.0, 22.0);
        self.p.round(r, 11.0, if on { self.th.accent } else { self.th.line }, 1.0);
        let knob = rect(if on { r.right - 19.0 } else { r.left + 3.0 }, r.top + 3.0, 16.0, 16.0);
        self.p.round(knob, 8.0, if on { 0xFFFFFF } else { self.th.muted }, 1.0);
        self.hit(r, act);
    }

    /// A folder name or path with a remove button.
    fn entry(&mut self, text: &str, act: Act) {
        let r = rect(LEFT, self.y, RIGHT - LEFT, 30.0);
        self.p.round(r, 7.0, self.th.panel, 1.0);
        self.p.text(text, Font::Body, rect(LEFT + 12.0, self.y, RIGHT - LEFT - 52.0, 30.0), self.th.text);
        let x = rect(RIGHT - 30.0, self.y + 3.0, 24.0, 24.0);
        let over = self.hit(x, act);
        if over {
            self.p.round(x, 5.0, self.th.selected, 1.0);
        }
        self.p.centered("\u{E711}", Font::Glyph, x, if over { self.th.warn } else { self.th.muted });
        self.y += 34.0;
    }
}

fn general(f: &mut Frame, view: &Snapshot) {
    let s = &view.settings;
    let y = f.label("Theme", "Match Windows, or pick one", 300.0);
    let mut right = RIGHT;
    for (id, label) in [("light", "Light"), ("dark", "Dark"), ("system", "Match Windows")] {
        let current = s.theme == id || (id == "system" && s.theme != "light" && s.theme != "dark");
        right = f.button(label, right, y + 10.0, Act::Theme(id), current) - 6.0;
    }
    f.toggle("Start with Windows", "Be ready as soon as you sign in", view.autostart, Act::Toggle("autostart"));
    f.toggle("Animations", "Fade in and glide. Off too when Windows animations are off.", s.animations, Act::Toggle("animations"));
    f.toggle("Clipboard history", "Keep the last 50 copied texts on this PC. Turning it off erases them.", s.clipboard_history, Act::Toggle("clipboard"));
    let saved = format!("{} saved", view.clips);
    let y = f.label("Clear clipboard history", &saved, 90.0);
    f.button("Clear", RIGHT, y + 10.0, Act::ClearClipboard, false);
}

fn shortcuts(f: &mut Frame, view: &Snapshot, recording: Option<Slot>) {
    let s = &view.settings;
    for (slot, title, sub, keys) in [
        (Slot::Search, "Open Blinkseek", "Show or hide the search box", &s.search_hotkeys),
        (Slot::Clipboard, "Clipboard history", "Open straight to what you copied", &s.clipboard_hotkeys),
    ] {
        let y = f.label(title, sub, 270.0);
        let waiting = recording == Some(slot);
        let left = f.button(if waiting { "Cancel" } else { "Change" }, RIGHT, y + 10.0, Act::Record(slot), false);
        let shown = if waiting {
            "Press keys…".to_string()
        } else {
            match main_key(keys) {
                Some(k) if hotkey::parse(k) == Some(COPILOT) => "Copilot key".into(),
                Some(k) => k.replace('+', " + "),
                None => "Not set".into(),
            }
        };
        let w = f.text_width(&shown, Font::Body) + 24.0;
        let chip = rect(left - w - 10.0, y + 10.0, w, 30.0);
        f.p.round(chip, 7.0, f.th.selected, 1.0);
        f.p.centered(&shown, Font::Body, chip, if waiting { f.th.accent } else { f.th.text });
    }
    f.toggle("Open with the Copilot key", "For laptops that have one. Blinkseek opens instead of Copilot.", has_copilot(&s.search_hotkeys), Act::Copilot);
    f.y += 6.0;
    f.left_button("Restore default shortcuts", Act::ResetKeys);
    f.y += 44.0;
    let help = "Shortcuts cannot reach Blinkseek while a program running as administrator has focus if they need the keyboard hook, as the Copilot key does.";
    f.y += f.p.wrapped(help, Font::Small, rect(LEFT, f.y, RIGHT - LEFT, 60.0), f.th.faint);
}

fn search(f: &mut Frame, view: &Snapshot, inputs: &[String; 4], typing: Option<usize>) {
    let s = &view.settings;
    let y = f.label("File index", &view.status, 130.0);
    f.button("Rebuild now", RIGHT, y + 10.0, Act::Rebuild, false);
    if s.index_roots.is_empty() {
        f.toggle("Search removable drives", "USB sticks and memory cards", s.index_removable_drives, Act::Toggle("removable"));
        f.toggle("Search network drives", "Mapped shares; can be slow", s.index_network_drives, Act::Toggle("network"));
    }
    f.toggle("Search dot folders", "Folders such as .config and .vscode", s.index_dot_folders, Act::Toggle("dotfolders"));
    f.toggle("Search browser bookmarks", "Chrome, Edge and Brave, read on this PC", s.bookmarks, Act::Toggle("bookmarks"));

    f.section("Folders to search");
    if s.index_roots.is_empty() {
        f.p.text("Every drive. Add folders to search only those.", Font::Small, rect(LEFT, f.y, RIGHT - LEFT, 20.0), f.th.muted);
        f.y += 26.0;
    }
    for (i, root) in s.index_roots.iter().enumerate() {
        f.entry(root, Act::RemoveRoot(i));
    }
    f.left_button("Add folder…", Act::AddRoot);
    f.y += 40.0;

    f.section("Folder names to skip");
    f.field(SKIP, &inputs[SKIP], "Type a folder name, then Enter", RIGHT - 80.0, typing == Some(SKIP));
    f.button("Add", RIGHT, f.y, Act::AddExcluded, false);
    f.y += 38.0;
    for (i, name) in s.excluded_folders.iter().enumerate() {
        f.entry(name, Act::RemoveExcluded(i));
    }
    f.y += 4.0;
    f.left_button("Restore default list", Act::DefaultExcluded);
    f.y += 40.0;
}

fn custom(f: &mut Frame, view: &Snapshot, inputs: &[String; 4], typing: Option<usize>) {
    let help = "Add a link, file, folder or program, or a command starting with >. Put {q} where the text you type after the keyword should go.";
    f.y += f.p.wrapped(help, Font::Small, rect(LEFT, f.y, RIGHT - LEFT, 60.0), f.th.muted) + 14.0;
    for (field, hint) in [
        (NAME, "Name, such as YouTube"),
        (KEYWORD, "Keyword, such as yt"),
        (TARGET, "Target, such as https://www.youtube.com/results?search_query={q}"),
    ] {
        f.field(field, &inputs[field], hint, RIGHT, typing == Some(field));
        f.y += 38.0;
    }
    f.left_button("Add entry", Act::AddCustom);
    f.y += 40.0;
    if !view.settings.custom.is_empty() {
        f.section("Your entries");
    }
    for (i, c) in view.settings.custom.iter().enumerate() {
        let label = [c.keyword.as_str(), c.name.as_str(), c.target.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join("  ·  ");
        f.entry(&label, Act::RemoveCustom(i));
    }
}

fn about(f: &mut Frame, view: &Snapshot) {
    f.label("Blinkseek", concat!("Version ", env!("CARGO_PKG_VERSION")), 0.0);
    f.label("File index", &view.status, 0.0);
    let data = settings::data_dir().to_string_lossy().into_owned();
    let y = f.label("Data folder", &data, 90.0);
    f.button("Open", RIGHT, y + 10.0, Act::OpenData, false);
    let y = f.label("Quit Blinkseek", "Stop until you start it again", 90.0);
    f.button("Quit", RIGHT, y + 10.0, Act::Quit, false);
}

impl Prefs {
    fn draw(&mut self, target: &ID2D1HwndRenderTarget, view: &Snapshot) -> windows::core::Result<()> {
        let p = self.renderer.painter(target)?;
        let th = view.theme;
        p.fill(rect(0.0, 0.0, WIDTH, HEIGHT), th.bg, 1.0);
        let mut f = Frame { p: &p, th, hover: self.hover, focus: self.focus.filter(|_| self.keyboard), hits: Vec::new(), y: 0.0 };

        p.fill(rect(0.0, 0.0, SIDE, HEIGHT), th.panel, 1.0);
        p.fill(rect(SIDE, 0.0, 1.0, HEIGHT), th.line, 1.0);
        for (i, (page, name, glyph)) in PAGES.iter().enumerate() {
            let r = rect(10.0, 16.0 + i as f32 * 42.0, SIDE - 20.0, 38.0);
            let selected = *page == self.page;
            if selected || inside(&r, self.hover) {
                p.round(r, 8.0, th.selected, if selected { 1.0 } else { 0.5 });
            }
            if selected {
                p.round(rect(r.left, r.top + 11.0, 3.0, 16.0), 1.5, th.accent, 1.0);
            }
            p.centered(&glyph.to_string(), Font::Glyph, rect(r.left + 8.0, r.top, 24.0, 38.0), if selected { th.accent } else { th.muted });
            p.text(name, Font::Title, rect(r.left + 42.0, r.top, r.right - r.left - 48.0, 38.0), th.text);
            f.hit(r, Act::Page(*page));
        }

        let title = PAGES.iter().find(|x| x.0 == self.page).map_or("", |x| x.1);
        p.text(title, Font::Query, rect(LEFT, 14.0, RIGHT - LEFT, 40.0), th.text);

        let fixed = f.hits.len();
        unsafe { target.PushAxisAlignedClip(&rect(SIDE + 1.0, TOP, WIDTH - SIDE - 1.0, HEIGHT - TOP), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        f.y = TOP - self.scroll;
        match self.page {
            Page::General => general(&mut f, view),
            Page::Shortcuts => shortcuts(&mut f, view, self.recording),
            Page::Search => search(&mut f, view, &self.inputs, self.typing),
            Page::Custom => custom(&mut f, view, &self.inputs, self.typing),
            Page::About => about(&mut f, view),
        }
        if !self.note.is_empty() {
            f.y += 8.0;
            f.y += p.wrapped(&self.note, Font::Body, rect(LEFT, f.y, RIGHT - LEFT, 60.0), th.warn);
        }
        unsafe { target.PopAxisAlignedClip() };
        self.content = f.y + self.scroll - TOP + 16.0;

        let view_h = HEIGHT - TOP;
        if self.content > view_h {
            let h = (view_h * view_h / self.content).max(24.0);
            let y = TOP + (view_h - h) * (self.scroll / (self.content - view_h)).clamp(0.0, 1.0);
            p.round(rect(WIDTH - 7.0, y + 2.0, 3.0, h - 4.0), 1.5, th.line, 1.0);
        }
        // Controls scrolled under the title cannot be clicked, but stay reachable with Tab.
        let mut hits = f.hits;
        for (i, (r, _)) in hits.iter_mut().enumerate() {
            if i >= fixed && r.bottom <= TOP {
                r.left = -2000.0;
                r.right = -1000.0;
            }
        }
        self.hits = hits;
        Ok(())
    }

    fn paint(&mut self, hwnd: HWND, view: &Snapshot) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            if self.target.is_none() {
                self.target = self.renderer.window_target(hwnd, GetDpiForWindow(hwnd) as f32).ok();
            }
            if let Some(target) = self.target.clone() {
                target.BeginDraw();
                let drawn = self.draw(&target, view);
                if target.EndDraw(None, None).is_err() || drawn.is_err() {
                    self.target = None;
                }
            }
            let _ = EndPaint(hwnd, &ps);
        }
    }

    fn scroll_by(&mut self, delta: f32) {
        self.scroll = (self.scroll + delta).clamp(0.0, (self.content - (HEIGHT - TOP)).max(0.0));
    }

    /// Moves keyboard focus and scrolls it into view.
    fn tab(&mut self, step: isize) {
        let n = self.hits.len() as isize;
        if n == 0 {
            return;
        }
        let next = match self.focus {
            Some(i) => (i as isize + step).rem_euclid(n),
            None => 0,
        } as usize;
        self.focus = Some(next);
        self.keyboard = true;
        self.typing = match self.hits[next].1 {
            Act::Input(field) => Some(field),
            _ => None,
        };
        let (r, act) = &self.hits[next];
        if !matches!(act, Act::Page(_)) {
            if r.bottom > HEIGHT {
                let delta = r.bottom - HEIGHT + 12.0;
                self.scroll_by(delta);
            } else if r.top < TOP {
                let delta = r.top - TOP - 12.0;
                self.scroll_by(delta);
            }
        }
    }
}

// ------------------------------------------------------------------ messages

unsafe fn dips(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
    let x = f32::from((lparam.0 & 0xFFFF) as i16);
    let y = f32::from(((lparam.0 >> 16) & 0xFFFF) as i16);
    (x / scale, y / scale)
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            let view = app::snapshot();
            if view.and_then(|v| with(|p| p.paint(hwnd, &v))).is_none() {
                return DefWindowProcW(hwnd, message, wparam, lparam);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            let at = dips(hwnd, lparam);
            // Repaint only when the pointer crosses a control.
            let changed = with(|p| {
                let over = |point| p.hits.iter().position(|h| inside(&h.0, point));
                let changed = over(p.hover) != over(at);
                p.hover = at;
                changed
            });
            if changed == Some(true) {
                invalidate(hwnd);
            }
        }
        WM_LBUTTONUP => {
            let at = dips(hwnd, lparam);
            let act = with(|p| {
                p.keyboard = false;
                p.focus = None;
                let hit = p.hits.iter().find(|h| inside(&h.0, at) && (matches!(h.1, Act::Page(_)) || at.1 >= TOP)).map(|h| h.1.clone());
                if hit.is_none() {
                    p.typing = None;
                }
                hit
            })
            .flatten();
            match act {
                Some(act) => perform(hwnd, act),
                None => invalidate(hwnd),
            }
        }
        WM_MOUSEWHEEL => {
            let delta = f32::from(((wparam.0 >> 16) & 0xFFFF) as i16);
            with(|p| p.scroll_by(-delta / 120.0 * 56.0));
            invalidate(hwnd);
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            let shift = GetKeyState(i32::from(VK_SHIFT.0)) < 0;
            let ctrl = GetKeyState(i32::from(VK_CONTROL.0)) < 0;
            let field = with(|p| p.typing).flatten();
            let typing = field.is_some();
            match vk {
                VK_TAB => {
                    with(|p| p.tab(if shift { -1 } else { 1 }));
                }
                VK_RETURN if typing => perform(hwnd, if field == Some(SKIP) { Act::AddExcluded } else { Act::AddCustom }),
                VK_RETURN | VK_SPACE if !typing => {
                    if let Some(act) = with(|p| p.focus.and_then(|i| p.hits.get(i)).map(|h| h.1.clone())).flatten() {
                        perform(hwnd, act);
                    }
                }
                VK_ESCAPE => {
                    if typing {
                        with(|p| p.typing = None);
                    } else {
                        let _ = DestroyWindow(hwnd);
                        return LRESULT(0);
                    }
                }
                VK_V if ctrl && typing => {
                    if let Some(text) = actions::get_clipboard(hwnd, false) {
                        with(|p| {
                            if let Some(i) = p.typing {
                                let room = MAX_INPUT.saturating_sub(p.inputs[i].chars().count());
                                p.inputs[i].extend(text.chars().filter(|c| !c.is_control()).take(room));
                            }
                        });
                    }
                }
                _ => {}
            }
            invalidate(hwnd);
        }
        WM_CHAR => {
            with(|p| {
                let Some(i) = p.typing else { return };
                match char::from_u32(wparam.0 as u32) {
                    Some('\u{8}') => {
                        p.inputs[i].pop();
                    }
                    Some(c) if !c.is_control() && p.inputs[i].chars().count() < MAX_INPUT => p.inputs[i].push(c),
                    _ => {}
                }
            });
            invalidate(hwnd);
        }
        WM_APP_RECORDED => {
            recorded(wparam.0 as u32, lparam.0 as u32);
            invalidate(hwnd);
        }
        // The recording hook takes every key, so it must not outlive focus.
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            stop_recording();
            invalidate(hwnd);
        }
        WM_DPICHANGED => {
            let r = *(lparam.0 as *const RECT);
            with(|p| p.target = None);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            invalidate(hwnd);
        }
        WM_DESTROY => {
            stop_recording();
            WINDOW.set(0);
            PREFS.with(|s| {
                if let Ok(mut s) = s.try_borrow_mut() {
                    *s = None;
                }
            });
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        hotkey::parse(text).unwrap()
    }

    #[test]
    fn recording_replaces_the_shortcut_and_keeps_copilot() {
        let mut s = Settings::default();
        set_copilot(&mut s, true);
        assign(&mut s, Slot::Search, combo("Alt+K")).unwrap();
        assert_eq!(s.search_hotkeys, ["Alt+K", "Copilot"]);
        assert_eq!(main_key(&s.search_hotkeys), Some("Alt+K"));
        set_copilot(&mut s, false);
        assert_eq!(s.search_hotkeys, ["Alt+K"]);
    }

    #[test]
    fn one_shortcut_cannot_do_two_things() {
        let mut s = Settings::default();
        assert!(assign(&mut s, Slot::Clipboard, combo("Ctrl+Alt+Space")).is_err());
        assert_eq!(s.clipboard_hotkeys, ["Ctrl+Alt+C"]);
        // The Copilot key moves to whichever slot recorded it last.
        assign(&mut s, Slot::Search, COPILOT).unwrap();
        assign(&mut s, Slot::Clipboard, COPILOT).unwrap();
        assert_eq!(s.clipboard_hotkeys, ["Copilot"]);
        assert!(!has_copilot(&s.search_hotkeys));
        set_copilot(&mut s, true);
        assert!(s.clipboard_hotkeys.is_empty());
    }
}
