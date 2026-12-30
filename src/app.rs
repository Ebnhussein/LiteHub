//! Application state and the actions on it.
//! Rule: never hold the state borrow across a COM or Win32 call; they pump messages and re-enter.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller;
use windows::Win32::{Foundation::*, System::SystemInformation::GetLocalTime, System::Time::SystemTimeToFileTime};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::i18n::tr;
use crate::inbox::{self, Entry};
use crate::settings::Settings;
use crate::store::{self, Account, Paths};
use crate::{panel, shell, web};

pub static PATHS: LazyLock<Paths> = LazyLock::new(Paths::find);

/// Diagnostics in logs\litehub.log. Never pass names, addresses, titles or anything typed.
pub fn log(line: impl std::fmt::Display) {
    append_log(&PATHS.data.join("logs"), line);
}

fn append_log(dir: &std::path::Path, line: impl std::fmt::Display) {
    use std::io::Write;
    let file = dir.join("litehub.log");
    let _ = std::fs::create_dir_all(dir);
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > 200_000) {
        let _ = std::fs::rename(&file, dir.join("litehub.old.log"));
    }
    let t = unsafe { GetLocalTime() };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(
            f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {line}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, std::process::id()
        );
    }
}

pub struct Tab {
    pub info: Account,
    pub view: Option<ICoreWebView2Controller>,
    pub opening: bool,
    pub unread: u32,
    pub used: Instant,
    pub next_url: String,
    /// When the page last raised a real notification.
    pub noted: Option<Instant>,
}

impl Tab {
    pub fn new(info: Account) -> Self {
        Tab { info, view: None, opening: false, unread: 0, used: Instant::now(), noted: None, next_url: String::new() }
    }
}

#[derive(Default)]
pub struct State {
    pub settings: Settings,
    pub tabs: Vec<Tab>,
    pub active: String,
    pub unlocked_accounts: HashSet<String>,
    pub unlocked_ws: HashSet<String>,
    /// The launch passcode has not been entered yet.
    pub locked: bool,
    pub inbox: Vec<Entry>,
    /// Unread counts that rose without a notification: account, when to report, how many.
    pub pending: Vec<(String, Instant, u32)>,
    /// Result of the last update check, shown on the About page.
    pub update_note: String,
    /// The version already offered this run.
    pub offered: String,
    /// A WhatsApp address waiting for the user to pick an account.
    pub link: String,
    /// Accounts shown side by side; empty or two and more. Not saved.
    pub split: Vec<String>,
    /// Files waiting for their second drag event: account and parameters.
    pub drop: Option<(String, String)>,
    /// Blur switched off with Alt+X until pressed again.
    pub blur_off: bool,
    /// The last removed account whose login was kept, and where it was.
    pub removed: Option<(usize, Account)>,
}

impl State {
    pub fn tab(&self, id: &str) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.info.id == id)
    }

    pub fn tab_mut(&mut self, id: &str) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.info.id == id)
    }

    pub fn ws_locked(&self, ws: &str) -> bool {
        !ws.is_empty() && self.settings.has_ws_pass(ws) && !self.unlocked_ws.contains(ws)
    }

    /// Accounts of the current workspace; "All" leaves out protected ones that are still locked.
    pub fn visible(&self) -> Vec<&Tab> {
        let ws = &self.settings.workspace;
        self.tabs
            .iter()
            .filter(|_| !self.locked)
            .filter(|t| if ws.is_empty() { !self.ws_locked(&t.info.workspace) } else { t.info.workspace == *ws })
            .collect()
    }

    pub fn needs_passcode(&self, t: &Tab) -> bool {
        t.info.locked && self.settings.has_pass() && !self.unlocked_accounts.contains(&t.info.id)
    }

    /// What must be typed before this account may be shown.
    pub fn gate(&self, t: &Tab) -> Option<panel::Ask> {
        if self.ws_locked(&t.info.workspace) {
            Some(panel::Ask::EnterWorkspace(t.info.workspace.clone()))
        } else {
            self.needs_passcode(t).then(|| panel::Ask::UnlockAccount(t.info.id.clone()))
        }
    }

    pub fn workspaces(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let current = [&self.settings.workspace];
        for w in self.tabs.iter().map(|t| &t.info.workspace).chain(current) {
            if !w.is_empty() && !out.contains(w) {
                out.push(w.clone());
            }
        }
        out
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static MAIN: Cell<HWND> = Cell::new(HWND::default());
}

pub fn read<R>(f: impl FnOnce(&State) -> R) -> R {
    STATE.with_borrow(f)
}

pub fn write<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

pub fn hwnd() -> HWND {
    MAIN.get()
}

pub fn set_hwnd(h: HWND) {
    MAIN.set(h);
}

/// .NET ticks in local time, the format of DndUntil.
pub fn now_ticks() -> i64 {
    let mut ft = FILETIME::default();
    let ok = unsafe { SystemTimeToFileTime(&GetLocalTime(), &mut ft) };
    if ok.is_err() {
        return 0;
    }
    (((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64) + 504_911_232_000_000_000
}

const TICKS_PER_MINUTE: i64 = 600_000_000;

pub fn dnd_active() -> bool {
    read(|s| now_ticks() < s.settings.dnd_until)
}

/// Minutes from now, or "tomorrow" for the next 08:00.
pub fn set_dnd(value: &str) {
    let now = now_ticks();
    let until = match value {
        "tomorrow" => {
            let day = 24 * 60 * TICKS_PER_MINUTE;
            let eight = now - now % day + 8 * 60 * TICKS_PER_MINUTE;
            if now < eight { eight } else { eight + day }
        }
        v => match v.parse::<i64>() {
            Ok(m) if m > 0 => now + m.min(10_000) * TICKS_PER_MINUTE,
            _ => 0,
        },
    };
    write(|s| s.settings.dnd_until = until);
    save_settings();
}

pub fn quiet_now() -> bool {
    let hour = unsafe { GetLocalTime() }.wHour as u8;
    read(|s| s.settings.quiet_at(hour))
}

/// Asks for the passcode again. Accounts keep running behind the lock.
pub fn lock() {
    let go = write(|s| {
        if s.locked || !s.settings.has_pass() {
            return false;
        }
        s.locked = true;
        s.unlocked_accounts.clear();
        s.unlocked_ws.clear();
        s.split.clear();
        s.removed = None;
        if s.settings.has_ws_pass(&s.settings.workspace) {
            s.settings.workspace.clear();
            s.active.clear();
        }
        true
    });
    if go {
        panel::ask(panel::Ask::Relock);
        refresh();
    }
}

pub fn save_accounts() {
    let list: Vec<Account> = read(|s| s.tabs.iter().map(|t| t.info.clone()).collect());
    if let Err(e) = store::write_atomic(&PATHS.apps(), &store::format_apps(&list)) {
        shell::message(&format!("{}\n{e}", tr("Could not save your accounts.")), MB_ICONERROR);
    }
}

pub fn save_settings() {
    let text = read(|s| s.settings.format());
    if let Err(e) = store::write_atomic(&PATHS.data.join("settings.txt"), &text) {
        shell::message(&format!("{}\n{e}", tr("Could not save your settings.")), MB_ICONERROR);
    }
}

pub fn save_inbox() {
    let file = PATHS.data.join("inbox.txt");
    let (keep, text) = read(|s| (s.settings.keep_inbox, inbox::format(&s.inbox)));
    if keep {
        let _ = store::write_atomic(&file, &text);
    } else {
        let _ = std::fs::remove_file(file);
    }
}

pub fn add_inbox(account: &str, title: &str, body: &str) {
    // A locked account's messages are not listed or written to disk.
    let private = read(|s| {
        s.tab(account).is_some_and(|t| t.info.locked || s.settings.has_ws_pass(&t.info.workspace))
    });
    let (title, body) = if private { (String::new(), tr("New message")) } else { (title.to_string(), body.to_string()) };
    let e = Entry { ticks: now_ticks(), read: false, account: account.into(), title, body };
    write(|s| {
        s.inbox.insert(0, e);
        s.inbox.truncate(inbox::MAX);
    });
    save_inbox();
    panel::send_state("");
}

/// Opening an account removes its entries: they have been seen.
pub fn forget(account: &str) {
    let removed = write(|s| {
        s.pending.retain(|p| p.0 != account);
        let n = s.inbox.len();
        s.inbox.retain(|e| e.account != account);
        n != s.inbox.len()
    });
    if removed {
        save_inbox();
    }
}

/// Adds a pane: `id`, or the next best account when `id` is already on screen.
pub fn add_pane(id: &str) {
    let ids = write(|s| {
        if s.split.is_empty() && !s.active.is_empty() {
            s.split.push(s.active.clone());
        }
        let free = |x: &str| !s.split.iter().any(|p| p == x);
        let next = if free(id) {
            s.tab(id).filter(|t| s.gate(t).is_none()).map(|t| t.info.id.clone())
        } else {
            let mut left: Vec<&Tab> = s.visible().into_iter().filter(|t| free(&t.info.id) && s.gate(t).is_none()).collect();
            left.sort_by_key(|t| t.view.is_none());
            left.first().map(|t| t.info.id.clone())
        };
        if let Some(next) = next {
            if s.split.len() < 6 {
                s.split.push(next.clone());
                s.active = next;
            }
        }
        if s.split.len() < 2 {
            s.split.clear();
        }
        s.split.clone()
    });
    panel::close();
    for id in &ids {
        web::open_view(id.clone());
        forget(id);
    }
    refresh();
}

pub fn close_pane(id: &str) {
    write(|s| {
        s.split.retain(|x| x != id);
        if s.active == id {
            if let Some(first) = s.split.first() {
                s.active = first.clone();
            }
        }
        if s.split.len() < 2 {
            s.split.clear();
        }
    });
    refresh();
}

/// Redraws everything that depends on state.
pub fn refresh() {
    web::layout();
    shell::repaint();
    shell::update_tray();
    panel::send_state("");
}

/// Shows an account, asking for its passcode first when it is locked.
pub fn activate(id: &str) {
    if read(|s| s.locked) {
        return;
    }
    let found = read(|s| s.tab(id).map(|t| s.gate(t)));
    match found {
        None => {}
        Some(Some(ask)) => panel::ask(ask),
        Some(None) => {
            write(|s| {
                let previous = s.active.clone();
                if let Some(t) = s.tab_mut(&previous) {
                    t.used = Instant::now();
                }
                // In split view another account takes the focused pane.
                if !s.split.is_empty() && !s.split.iter().any(|x| x == id) {
                    let at = s.split.iter().position(|x| *x == previous).unwrap_or(s.split.len() - 1);
                    s.split[at] = id.into();
                }
                s.active = id.into();
            });
            panel::close();
            web::open_view(id.into());
            shell::reveal(id);
            forget(id);
            refresh();
            web::focus(id);
        }
    }
}

/// Shows the first visible account, or the add screen when there is none.
pub fn activate_first() {
    let first = read(|s| {
        let v = s.visible();
        v.iter().find(|t| t.info.id == s.active).or(v.iter().find(|t| !s.needs_passcode(t))).map(|t| t.info.id.clone())
    });
    match first {
        Some(id) => activate(&id),
        None => {
            write(|s| s.active.clear());
            refresh();
        }
    }
}

pub fn set_workspace(name: &str) {
    if read(|s| s.locked) {
        return;
    }
    write(|s| s.split.clear());
    if read(|s| s.ws_locked(name)) {
        return panel::ask(panel::Ask::EnterWorkspace(name.into()));
    }
    write(|s| {
        // Leaving a protected workspace locks it again.
        let left = s.settings.workspace.clone();
        if left != name {
            s.unlocked_ws.remove(&left);
        }
        s.settings.workspace = name.into();
        s.active.clear();
    });
    save_settings();
    panel::close();
    activate_first();
}

pub fn add_account(name: &str, url: &str, keep_alive: bool, external_links: bool, accent: u32) -> bool {
    let name = store::clean(name);
    if name.is_empty() || store::host(url).is_empty() || url.contains(['|', ' ', '\r', '\n']) {
        return false;
    }
    let id = write(|s| {
        let mut unique = name.clone();
        let mut n = 1;
        while s.tabs.iter().any(|t| t.info.name == unique) {
            n += 1;
            unique = format!("{name} {n}");
        }
        let list: Vec<Account> = s.tabs.iter().map(|t| t.info.clone()).collect();
        let mut a = Account::new(&unique, url, store::new_id(&unique, &list));
        (a.keep_alive, a.external_links, a.accent) = (keep_alive, external_links, accent);
        a.workspace = s.settings.workspace.clone();
        let id = a.id.clone();
        s.tabs.push(Tab::new(a));
        id
    });
    save_accounts();
    shell::fetch_icons();
    activate(&id);
    true
}

pub fn remove_account(id: &str) {
    let Some((name, gate)) = read(|s| s.tab(id).map(|t| (t.info.name.clone(), s.gate(t)))) else { return };
    // Otherwise removing and adding it again would open its saved login without the passcode.
    if let Some(ask) = gate {
        return panel::ask(ask);
    }
    let ask = format!("{}\n{}", tr("Remove {0}?").replace("{0}", &name), tr("Also delete its saved login and data from this PC?"));
    let answer = shell::message(&ask, MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON3);
    if answer != IDYES && answer != IDNO {
        return;
    }
    let removed = write(|s| {
        let i = s.tabs.iter().position(|t| t.info.id == id)?;
        let tab = s.tabs.remove(i);
        // Deleted data cannot come back, so only a kept login can be undone.
        s.removed = (answer == IDNO).then(|| (i, tab.info.clone()));
        Some(tab)
    });
    let Some(tab) = removed else { return };
    save_accounts();
    close_pane(id);
    forget(id);
    web::destroy(tab.view, id, answer == IDYES);
    if read(|s| s.active == id) {
        write(|s| s.active.clear());
        activate_first();
    }
    panel::show("accounts", "");
    refresh();
}

pub fn undo_remove() {
    let back = write(|s| {
        let (at, info) = s.removed.take()?;
        if s.tabs.iter().any(|t| t.info.id.eq_ignore_ascii_case(&info.id) || t.info.name == info.name) {
            return None;
        }
        s.tabs.insert(at.min(s.tabs.len()), Tab::new(info));
        Some(())
    });
    if back.is_some() {
        save_accounts();
        refresh();
    }
}

pub fn move_account(id: &str, by: i32) {
    write(|s| {
        if let Some(i) = s.tabs.iter().position(|t| t.info.id == id) {
            let j = (i as i32).saturating_add(by).clamp(0, s.tabs.len() as i32 - 1);
            let tab = s.tabs.remove(i);
            s.tabs.insert(j as usize, tab);
        }
    });
    save_accounts();
    refresh();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_appends_and_rotates() {
        let dir = std::env::temp_dir().join(format!("litehub-log-{}", std::process::id()));
        append_log(&dir, "one");
        append_log(&dir, "x".repeat(200_001));
        append_log(&dir, "two");
        assert!(std::fs::read_to_string(dir.join("litehub.log")).unwrap().ends_with("two\n"));
        assert!(std::fs::read_to_string(dir.join("litehub.old.log")).unwrap().contains("] one\n"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn locked_accounts_ask_first() {
        let mut s = State::default();
        let mut a = Account::new("A", "https://a.example", "a".into());
        (a.locked, a.workspace) = (true, "Work".into());
        s.tabs.push(Tab::new(a));
        assert!(s.gate(&s.tabs[0]).is_none()); // no passcode or password set yet
        assert!(s.settings.set_passcode("1") && s.settings.set_ws_pass("Work", "2"));
        assert!(matches!(s.gate(&s.tabs[0]), Some(panel::Ask::EnterWorkspace(_))));
        s.unlocked_ws.insert("Work".into());
        assert!(matches!(s.gate(&s.tabs[0]), Some(panel::Ask::UnlockAccount(_))));
        s.unlocked_accounts.insert("a".into());
        assert!(s.gate(&s.tabs[0]).is_none());
    }
}
