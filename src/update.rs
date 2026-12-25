//! Looks for a newer GitHub release; installed copies download its setup, verify it and run it.

use std::path::{Path, PathBuf};
use windows::{
    core::*,
    Win32::{Security::Cryptography::*, System::Com::Urlmon::URLDownloadToFileW},
};

pub const REPO: &str = "https://github.com/Ebnhussein/LiteHub";

fn download(url: &str, to: &Path) -> bool {
    unsafe { URLDownloadToFileW(None, &HSTRING::from(url), &HSTRING::from(to.as_os_str()), 0, None) }.is_ok()
}

/// "v1.4.0" -> [1,4,0]; anything else is rejected, so a tag can never inject into a path or URL.
fn parts(version: &str) -> Option<Vec<u32>> {
    let v = version.trim().trim_start_matches(['v', 'V']);
    v.split('.').map(|n| n.parse().ok()).collect()
}

pub fn newer(latest: &str, current: &str) -> bool {
    match (parts(latest), parts(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn json_field(json: &str, name: &str) -> Option<String> {
    let after = json.split_once(&format!("\"{name}\""))?.1.trim_start().strip_prefix(':')?;
    Some(after.trim_start().strip_prefix('"')?.split_once('"')?.0.to_string())
}

/// Blocking; call from a worker thread. The newest released version, without the "v".
pub fn latest(api: &str, stamp: u128) -> Option<String> {
    if !(api.starts_with("https://") || api.starts_with("http://")) {
        return None;
    }
    let file = std::env::temp_dir().join(format!("litehub-release-{stamp}.json"));
    // A unique query keeps the system cache from answering with an old release.
    let sep = if api.contains('?') { '&' } else { '?' };
    let ok = download(&format!("{api}{sep}t={stamp}"), &file);
    let text = std::fs::read_to_string(&file).ok();
    let _ = std::fs::remove_file(&file);
    let tag = json_field(&text.filter(|_| ok)?, "tag_name")?;
    parts(&tag)?;
    Some(tag.trim().trim_start_matches(['v', 'V']).to_string())
}

fn sha256(data: &[u8]) -> Option<String> {
    let mut out = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out).ok().ok()? };
    Some(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// The first word of a "HASH  filename" file must be the hash of the data.
fn matches(data: &[u8], sha_file: &str) -> bool {
    let want = sha_file.trim_start_matches('\u{feff}').split_whitespace().next().unwrap_or("");
    want.len() == 64 && sha256(data).is_some_and(|h| h.eq_ignore_ascii_case(want))
}

/// Blocking. Downloads the setup of `version` and returns it only if its SHA-256 matches.
pub fn fetch_setup(version: &str) -> Option<PathBuf> {
    parts(version)?;
    let name = format!("LiteHub-{version}-Setup.exe");
    let url = format!("{REPO}/releases/download/v{version}/{name}");
    let setup = std::env::temp_dir().join(&name);
    let sum = std::env::temp_dir().join(format!("{name}.sha256"));
    let ok = download(&url, &setup) && download(&format!("{url}.sha256"), &sum);
    let good = ok
        && matches!((std::fs::read(&setup), std::fs::read_to_string(&sum)), (Ok(d), Ok(s)) if matches(&d, &s));
    let _ = std::fs::remove_file(&sum);
    if !good {
        let _ = std::fs::remove_file(&setup);
        return None;
    }
    Some(setup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_hashes() {
        assert!(newer("v2.0.1", "2.0.0") && newer("10.0.0", "9.9.9"));
        assert!(!newer("2.0.0", "2.0.0") && !newer("1.3.3", "2.0.0") && !newer("2.1-beta", "2.0.0"));
        assert_eq!(json_field(r#"{"tag_name" : "v1.2.0","x":1}"#, "tag_name").as_deref(), Some("v1.2.0"));
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(matches(b"abc", &format!("{}  a.exe", abc.to_uppercase())));
        assert!(!matches(b"abd", abc) && !matches(b"abc", ""));
    }
}
