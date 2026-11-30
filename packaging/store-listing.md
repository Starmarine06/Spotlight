# Store listing

**Name:** Blinkseek
**Price:** USD 1.49
**Category:** Productivity
**Privacy policy URL:** https://github.com/Starmarine06/blinkseek-support/blob/main/PRIVACY.md
**Website / support:** https://github.com/Starmarine06/blinkseek-support

## Short description

Press a shortcut, type a few letters, hit Enter. Apps, files on every drive, quick sums and your clipboard, in one tiny window.

## Description

You know the file exists. You just don't know whether it's on C:, D: or that USB stick.

Press Ctrl+Alt+Space and start typing. Blinkseek looks across your drives and shows matches while you're still mid-word. Enter opens the one you want. Ctrl+Enter shows it in its folder.

It launches apps too. Type the name, the initials (vsc) or a sloppy version (calcualtor) and it'll figure you out. The things you open most drift to the top.

Need 18% of 2450? Type it. 72 f to c? Same box. Copied something twenty minutes ago and then copied over it? Type * and it's still there.

Blinkseek is small on purpose. It's a native Windows program with no browser tucked inside, and it sits quietly in the tray until you call it.

No account, no ads, no tracking. Your index and clipboard history stay on your PC.

## What's new

First Store release. The old Spotlight launcher, rebuilt from scratch in Rust, with a new look and search across every drive.

## Features (one per box)

- Search files and folders on every fixed and removable drive
- Open apps by name, initials or near miss
- Sums, percentages and unit conversions as you type
- Clipboard history for your last 50 copies
- Jump straight to Windows settings pages
- Lock, sleep and restart from the keyboard
- Light and dark themes
- Actions menu: show in folder, copy path, run as administrator

## Search terms

launcher, file search, app launcher, quick search, clipboard history, keyboard launcher, find files

## Images

- Screenshots: media\1-every-drive.png to media\6-light.png (1920x1080)
- Trailer: media\trailer.mp4, thumbnail media\trailer-thumbnail.png
- 300x300 icon: packaging\store-icon-300.png

## Notes for certification

Blinkseek is a keyboard launcher that lives in the system tray. On first start it opens its window with a short welcome. Press Ctrl+Alt+Space, or click the tray icon, to open it again.
runFullTrust is needed to list installed apps, index file names across drives, register a global shortcut and open the items the user picks. If another program already owns the shortcut, or the user binds the Copilot key, a keyboard hook watches for that one combination only. While the user is choosing a new shortcut in settings, it reads the next combination pressed. Keystrokes are never stored or sent.
Actions that need elevation (run as administrator, start or stop a service) show the standard Windows prompt.
