//! settings.txt, key=value lines, same keys as the C# app (PARITY.md section 1).

use crate::store::{check_pass, hash_pass};

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub theme: u8,   // 0 system, 1 light, 2 dark
    pub startup: u8, // 0 off, 1 with Windows, 2 hidden in the tray
    pub left_nav: bool,
    pub rail_wide: bool,
    pub colorful: bool,
    pub filter_dl: bool,
    pub notify: bool,
    pub badge_list: bool,
    pub badge_taskbar: bool,
    pub hotkey_on: bool,
    pub close_to_tray: bool,
    pub lang: String,
    pub workspace: String,
    pub keep_inbox: bool,
    pub dnd_until: i64, // .NET ticks, local time
    pub mem_cap_mb: u32,
    pub toast_style: u8,
    pub update_url: String,
    pub hotkey: String,
    pub pass_salt: String,
    pub pass_hash: String,
    pub ws_pass: Vec<(String, String, String)>, // workspace, salt, hash
    pub download_dir: String,
    pub asked: bool,
    pub link_wa: bool,
    pub auto_update: bool,
    pub hide_body: bool,
    pub link_acct: String,
    pub hide_capture: bool,
    pub auto_lock: u16, // minutes without input, 0 off
    pub panic_on: bool,
    pub quiet_from: u8, // hour; equal to quiet_to means off
    pub quiet_to: u8,
}

pub const UPDATE_URL: &str = "https://api.github.com/repos/Ebnhussein/LiteHub/releases/latest";

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: 2,
            startup: 0,
            left_nav: true,
            rail_wide: true,
            colorful: false,
            filter_dl: false,
            notify: true,
            badge_list: true,
            badge_taskbar: true,
            hotkey_on: true,
            close_to_tray: true,
            lang: String::new(),
            workspace: String::new(),
            keep_inbox: true,
            dnd_until: 0,
            mem_cap_mb: 0,
            toast_style: 0,
            update_url: UPDATE_URL.into(),
            hotkey: "Alt+E".into(),
            pass_salt: String::new(),
            pass_hash: String::new(),
            ws_pass: Vec::new(),
            download_dir: String::new(),
            asked: false,
            link_wa: false,
            auto_update: true,
            hide_body: false,
            link_acct: String::new(),
            hide_capture: false,
            auto_lock: 0,
            panic_on: true,
            quiet_from: 0,
            quiet_to: 0,
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            s.set(k, v);
        }
        s
    }

    /// Applies one key=value. Also used by the settings page, so values are validated here.
    pub fn set(&mut self, k: &str, v: &str) {
        let v = v.trim_end_matches('\r');
        let b = v == "1";
        let n: i64 = v.trim().parse().unwrap_or(0);
        match k {
            "Theme" => self.theme = n.clamp(0, 2) as u8,
            "Startup" => self.startup = n.clamp(0, 2) as u8,
            "LeftNav" => self.left_nav = b,
            "RailWide" => self.rail_wide = b,
            "Colorful" => self.colorful = b,
            "FilterDl" => self.filter_dl = b,
            "Notify" => self.notify = b,
            "BadgeList" => self.badge_list = b,
            "BadgeTaskbar" => self.badge_taskbar = b,
            "HotkeyOn" => self.hotkey_on = b,
            "CloseToTray" => self.close_to_tray = b,
            "Lang" => self.lang = v.trim().into(),
            "Workspace" => self.workspace = v.trim().into(),
            "KeepInbox" => self.keep_inbox = b,
            "DndUntil" => self.dnd_until = n,
            "MemCapMB" => self.mem_cap_mb = n.clamp(0, 1 << 20) as u32,
            "ToastStyle" => self.toast_style = n.clamp(0, 1) as u8,
            "UpdateUrl" if !v.trim().is_empty() => self.update_url = v.trim().into(),
            "Hotkey" => self.hotkey = v.into(),
            "PassSalt" => self.pass_salt = v.into(),
            "PassHash" => self.pass_hash = v.into(),
            "WsPass" => {
                let p: Vec<&str> = v.split('|').collect();
                if let [w, salt, hash] = p[..] {
                    if !w.is_empty() {
                        self.ws_pass.retain(|x| x.0 != w);
                        self.ws_pass.push((w.into(), salt.into(), hash.into()));
                    }
                }
            }
            "DownloadDir" => self.download_dir = v.into(),
            "Asked" => self.asked = b,
            "LinkWa" => self.link_wa = b,
            "AutoUpdate" => self.auto_update = b,
            "HideBody" => self.hide_body = b,
            "LinkAcct" => self.link_acct = v.trim().into(),
            "HideCapture" => self.hide_capture = b,
            "AutoLock" => self.auto_lock = n.clamp(0, 1440) as u16,
            "PanicOn" => self.panic_on = b,
            "QuietFrom" => self.quiet_from = n.clamp(0, 23) as u8,
            "QuietTo" => self.quiet_to = n.clamp(0, 23) as u8,
            _ => {}
        }
    }

    pub fn format(&self) -> String {
        let b = |v: bool| (v as u8).to_string();
        let one = |v: &str| v.replace(['\r', '\n'], "");
        let mut lines = vec![
            ("Theme", self.theme.to_string()), ("Startup", self.startup.to_string()),
            ("LeftNav", b(self.left_nav)), ("RailWide", b(self.rail_wide)), ("Colorful", b(self.colorful)),
            ("FilterDl", b(self.filter_dl)), ("Notify", b(self.notify)), ("BadgeList", b(self.badge_list)),
            ("BadgeTaskbar", b(self.badge_taskbar)), ("HotkeyOn", b(self.hotkey_on)),
            ("CloseToTray", b(self.close_to_tray)), ("Lang", one(&self.lang)), ("Workspace", one(&self.workspace)),
            ("KeepInbox", b(self.keep_inbox)), ("DndUntil", self.dnd_until.to_string()),
            ("MemCapMB", self.mem_cap_mb.to_string()), ("ToastStyle", self.toast_style.to_string()),
            ("UpdateUrl", one(&self.update_url)), ("Hotkey", one(&self.hotkey)),
            ("PassSalt", one(&self.pass_salt)), ("PassHash", one(&self.pass_hash)),
        ];
        for (w, salt, hash) in &self.ws_pass {
            lines.push(("WsPass", one(&format!("{w}|{salt}|{hash}"))));
        }
        lines.extend([
            ("DownloadDir", one(&self.download_dir)), ("Asked", b(self.asked)), ("LinkWa", b(self.link_wa)),
            ("AutoUpdate", b(self.auto_update)), ("HideBody", b(self.hide_body)), ("LinkAcct", one(&self.link_acct)),
            ("HideCapture", b(self.hide_capture)), ("AutoLock", self.auto_lock.to_string()), ("PanicOn", b(self.panic_on)),
            ("QuietFrom", self.quiet_from.to_string()), ("QuietTo", self.quiet_to.to_string()),
        ]);
        lines.iter().map(|(k, v)| format!("{k}={v}\r\n")).collect()
    }

    pub fn quiet_at(&self, hour: u8) -> bool {
        let (a, b) = (self.quiet_from, self.quiet_to);
        if a <= b { hour >= a && hour < b } else { hour >= a || hour < b }
    }

    pub fn has_pass(&self) -> bool {
        !self.pass_hash.is_empty()
    }

    pub fn check_passcode(&self, pass: &str) -> bool {
        !self.has_pass() || check_pass(pass, &self.pass_salt, &self.pass_hash)
    }

    /// Empty removes the passcode. False if hashing failed, leaving the old one.
    pub fn set_passcode(&mut self, pass: &str) -> bool {
        if pass.is_empty() {
            (self.pass_salt, self.pass_hash) = Default::default();
            return true;
        }
        let Some(stored) = hash_pass(pass) else { return false };
        let Some((salt, hash)) = stored.split_once('|') else { return false };
        (self.pass_salt, self.pass_hash) = (salt.into(), hash.into());
        true
    }

    pub fn has_ws_pass(&self, ws: &str) -> bool {
        self.ws_pass.iter().any(|x| x.0 == ws)
    }

    pub fn check_ws_pass(&self, ws: &str, pass: &str) -> bool {
        self.ws_pass.iter().find(|x| x.0 == ws).is_none_or(|x| check_pass(pass, &x.1, &x.2))
    }

    pub fn set_ws_pass(&mut self, ws: &str, pass: &str) -> bool {
        if pass.is_empty() {
            self.ws_pass.retain(|x| x.0 != ws);
            return true;
        }
        let Some(stored) = hash_pass(pass) else { return false };
        let Some((salt, hash)) = stored.split_once('|') else { return false };
        self.ws_pass.retain(|x| x.0 != ws);
        self.ws_pass.push((ws.into(), salt.into(), hash.into()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_clamps() {
        let mut s = Settings::parse("\u{feff}Theme=9\r\nNotify=0\r\nWsPass=Work|a|b\r\nUpdateUrl=\r\njunk\r\n");
        assert_eq!((s.theme, s.notify, s.update_url.as_str()), (2, false, UPDATE_URL));
        assert!(s.has_ws_pass("Work") && !s.check_ws_pass("Work", "x") && s.check_ws_pass("Home", "x"));
        assert!(s.set_passcode("1234") && s.check_passcode("1234") && !s.check_passcode("0"));
        assert_eq!(Settings::parse(&s.format()), s);
        assert!(!s.quiet_at(3));
        (s.quiet_from, s.quiet_to) = (22, 8);
        assert!(s.quiet_at(23) && s.quiet_at(0) && !s.quiet_at(8) && !s.quiet_at(12));
        assert_eq!(Settings::parse(&s.format()), s);
    }
}
