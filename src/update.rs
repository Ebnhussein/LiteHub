//! Looks for a newer GitHub release; installed copies download its setup, verify it and run it.
//! A release counts only once its setup is signed (sign.ps1) with the key that matches PUBLIC_KEY.

use std::path::{Path, PathBuf};
use crate::store::unb64;
use windows::{
    core::*,
    Win32::{Security::Cryptography::*, System::Com::Urlmon::URLDownloadToFileW},
};

pub const REPO: &str = "https://github.com/Ebnhussein/LiteHub";

/// ECDSA P-256 public key (CNG blob).
const PUBLIC_KEY: &str = "RUNTMSAAAAD8kJxKVYZUfUc8h/5BmvmNm161j6MKmZ7bPN+fGgHyd5SHSBJ9Y5K7MCTYIjwsxUmZtigm7jC6UwTbHASQLA+c";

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
    let text = std::fs::read_to_string(&file).ok().filter(|_| ok);
    let _ = std::fs::remove_file(&file);
    let tag = json_field(text.as_deref()?, "tag_name")?;
    parts(&tag)?;
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    // Not signed yet: as far as this copy is concerned, there is nothing newer.
    Some(if signed(&text?, &version) { version } else { env!("CARGO_PKG_VERSION").to_string() })
}

fn signed(release_json: &str, version: &str) -> bool {
    release_json.contains(&format!("/LiteHub-{version}-Setup.exe.sig\""))
}

fn hash(data: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out).ok().ok()? };
    Some(out)
}

fn sha256(data: &[u8]) -> Option<String> {
    Some(hash(data)?.iter().map(|b| format!("{b:02x}")).collect())
}

/// `signature` is what sign.ps1 writes: base64 of the signature over the version and the setup's hash.
fn authentic(data: &[u8], version: &str, signature: &str) -> bool {
    let check = || {
        let signature = unb64(signature.trim())?;
        let blob = unb64(PUBLIC_KEY)?;
        let message = hash(format!("LiteHub {version}\n{}", sha256(data)?).as_bytes())?;
        unsafe {
            let mut key = BCRYPT_KEY_HANDLE::default();
            BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &blob, 0).ok().ok()?;
            let good = BCryptVerifySignature(key, None, &message, &signature, BCRYPT_FLAGS(0)).is_ok();
            let _ = BCryptDestroyKey(key);
            good.then_some(())
        }
    };
    check().is_some()
}

/// The first word of a "HASH  filename" file must be the hash of the data.
fn matches(data: &[u8], sha_file: &str) -> bool {
    let want = sha_file.trim_start_matches('\u{feff}').split_whitespace().next().unwrap_or("");
    want.len() == 64 && sha256(data).is_some_and(|h| h.eq_ignore_ascii_case(want))
}

/// Blocking. Downloads the setup of `version` and returns it only if its hash and signature match.
pub fn fetch_setup(version: &str) -> Option<PathBuf> {
    parts(version)?;
    let name = format!("LiteHub-{version}-Setup.exe");
    let url = format!("{REPO}/releases/download/v{version}/{name}");
    let setup = std::env::temp_dir().join(&name);
    let sum = std::env::temp_dir().join(format!("{name}.sha256"));
    let sig = std::env::temp_dir().join(format!("{name}.sig"));
    let ok = download(&url, &setup)
        && download(&format!("{url}.sha256"), &sum)
        && download(&format!("{url}.sig"), &sig);
    let good = ok
        && matches!(
            (std::fs::read(&setup), std::fs::read_to_string(&sum), std::fs::read_to_string(&sig)),
            (Ok(d), Ok(s), Ok(g)) if matches(&d, &s) && authentic(&d, version, &g)
        );
    let _ = std::fs::remove_file(&sum);
    let _ = std::fs::remove_file(&sig);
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

    /// Made by sign.ps1 with the real key, over the bytes "test" as version 0.0.1.
    #[test]
    fn signature_from_sign_script() {
        let sig = "41+VlIJJFwtEpwEl04CxNDDNkvbpQWzGI16vzqW/yR0dMIxE+cplDYw8H3Il5EeSROTxYgxV08eZ10tYdlgo4g==";
        assert!(authentic(b"test", "0.0.1", sig));
        assert!(!authentic(b"tesT", "0.0.1", sig) && !authentic(b"test", "0.0.2", sig) && !authentic(b"test", "0.0.1", ""));
        let asset = r#""browser_download_url":"https://x/v9.0.0/LiteHub-9.0.0-Setup.exe.sig""#;
        assert!(signed(asset, "9.0.0") && !signed(asset, "9.0.1"));
    }
}
