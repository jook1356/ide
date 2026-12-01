//! Identity of the server's OS user and the per-user local socket name.

use std::path::{Path, PathBuf};

use meninx_core::Paths;
use meninx_proto::UserInfo;

/// The OS user running this process.
pub fn current_user() -> UserInfo {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let name = var("USERNAME")
        .or_else(|| var("USER"))
        .or_else(|| var("LOGNAME"))
        .unwrap_or_else(|| "user".into());
    let id = if cfg!(windows) {
        match var("USERDOMAIN") {
            Some(d) => format!("{d}\\{name}"),
            None => name.clone(),
        }
    } else {
        name.clone()
    };
    UserInfo { name, id }
}

/// Environment variable overriding the local socket (pipe name or socket path).
pub const SOCKET_ENV: &str = "MENINX_SERVER_SOCKET";

/// The daemon's local socket: `\\.\pipe\meninx-server-<user>` on Windows, `<data>/meninx-server.sock`
/// elsewhere (or, when that path is too long for a Unix socket, `meninx-<user>-<hash>.sock` in a
/// temporary directory: [`unix_socket_path`]). With `MENINX_DATA_DIR` set, the pipe name gets a hash of the data dir so separate
/// data dirs (tests, custom setups) get separate daemons. `MENINX_SERVER_SOCKET` overrides it,
/// except inside an agent session (`MENINX_SESSION_ID` set): there it is the bridge's socket,
/// given to every process of the session, and an app or daemon started from the session (a
/// test with its own `MENINX_DATA_DIR`) would reach the user's daemon and could stop it (seen
/// 2026-11-24: an app script's server stop ended the user's sessions). The bridge's own
/// subcommands read it directly.
pub fn socket_name(paths: &Paths, user: &UserInfo) -> String {
    let in_session = std::env::var_os(crate::bridge::SESSION_ENV).is_some_and(|v| !v.is_empty());
    socket_name_in(paths, user, std::env::var(SOCKET_ENV).ok().filter(|_| !in_session))
}

fn socket_name_in(paths: &Paths, user: &UserInfo, explicit: Option<String>) -> String {
    if let Some(s) = explicit.filter(|s| !s.is_empty()) {
        return s;
    }
    if cfg!(windows) {
        let mut name = format!(r"\\.\pipe\meninx-server-{}", sanitize(&user.name));
        if std::env::var_os(meninx_core::DATA_DIR_ENV).is_some_and(|v| !v.is_empty()) {
            name.push_str(&format!(
                "-{:08x}",
                fnv(paths.root().to_string_lossy().as_bytes())
            ));
        }
        name
    } else {
        let tmp_dirs: Vec<PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR"]
            .iter()
            .filter_map(|k| std::env::var_os(k).filter(|v| !v.is_empty()))
            .map(PathBuf::from)
            .chain([PathBuf::from("/tmp")])
            .collect();
        unix_socket_path(paths.root(), &user.name, &tmp_dirs, SUN_PATH_MAX)
            .display()
            .to_string()
    }
}

/// Longest Unix socket path in bytes: `sockaddr_un.sun_path` (104 on macOS and the BSDs, 108 on
/// Linux) less its closing NUL.
pub const SUN_PATH_MAX: usize = if cfg!(any(target_os = "linux", target_os = "android")) {
    107
} else {
    103
};

/// `<data>/meninx-server.sock` when it fits in `max` bytes, else `meninx-<user>-<hash of the data
/// dir>.sock` in the first of `tmp_dirs` where it fits (`$XDG_RUNTIME_DIR`: per user on Linux;
/// `$TMPDIR`: per user on macOS; then `/tmp`). The app's `--stdio` relay and the daemon both call
/// [`socket_name`], so they agree; the hash keeps separate data dirs apart. The last directory is
/// used even when nothing fits (binding then fails with the path in the error).
pub fn unix_socket_path(data: &Path, user: &str, tmp_dirs: &[PathBuf], max: usize) -> PathBuf {
    let own = data.join("meninx-server.sock");
    if own.as_os_str().len() <= max {
        return own;
    }
    let file = format!(
        "meninx-{}-{:08x}.sock",
        sanitize(user),
        fnv(data.to_string_lossy().as_bytes())
    );
    let pick = tmp_dirs
        .iter()
        .map(|d| d.join(&file))
        .find(|p| p.as_os_str().len() <= max)
        .or_else(|| tmp_dirs.last().map(|d| d.join(&file)))
        .unwrap_or_else(|| own.clone());
    tracing::info!(
        "socket path {} is longer than {max} bytes: using {}",
        own.display(),
        pick.display()
    );
    pick
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn fnv(data: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in data {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(sanitize(r"dom\a b"), "dom_a_b");
        assert_eq!(sanitize("사용자"), "사용자");
        assert_ne!(fnv(b"a"), fnv(b"b"));
        let u = current_user();
        assert!(!u.name.is_empty());
    }

    #[test]
    fn long_unix_socket_paths_move_to_a_temp_dir() {
        let tmp = [PathBuf::from("/run/user/501"), PathBuf::from("/tmp")];
        // The default data dirs fit.
        let short = Path::new("/Users/me/Library/Application Support/dev.meninx.meninx");
        assert_eq!(
            unix_socket_path(short, "me", &tmp, 103),
            short.join("meninx-server.sock")
        );
        // Exactly at the limit still fits.
        let fits = PathBuf::from(format!("/{}", "x".repeat(103 - "/meninx-server.sock".len() - 1)));
        assert_eq!(fits.join("meninx-server.sock").as_os_str().len(), 103);
        assert_eq!(
            unix_socket_path(&fits, "me", &tmp, 103),
            fits.join("meninx-server.sock")
        );
        // A deep `MENINX_DATA_DIR` does not.
        let deep = PathBuf::from(format!("/Users/me/{}", "d".repeat(100)));
        let moved = unix_socket_path(&deep, "me a", &tmp, 103);
        let name = moved.file_name().unwrap().to_string_lossy().into_owned();
        assert!(moved.starts_with("/run/user/501"), "{}", moved.display());
        assert!(name.starts_with("meninx-me_a-") && name.ends_with(".sock"), "{name}");
        assert!(moved.as_os_str().len() <= 103);
        // Same data dir, same name (app and daemon agree); another data dir, another name.
        assert_eq!(unix_socket_path(&deep, "me a", &tmp, 103), moved);
        let other = PathBuf::from(format!("/Users/me/{}", "e".repeat(100)));
        assert_ne!(unix_socket_path(&other, "me a", &tmp, 103), moved);
        // A temp dir that is itself too long is skipped.
        let long_tmp = [PathBuf::from(format!("/{}", "t".repeat(100))), PathBuf::from("/tmp")];
        assert!(unix_socket_path(&deep, "me", &long_tmp, 103).starts_with("/tmp"));
    }

    #[test]
    fn explicit_socket_wins_unless_dropped() {
        let paths = Paths::new(std::env::temp_dir().join("meninx-user-socket-test"));
        let u = UserInfo { name: "me".into(), id: "1".into() };
        assert_eq!(socket_name_in(&paths, &u, Some("x".into())), "x");
        let own = socket_name_in(&paths, &u, None);
        assert_ne!(own, "x");
        assert_eq!(socket_name_in(&paths, &u, Some(String::new())), own, "empty = unset");
    }
}
