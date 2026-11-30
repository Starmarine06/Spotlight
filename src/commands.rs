//! Built-in system actions and Windows Settings pages.

pub struct Command {
    pub name: &'static str,
    /// "lock", "restart", ... or "ms-settings:page".
    pub id: &'static str,
    pub description: &'static str,
    /// Space or comma separated extra search words (comma keeps phrases together).
    pub keywords: &'static str,
    /// Segoe Fluent Icons glyph.
    pub glyph: char,
    /// Needs a second Enter.
    pub confirm: bool,
}

const fn sys(name: &'static str, id: &'static str, description: &'static str, keywords: &'static str, glyph: char, confirm: bool) -> Command {
    Command { name, id, description, keywords, glyph, confirm }
}

const fn set(name: &'static str, id: &'static str, description: &'static str, keywords: &'static str, glyph: char) -> Command {
    Command { name, id, description, keywords, glyph, confirm: false }
}

pub const SYSTEM: &[Command] = &[
    sys("Lock Screen", "lock", "Lock the computer screen", "lock,secure", '\u{E72E}', false),
    sys("Sleep", "sleep", "Put the computer to sleep", "suspend,standby", '\u{E708}', false),
    sys("Hibernate", "hibernate", "Save the session to disk and power off", "hibernation", '\u{E708}', true),
    sys("Sign Out", "signout", "Sign out of this Windows account", "log off,logout,log out,logoff", '\u{F3B1}', true),
    sys("Empty Recycle Bin", "empty_recycle_bin", "Permanently delete everything in the Recycle Bin", "trash,bin,garbage,delete", '\u{E74D}', true),
    sys("Mute / Unmute Audio", "mute", "Toggle the system audio mute", "silence,sound,audio", '\u{E74F}', false),
    sys("Volume Up", "volume_up", "Increase system volume", "louder,sound,audio", '\u{E767}', false),
    sys("Volume Down", "volume_down", "Decrease system volume", "quieter,sound,audio", '\u{E993}', false),
    sys("Shut Down", "shutdown", "Turn off the computer", "shutdown,power off,turn off", '\u{E7E8}', true),
    sys("Restart", "restart", "Reboot the computer", "reboot", '\u{E777}', true),
];

pub const SETTINGS_PAGES: &[Command] = &[
    set("Wi-Fi Settings", "ms-settings:network-wifi", "Manage Wi-Fi networks", "wifi,wireless,internet,network", '\u{E701}'),
    set("Bluetooth & Devices", "ms-settings:bluetooth", "Pair and manage Bluetooth devices", "bluetooth,pair,devices,mouse,keyboard", '\u{E702}'),
    set("Windows Update", "ms-settings:windowsupdate", "Check for updates and history", "update,upgrade,patch", '\u{E895}'),
    set("Display Settings", "ms-settings:display", "Brightness, resolution, scaling", "monitor,screen,resolution,brightness,scale", '\u{E7F4}'),
    set("Network & Internet", "ms-settings:network", "Wi-Fi, Ethernet, VPN, data usage", "internet,ethernet,connection", '\u{E774}'),
    set("VPN", "ms-settings:network-vpn", "Add and manage VPN connections", "vpn,virtual private network", '\u{E705}'),
    set("Airplane Mode", "ms-settings:network-airplanemode", "Turn wireless on or off", "flight,wireless", '\u{E709}'),
    set("Mobile Hotspot", "ms-settings:network-mobilehotspot", "Share your internet connection", "hotspot,tethering", '\u{E704}'),
    set("Personalization", "ms-settings:personalization", "Background, lock screen, themes", "theme,wallpaper,background,colors", '\u{E771}'),
    set("Dark Mode / Colors", "ms-settings:colors", "Light or dark mode and accent color", "dark mode,light mode,theme,accent", '\u{E790}'),
    set("Taskbar Settings", "ms-settings:taskbar", "Customize the taskbar", "taskbar,icons", '\u{E75B}'),
    set("Apps & Features", "ms-settings:appsfeatures", "Installed apps and uninstall", "uninstall,programs,remove app", '\u{E71D}'),
    set("Default Apps", "ms-settings:defaultapps", "Which app opens which file type", "default browser,file association,open with", '\u{E7AC}'),
    set("Startup Apps", "ms-settings:startupapps", "Apps that start at sign-in", "startup,boot,autostart", '\u{E7B5}'),
    set("Power & Battery", "ms-settings:powersleep", "Screen timeout, sleep, battery", "battery,power plan,sleep timeout", '\u{E83F}'),
    set("Sound Settings", "ms-settings:sound", "Output and input devices", "audio,speaker,microphone,volume,headphones", '\u{E767}'),
    set("Notification Settings", "ms-settings:notifications", "Alerts and notification senders", "alerts,focus", '\u{EA8F}'),
    set("Focus", "ms-settings:quiethours", "Focus sessions and do not disturb", "do not disturb,quiet hours,focus assist", '\u{E7ED}'),
    set("Storage", "ms-settings:storagesense", "Storage usage and cleanup", "disk,space,cleanup,storage sense,free up", '\u{EDA2}'),
    set("Date & Time", "ms-settings:dateandtime", "Time zone, date and time", "clock,timezone,time zone", '\u{EC92}'),
    set("Language & Region", "ms-settings:regionlanguage", "Display language and region", "language,region,locale", '\u{E775}'),
    set("Keyboard Settings", "ms-settings:easeofaccess-keyboard", "On-screen keyboard, sticky keys", "typing,sticky keys,on-screen keyboard", '\u{E765}'),
    set("Mouse Settings", "ms-settings:mousetouchpad", "Pointer speed, buttons, scrolling", "pointer,cursor,touchpad,trackpad,scroll", '\u{E962}'),
    set("Printers & Scanners", "ms-settings:printers", "Add and manage printers", "printer,scanner,print", '\u{E749}'),
    set("Privacy & Security", "ms-settings:privacy", "Camera, microphone, location", "camera,microphone,location,permissions", '\u{E72E}'),
    set("Windows Security", "ms-settings:windowsdefender", "Antivirus and firewall", "defender,antivirus,firewall,virus,malware", '\u{EA18}'),
    set("Accounts", "ms-settings:yourinfo", "Your account and sign-in options", "account,profile,user,microsoft account", '\u{E77B}'),
    set("Sign-in Options", "ms-settings:signinoptions", "Password, PIN, Windows Hello", "password,pin,fingerprint,hello", '\u{E928}'),
    set("About This PC", "ms-settings:about", "Device specs and Windows version", "specs,system info,version,computer name,processor,ram", '\u{E946}'),
    set("Optional Features", "ms-settings:optionalfeatures", "Add or remove Windows features", "features,windows features", '\u{E74C}'),
    set("Recovery", "ms-settings:recovery", "Reset this PC and recovery", "reset,restore,reinstall", '\u{E777}'),
    set("Gaming / Game Mode", "ms-settings:gaming-gamemode", "Game Mode and Game Bar", "game mode,xbox,game bar", '\u{E7FC}'),
    set("Accessibility", "ms-settings:easeofaccess", "Easier to see, hear and use", "narrator,magnifier,high contrast,ease of access", '\u{E776}'),
    set("Clipboard Settings", "ms-settings:clipboard", "Windows clipboard history and sync", "clipboard history", '\u{E77F}'),
    set("Multitasking", "ms-settings:multitasking", "Snap windows, virtual desktops", "snap,virtual desktop", '\u{E7C4}'),
    set("Night Light", "ms-settings:nightlight", "Warmer colors at night", "blue light,eye strain", '\u{E706}'),
    set("Cameras", "ms-settings:camera", "Manage connected cameras", "webcam", '\u{E722}'),
    set("Fonts", "ms-settings:fonts", "Install and manage fonts", "font,typeface", '\u{E8D2}'),
    set("Proxy", "ms-settings:network-proxy", "Manual proxy setup", "proxy server", '\u{E968}'),
];

impl Command {
    pub fn keyword_list(&self) -> Vec<&'static str> {
        self.keywords.split(',').collect()
    }
}
