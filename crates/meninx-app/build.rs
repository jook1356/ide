#[path = "../../build/stamp.rs"]
mod stamp;

fn main() {
    stamp::emit();
    // Self-update: the original repository (parent of the common git dir), also when this is
    // built in a worktree that may be gone later (`self_update::repo_root`).
    let origin = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .and_then(|c| std::path::Path::new(&c).parent().map(|p| p.display().to_string()))
        .unwrap_or_default();
    println!("cargo:rustc-env=MENINX_REPO_ORIGIN={origin}");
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
