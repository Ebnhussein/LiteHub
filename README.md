# LiteHub

**All your web accounts in one light window.**
WhatsApp, Telegram, Gmail, Slack, Instagram, LinkedIn and 92 more, each account with its own login,
loaded only when you open it and freed when you stop using it. No ads. No telemetry.

[![Download LiteHub for Windows](https://img.shields.io/github/v/release/Ebnhussein/LiteHub?label=Download%20for%20Windows&style=for-the-badge&color=0A84FF)](https://github.com/Ebnhussein/LiteHub/releases/latest/download/LiteHub-Setup.exe)

[Portable version and other files](https://github.com/Ebnhussein/LiteHub/releases/latest)

## Why

Apps that put many web apps in one window usually load every account at start-up, so they take seconds to open
and gigabytes of memory. LiteHub is built the other way around:

- **Opens in about a second.** Accounts load when you click them (WhatsApp and Gmail style accounts can stay running for notifications).
- **Light on memory.** Idle accounts are throttled after 1 minute and freed after 5. Close the window and it hides to the tray.
- **Many accounts of the same app.** Two (or ten) WhatsApps, three Gmails: each has its own login, and they can all run at once.
- **Side by side.** Show two accounts in one window.
- **Native and small.** Version 2 is written in Rust with a Direct2D side bar; no .NET runtime needed.

## Features

- 98 ready services in 11 categories (messaging, meetings, social, email, office and files, productivity, developer, business and ads, AI, music and video, learning) plus any website by address.
- Real platform icons ship with the program; sites you add yourself get their logo fetched from the site. Each account has its own colour (a ring around its icon), and several accounts of one platform are ringed automatically so you can tell them apart.
- Windows notifications, unread counts on each icon and on the taskbar button.
- Downloads go to the folder you choose (global or per account), with a list and a "finished" notice.
- Settings: theme (system, light, dark), top or left navigation, per-account color/icon/notifications/download folder, start with Windows, global shortcut (default Alt+E), passcode on launch.
- Close button hides to the tray; running it twice just brings the window back.
- **Import accounts** (Add account, then "Import from a browser..."): picks up the Google accounts of your Chrome profiles and the services found in the bookmarks of Chrome, Edge, Brave, Vivaldi and Opera, or from an exported bookmarks file; one click adds them all. Read locally only; logins cannot be copied from a browser, so you sign in once per account.
- **Drag and drop to send:** drop files or photos on an account's icon (or on the logo to choose one) and LiteHub opens it and drops them into the page, so an open WhatsApp chat shows its send preview.
- **Workspaces:** group accounts (Work, Personal...) and show one group at a time in the side rail; each stays apart from the others, and a workspace can have a password that is asked every time it is opened.
- **Unified inbox:** every notification from every account in one list (bell button); click one to open its account. Kept on this PC only, and you can turn that off.
- **Memory meter:** see what each account uses, put it to sleep with one click, or set a memory limit so the least recently used accounts sleep automatically.
- **Do not disturb**, and a **passcode lock per account** (same passcode as the launch lock).
- **Quick switcher** (Ctrl+K), Ctrl+1..9 to jump to an account, Ctrl+Tab to cycle.
- 8 interface languages: English, Arabic, Spanish, French, German, Portuguese, Turkish, Russian (some newer texts are English and Arabic only). Arabic mirrors the whole window.

## Install

1. **Installed:** download `LiteHub-<version>-Setup.exe` from Releases and run it (per user, no admin rights, Start menu entry, removable from Windows Settings).
   **Portable:** download `LiteHub-<version>-portable.zip`, extract it anywhere (a USB stick works) and run `LiteHub.exe`. Everything is kept in the `data` folder next to it, nothing is written to the PC.
      Setup has a **Browse...** button to choose the install folder. When a new version comes out, LiteHub offers to update itself (Installed copies only; portable copies open the download page).
2. Silent install for scripts: `LiteHub-<version>-Setup.exe /S` (`/D=C:\folder` to choose the folder, `/NODESKTOP` to skip the desktop shortcut).
3. Needs (Windows 10/11 with the Microsoft Edge WebView2 Runtime, which Windows already has.)
4. The program is not code-signed yet (a signing certificate costs money), so Windows SmartScreen may show "Windows protected your PC" the first time: click **More info**, then **Run anyway**. You can compare the file with the `.sha256` file next to it on the Releases page, and the full source is in this repository.

Your accounts, logins and settings live in `%LOCALAPPDATA%\LiteHub` (portable: the `data` folder next to `LiteHub.exe`). Delete that folder to reset everything. Removing an account asks whether to delete its saved login too. If you forget the launch passcode, "Forgot passcode?" removes it and signs you out of every account (the passcode protects those logins, so it cannot be bypassed without losing them).

## Privacy

- No analytics, no accounts, no network calls of its own except fetching each platform's icon from that platform's own site.
- Logins stay on your PC, one separate browser profile per account.
- Passcodes and workspace passwords lock LiteHub's own window; they do not encrypt the login files on disk (Windows account protection and disk encryption such as BitLocker do that).
- The inbox keeps notification text (message previews) in `%LOCALAPPDATA%\LiteHub\inbox.txt` unless you turn "Remember inbox" off; locked accounts store no text.
- Update check: at start-up and every few hours LiteHub asks GitHub's public "latest release" address whether a newer version exists (nothing about you is sent). It then asks you before downloading; the installer is verified against its published SHA256 and the author's signature. Turn it off in Settings > About > Automatic updates; "Check" there runs it on demand. The address is `UpdateUrl=` in `settings.txt`.
- The passcode is stored as a salted PBKDF2 hash, never in clear text.
- It does not read your messages; the web apps run exactly as in a normal browser.
- The web engine is Microsoft's Edge WebView2, which follows your Windows diagnostic-data settings; LiteHub itself sends nothing.

## Build

Needs [Rust](https://rustup.rs) on Windows.

```
cargo test
powershell -ExecutionPolicy Bypass -File build.ps1   (portable zip and Setup exe in dist\)
```

Publishing an update: raise `version` in `Cargo.toml`, commit, then push a tag such as `v2.0.1`. GitHub Actions
builds and publishes the release.
Then run `sign.ps1 -Version 2.0.1` and add the `.sig` file it writes to the release: installed copies ignore a release without it.

| Path | What it is |
|------|-----------|
| `src/shell.rs` | window, side bar, tray |
| `src/panel.rs`, `assets/ui.html` | settings and other screens |
| `src/store.rs` | accounts and settings files |
| `src/icons.rs` | account logos |
| `src/update.rs` | update check and download |
| `installer/Setup.cs` | per-user installer |

## Add a service

Add a line to `assets/catalog.tsv`.

## Notes

- Names and logos of other services belong to their owners; LiteHub is not affiliated with them (see THIRD-PARTY-NOTICES.md).
- Some services block or limit unofficial clients, or need their own desktop app (for example Signal, Viber, Line, and video streaming with DRM).

## Author and support

Made by **Ahmed Hussein** ([@Ebnhussein](https://github.com/Ebnhussein)).

- **Bugs, freezes, questions, ideas:** open an issue at https://github.com/Ebnhussein/LiteHub/issues (there is a bug-report template).
  The quickest way: in LiteHub go to *Settings > About > Report a problem*.
- **Security problems:** please do not open a public issue; email ebnhussein404@gmail.com (see [SECURITY.md](SECURITY.md)).

MIT license, Copyright (c) 2026 Ahmed Hussein.
