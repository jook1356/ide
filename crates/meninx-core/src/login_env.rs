//! The login shell's environment, for a server started outside a terminal (macOS / Linux).
//!
//! An app started from Finder / the Dock (or a desktop launcher) inherits launchd's minimal
//! environment (`PATH=/usr/bin:/bin:/usr/sbin:/sbin`), so `claude`, `codex`, `gh`, Homebrew's `git`
//! and `node` are not found. The server reads the user's login shell environment once
//! (`$SHELL -i -l -c env`, bounded by [`TIMEOUT`]) and puts it on every program it starts:
//! [`LaunchEnv::from_process`](crate::LaunchEnv::from_process) resolves programs on its `PATH`,
//! [`command`] / [`apply`] set it on child processes (agents, shells, git, `gh`).
//!
//! Windows: off ([`enable`] does nothing, [`vars`] is empty): programs see the server's own
//! environment, as before. `MENINX_LOGIN_ENV=0` turns it off elsewhere too.

use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Longest wait for the login shell (a slow `.zshrc` with nvm / conda takes a second or two).
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// `MENINX_LOGIN_ENV=0` turns the login environment off.
pub const ENV_SWITCH: &str = "MENINX_LOGIN_ENV";

/// Marks the start and end of `env`'s output among whatever the shell's start files print.
#[cfg_attr(not(unix), allow(dead_code))] // read only on Unix; unit-tested everywhere
const MARK: &str = "__MENINX_LOGIN_ENV_7f3a__";

/// Variables that describe the shell process itself rather than the user's setup.
#[cfg_attr(not(unix), allow(dead_code))] // read only on Unix; unit-tested everywhere
const SKIP: &[&str] = &[
    "_",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "TERM",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TERM_SESSION_ID",
    "COLORTERM",
    "PS1",
    "PS2",
    "PS3",
    "PS4",
];

static ENABLED: AtomicBool = AtomicBool::new(false);
static VARS: OnceLock<Vec<(OsString, OsString)>> = OnceLock::new();

/// Turn the login environment on (off Windows, unless `MENINX_LOGIN_ENV=0`) and start reading
/// it on a background thread, so the first program start does not wait for the whole shell.
/// Called once by the server daemon; tests and the app never call it.
pub fn enable() {
    if cfg!(windows) {
        return;
    }
    if std::env::var_os(ENV_SWITCH).is_some_and(|v| v == "0") {
        tracing::info!("login shell environment: off ({ENV_SWITCH}=0)");
        return;
    }
    ENABLED.store(true, Ordering::SeqCst);
    let _ = std::thread::Builder::new()
        .name("login-env".into())
        .spawn(|| {
            vars();
        });
}

/// The login shell's variables that differ from the server's own (empty when off or when the
/// shell could not be read). Blocks until the first read is done (at most about [`TIMEOUT`]).
pub fn vars() -> &'static [(OsString, OsString)] {
    if !ENABLED.load(Ordering::SeqCst) {
        return &[];
    }
    VARS.get_or_init(read)
}

/// One login-shell variable (only those that differ from the server's own).
pub fn var(name: &str) -> Option<&'static OsStr> {
    vars()
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_os_str())
}

/// Put the login environment on `cmd` (before the caller's own `env` calls, which win).
pub fn apply(cmd: &mut Command) -> &mut Command {
    cmd.envs(vars().iter().map(|(k, v)| (k, v)))
}

/// `Command::new(program)` with the login environment. On Unix a `PATH` set on the command is
/// also where a bare program name (`git`) is looked up.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    apply(&mut cmd);
    cmd
}

#[cfg(unix)]
fn read() -> Vec<(OsString, OsString)> {
    use std::os::unix::ffi::OsStringExt;
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let started = std::time::Instant::now();
    let out = match run_shell(&shell) {
        Ok(out) => out,
        Err(e) => {
            tracing::warn!(
                "login shell environment: {} failed ({e}); programs get the server's own",
                shell.to_string_lossy()
            );
            return Vec::new();
        }
    };
    let Some(parsed) = parse(&out) else {
        tracing::warn!(
            "login shell environment: no output from {} ({} bytes); programs get the server's own",
            shell.to_string_lossy(),
            out.len()
        );
        return Vec::new();
    };
    let parsed: Vec<(OsString, OsString)> = parsed
        .into_iter()
        .map(|(k, v)| (OsString::from_vec(k), OsString::from_vec(v)))
        .collect();
    let vars = changed(parsed, |k| std::env::var_os(k));
    let path = vars
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.to_string_lossy().into_owned());
    tracing::info!(
        "login shell environment: {} variables differ from the server's ({} in {} ms); PATH {}",
        vars.len(),
        shell.to_string_lossy(),
        started.elapsed().as_millis(),
        path.as_deref().unwrap_or("unchanged"),
    );
    vars
}

#[cfg(not(unix))]
fn read() -> Vec<(OsString, OsString)> {
    Vec::new()
}

/// Run `shell -i -l -c <print env between marks>` with no input, killed after [`TIMEOUT`].
/// Interactive (`-i`) as well as login: many people set `PATH` in `.zshrc` / `.bashrc` (nvm,
/// Homebrew's hint for bash), which a login shell alone does not read.
#[cfg(unix)]
fn run_shell(shell: &OsStr) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    // `env -0` (NUL-separated; values may hold newlines) where supported, else plain `env`.
    // `||` and `printf` work in sh, bash, zsh and fish 3.
    let script = format!(
        "printf '%s' '{MARK}'; command env -0 2>/dev/null || command env; printf '%s' '{MARK}'"
    );
    let mut child = Command::new(shell)
        .args(["-i", "-l", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Its own process group: an interactive shell must not take over the job control of a
        // terminal the server may have been started from.
        .process_group(0)
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let r = stdout.read_to_end(&mut buf).map(|_| buf);
        let _ = tx.send(r);
    });
    match rx.recv_timeout(TIMEOUT) {
        Ok(r) => {
            let _ = child.wait();
            r
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("no answer within {} s", TIMEOUT.as_secs()),
            ))
        }
    }
}

/// `env`'s variables from the shell's output: the part between the first and the last mark,
/// NUL-separated (`env -0`) or else one `NAME=value` per line (a line without a valid name
/// continues the previous value). `None` without both marks.
#[cfg_attr(not(unix), allow(dead_code))] // read only on Unix; unit-tested everywhere
fn parse(out: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let mark = MARK.as_bytes();
    let start = find(out, mark)? + mark.len();
    let end = start + rfind(&out[start..], mark)?;
    let body = &out[start..end];
    let mut vars: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    if body.contains(&0) {
        for entry in body.split(|b| *b == 0) {
            if let Some((k, v)) = split_entry(entry) {
                vars.push((k.to_vec(), v.to_vec()));
            }
        }
    } else {
        let body = body.strip_suffix(b"\n").unwrap_or(body);
        for line in body.split(|b| *b == b'\n') {
            match split_entry(line) {
                Some((k, v)) => vars.push((k.to_vec(), v.to_vec())),
                None => {
                    if let Some((_, v)) = vars.last_mut() {
                        v.push(b'\n');
                        v.extend_from_slice(line);
                    }
                }
            }
        }
    }
    Some(vars)
}

/// `NAME=value` with a shell-variable name.
#[cfg_attr(not(unix), allow(dead_code))] // read only on Unix; unit-tested everywhere
fn split_entry(entry: &[u8]) -> Option<(&[u8], &[u8])> {
    let eq = entry.iter().position(|b| *b == b'=')?;
    let (k, v) = (&entry[..eq], &entry[eq + 1..]);
    let valid = !k.is_empty()
        && !k[0].is_ascii_digit()
        && k.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_');
    valid.then_some((k, v))
}

#[cfg_attr(not(unix), allow(dead_code))] // read only on Unix; unit-tested everywhere
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg_attr(not(unix), allow(dead_code))] // read only on Unix; unit-tested everywhere
fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// The variables worth setting: not about the shell process ([`SKIP`]), not Meninx's own
/// (`MENINX_*`: the server's values win), and different from what the server already has.
#[cfg_attr(not(unix), allow(dead_code))] // read only on Unix; unit-tested everywhere
fn changed(
    vars: Vec<(OsString, OsString)>,
    current: impl Fn(&OsStr) -> Option<OsString>,
) -> Vec<(OsString, OsString)> {
    vars.into_iter()
        .filter(|(k, v)| {
            let name = k.to_string_lossy();
            !SKIP.contains(&name.as_ref())
                && !name.starts_with("MENINX_")
                && current(k).as_deref() != Some(v.as_os_str())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(body: &str) -> Vec<u8> {
        format!("Welcome to zsh!\n{MARK}{body}{MARK}\nbye\n").into_bytes()
    }

    fn pairs(v: Vec<(Vec<u8>, Vec<u8>)>) -> Vec<(String, String)> {
        v.into_iter()
            .map(|(k, v)| (String::from_utf8(k).unwrap(), String::from_utf8(v).unwrap()))
            .collect()
    }

    #[test]
    fn parses_nul_separated_env() {
        let out = wrap("PATH=/opt/homebrew/bin:/usr/bin\0MULTI=a\nb=c\0EMPTY=\0");
        assert_eq!(
            pairs(parse(&out).unwrap()),
            [
                ("PATH".into(), "/opt/homebrew/bin:/usr/bin".into()),
                ("MULTI".into(), "a\nb=c".into()),
                ("EMPTY".into(), String::new()),
            ]
        );
    }

    #[test]
    fn parses_line_env_with_continuations() {
        let out = wrap("PATH=/usr/local/bin:/bin\nMULTI=a\n  second line\nHOME=/Users/x\n");
        assert_eq!(
            pairs(parse(&out).unwrap()),
            [
                ("PATH".into(), "/usr/local/bin:/bin".into()),
                ("MULTI".into(), "a\n  second line".into()),
                ("HOME".into(), "/Users/x".into()),
            ]
        );
    }

    #[test]
    fn rc_noise_and_missing_marks() {
        // Output of start files outside the marks is ignored; a mark inside a value is kept.
        let out = format!("junk {MARK}X=1\0Y={MARK}\0{MARK} junk").into_bytes();
        assert_eq!(
            pairs(parse(&out).unwrap()),
            [("X".into(), "1".into()), ("Y".into(), MARK.into())]
        );
        assert!(parse(b"no marks here").is_none());
        assert!(parse(format!("only one {MARK}").as_bytes()).is_none());
        // Invalid names are not variables.
        assert_eq!(split_entry(b"1X=a"), None);
        assert_eq!(split_entry(b"=a"), None);
        assert_eq!(split_entry(b"A-B=a"), None);
        assert_eq!(split_entry(b"A_1=a=b"), Some((&b"A_1"[..], &b"a=b"[..])));
    }

    #[test]
    fn keeps_only_changed_user_variables() {
        let vars = [
            "PATH=/opt/homebrew/bin:/usr/bin",
            "HOME=/Users/x",
            "PWD=/",
            "SHLVL=2",
            "MENINX_DATA_DIR=/x",
            "NVM_DIR=/Users/x/.nvm",
        ]
        .iter()
        .map(|e| {
            let (k, v) = e.split_once('=').unwrap();
            (OsString::from(k), OsString::from(v))
        })
        .collect();
        let current = |k: &OsStr| match k.to_str() {
            Some("PATH") => Some("/usr/bin:/bin".into()),
            Some("HOME") => Some("/Users/x".into()),
            _ => None,
        };
        let kept: Vec<String> = changed(vars, current)
            .into_iter()
            .map(|(k, _)| k.into_string().unwrap())
            .collect();
        assert_eq!(kept, ["PATH", "NVM_DIR"]);
    }

    #[test]
    fn off_by_default() {
        // Tests never call `enable`: programs get the process environment only.
        assert!(vars().is_empty());
        assert!(var("PATH").is_none());
        let cmd = command("git");
        assert_eq!(cmd.get_envs().count(), 0);
    }

    /// The real login shell (Unix): `PATH` read from `$SHELL`, when one is set.
    #[cfg(unix)]
    #[test]
    fn reads_real_login_shell() {
        if std::env::var_os("SHELL").is_none() {
            return;
        }
        let out = run_shell(&std::env::var_os("SHELL").unwrap()).unwrap();
        let vars = parse(&out).expect("marks in the shell's output");
        assert!(
            vars.iter().any(|(k, _)| k == b"PATH"),
            "{}",
            String::from_utf8_lossy(&out)
        );
    }
}
