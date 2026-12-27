// LiteHub 2.0: native window and sidebar (Direct2D), one WebView2 profile per account. See PARITY.md.
#![windows_subsystem = "windows"]

mod app;
mod backup;
mod i18n;
mod icons;
mod inbox;
mod links;
mod panel;
mod settings;
mod shell;
mod store;
mod update;
mod web;

fn main() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--fetch-icons") {
        let Some(dir) = args.next() else { return };
        let catalog = include_str!("../assets/catalog.tsv");
        let urls: Vec<&str> = catalog.lines().filter_map(|l| l.split('\t').nth(2)).filter(|u| !u.contains('{')).collect();
        return icons::fetch_catalog(std::path::Path::new(&dir), &urls);
    }
    if let Err(e) = shell::run() {
        shell::message(&format!("LiteHub: {e}"), windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR);
    }
}
