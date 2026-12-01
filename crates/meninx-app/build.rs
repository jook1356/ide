#[path = "../../build/stamp.rs"]
mod stamp;

fn main() {
    stamp::emit();
    // The executable's icon (Explorer, shortcuts, a pinned taskbar button); the windows' own icon
    // is `assets/meninx.png` (`frame::with_icon`).
    println!("cargo:rerun-if-changed=assets/meninx.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/meninx.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=exe icon not embedded: {e}");
        }
    }
}
