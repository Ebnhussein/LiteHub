//! Account views: one WebView2 browser process group, one profile per account.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Duration;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DOMContentLoadedEventHandler, CallDevToolsProtocolMethodCompletedHandler, FocusChangedEventHandler, NavigationCompletedEventHandler, ProcessFailedEventHandler, DocumentTitleChangedEventHandler, DownloadStartingEventHandler,
    Microsoft::Web::WebView2::Win32::*, NewWindowRequestedEventHandler, NotificationReceivedEventHandler,
    PermissionRequestedEventHandler, TrySuspendCompletedHandler, take_pwstr,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::{ProcessStatus::*, Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}},
        UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
};

use crate::app::{self, PATHS};
use crate::i18n::tr;
use crate::{panel, shell, store};

thread_local!(static ENV: RefCell<Option<ICoreWebView2Environment10>> = const { RefCell::new(None) });

pub fn start(ready: fn()) -> Result<()> {
    let data = HSTRING::from(PATHS.profiles().as_os_str());
    let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |code, env| {
        match code.and_then(|_| env.ok_or_else(|| Error::from(E_POINTER))?.cast::<ICoreWebView2Environment10>()) {
            Ok(env) => {
                ENV.set(Some(env));
                ready();
            }
            Err(e) => {
                shell::message(&format!("WebView2: {e}"), MB_ICONERROR);
            }
        }
        Ok(())
    }));
    unsafe { CreateCoreWebView2EnvironmentWithOptions(None, &data, None, &done) }
        .map_err(|e| Error::new(E_FAIL, format!("{}\n{e}", tr("Microsoft Edge WebView2 Runtime is missing."))))
}

/// Creates a controller in the given profile and hands it to `ready`.
pub fn controller(profile: &str, ready: impl FnOnce(Result<ICoreWebView2Controller>) + 'static) -> Result<bool> {
    let Some(env) = ENV.with_borrow(|e| e.clone()) else { return Ok(false) };
    unsafe {
        let options = env.CreateCoreWebView2ControllerOptions()?;
        options.SetProfileName(&HSTRING::from(profile))?;
        let kind = if profile == "litehub.ui" { "ui" } else { "account" };
        app::log(format_args!("view {kind}: creating"));
        let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |code, c| {
            match &code {
                Ok(()) => app::log(format_args!("view {kind}: created")),
                Err(e) => app::log(format_args!("view {kind}: failed {e}")),
            }
            if let Some(c) = &c {
                let _ = watch(kind, c);
            }
            ready(code.and_then(|_| c.ok_or_else(|| Error::from(E_POINTER))));
            Ok(())
        }));
        env.CreateCoreWebView2ControllerWithOptions(app::hwnd(), &options, &done)?;
    }
    Ok(true)
}

/// Logs how pages load and whether a browser process dies.
fn watch(kind: &'static str, c: &ICoreWebView2Controller) -> Result<()> {
    let mut token = 0i64;
    unsafe {
        let web = c.CoreWebView2()?;
        web.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut ok, mut status) = (BOOL::default(), COREWEBVIEW2_WEB_ERROR_STATUS::default());
                args.IsSuccess(&mut ok)?;
                args.WebErrorStatus(&mut status)?;
                app::log(format_args!("view {kind}: loaded ok={} status={}", ok.as_bool(), status.0));
                Ok(())
            })),
            &mut token,
        )?;
        web.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut failed = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut failed)?;
                app::log(format_args!("view {kind}: process failed, kind={}", failed.0));
                Ok(())
            })),
            &mut token,
        )
    }
}

fn fail(id: &str, e: Error) {
    app::write(|s| {
        if let Some(t) = s.tab_mut(id) {
            t.opening = false;
        }
    });
    shell::message(&format!("WebView2: {e}"), MB_ICONERROR);
}

/// Views are created on first use; does nothing if one exists or is on its way.
pub fn open_view(id: String) {
    let wanted = app::write(|s| match s.tab_mut(&id) {
        Some(t) if t.view.is_none() && !t.opening => {
            t.opening = true;
            true
        }
        _ => false,
    });
    if !wanted {
        return;
    }
    let key = id.clone();
    let started = controller(&store::profile_name(&id), move |c| {
        if let Err(e) = c.and_then(|c| attach(&key, c)) {
            fail(&key, e);
        }
    });
    match started {
        Ok(true) => {}
        Ok(false) => app::write(|s| {
            if let Some(t) = s.tab_mut(&id) {
                t.opening = false; // the environment opens it when ready
            }
        }),
        Err(e) => fail(&id, e),
    }
}

pub fn open_external(uri: &str) {
    if uri.starts_with("https://") || uri.starts_with("http://") || uri.starts_with("mailto:") {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL) };
    }
}

/// "(3) WhatsApp" or "Inbox (12) - Gmail" -> the number in the first all-digit parentheses.
pub fn parse_unread(title: &str) -> u32 {
    title
        .split('(')
        .skip(1)
        .filter_map(|s| s.split_once(')'))
        .find_map(|(n, _)| n.trim_end_matches('+').parse().ok())
        .unwrap_or(0)
}

/// Ctrl+K and Ctrl+1..9 also while a page has the focus.
fn shortcuts(c: &ICoreWebView2Controller) -> Result<()> {
    let mut token = 0i64;
    unsafe {
        c.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut key = 0u32;
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
                let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                if down && shell::shortcut(key) {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )
    }
}

/// "name.ext", "name (1).ext", ... without anything that could leave the folder.
fn download_path(dir: PathBuf, suggested: &str) -> Option<PathBuf> {
    let name = std::path::Path::new(suggested).file_name()?.to_str()?;
    std::fs::create_dir_all(&dir).ok()?;
    let first = dir.join(name);
    if !first.exists() {
        return Some(first);
    }
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
    (1..1000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists())
}

/// Stores a new view on its account and wires badges, notifications, links, downloads and shortcuts.
fn attach(id: &str, c: ICoreWebView2Controller) -> Result<()> {
    let Some(url) = app::read(|s| s.tab(id).map(|t| t.info.url.clone())) else {
        return unsafe { c.Close() }; // removed while it was starting
    };
    unsafe {
        let web = c.CoreWebView2()?;
        let mut token = 0i64;

        let key = id.to_string();
        c.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                let moved = app::write(|s| {
                    let moved = s.active != key && s.split.contains(&key);
                    if moved {
                        s.active = key.clone();
                    }
                    moved
                });
                if moved {
                    shell::repaint();
                }
                Ok(())
            })),
            &mut token,
        )?;

        let key = id.to_string();
        web.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |web, _| {
                let Some(web) = web else { return Ok(()) };
                let mut p = PWSTR::null();
                web.DocumentTitle(&mut p)?;
                let n = parse_unread(&take_pwstr(p));
                let rose = app::write(|s| {
                    let t = s.tab_mut(&key)?;
                    let rose = n.saturating_sub(t.unread);
                    t.unread = n;
                    (rose > 0).then_some(rose)
                });
                if let Some(rose) = rose {
                    shell::counted(&key, rose);
                }
                shell::repaint();
                shell::update_tray();
                Ok(())
            })),
            &mut token,
        )?;

        let key = id.to_string();
        web.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                if kind == COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS {
                    let allowed = app::read(|s| s.settings.notify && s.tab(&key).is_some_and(|t| t.info.notify));
                    args.SetState(if allowed { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY })?;
                }
                Ok(()) // everything else keeps WebView2's own prompt
            })),
            &mut token,
        )?;

        if let Ok(web24) = web.cast::<ICoreWebView2_24>() {
            let key = id.to_string();
            web24.add_NotificationReceived(
                &NotificationReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?; // LiteHub decides what is shown
                    let note = args.Notification()?;
                    let (mut title, mut body) = (PWSTR::null(), PWSTR::null());
                    note.Title(&mut title)?;
                    note.Body(&mut body)?;
                    let (title, body) = (take_pwstr(title), take_pwstr(body));
                    shell::notify(&key, &title, &body);
                    note.ReportShown()
                })),
                &mut token,
            )?;
        }

        let key = id.to_string();
        web.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |web, args| {
                let (Some(web), Some(args)) = (web, args) else { return Ok(()) };
                let (mut target, mut page) = (PWSTR::null(), PWSTR::null());
                args.Uri(&mut target)?;
                web.Source(&mut page)?;
                let (target, page) = (take_pwstr(target), take_pwstr(page));
                let mut clicked = BOOL::default();
                args.IsUserInitiated(&mut clicked)?;
                let external = app::read(|s| s.tab(&key).is_some_and(|t| t.info.external_links));
                match store::new_window(external, &page, &target) {
                    store::NewWindow::Popup => return Ok(()), // sign-in windows need this account's cookies
                    store::NewWindow::Here => web.Navigate(&HSTRING::from(target))?,
                    store::NewWindow::Browser if clicked.as_bool() => open_external(&target),
                    store::NewWindow::Browser => {}
                }
                args.SetHandled(true)
            })),
            &mut token,
        )?;

        if let Ok(web4) = web.cast::<ICoreWebView2_4>() {
            let key = id.to_string();
            web4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let dir = app::read(|s| {
                        let own = s.tab(&key).map(|t| t.info.download_dir.clone()).filter(|d| !d.is_empty());
                        own.or_else(|| Some(s.settings.download_dir.clone()).filter(|d| !d.is_empty()))
                    });
                    let Some(dir) = dir else { return Ok(()) }; // the browser's own default
                    let mut p = PWSTR::null();
                    args.ResultFilePath(&mut p)?;
                    if let Some(path) = download_path(dir.into(), &take_pwstr(p)) {
                        args.SetResultFilePath(&HSTRING::from(path.as_os_str()))?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }

        if let Ok(web2) = web.cast::<ICoreWebView2_2>() {
            let key = id.to_string();
            web2.add_DOMContentLoaded(
                &DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
                    apply_blur(&key);
                    Ok(())
                })),
                &mut token,
            )?;
        }

        shortcuts(&c)?;
        let next = app::write(|s| s.tab_mut(id).map(|t| std::mem::take(&mut t.next_url))).unwrap_or_default();
        web.Navigate(&HSTRING::from(if next.is_empty() { url } else { next }))?;
    }
    app::write(|s| {
        if let Some(t) = s.tab_mut(id) {
            t.view = Some(c);
            t.opening = false;
        }
    });
    apply_theme();
    apply_zoom(id);
    layout();
    shell::repaint();
    Ok(())
}

pub fn apply_zoom(id: &str) {
    if let Some((c, zoom)) = app::read(|s| s.tab(id).and_then(|t| Some((t.view.clone()?, t.info.zoom)))) {
        unsafe {
            let _ = c.SetZoomFactor(f64::from(zoom) / 100.0);
        }
    }
}

// shortcut: these follow WhatsApp Web's page structure (checked 2026-12-27); update them when it changes.
// One entry per bit of `Account::blur`.
const BLUR: [&str; 6] = [
    "#main [role=row]",
    "[data-testid=cell-frame-title],[data-testid=cell-frame-label] span[title],[id^=label_item_],[data-testid=conversation-info-header]",
    "#main [role=row] img:not([data-plain-text]):not([src*='pps.whatsapp.net']),#main video,#main [role=row] canvas",
    "#main footer [contenteditable=true]",
    "[data-testid=cell-frame-secondary]",
    "[data-testid=cell-frame-container] img,[data-testid=navbar-item-profile-photo] img,img[src*='pps.whatsapp.net']",
];

fn blur_css(mask: u8) -> String {
    BLUR.iter()
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .flat_map(|(_, list)| list.split(','))
        .map(|sel| format!("{sel}{{filter:blur(6px)!important}}{sel}:hover{{filter:none!important}}"))
        .collect()
}

/// Puts the account's blur style on its WhatsApp page, or takes it off.
pub fn apply_blur(id: &str) {
    let found = app::read(|s| {
        let t = s.tab(id)?;
        Some((t.view.clone()?, if s.blur_off { 0 } else { t.info.blur }))
    });
    let Some((c, mask)) = found else { return };
    let js = format!(
        "if(location.hostname==='web.whatsapp.com'){{let e=document.getElementById('litehub-blur');\
         if(!e){{e=document.createElement('style');e.id='litehub-blur';document.head.appendChild(e)}}e.textContent={}}}",
        panel::json_str(&blur_css(mask))
    );
    unsafe {
        let _ = c.CoreWebView2().and_then(|w| w.ExecuteScript(&HSTRING::from(js), None));
    }
}

/// Alt+X. With no blur chosen anywhere it turns everything on, so the key never looks dead.
pub fn toggle_blur() {
    let first_use = app::write(|s| {
        let whatsapp = |t: &app::Tab| store::host(&t.info.url) == "web.whatsapp.com";
        if s.tabs.iter().any(|t| whatsapp(t) && t.info.blur != 0) {
            s.blur_off = !s.blur_off;
            return false;
        }
        s.blur_off = false;
        s.tabs.iter_mut().filter(|t| whatsapp(t)).for_each(|t| t.info.blur = 63);
        true
    });
    if first_use {
        app::save_accounts();
        panel::send_state("");
    }
    views().iter().for_each(|(id, _)| apply_blur(id));
}

pub fn apply_shortcuts(c: &ICoreWebView2Controller) {
    let _ = shortcuts(c);
}

pub fn focus(id: &str) {
    if let Some(c) = app::read(|s| s.tab(id).and_then(|t| t.view.clone())) {
        unsafe {
            let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }
}

fn views() -> Vec<(String, ICoreWebView2Controller)> {
    app::read(|s| s.tabs.iter().filter_map(|t| Some((t.info.id.clone(), t.view.clone()?))).collect())
}

thread_local!(static LAST_LAYOUT: RefCell<String> = const { RefCell::new(String::new()) });

/// Only when something changed: layout runs on every resize step.
fn log_layout(on_screen: bool, covered: bool, r: RECT) {
    let line = format!(
        "layout: on_screen={on_screen} panel={covered} page={}x{} views={}",
        r.right - r.left, r.bottom - r.top, views().len()
    );
    if LAST_LAYOUT.with_borrow(|last| *last != line) {
        app::log(&line);
        LAST_LAYOUT.set(line);
    }
}

/// Places the active view, or the split panes, beside the bar and hides the rest.
pub fn layout() {
    let hwnd = app::hwnd();
    let r = shell::content_rect();
    let on_screen = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
    let covered = panel::place(r, on_screen);
    let panes = shell::panes();
    let active = app::read(|s| s.active.clone());
    log_layout(on_screen, covered, r);
    for (id, c) in views() {
        let pane = panes.iter().find(|p| p.0 == id).map(|p| p.2);
        let bounds = if panes.is_empty() { (id == active).then_some(r) } else { pane };
        let visible = bounds.is_some() && on_screen && !covered;
        unsafe {
            let web = c.CoreWebView2();
            if visible {
                if let Ok(w) = web.as_ref().map_err(Clone::clone).and_then(|w| w.cast::<ICoreWebView2_3>()) {
                    let _ = w.Resume();
                }
            }
            let _ = c.SetBounds(bounds.unwrap_or(r));
            let _ = c.SetIsVisible(visible);
            if let Ok(w) = web.and_then(|w| w.cast::<ICoreWebView2_19>()) {
                let level = if visible { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW };
                let _ = w.SetMemoryUsageTargetLevel(level);
            }
        }
    }
}

/// Drags files onto an open chat through the DevTools protocol; the drop follows shortly.
pub fn drag_files(id: &str, files: &[String]) -> bool {
    let Some(c) = app::read(|s| s.tab(id).and_then(|t| t.view.clone())) else { return false };
    let mut r = RECT::default();
    unsafe {
        if c.Bounds(&mut r).is_err() {
            return false;
        }
    }
    let scale = unsafe { GetDpiForWindow(app::hwnd()) } as f64 / 96.0;
    let x = f64::max(80.0, (r.right - r.left) as f64 / scale * 0.6) as i32;
    let y = f64::max(80.0, (r.bottom - r.top) as f64 / scale * 0.5) as i32;
    let files: Vec<String> = files.iter().map(|f| panel::json_str(f)).collect();
    let rest = format!("\"x\":{x},\"y\":{y},\"data\":{{\"items\":[],\"files\":[{}],\"dragOperationsMask\":1}}}}", files.join(","));
    drag_event(&c, "dragEnter", &rest);
    drag_event(&c, "dragOver", &rest);
    app::write(|s| s.drop = Some((id.into(), rest)));
    true
}

pub fn drop_files() {
    let Some((id, rest)) = app::write(|s| s.drop.take()) else { return };
    if let Some(c) = app::read(|s| s.tab(&id).and_then(|t| t.view.clone())) {
        drag_event(&c, "drop", &rest);
    }
}

fn drag_event(c: &ICoreWebView2Controller, kind: &str, rest: &str) {
    let params = format!("{{\"type\":\"{kind}\",{rest}");
    unsafe {
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = c.CoreWebView2().and_then(|w| {
            w.CallDevToolsProtocolMethod(w!("Input.dispatchDragEvent"), &HSTRING::from(params), &done)
        });
    }
}

/// Deletes every account's login; only valid while no account view exists. False when something is left.
pub fn wipe_logins() -> bool {
    let marker = PATHS.data.join("reset.pending");
    let _ = std::fs::write(&marker, "");
    // Every profile on disk, also those of removed accounts that kept their login. Not the panel's own.
    let mut done = true;
    match std::fs::read_dir(PATHS.profiles().join("EBWebView")) {
        Ok(dirs) => {
            for d in dirs.flatten() {
                let name = d.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with("wv2profile_") && name != "wv2profile_litehub.ui" {
                    done &= std::fs::remove_dir_all(d.path()).is_ok();
                }
            }
        }
        Err(e) => done = e.kind() == std::io::ErrorKind::NotFound,
    }
    let inbox = PATHS.data.join("inbox.txt");
    done &= !inbox.exists() || std::fs::remove_file(inbox).is_ok();
    app::write(|s| s.inbox.clear());
    if done {
        let _ = std::fs::remove_file(marker); // otherwise retried at the next start
    }
    done
}

pub fn apply_theme() {
    let scheme = match app::read(|s| s.settings.theme) {
        0 => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
        1 => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
        _ => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
    };
    for (_, c) in views() {
        unsafe {
            let profile = c.CoreWebView2().and_then(|w| w.cast::<ICoreWebView2_13>()?.Profile());
            if let Ok(p) = profile {
                let _ = p.SetPreferredColorScheme(scheme);
            }
        }
    }
}

pub fn reload(id: &str) {
    if let Some(c) = app::read(|s| s.tab(id).and_then(|t| t.view.clone())) {
        unsafe {
            let _ = c.CoreWebView2().and_then(|w| w.Reload());
        }
    }
}

/// Closes the view and, when asked, deletes the account's login.
pub fn destroy(view: Option<ICoreWebView2Controller>, id: &str, wipe: bool) {
    let folder = PATHS.profiles().join("EBWebView").join(format!("WV2Profile_{}", store::profile_name(id)));
    let Some(c) = view else {
        // Never opened this run: nothing holds the folder.
        if wipe && !id.is_empty() {
            let _ = std::fs::remove_dir_all(folder);
        }
        return;
    };
    unsafe {
        if wipe {
            let profile = c.CoreWebView2().and_then(|w| w.cast::<ICoreWebView2_13>()?.Profile());
            if let Ok(p) = profile.and_then(|p| p.cast::<ICoreWebView2Profile8>()) {
                let _ = p.Delete();
            }
        }
        let _ = c.Close();
    }
}

pub fn sleep(id: &str) {
    let view = app::write(|s| {
        let t = s.tab_mut(id)?;
        t.unread = 0;
        t.view.take()
    });
    if let Some(c) = view {
        unsafe {
            let _ = c.Close();
        }
    }
}

/// Every 30 s: hidden accounts are suspended after 1 minute and closed after 5 (keep-alive and audio excepted).
pub fn sweep() {
    let idle: Vec<(String, Duration, ICoreWebView2Controller, bool)> = app::read(|s| {
        s.tabs
            .iter()
            .filter(|t| t.info.id != s.active && !s.split.contains(&t.info.id))
            .filter_map(|t| Some((t.info.id.clone(), t.used.elapsed(), t.view.clone()?, t.info.keep_alive)))
            .collect()
    });
    for (id, age, c, keep) in idle {
        // Locked accounts ask again after 5 idle minutes even when they stay loaded.
        if age >= Duration::from_secs(300) {
            app::write(|s| s.unlocked_accounts.remove(&id));
        }
        if keep {
            continue;
        }
        unsafe {
            let Ok(web) = c.CoreWebView2() else { continue };
            let mut playing = BOOL::default();
            if let Ok(w) = web.cast::<ICoreWebView2_8>() {
                let _ = w.IsDocumentPlayingAudio(&mut playing);
            }
            if playing.as_bool() {
                continue;
            }
            if age >= Duration::from_secs(300) {
                sleep(&id);
            } else if age >= Duration::from_secs(60) {
                if let Ok(w) = web.cast::<ICoreWebView2_3>() {
                    let _ = w.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
                }
            }
        }
    }
    shell::repaint();
}

/// Private memory of every process of the browser group, in MB.
pub fn memory_mb() -> u64 {
    let Some(env) = ENV.with_borrow(|e| e.clone()) else { return 0 };
    let mut bytes = 0u64;
    unsafe {
        let Ok(list) = env.cast::<ICoreWebView2Environment8>().and_then(|e| e.GetProcessInfos()) else { return 0 };
        let mut count = 0u32;
        if list.Count(&mut count).is_err() {
            return 0;
        }
        for i in 0..count {
            let mut pid = 0i32;
            if list.GetValueAtIndex(i).and_then(|p| p.ProcessId(&mut pid)).is_err() {
                continue;
            }
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid as u32) else { continue };
            let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
            let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            if K32GetProcessMemoryInfo(process, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size).as_bool() {
                bytes += c.PrivateUsage as u64;
            }
            let _ = CloseHandle(process);
        }
    }
    bytes / (1024 * 1024)
}

/// Over the limit: close the least recently used account that may sleep, one per sweep.
pub fn enforce_memory_cap() {
    let cap = app::read(|s| s.settings.mem_cap_mb) as u64;
    if cap == 0 || memory_mb() <= cap {
        return;
    }
    let oldest = app::read(|s| {
        s.tabs
            .iter()
            .filter(|t| t.view.is_some() && !t.info.keep_alive && t.info.id != s.active && !s.split.contains(&t.info.id))
            .min_by_key(|t| t.used)
            .map(|t| t.info.id.clone())
    });
    if let Some(id) = oldest {
        sleep(&id);
    }
}

/// Opens an address in an account, loading it first if needed.
pub fn navigate(id: &str, url: &str) {
    let view = app::write(|s| {
        let t = s.tab_mut(id)?;
        if t.view.is_none() {
            t.next_url = url.to_string(); // used instead of the home address when the view is ready
        }
        t.view.clone()
    });
    if let Some(c) = view {
        unsafe {
            let _ = c.CoreWebView2().and_then(|w| w.Navigate(&HSTRING::from(url)));
        }
    }
    app::activate(id);
}

pub fn key_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_from_title() {
        assert_eq!(parse_unread("(3) WhatsApp"), 3);
        assert_eq!(parse_unread("Inbox (12) - Gmail"), 12);
        assert_eq!(parse_unread("Chat (beta) (99+)"), 99);
        assert_eq!(parse_unread("WhatsApp"), 0);
    }

    #[test]
    fn downloads_stay_in_the_folder() {
        let dir = std::env::temp_dir().join("litehub-dl-test");
        let p = download_path(dir.clone(), r"C:\x\..\..\evil.txt").unwrap();
        assert_eq!(p.parent(), Some(dir.as_path()));
    }
}

#[cfg(test)]
mod blur_tests {
    #[test]
    fn only_chosen_parts() {
        assert_eq!(super::blur_css(0), "");
        let typing = super::blur_css(8);
        assert!(typing.contains("footer") && typing.contains(":hover") && !typing.contains("cell-frame"));
    }
}
