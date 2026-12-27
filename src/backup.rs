//! One text file with the account list and settings. No logins, passcodes or workspace passwords.

use crate::settings::Settings;
use crate::store::{self, Account};

const HEAD: &str = "LiteHubBackup1";
const APPS: &str = "[accounts]";

pub fn make(settings: &Settings, accounts: &[Account]) -> String {
    let kept: String = settings
        .format()
        .lines()
        .filter(|l| !["PassSalt=", "PassHash=", "WsPass=", "UpdateUrl="].iter().any(|p| l.starts_with(p)))
        .map(|l| format!("{l}\r\n"))
        .collect();
    format!("{HEAD}\r\n{kept}{APPS}\r\n{}", store::format_apps(accounts))
}

/// Settings as key and value, and the accounts. None when the file is something else.
pub fn read(text: &str) -> Option<(Vec<(String, String)>, Vec<Account>)> {
    let text = text.trim_start_matches('\u{feff}').strip_prefix(HEAD)?;
    let (settings, apps) = text.split_once(APPS)?;
    let settings = settings.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
    let mut accounts = store::parse_apps(apps);
    accounts.iter_mut().for_each(|a| a.download_dir.clear());
    Some((settings, accounts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_accounts_and_drops_secrets() {
        let mut s = Settings::default();
        assert!(s.set_passcode("1") && s.set_ws_pass("Work", "2"));
        let a = vec![Account::new("A", "https://a.example/", "a".into())];
        let text = make(&s, &a);
        assert!(!text.contains("Pass") && !text.contains(&s.pass_hash));
        let (settings, accounts) = read(&text).unwrap();
        assert!(accounts == a && settings.iter().any(|(k, v)| k == "Theme" && v == "2"));
        assert!(read("junk").is_none());
    }
}
