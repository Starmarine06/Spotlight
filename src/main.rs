#![windows_subsystem = "windows"]

mod actions;
mod app;
mod apps;
mod commands;
mod hotkey;
mod icons;
mod index;
#[cfg(feature = "media")]
mod media;
mod prefs;
mod render;
mod results;
mod search;
mod settings;
mod shell;
mod sources;
mod store;
mod workers;

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, FindWindowW, PostMessageW, ASFW_ANY};

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    #[cfg(feature = "media")]
    {
        let args: Vec<String> = std::env::args().collect();
        if args.get(1).is_some_and(|a| a == "--media") {
            if let Err(e) = media::render(args.get(2).map(String::as_str).unwrap_or("media")) {
                settings::log(&format!("Media rendering failed: {e}"));
                std::process::exit(1);
            }
            return;
        }
    }

    std::panic::set_hook(Box::new(|info| settings::log(&format!("Crash: {info}"))));

    // A second launch just asks the running copy to open.
    unsafe {
        let _mutex = CreateMutexW(None, false, w!("Local\\Blinkseek.SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(window) = FindWindowW(app::CLASS, None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let settings = std::env::args().any(|a| a == "--settings");
                let _ = PostMessageW(window, app::WM_APP_SHOW, WPARAM(usize::from(settings)), LPARAM(0));
            }
            return;
        }
        if let Err(e) = app::run() {
            settings::log(&format!("Could not start: {e}"));
            actions::error_box(&format!("Blinkseek could not start.\n\n{}", e.message()));
        }
    }
}
