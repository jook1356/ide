//! Start the daemon in the user's desktop session when the `--stdio` relay runs outside it.
//!
//! The daemon is per user and the first relay to find none starts it; every later client (the
//! app on the desktop included) shares it. When that first relay came in over SSH, the daemon
//! and everything it runs (terminals, agents, `gh auth login`, `xdg-open`) lived outside the
//! desktop: on Windows in session 0 (no visible desktop: a browser `gh` opens never shows,
//! seen 2026-12-01), on Linux without `DISPLAY` / `WAYLAND_DISPLAY`, on macOS outside the GUI
//! launchd domain. So when this user is logged in on the desktop, the relay asks the desktop
//! to start the daemon instead:
//!
//! - Windows: the desktop's explorer starts it (`ShellWindows` COM -> `IShellDispatch2::
//!   ShellExecute`), only when the relay is in session 0 and the console session is this user's.
//! - Linux: `systemd-run --user` when the relay has no display but the user's systemd manager
//!   has one (a desktop imported `DISPLAY` / `WAYLAND_DISPLAY` into it).
//! - macOS: a LaunchAgent of this user (`launchctl bootstrap` + `kickstart` in `gui/<uid>`)
//!   when the relay came in over SSH.
//!
//! The started daemon does not inherit the relay's environment, so the relay's `MENINX_*`
//! variables are passed as `--env NAME=VALUE` arguments ([`env_args`], applied by `main`).
//! Anything that does not work falls back to the plain detached start (`daemon::spawn_daemon`).
//! `MENINX_DESKTOP_DAEMON=0` turns this off; it is also off inside a Meninx session and in tests.

use std::io;
use std::path::Path;

/// `0` = never start the daemon through the desktop.
pub const OPT_OUT_ENV: &str = "MENINX_DESKTOP_DAEMON";

/// Prefix of the environment variables passed on to a daemon started through the desktop.
pub const FORWARD_PREFIX: &str = "MENINX_";

/// Start `exe --daemon` in this user's desktop session if the relay runs outside it, listening on
/// `socket` (the relay's [`crate::socket_name`]: passed on as `MENINX_SERVER_SOCKET`, since the
/// daemon would compute it from an environment of its own, e.g. another `TMPDIR` for a long Unix
/// socket path). `Ok(true)`: asked the desktop to start it (its pid is not known); `Ok(false)`:
/// not applicable (already on the desktop, no desktop of this user, turned off); `Err`: tried and
/// failed.
pub fn spawn_daemon(exe: &Path, socket: &str) -> io::Result<bool> {
    if !enabled() {
        return Ok(false);
    }
    let mut args = vec!["--daemon".to_owned()];
    let vars = std::env::vars_os()
        .filter(|(k, _)| k != crate::SOCKET_ENV)
        .chain([(crate::SOCKET_ENV.into(), socket.into())]);
    args.extend(env_args(vars));
    imp::spawn(exe, &args)
}

fn enabled() -> bool {
    let off = std::env::var(OPT_OUT_ENV).is_ok_and(|v| v.trim() == "0");
    // A relay inside a Meninx session (an agent's tool, a test) belongs to that session's own
    // test daemon, never to the user's desktop.
    let nested = std::env::var_os("MENINX_SESSION_ID").is_some_and(|v| !v.is_empty())
        || std::env::var_os("MENINX_TEST_TMP").is_some_and(|v| !v.is_empty());
    !off && !nested
}

/// Whether `name` is passed on: a `MENINX_*` setting, not the opt-out switch, not a session's
/// or the agent bridge's own variable, and nothing secret (a command line is visible in the
/// process list).
fn forwarded(name: &str) -> bool {
    const SECRET: [&str; 4] = ["TOKEN", "SECRET", "PASS", "KEY"];
    const SCOPED: [&str; 3] = ["MENINX_SESSION_", "MENINX_AGENT_", "MENINX_ASKPASS"];
    name.starts_with(FORWARD_PREFIX)
        && name != OPT_OUT_ENV
        && !SCOPED.iter().any(|p| name.starts_with(p))
        && !SECRET.iter().any(|s| name.contains(s))
}

/// `--env NAME=VALUE` pairs for the [`forwarded`] variables of `vars`.
pub fn env_args(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<String> {
    let mut pairs: Vec<(String, String)> = vars
        .into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, _)| forwarded(k))
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .flat_map(|(k, v)| ["--env".to_owned(), format!("{k}={v}")])
        .collect()
}

/// The `--env NAME=VALUE` pairs of a daemon's command line that `main` applies ([`forwarded`]
/// names only, so a command line cannot change `PATH` or the like).
pub fn parse_env_args(args: &[String]) -> Vec<(String, String)> {
    args.windows(2)
        .filter(|w| w[0] == "--env")
        .filter_map(|w| w[1].split_once('='))
        .filter(|(k, _)| forwarded(k))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;

    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IDispatch, IServiceProvider,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        CSIDL_DESKTOP, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
        SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows::core::{BSTR, Interface};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{LookupAccountNameW, SID_NAME_USE};
    use windows_sys::Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTSDomainName, WTSFreeMemory,
        WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTSUserName,
    };

    pub fn spawn(exe: &Path, args: &[String]) -> io::Result<bool> {
        if current_session()? != 0 {
            return Ok(false);
        }
        // SAFETY: no arguments; returns 0xFFFFFFFF when no session is attached to the console.
        let console = unsafe { WTSGetActiveConsoleSessionId() };
        if console == u32::MAX || console == 0 {
            return Ok(false);
        }
        // `ShellWindows` runs as the console's interactive user: only ask it when that is us.
        let mine = crate::pipe_acl::current_user_sid()?;
        match session_user_sid(console) {
            Some(sid) if sid.eq_ignore_ascii_case(&mine) => {}
            _ => return Ok(false),
        }
        let file = exe.to_string_lossy().into_owned();
        let params = args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ");
        // COM on a thread of its own: the caller is a tokio worker.
        std::thread::spawn(move || shell_execute(&file, &params))
            .join()
            .map_err(|_| io::Error::other("desktop start panicked"))??;
        Ok(true)
    }

    fn current_session() -> io::Result<u32> {
        let mut id = 0u32;
        // SAFETY: `id` is a valid out pointer for the call.
        if unsafe { ProcessIdToSessionId(std::process::id(), &mut id) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(id)
    }

    /// One string of a session (`WTSUserName`, `WTSDomainName`).
    fn session_string(session: u32, class: i32) -> Option<String> {
        let mut buf: windows_sys::core::PWSTR = std::ptr::null_mut();
        let mut bytes = 0u32;
        // SAFETY: on success `buf` points to a NUL-terminated wide string of `bytes` bytes,
        // allocated by WTS and freed with `WTSFreeMemory` after it is copied.
        unsafe {
            if WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                session,
                class,
                &mut buf,
                &mut bytes,
            ) == 0
                || buf.is_null()
            {
                return None;
            }
            let n = (0..).take_while(|&i| *buf.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(buf, n));
            WTSFreeMemory(buf.cast());
            Some(s)
        }
    }

    /// The string SID of the user logged on in `session`, if any.
    fn session_user_sid(session: u32) -> Option<String> {
        let user = session_string(session, WTSUserName)?;
        if user.is_empty() {
            return None;
        }
        let domain = session_string(session, WTSDomainName).unwrap_or_default();
        let account: Vec<u16> = if domain.is_empty() {
            user
        } else {
            format!("{domain}\\{user}")
        }
        .encode_utf16()
        .chain(Some(0))
        .collect();
        // u64 words keep the SID buffer aligned.
        let mut sid = vec![0u64; 16];
        let mut sid_len = (sid.len() * 8) as u32;
        let mut dom = vec![0u16; 256];
        let mut dom_len = dom.len() as u32;
        let mut use_: SID_NAME_USE = 0;
        // SAFETY: every buffer is valid for the length passed with it; `account` is
        // NUL-terminated. The string from `ConvertSidToStringSidW` is NUL-terminated and freed
        // with `LocalFree` after it is copied.
        unsafe {
            if LookupAccountNameW(
                std::ptr::null(),
                account.as_ptr(),
                sid.as_mut_ptr().cast(),
                &mut sid_len,
                dom.as_mut_ptr(),
                &mut dom_len,
                &mut use_,
            ) == 0
            {
                return None;
            }
            let mut wide: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(sid.as_mut_ptr().cast(), &mut wide) == 0 {
                return None;
            }
            let n = (0..).take_while(|&i| *wide.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(wide, n));
            LocalFree(wide.cast());
            Some(s)
        }
    }

    /// Ask the desktop's explorer to run `file params` (hidden). The documented way to start a
    /// program as the desktop's shell would (Raymond Chen, "How can I launch an unelevated
    /// process from my elevated process?"): desktop folder view -> `Shell.Application`.
    fn shell_execute(file: &str, params: &str) -> io::Result<()> {
        // SAFETY: COM calls on this thread only, between `CoInitializeEx` and `CoUninitialize`;
        // every interface pointer is an owned `windows` wrapper released before uninitialising
        // (the inner block ends first). `VARIANT`s and `BSTR`s outlive the calls they are passed to.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .map_err(io::Error::other)?;
            let r = (|| -> windows::core::Result<()> {
                let windows: IShellWindows =
                    CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
                let loc = VARIANT::from(CSIDL_DESKTOP as i32);
                let empty = VARIANT::default();
                let mut hwnd = 0i32;
                let disp = windows.FindWindowSW(
                    &loc,
                    &empty,
                    SWC_DESKTOP,
                    &mut hwnd,
                    SWFO_NEEDDISPATCH,
                )?;
                let browser: IShellBrowser = disp
                    .cast::<IServiceProvider>()?
                    .QueryService(&SID_STopLevelBrowser)?;
                let view = browser.QueryActiveShellView()?;
                let folder: IShellFolderViewDual =
                    view.GetItemObject::<IDispatch>(SVGIO_BACKGROUND)?.cast()?;
                let shell: IShellDispatch2 = folder.Application()?.cast()?;
                shell.ShellExecute(
                    &BSTR::from(file),
                    &VARIANT::from(params),
                    &VARIANT::from(""),
                    &VARIANT::from("open"),
                    &VARIANT::from(0i32), // SW_HIDE
                )
            })();
            CoUninitialize();
            r.map_err(io::Error::other)
        }
    }

    /// One argument quoted for `CommandLineToArgvW` / the MSVC runtime.
    pub(super) fn quote(arg: &str) -> String {
        if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
            return arg.to_owned();
        }
        let mut out = String::from('"');
        let mut slashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                    out.push('"');
                    slashes = 0;
                }
                _ => {
                    out.extend(std::iter::repeat_n('\\', slashes));
                    out.push(c);
                    slashes = 0;
                }
            }
        }
        out.extend(std::iter::repeat_n('\\', slashes * 2));
        out.push('"');
        out
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};

    pub fn spawn(exe: &Path, args: &[String]) -> io::Result<bool> {
        let has = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        if has("DISPLAY") || has("WAYLAND_DISPLAY") {
            return Ok(false);
        }
        // The user manager's environment holds the desktop's display once a graphical session
        // imported it (GNOME, KDE and most compositors do).
        let Ok(out) = Command::new("systemctl")
            .args(["--user", "show-environment"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            return Ok(false);
        };
        let env = String::from_utf8_lossy(&out.stdout);
        let desktop = out.status.success()
            && env
                .lines()
                .any(|l| l.starts_with("DISPLAY=") || l.starts_with("WAYLAND_DISPLAY="));
        if !desktop {
            return Ok(false);
        }
        let status = Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet", "--"])
            .arg(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!("systemd-run --user: {status}")));
        }
        Ok(true)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};

    pub fn spawn(exe: &Path, args: &[String]) -> io::Result<bool> {
        // Started from the GUI side (the app), the relay is in the desktop already.
        if std::env::var_os("SSH_CONNECTION").is_none() && std::env::var_os("SSH_CLIENT").is_none()
        {
            return Ok(false);
        }
        let uid = run("id", &["-u"])?.trim().to_owned();
        let domain = format!("gui/{uid}");
        // No GUI domain: this user is not logged in on the desktop.
        if run("launchctl", &["print", &domain]).is_err() {
            return Ok(false);
        }
        let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("no HOME"))?;
        let mut argv = vec![exe.to_string_lossy().into_owned()];
        argv.extend(args.iter().cloned());
        let label = format!("dev.meninx.server.{:016x}", super::fnv(&argv.join("\0")));
        let dir = Path::new(&home).join("Library/LaunchAgents");
        std::fs::create_dir_all(&dir)?;
        let plist = dir.join(format!("{label}.plist"));
        let body = super::launch_agent_plist(&label, &argv);
        let target = format!("{domain}/{label}");
        if std::fs::read_to_string(&plist).ok().as_deref() != Some(body.as_str()) {
            std::fs::write(&plist, &body)?;
            let _ = run("launchctl", &["bootout", &target]);
        }
        // Loads it unless it is loaded already (then this fails, which is fine).
        let _ = run(
            "launchctl",
            &["bootstrap", &domain, &plist.to_string_lossy()],
        );
        run("launchctl", &["kickstart", &target])?;
        Ok(true)
    }

    fn run(program: &str, args: &[&str]) -> io::Result<String> {
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(format!(
                "{program} {}: {}",
                args.join(" "),
                out.status
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    pub fn spawn(_: &std::path::Path, _: &[String]) -> std::io::Result<bool> {
        Ok(false)
    }
}

/// FNV-1a, for a stable LaunchAgent label per command line.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// A LaunchAgent that runs `argv` on demand (no `RunAtLoad`, no `KeepAlive`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn launch_agent_plist(label: &str, argv: &[String]) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let args: String = argv
        .iter()
        .map(|a| format!("    <string>{}</string>\n", esc(a)))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{}</string>\n  \
         <key>ProgramArguments</key>\n  <array>\n{args}  </array>\n  \
         <key>ProcessType</key>\n  <string>Interactive</string>\n</dict>\n</plist>\n",
        esc(label)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn env_args_forward_only_meninx_vars() {
        let vars = [
            ("PATH", "/bin"),
            ("MENINX_DATA_DIR", "D:/data dir"),
            (OPT_OUT_ENV, "1"),
            ("MENINX_GH", "gh"),
            ("MENINX_AGENT_TOKEN", "secret"),
            ("MENINX_SESSION_ID", "s1"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let args = env_args(vars);
        assert_eq!(
            args,
            [
                "--env",
                "MENINX_DATA_DIR=D:/data dir",
                "--env",
                "MENINX_GH=gh"
            ]
        );
        let mut all = vec!["--daemon".to_owned()];
        all.extend(args);
        all.extend(["--env".to_owned(), "PATH=/evil".to_owned()]);
        assert_eq!(
            parse_env_args(&all),
            [
                ("MENINX_DATA_DIR".to_owned(), "D:/data dir".to_owned()),
                ("MENINX_GH".to_owned(), "gh".to_owned())
            ]
        );
    }

    #[test]
    fn plist_escapes_arguments() {
        let p = launch_agent_plist(
            "dev.meninx.server.1",
            &["/a b/meninx-server".into(), "x<&>".into()],
        );
        assert!(p.contains("<string>/a b/meninx-server</string>"));
        assert!(p.contains("<string>x&lt;&amp;&gt;</string>"));
        assert_ne!(fnv("a"), fnv("b"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_quoting() {
        use super::imp::quote;
        assert_eq!(quote("--daemon"), "--daemon");
        assert_eq!(
            quote("MENINX_DATA_DIR=C:\\a b\\"),
            "\"MENINX_DATA_DIR=C:\\a b\\\\\""
        );
        assert_eq!(quote("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quote(""), "\"\"");
    }
}
