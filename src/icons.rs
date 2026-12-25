//! Logos taken from the site itself (same candidates and scoring as the C# app), no third-party icon service.
//! Downloads go through the system curl; WIC turns whatever it can read into a PNG.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::{
    core::*,
    Win32::{Foundation::*, Graphics::Imaging::*, System::Com::*},
};

use crate::app::PATHS;
use crate::store;

/// Bundled icons narrower than this look soft on the bar.
const SHARP: u32 = 64;
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36 Edg/140.0";
/// Some sites (Instagram) name their large icons only on the phone page.
const PHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";

/// The key icons are stored under; None for anything that could leave the folder.
pub fn key(url: &str) -> Option<String> {
    let host = store::host(url).trim_start_matches("www.").to_ascii_lowercase();
    let plain = !host.starts_with('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    (plain && !host.is_empty()).then_some(host)
}

pub fn folder() -> PathBuf {
    PATHS.data.join("icons")
}

/// Fetched logo first, then the bundled one, then the drawn stand-in.
pub fn find(host: &str) -> Option<PathBuf> {
    let file = format!("{host}.png");
    let services = PATHS.assets.join("services");
    [folder(), services.clone(), services.join("generated")].iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

fn png_width(file: &Path) -> u32 {
    let mut head = [0u8; 24];
    let read = std::fs::File::open(file).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
    if read.is_err() || &head[1..4] != b"PNG" {
        return 0;
    }
    u32::from_be_bytes([head[16], head[17], head[18], head[19]])
}

/// Fetches, on a worker thread, logos for the sites that have none or only a small one.
pub fn ensure(urls: Vec<String>, done: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        for url in urls {
            let Some(host) = key(&url) else { continue };
            if find(&host).is_some_and(|p| png_width(&p) >= SHARP) {
                continue;
            }
            if fetch(&url, &folder().join(format!("{host}.png"))) {
                done();
            }
        }
    });
}

/// `--fetch-icons <dir>`: larger copies of the catalog's small icons, for the next release.
pub fn fetch_catalog(dir: &Path, urls: &[&str]) {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut report = String::new();
    let mut seen = Vec::new();
    for url in urls {
        let Some(host) = key(url).filter(|h| !seen.contains(h)) else { continue };
        seen.push(host.clone());
        let have = png_width(&PATHS.assets.join("services").join(format!("{host}.png")));
        if have >= SHARP {
            continue;
        }
        let out = dir.join(format!("{host}.png"));
        let got = fetch(url, &out) && png_width(&out) > have;
        if !got {
            let _ = std::fs::remove_file(&out);
        }
        report += &format!("{} {host} {have}->{}\n", if got { "OK  " } else { "MISS" }, png_width(&out));
    }
    let _ = std::fs::write(dir.join("_report.txt"), report);
}

/// https to a named public-looking host only: the address comes from a page.
fn public(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host.contains('.')
        && !host.contains(['@', '['])
        && !url.contains(char::is_whitespace)
        && !host.split(':').next().unwrap_or("").chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn get(url: &str, to: &Path, max: u32, ua: &str) -> bool {
    if !public(url) {
        return false;
    }
    let curl = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join(r"System32\curl.exe");
    let status = Command::new(curl)
        .args(["-s", "-f", "-L", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "4", "--max-time", "10"])
        .args(["--max-filesize", &max.to_string(), "-A", ua, "-H", "Accept-Language: en", "-o"])
        .arg(to)
        .arg(url)
        .creation_flags(0x0800_0000) // no console window
        .status();
    status.is_ok_and(|s| s.success()) && std::fs::metadata(to).is_ok_and(|m| m.len() <= max as u64)
}

fn attr(tag: &str, name: &str) -> String {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find(name).map(|i| i + from) {
        from = at + name.len();
        let whole = at > 0 && lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=').map(str::trim_start).filter(|_| whole) else { continue };
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next(),
            _ => rest.split(|c: char| c.is_ascii_whitespace() || c == '>').next(),
        };
        return value.unwrap_or("").replace("&amp;", "&");
    }
    String::new()
}

fn join(page: &str, href: &str) -> Option<String> {
    let origin_end = page.get(8..)?.find('/').map_or(page.len(), |i| i + 8);
    let url = if href.starts_with("https://") {
        href.into()
    } else if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else if href.starts_with('/') {
        format!("{}{href}", &page[..origin_end])
    } else if href.is_empty() || href.split('/').next()?.contains(':') {
        return None;
    } else {
        let dir = page.split(['?', '#']).next()?;
        let dir = dir.rfind('/').filter(|&i| i >= origin_end).map_or(&page[..origin_end], |i| &dir[..i]);
        format!("{dir}/{href}")
    };
    public(&url).then_some(url)
}

fn size_of_attr(sizes: &str) -> u32 {
    sizes.split(['x', 'X']).next().and_then(|n| n.trim().parse().ok()).unwrap_or(0).min(512)
}

/// Icon addresses with their scores, and the manifest's address if the page names one.
fn candidates(page: &str, html: &str) -> (Vec<(u32, String)>, Option<String>) {
    let (mut list, mut manifest) = (Vec::new(), None);
    for part in html.split('<').filter(|p| p.len() > 5 && p.as_bytes()[..5].eq_ignore_ascii_case(b"link ")) {
        let tag = part.split('>').next().unwrap_or("");
        let (rel, href) = (attr(tag, "rel").to_ascii_lowercase(), attr(tag, "href"));
        let Some(url) = join(page, &href) else { continue };
        if rel.contains("manifest") {
            manifest = Some(url);
        } else if rel.contains("icon") && !href.ends_with(".svg") {
            let base = if rel.contains("apple-touch-icon") { 1000 } else if href.ends_with(".ico") { 100 } else { 500 };
            list.push((base + size_of_attr(&attr(tag, "sizes")), url));
        }
    }
    let guesses = ["/apple-touch-icon.png", "/android-chrome-192x192.png", "/favicon-96x96.png", "/favicon.ico"];
    list.extend(guesses.iter().zip([400, 360, 340, 50]).filter_map(|(g, s)| Some((s, join(page, g)?))));
    (list, manifest)
}

fn manifest_icons(at: &str, json: &str) -> Vec<(u32, String)> {
    // Icon objects are flat, so cutting at braces is enough.
    json.split('{')
        .filter_map(|o| {
            let o = o.split('}').next()?;
            let field = |name: &str| {
                let rest = &o[o.find(&format!("\"{name}\""))? + name.len() + 2..];
                rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?.split('"').next().map(|v| v.replace("\\/", "/"))
            };
            let src = field("src").filter(|s| !s.ends_with(".svg"))?;
            Some((700 + size_of_attr(&field("sizes").unwrap_or_default()), join(at, &src)?))
        })
        .collect()
}

/// Saves the best logo the site offers as a PNG, at most 256 px.
fn fetch(url: &str, out: &Path) -> bool {
    let Some(dir) = out.parent() else { return false };
    if !public(url) || std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let tmp = out.with_extension("tmp");
    let part = out.with_extension("part");
    let text = |from: &Path| String::from_utf8_lossy(&std::fs::read(from).unwrap_or_default()).into_owned();
    let mut best = 0;
    for ua in [UA, PHONE] {
        let html = if get(url, &tmp, 3 << 20, ua) { text(&tmp) } else { String::new() };
        let (mut list, manifest) = candidates(url, &html);
        if let Some(m) = manifest {
            if get(&m, &tmp, 100_000, ua) {
                list.extend(manifest_icons(&m, &text(&tmp)));
            }
        }
        list.sort_by(|a, b| b.0.cmp(&a.0));
        // Keep trying until one is sharp; otherwise settle for the widest seen.
        for (_, icon) in list.into_iter().take(12) {
            if !get(&icon, &tmp, 600_000, ua) {
                continue;
            }
            let width = unsafe { to_png(&tmp, &part, best) }.unwrap_or(0);
            if width > best && std::fs::rename(&part, out).is_ok() {
                best = width;
            }
            if best >= 128 {
                break;
            }
        }
        if best >= SHARP {
            break;
        }
    }
    let _ = std::fs::remove_file(tmp);
    let _ = std::fs::remove_file(part);
    best > 0
}

/// Writes the largest frame of an image as a PNG if it is square, at least 32 px and wider than `over`.
unsafe fn to_png(from: &Path, to: &Path, over: u32) -> Result<u32> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = wic.CreateDecoderFromFilename(&HSTRING::from(from.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let mut best = None;
        let mut width = 0;
        for i in 0..decoder.GetFrameCount()?.min(16) {
            let frame = decoder.GetFrame(i)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            if w == h && w > width {
                (best, width) = (Some(frame), w);
            }
        }
        let size = width.min(256);
        let Some(frame) = best.filter(|_| size >= 32 && size > over) else { return Ok(0) };
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, size, size, WICBitmapInterpolationModeHighQualityCubic)?;
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(&scaler, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(to.as_os_str()), GENERIC_WRITE.0)?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut out, mut options) = (None, None);
        encoder.CreateNewFrame(&mut out, &mut options)?;
        let out = out.ok_or_else(Error::empty)?;
        out.Initialize(options.as_ref())?;
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        converter.CopyPixels(std::ptr::null(), size * 4, &mut pixels)?;
        back_dark_logo(&mut pixels);
        out.SetSize(size, size)?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        out.SetPixelFormat(&mut format)?;
        out.WritePixels(size, size * 4, &pixels)?;
        out.Commit()?;
        encoder.Commit()?;
        Ok(size)
    }
}

/// A dark logo on a clear background would vanish on the dark bar: give it a white one.
fn back_dark_logo(bgra: &mut [u8]) {
    let (mut light, mut solid) = (0u64, 0u64);
    for p in bgra.chunks_exact(4).filter(|p| p[3] > 128) {
        light += (p[0] as u64 * 11 + p[1] as u64 * 59 + p[2] as u64 * 30) / 100;
        solid += 1;
    }
    let pixels = bgra.len() as u64 / 4;
    if solid == 0 || light / solid > 60 || solid * 10 > pixels * 9 {
        return;
    }
    for p in bgra.chunks_exact_mut(4) {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 255 * (255 - a)) / 255) as u8;
        }
        p[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_icons_and_refuses_unsafe_addresses() {
        let html = r#"<head><link rel="icon" href="/f.ico"><LINK REL='apple-touch-icon' sizes="180x180" href="img/a.png?v=1&amp;x=2">
            <link rel="manifest" href="//cdn.site.com/m.json"><link rel="icon" href="data:image/png;base64,AA"></head>"#;
        let (list, manifest) = candidates("https://site.com/app/page", html);
        assert!(list.contains(&(1180, "https://site.com/app/img/a.png?v=1&x=2".into())));
        assert!(list.contains(&(100, "https://site.com/f.ico".into())));
        assert_eq!(manifest.as_deref(), Some("https://cdn.site.com/m.json"));
        let icons = manifest_icons("https://cdn.site.com/m.json", r#"{"icons":[{"src":"\/i.png","sizes":"512x512"}]}"#);
        assert_eq!(icons, vec![(1212, "https://cdn.site.com/i.png".into())]);
        for bad in ["http://a.com/x", "https://localhost/x", "https://127.0.0.1/x", "https://user@a.com", "https://a.com/a b"] {
            assert!(!public(bad), "{bad}");
        }
        assert_eq!(key("https://www.WhatsApp.com/x").as_deref(), Some("whatsapp.com"));
        assert_eq!(key("https://..%5Cx/"), None);
        let mut dark = [0, 0, 0, 255, 0, 0, 0, 0];
        back_dark_logo(&mut dark);
        assert_eq!(dark, [0, 0, 0, 255, 255, 255, 255, 255]);
        let mut white = [255, 255, 255, 255, 0, 0, 0, 0];
        back_dark_logo(&mut white);
        assert_eq!(white[7], 0);
    }
}
