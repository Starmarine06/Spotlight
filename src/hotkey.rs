//! Global shortcuts. RegisterHotKey is used when possible; a keyboard hook is installed only for
//! combinations another program or Windows itself has already claimed, such as the Copilot key.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const MOD_ALT_: u32 = 1;
pub const MOD_CTRL_: u32 = 2;
pub const MOD_SHIFT_: u32 = 4;
pub const MOD_WIN_: u32 = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Combo {
    pub mods: u32,
    pub vk: u32,
}

/// The dedicated key on newer laptops arrives as Win+Shift+F23.
pub const COPILOT: Combo = Combo { mods: MOD_WIN_ | MOD_SHIFT_, vk: 0x86 };
pub const COPILOT_NAME: &str = "Copilot";

const NAMED: &[(&str, u32)] = &[
    ("Space", 0x20), ("Enter", 0x0D), ("Tab", 0x09), ("Backspace", 0x08), ("Insert", 0x2D), ("Delete", 0x2E),
    ("Home", 0x24), ("End", 0x23), ("PageUp", 0x21), ("PageDown", 0x22), ("Left", 0x25), ("Up", 0x26),
    ("Right", 0x27), ("Down", 0x28), ("Pause", 0x13), ("Apps", 0x5D), (";", 0xBA), ("=", 0xBB), (",", 0xBC),
    ("-", 0xBD), (".", 0xBE), ("/", 0xBF), ("`", 0xC0), ("[", 0xDB), ("\\", 0xDC), ("]", 0xDD), ("'", 0xDE),
];

/// F13 to F24 are not on normal keyboards, so they may be bound on their own.
fn allowed(c: Combo) -> bool {
    c.mods != 0 || (u32::from(VK_F13.0)..=u32::from(VK_F24.0)).contains(&c.vk)
}

/// The text stored in settings for a pressed combination, or None if it cannot be used.
pub fn format(c: Combo) -> Option<String> {
    if c == COPILOT {
        return Some(COPILOT_NAME.into());
    }
    if !allowed(c) {
        return None;
    }
    let key = if let Some((name, _)) = NAMED.iter().find(|n| n.1 == c.vk) {
        name.to_string()
    } else if (0x30..=0x39).contains(&c.vk) || (0x41..=0x5A).contains(&c.vk) {
        char::from_u32(c.vk)?.to_string()
    } else if (u32::from(VK_F1.0)..=u32::from(VK_F24.0)).contains(&c.vk) {
        format!("F{}", c.vk - u32::from(VK_F1.0) + 1)
    } else {
        return None;
    };
    let mut out = String::new();
    for (bit, name) in [(MOD_CTRL_, "Ctrl+"), (MOD_WIN_, "Win+"), (MOD_ALT_, "Alt+"), (MOD_SHIFT_, "Shift+")] {
        if c.mods & bit != 0 {
            out.push_str(name);
        }
    }
    Some(out + &key)
}

/// "Ctrl+Space", "Alt+Shift+K", "Win+Alt+F1" or "Copilot".
pub fn parse(text: &str) -> Option<Combo> {
    if text.trim().eq_ignore_ascii_case(COPILOT_NAME) {
        return Some(COPILOT);
    }
    let mut parts: Vec<String> = text.split('+').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect();
    let key = parts.pop()?;
    let mut mods = 0;
    for p in parts {
        mods |= match p.as_str() {
            "ctrl" | "control" => MOD_CTRL_,
            "alt" => MOD_ALT_,
            "shift" => MOD_SHIFT_,
            "win" | "windows" | "super" => MOD_WIN_,
            _ => return None,
        };
    }
    let vk = match key.as_str() {
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => u32::from(k.to_ascii_uppercase().as_bytes()[0]),
        k => match NAMED.iter().find(|n| n.0.eq_ignore_ascii_case(k)) {
            Some(n) => n.1,
            None => {
                let n: u32 = k.strip_prefix('f')?.parse().ok().filter(|n| (1..=24).contains(n))?;
                u32::from(VK_F1.0) + n - 1
            }
        },
    };
    Some(Combo { mods, vk }).filter(|c| allowed(*c))
}

thread_local! {
    static HOOKED: RefCell<Vec<(Combo, usize)>> = const { RefCell::new(Vec::new()) };
    static TARGET: Cell<(isize, u32)> = const { Cell::new((0, 0)) };
    static SWALLOWED: Cell<u32> = const { Cell::new(0) };
    static REGISTERED: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
    static HOOK: Cell<isize> = const { Cell::new(0) };
    /// (window, message) waiting for the next pressed combination.
    static RECORDING: Cell<(isize, u32)> = const { Cell::new((0, 0)) };
}

fn modifiers() -> u32 {
    let down = |k: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(k.0)) } < 0;
    let mut m = 0;
    if down(VK_CONTROL) {
        m |= MOD_CTRL_;
    }
    if down(VK_MENU) {
        m |= MOD_ALT_;
    }
    if down(VK_SHIFT) {
        m |= MOD_SHIFT_;
    }
    if down(VK_LWIN) || down(VK_RWIN) {
        m |= MOD_WIN_;
    }
    m
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Swallowing the key under a held Win would otherwise leave a bare Win tap that opens Start.
fn mask_win_key() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), dwFlags: flags, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let vk = (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode;
        let message = wparam.0 as u32;
        if message == WM_KEYDOWN || message == WM_SYSKEYDOWN {
            // Key repeat of a shortcut already handled.
            if SWALLOWED.get() == vk {
                return LRESULT(1);
            }
            let mods = modifiers();
            let (recorder, record_message) = RECORDING.get();
            let post = if recorder != 0 {
                (!is_modifier(vk) && vk != 0xE8).then_some((recorder, record_message, vk as usize, mods as isize))
            } else {
                let (hwnd, msg) = TARGET.get();
                HOOKED.with(|h| h.borrow().iter().find(|(c, _)| c.vk == vk && c.mods == mods).map(|x| (hwnd, msg, x.1, 0)))
            };
            if let Some((hwnd, msg, w, l)) = post {
                SWALLOWED.set(vk);
                if mods & MOD_WIN_ != 0 {
                    mask_win_key();
                }
                let _ = PostMessageW(HWND(hwnd as *mut _), msg, WPARAM(w), LPARAM(l));
                return LRESULT(1);
            }
        } else if (message == WM_KEYUP || message == WM_SYSKEYUP) && SWALLOWED.get() == vk {
            SWALLOWED.set(0);
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn install_hook() {
    if HOOK.get() != 0 {
        return;
    }
    unsafe {
        let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module, 0) {
            Ok(h) => HOOK.set(h.0 as isize),
            Err(e) => crate::settings::log(&format!("Keyboard hook failed: {e}")),
        }
    }
}

/// Releases every shortcut and the keyboard hook.
pub fn unregister(hwnd: HWND) {
    for id in REGISTERED.take() {
        unsafe {
            let _ = UnregisterHotKey(hwnd, id);
        }
    }
    HOOKED.with(|h| h.borrow_mut().clear());
    SWALLOWED.set(0);
    let hook = HOOK.replace(0);
    if hook != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(hook as *mut _));
        }
    }
}

/// Binds each (text, id), replacing earlier bindings. Hooked combinations post `message` with the id;
/// registered ones send WM_HOTKEY. Returns the shortcuts that work.
pub fn register(hwnd: HWND, bindings: &[(String, usize)], message: u32) -> Vec<String> {
    unregister(hwnd);
    TARGET.set((hwnd.0 as isize, message));
    let mut active = Vec::new();
    for (text, id) in bindings {
        let Some(combo) = parse(text) else {
            crate::settings::log(&format!("Could not read hotkey '{text}'"));
            continue;
        };
        let mods = HOT_KEY_MODIFIERS(combo.mods) | MOD_NOREPEAT;
        // One registration id per binding; the kind is recovered from the high part.
        let registration = (*id as i32) * 100 + active.len() as i32;
        // Windows acts on the Copilot key itself, so only the hook can claim it.
        if combo != COPILOT && unsafe { RegisterHotKey(hwnd, registration, mods, combo.vk) }.is_ok() {
            REGISTERED.with(|r| r.borrow_mut().push(registration));
        } else {
            HOOKED.with(|h| h.borrow_mut().push((combo, *id)));
        }
        active.push(text.clone());
    }
    if HOOKED.with(|h| !h.borrow().is_empty()) {
        install_hook();
    }
    active
}

/// Posts `message` (wParam = key, lParam = modifiers) for the next combination pressed anywhere.
/// Call `unregister` first, and `register` again when done.
pub fn record(hwnd: HWND, message: u32) {
    RECORDING.set((hwnd.0 as isize, message));
    install_hook();
}

pub fn stop_recording() {
    RECORDING.set((0, 0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing() {
        assert_eq!(parse("Ctrl+Alt+Space"), Some(Combo { mods: 3, vk: 0x20 }));
        assert_eq!(parse("Win+Shift+F2"), Some(Combo { mods: 12, vk: 0x71 }));
        assert_eq!(parse("alt+k"), Some(Combo { mods: 1, vk: 0x4B }));
        assert_eq!(parse("Space"), None);
        assert_eq!(parse("Ctrl+Nope"), None);
        assert_eq!(parse("Ctrl+F99"), None);
        assert_eq!(parse("F5"), None);
        assert_eq!(parse("copilot"), Some(COPILOT));
        assert_eq!(parse("Win+Shift+F23"), Some(COPILOT));
    }

    #[test]
    fn formatting_round_trips() {
        for text in ["Ctrl+Alt+Space", "Win+Shift+F2", "Ctrl+Alt+/", "Alt+K", "F13", "Copilot", "Ctrl+PageDown"] {
            assert_eq!(parse(text).and_then(format).as_deref(), Some(text));
        }
        assert_eq!(format(Combo { mods: 0, vk: 0x41 }), None);
    }
}
