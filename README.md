# <img src="assets/logo.png" width="40" align="center" alt=""> Blinkseek

Press `Ctrl + Alt + Space`, start typing, hit Enter. Blinkseek opens apps and finds files on every drive in your PC.

It's one small native program written in Rust and drawn with Direct2D, with no browser inside. On a PC with 230,000 indexed items across two drives it sat at about 34 MB of private memory and used no CPU while hidden.

Blinkseek used to be called Spotlight and ran on WPF and React.

## What it does

- Opens apps by name, executable (`winword`), initials (`vsc`) or a near miss (`calcualtor`).
- Finds files and folders on all fixed and removable drives. Filters: `ext:pdf`, `type:folder`.
- Does sums and unit conversions as you type.
- Switches to open windows and finds your Chrome, Edge and Brave bookmarks.
- Finds text inside files, using the index Windows already keeps.
- Suggests what you usually open at this time of day.
- Takes your own entries: links, folders, programs, commands and keyword searches.
- Keeps your last 50 copied texts.
- Jumps to Windows settings, locks, sleeps, restarts (it asks twice).
- Comes in light and dark.

## Keys

| Key | Does |
| --- | --- |
| `Ctrl + Alt + Space` | Show or hide |
| `Ctrl + Alt + C` | Clipboard history |
| `Enter` | Open |
| `Ctrl + Enter` | Show in Explorer |
| `Ctrl + K` | Actions menu |
| `Ctrl + ,` | Settings |
| `Esc` | Clear, then close |

## Settings

Right-click the tray icon and choose Settings, or press `Ctrl + ,` in the search box. You can change both shortcuts, bind the Copilot key on laptops that have one, pick the theme and choose which folders get searched. Changes apply at once.

## Prefixes

`<` files, `"` text inside files, `@` open windows, `^` bookmarks, `.` apps, `*` clipboard, `=` calculator, `%%` units, `$` Windows settings, `>` command prompt, `:` registry, `!` services, `!!` recent, `#` hashes, `?` web, `/` Blinkseek settings.

## What gets indexed

Every fixed and removable drive, minus the noise: Windows and Program Files on the system drive, AppData, dot folders, `node_modules` and the like. Network drives stay off until you turn them on. Change this under Settings, Search.

## Building

You need Rust (MSVC toolchain) and the Windows SDK.

```powershell
cargo test --release
cargo build --release
.\packaging\build-msix.ps1                                       # Store package in dist\
ISCC packaging\blinkseek.iss                                      # BlinkseekSetup.exe in dist\ (Inno Setup 6)
cargo run --release --features media -- --media "$PWD\media"     # screenshots and trailer (needs ffmpeg)
```

[Privacy policy](PRIVACY.md) · [MIT licence](LICENSE)
