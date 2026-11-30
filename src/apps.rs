//! Finds launchable apps: everything in shell:AppsFolder (Start Menu and Store apps), desktop shortcuts,
//! registered App Paths and a few system tools. Cached on disk so apps are searchable the instant we start.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_PropertyStore, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};

use crate::index::wide;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct App {
    pub name: String,
    /// What gets launched: a file, a URI or "shell:AppsFolder\<id>".
    pub target: String,
    pub args: String,
    /// The real file on disk when known (for "show in folder" and "copy path").
    pub path: String,
    /// Executable base name, so "winword" or "code" find apps with fancier names.
    pub exe: String,
}

fn is_junk(name: &str, target: &str) -> bool {
    let n = name.to_lowercase();
    let t = target.to_lowercase();
    ["uninstall", "unins000", "documentation", "release notes", "readme", "help manual", "license", "terms of service"]
        .iter()
        .any(|w| n.contains(w))
        || n.starts_with("remove ")
        || n == "website"
        || n == "homepage"
        || [".txt", ".chm", ".html", ".htm", ".pdf", ".url"].iter().any(|e| t.ends_with(e) && !t.starts_with("shell:"))
        || t.starts_with("http")
        || t.starts_with("shell:appsfolder\\http")
}

fn stem(path: &str) -> String {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

unsafe fn take(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

/// PKEY_Link_TargetParsingPath
const LINK_TARGET: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0xB9B4B3FC_2B51_4A42_B5D8_324146AFCF25),
    pid: 2,
};

unsafe fn link_target(item: &IShellItem) -> String {
    let Ok(store) = item.BindToHandler::<_, IPropertyStore>(None::<&IBindCtx>, &BHID_PropertyStore) else {
        return String::new();
    };
    let Ok(value) = store.GetValue(&LINK_TARGET) else { return String::new() };
    let s = value.to_string();
    if Path::new(&s).is_file() {
        s
    } else {
        String::new()
    }
}

/// Must run on a COM initialised thread.
fn apps_folder(out: &mut Vec<App>) -> windows::core::Result<()> {
    unsafe {
        let name = wide("shell:AppsFolder");
        let folder: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None::<&IBindCtx>, &BHID_EnumItems)?;
        loop {
            let mut next: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0;
            if items.Next(&mut next, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = next[0].take() else { break };
            let item = item.cast::<IShellItem>()?;
            let (Ok(display), Ok(id)) = (item.GetDisplayName(SIGDN_NORMALDISPLAY), item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING))
            else {
                continue;
            };
            let (display, id) = (take(display), take(id));
            let target = format!("shell:AppsFolder\\{id}");
            if display.trim().is_empty() || id.is_empty() || is_junk(&display, &target) || is_junk(&display, &id) {
                continue;
            }
            let path = link_target(&item);
            let exe = if path.to_lowercase().ends_with(".exe") { stem(&path) } else { String::new() };
            out.push(App { name: display, target, args: String::new(), path, exe });
        }
    }
    Ok(())
}

fn desktop(out: &mut Vec<App>) {
    let dirs = [
        std::env::var("USERPROFILE").map(|p| format!("{p}\\Desktop")),
        std::env::var("OneDrive").map(|p| format!("{p}\\Desktop")),
        std::env::var("PUBLIC").map(|p| format!("{p}\\Desktop")),
    ];
    for dir in dirs.into_iter().flatten() {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
                continue;
            }
            let full = path.to_string_lossy().into_owned();
            let name = stem(&full);
            if !name.is_empty() && !is_junk(&name, &full) {
                out.push(App { name, target: full.clone(), path: full, ..Default::default() });
            }
        }
    }
}

unsafe fn reg_string(key: HKEY, sub: &[u16]) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = RegGetValueW(
        key,
        PCWSTR(sub.as_ptr()),
        PCWSTR::null(),
        RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
        None,
        Some(buf.as_mut_ptr() as *mut _),
        Some(&mut size),
    );
    (r.0 == 0).then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
}

/// Executables registered under "App Paths" that have no Start Menu entry.
fn app_paths(out: &mut Vec<App>) {
    let sub = wide("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths");
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(hive, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut key).0 != 0 {
                continue;
            }
            for i in 0.. {
                let mut name = [0u16; 260];
                let mut len = name.len() as u32;
                if RegEnumKeyExW(key, i, PWSTR(name.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None).0 != 0 {
                    break;
                }
                let Some(value) = reg_string(key, &name[..=len as usize]) else { continue };
                let path = value.trim_matches('"').to_string();
                if !path.to_lowercase().ends_with(".exe") || !Path::new(&path).is_file() {
                    continue;
                }
                let exe = stem(&String::from_utf16_lossy(&name[..len as usize]));
                if !is_junk(&exe, &path) {
                    out.push(App { name: exe.clone(), target: path.clone(), path, exe, ..Default::default() });
                }
            }
            let _ = RegCloseKey(key);
        }
    }
}

fn system_tools(out: &mut Vec<App>) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    for (name, file) in [
        ("Command Prompt", "System32\\cmd.exe"),
        ("Windows PowerShell", "System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
        ("Task Manager", "System32\\Taskmgr.exe"),
        ("Control Panel", "System32\\control.exe"),
        ("Registry Editor", "regedit.exe"),
        ("File Explorer", "explorer.exe"),
        ("Device Manager", "System32\\devmgmt.msc"),
        ("Disk Management", "System32\\diskmgmt.msc"),
        ("Services", "System32\\services.msc"),
        ("Computer Management", "System32\\compmgmt.msc"),
        ("Event Viewer", "System32\\eventvwr.msc"),
        ("Resource Monitor", "System32\\resmon.exe"),
        ("System Information", "System32\\msinfo32.exe"),
        ("Character Map", "System32\\charmap.exe"),
        ("Remote Desktop Connection", "System32\\mstsc.exe"),
    ] {
        let path = format!("{windir}\\{file}");
        if Path::new(&path).is_file() {
            out.push(App { name: name.into(), target: path.clone(), exe: stem(&path), path, ..Default::default() });
        }
    }
}

/// One entry per name; earlier sources win but borrow the executable details of later duplicates.
fn dedupe(all: Vec<App>) -> Vec<App> {
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut by_path: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<App> = Vec::new();
    for app in all {
        let key = app.name.trim().to_lowercase();
        let path = app.path.to_lowercase();
        let existing = by_name.get(&key).or_else(|| (!path.is_empty()).then(|| by_path.get(&path)).flatten());
        if let Some(&i) = existing {
            if out[i].path.is_empty() && !path.is_empty() {
                out[i].path = app.path;
                by_path.insert(path, i);
            }
            if out[i].exe.is_empty() {
                out[i].exe = app.exe;
            }
            continue;
        }
        by_name.insert(key, out.len());
        if !path.is_empty() {
            by_path.insert(path, out.len());
        }
        out.push(app);
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Must run on a COM initialised thread.
pub fn scan() -> Vec<App> {
    let mut all = Vec::new();
    if let Err(e) = apps_folder(&mut all) {
        crate::settings::log(&format!("Apps folder scan failed: {e}"));
    }
    system_tools(&mut all);
    desktop(&mut all);
    app_paths(&mut all);
    dedupe(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junk_and_duplicates() {
        assert!(is_junk("Uninstall Foo", "c:\\foo\\unins000.exe"));
        assert!(!is_junk("Notepad", "shell:AppsFolder\\Microsoft.Notepad"));
        let a = |n: &str, p: &str, e: &str| App { name: n.into(), path: p.into(), exe: e.into(), ..Default::default() };
        let out = dedupe(vec![a("Word", "", ""), a("word", "c:\\w\\winword.exe", "winword"), a("winword", "c:\\w\\winword.exe", "winword")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].exe, "winword");
    }
}
