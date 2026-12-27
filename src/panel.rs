//! Settings, add account, search and passcode screens: one local HTML page in a view that only exists while open.

use std::cell::RefCell;
use webview2_com::{Microsoft::Web::WebView2::Win32::*, NavigationStartingEventHandler, WebMessageReceivedEventHandler, take_pwstr};
use windows::{core::*, Win32::Foundation::*, Win32::UI::WindowsAndMessaging::*};

use crate::app::{self, PATHS};
use crate::i18n;
use crate::{backup, icons, inbox, links, shell, store, web};

const CATALOG: &str = include_str!("../assets/catalog.tsv");
const SWATCHES: [u32; 16] = [
    0x25D366, 0x0084FF, 0x5865F2, 0x6D5EF6, 0x9D8FE0, 0xE4405F, 0xE74856, 0xF7630C,
    0xFFB900, 0x10893E, 0x00B7C3, 0x0078D7, 0x881798, 0x4A154B, 0x1F1F1F, 0x767676,
];

#[derive(Clone)]
pub enum Ask {
    Launch,
    /// Locked again while running: no "forgot", and cancelling only hides the window.
    Relock,
    UnlockAccount(String),
    EnterWorkspace(String),
    SetPasscode { then_lock: String },
    RemovePasscode,
    SetWorkspacePass(String),
    RemoveWorkspacePass(String),
    NewWorkspace { account: String },
    Template(String),
}

#[derive(Default)]
struct Panel {
    view: Option<ICoreWebView2Controller>,
    opening: bool,
    ready: bool,
    screen: String,
    arg: String,
    ask: Option<Ask>,
}

thread_local!(static PANEL: RefCell<Panel> = RefCell::new(Panel::default()));

pub fn is_open() -> bool {
    PANEL.with_borrow(|p| !p.screen.is_empty())
}

pub fn show(screen: &str, arg: &str) {
    if app::read(|s| s.locked) && screen != "ask" {
        return;
    }
    let create = PANEL.with_borrow_mut(|p| {
        p.screen = screen.into();
        p.arg = arg.into();
        let create = p.view.is_none() && !p.opening;
        p.opening |= create;
        create
    });
    if create {
        let started = web::controller("litehub.ui", |c| {
            if let Err(e) = c.and_then(attach) {
                PANEL.with_borrow_mut(|p| *p = Panel::default());
                shell::message(&format!("WebView2: {e}"), MB_ICONERROR);
            }
        });
        if !matches!(started, Ok(true)) {
            PANEL.with_borrow_mut(|p| p.opening = false);
        }
    }
    web::layout();
    send_state("");
}

pub fn toggle(screen: &str) {
    if PANEL.with_borrow(|p| p.screen == screen) {
        close();
    } else {
        show(screen, "");
    }
}

pub fn ask(what: Ask) {
    PANEL.with_borrow_mut(|p| p.ask = Some(what));
    show("ask", "");
}

pub fn close() {
    if app::read(|s| s.locked) {
        return; // only the passcode (or quitting) gets past the launch screen
    }
    let view = PANEL.with_borrow_mut(|p| std::mem::take(p).view);
    if let Some(c) = view {
        unsafe {
            let _ = c.Close();
        }
        web::layout();
        web::focus(&app::read(|s| s.active.clone()));
    }
}

/// Puts the panel over the content area. Returns true while it covers the accounts.
pub fn place(r: RECT, on_screen: bool) -> bool {
    let (view, open) = PANEL.with_borrow(|p| (p.view.clone(), !p.screen.is_empty()));
    if let Some(c) = view {
        unsafe {
            let _ = c.SetBounds(r);
            let _ = c.SetIsVisible(on_screen && open);
        }
    }
    open
}

fn attach(c: ICoreWebView2Controller) -> Result<()> {
    if !is_open() {
        PANEL.with_borrow_mut(|p| *p = Panel::default());
        return unsafe { c.Close() };
    }
    unsafe {
        let web = c.CoreWebView2()?;
        let settings = web.Settings()?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        let assets = HSTRING::from(PATHS.assets.as_os_str());
        web.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
            w!("litehub.assets"), &assets, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
        )?;
        let icons = icons::folder();
        let _ = std::fs::create_dir_all(&icons);
        web.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
            w!("litehub.icons"), &HSTRING::from(icons.as_os_str()), COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
        )?;
        let mut token = 0i64;
        // Only our own page may ever run here: it can change settings and remove accounts.
        c.cast::<ICoreWebView2Controller4>()?.SetAllowExternalDrop(false)?;
        web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut p = PWSTR::null();
                args.Uri(&mut p)?;
                let uri = take_pwstr(p);
                if !uri.starts_with("data:") && uri != "about:blank" {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut p = PWSTR::null();
                args.TryGetWebMessageAsString(&mut p)?;
                let text = take_pwstr(p);
                let parts: Vec<&str> = text.split('\u{1}').collect();
                handle(&parts);
                Ok(())
            })),
            &mut token,
        )?;
        web.NavigateToString(&HSTRING::from(include_str!("../assets/ui.html")))?;
        PANEL.with_borrow_mut(|p| {
            p.view = Some(c.clone());
            p.opening = false;
        });
        web::apply_shortcuts(&c);
        web::layout();
        let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
    }
    Ok(())
}

pub fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c < ' ' || matches!(c, '<' | '\u{2028}' | '\u{2029}') => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

fn ask_json(what: &Ask) -> String {
    let (title, name, secret, twice) = match what {
        Ask::Launch | Ask::Relock => ("Enter your passcode", String::new(), true, false),
        Ask::UnlockAccount(id) => ("Enter your passcode", app::read(|s| s.tab(id).map(|t| t.info.name.clone())).unwrap_or_default(), true, false),
        Ask::EnterWorkspace(w) => ("Password for {0}", w.clone(), true, false),
        Ask::SetPasscode { .. } => ("New passcode", String::new(), true, true),
        Ask::RemovePasscode => ("Current passcode", String::new(), true, false),
        Ask::SetWorkspacePass(w) => ("New password for {0}", w.clone(), true, true),
        Ask::RemoveWorkspacePass(w) => ("Password for {0}", w.clone(), true, false),
        Ask::NewWorkspace { .. } => ("Workspace name", String::new(), false, false),
        Ask::Template(n) => ("Your {0} address name", n.clone(), false, false),
    };
    format!(
        "{{\"title\":{},\"name\":{},\"secret\":{secret},\"twice\":{twice},\"forgot\":{}}}",
        json_str(title), json_str(&name), matches!(what, Ask::Launch)
    )
}

/// Bookmark files of the installed Chromium browsers; the page does the parsing.
fn bookmark_sources() -> String {
    let local = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
    let roaming = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default());
    let browsers = [
        ("Chrome", local.join(r"Google\Chrome\User Data")),
        ("Edge", local.join(r"Microsoft\Edge\User Data")),
        ("Brave", local.join(r"BraveSoftware\Brave-Browser\User Data")),
        ("Vivaldi", local.join(r"Vivaldi\User Data")),
        ("Opera", roaming.join(r"Opera Software\Opera Stable")),
    ];
    let mut out = Vec::new();
    let mut total = 0;
    for (name, root) in browsers {
        let mut profiles = vec![root.clone()];
        if let Ok(dirs) = std::fs::read_dir(&root) {
            let profile = |n: &str| n == "Default" || n.starts_with("Profile ");
            profiles.extend(dirs.flatten().filter(|d| d.file_name().to_str().is_some_and(profile)).map(|d| d.path()));
        }
        for dir in profiles {
            let file = dir.join("Bookmarks");
            let size = std::fs::metadata(&file).map_or(0, |m| m.len());
            // shortcut: 8 MB of bookmarks in total, more would stall the page.
            if size == 0 || total + size > 8 << 20 {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&file) {
                total += size;
                out.push(format!("{{\"browser\":{},\"text\":{}}}", json_str(name), json_str(&text)));
            }
        }
    }
    format!("[{}]", out.join(","))
}

fn state_json(screen: &str, arg: &str, ask: Option<&Ask>, error: &str) -> String {
    let light = app::read(|s| s.settings.theme) == 1 || (app::read(|s| s.settings.theme) == 0 && shell::system_light());
    let dnd = app::dnd_active();
    let catalog = list(CATALOG.lines().filter_map(|l| {
        let p: Vec<&str> = l.split('\t').collect();
        let color = u32::from_str_radix(p.get(3)?, 16).ok()?;
        Some(format!("[{},{},{},{color}]", json_str(p[0]), json_str(p[1]), json_str(p[2])))
    }));
    let tr_table = i18n::table().map(|(k, v)| format!("{}:{}", json_str(k), json_str(v))).collect::<Vec<_>>().join(",");
    let ask = ask.map_or("null".into(), ask_json);
    app::read(|s| {
        let shown: Vec<&str> = s.visible().iter().map(|t| t.info.id.as_str()).collect();
        let accounts = list(s.tabs.iter().map(|t| {
            let a = &t.info;
            // Accounts of a locked workspace are not listed at all.
            format!(
                "{{\"blur\":{},\"zoom\":{},\"id\":{},\"name\":{},\"url\":{},\"color\":{},\"letter\":{},\"notify\":{},\"badge\":{},\"keep\":{},\"external\":{},\"locked\":{},\"ws\":{},\"dir\":{},\"unread\":{},\"loaded\":{},\"shown\":{},\"hidden\":{}}}",
                a.blur, a.zoom, json_str(&a.id), json_str(&a.name), json_str(&a.url), a.color(), a.letter_thumb, a.notify, a.badge,
                a.keep_alive, a.external_links, a.locked, json_str(&a.workspace), json_str(&a.download_dir),
                t.unread, t.view.is_some(), shown.contains(&a.id.as_str()), s.ws_locked(&a.workspace)
            )
        }).zip(s.tabs.iter()).filter(|(_, t)| !s.locked && !s.ws_locked(&t.info.workspace)).map(|(j, _)| j));
        let c = &s.settings;
        let now = app::now_ticks();
        let entries = list(s.inbox.iter().filter_map(|e| {
            let t = s.tab(&e.account)?;
            if s.ws_locked(&t.info.workspace) {
                return None;
            }
            let hide = s.needs_passcode(t);
            Some(format!(
                "{{\"account\":{},\"title\":{},\"body\":{},\"when\":{},\"read\":{}}}",
                json_str(&e.account),
                json_str(if hide { "" } else { &e.title }),
                json_str(if hide { "" } else { &e.body }),
                json_str(&inbox::when(e.ticks, now)),
                e.read
            ))
        }));
        let memory = if screen == "performance" { web::memory_mb() } else { 0 };
        let sources = if screen == "import" { bookmark_sources() } else { "[]".into() };
        let settings = format!(
            "{{\"hideCapture\":{},\"autoLock\":{},\"panicOn\":{},\"quietFrom\":{},\"quietTo\":{},\"undo\":{},\"theme\":{},\"startup\":{},\"closeToTray\":{},\"hotkeyOn\":{},\"hotkey\":{},\"hasPass\":{},\"lang\":{},\"railWide\":{},\"notify\":{},\"hideBody\":{},\"badgeList\":{},\"dnd\":{dnd},\"downloadDir\":{},\"version\":{},\"memCap\":{},\"linkWa\":{},\"linkAcct\":{},\"autoUpdate\":{},\"keepInbox\":{},\"badgeTaskbar\":{},\"update\":{},\"leftNav\":{},\"colorful\":{},\"installed\":{}}}",
            c.hide_capture, c.auto_lock, c.panic_on, c.quiet_from, c.quiet_to,
            json_str(s.removed.as_ref().map_or("", |r| r.1.name.as_str())),
            c.theme, c.startup, c.close_to_tray, c.hotkey_on, json_str(&c.hotkey), c.has_pass(), json_str(&c.lang), c.rail_wide,
            c.notify, c.hide_body, c.badge_list, json_str(&c.download_dir), json_str(env!("CARGO_PKG_VERSION")), c.mem_cap_mb, c.link_wa, json_str(&c.link_acct), c.auto_update,
            c.keep_inbox, c.badge_taskbar, json_str(&s.update_note), c.left_nav, c.colorful, shell::installed_dir().is_some()
        );
        format!(
            "{{\"screen\":{},\"arg\":{},\"ask\":{ask},\"error\":{},\"lang\":{},\"rtl\":{},\"light\":{light},\"locked\":{},\"settings\":{settings},\"accounts\":{accounts},\"catalog\":{catalog},\"workspaces\":{},\"swatches\":{},\"tr\":{{{tr_table}}},\"inbox\":{entries},\"memory\":{memory},\"sources\":{sources}}}",
            json_str(screen), json_str(arg), json_str(error), json_str(i18n::code()), i18n::rtl(), s.locked,
            list(s.workspaces().iter().map(|w| json_str(w))),
            list(SWATCHES.iter().map(|c| c.to_string())),
        )
    })
}

pub fn send_state(error: &str) {
    let (view, ready, screen, arg, ask) =
        PANEL.with_borrow(|p| (p.view.clone(), p.ready, p.screen.clone(), p.arg.clone(), p.ask.clone()));
    let Some(c) = view else { return };
    if !ready || screen.is_empty() {
        return;
    }
    let js = format!("render({})", state_json(&screen, &arg, ask.as_ref(), error));
    unsafe {
        if let Ok(web) = c.CoreWebView2() {
            let _ = web.ExecuteScript(&HSTRING::from(js), None);
        }
    }
}

/// A command from the page. Only our own embedded page can send these.
fn handle(m: &[&str]) {
    let arg = |i: usize| m.get(i).copied().unwrap_or("");
    let cmd = arg(0);
    if cmd == "ready" {
        PANEL.with_borrow_mut(|p| p.ready = true);
        return send_state("");
    }
    if app::read(|s| s.locked) && !matches!(cmd, "answer" | "close" | "forgot") {
        return;
    }
    match cmd {
        "close" => {
            if app::read(|s| s.locked) {
                if PANEL.with_borrow(|p| matches!(p.ask, Some(Ask::Relock))) {
                    unsafe {
                        let _ = ShowWindow(app::hwnd(), SW_HIDE);
                    }
                } else {
                    shell::quit();
                }
            } else {
                close();
                app::activate_first();
            }
        }
        "screen" => show(arg(1), arg(2)),
        "open" => app::activate(arg(1)),
        "answer" => answer(arg(1)),
        "forgot" => forgot(),
        "welcome" => {
            let on = |i| arg(i) == "1";
            let linked = on(2) && (PATHS.test || links::register(true));
            app::write(|s| {
                s.settings.startup = if on(1) { 2 } else { 0 };
                s.settings.link_wa = linked;
                s.settings.notify = on(3);
                s.settings.asked = true;
            });
            app::save_settings();
            shell::apply_settings("Startup");
            close();
        }
        "workspace" => app::set_workspace(arg(1)),
        "dnd" => {
            app::set_dnd(arg(1));
            app::refresh();
        }
        "add" => add_from_catalog(arg(1), None),
        "add_custom" => {
            let url = arg(2).trim();
            let name = if arg(1).trim().is_empty() { store::host(url).trim_start_matches("www.") } else { arg(1) };
            let ok = (url.starts_with("https://") || url.starts_with("http://")) && app::add_account(name, url, false, false, 0);
            if !ok {
                send_state("Enter a full address that starts with https://");
            }
        }
        "set" => set(arg(1), arg(2)),
        "passcode" => {
            if app::read(|s| s.settings.has_pass()) {
                ask(Ask::RemovePasscode);
            } else {
                ask(Ask::SetPasscode { then_lock: String::new() });
            }
        }
        "account" => account(arg(1), arg(2), arg(3)),
        "new_workspace" => ask(Ask::NewWorkspace { account: arg(1).into() }),
        "move" => app::move_account(arg(1), arg(2).parse().unwrap_or(0)),
        "undo" => app::undo_remove(),
        "backup" => backup_to_file(),
        "restore" => restore_from_file(),
        "remove" => app::remove_account(arg(1)),
        "folder" => {
            if let Some(dir) = shell::pick_folder() {
                if arg(1).is_empty() {
                    set("DownloadDir", &dir);
                } else {
                    account(arg(1), "dir", &dir);
                }
            }
        }
        "open_downloads" => shell::open_downloads(),
        "sleep" => {
            web::sleep(arg(1));
            app::refresh();
        }
        "sleep_all" => {
            let others: Vec<String> = app::read(|s| s.tabs.iter().filter(|t| t.info.id != s.active).map(|t| t.info.id.clone()).collect());
            others.iter().for_each(|id| web::sleep(id));
            app::refresh();
        }
        "link" => web::open_external(arg(1)),
        "inbox_open" => {
            close();
            app::activate(arg(1));
        }
        "inbox_read" => {
            app::write(|s| s.inbox.iter_mut().for_each(|e| e.read = true));
            app::save_inbox();
            app::refresh();
        }
        "inbox_clear" => {
            app::write(|s| s.inbox.clear());
            app::save_inbox();
            app::refresh();
        }
        "whatsapp" => {
            let url = app::write(|s| std::mem::take(&mut s.link));
            close();
            if !url.is_empty() {
                web::navigate(arg(1), &url);
            }
        }
        "check_update" => shell::check_update(true),
        "import_add" => {
            let urls: Vec<(&str, &str)> = m[1..].chunks_exact(2).map(|c| (c[0], c[1])).take(100).collect();
            let mut first = String::new();
            for (name, url) in urls {
                if url.starts_with("https://") && app::add_account(name, url, false, false, 0) && first.is_empty() {
                    first = app::read(|s| s.active.clone());
                }
            }
            app::activate(&first);
        }
        _ => {}
    }
}

const ALLOWED: [&str; 24] = [
    "Theme", "Startup", "CloseToTray", "HotkeyOn", "Lang", "RailWide", "Notify", "HideBody", "BadgeList",
    "DownloadDir", "AutoUpdate", "Hotkey", "MemCapMB", "LinkWa", "LinkAcct", "KeepInbox", "BadgeTaskbar", "LeftNav", "Colorful",
    "HideCapture", "AutoLock", "PanicOn", "QuietFrom", "QuietTo",
];

fn backup_to_file() {
    let Some(file) = shell::pick_file(true) else { return };
    let text = app::read(|s| {
        let accounts: Vec<store::Account> = s.tabs.iter().filter(|t| !s.ws_locked(&t.info.workspace)).map(|t| t.info.clone()).collect();
        backup::make(&s.settings, &accounts)
    });
    let done = std::fs::write(file, text).is_ok();
    send_state(if done { "Backup saved." } else { "Could not save the backup." });
}

/// Adds the accounts that are missing and applies the settings. Nothing is removed or overwritten.
fn restore_from_file() {
    let Some(file) = shell::pick_file(false) else { return };
    let small = std::fs::metadata(&file).is_ok_and(|m| m.len() < 1 << 20);
    let text = if small { std::fs::read_to_string(file).ok() } else { None };
    let Some((settings, accounts)) = text.as_deref().and_then(backup::read) else {
        return send_state("That is not a LiteHub backup.");
    };
    // Startup and the WhatsApp link write to the registry: they stay as they are on this PC.
    for (k, v) in settings {
        if ALLOWED.contains(&k.as_str()) && !["Startup", "LinkWa", "DownloadDir"].contains(&k.as_str()) {
            if k != "Hotkey" || shell::parse_hotkey(&v).is_some() {
                app::write(|s| s.settings.set(&k, &v));
            }
        }
    }
    app::write(|s| {
        for a in accounts {
            if !s.tabs.iter().any(|t| t.info.id.eq_ignore_ascii_case(&a.id) || t.info.name == a.name) {
                s.tabs.push(app::Tab::new(a));
            }
        }
    });
    app::save_accounts();
    app::save_settings();
    shell::apply_settings("Restore");
    shell::fetch_icons();
    app::refresh();
    send_state("Backup restored.");
}

fn set(key: &str, value: &str) {
    // The page may only change these; passcodes go through their own screens.
    if !ALLOWED.contains(&key) || (key == "Hotkey" && shell::parse_hotkey(value).is_none()) {
        return;
    }
    if key == "LinkWa" && !store_is_test() && !links::register(value == "1") {
        return send_state("Could not change the WhatsApp link setting.");
    }
    app::write(|s| s.settings.set(key, value));
    app::save_settings();
    shell::apply_settings(key);
    app::refresh();
}

/// Tests must not touch the registry.
fn store_is_test() -> bool {
    PATHS.test
}

fn account(id: &str, key: &str, value: &str) {
    let flag = value == "1";
    if key == "locked" && flag && !app::read(|s| s.settings.has_pass()) {
        return ask(Ask::SetPasscode { then_lock: id.into() });
    }
    if key == "locked" && !flag && app::read(|s| s.tab(id).is_some_and(|t| s.needs_passcode(t))) {
        return ask(Ask::UnlockAccount(id.into()));
    }
    let mut error = "";
    app::write(|s| {
        let name = store::clean(value);
        let taken = s.tabs.iter().any(|t| t.info.id != id && t.info.name == name);
        let Some(t) = s.tab_mut(id) else { return };
        let a = &mut t.info;
        match key {
            "name" if name.is_empty() || taken => error = "That name is empty or already used.",
            "name" => a.name = name,
            "accent" => a.accent = value.parse().unwrap_or(0) & 0xff_ffff,
            "letter" => a.letter_thumb = flag,
            "notify" => a.notify = flag,
            "badge" => a.badge = flag,
            "keep" => a.keep_alive = flag,
            "external" => a.external_links = flag,
            "locked" => a.locked = flag,
            "blur" => a.blur = value.parse::<u8>().unwrap_or(0) & 63,
            "zoom" => a.zoom = value.parse::<u16>().unwrap_or(100).clamp(50, 200),
            "ws" => a.workspace = name,
            "dir" => a.download_dir = value.replace(['|', '\r', '\n'], ""),
            _ => {}
        }
    });
    app::save_accounts();
    web::apply_blur(id);
    web::apply_zoom(id);
    app::refresh();
    if !error.is_empty() {
        send_state(error);
    }
}

fn add_from_catalog(name: &str, value: Option<&str>) {
    let Some(p) = CATALOG.lines().map(|l| l.split('\t').collect::<Vec<_>>()).find(|p| p.len() == 6 && p[1] == name) else { return };
    let mut url = p[2].to_string();
    if let (Some(open), Some(shut)) = (url.find('{'), url.find('}')) {
        let Some(value) = value else { return ask(Ask::Template(name.into())) };
        let value = value.trim().to_ascii_lowercase();
        let ok = !value.is_empty()
            && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !value.starts_with('-');
        if !ok {
            return send_state("Use only letters, numbers and dashes.");
        }
        url.replace_range(open..=shut, &value);
    }
    let base = name.split(" (").next().unwrap_or(name);
    let color = u32::from_str_radix(p[3], 16).unwrap_or(0);
    app::add_account(base, &url, p[4] == "1", p[5] == "1", color);
}

/// Removes the launch passcode, and with it every login: the passcode cannot be bypassed quietly.
fn forgot() {
    if !app::read(|s| s.locked) {
        return;
    }
    let warning = i18n::tr("This removes the passcode and signs you out of every account. Your account list stays. Continue?");
    if shell::message(&warning, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
        return;
    }
    if !web::wipe_logins() {
        // stay locked: some logins are still on disk
        return send_state("Some logins could not be deleted. Restart the PC and try again.");
    }
    app::write(|s| {
        s.settings.set_passcode("");
        s.locked = false;
    });
    app::save_settings();
    close();
    shell::unlocked();
}

fn answer(value: &str) {
    let Some(what) = PANEL.with_borrow(|p| p.ask.clone()) else { return };
    const WRONG: &str = "Wrong password.";
    match what {
        Ask::Launch | Ask::Relock => {
            if !app::read(|s| s.settings.check_passcode(value)) {
                return send_state(WRONG);
            }
            app::write(|s| s.locked = false);
            close();
            shell::unlocked();
        }
        Ask::UnlockAccount(id) => {
            if !app::read(|s| s.settings.check_passcode(value)) {
                return send_state(WRONG);
            }
            app::write(|s| s.unlocked_accounts.insert(id.clone()));
            app::activate(&id);
        }
        Ask::EnterWorkspace(w) => {
            if !app::read(|s| s.settings.check_ws_pass(&w, value)) {
                return send_state(WRONG);
            }
            app::write(|s| s.unlocked_ws.insert(w.clone()));
            app::set_workspace(&w);
        }
        Ask::SetPasscode { then_lock } => {
            if value.is_empty() || !app::write(|s| s.settings.set_passcode(value)) {
                return send_state("Type a passcode.");
            }
            app::save_settings();
            if !then_lock.is_empty() {
                account(&then_lock, "locked", "1");
            }
            show("general", "");
        }
        Ask::RemovePasscode => {
            if !app::read(|s| s.settings.check_passcode(value)) {
                return send_state(WRONG);
            }
            app::write(|s| {
                s.settings.set_passcode("");
                s.tabs.iter_mut().for_each(|t| t.info.locked = false);
            });
            app::save_settings();
            app::save_accounts();
            show("general", "");
        }
        Ask::SetWorkspacePass(w) => {
            if value.is_empty() || !app::write(|s| s.settings.set_ws_pass(&w, value)) {
                return send_state("Type a passcode.");
            }
            app::write(|s| s.unlocked_ws.insert(w.clone()));
            app::save_settings();
            close();
        }
        Ask::RemoveWorkspacePass(w) => {
            if !app::read(|s| s.settings.check_ws_pass(&w, value)) {
                return send_state(WRONG);
            }
            app::write(|s| s.settings.set_ws_pass(&w, ""));
            app::save_settings();
            close();
        }
        Ask::NewWorkspace { account: id } => {
            let name = store::clean(value);
            if name.is_empty() {
                return send_state("Type a name.");
            }
            if id.is_empty() {
                app::set_workspace(&name);
                show("add", ""); // a new workspace starts empty
            } else {
                account(&id, "ws", &name);
                show("account", &id);
            }
        }
        Ask::Template(name) => add_from_catalog(&name, Some(value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_escaping() {
        assert_eq!(json_str("a\"\\\n</script>"), "\"a\\\"\\\\\\u000a\\u003c/script>\"");
    }

    #[test]
    fn catalog_is_complete() {
        assert_eq!(CATALOG.lines().filter(|l| l.split('\t').count() == 6).count(), 98);
    }
}
