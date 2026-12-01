//! `cargo xtask package`: the app, its server and CEF's runtime files in one folder
//! (`<target>/package/meninx-<os>-<arch>/`, or `--out <dir>`), plus `<folder>.tar.gz` with `--tar`.
//! Made for Linux (docs/platforms.md "Packaging"); it works the same on Windows, where it is
//! checked. macOS needs an app bundle (`meninx.app`, CEF framework and helper apps): refused.
//!
//! The folder:
//! ```text
//! meninx[.exe], meninx-server[.exe]   the app and the server it starts from its own folder
//! libcef.so / libcef.dll, other CEF libraries, *.pak, icudtl.dat, *.bin, vk_swiftshader_icd.json
//! locales/                            CEF's locale packs
//! remote/                             the Linux servers for SSH installs, when built
//! CREDITS.html                        CEF's third-party licences
//! ```
//! The Linux binary finds `libcef.so` there through its `$ORIGIN` rpath (`meninx-app/build.rs`).
//! `chrome-sandbox` is left out: the app runs CEF without its sandbox (AGENTS.md).

use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Options {
    pub release: bool,
    /// Run `cargo app` first.
    pub build: bool,
    pub no_remote: bool,
    pub tar: bool,
    pub out: Option<PathBuf>,
}

pub fn run(o: &Options) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        return Err("macOS needs an app bundle (meninx.app), not a folder: see docs/platforms.md \
                    \"App bundle layout\""
            .into());
    }
    if o.build && !crate::build_app(o.release, o.no_remote) {
        return Err("the build failed".into());
    }
    let profile = crate::target_dir().join(if o.release { "release" } else { "debug" });
    let exe = std::env::consts::EXE_SUFFIX;
    let bins = [format!("meninx{exe}"), format!("meninx-server{exe}")];
    for b in &bins {
        if !profile.join(b).is_file() {
            return Err(format!("{} is missing (build with `cargo app` first)", profile.join(b).display()));
        }
    }
    let cef = find_cef(&profile).ok_or_else(|| {
        format!(
            "CEF's runtime files ({}) not found: set CEF_PATH or build once so cef-dll-sys downloads them",
            libcef_name()
        )
    })?;
    println!("CEF runtime files from {}", cef.display());

    let name = format!("meninx-{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let out = o.out.clone().unwrap_or_else(|| crate::target_dir().join("package").join(&name));
    if out.exists() {
        std::fs::remove_dir_all(&out).map_err(|e| format!("removing {}: {e}", out.display()))?;
    }
    std::fs::create_dir_all(&out).map_err(|e| format!("creating {}: {e}", out.display()))?;

    for b in &bins {
        copy(&profile.join(b), &out.join(b))?;
    }
    let mut n = 0;
    for entry in read_dir(&cef)? {
        let path = entry.path();
        let file = entry.file_name().to_string_lossy().into_owned();
        if path.is_file() && is_runtime_file(&file) {
            copy(&path, &out.join(&file))?;
            n += 1;
        }
    }
    let locales = cef.join("locales");
    if locales.is_dir() {
        copy_tree(&locales, &out.join("locales"))?;
    } else {
        eprintln!("warning: {} is missing: CEF falls back to en-US", locales.display());
    }
    let remote = profile.join("remote");
    if remote.is_dir() {
        copy_tree(&remote, &out.join("remote"))?;
    } else {
        eprintln!("warning: no {} (Linux servers for SSH installs): not in the package", remote.display());
    }
    println!("packaged {} with {n} CEF files: {}", bins.join(", "), out.display());

    if o.tar {
        let tar = out.with_file_name(format!("{}.tar.gz", file_name(&out)));
        let parent = out.parent().ok_or("the output folder has no parent")?;
        let ok = Command::new("tar")
            .arg("-czf")
            .arg(&tar)
            .arg("-C")
            .arg(parent)
            .arg(file_name(&out))
            .status()
            .map_err(|e| format!("tar: {e}"))?
            .success();
        if !ok {
            return Err("tar failed".into());
        }
        println!("archive: {}", tar.display());
    }
    Ok(())
}

fn libcef_name() -> &'static str {
    if cfg!(windows) { "libcef.dll" } else { "libcef.so" }
}

/// CEF's binary folder: `CEF_PATH` (also its versioned `<version>/<os_arch>/` layout), else the
/// copy cef-dll-sys downloaded under `<profile>/build/` (it has an `archive.json`), else the
/// runtime files cef-dll-sys copied into `<profile>/build/` or `<profile>/` (which one depends on
/// cargo's build-dir layout).
fn find_cef(profile: &Path) -> Option<PathBuf> {
    let has = |d: &Path| d.join(libcef_name()).is_file();
    let marked = |d: &Path| has(d) && d.join("archive.json").is_file();
    if let Some(p) = std::env::var_os("CEF_PATH").filter(|v| !v.is_empty()).map(PathBuf::from) {
        if let Some(d) = find_below(&p, 2, &marked).or_else(|| has(&p).then(|| p.clone())) {
            return Some(d);
        }
        eprintln!("warning: CEF_PATH={} has no {}", p.display(), libcef_name());
    }
    let build = profile.join("build");
    find_below(&build, 5, &marked)
        .or_else(|| has(&build).then_some(build))
        .or_else(|| has(profile).then(|| profile.to_path_buf()))
}

/// The newest folder at most `depth` levels below `dir` (itself included) that passes `ok`.
fn find_below(dir: &Path, depth: usize, ok: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..=depth {
        let mut next = Vec::new();
        for d in level {
            if ok(&d) {
                found.push(d);
                continue;
            }
            if let Ok(rd) = std::fs::read_dir(&d) {
                next.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
        level = next;
    }
    let modified = |p: &PathBuf| p.join(libcef_name()).metadata().and_then(|m| m.modified()).ok();
    found.into_iter().max_by_key(modified)
}

/// A file CEF needs at run time (as opposed to its build files: headers, `libcef.lib`,
/// `CMakeLists.txt`, `archive.json`, `bootstrap*.exe`, `chrome-sandbox`).
fn is_runtime_file(name: &str) -> bool {
    let lib = if cfg!(windows) {
        name.ends_with(".dll")
    } else {
        name.starts_with("lib") && (name.ends_with(".so") || name.contains(".so."))
    };
    lib || name.ends_with(".pak")
        || name.ends_with(".dat")
        || name.ends_with(".bin")
        || name == "vk_swiftshader_icd.json"
        || name == "CREDITS.html"
}

fn read_dir(dir: &Path) -> Result<Vec<std::fs::DirEntry>, String> {
    std::fs::read_dir(dir)
        .and_then(|rd| rd.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("reading {}: {e}", dir.display()))
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to)
        .map(drop)
        .map_err(|e| format!("copying {} to {}: {e}", from.display(), to.display()))
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    for entry in read_dir(from)? {
        let path = entry.path();
        let dest = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &dest)?;
        } else {
            copy(&path, &dest)?;
        }
    }
    Ok(())
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_files() {
        for f in ["resources.pak", "chrome_100_percent.pak", "icudtl.dat", "v8_context_snapshot.bin"] {
            assert!(is_runtime_file(f), "{f}");
        }
        for f in ["CMakeLists.txt", "archive.json", "libcef.lib", "chrome-sandbox", "bootstrap.exe", "meninx.d"] {
            assert!(!is_runtime_file(f), "{f}");
        }
        if cfg!(windows) {
            assert!(is_runtime_file("libcef.dll") && is_runtime_file("vulkan-1.dll"));
        } else {
            assert!(is_runtime_file("libcef.so") && is_runtime_file("libvulkan.so.1"));
            assert!(!is_runtime_file("libmeninx_server.rlib"));
        }
    }

    #[test]
    fn finds_the_downloaded_cef() {
        let tmp = std::env::temp_dir().join(format!("meninx-xtask-pkg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dl = tmp.join("build").join("cef-dll-sys").join("abc").join("out").join("cef_os_arch");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join(libcef_name()), "").unwrap();
        std::fs::write(dl.join("archive.json"), "{}").unwrap();
        // The copies in `build/` itself lose against the marked download.
        std::fs::write(tmp.join("build").join(libcef_name()), "").unwrap();
        let marked = |d: &Path| d.join(libcef_name()).is_file() && d.join("archive.json").is_file();
        assert_eq!(find_below(&tmp.join("build"), 5, &marked), Some(dl.clone()));
        assert_eq!(find_below(&tmp.join("build"), 2, &marked), None, "too deep");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
