//! WhatsApp links: normalizing them and registering as the handler of whatsapp:// (PARITY.md section 1).

use windows::{core::*, Win32::System::Registry::*};

/// whatsapp://..., https://wa.me/<n> or https://(api|web).whatsapp.com/send?... -> a WhatsApp Web address.
pub fn normalize(link: &str) -> Option<String> {
    let link = link.trim().trim_matches('"');
    if link.len() > 4096 {
        return None;
    }
    let lower = link.to_ascii_lowercase();
    let rest = |prefix: &str| lower.starts_with(prefix).then(|| &link[prefix.len()..]);
    let (mut phone, query) = if let Some(r) = rest("whatsapp://") {
        (String::new(), r.split_once('?').map_or("", |x| x.1))
    } else if let Some(r) = rest("https://wa.me/") {
        let (number, query) = r.split_once('?').unwrap_or((r, ""));
        (number.to_string(), query)
    } else {
        let r = rest("https://api.whatsapp.com/send").or_else(|| rest("https://web.whatsapp.com/send"))?;
        if !(r.is_empty() || r.starts_with('?') || r.starts_with('/')) {
            return None;
        }
        (String::new(), r.split_once('?').map_or("", |x| x.1))
    };
    let mut text = String::new();
    for (key, value) in query.split('#').next().unwrap_or("").split('&').filter_map(|p| p.split_once('=')) {
        match key {
            "phone" => phone = value.into(),
            "text" => text = value.replace('+', " "),
            _ => {}
        }
    }
    // Decode first, so "%2B20 100" keeps its digits and drops the rest.
    let phone: String = decode(&phone).chars().filter(char::is_ascii_digit).collect();
    let text = encode(&decode(&text));
    let mut parts = Vec::new();
    if !phone.is_empty() {
        parts.push(format!("phone={phone}"));
    }
    if !text.is_empty() {
        parts.push(format!("text={text}"));
    }
    Some(if parts.is_empty() {
        "https://web.whatsapp.com/".into()
    } else {
        format!("https://web.whatsapp.com/send?{}", parts.join("&"))
    })
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| b.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

const KEY: &str = r"Software\Classes\whatsapp";
const COMMAND: &str = r"Software\Classes\whatsapp\shell\open\command";

fn get(key: &str, name: &str) -> Option<String> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &key, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
            .ok()
            .ok()?;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn set(key: &str, name: &str, value: &str) -> bool {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, REG_SZ.0, Some(wide.as_ptr().cast()), wide.len() as u32 * 2).is_ok()
    }
}

/// Takes over whatsapp:// links, remembering the previous handler; `false` gives them back.
pub fn register(on: bool) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let ours = format!("\"{}\" --link \"%1\"", exe.display());
    let current = get(COMMAND, "");
    if on {
        // Keep the first foreign command only: another LiteHub copy is not something to restore.
        if let Some(c) = current.filter(|c| !c.to_lowercase().contains("litehub")) {
            if get(KEY, "LiteHubPrev").is_none() {
                set(KEY, "LiteHubPrev", &c);
            }
        }
        if get(KEY, "").is_none() {
            set(KEY, "", "URL:WhatsApp");
        }
        set(KEY, "URL Protocol", "") && set(COMMAND, "", &ours)
    } else {
        // Only undo a registration that is ours.
        if !current.is_some_and(|c| c.to_lowercase().contains("litehub")) {
            return true;
        }
        match get(KEY, "LiteHubPrev") {
            Some(prev) => {
                let ok = set(COMMAND, "", &prev);
                unsafe {
                    let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(KEY), w!("LiteHubPrev"));
                }
                ok
            }
            None => unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(KEY)).is_ok() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatsapp_links() {
        assert_eq!(normalize("whatsapp://send?phone=%2B20 100&text=a+b"), Some("https://web.whatsapp.com/send?phone=20100&text=a%20b".into()));
        assert_eq!(normalize("https://wa.me/2010?text=%D9%85"), Some("https://web.whatsapp.com/send?phone=2010&text=%D9%85".into()));
        assert_eq!(normalize("whatsapp://"), Some("https://web.whatsapp.com/".into()));
        // Nothing from the link can add parameters or change the host.
        assert_eq!(normalize("https://wa.me/1?text=x%26phone%3D9"), Some("https://web.whatsapp.com/send?phone=1&text=x%26phone%3D9".into()));
        assert_eq!(normalize("https://wa.me.evil.com/1"), None);
        assert_eq!(normalize("https://web.whatsapp.com/sendx"), None);
        assert_eq!(normalize("file:///c:/x"), None);
    }
}
