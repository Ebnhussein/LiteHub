//! On-disk formats, identical to the C# app (PARITY.md section 1) so existing data and logins carry over.

use std::path::{Path, PathBuf};
use windows::Win32::Security::Cryptography::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub url: String,
    pub keep_alive: bool,
    pub external_links: bool,
    pub accent: u32, // 0 = derived from the name
    pub letter_thumb: bool,
    pub notify: bool,
    pub badge: bool,
    pub download_dir: String,
    pub id: String,
    pub workspace: String,
    pub locked: bool,
    /// WhatsApp blur: 1 messages, 2 names, 4 media, 8 typing box, 16 list previews, 32 photos.
    pub blur: u8,
    pub zoom: u16, // percent
}

impl Account {
    pub fn new(name: &str, url: &str, id: String) -> Self {
        Account {
            name: clean(name),
            url: url.into(),
            keep_alive: false,
            external_links: false,
            accent: 0,
            letter_thumb: false,
            notify: true,
            badge: true,
            download_dir: String::new(),
            id,
            workspace: String::new(),
            locked: false,
            blur: 0,
            zoom: 100,
        }
    }

    pub fn color(&self) -> u32 {
        if self.accent != 0 {
            return self.accent;
        }
        let h = self.name.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32));
        let (r, g, b) = (70 + (h & 0x7f), 70 + ((h >> 7) & 0x7f), 110 + ((h >> 14) & 0x6f));
        ((r << 16) | (g << 8) | b) as u32
    }
}

/// Characters that would break the line formats.
pub fn clean(s: &str) -> String {
    s.replace(['|', '\r', '\n'], " ").trim().to_string()
}

/// WebView2 profile name. Must stay identical to C# Util.ProfileName or users are signed out.
pub fn profile_name(s: &str) -> String {
    // char.IsLetterOrDigit && < 128 is exactly ASCII alphanumeric; one '_' per UTF-16 unit otherwise.
    let mut out: String = s
        .encode_utf16()
        .map(|c| match char::from_u32(c as u32) {
            Some(ch) if ch.is_ascii_alphanumeric() => ch,
            _ => '_',
        })
        .collect();
    if !s.is_ascii() {
        let h = s.encode_utf16().fold(17i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32));
        out.push_str(&format!("_{:x}", h & 0x7fff_ffff));
    }
    out
}

/// A new, unused id for an account called `name`.
pub fn new_id(name: &str, accounts: &[Account]) -> String {
    let base = profile_name(name);
    let mut id = base.clone();
    let mut n = 1;
    // Folders are case-insensitive on Windows, so ids differing only by case would share one login.
    while accounts.iter().any(|a| a.id.eq_ignore_ascii_case(&id)) {
        n += 1;
        id = format!("{base}_{n}");
    }
    id
}

fn web_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    ["https://", "http://"].iter().any(|s| u.strip_prefix(s).is_some_and(|r| !r.is_empty() && !r.starts_with('/')))
}

// Marks a value saved with six bits. Before 2.2.2, 1 also meant list previews and 2 also meant photos.
const SPLIT: u8 = 64;

fn read_blur(v: u8) -> u8 {
    if v & SPLIT != 0 {
        v & 63
    } else {
        (v & 15) | ((v & 1) << 4) | ((v & 2) << 4)
    }
}

pub fn parse_apps(text: &str) -> Vec<Account> {
    let mut out: Vec<Account> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let p: Vec<&str> = line.split('|').map(str::trim).collect();
        let get = |i: usize| p.get(i).copied().unwrap_or("");
        let (name, url) = (get(0), get(1));
        if name.is_empty() || !web_url(url) {
            continue;
        }
        let id = if get(9).is_empty() { profile_name(name) } else { get(9).to_string() };
        if out.iter().any(|a| a.id == id || a.name == name) {
            continue;
        }
        let mut a = Account::new(name, url, id);
        a.keep_alive = get(2) == "1";
        a.external_links = get(3) == "1";
        a.accent = u32::from_str_radix(get(4), 16).unwrap_or(0);
        a.letter_thumb = get(5) == "1";
        a.notify = get(6) != "0";
        a.badge = get(7) != "0";
        a.download_dir = get(8).into();
        a.workspace = get(10).into();
        a.locked = get(11) == "1";
        a.blur = read_blur(get(12).parse::<u8>().unwrap_or(0));
        a.zoom = get(13).parse::<u16>().map_or(100, |z| z.clamp(50, 200));
        out.push(a);
    }
    out
}

pub fn format_apps(accounts: &[Account]) -> String {
    let b = |v: bool| if v { "1" } else { "0" };
    let mut s = String::from("# Name|URL|KeepAlive|ExternalLinks|Accent(RRGGBB)|LetterIcon|Notify|Badge|DownloadFolder|Id\r\n");
    for a in accounts {
        let accent = if a.accent == 0 { String::new() } else { format!("{:06X}", a.accent) };
        s.push_str(&[
            a.name.as_str(), &a.url, b(a.keep_alive), b(a.external_links), &accent, b(a.letter_thumb),
            b(a.notify), b(a.badge), &a.download_dir, &a.id, &a.workspace, b(a.locked),
            &(a.blur | SPLIT).to_string(), &a.zoom.to_string(),
        ]
        .join("|"));
        s.push_str("\r\n");
    }
    s
}

/// The C# first-run list: name, url, keep alive, external links.
pub fn default_accounts() -> Vec<Account> {
    [
        ("WhatsApp", "https://web.whatsapp.com/", true, true),
        ("Gmail", "https://mail.google.com/", true, false),
        ("Outlook", "https://outlook.live.com/mail/", false, false),
        ("Messenger", "https://www.messenger.com/", false, false),
        ("Telegram", "https://web.telegram.org/", false, false),
        ("Instagram", "https://www.instagram.com/", false, true),
        ("LinkedIn", "https://www.linkedin.com/", false, false),
        ("Zoom", "https://app.zoom.us/wc/home", false, false),
        ("Slack", "https://app.slack.com/client", false, false),
        ("Notion", "https://www.notion.so/", false, false),
        ("Trello", "https://trello.com/", false, false),
    ]
    .into_iter()
    .map(|(name, url, keep, ext)| {
        let mut a = Account::new(name, url, profile_name(name));
        (a.keep_alive, a.external_links) = (keep, ext);
        a
    })
    .collect()
}

pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or("", |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    host.split(':').next().unwrap_or("")
}

#[derive(Debug, PartialEq)]
pub enum NewWindow {
    Popup,
    Here,
    Browser,
}

/// What to do when a page asks for a new window.
pub fn new_window(external_links: bool, page: &str, target: &str) -> NewWindow {
    if external_links {
        return NewWindow::Browser;
    }
    let domain = |u: &str| {
        let mut labels = host(u).rsplit('.');
        let (tld, name) = (labels.next().unwrap_or(""), labels.next().unwrap_or(""));
        format!("{name}.{tld}").to_ascii_lowercase()
    };
    let h = host(target).to_ascii_lowercase();
    let sign_in = h.starts_with("accounts.google.") || ["login.microsoftonline.com", "login.live.com", "appleid.apple.com"].contains(&h.as_str());
    if sign_in {
        NewWindow::Popup
    } else if !host(target).is_empty() && domain(page) == domain(target) {
        NewWindow::Here
    } else {
        NewWindow::Browser
    }
}

pub struct Paths {
    pub data: PathBuf,
    pub assets: PathBuf,
    pub test: bool,
}

impl Paths {
    /// LITEHUB_DATA (tests), else "data" beside a portable copy (portable.txt), else %LOCALAPPDATA%\LiteHub.
    pub fn find() -> Paths {
        let exe = std::env::current_exe().unwrap_or_default();
        let dir = exe.parent().unwrap_or(Path::new("."));
        let assets = dir.join("assets");
        if let Some(d) = std::env::var_os("LITEHUB_DATA").filter(|d| !d.is_empty()) {
            return Paths { data: d.into(), assets, test: true };
        }
        let data = if dir.join("portable.txt").exists() {
            dir.join("data")
        } else {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("LiteHub")
        };
        Paths { data, assets, test: false }
    }

    pub fn apps(&self) -> PathBuf {
        self.data.join("apps.txt")
    }

    pub fn profiles(&self) -> PathBuf {
        self.data.join("profiles")
    }
}

/// Write through a temp file so a crash cannot leave half a file.
pub fn write_atomic(file: &Path, text: &str) -> std::io::Result<()> {
    let tmp = file.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    f.sync_all()?; // else a power cut can leave the renamed file empty, and the passcode gone
    drop(f);
    std::fs::rename(&tmp, file)
}

/// The first Rust preview kept accounts.txt (id|name|url) and used `data` itself as the WebView2 folder.
pub fn migrate_preview(paths: &Paths) -> std::io::Result<()> {
    let old = paths.data.join("accounts.txt");
    if paths.apps().exists() || !old.exists() {
        return Ok(());
    }
    let accounts: Vec<Account> = std::fs::read_to_string(&old)?
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '|');
            let (id, name, url) = (p.next()?, p.next()?, p.next()?);
            web_url(url).then(|| Account::new(name, url, id.into()))
        })
        .collect();
    let browser = paths.data.join("EBWebView");
    if browser.exists() {
        std::fs::create_dir_all(paths.profiles())?;
        std::fs::rename(browser, paths.profiles().join("EBWebView"))?;
    }
    write_atomic(&paths.apps(), &format_apps(&accounts))?;
    std::fs::rename(&old, old.with_extension("txt.old"))
}

pub const PASS_ITERATIONS: u64 = 20_000;

/// PBKDF2-HMAC-SHA1, 32 bytes: .NET Framework's Rfc2898DeriveBytes, so C# passcodes keep working.
pub fn pbkdf2(password: &[u8], salt: &[u8], iterations: u64, out: &mut [u8]) -> bool {
    unsafe {
        BCryptDeriveKeyPBKDF2(BCRYPT_HMAC_SHA1_ALG_HANDLE, Some(password), Some(salt), iterations, out, 0).is_ok()
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64(data: &[u8]) -> String {
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            s.push(if i <= c.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

pub fn unb64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut n, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|&c| c != b'=') {
        n = (n << 6) | B64.iter().position(|&x| x == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

/// Returns "salt|hash" for a new passcode.
pub fn hash_pass(pass: &str) -> Option<String> {
    let mut salt = [0u8; 16];
    let mut hash = [0u8; 32];
    unsafe { BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok().ok()? };
    pbkdf2(pass.as_bytes(), &salt, PASS_ITERATIONS, &mut hash).then(|| format!("{}|{}", b64(&salt), b64(&hash)))
}

/// Fails closed: a damaged entry matches nothing.
pub fn check_pass(pass: &str, salt: &str, hash: &str) -> bool {
    let (Some(salt), Some(want)) = (unb64(salt), unb64(hash)) else { return false };
    let mut got = [0u8; 32];
    want.len() == 32 && pbkdf2(pass.as_bytes(), &salt, PASS_ITERATIONS, &mut got) && got[..] == want[..]
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values produced by the C# code / .NET Framework on Windows.
    #[test]
    fn profile_names_match_csharp() {
        assert_eq!(profile_name("WhatsApp 2"), "WhatsApp_2");
        assert_eq!(profile_name("\u{634}\u{63a}\u{644}"), "____1fcacd");
        assert_eq!(profile_name("a.b-c"), "a_b_c");
    }

    #[test]
    fn passcodes_match_dotnet() {
        let salt = "AQIDBAUGBwgJCgsMDQ4PEA==";
        let hash = "Zxd2HbImJpsWqMgPlhci5P9XCNZv7JIqKenxCOv13z0=";
        assert!(check_pass("secret123", salt, hash));
        assert!(!check_pass("secret124", salt, hash));
        assert!(!check_pass("secret123", salt, ""));
        let stored = hash_pass("x").unwrap();
        let (s, h) = stored.split_once('|').unwrap();
        assert!(check_pass("x", s, h));
    }

    #[test]
    fn old_blur_keeps_its_reach() {
        assert_eq!((read_blur(1), read_blur(2), read_blur(15), read_blur(1 | SPLIT)), (17, 34, 63, 1));
    }

    #[test]
    fn apps_round_trip() {
        let text = "\u{feff}# c\r\nWhatsApp|https://web.whatsapp.com/|1|1||0|1|0||WhatsApp|Work|1\r\nbad|ftp://x\r\nShort|https://a.io/\r\n";
        let a = parse_apps(text);
        assert_eq!(a.len(), 2);
        assert!(a[0].keep_alive && a[0].locked && !a[0].badge && a[0].workspace == "Work");
        assert!(a[1].notify && a[1].badge && !a[1].keep_alive && a[1].id == "Short");
        assert_eq!(parse_apps(&format_apps(&a)), a);
        let mut a = a;
        (a[0].blur, a[0].zoom) = (5, 125);
        assert_eq!(parse_apps(&format_apps(&a)), a);
    }

    #[test]
    fn new_windows() {
        let page = "https://web.whatsapp.com/";
        assert_eq!(new_window(false, page, "https://api.whatsapp.com/x"), NewWindow::Here);
        assert_eq!(new_window(false, page, "https://example.com/"), NewWindow::Browser);
        assert_eq!(new_window(false, page, "https://accounts.google.com/o"), NewWindow::Popup);
        assert_eq!(new_window(false, page, "https://accounts.google.evil.com@x.io/"), NewWindow::Browser);
        assert_eq!(new_window(true, page, "https://web.whatsapp.com/a"), NewWindow::Browser);
    }

    #[test]
    fn ids_are_unique_ignoring_case() {
        let a = vec![Account::new("Mail", "https://a.io/", "Mail".into())];
        assert_eq!(new_id("mail", &a), "mail_2");
    }
}
