//! Which `meninx-server` a host runs (`docs/remote-install.md`). `~/.meninx/server-path` names
//! one file and the newest build wins ([`meninx_proto::BuildId`]):
//!
//! - every `--stdio` relay registers its own file ([`register`], from `daemon::relay_stdio`),
//!   so a PC's Meninx app names its own server; an install by another PC's app places a copy
//!   in `~/.meninx/bin/<id>/` and registers it (`meninx-server register`);
//! - a relay that has to start the daemon starts the named file, so the daemon is the newest
//!   build whichever program the client ran;
//! - remote commands run the named file (`DEFAULT_REMOTE_COMMAND`, `WINDOWS_SERVER_COMMAND` of
//!   `meninx-client`). On Windows the file is in the OEM code page: `cmd.exe` reads it so.
//!
//! A running daemon is never replaced here: a newer build runs from the next daemon start (the
//! daemon exits when idle; 서버 재시작 / an install's restart end it).

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use meninx_proto::BuildId;

/// Replaces `~/.meninx` (tests).
pub const INSTALL_DIR_ENV: &str = "MENINX_INSTALL_DIR";

/// The pointer file's name in the install dir.
pub const POINTER_FILE: &str = "server-path";

/// Copies kept in `bin/` (the named one among them).
const KEEP: usize = 3;

/// `MENINX_INSTALL_DIR`, else `<home>/.meninx`.
pub fn install_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os(INSTALL_DIR_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join(".meninx"))
}

/// A relay may use and change the pointer: not with its own data dir (`MENINX_DATA_DIR`,
/// tests, a second instance) unless `MENINX_INSTALL_DIR` gives it its own install dir too.
pub fn enabled() -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    set(INSTALL_DIR_ENV) || !set(meninx_core::DATA_DIR_ENV)
}

/// The named server, if the file names one that exists.
pub fn pointed() -> Option<PathBuf> {
    let bytes = std::fs::read(install_dir()?.join(POINTER_FILE)).ok()?;
    let text = decode(&bytes);
    let p = PathBuf::from(text.lines().next()?.trim());
    p.is_file().then_some(p)
}

/// Name `exe` (build `mine`) unless the named server is newer, or the same build and not a copy
/// in `bin/` while `exe` is (an app's own server is preferred) -> the named server afterwards.
pub fn register(exe: &Path, mine: &BuildId) -> io::Result<PathBuf> {
    let dir = install_dir().ok_or_else(|| io::Error::other("no home dir"))?;
    let exe = std::path::absolute(exe)?;
    if let Some(cur) = pointed() {
        if same_file(&cur, &exe) {
            prune(&dir, &cur);
            return Ok(cur);
        }
        if let Some(theirs) = build_of(&cur) {
            let in_bin = |p: &Path| p.starts_with(dir.join("bin"));
            let keep = match mine.order(&theirs) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Equal => !in_bin(&cur) || in_bin(&exe),
                std::cmp::Ordering::Greater => false,
            };
            if keep {
                return Ok(cur);
            }
        }
    }
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{POINTER_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, encode(&exe.to_string_lossy())?)?;
    std::fs::rename(&tmp, dir.join(POINTER_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    tracing::info!("server-path -> {} ({})", exe.display(), mine.short());
    prune(&dir, &exe);
    Ok(exe)
}

/// `exe --version` (10 s at most).
fn build_of(exe: &Path) -> Option<BuildId> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(exe);
    cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if t.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let mut out = String::new();
    io::Read::read_to_string(child.stdout.as_mut()?, &mut out).ok()?;
    out.lines().find_map(BuildId::parse)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Remove old copies in `bin/`: all but the newest [`KEEP`] folders (`keep`'s always stays) and
/// the renamed-aside files of the old single-file install. The old `bin/meninx-server[.exe]`
/// stays: older apps' server command runs it. A file in use stays (Windows) and goes next time.
fn prune(dir: &Path, keep: &Path) {
    let bin = dir.join("bin");
    let Ok(entries) = std::fs::read_dir(&bin) else { return };
    let mut folders = Vec::new();
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !keep.starts_with(&path) {
                let time = e.metadata().and_then(|m| m.modified()).ok();
                folders.push((time, path));
            }
        } else if name.starts_with("meninx-server.exe.") && name.ends_with(".old") {
            let _ = std::fs::remove_file(&path);
        }
    }
    folders.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, path) in folders.into_iter().skip(KEEP - 1) {
        let _ = std::fs::remove_dir_all(&path);
    }
}

/// The pointer's bytes: UTF-8, on Windows the OEM code page (`cmd.exe`'s `for /f` reads that,
/// also with `chcp 65001`; seen 2026-11-30 with `C:\Users\사용자`).
fn encode(path: &str) -> io::Result<Vec<u8>> {
    #[cfg(windows)]
    {
        oem::encode(path).ok_or_else(|| io::Error::other(format!("{path}: not in the OEM code page")))
    }
    #[cfg(not(windows))]
    {
        Ok(path.as_bytes().to_vec())
    }
}

fn decode(bytes: &[u8]) -> String {
    #[cfg(windows)]
    {
        oem::decode(bytes)
    }
    #[cfg(not(windows))]
    {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(windows)]
mod oem {
    use windows_sys::Win32::Globalization::{
        CP_OEMCP, MultiByteToWideChar, WC_NO_BEST_FIT_CHARS, WideCharToMultiByte,
    };

    /// `None` when a character has no OEM form.
    pub fn encode(s: &str) -> Option<Vec<u8>> {
        let wide: Vec<u16> = s.encode_utf16().collect();
        if wide.is_empty() {
            return Some(Vec::new());
        }
        let len = i32::try_from(wide.len()).ok()?;
        let mut lossy = 0i32;
        // SAFETY: the buffers and their lengths match.
        unsafe {
            let n = WideCharToMultiByte(CP_OEMCP, WC_NO_BEST_FIT_CHARS, wide.as_ptr(), len, std::ptr::null_mut(), 0, std::ptr::null(), &mut lossy);
            if n <= 0 || lossy != 0 {
                return None;
            }
            let mut out = vec![0u8; n as usize];
            let n = WideCharToMultiByte(CP_OEMCP, WC_NO_BEST_FIT_CHARS, wide.as_ptr(), len, out.as_mut_ptr(), n, std::ptr::null(), &mut lossy);
            (n > 0 && lossy == 0).then(|| {
                out.truncate(n as usize);
                out
            })
        }
    }

    pub fn decode(bytes: &[u8]) -> String {
        let Ok(len) = i32::try_from(bytes.len()) else { return String::new() };
        if len == 0 {
            return String::new();
        }
        // SAFETY: the buffers and their lengths match.
        unsafe {
            let n = MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
            if n <= 0 {
                return String::new();
            }
            let mut wide = vec![0u16; n as usize];
            let n = MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), n);
            String::from_utf16_lossy(&wide[..n.max(0) as usize])
        }
    }

    #[cfg(test)]
    #[test]
    fn round_trip() {
        let p = r"C:\Users\someone\.meninx\bin\0123abcd\meninx-server.exe";
        assert_eq!(decode(&encode(p).unwrap()), p);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The pointer moves to newer builds only (fake servers: scripts printing a `--version`).
    #[test]
    fn newest_wins() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = std::env::temp_dir().join(format!("meninx-install-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let fake = |name: &str, line: &str| {
            let d = tmp.join("bin").join(name);
            std::fs::create_dir_all(&d).unwrap();
            let p = d.join("meninx-server");
            std::fs::write(&p, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        // SAFETY: this test alone uses the variable.
        unsafe { std::env::set_var(INSTALL_DIR_ENV, &tmp) };
        let old = fake("a", "meninx-server 0.1.0 (aaa 100)");
        let new = fake("b", "meninx-server 0.1.0 (bbb 200)");
        let b_old = BuildId::parse("meninx-server 0.1.0 (aaa 100)").unwrap();
        let b_new = BuildId::parse("meninx-server 0.1.0 (bbb 200)").unwrap();
        assert_eq!(register(&old, &b_old).unwrap(), old);
        assert_eq!(register(&new, &b_new).unwrap(), new);
        assert_eq!(register(&old, &b_old).unwrap(), new, "an older build does not take over");
        assert_eq!(pointed(), Some(new));
        unsafe { std::env::remove_var(INSTALL_DIR_ENV) };
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
