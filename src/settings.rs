//! Data folder, settings.json and the log file.

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use windows::core::PWSTR;
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Settings {
    pub search_hotkeys: Vec<String>,
    pub clipboard_hotkeys: Vec<String>,
    /// Empty means every drive. Otherwise only these folders are indexed.
    pub index_roots: Vec<String>,
    pub excluded_folders: Vec<String>,
    pub index_dot_folders: bool,
    pub index_removable_drives: bool,
    pub index_network_drives: bool,
    pub clipboard_history: bool,
    pub bookmarks: bool,
    pub animations: bool,
    pub custom: Vec<Custom>,
    /// "system", "dark" or "light".
    pub theme: String,
    pub welcomed: bool,
}

/// A user's own entry. The target is a link, a file, folder or program, or "> command".
/// "{q}" in it is replaced by what is typed after the keyword.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Custom {
    pub name: String,
    pub keyword: String,
    pub target: String,
}

impl Default for Settings {
    fn default() -> Self {
        let list = |s: &[&str]| s.iter().map(|x| x.to_string()).collect();
        Self {
            search_hotkeys: list(&["Ctrl+Alt+Space"]),
            clipboard_hotkeys: list(&["Ctrl+Alt+C"]),
            index_roots: vec![],
            excluded_folders: list(&[
                "AppData", "node_modules", ".git", "__pycache__", "$Recycle.Bin", "System Volume Information",
                "$WinREAgent", "WindowsApps", "WpSystem", "shadercache",
            ]),
            index_dot_folders: false,
            index_removable_drives: true,
            index_network_drives: false,
            clipboard_history: true,
            bookmarks: true,
            animations: true,
            custom: vec![],
            theme: "system".into(),
            welcomed: false,
        }
    }
}

fn packaged_family() -> Option<String> {
    let mut len = 0u32;
    unsafe {
        let _ = GetCurrentPackageFamilyName(&mut len, PWSTR::null());
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        if GetCurrentPackageFamilyName(&mut len, PWSTR(buf.as_mut_ptr())).0 != 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len.saturating_sub(1) as usize]))
    }
}

pub fn is_packaged() -> bool {
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| packaged_family().is_some())
}

/// BLINKSEEK_HOME relocates everything (tests, portable use). A Store install uses the package's LocalState so
/// that "open settings file" points at a path other programs can really see.
pub fn data_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into()));
        let dir = match std::env::var_os("BLINKSEEK_HOME") {
            Some(home) => PathBuf::from(home),
            None => match packaged_family() {
                Some(family) => local.join("Packages").join(family).join("LocalState"),
                None => local.join("Blinkseek"),
            },
        };
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
}

pub fn log(message: &str) {
    let path = data_dir().join("blinkseek.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let now = crate::index::now_unix();
        let _ = writeln!(f, "[{} {}] {message}", crate::results::format_date(now), crate::results::format_time(now));
    }
}

pub fn read_json<T: serde::de::DeserializeOwned + Default>(file: &str) -> T {
    std::fs::read_to_string(data_dir().join(file))
        .ok()
        .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Writes through a temporary file so a crash cannot leave a half written one.
pub fn write_json<T: Serialize>(file: &str, value: &T) {
    let path = data_dir().join(file);
    let tmp = path.with_extension("tmp");
    let result = serde_json::to_vec_pretty(value)
        .map_err(std::io::Error::from)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|_| std::fs::rename(&tmp, &path));
    if let Err(e) = result {
        log(&format!("Could not save {file}: {e}"));
    }
}

pub fn path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn load() -> Settings {
    let existed = path().exists();
    let settings: Settings = read_json("settings.json");
    if !existed {
        write_json("settings.json", &settings);
    }
    settings
}

pub fn save(settings: &Settings) {
    write_json("settings.json", settings);
}
