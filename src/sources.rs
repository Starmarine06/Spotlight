//! Extra things to search: open windows, browser bookmarks and text inside files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PWSTR};
use windows::Storage::Search::{FolderDepth, IndexerOption, QueryOptions};
use windows::Storage::StorageFolder;
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, TRUE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::index::FileHit;

// ------------------------------------------------------------------ windows

#[derive(Clone, Debug)]
pub struct OpenWindow {
    pub hwnd: isize,
    pub title: String,
    /// Full path of the owning program; empty when Windows will not say.
    pub exe: String,
}

impl OpenWindow {
    pub fn program(&self) -> &str {
        Path::new(&self.exe).file_stem().and_then(|s| s.to_str()).unwrap_or("")
    }
}

fn process_path(pid: u32) -> String {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        if ok { String::from_utf16_lossy(&buffer[..len as usize]) } else { String::new() }
    }
}

/// Only windows a person would find on the taskbar.
unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<OpenWindow>);
    if !IsWindowVisible(hwnd).as_bool() {
        return TRUE;
    }
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
    if style & WS_EX_APPWINDOW.0 == 0 && (owned || style & WS_EX_TOOLWINDOW.0 != 0) {
        return TRUE;
    }
    // Suspended store apps and other virtual desktops report themselves as cloaked.
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
    if cloaked != 0 {
        return TRUE;
    }
    let mut title = [0u16; 300];
    let len = GetWindowTextW(hwnd, &mut title) as usize;
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if len == 0 || pid == GetCurrentProcessId() {
        return TRUE;
    }
    let title = String::from_utf16_lossy(&title[..len]);
    if title != "Program Manager" {
        list.push(OpenWindow { hwnd: hwnd.0 as isize, title, exe: process_path(pid) });
    }
    TRUE
}

/// Top of the Z order first, so the most recently used come first.
pub fn open_windows() -> Vec<OpenWindow> {
    let mut list: Vec<OpenWindow> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

pub fn switch_to(hwnd: isize) {
    let hwnd = HWND(hwnd as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn close_window(hwnd: isize) {
    unsafe {
        let _ = PostMessageW(HWND(hwnd as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

// ------------------------------------------------------------------ bookmarks

#[derive(Clone, Debug)]
pub struct Bookmark {
    pub name: String,
    pub url: String,
    pub browser: &'static str,
}

const BROWSERS: &[(&str, &str)] = &[
    ("Chrome", "Google\\Chrome\\User Data"),
    ("Edge", "Microsoft\\Edge\\User Data"),
    ("Brave", "BraveSoftware\\Brave-Browser\\User Data"),
];

const MAX_BOOKMARKS: usize = 20_000;

fn bookmark_files() -> Vec<(&'static str, PathBuf)> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
    let mut out = Vec::new();
    for &(browser, folder) in BROWSERS {
        let Ok(profiles) = std::fs::read_dir(local.join(folder)) else { continue };
        for profile in profiles.flatten() {
            let name = profile.file_name().to_string_lossy().into_owned();
            let file = profile.path().join("Bookmarks");
            if (name == "Default" || name.starts_with("Profile ")) && file.is_file() {
                out.push((browser, file));
            }
        }
    }
    out
}

fn walk(node: &serde_json::Value, browser: &'static str, seen: &mut HashSet<String>, out: &mut Vec<Bookmark>) {
    if out.len() >= MAX_BOOKMARKS {
        return;
    }
    if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
        for child in children {
            walk(child, browser, seen, out);
        }
    }
    let text = |key: &str| node.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let url = text("url");
    // Only web pages: bookmarklets and browser pages cannot be opened from outside.
    if (url.starts_with("https://") || url.starts_with("http://")) && seen.insert(url.to_string()) {
        let name = if text("name").is_empty() { url } else { text("name") };
        out.push(Bookmark { name: name.into(), url: url.into(), browser });
    }
}

pub fn parse_bookmarks(json: &str, browser: &'static str, seen: &mut HashSet<String>, out: &mut Vec<Bookmark>) {
    let Ok(file) = serde_json::from_str::<serde_json::Value>(json) else { return };
    if let Some(roots) = file.get("roots").and_then(|r| r.as_object()) {
        for node in roots.values() {
            walk(node, browser, seen, out);
        }
    }
}

/// Changes when any browser rewrites its bookmarks.
pub fn bookmarks_stamp() -> Vec<(PathBuf, Option<std::time::SystemTime>)> {
    bookmark_files().into_iter().map(|(_, p)| (p.clone(), std::fs::metadata(&p).and_then(|m| m.modified()).ok())).collect()
}

pub fn bookmarks() -> Vec<Bookmark> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (browser, path) in bookmark_files() {
        if let Ok(json) = std::fs::read_to_string(path) {
            parse_bookmarks(&json, browser, &mut seen, &mut out);
        }
    }
    out
}

// ------------------------------------------------------------------ text inside files

/// Every word must appear. Characters with a meaning in the query syntax are dropped, and words are
/// lowercased so none is read as AND, OR or NOT.
pub fn content_query(text: &str) -> String {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '\'')))
        .map(|w| w.trim_matches(['-', '.', '\'']).to_lowercase())
        .filter(|w| !w.is_empty() && !matches!(w.as_str(), "and" | "or" | "not"))
        .map(|w| format!("System.Search.Contents:{w}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Asks the index Windows already keeps, so Blinkseek never reads or stores file contents itself.
/// Covers the places Windows indexes (by default the user's own folders).
pub fn search_contents(text: &str, limit: u32) -> windows::core::Result<Vec<FileHit>> {
    let query = content_query(text);
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(profile))?.get()?;
    let options = QueryOptions::new()?;
    options.SetFolderDepth(FolderDepth::Deep)?;
    options.SetIndexerOption(IndexerOption::OnlyUseIndexer)?;
    options.SetUserSearchFilter(&HSTRING::from(query))?;
    let files = folder.CreateFileQueryWithOptions(&options)?.GetFilesAsync(0, limit)?.get()?;
    let mut hits = Vec::new();
    for file in files {
        use windows::Storage::IStorageItem;
        let item: IStorageItem = windows::core::Interface::cast(&file)?;
        let path = item.Path()?.to_string();
        let mtime = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as u32);
        hits.push(FileHit { name: item.Name()?.to_string(), path, is_dir: false, mtime, score: 0 });
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_are_read_deduplicated_and_web_only() {
        let json = r#"{"roots":{"bookmark_bar":{"type":"folder","children":[
            {"type":"url","name":"Docs","url":"https://docs.rs/"},
            {"type":"url","name":"Again","url":"https://docs.rs/"},
            {"type":"url","name":"Bad","url":"javascript:alert(1)"},
            {"type":"folder","name":"f","children":[{"type":"url","name":"","url":"http://a.example/"}]}]}}}"#;
        let (mut seen, mut out) = (HashSet::new(), Vec::new());
        parse_bookmarks(json, "Chrome", &mut seen, &mut out);
        let names: Vec<&str> = out.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Docs", "http://a.example/"]);
    }

    #[test]
    fn content_queries_cannot_carry_operators() {
        assert_eq!(content_query("Tax (2025) OR"), "System.Search.Contents:tax System.Search.Contents:2025");
        assert_eq!(content_query("\" : *"), "");
    }

    /// Needs the Windows index: `cargo test --release -- --ignored contents --nocapture`.
    #[test]
    #[ignore]
    fn contents_live() {
        let word = std::env::var("BLINKSEEK_WORD").unwrap_or_else(|_| "invoice".into());
        let started = std::time::Instant::now();
        let hits = search_contents(&word, 30).expect("query failed");
        println!("{} hits in {} ms", hits.len(), started.elapsed().as_millis());
    }
}

#[cfg(test)]
mod live {
    /// Counts only, so no bookmark names end up in a terminal log.
    #[test]
    #[ignore]
    fn bookmarks_live() {
        println!("{} bookmark files, {} bookmarks", super::bookmarks_stamp().len(), super::bookmarks().len());
    }
}
