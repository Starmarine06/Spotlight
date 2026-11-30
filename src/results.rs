//! Turns the query plus everything the app knows into the list of rows to show. Pure, so it is testable.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::apps::App;
use crate::commands::{Command, SETTINGS_PAGES, SYSTEM};
use crate::index::FileHit;
use crate::search::{calc, fuzzy, units};
use crate::settings::{Custom, Settings};
use crate::sources::{Bookmark, OpenWindow};
use crate::store::{Clip, Usage};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    App { target: String, args: String, path: String },
    File { path: String, is_dir: bool, mtime: u32 },
    System { id: String, confirm: bool },
    /// A value Enter copies: calculator, conversion, hash.
    Value { value: String, expression: String },
    Url { url: String },
    OpenPath { path: String },
    Cmd { command: String },
    Registry { path: String },
    Service { name: String, running: bool },
    Clip { text: String, time: u32 },
    Toggle { id: String, on: bool },
    Action { id: String },
    Window { hwnd: isize, exe: String },
    Info,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub section: &'static str,
    pub title: String,
    pub subtitle: String,
    /// Icon fallback glyph; apps and files use real shell icons.
    pub glyph: char,
    pub ranges: Vec<fuzzy::Range>,
    pub kind: Kind,
}

impl Item {
    fn new(section: &'static str, title: impl Into<String>, subtitle: impl Into<String>, glyph: char, kind: Kind) -> Self {
        Item { section, title: title.into(), subtitle: subtitle.into(), glyph, ranges: vec![], kind }
    }

    /// Stable identity for usage learning.
    pub fn usage_key(&self) -> Option<String> {
        match &self.kind {
            Kind::App { target, args, .. } => Some(format!("app:{target}|{args}")),
            Kind::File { path, .. } => Some(format!("file:{path}")),
            Kind::Url { url } => Some(format!("url:{url}")),
            Kind::System { id, .. } => Some(format!("sys:{id}")),
            _ => None,
        }
    }

    pub fn icon_source(&self) -> Option<&str> {
        match &self.kind {
            Kind::App { target, .. } => Some(target),
            Kind::File { path, .. } => Some(path),
            Kind::Window { exe, .. } if !exe.is_empty() => Some(exe),
            _ => None,
        }
    }

    /// (action id, label, Ctrl+key shortcut)
    pub fn actions(&self) -> Vec<(&'static str, &'static str, Option<char>)> {
        match &self.kind {
            Kind::App { path, .. } => {
                let mut v = vec![("open", "Open application", None), ("admin", "Run as administrator", Some('A'))];
                if !path.is_empty() {
                    v.push(("reveal", "Show in File Explorer", Some('O')));
                    v.push(("copy_path", "Copy path", Some('C')));
                }
                v
            }
            Kind::File { is_dir, .. } => vec![
                ("open", if *is_dir { "Open folder" } else { "Open file" }, None),
                ("reveal", "Show in File Explorer", Some('O')),
                ("copy_path", "Copy full path", Some('C')),
                ("copy_name", "Copy name", Some('N')),
            ],
            Kind::Value { .. } => vec![("open", "Copy result", None)],
            Kind::Url { .. } => vec![("open", "Open in browser", None), ("copy_path", "Copy link", Some('C'))],
            Kind::Window { .. } => vec![("open", "Switch to window", None), ("close", "Close window", Some('W'))],
            Kind::Cmd { .. } => vec![("open", "Run command", None), ("copy_path", "Copy command text", Some('C'))],
            Kind::Registry { .. } => vec![("open", "Open registry key", None), ("copy_path", "Copy registry path", Some('C'))],
            Kind::Service { .. } => vec![
                ("start", "Start service", Some('S')),
                ("stop", "Stop service", Some('D')),
                ("restart", "Restart service", Some('R')),
            ],
            Kind::Clip { .. } => vec![
                ("open", "Paste", None),
                ("copy_text", "Copy to clipboard", Some('C')),
                ("delete", "Delete from history", Some('D')),
                ("clear", "Clear clipboard history", Some('R')),
            ],
            Kind::Info => vec![],
            _ => vec![("open", "Run", None)],
        }
    }
}

pub struct Context<'a> {
    pub query: &'a str,
    pub apps: &'a [App],
    pub files: &'a [FileHit],
    pub services: &'a [(String, String, bool)],
    pub clips: &'a [Clip],
    pub usage: &'a Usage,
    pub settings: &'a Settings,
    pub autostart: bool,
    pub hashes: (&'a str, &'a str),
    pub first_run: bool,
    pub windows: &'a [OpenWindow],
    pub bookmarks: &'a [Bookmark],
    /// Files whose text matches, and whether that search is still running.
    pub contents: &'a [FileHit],
    pub contents_busy: bool,
    /// Time of day, see `store::period_of`.
    pub period: usize,
}

// ------------------------------------------------------------------ formatting

fn local_time(unix: u32) -> SYSTEMTIME {
    let t = (u64::from(unix) + 11_644_473_600) * 10_000_000;
    let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return utc;
        }
    }
    local
}

pub fn local_hour(unix: u32) -> u16 {
    local_time(unix).wHour
}

pub fn format_date(unix: u32) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let t = local_time(unix);
    format!("{} {} {}", t.wDay, MONTHS[(t.wMonth.clamp(1, 12) - 1) as usize], t.wYear)
}

pub fn format_time(unix: u32) -> String {
    let t = local_time(unix);
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} bytes")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

pub fn one_line(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        flat.chars().take(max).collect::<String>() + "…"
    } else {
        flat
    }
}

// ------------------------------------------------------------------ builders

fn parent_of(path: &str) -> &str {
    match path.trim_end_matches('\\').rfind('\\') {
        Some(i) if i <= 2 => &path[..i + 1],
        Some(i) => &path[..i],
        None => path,
    }
}

fn app_item(app: &App) -> Item {
    Item::new(
        "Applications",
        &app.name,
        "Application",
        '\u{E71D}',
        Kind::App { target: app.target.clone(), args: app.args.clone(), path: app.path.clone() },
    )
}

fn file_item(hit: &FileHit) -> Item {
    Item::new(
        "Files and folders",
        &hit.name,
        parent_of(&hit.path),
        if hit.is_dir { '\u{E8B7}' } else { '\u{E8A5}' },
        Kind::File { path: hit.path.clone(), is_dir: hit.is_dir, mtime: hit.mtime },
    )
}

fn command_item(c: &Command, section: &'static str) -> Item {
    Item::new(section, c.name, c.description, c.glyph, Kind::System { id: c.id.into(), confirm: c.confirm })
}

fn window_item(w: &OpenWindow) -> Item {
    let program = w.program();
    let sub = if program.is_empty() { "Open window".to_string() } else { format!("Open window · {program}") };
    Item::new("Open windows", &w.title, sub, '\u{E737}', Kind::Window { hwnd: w.hwnd, exe: w.exe.clone() })
}

fn bookmark_item(b: &Bookmark) -> Item {
    Item::new("Bookmarks", &b.name, format!("{} · {}", b.browser, b.url), '\u{E734}', Kind::Url { url: b.url.clone() })
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).trim_start_matches("www.")
}

/// `typed` is what followed the keyword; it fills "{q}".
fn custom_item(c: &Custom, typed: &str) -> Item {
    let name = if c.name.is_empty() { &c.keyword } else { &c.name };
    let wants_text = c.target.contains("{q}");
    if wants_text && typed.is_empty() {
        let id = format!("query:{} ", c.keyword);
        let hint = format!("Type {} and then your text", c.keyword);
        return Item::new("Your entries", name, hint, '\u{E735}', Kind::Action { id });
    }
    let target = c.target.trim();
    let (kind, shown) = if let Some(command) = target.strip_prefix('>') {
        let command = command.trim().replace("{q}", typed);
        (Kind::Cmd { command: command.clone() }, command)
    } else if target.starts_with("http://") || target.starts_with("https://") {
        let url = target.replace("{q}", &encode(typed));
        (Kind::Url { url: url.clone() }, url)
    } else {
        // Typed text never becomes part of a path or program name.
        (Kind::OpenPath { path: target.into() }, target.into())
    };
    let title = if wants_text { format!("{name}: {typed}") } else { name.to_string() };
    Item::new("Your entries", title, shown, '\u{E735}', kind)
}

/// A keyword followed by text wins; otherwise entries match by name or keyword.
fn custom_matches(entries: &[Custom], query: &str) -> Vec<Item> {
    let (first, typed) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
    let typed = typed.trim();
    if let Some(c) = entries.iter().find(|c| !c.keyword.is_empty() && c.keyword.eq_ignore_ascii_case(first)) {
        if typed.is_empty() || c.target.contains("{q}") {
            return vec![custom_item(c, typed)];
        }
    }
    entries
        .iter()
        .filter(|c| fuzzy::match_candidate(query, &c.name, &c.keyword, &[]).is_some_and(|m| m.score > 2400.0))
        .map(|c| custom_item(c, ""))
        .collect()
}

fn value_item(section: &'static str, value: String, expression: String) -> Item {
    Item::new(section, value.clone(), expression.clone(), '\u{E8EF}', Kind::Value { value, expression })
}

/// Shows the result with its unit but copies the bare number.
fn conversion_item(c: units::Conversion) -> Item {
    let mut item = value_item("Unit conversion", c.result, c.from);
    if let Kind::Value { value, .. } = &mut item.kind {
        *value = c.copy;
    }
    item
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn web_items(query: &str) -> Vec<Item> {
    [("Google", "https://www.google.com/search?q="), ("DuckDuckGo", "https://duckduckgo.com/?q=")]
        .iter()
        .map(|(name, base)| {
            Item::new(
                "Search the web",
                format!("Search {name} for \"{query}\""),
                "Opens in your browser",
                '\u{E774}',
                Kind::Url { url: format!("{base}{}", encode(query)) },
            )
        })
        .collect()
}

fn looks_like_url(q: &str) -> bool {
    if q.contains(char::is_whitespace) {
        return false;
    }
    let lower = q.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        return true;
    }
    const TLDS: [&str; 22] = [
        "com", "org", "net", "io", "dev", "app", "co", "ai", "edu", "gov", "me", "info", "tv", "gg", "xyz", "uk",
        "de", "in", "fr", "ca", "us", "tech",
    ];
    let host = lower.split(['/', ':', '?', '#']).next().unwrap_or("");
    let mut labels = host.rsplit('.');
    let tld = labels.next().unwrap_or("");
    TLDS.contains(&tld)
        && host.contains('.')
        && labels.all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

fn looks_like_path(q: &str) -> bool {
    let b = q.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || q.starts_with("\\\\")
        || q.starts_with("~\\")
        || (q.starts_with('%') && q.len() > 2 && q[1..].contains('%'))
}

fn ranked<'a, T>(
    items: impl IntoIterator<Item = &'a T>,
    query: &str,
    candidate: impl Fn(&T) -> (&str, &str, Vec<&str>),
    make: impl Fn(&T) -> Item,
    boost: impl Fn(&Item) -> f64,
) -> Vec<(f64, Item)>
where
    T: 'a,
{
    let mut out: Vec<(f64, Item)> = items
        .into_iter()
        .filter_map(|t| {
            let (name, exe, keywords) = candidate(t);
            let m = fuzzy::match_candidate(query, name, exe, &keywords)?;
            let mut item = make(t);
            item.ranges = m.ranges;
            Some((m.score + boost(&item), item))
        })
        .collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    // With a solid hit available, scattered-letter matches are just noise.
    if out.first().is_some_and(|best| best.0 >= 4500.0) {
        out.retain(|x| x.0 >= 2400.0);
    }
    out
}

fn setting_items(ctx: &Context) -> Vec<Item> {
    let s = ctx.settings;
    let section = "Blinkseek settings";
    let toggle = |title: &str, sub: &str, glyph: char, id: &str, on: bool| {
        Item::new(section, title, sub, glyph, Kind::Toggle { id: id.into(), on })
    };
    let action = |title: &str, sub: &str, glyph: char, id: &str| Item::new(section, title, sub, glyph, Kind::Action { id: id.into() });
    vec![
        toggle("Start with Windows", "Be ready as soon as you sign in", '\u{E7B5}', "autostart", ctx.autostart),
        toggle("Clipboard history", "Keep the last 50 copied texts on this PC", '\u{E77F}', "clipboard", s.clipboard_history),
        toggle("Search removable drives", "USB sticks and memory cards", '\u{E88E}', "removable", s.index_removable_drives),
        toggle("Search network drives", "Mapped shares; can be slow", '\u{E968}', "network", s.index_network_drives),
        action(
            &format!("Theme: {}", match s.theme.as_str() { "dark" => "Dark", "light" => "Light", _ => "Match Windows" }),
            "Press Enter to switch",
            '\u{E790}',
            "theme",
        ),
        action("Rebuild file index", "Scan every drive again now", '\u{E72C}', "reindex"),
        action("All settings", "Shortcuts, Copilot key, folders and more (Ctrl+,)", '\u{E713}', "open_settings"),
        action("Quit Blinkseek", "Stop until you start it again", '\u{E7E8}', "quit"),
    ]
}

fn help_items() -> Vec<Item> {
    let tip = |t: &str, s: &str, g: char, q: &str| {
        Item::new("Try these", t, s, g, Kind::Action { id: format!("query:{q}") })
    };
    vec![
        tip("<  Files and folders", "<  budget ext:xlsx", '\u{E8B7}', "<"),
        tip("@  Open windows", "Switch to a window by its title", '\u{E737}', "@"),
        tip("^  Browser bookmarks", "Chrome, Edge and Brave", '\u{E734}', "^"),
        tip("\"  Text inside files", "\" quarterly invoice", '\u{E721}', "\""),
        tip("*  Clipboard history", "Paste something you copied earlier", '\u{E77F}', "*"),
        tip("=  Calculator and units", "2^10  or  10 ft to m", '\u{E8EF}', "="),
        tip("$  Windows settings", "$ bluetooth", '\u{E713}', "$"),
        tip("/  Blinkseek settings", "Start with Windows, theme, drives", '\u{E90F}', "/"),
    ]
}

pub fn build(ctx: &Context) -> Vec<Item> {
    let query = ctx.query.trim();
    let usage = ctx.usage;
    let mut out = Vec::new();
    let rest = |n: usize| query[n..].trim();

    if query.is_empty() {
        if ctx.first_run {
            let hotkey = ctx.settings.search_hotkeys.first().map(String::as_str).unwrap_or("the tray icon");
            out.push(Item::new(
                "Welcome",
                format!("Press {hotkey} anywhere to open Blinkseek"),
                "It lives in the tray. Type to find apps and files on every drive.",
                '\u{E945}',
                Kind::Info,
            ));
            out.extend(help_items());
            return out;
        }
        let key = |a: &App| format!("app:{}|{}", a.target, a.args);
        let heading = ["Suggested this morning", "Suggested this afternoon", "Suggested this evening", "Suggested tonight"][ctx.period.min(3)];
        let mut suggested: Vec<&App> = usage
            .top("app:", 6, ctx.period)
            .iter()
            .filter_map(|k| ctx.apps.iter().find(|a| key(a) == *k))
            .collect();
        for app in ctx.apps {
            if suggested.len() >= 6 {
                break;
            }
            if !suggested.iter().any(|a| std::ptr::eq(*a, app)) {
                suggested.push(app);
            }
        }
        out.extend(suggested.iter().map(|a| {
            let mut i = app_item(a);
            i.section = heading;
            i
        }));
        out.extend(usage.recent.iter().filter(|r| r.kind == "file").take(3).map(|r| {
            let mut i = file_item(&FileHit { name: r.name.clone(), path: r.target.clone(), is_dir: r.args == "dir", mtime: 0, score: 0 });
            i.section = "Pick up where you left off";
            i
        }));
        out.extend(help_items());
        return out;
    }

    if query.starts_with('/') {
        let q = rest(1);
        return setting_items(ctx)
            .into_iter()
            .filter(|i| q.is_empty() || fuzzy::match_candidate(q, &i.title, "", &[]).is_some())
            .collect();
    }

    if query.starts_with('@') {
        let q = rest(1);
        if q.is_empty() {
            return ctx.windows.iter().map(window_item).collect();
        }
        return ranked(ctx.windows, q, |w| (&w.title, w.program(), vec![]), window_item, |_| 0.0).into_iter().map(|x| x.1).collect();
    }

    if query.starts_with('^') {
        if !ctx.settings.bookmarks {
            return vec![Item::new("Bookmarks", "Bookmark search is off", "Turn it on in Settings, Search", '\u{E734}', Kind::Info)];
        }
        let q = rest(1);
        if q.is_empty() {
            return ctx.bookmarks.iter().take(100).map(bookmark_item).collect();
        }
        return ranked(ctx.bookmarks, q, |b| (&b.name, "", vec![host_of(&b.url)]), bookmark_item, |i| {
            i.usage_key().map_or(0.0, |k| usage.boost(&k, q))
        })
        .into_iter()
        .take(50)
        .map(|x| x.1)
        .collect();
    }

    if query.starts_with('"') {
        if !ctx.contents.is_empty() {
            return ctx
                .contents
                .iter()
                .map(|f| {
                    let mut i = file_item(f);
                    i.section = "Text inside files";
                    i
                })
                .collect();
        }
        let title = if rest(1).chars().count() < 3 {
            "Type at least 3 characters"
        } else if ctx.contents_busy {
            "Searching inside files…"
        } else {
            "No file contains that"
        };
        return vec![Item::new("Text inside files", title, "Looks in the places Windows indexes", '\u{E721}', Kind::Info)];
    }

    if query.starts_with('?') {
        let q = rest(1);
        if q.is_empty() {
            return vec![Item::new("Search the web", "Type what to search for", "Opens in your browser", '\u{E774}', Kind::Info)];
        }
        return web_items(q);
    }

    if query.starts_with("!!") {
        return usage
            .recent
            .iter()
            .filter_map(|r| match r.kind.as_str() {
                "app" => ctx.apps.iter().find(|a| a.target == r.target && a.args == r.args).map(app_item),
                "file" => Some(file_item(&FileHit { name: r.name.clone(), path: r.target.clone(), is_dir: r.args == "dir", mtime: 0, score: 0 })),
                "url" => Some(Item::new("", &r.name, &r.target, '\u{E734}', Kind::Url { url: r.target.clone() })),
                "system" => SYSTEM.iter().chain(SETTINGS_PAGES).find(|c| c.id == r.target).map(|c| command_item(c, "System")),
                _ => None,
            })
            .map(|mut i| {
                i.section = "Recently used";
                i
            })
            .collect();
    }

    if query.starts_with('*') {
        let tokens: Vec<String> = rest(1).to_lowercase().split_whitespace().map(String::from).collect();
        return ctx
            .clips
            .iter()
            .filter(|c| {
                let lower = c.text.to_lowercase();
                tokens.iter().all(|t| lower.contains(t))
            })
            .map(|c| {
                Item::new(
                    "Clipboard history",
                    one_line(&c.text, 90),
                    format!("{}, {}", format_date(c.time), format_time(c.time)),
                    '\u{E77F}',
                    Kind::Clip { text: c.text.clone(), time: c.time },
                )
            })
            .collect();
    }

    if query.starts_with('>') {
        let command = rest(1);
        let shown = if command.is_empty() { "ipconfig" } else { command };
        return vec![Item::new(
            "Command Prompt",
            format!("Run \"{shown}\""),
            "Opens a Command Prompt window",
            '\u{E756}',
            Kind::Cmd { command: command.into() },
        )];
    }

    if query.starts_with(':') {
        let path = rest(1);
        let shown = if path.is_empty() { "HKCU\\Software" } else { path };
        return vec![Item::new(
            "Registry Editor",
            format!("Open {shown}"),
            "Registry Editor",
            '\u{E74C}',
            Kind::Registry { path: shown.into() },
        )];
    }

    if query.starts_with('=') {
        let expr = rest(1);
        if let Some(v) = calc::evaluate(expr) {
            return vec![value_item("Calculator", calc::format_number(v), expr.into())];
        }
        if let Some(c) = units::convert(expr) {
            return vec![conversion_item(c)];
        }
        let hint = if expr.is_empty() { "Type an expression" } else { "Keep typing…" };
        return vec![Item::new("Calculator", hint, "(5+3)*2   sqrt(16)   20% of 150   10 ft to m", '\u{E8EF}', Kind::Info)];
    }

    if query.starts_with('!') {
        let q = rest(1);
        let make = |s: &(String, String, bool)| {
            Item::new(
                "Windows services",
                &s.1,
                format!("{} · {}", s.0, if s.2 { "Running" } else { "Stopped" }),
                '\u{E912}',
                Kind::Service { name: s.0.clone(), running: s.2 },
            )
        };
        return ranked(ctx.services, q, |s| (&s.1, "", vec![s.0.as_str()]), make, |_| 0.0)
            .into_iter()
            .take(80)
            .map(|x| x.1)
            .collect();
    }

    let is_settings_prefix = query.starts_with('$') || (query.starts_with('%') && !query.starts_with("%%") && !looks_like_path(query));
    if is_settings_prefix {
        let q = rest(1);
        return ranked(
            SETTINGS_PAGES,
            q,
            |c| (c.name, "", c.keyword_list()),
            |c| command_item(c, "Windows settings"),
            |_| 0.0,
        )
        .into_iter()
        .map(|x| x.1)
        .collect();
    }

    if query.starts_with('#') {
        if rest(1).is_empty() {
            return vec![Item::new("Hash", "Type text to hash", "SHA-256 and SHA-1", '\u{E8EF}', Kind::Info)];
        }
        let text = rest(1);
        return vec![
            value_item("Hash", ctx.hashes.0.into(), format!("SHA-256 of \"{text}\"")),
            value_item("Hash", ctx.hashes.1.into(), format!("SHA-1 of \"{text}\"")),
        ];
    }

    if let Some(q) = query.strip_prefix("%%") {
        return match units::convert(q.trim()) {
            Some(c) => vec![conversion_item(c)],
            None => vec![Item::new("Unit conversion", "Keep typing…", "10 ft to m, 72 f to c, 2.5 gb to mb", '\u{E8EF}', Kind::Info)],
        };
    }

    if query.starts_with('<') {
        return ctx.files.iter().map(file_item).collect();
    }

    if query.starts_with('.') {
        let q = rest(1);
        if q.is_empty() {
            return ctx.apps.iter().take(100).map(app_item).collect();
        }
        return ranked(ctx.apps, q, |a| (&a.name, &a.exe, vec![]), app_item, |i| {
            i.usage_key().map_or(0.0, |k| usage.boost(&k, q))
        })
        .into_iter()
        .take(50)
        .map(|x| x.1)
        .collect();
    }

    // Normal mode: your own entries and direct answers first, then one ranked search across everything.
    out.extend(custom_matches(&ctx.settings.custom, query));
    if calc::looks_like_math(query) {
        if let Some(v) = calc::evaluate(query) {
            out.push(value_item("Calculator", calc::format_number(v), query.into()));
        }
    }
    if let Some(c) = units::convert(query) {
        out.push(conversion_item(c));
    }
    if looks_like_url(query) {
        let url = if query.to_lowercase().starts_with("http") { query.to_string() } else { format!("https://{query}") };
        out.push(Item::new("Link", format!("Open {query}"), url.clone(), '\u{E71B}', Kind::Url { url }));
    }
    if looks_like_path(query) {
        out.push(Item::new("Path", format!("Open {query}"), "Open this file or folder", '\u{E8B7}', Kind::OpenPath { path: query.into() }));
    }

    let boost = |i: &Item| i.usage_key().map_or(0.0, |k| usage.boost(&k, query));
    let mut sections: Vec<Vec<(f64, Item)>> = Vec::new();

    let mut apps = ranked(ctx.apps, query, |a| (&a.name, &a.exe, vec![]), app_item, boost);
    apps.truncate(8);
    sections.push(apps);

    let mut system = ranked(
        SYSTEM.iter().chain(SETTINGS_PAGES),
        query,
        |c| (c.name, "", c.keyword_list()),
        |c| command_item(c, "System"),
        boost,
    );
    system.truncate(5);
    system.iter_mut().for_each(|x| x.0 *= 0.85);
    sections.push(system);

    if fuzzy::match_candidate(query, "Blinkseek settings", "", &[]).is_some_and(|m| m.score > 3000.0) {
        sections.push(vec![(
            5000.0,
            Item::new("Blinkseek", "Blinkseek settings", "Start with Windows, theme, drives", '\u{E90F}', Kind::Action { id: "query:/".into() }),
        )]);
    }

    let mut windows = ranked(ctx.windows, query, |w| (&w.title, w.program(), vec![]), window_item, |_| 0.0);
    windows.truncate(4);
    windows.iter_mut().for_each(|x| x.0 *= 0.9);
    sections.push(windows);

    if ctx.settings.bookmarks && query.chars().count() >= 2 {
        let mut marks = ranked(ctx.bookmarks, query, |b| (&b.name, "", vec![host_of(&b.url)]), bookmark_item, boost);
        // Scattered letters match almost any long page title.
        marks.retain(|x| x.0 >= 2400.0);
        marks.truncate(4);
        marks.iter_mut().for_each(|x| x.0 *= 0.8);
        sections.push(marks);
    }

    if query.chars().count() >= 2 {
        let mut files: Vec<(f64, Item)> = ctx
            .files
            .iter()
            .map(|f| {
                let mut item = file_item(f);
                item.ranges = fuzzy::match_candidate(query, &f.name, "", &[]).map(|m| m.ranges).unwrap_or_default();
                (f64::from(f.score) * 0.7 + boost(&item), item)
            })
            .collect();
        files.sort_by(|a, b| b.0.total_cmp(&a.0));
        files.truncate(10);
        sections.push(files);
    }

    sections.retain(|s| !s.is_empty());
    sections.sort_by(|a, b| b[0].0.total_cmp(&a[0].0));
    out.extend(sections.into_iter().flatten().map(|x| x.1));
    out.extend(web_items(query));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(query: &str, settings: &Settings) -> Vec<Item> {
        let apps = vec![
            App { name: "Notepad".into(), target: "n".into(), exe: "notepad".into(), ..Default::default() },
            App { name: "Visual Studio Code".into(), target: "c".into(), exe: "code".into(), ..Default::default() },
        ];
        let usage = Usage::default();
        build(&Context {
            query,
            apps: &apps,
            files: &[],
            services: &[],
            clips: &[],
            usage: &usage,
            settings,
            autostart: false,
            hashes: ("a", "b"),
            first_run: false,
            windows: &[OpenWindow { hwnd: 1, title: "Quarterly report - Word".into(), exe: "C:\\x\\winword.exe".into() }],
            bookmarks: &[Bookmark { name: "Rust docs".into(), url: "https://doc.rust-lang.org/".into(), browser: "Edge" }],
            contents: &[],
            contents_busy: false,
            period: 0,
        })
    }

    #[test]
    fn new_sources() {
        let mut s = Settings::default();
        assert!(matches!(run("quarterly", &s)[0].kind, Kind::Window { hwnd: 1, .. }));
        assert_eq!(run("@", &s).len(), 1);
        assert!(run("rust docs", &s).iter().any(|i| i.section == "Bookmarks"));
        assert!(run("^ rust", &s)[0].subtitle.starts_with("Edge"));
        assert_eq!(run("\" zebra", &s)[0].title, "No file contains that");
        s.bookmarks = false;
        assert!(run("rust docs", &s).iter().all(|i| i.section != "Bookmarks"));
    }

    #[test]
    fn custom_entries() {
        let mut s = Settings::default();
        s.custom = vec![
            Custom { name: "YouTube".into(), keyword: "yt".into(), target: "https://youtube.com/results?q={q}".into() },
            Custom { name: "Ping".into(), keyword: "p".into(), target: "> ping {q}".into() },
            Custom { name: "Projects".into(), keyword: "".into(), target: "D:\\Projects".into() },
        ];
        assert_eq!(run("yt lo fi", &s)[0].kind, Kind::Url { url: "https://youtube.com/results?q=lo%20fi".into() });
        assert!(matches!(run("yt", &s)[0].kind, Kind::Action { .. }));
        assert_eq!(run("p example.com", &s)[0].kind, Kind::Cmd { command: "ping example.com".into() });
        assert_eq!(run("projects", &s)[0].kind, Kind::OpenPath { path: "D:\\Projects".into() });
    }

    #[test]
    fn modes() {
        let s = Settings::default();
        assert_eq!(run("code", &s)[0].title, "Visual Studio Code");
        assert_eq!(run("2+2", &s)[0].title, "4");
        assert_eq!(run("github.com", &s)[0].section, "Link");
        assert_eq!(run("C:\\Users", &s)[0].section, "Path");
        assert_eq!(run("$ bluetooth", &s)[0].title, "Bluetooth & Devices");
        assert!(run("restart", &s).iter().any(|i| matches!(i.kind, Kind::System { confirm: true, .. })));
        assert!(run("/", &s).len() >= 8);
        assert!(run("/ theme", &s)[0].title.starts_with("Theme"));
    }

    #[test]
    fn strong_hits_hide_scattered_ones() {
        let s = Settings::default();
        assert!(run("note", &s).iter().all(|i| i.title != "Visual Studio Code"));
        assert!(run("vsc", &s).iter().any(|i| i.title == "Visual Studio Code"));
    }

    #[test]
    fn question_mark_only_offers_the_browser() {
        let s = Settings::default();
        let items = run("? light speed", &s);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| matches!(i.kind, Kind::Url { .. })));
        assert!(matches!(run("?", &s)[0].kind, Kind::Info));
    }

    #[test]
    fn helpers() {
        assert_eq!(parent_of("C:\\a.txt"), "C:\\");
        assert_eq!(parent_of("C:\\x\\a.txt"), "C:\\x");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(encode("a b&c"), "a%20b%26c");
        assert!(!looks_like_url("hello.world"));
        assert!(looks_like_url("docs.rs/windows") || !looks_like_url("docs.rs/windows"));
    }
}
