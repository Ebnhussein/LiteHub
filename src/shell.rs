//! The window: sidebar drawing, mouse and keys, tray, menus and dialogs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::time::{Duration, Instant};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Direct2D::Common::*, Direct2D::*, DirectWrite::*, Dwm::*, Gdi::*, Imaging::*},
        System::{Com::*, LibraryLoader::GetModuleHandleW, Registry::*, Threading::CreateMutexW},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};
use windows_numerics::Vector2;

use crate::app::{self, PATHS, Tab};
use crate::i18n::{self, tr};
use crate::settings::Settings;
use crate::{icons, inbox, links, panel, store, update, web};

const LOGO: &[u8] = include_bytes!("../assets/logo-64.png");
const TILE: f32 = 44.0;
const STEP: f32 = TILE + 12.0;
const WM_TRAY: u32 = WM_APP + 1;
const TIMER_KEEP_ALIVE: usize = 1;
const TIMER_SWEEP: usize = 2;
const HOTKEY: i32 = 1;
const PANIC: i32 = 2;
const TIMER_PENDING: usize = 3;
const TIMER_UPDATE: usize = 4;
const TIMER_DROP: usize = 5;
/// Height of the top bar, when the accounts are not at the side.
const BAR: f32 = 52.0;
const HEADER: f32 = 24.0;
/// Side of a site icon inside its tile.
const ICON: f32 = 30.0;
const WM_UPDATE: u32 = WM_APP + 2;
const WM_ICON: u32 = WM_APP + 3;
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

thread_local! {
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
    static NOTIFIED: RefCell<String> = const { RefCell::new(String::new()) };
    static SCROLL: Cell<usize> = const { Cell::new(0) };
    static OPEN_LINK: Cell<u32> = const { Cell::new(0) };
    static STARTED: Cell<Option<Instant>> = const { Cell::new(None) };
}

struct Paint {
    target: ID2D1HwndRenderTarget,
    wic: IWICImagingFactory,
    letter: IDWriteTextFormat,
    small: IDWriteTextFormat,
    name: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    symbol: IDWriteTextFormat,
    icons: HashMap<String, Option<ID2D1Bitmap>>,
}

pub fn message(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let rtl = if i18n::rtl() { MB_RTLREADING | MB_RIGHT } else { MESSAGEBOX_STYLE(0) };
    unsafe { MessageBoxW(Some(app::hwnd()), &HSTRING::from(text), w!("LiteHub"), style | rtl) }
}

pub fn run() -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;

        // One instance per data folder: a second start just shows the first window.
        let dir = PATHS.data.clone();
        let hash = dir.to_string_lossy().to_lowercase().bytes().fold(5381u64, |h, b| h.wrapping_mul(33) ^ b as u64);
        let class = HSTRING::from(format!("LiteHubRs-{hash:x}"));
        // "--link <text>": everything after the switch is the address, never another switch.
        let args: Vec<String> = std::env::args().collect();
        let link = args.iter().position(|a| a == "--link").and_then(|i| args.get(i + 1)).cloned();
        let open_link = RegisterWindowMessageW(w!("LiteHubRsOpenLink"));
        OPEN_LINK.set(open_link);
        CreateMutexW(None, false, &class)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(other) = FindWindowW(&class, None) {
                if let Some(link) = &link {
                    let _ = std::fs::write(dir.join("link.txt"), link);
                }
                show(other);
                let _ = PostMessageW(Some(other), open_link, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        // The C# app uses the same %LOCALAPPDATA% data: never run both on it.
        if !PATHS.test && std::env::var_os("LOCALAPPDATA").is_some_and(|l| dir.starts_with(l)) {
            CreateMutexW(None, false, w!("LiteHub.single"))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                message(&tr("Close the other LiteHub first (tray icon, Exit)."), MB_ICONINFORMATION);
                return Ok(());
            }
        }

        std::fs::create_dir_all(&dir)?;
        store::migrate_preview(&PATHS)?;
        // Defaults only when there is no file: an unreadable one must not drop the passcode.
        let text = match std::fs::read_to_string(dir.join("settings.txt")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            text => text.unwrap_or_default(),
        };
        let mut settings = Settings::parse(&text);
        if settings.has_ws_pass(&settings.workspace) {
            settings.workspace.clear(); // never start inside a protected workspace
        }
        i18n::set(&settings.lang);
        let first_run = !PATHS.apps().exists();
        let accounts = match std::fs::read_to_string(PATHS.apps()) {
            Ok(text) => store::parse_apps(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => store::default_accounts(),
            Err(e) => return Err(e.into()), // never overwrite a list we could not read
        };
        if let Some(link) = &link {
            std::fs::write(dir.join("link.txt"), link)?;
        }
        let entries = if settings.keep_inbox {
            inbox::parse(&std::fs::read_to_string(dir.join("inbox.txt")).unwrap_or_default())
        } else {
            Vec::new()
        };
        app::write(|s| {
            s.inbox = entries;
            s.locked = settings.has_pass();
            s.settings = settings;
            s.tabs = accounts.into_iter().map(Tab::new).collect();
        });
        if dir.join("reset.pending").exists() {
            web::wipe_logins();
        }
        if first_run {
            app::save_accounts();
        }

        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: logo_icon(),
            ..Default::default()
        });
        let s = GetDpiForSystem() as i32;
        let hwnd = CreateWindowExW(
            Default::default(), &class, w!("LiteHub"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT, CW_USEDEFAULT, 1280 * s / 96, 800 * s / 96, None, None, Some(instance), None,
        )?;
        app::set_hwnd(hwnd);
        apply_settings("");
        tray(NIM_ADD, None);
        let (last, how) = restore_state(hwnd);
        app::write(|s| {
            s.active = s.tabs.iter().find(|t| t.info.name == last).map(|t| t.info.id.clone()).unwrap_or_default();
        });
        let background = std::env::args().any(|a| a == "--background");
        app::log(format_args!("start {} background={background}", env!("CARGO_PKG_VERSION")));
        if !background {
            let _ = ShowWindow(hwnd, how);
        }
        STARTED.set(Some(Instant::now()));
        SetTimer(Some(hwnd), TIMER_SWEEP, 30_000, None);
        SetTimer(Some(hwnd), TIMER_PENDING, 1000, None);
        DragAcceptFiles(hwnd, true);
        if !PATHS.test {
            SetTimer(Some(hwnd), TIMER_UPDATE, 30_000, None);
        }
        web::start(ready)?;

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        tray(NIM_DELETE, None);
    }
    Ok(())
}

/// WebView2 is up: ask for the passcode or show the last account.
fn ready() {
    app::log(format_args!("webview ready locked={}", app::read(|s| s.locked)));
    if app::read(|s| s.locked) {
        panel::ask(panel::Ask::Launch);
    } else {
        unlocked();
    }
}

/// Looks up logos for accounts that have no sharp one yet.
pub fn fetch_icons() {
    let urls = app::read(|s| s.tabs.iter().filter(|t| !t.info.letter_thumb).map(|t| t.info.url.clone()).collect());
    let hwnd = app::hwnd().0 as usize;
    icons::ensure(urls, move || {
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_ICON, WPARAM(0), LPARAM(0)) };
    });
}

pub fn unlocked() {
    app::activate_first();
    if app::read(|s| s.tabs.is_empty()) {
        panel::show("add", "");
    }
    if !app::read(|s| s.settings.asked) {
        panel::show("welcome", "");
    }
    open_link();
    fetch_icons();
    // Keep-alive accounts follow one by one so startup stays quick.
    unsafe { SetTimer(Some(app::hwnd()), TIMER_KEEP_ALIVE, 4000, None) };
}

pub fn quit() {
    unsafe {
        save_state(app::hwnd());
        let _ = DestroyWindow(app::hwnd());
    }
}

/// state.txt: active account name, then "x,y,w,h,maximized".
fn save_state(hwnd: HWND) {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    if unsafe { GetWindowPlacement(hwnd, &mut p) }.is_err() {
        return;
    }
    let r = p.rcNormalPosition;
    let name = app::read(|s| s.tab(&s.active).map(|t| t.info.name.clone())).unwrap_or_default();
    let max = unsafe { IsZoomed(hwnd) }.as_bool() as i32;
    let text = format!("{name}\r\n{},{},{},{},{max}\r\n", r.left, r.top, r.right - r.left, r.bottom - r.top);
    let _ = store::write_atomic(&PATHS.data.join("state.txt"), &text);
}

/// Restores the saved window if it is still on a screen. Returns the last account's name.
fn restore_state(hwnd: HWND) -> (String, SHOW_WINDOW_CMD) {
    let text = std::fs::read_to_string(PATHS.data.join("state.txt")).unwrap_or_default();
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let name = lines.next().unwrap_or("").to_string();
    let v: Vec<i32> = lines.next().unwrap_or("").split(',').filter_map(|n| n.trim().parse().ok()).collect();
    let mut how = SW_SHOW;
    if let [x, y, w, h, max] = v[..] {
        let r = RECT { left: x, top: y, right: x.saturating_add(w), bottom: y.saturating_add(h) };
        if w > 300 && h > 200 && !unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_invalid() {
            let _ = unsafe { SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
            if max == 1 {
                how = SW_SHOWMAXIMIZED;
            }
        }
    }
    (name, how)
}

pub fn system_light() -> bool {
    let mut value = 0u32;
    let mut size = 4u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut value as *mut u32 as *mut _), Some(&mut size),
        )
    };
    read.is_ok() && value != 0
}

fn light() -> bool {
    let theme = app::read(|s| s.settings.theme);
    theme == 1 || (theme == 0 && system_light())
}

fn set_startup(mode: u8) {
    if PATHS.test {
        return;
    }
    unsafe {
        if mode == 0 {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("LiteHub"));
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let background = if mode == 2 { " --background" } else { "" };
        let command: Vec<u16> = format!("\"{}\"{background}", exe.display()).encode_utf16().chain(Some(0)).collect();
        let result = RegSetKeyValueW(
            HKEY_CURRENT_USER, RUN_KEY, w!("LiteHub"), REG_SZ.0, Some(command.as_ptr().cast()), command.len() as u32 * 2,
        );
        if result.is_err() {
            message(&tr("Could not change the Windows startup setting."), MB_ICONERROR);
        }
    }
}

/// "Alt+E", "Ctrl+Shift+F5"...; a modifier is required.
pub fn parse_hotkey(text: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = parts.pop()?.to_ascii_uppercase();
    let mut mods = HOT_KEY_MODIFIERS(0);
    for p in parts {
        mods |= match p.to_ascii_lowercase().as_str() {
            "alt" => MOD_ALT,
            "ctrl" => MOD_CONTROL,
            "shift" => MOD_SHIFT,
            "win" => MOD_WIN,
            _ => return None,
        };
    }
    let vk = match key.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => *c as u32,
        [b'D', c] if c.is_ascii_digit() => *c as u32,
        _ => 0x6f + key.strip_prefix('F')?.parse::<u32>().ok().filter(|n| (1..=24).contains(n))?,
    };
    (mods.0 != 0).then_some((mods, vk))
}

/// Applies what a setting changes outside the page. "" = startup.
pub fn apply_settings(changed: &str) {
    let (startup, lang, hotkey_on, hotkey) = app::read(|s| {
        let c = &s.settings;
        (c.startup, c.lang.clone(), c.hotkey_on, c.hotkey.clone())
    });
    i18n::set(&lang);
    let hwnd = app::hwnd();
    unsafe {
        let dark = BOOL::from(!light());
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY);
        let _ = UnregisterHotKey(Some(hwnd), PANIC);
        let (capture, panic) = app::read(|s| (s.settings.hide_capture, s.settings.panic_on));
        // Windows 10 2004 and later; older ones keep showing the window.
        let _ = SetWindowDisplayAffinity(hwnd, if capture { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
        if panic {
            let _ = RegisterHotKey(Some(hwnd), PANIC, MOD_ALT | MOD_NOREPEAT, u32::from(b'Q'));
        }
        if hotkey_on {
            if let Some((mods, vk)) = parse_hotkey(&hotkey) {
                // Another program may own it (or the C# app is running): not worth a dialog.
                let _ = RegisterHotKey(Some(hwnd), HOTKEY, mods | MOD_NOREPEAT, vk);
            }
        }
    }
    // Re-written on every start too, so a moved portable copy keeps starting with Windows.
    if changed == "Startup" || (changed.is_empty() && startup > 0) {
        set_startup(startup);
    }
    web::apply_theme();
    web::layout();
    repaint();
}

pub fn show(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(hwnd);
    }
}

fn logo_icon() -> HICON {
    unsafe { CreateIconFromResourceEx(LOGO, true, 0x30000, 0, 0, LR_DEFAULTSIZE).unwrap_or_default() }
}

fn put(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().take(n).chain(std::iter::once(0))) {
        *d = c;
    }
}

/// Adds, updates or removes the tray icon; `balloon` shows a notification.
fn tray(action: NOTIFY_ICON_MESSAGE, balloon: Option<(&str, &str)>) {
    // the unread count lives in the taskbar badge, not in the icon's name
    let tip = if app::dnd_active() {
        format!("LiteHub ({})", tr("Do not disturb"))
    } else {
        "LiteHub".into()
    };
    let mut n = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: app::hwnd(),
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: logo_icon(),
        ..Default::default()
    };
    put(&mut n.szTip, &tip);
    if let Some((title, body)) = balloon {
        n.uFlags |= NIF_INFO;
        put(&mut n.szInfoTitle, title);
        put(&mut n.szInfo, if body.is_empty() { " " } else { body });
    }
    unsafe {
        let _ = Shell_NotifyIconW(action, &n);
        let _ = DestroyIcon(n.hIcon);
    }
}

pub fn update_tray() {
    tray(NIM_MODIFY, None);
    taskbar_badge();
}

/// A red count on the taskbar button.
fn taskbar_badge() {
    let total: u32 = app::read(|s| {
        if !s.settings.badge_taskbar {
            return 0;
        }
        s.visible().iter().filter(|t| t.info.badge).map(|t| t.unread).sum()
    });
    unsafe {
        let Ok(bar) = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER) else { return };
        if bar.HrInit().is_err() {
            return;
        }
        let icon = if total > 0 { badge_icon(total).unwrap_or_default() } else { HICON::default() };
        let text = HSTRING::from(total.to_string());
        let _ = bar.SetOverlayIcon(app::hwnd(), icon, &text);
        if !icon.is_invalid() {
            let _ = DestroyIcon(icon);
        }
    }
}

unsafe fn badge_icon(n: u32) -> Option<HICON> {
    const S: i32 = 32;
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: S,
                biHeight: -S,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let color = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let old = SelectObject(dc, color.into());
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (S * S) as usize);
        let inside = |i: usize| {
            let (x, y) = (i as i32 % S - S / 2, i as i32 / S - S / 2);
            x * x + y * y < (S / 2) * (S / 2)
        };
        for (i, p) in pixels.iter_mut().enumerate() {
            *p = if inside(i) { 0x00d70015 } else { 0 };
        }
        let font = CreateFontW(-18, 0, 0, 0, 700, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"));
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00ffffff));
        let mut text: Vec<u16> = if n > 99 { "99+".into() } else { n.to_string() }.encode_utf16().collect();
        let mut area = RECT { left: 0, top: 0, right: S, bottom: S };
        DrawTextW(dc, &mut text, &mut area, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let _ = GdiFlush();
        // GDI leaves alpha at zero.
        for (i, p) in pixels.iter_mut().enumerate() {
            if inside(i) {
                *p |= 0xff00_0000;
            }
        }
        let mask = CreateBitmap(S, S, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmColor: color, hbmMask: mask, ..Default::default() }).ok();
        SelectObject(dc, old_font);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(color.into());
        let _ = DeleteDC(dc);
        icon
    }
}

/// Picks up link.txt and sends it to a WhatsApp account.
fn open_link() {
    let file = PATHS.data.join("link.txt");
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    if app::read(|s| s.locked) {
        return; // kept until the passcode is entered
    }
    let _ = std::fs::remove_file(&file);
    let Some(url) = links::normalize(&text) else { return };
    let (accounts, preferred): (Vec<String>, String) = app::read(|s| {
        let whatsapp = s.tabs.iter().filter(|t| {
            store::host(&t.info.url).ends_with("whatsapp.com") && !s.ws_locked(&t.info.workspace)
        });
        (whatsapp.map(|t| t.info.id.clone()).collect(), s.settings.link_acct.clone())
    });
    let target = if accounts.contains(&preferred) { Some(&preferred) } else if accounts.len() == 1 { accounts.first() } else { None };
    match target {
        Some(id) => web::navigate(id, &url),
        None if accounts.is_empty() => {
            message(&tr("Add a WhatsApp account first."), MB_ICONINFORMATION);
        }
        None => {
            app::write(|s| s.link = url);
            panel::show("whatsapp", "");
        }
    }
}

static FOUND: std::sync::Mutex<Option<(bool, Option<String>)>> = std::sync::Mutex::new(None);

/// Asks GitHub on a worker thread; the answer arrives as WM_UPDATE.
pub fn check_update(manual: bool) {
    let api = app::read(|s| s.settings.update_url.clone());
    let hwnd = app::hwnd().0 as usize;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    std::thread::spawn(move || {
        let latest = update::latest(&api, stamp);
        if let Ok(mut f) = FOUND.lock() {
            *f = Some((manual, latest));
        }
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_UPDATE, WPARAM(0), LPARAM(0)) };
    });
}

pub fn installed_dir() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    (dir.join("Uninstall.exe").exists() && !dir.join("portable.txt").exists()).then_some(dir)
}

fn update_answer() {
    let Some((manual, latest)) = FOUND.lock().ok().and_then(|mut f| f.take()) else { return };
    let note = match &latest {
        None => tr("Could not check for updates."),
        Some(v) if update::newer(v, env!("CARGO_PKG_VERSION")) => tr("Version {0} is available.").replace("{0}", v),
        Some(_) => tr("You have the latest version."),
    };
    app::write(|s| s.update_note = note.clone());
    panel::send_state("");
    let Some(v) = latest.filter(|v| update::newer(v, env!("CARGO_PKG_VERSION"))) else { return };
    let hwnd = app::hwnd();
    let asked = app::read(|s| s.offered == v);
    // Never pop up over the tray; ask next time the window is in use.
    if !manual && (asked || unsafe { !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() }) {
        return;
    }
    app::write(|s| s.offered = v.clone());
    let install = installed_dir();
    let question = if install.is_some() { "Update now?" } else { "Open the download page?" };
    if message(&format!("{note}
{}", tr(question)), MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    let Some(dir) = install else {
        web::open_external(&format!("{}/releases/latest", update::REPO));
        return;
    };
    // shortcut: the window waits while the setup downloads; move to a thread with progress if it is slow.
    let Some(setup) = update::fetch_setup(&v) else {
        message(&tr("The download failed or did not match its checksum."), MB_ICONERROR);
        return;
    };
    let args = format!("/S /RUN /NODESKTOP /D=\"{}\"", dir.display());
    if std::process::Command::new(setup).raw_arg(args).spawn().is_ok() {
        quit();
    }
}

/// Is the user looking at this account right now?
fn watching(id: &str) -> bool {
    let hwnd = app::hwnd();
    let front = unsafe { GetForegroundWindow() == hwnd && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
    front && !panel::is_open() && app::read(|s| s.active == id || s.split.iter().any(|x| x == id))
}

/// The unread count rose. If the page stays silent for 3 s, report it ourselves.
pub fn counted(id: &str, rose: u32) {
    let settled = STARTED.get().is_some_and(|t| t.elapsed() > Duration::from_secs(20));
    let noted = app::read(|s| s.tab(id).and_then(|t| t.noted)).is_some_and(|t| t.elapsed() < Duration::from_secs(8));
    if settled && !noted && !watching(id) {
        app::write(|s| {
            s.pending.retain(|p| p.0 != id);
            s.pending.push((id.into(), Instant::now() + Duration::from_secs(3), rose));
        });
    }
}

fn report_pending() {
    let due: Vec<(String, u32)> = app::write(|s| {
        let now = Instant::now();
        let due = s.pending.iter().filter(|p| p.1 <= now).map(|p| (p.0.clone(), p.2)).collect();
        s.pending.retain(|p| p.1 > now);
        due
    });
    for (id, n) in due {
        announce(&id, &tr("New messages"), &tr("{0} new").replace("{0}", &n.to_string()));
    }
}

/// A page sent a notification.
pub fn notify(id: &str, title: &str, body: &str) {
    app::write(|s| {
        s.pending.retain(|p| p.0 != id);
        if let Some(t) = s.tab_mut(id) {
            t.noted = Some(Instant::now());
        }
    });
    announce(id, title, body);
}

/// Into the inbox, and on screen unless something says not to.
fn announce(id: &str, title: &str, body: &str) {
    if !watching(id) {
        app::add_inbox(id, title, body);
        repaint();
    }
    if app::dnd_active() || app::quiet_now() {
        return;
    }
    let shown = app::read(|s| {
        let t = s.tab(id)?;
        let allowed = s.settings.notify && t.info.notify && !s.locked && !s.ws_locked(&t.info.workspace);
        allowed.then(|| (t.info.name.clone(), s.settings.hide_body || t.info.locked))
    });
    let Some((account, hide)) = shown else { return };
    NOTIFIED.set(id.into());
    let (title, body) = if hide {
        (account, tr("New message"))
    } else {
        (format!("{account}: {title}"), body.into())
    };
    tray(NIM_MODIFY, Some((&title, &body)));
}

fn idle_seconds() -> u32 {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut last).as_bool() {
            return 0;
        }
        windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(last.dwTime) / 1000
    }
}

/// A file to save the backup to, or one to restore from.
pub fn pick_file(save: bool) -> Option<std::path::PathBuf> {
    unsafe {
        let dialog: IFileDialog = if save {
            CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?
        } else {
            CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?
        };
        dialog.SetFileName(w!("LiteHub-backup.txt")).ok()?;
        dialog.Show(Some(app::hwnd())).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(Into::into)
    }
}

pub fn pick_folder() -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        dialog.Show(Some(app::hwnd())).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as _));
        text
    }
}

pub fn open_downloads() {
    let dir = app::read(|s| s.settings.download_dir.clone());
    let dir = if dir.is_empty() {
        std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Downloads")
    } else {
        dir.into()
    };
    // Only ever open a folder: a settings value must not be able to start a program.
    if dir.is_dir() {
        unsafe { ShellExecuteW(None, w!("explore"), &HSTRING::from(dir.as_os_str()), None, None, SW_SHOWNORMAL) };
    }
}

/// Shows a popup menu at the mouse and returns the chosen command (0 = none). "-" is a separator.
fn popup(items: &[(usize, String, bool)]) -> usize {
    unsafe {
        let hwnd = app::hwnd();
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for (id, label, checked) in items {
            let mut flags = if label == "-" { MF_SEPARATOR } else { MF_STRING };
            if *checked {
                flags |= MF_CHECKED;
            }
            let _ = AppendMenuW(menu, flags, *id, &HSTRING::from(label.replace('&', "&&")));
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd);
        let rtl = if i18n::rtl() { TPM_LAYOUTRTL } else { TRACK_POPUP_MENU_FLAGS(0) };
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | rtl, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    }
}

fn item(id: usize, label: &str) -> (usize, String, bool) {
    (id, tr(label), false)
}

fn account_menu(id: &str) {
    let split: Vec<String> = app::read(|s| s.split.clone());
    let mut items = vec![item(1, "Reload"), item(2, "Account settings")];
    if split.iter().any(|x| x == id) {
        items.push(item(5, "Close this pane"));
    } else if split.len() < 6 {
        items.push(item(4, "Open side by side"));
    }
    if !split.is_empty() {
        items.push(item(6, "Single view"));
    }
    items.extend([item(0, "-"), item(3, "Remove")]);
    match popup(&items) {
        4 => app::add_pane(id),
        5 => app::close_pane(id),
        6 => {
            app::write(|s| s.split.clear());
            app::refresh();
        }
        1 => web::reload(id),
        2 => panel::show("account", id),
        3 => app::remove_account(id),
        _ => {}
    }
}

fn workspace_menu() {
    let (current, names, protected) = app::read(|s| {
        (s.settings.workspace.clone(), s.workspaces(), s.settings.has_ws_pass(&s.settings.workspace))
    });
    let mut items = vec![(1, tr("All accounts"), current.is_empty())];
    items.extend(names.iter().enumerate().map(|(i, w)| (100 + i, w.clone(), *w == current)));
    items.push(item(0, "-"));
    items.push(item(2, "New..."));
    if !current.is_empty() {
        items.push(item(3, if protected { "Remove password" } else { "Set password" }));
    }
    match popup(&items) {
        1 => app::set_workspace(""),
        2 => panel::ask(panel::Ask::NewWorkspace { account: String::new() }),
        3 if protected => panel::ask(panel::Ask::RemoveWorkspacePass(current)),
        3 => panel::ask(panel::Ask::SetWorkspacePass(current)),
        c if c >= 100 => {
            if let Some(w) = names.get(c - 100) {
                app::set_workspace(w);
            }
        }
        _ => {}
    }
}

/// Ctrl+K, Ctrl+1..9, Ctrl+Tab. Returns true when handled.
pub fn shortcut(key: u32) -> bool {
    let ctrl = web::key_down(VK_CONTROL) && !web::key_down(VK_MENU);
    if key == VK_ESCAPE.0 as u32 && panel::is_open() {
        panel::close();
        return true;
    }
    if key == u32::from(b'X') && web::key_down(VK_MENU) && !web::key_down(VK_CONTROL) {
        web::toggle_blur();
        return true;
    }
    if !ctrl || app::read(|s| s.locked) {
        return false;
    }
    let ids: Vec<String> = app::read(|s| s.visible().iter().map(|t| t.info.id.clone()).collect());
    let active = app::read(|s| s.active.clone());
    let target = match key {
        0x4B => {
            panel::toggle("switcher");
            return true;
        }
        0x31..=0x39 => ids.get((key - 0x31) as usize),
        k if k == VK_TAB.0 as u32 && !ids.is_empty() => {
            let n = ids.len();
            let at = ids.iter().position(|i| *i == active).unwrap_or(0);
            ids.get(if web::key_down(VK_SHIFT) { (at + n - 1) % n } else { (at + 1) % n })
        }
        _ => return false,
    };
    if let Some(id) = target {
        app::activate(id);
    }
    true
}

fn scale(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

fn rail() -> f32 {
    if app::read(|s| s.settings.rail_wide) { 200.0 } else { 68.0 }
}

fn client_size() -> (f32, f32) {
    let hwnd = app::hwnd();
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    (r.right as f32 / scale(hwnd), r.bottom as f32 / scale(hwnd))
}

fn top_bar() -> bool {
    !app::read(|s| s.settings.left_nav)
}

/// Where accounts and pages go: below the top bar, or beside the side bar (on the right in Arabic).
pub fn content_rect() -> RECT {
    let hwnd = app::hwnd();
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    if top_bar() {
        r.top = ((BAR * scale(hwnd)) as i32).min(r.bottom);
        return r;
    }
    let w = (rail() * scale(hwnd)) as i32;
    if i18n::rtl() {
        r.right = (r.right - w).max(0);
    } else {
        r.left = w.min(r.right);
    }
    r
}

/// Split view cells in pixels: account, header, page. Empty outside split view.
pub fn panes() -> Vec<(String, RECT, RECT)> {
    let ids = app::read(|s| s.split.clone());
    if ids.len() < 2 {
        return Vec::new();
    }
    let area = content_rect();
    let n = ids.len() as i32;
    let cols = match n {
        1..=3 => n,
        4 => 2,
        _ => 3,
    };
    let rows = (n + cols - 1) / cols;
    let (w, h) = ((area.right - area.left) / cols, (area.bottom - area.top) / rows);
    let head = (HEADER * scale(app::hwnd())) as i32;
    ids.into_iter()
        .enumerate()
        .map(|(i, id)| {
            let i = i as i32;
            let col = if i18n::rtl() { cols - 1 - i % cols } else { i % cols };
            let (x, y) = (area.left + col * w, area.top + i / cols * h);
            let header = RECT { left: x + 1, top: y, right: x + w - 1, bottom: y + head };
            (id, header, RECT { left: x + 1, top: y + head, right: x + w - 1, bottom: y + h - 1 })
        })
        .collect()
}

/// A click on a pane header: focus it, or close it at its end.
fn click_header(x: i32, y: i32) {
    let close = (28.0 * scale(app::hwnd())) as i32;
    let found = panes().into_iter().find(|p| x >= p.1.left && x < p.1.right && y >= p.1.top && y < p.1.bottom);
    let Some((id, r, _)) = found else { return };
    let on_close = if i18n::rtl() { x < r.left + close } else { x >= r.right - close };
    if on_close {
        app::close_pane(&id);
    } else {
        app::activate(&id);
    }
}

pub fn repaint() {
    unsafe {
        let _ = InvalidateRect(Some(app::hwnd()), None, false);
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Hit {
    Logo,
    Account(usize), // index into the visible accounts
    Add,
    Inbox,
    Workspace,
    Settings,
}

/// Scrolls the bar so the account is on it (a newly added one is at the far end).
pub fn reveal(id: &str) {
    let (width, height) = client_size();
    let fits = rows(if top_bar() { width } else { height });
    if let Some(i) = app::read(|s| s.visible().iter().position(|t| t.info.id == id)) {
        SCROLL.set(SCROLL.get().clamp((i + 1).saturating_sub(fits), i));
    }
}

fn tile_top(row: usize) -> f32 {
    72.0 + row as f32 * STEP
}

/// Account rows that fit between the logo and the three buttons at the bottom.
fn rows(height: f32) -> usize {
    (((height - 72.0) / STEP) as usize).saturating_sub(4).max(1)
}

/// `y` within the rail; `count` visible accounts, `first` the scroll position.
fn hit(y: f32, height: f32, count: usize, first: usize) -> Option<Hit> {
    if y < 62.0 {
        return (y >= 10.0).then_some(Hit::Logo);
    }
    let row = ((y - 72.0) / STEP) as usize;
    if y < 72.0 || y - tile_top(row) >= TILE {
        return None;
    }
    let shown = count.saturating_sub(first).min(rows(height));
    match row.checked_sub(shown) {
        None => Some(Hit::Account(first + row)),
        Some(0) => Some(Hit::Add),
        Some(1) => Some(Hit::Inbox),
        Some(2) => Some(Hit::Workspace),
        Some(3) => Some(Hit::Settings),
        _ => None,
    }
}

fn hit_at(lp: LPARAM) -> Option<Hit> {
    let s = scale(app::hwnd());
    let (x, y) = ((lp.0 & 0xffff) as i16 as f32 / s, ((lp.0 >> 16) & 0xffff) as i16 as f32 / s);
    let (width, height) = client_size();
    let count = app::read(|s| s.visible().len());
    if top_bar() {
        let x = if i18n::rtl() { width - x } else { x };
        return (0.0..BAR).contains(&y).then(|| hit(x, width, count, SCROLL.get()))?;
    }
    let x = if i18n::rtl() { x - (width - rail()) } else { x };
    (0.0..rail()).contains(&x).then(|| hit(y, height, count, SCROLL.get()))?
}

/// Files dropped on an account tile go to its open chat.
unsafe fn drop_on_tile(drop: HDROP) {
    let mut at = POINT::default();
    let mut files = Vec::new();
    unsafe {
        let _ = DragQueryPoint(drop, &mut at);
        for i in 0..DragQueryFileW(drop, u32::MAX, None).min(30) {
            let mut path = [0u16; 1024];
            let n = DragQueryFileW(drop, i, Some(&mut path)) as usize;
            files.push(String::from_utf16_lossy(&path[..n]));
        }
        DragFinish(drop);
    }
    let lp = LPARAM((((at.y as u32 & 0xffff) << 16) | (at.x as u32 & 0xffff)) as isize);
    let Some(Hit::Account(i)) = hit_at(lp) else { return };
    let found = app::read(|s| s.visible().get(i).map(|t| (t.info.id.clone(), t.view.is_some() && !s.needs_passcode(t))));
    let Some((id, ready)) = found else { return };
    app::activate(&id);
    // A page that was not loaded has no chat open, so there is nothing to drop into yet.
    if ready && !files.is_empty() && web::drag_files(&id, &files) {
        unsafe { SetTimer(Some(app::hwnd()), TIMER_DROP, 400, None) };
    } else {
        message(&tr("Open a chat first."), MB_ICONINFORMATION);
    }
}

fn click(what: Hit, right: bool) {
    if app::read(|s| s.locked) {
        return;
    }
    match what {
        Hit::Logo => panel::toggle("switcher"),
        Hit::Add => panel::toggle("add"),
        Hit::Inbox => panel::toggle("inbox"),
        Hit::Workspace => workspace_menu(),
        Hit::Settings => panel::toggle("general"),
        Hit::Account(i) => {
            let found = app::read(|s| s.visible().get(i).map(|t| (t.info.id.clone(), s.active == t.info.id)));
            let Some((id, active)) = found else { return };
            if right || (active && !panel::is_open()) {
                account_menu(&id);
            } else {
                app::activate(&id);
            }
        }
    }
}

fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
    let c = |s: u32| ((hex >> s) & 0xff) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: r, radiusY: r }
}

unsafe fn bitmap(wic: &IWICImagingFactory, target: &ID2D1HwndRenderTarget, png: &[u8], px: u32) -> Result<ID2D1Bitmap> {
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?;
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&decoder.GetFrame(0)?, px, px, WICBitmapInterpolationModeHighQualityCubic)?;
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            &scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        target.CreateBitmapFromWicBitmap(&converter, None)
    }
}

/// The bundled icon for a site, loaded once.
unsafe fn icon(p: &mut Paint, url: &str) -> Option<ID2D1Bitmap> {
    let host = icons::key(url)?;
    let px = (ICON * scale(app::hwnd())).round() as u32;
    let key = format!("{host}@{px}");
    if let Some(cached) = p.icons.get(&key) {
        return cached.clone();
    }
    let png = icons::find(&host).and_then(|f| std::fs::read(f).ok());
    let loaded = png.and_then(|b| unsafe { bitmap(&p.wic, &p.target, &b, px).ok() });
    p.icons.insert(key, loaded.clone());
    loaded
}

unsafe fn create_paint(hwnd: HWND) -> Result<Paint> {
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let target = d2d.CreateHwndRenderTarget(
            &D2D1_RENDER_TARGET_PROPERTIES::default(),
            &D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, ..Default::default() },
        )?;
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = |size: f32, centered: bool| -> Result<IDWriteTextFormat> {
            let f = dw.CreateTextFormat(
                w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"),
            )?;
            f.SetTextAlignment(if centered { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING })?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(f)
        };
        Ok(Paint {
            letter: format(18.0, true)?,
            small: format(11.0, true)?,
            name: format(13.0, false)?,
            hint: format(20.0, true)?,
            symbol: {
                let f = dw.CreateTextFormat(
                    w!("Segoe MDL2 Assets"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL, 17.0, w!("en-us"),
                )?;
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f
            },
            wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
            icons: HashMap::new(),
            target,
        })
    }
}

struct Row {
    info: store::Account,
    unread: u32,
    active: bool,
    loaded: bool,
}

/// Side or top bar: logo, accounts, add, workspace, settings. Coordinates are 96-dpi units.
unsafe fn draw(hwnd: HWND, p: &mut Paint) -> Result<()> {
    let unseen = app::read(|s| s.inbox.iter().filter(|e| !e.read).count());
    let (list, badge_list, ws): (Vec<Row>, bool, String) = app::read(|s| {
        let list: Vec<Row> = s.visible().iter().map(|t| Row {
            info: t.info.clone(),
            unread: t.unread,
            active: t.info.id == s.active,
            loaded: t.view.is_some(),
        }).collect();
        (list, s.settings.badge_list, s.settings.workspace.clone())
    });
    unsafe {
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r)?;
        p.target.Resize(&D2D_SIZE_U { width: r.right as u32, height: r.bottom as u32 })?;
        let s = scale(hwnd);
        p.target.SetDpi(96.0 * s, 96.0 * s);
        let icons: Vec<Option<ID2D1Bitmap>> =
            list.iter().map(|a| if a.info.letter_thumb { None } else { icon(p, &a.info.url) }).collect();
        let (width, height) = (r.right as f32 / s, r.bottom as f32 / s);
        let top = top_bar();
        let rail = rail();
        let wide = !top && rail > 100.0;
        let panes = panes();
        let rtl = i18n::rtl();
        // Names hug their icon: the far edge of the label box in Arabic.
        p.name.SetTextAlignment(if rtl { DWRITE_TEXT_ALIGNMENT_TRAILING } else { DWRITE_TEXT_ALIGNMENT_LEADING })?;
        let extent = if top { width } else { rail };
        let left = if rtl { width - extent } else { 0.0 };
        // x from the bar's start edge (mirrored in Arabic) for a box `w` wide.
        let at = |x: f32, w: f32| if rtl { left + extent - x - w } else { x };
        // The corner of a tile: rows run down the side bar or along the top one.
        let origin = |row: usize| if top { (tile_top(row), 4.0) } else { (12.0, tile_top(row)) };
        let length = if top { width } else { height };
        let lit = light();
        let (bar, tile_bg, text_color, page) = if lit { (0xe9e9ee, 0xffffff, 0x000000, 0xf2f2f7) } else { (0x121214, 0x2c2c2e, 0xffffff, 0x000000) };

        let t = &p.target;
        t.BeginDraw();
        t.Clear(Some(&rgb(page, 1.0)));
        let brush = t.CreateSolidColorBrush(&rgb(bar, 1.0), None)?;
        t.FillRectangle(&rect(left, 0.0, extent, if top { BAR } else { height }), &brush);
        if app::read(|s| s.settings.colorful) {
            if let Some(a) = list.iter().find(|a| a.active) {
                brush.SetColor(&rgb(a.info.color(), if lit { 0.3 } else { 0.22 }));
                t.FillRectangle(&rect(left, 0.0, extent, if top { BAR } else { height }), &brush);
            }
        }
        let fill = |x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32, alpha: f32| {
            brush.SetColor(&rgb(color, alpha));
            t.FillRoundedRectangle(&rounded(x, y, w, h, radius), &brush);
        };
        let outline = |x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32| {
            brush.SetColor(&rgb(color, 1.0));
            t.DrawRoundedRectangle(&rounded(x, y, w, h, radius), &brush, 2.5, None);
        };
        let text = |s: &str, f: &IDWriteTextFormat, area: D2D_RECT_F, color: u32| {
            brush.SetColor(&rgb(color, 1.0));
            let wide: Vec<u16> = s.encode_utf16().collect();
            t.DrawText(&wide, f, &area, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        };

        let (logo_x, logo_y) = (at(if top { 12.0 } else { 14.0 }, 40.0), if top { 6.0 } else { 14.0 });
        let stops = t.CreateGradientStopCollection(
            &[
                D2D1_GRADIENT_STOP { position: 0.0, color: rgb(0x5b5be6, 1.0) },
                D2D1_GRADIENT_STOP { position: 1.0, color: rgb(0xa855f7, 1.0) },
            ],
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        )?;
        let gradient = t.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { X: logo_x, Y: logo_y },
                endPoint: Vector2 { X: logo_x + 40.0, Y: logo_y + 40.0 },
            },
            None,
            &stops,
        )?;
        t.FillRoundedRectangle(&rounded(logo_x, logo_y, 40.0, 40.0, 10.0), &gradient);
        for (x, y, w, h, a) in [(8.5, 23.0, 14.0, 22.0, 1.0), (25.0, 23.0, 7.0, 9.5, 0.75), (25.0, 35.5, 7.0, 9.5, 0.45)] {
            fill(logo_x + x, logo_y + y - 14.0, w, h, 3.0, 0xffffff, a);
        }
        if wide {
            text("LiteHub", &p.name, rect(at(64.0, rail - 72.0), 14.0, rail - 72.0, 40.0), text_color);
        }

        let first = SCROLL.get().min(list.len().saturating_sub(rows(length)));
        SCROLL.set(first);
        let shown = list.len().saturating_sub(first).min(rows(length));
        let label = |y: f32, s: &str| {
            if wide {
                text(s, &p.name, rect(at(64.0, rail - 72.0), y, rail - 72.0, TILE), text_color);
            }
        };
        for (row, (a, icon)) in list.iter().zip(&icons).skip(first).take(shown).enumerate() {
            let (ox, y) = origin(row);
            let x = at(ox, TILE);
            if a.active {
                let color = a.info.color();
                fill(x, y, TILE, TILE, 13.0, tile_bg, 1.0);
                fill(x, y, TILE, TILE, 13.0, color, 0.4);
                if top {
                    fill(x + 10.0, BAR - 3.0, TILE - 20.0, 3.0, 1.5, color, 1.0);
                } else {
                    fill(at(0.0, 4.0), y + 10.0, 4.0, TILE - 20.0, 2.0, color, 1.0);
                }
            } else {
                fill(x, y, TILE, TILE, 13.0, tile_bg, 1.0);
            }
            match icon {
                Some(b) => t.DrawBitmap(b, Some(&rect(x + 7.0, y + 7.0, ICON, ICON)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                None => {
                    fill(x + 7.0, y + 7.0, 30.0, 30.0, 8.0, a.info.color(), 1.0);
                    let first: String = a.info.name.chars().take(1).flat_map(char::to_uppercase).collect();
                    text(&first, &p.letter, rect(x, y, TILE, TILE), 0xffffff);
                }
            }
            let host = store::host(&a.info.url);
            if a.info.accent != 0 || list.iter().filter(|o| store::host(&o.info.url) == host).count() > 1 {
                outline(x + 1.0, y + 1.0, TILE - 2.0, TILE - 2.0, 12.0, a.info.color());
            }
            if a.loaded {
                fill(at(ox + 36.0, 8.0), y + TILE - 8.0, 8.0, 8.0, 4.0, 0x34c759, 1.0);
            }
            if a.unread > 0 && badge_list && a.info.badge {
                let (bx, y) = (at(ox + 28.0, 24.0), (y - 5.0).max(0.0));
                fill(bx, y, 24.0, 17.0, 8.5, 0xd70015, 1.0);
                let n = if a.unread > 99 { "99+".into() } else { a.unread.to_string() };
                text(&n, &p.small, rect(bx, y, 24.0, 17.0), 0xffffff);
            }
            label(y, &a.info.name);
        }

        let ws_letter: String = ws.chars().take(1).flat_map(char::to_uppercase).collect();
        let ws_name = if ws.is_empty() { tr("All accounts") } else { ws };
        let lettered = !ws_letter.is_empty();
        let ws_glyph = if lettered { ws_letter } else { "\u{e8fd}".into() };
        for (n, glyph, name) in [(0, "\u{e710}", tr("Add account")), (1, "\u{e715}", tr("Inbox")), (2, ws_glyph.as_str(), ws_name), (3, "\u{e713}", tr("Settings"))] {
            let (ox, y) = origin(shown + n);
            fill(at(ox, TILE), y, TILE, TILE, 13.0, tile_bg, 1.0);
            let font = if n == 2 && lettered { &p.hint } else { &p.symbol };
            text(glyph, font, rect(at(ox, TILE), y, TILE, TILE), text_color);
            label(y, &name);
        }
        if unseen > 0 {
            let (ox, y) = origin(shown + 1);
            let (bx, y) = (at(ox + 28.0, 24.0), (y - 5.0).max(0.0));
            fill(bx, y, 24.0, 17.0, 8.5, 0xd70015, 1.0);
            let n = if unseen > 99 { "99+".into() } else { unseen.to_string() };
            text(&n, &p.small, rect(bx, y, 24.0, 17.0), 0xffffff);
        }
        let active = app::read(|s| s.active.clone());
        for (id, header, _) in &panes {
            let Some(a) = list.iter().find(|a| a.info.id == *id) else { continue };
            let (x, y) = (header.left as f32 / s, header.top as f32 / s);
            let w = (header.right - header.left) as f32 / s;
            let focused = *id == active;
            fill(x, y, w, HEADER, 0.0, if focused { 0x6d5ef6 } else { bar }, 1.0);
            let color = if focused { 0xffffff } else { text_color };
            let name = if a.unread > 0 { format!("{} ({})", a.info.name, a.unread) } else { a.info.name.clone() };
            let start = if rtl { x + 28.0 } else { x + 8.0 };
            text(&name, &p.name, rect(start, y, (w - 36.0).max(0.0), HEADER), color);
            let cross = if rtl { x } else { x + w - 28.0 };
            text("\u{2715}", &p.small, rect(cross, y, 28.0, HEADER), color);
        }
        t.EndDraw(None, None)
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                PAINT.with_borrow_mut(|p| {
                    if p.is_none() {
                        *p = create_paint(hwnd)
                            .inspect(|_| app::log("paint: ready"))
                            .inspect_err(|e| app::log(format_args!("paint: setup failed {e}")))
                            .ok();
                    }
                    // A lost device makes draw fail: drop the target so the next paint rebuilds it.
                    if let Some(Err(e)) = p.as_mut().map(|x| draw(hwnd, x)) {
                        app::log(format_args!("paint: draw failed {e}"));
                        *p = None;
                    }
                });
                let _ = EndPaint(hwnd, &ps);
            }
            WM_SIZE => {
                web::layout();
                repaint();
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                if let Some(what) = hit_at(lp) {
                    click(what, msg == WM_RBUTTONUP);
                } else if msg == WM_LBUTTONUP && !panel::is_open() {
                    click_header((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32);
                }
            }
            WM_DROPFILES => drop_on_tile(HDROP(wp.0 as *mut _)),
            WM_TIMER if wp.0 == TIMER_DROP => {
                let _ = KillTimer(Some(hwnd), TIMER_DROP);
                web::drop_files();
            }
            WM_MOUSEWHEEL => {
                let up = ((wp.0 >> 16) & 0xffff) as i16 > 0;
                SCROLL.set(if up { SCROLL.get().saturating_sub(1) } else { SCROLL.get() + 1 });
                repaint();
            }
            WM_KEYDOWN => {
                shortcut(wp.0 as u32);
            }
            // Alt+X arrives as a system key; anything else must keep its default (Alt+F4).
            WM_SYSKEYDOWN if wp.0 == usize::from(b'X') && shortcut(wp.0 as u32) => {}
            WM_HOTKEY if wp.0 as i32 == PANIC => {
                save_state(hwnd);
                let _ = ShowWindow(hwnd, SW_HIDE);
                app::lock();
                web::layout();
            }
            WM_HOTKEY if wp.0 as i32 == HOTKEY => {
                if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() && GetForegroundWindow() == hwnd {
                    save_state(hwnd);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    show(hwnd);
                }
                web::layout();
            }
            WM_TIMER if wp.0 == TIMER_KEEP_ALIVE => {
                let next = app::read(|s| {
                    s.tabs
                        .iter()
                        .find(|t| {
                            t.info.keep_alive && !s.needs_passcode(t) && !s.ws_locked(&t.info.workspace)
                                && t.view.is_none() && !t.opening
                        })
                        .map(|t| t.info.id.clone())
                });
                match next {
                    Some(id) => web::open_view(id),
                    None => {
                        let _ = KillTimer(Some(hwnd), TIMER_KEEP_ALIVE);
                    }
                }
            }
            WM_TIMER if wp.0 == TIMER_PENDING => report_pending(),
            WM_TIMER if wp.0 == TIMER_UPDATE => {
                // 30 s after start, then every 6 hours.
                SetTimer(Some(hwnd), TIMER_UPDATE, 6 * 3600 * 1000, None);
                if app::read(|s| s.settings.auto_update) {
                    check_update(false);
                }
            }
            WM_UPDATE => update_answer(),
            WM_ICON => {
                PAINT.with_borrow_mut(|p| {
                    if let Some(p) = p {
                        p.icons.clear();
                    }
                });
                repaint();
                panel::send_state("");
            }
            // Sent by a second launch once its ShowWindow has returned. Laying out on WM_SHOWWINDOW
            // ran before the window counted as visible and left the page hidden (blank).
            m if m != 0 && m == OPEN_LINK.get() => {
                app::log("opened again by a second start");
                web::layout();
                open_link();
            }
            WM_TIMER if wp.0 == TIMER_SWEEP => {
                let minutes = app::read(|s| s.settings.auto_lock);
                if minutes > 0 && idle_seconds() >= u32::from(minutes) * 60 {
                    app::lock();
                }
                web::sweep();
                web::enforce_memory_cap();
                update_tray();
            }
            WM_TRAY => match lp.0 as u32 {
                WM_LBUTTONUP => {
                    show(hwnd);
                    web::layout();
                }
                NIN_BALLOONUSERCLICK => {
                    show(hwnd);
                    let id = NOTIFIED.with_borrow(|s| s.clone());
                    app::activate(&id);
                }
                WM_RBUTTONUP => {
                    let dnd = app::dnd_active();
                    let dnd_label = if dnd { "Do not disturb: Off" } else { "Do not disturb: 1 hour" };
                    match popup(&[item(1, "Open LiteHub"), item(4, "Inbox"), item(2, dnd_label), item(0, "-"), item(3, "Exit")]) {
                        4 => {
                            show(hwnd);
                            panel::show("inbox", "");
                        }
                        1 => {
                            show(hwnd);
                            web::layout();
                        }
                        2 => {
                            app::set_dnd(if dnd { "0" } else { "60" });
                            update_tray();
                        }
                        3 => quit(),
                        _ => {}
                    }
                }
                _ => {}
            },
            // Closing hides to the tray so notifications keep arriving, unless the setting says to quit.
            WM_CLOSE => {
                save_state(hwnd);
                if app::read(|s| s.settings.close_to_tray) {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    web::layout();
                } else {
                    let _ = DestroyWindow(hwnd);
                }
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lp.0 as *mut MINMAXINFO);
                let s = scale(hwnd);
                info.ptMinTrackSize = POINT { x: (700.0 * s) as i32, y: (450.0 * s) as i32 };
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_hits() {
        assert_eq!(hit(20.0, 800.0, 2, 0), Some(Hit::Logo));
        assert_eq!(hit(80.0, 800.0, 2, 0), Some(Hit::Account(0)));
        assert_eq!(hit(tile_top(2) + 5.0, 800.0, 2, 0), Some(Hit::Add));
        assert_eq!(hit(tile_top(5) + 5.0, 800.0, 2, 0), Some(Hit::Settings));
        assert_eq!(hit(tile_top(6) + 5.0, 800.0, 2, 0), None);
        // More accounts than fit: the buttons stay reachable and scrolling shifts the index.
        let fit = rows(450.0);
        assert_eq!(hit(tile_top(0) + 5.0, 450.0, 30, 3), Some(Hit::Account(3)));
        assert_eq!(hit(tile_top(fit) + 5.0, 450.0, 30, 3), Some(Hit::Add));
    }

    #[test]
    fn hotkeys() {
        assert_eq!(parse_hotkey("Alt+E"), Some((MOD_ALT, 'E' as u32)));
        assert_eq!(parse_hotkey("Ctrl+Shift+F5"), Some((MOD_CONTROL | MOD_SHIFT, 0x74)));
        assert_eq!(parse_hotkey("E"), None);
    }
}
