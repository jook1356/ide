//! Build stamp, shared by the `build.rs` of `meninx-server` and `meninx-app` (`#[path]`):
//! `MENINX_BUILD` = `<short commit> <commit time, unix seconds>` of the checkout, or the
//! `MENINX_BUILD` environment variable, or `unknown 0` without git. It orders server builds
//! (`meninx_proto::BuildId`, `docs/remote-install.md`). Only the binaries' packages carry it, so
//! a new commit rebuilds them and not the whole workspace.

use std::path::Path;
use std::process::Command;

pub fn emit() {
    println!("cargo:rerun-if-env-changed=MENINX_BUILD");
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    let stamp = std::env::var("MENINX_BUILD")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| git(&["log", "-1", "--format=%h %ct"]))
        .unwrap_or_else(|| "unknown 0".to_owned());
    println!("cargo:rustc-env=MENINX_BUILD={stamp}");
    // A new commit (HEAD moves, its branch moves, refs get packed) stamps again.
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={}", Path::new(&dir).join("HEAD").display());
    }
    if let Some(common) = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
        let common = Path::new(&common);
        println!("cargo:rerun-if-changed={}", common.join("packed-refs").display());
        if let Some(head) = git(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={}", common.join(head).display());
        }
    }
}
