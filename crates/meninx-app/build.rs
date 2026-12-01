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
    // Linux: `libcef.so` sits next to `meninx` (cef-dll-sys copies it into the target dir;
    // `cargo xtask package` keeps it there), but the dynamic loader does not look in the
    // executable's folder by itself: `cargo run` sets `LD_LIBRARY_PATH`, a packaged app has
    // nothing. `$ORIGIN` makes the folder part of the binary's search path (docs/platforms.md).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
