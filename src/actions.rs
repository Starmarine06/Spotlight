//! Everything that touches the system on the user's behalf: launching, power, clipboard, services and hashing.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA1_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::Security::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Services::*;
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{SHEmptyRecycleBinW, ShellExecuteW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL};

use crate::index::wide;

const CF_UNICODETEXT: u32 = 13;

pub fn error_box(message: &str) {
    let m = wide(message);
    unsafe {
        MessageBoxW(None, PCWSTR(m.as_ptr()), w!("Blinkseek"), MB_OK | MB_ICONERROR);
    }
}

/// Expands "~\x" and %VAR%.
pub fn expand(path: &str) -> String {
    let mut s = path.to_string();
    if let Some(rest) = s.strip_prefix("~\\").or_else(|| s.strip_prefix("~/")) {
        s = format!("{}\\{rest}", std::env::var("USERPROFILE").unwrap_or_default());
    }
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(start) = rest.find('%') {
        let Some(end) = rest[start + 1..].find('%').map(|e| start + 1 + e) else { break };
        match std::env::var(&rest[start + 1..end]) {
            Ok(v) => {
                out.push_str(&rest[..start]);
                out.push_str(&v);
                rest = &rest[end + 1..];
            }
            Err(_) => {
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            }
        }
    }
    out + rest
}

fn shell_execute(verb: &str, file: &str, args: &str, dir: &str) -> bool {
    let (v, f, a, d) = (wide(verb), wide(file), wide(args), wide(dir));
    let opt = |s: &str, w: &Vec<u16>| if s.is_empty() { PCWSTR::null() } else { PCWSTR(w.as_ptr()) };
    let r = unsafe {
        ShellExecuteW(HWND::default(), opt(verb, &v), PCWSTR(f.as_ptr()), opt(args, &a), opt(dir, &d), SW_SHOWNORMAL)
    };
    r.0 as usize > 32
}

pub fn launch(target: &str, args: &str, admin: bool) {
    let target = expand(target);
    let dir = std::path::Path::new(&target)
        .is_file()
        .then(|| std::path::Path::new(&target).parent().map(|p| p.to_string_lossy().into_owned()))
        .flatten()
        .unwrap_or_default();
    if !shell_execute(if admin { "runas" } else { "" }, &target, args, &dir) && !admin {
        error_box(&format!("Could not open:\n{target}"));
    }
}

pub fn reveal(path: &str) {
    if std::path::Path::new(path).exists() {
        shell_execute("", "explorer.exe", &format!("/select,\"{path}\""), "");
    }
}

pub fn run_command(command: &str) {
    let args = if command.is_empty() { String::new() } else { format!("/k {command}") };
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    shell_execute("", "cmd.exe", &args, &home);
}

pub fn registry_path(input: &str) -> String {
    let p = input.trim().replace('/', "\\");
    let upper = p.to_ascii_uppercase();
    let full = [("HKLM", "HKEY_LOCAL_MACHINE"), ("HKCU", "HKEY_CURRENT_USER"), ("HKCR", "HKEY_CLASSES_ROOT"), ("HKU", "HKEY_USERS")]
        .iter()
        .find(|(short, _)| upper.starts_with(short))
        .map_or(p.clone(), |(short, long)| format!("{long}{}", &p[short.len()..]));
    if full.to_ascii_lowercase().starts_with("computer\\") {
        full
    } else {
        format!("Computer\\{full}")
    }
}

pub fn open_registry(path: &str) {
    let value = wide(&registry_path(path));
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Regedit"),
            w!("LastKey"),
            REG_SZ.0,
            Some(value.as_ptr() as *const _),
            (value.len() * 2) as u32,
        );
    }
    shell_execute("", "regedit.exe", "", "");
}

fn enable_shutdown_privilege() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return;
        }
        let mut luid = Default::default();
        if LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut luid).is_ok() {
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            let _ = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
        }
        let _ = windows::Win32::Foundation::CloseHandle(token);
    }
}

fn tap(key: VIRTUAL_KEY) {
    send_keys(&[(key, false), (key, true)]);
}

fn send_keys(keys: &[(VIRTUAL_KEY, bool)]) {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(vk, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() },
            },
        })
        .collect();
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn paste_keystroke() {
    send_keys(&[(VK_CONTROL, false), (VK_V, false), (VK_V, true), (VK_CONTROL, true)]);
}

pub fn system(id: &str) {
    unsafe {
        match id {
            "lock" => {
                let _ = LockWorkStation();
            }
            "sleep" | "hibernate" => {
                enable_shutdown_privilege();
                SetSuspendState(id == "hibernate", false, false);
            }
            "signout" => {
                let _ = ExitWindowsEx(EWX_LOGOFF, SHUTDOWN_REASON(0));
            }
            "shutdown" => {
                shell_execute("", "shutdown.exe", "/s /t 0", "");
            }
            "restart" => {
                shell_execute("", "shutdown.exe", "/r /t 0", "");
            }
            "mute" => tap(VK_VOLUME_MUTE),
            "volume_up" => tap(VK_VOLUME_UP),
            "volume_down" => tap(VK_VOLUME_DOWN),
            "empty_recycle_bin" => {
                let _ = SHEmptyRecycleBinW(None, None, SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND);
            }
            _ if id.starts_with("ms-settings:") => launch(id, "", false),
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ clipboard

pub fn set_clipboard(hwnd: HWND, text: &str) {
    let data = wide(text);
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
            let ptr = GlobalLock(mem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
                let _ = GlobalUnlock(mem);
                // The clipboard owns the memory only when this succeeds.
                if SetClipboardData(CF_UNICODETEXT, HANDLE(mem.0)).is_err() {
                    let _ = GlobalFree(mem);
                }
            } else {
                let _ = GlobalFree(mem);
            }
        }
        let _ = CloseClipboard();
    }
}

/// Current clipboard text. With `respect_privacy`, returns None for content that password managers mark as
/// not to be recorded.
pub fn get_clipboard(hwnd: HWND, respect_privacy: bool) -> Option<String> {
    unsafe {
        OpenClipboard(hwnd).ok()?;
        let result = (|| {
            if respect_privacy {
                let excluded = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
                if IsClipboardFormatAvailable(excluded).is_ok() {
                    return None;
                }
                let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
                if IsClipboardFormatAvailable(history).is_ok() {
                    let handle = GetClipboardData(history).ok()?;
                    let ptr = GlobalLock(HGLOBAL(handle.0)) as *const u32;
                    let allowed = !ptr.is_null() && *ptr != 0;
                    let _ = GlobalUnlock(HGLOBAL(handle.0));
                    if !allowed {
                        return None;
                    }
                }
            }
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let mem = HGLOBAL(handle.0);
            let max = GlobalSize(mem) / 2;
            let ptr = GlobalLock(mem) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let slice = std::slice::from_raw_parts(ptr, max);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(max);
            let text = (len <= 40_000).then(|| String::from_utf16_lossy(&slice[..len]));
            let _ = GlobalUnlock(mem);
            text
        })();
        let _ = CloseClipboard();
        result
    }
}

// ------------------------------------------------------------------ services

/// (service name, display name, running)
pub fn services() -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(manager) = OpenSCManagerW(None, None, SC_MANAGER_ENUMERATE_SERVICE) else { return out };
        let mut needed = 0u32;
        let mut count = 0u32;
        let mut resume = 0u32;
        let _ = EnumServicesStatusExW(manager, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, None, &mut needed, &mut count, Some(&mut resume), None);
        // u64 keeps the structures aligned.
        let mut buf = vec![0u64; (needed as usize / 8) + 512];
        resume = 0;
        let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8);
        if EnumServicesStatusExW(manager, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, Some(bytes), &mut needed, &mut count, Some(&mut resume), None).is_ok() {
            let list = std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, count as usize);
            for s in list {
                out.push((
                    s.lpServiceName.to_string().unwrap_or_default(),
                    s.lpDisplayName.to_string().unwrap_or_default(),
                    s.ServiceStatusProcess.dwCurrentState == SERVICE_RUNNING,
                ));
            }
        }
        let _ = CloseServiceHandle(manager);
    }
    out.sort_by_key(|s| s.1.to_lowercase());
    out
}

/// Needs elevation, so Windows shows its own consent prompt.
pub fn control_service(name: &str, action: &str) {
    let verb = match action {
        "start" => "Start-Service",
        "stop" => "Stop-Service -Force",
        "restart" => "Restart-Service -Force",
        _ => return,
    };
    // Service names cannot contain quotes; refuse anything that could break out of the argument.
    if name.contains(['\'', '"', '`', '$']) {
        return;
    }
    shell_execute("runas", "powershell.exe", &format!("-NoProfile -WindowStyle Hidden -Command \"{verb} -Name '{name}'\""), "");
}

// ------------------------------------------------------------------ hashes

pub fn hashes(text: &str) -> (String, String) {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut sha256 = [0u8; 32];
    let mut sha1 = [0u8; 20];
    unsafe {
        let _ = BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, text.as_bytes(), &mut sha256);
        let _ = BCryptHash(BCRYPT_SHA1_ALG_HANDLE, None, text.as_bytes(), &mut sha1);
    }
    (hex(&sha256), hex(&sha1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_and_paths() {
        assert_eq!(registry_path("HKCU/Software"), "Computer\\HKEY_CURRENT_USER\\Software");
        assert_eq!(registry_path("Computer\\HKEY_USERS"), "Computer\\HKEY_USERS");
        std::env::set_var("BS_TEST_VAR", "ok");
        assert_eq!(expand("a\\%BS_TEST_VAR%\\b"), "a\\ok\\b");
        assert_eq!(expand("100% sure"), "100% sure");
        assert_eq!(expand("%NOPE_NOT_SET%"), "%NOPE_NOT_SET%");
    }

    #[test]
    fn hashing() {
        let (sha256, sha1) = hashes("abc");
        assert!(sha256.starts_with("ba7816bf8f01cfea"));
        assert!(sha1.starts_with("a9993e364706816a"));
    }
}
