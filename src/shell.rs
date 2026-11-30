//! Tray icon and start-with-Windows.

use windows::core::{w, HSTRING, PCWSTR};
use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::index::wide;

pub const TRAY_OPEN: usize = 1;
pub const TRAY_CLIPBOARD: usize = 2;
pub const TRAY_SETTINGS: usize = 3;
pub const TRAY_QUIT: usize = 4;

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

pub fn add_tray(hwnd: HWND, message: u32, tip: &str) {
    let mut data = tray_data(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = message;
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        // Resource 1 is the icon embedded by build.rs.
        data.hIcon = LoadImageW(module, PCWSTR(1 as *const u16), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
        for (slot, c) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
            *slot = c;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &data);
    }
}

pub fn set_tray_tip(hwnd: HWND, tip: &str) {
    let mut data = tray_data(hwnd);
    data.uFlags = NIF_TIP;
    for (slot, c) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *slot = c;
    }
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

pub fn remove_tray(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(hwnd));
    }
}

/// Shows the context menu and returns the chosen TRAY_* id (0 when dismissed).
pub fn tray_menu(hwnd: HWND, hotkey: &str) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let open = wide(&format!("Open Blinkseek\t{hotkey}"));
        let _ = AppendMenuW(menu, MF_STRING, TRAY_OPEN, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, TRAY_CLIPBOARD, w!("Clipboard history"));
        let _ = AppendMenuW(menu, MF_STRING, TRAY_SETTINGS, w!("Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, TRAY_QUIT, w!("Quit"));
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, 0, hwnd, None);
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// WinRT calls must not block the UI's single threaded apartment, so they get their own thread.
fn on_worker<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    std::thread::spawn(f).join().ok()
}

fn startup_task() -> windows::core::Result<StartupTask> {
    StartupTask::GetAsync(&HSTRING::from("BlinkseekStartup"))?.get()
}

pub fn autostart_enabled() -> bool {
    if crate::settings::is_packaged() {
        return on_worker(|| {
            startup_task()
                .and_then(|t| t.State())
                .is_ok_and(|s| s == StartupTaskState::Enabled || s == StartupTaskState::EnabledByPolicy)
        })
        .unwrap_or(false);
    }
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Blinkseek"), RRF_RT_REG_SZ, None, None, None).0 == 0 }
}

/// Returns the state afterwards (Windows may refuse if the user disabled it in Task Manager).
pub fn set_autostart(on: bool) -> bool {
    if crate::settings::is_packaged() {
        on_worker(move || {
            if let Ok(task) = startup_task() {
                if on {
                    let _ = task.RequestEnableAsync().and_then(|op| op.get());
                } else {
                    let _ = task.Disable();
                }
            }
        });
    } else if on {
        if let Ok(exe) = std::env::current_exe() {
            let value = wide(&format!("\"{}\" --background", exe.display()));
            unsafe {
                let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Blinkseek"), REG_SZ.0, Some(value.as_ptr() as *const _), (value.len() * 2) as u32);
            }
        }
    } else {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Blinkseek"));
        }
    }
    autostart_enabled()
}

/// True when Windows started us at sign-in, so no window should pop up.
pub fn launched_at_startup() -> bool {
    if std::env::args().any(|a| a == "--background") {
        return true;
    }
    crate::settings::is_packaged()
        && on_worker(|| {
            windows::ApplicationModel::AppInstance::GetActivatedEventArgs()
                .and_then(|a| {
                    use windows::core::Interface;
                    a.cast::<windows::ApplicationModel::Activation::IActivatedEventArgs>()?.Kind()
                })
                .is_ok_and(|k| k == windows::ApplicationModel::Activation::ActivationKind::StartupTask)
        })
        .unwrap_or(false)
}
