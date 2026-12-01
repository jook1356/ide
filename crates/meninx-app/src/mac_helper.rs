//! `meninx-helper`: the CEF helper executable of the macOS app bundle (renderer, GPU, utility
//! processes). On macOS CEF starts its subprocesses from `meninx.app/Contents/Frameworks/meninx
//! Helper*.app`, not from the app's own executable as on Windows; `cargo app` copies this binary
//! there under each helper's name (`crates/xtask`, `docs/platforms.md`). Built only with the
//! `mac-helper` feature.

#[path = "url_schemes.rs"]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod url_schemes;

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(meninx_web::run_mac_helper(&url_schemes::ALL));
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("meninx-helper is the CEF helper of the macOS app bundle; elsewhere CEF re-runs meninx itself");
    std::process::exit(1);
}
