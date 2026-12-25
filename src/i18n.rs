//! English text is the key; rows are en|ar|es|fr|de|pt|tr|ru (lang.txt comes from the C# app's Loc.cs).

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::LazyLock;
use windows::Win32::Globalization::GetUserDefaultUILanguage;

pub const CODES: [&str; 8] = ["en", "ar", "es", "fr", "de", "pt", "tr", "ru"];

static ROWS: LazyLock<HashMap<&'static str, Vec<&'static str>>> = LazyLock::new(|| {
    include_str!("../assets/lang.txt")
        .lines()
        .chain(include_str!("../assets/lang_extra.txt").lines())
        .filter_map(|l| {
            let cols: Vec<&str> = l.trim_end().split('|').collect();
            Some((*cols.first()?, cols))
        })
        .collect()
});

thread_local!(static LANG: Cell<usize> = const { Cell::new(0) });

/// "" = follow the Windows UI language.
pub fn set(code: &str) {
    let code = if code.is_empty() {
        match unsafe { GetUserDefaultUILanguage() } & 0x3ff {
            0x01 => "ar",
            0x0a => "es",
            0x0c => "fr",
            0x07 => "de",
            0x16 => "pt",
            0x1f => "tr",
            0x19 => "ru",
            _ => "en",
        }
    } else {
        code
    };
    LANG.set(CODES.iter().position(|&c| c == code).unwrap_or(0));
}

pub fn code() -> &'static str {
    CODES[LANG.get()]
}

pub fn rtl() -> bool {
    code() == "ar"
}

fn lookup(key: &str, lang: usize) -> Option<&'static str> {
    ROWS.get(key)?.get(lang).copied().filter(|s| !s.is_empty())
}

pub fn tr(key: &str) -> String {
    lookup(key, LANG.get()).unwrap_or(key).replace("\\n", "\n")
}

/// Every translated pair for the settings page.
pub fn table() -> impl Iterator<Item = (&'static str, &'static str)> {
    let lang = LANG.get();
    ROWS.keys().filter_map(move |k| Some((*k, lookup(k, lang)?))).filter(move |_| lang != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_complete() {
        assert!(ROWS.len() > 260);
        set("ar");
        assert_ne!(tr("Settings"), "Settings");
        assert_eq!(tr("no such key"), "no such key");
        set("en");
        assert_eq!(table().count(), 0);
    }
}
