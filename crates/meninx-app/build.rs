#[path = "../../build/stamp.rs"]
mod stamp;

fn main() {
    stamp::emit();
    // Linux: `libcef.so` sits next to `meninx` (cef-dll-sys copies it into the target dir;
    // `cargo xtask package` keeps it there), but the dynamic loader does not look in the
    // executable's folder by itself: `cargo run` sets `LD_LIBRARY_PATH`, a packaged app has
    // nothing. `$ORIGIN` makes the folder part of the binary's search path (docs/platforms.md).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
