//! Running a bot's signal hook (`docs/bots.md`, "Hook"; model: `meninx_core::signal_hook`): the
//! user's own command decides which signals its bot is told. The signal watch
//! (`signals.rs`) hands it a batch of events ([`HookRun`]); here it is checked against what
//! the user allowed, run in the background with the batch as JSON on its standard input, and
//! its answer goes back to the watch ([`UserCtx::signal_hook_done`]).
//!
//! What is allowed is kept in `hook-trust.json` beside the profiles, not in a profile's
//! folder: an agent can edit a profile's files (`meninx_profile_edit`), and then the hook is
//! not run until the user allows it as it is now (`bot.hook_trust`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use meninx_core::signal::Signal;
use meninx_core::signal_hook::{BotHook, ChangeKind, HOOKS_DIR, Trust};
use meninx_proto::{BotHookChange, BotHookChangeKind, BotHookInfo, BotHookState, Notify, ProtoError};
use sha2::{Digest, Sha256};

use super::UserCtx;

/// How long a hook may take to answer.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The most files and bytes of a hooks folder.
const MAX_FILES: usize = 500;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// The most a hook's answer (and its error text) is read.
const MAX_OUTPUT: u64 = 1024 * 1024;
/// How deep the hooks folder is read.
const MAX_DEPTH: usize = 8;

/// One run of a bot's hook to start.
pub(super) struct HookRun {
    /// The bot's session id and its profile.
    pub bot: String,
    pub slug: String,
    pub command: String,
    /// What it decides about (none: a tick).
    pub events: Vec<Signal>,
    /// Its standard input.
    pub input: String,
}

/// How a hook's last run went, by profile.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct HookLast {
    /// Empty: it answered.
    pub error: String,
    pub ran_at: u64,
}

/// What became of a run.
pub(super) enum HookOutcome {
    /// Its standard output.
    Answered(String),
    /// Not as the user allowed it: not run.
    Untrusted,
    Failed(String),
}

/// One writer of `hook-trust.json` at a time.
static TRUST: Mutex<()> = Mutex::new(());

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every file of the hooks folder `dir` (paths with `/`) with its content's hash. A missing
/// folder has none. Hidden files count like any other: whatever the command could load is
/// part of what the user allows.
fn scan(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    fn walk(dir: &Path, rel: &str, depth: usize, total: &mut u64, out: &mut BTreeMap<String, String>) -> Result<(), String> {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        };
        for e in rd {
            let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
            let name = e.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            // Followed: a link's target is what would run.
            let meta = std::fs::metadata(e.path()).map_err(|e| format!("{path}: {e}"))?;
            if meta.is_dir() {
                if depth >= MAX_DEPTH {
                    return Err(format!("{path}: folders deeper than {MAX_DEPTH} levels"));
                }
                walk(&e.path(), &path, depth + 1, total, out)?;
            } else {
                *total += meta.len();
                if out.len() >= MAX_FILES || *total > MAX_BYTES {
                    return Err(format!(
                        "more than {MAX_FILES} files or {} MiB: keep data outside the hooks folder",
                        MAX_BYTES / 1024 / 1024
                    ));
                }
                let bytes = std::fs::read(e.path()).map_err(|e| format!("{path}: {e}"))?;
                out.insert(path, hex(&Sha256::digest(&bytes)));
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(dir, "", 0, &mut 0, &mut out)?;
    Ok(out)
}

/// One value for a command and its files: what the user is shown and allows.
fn token(command: &str, files: &BTreeMap<String, String>) -> String {
    let mut h = Sha256::new();
    h.update(command.trim().as_bytes());
    for (path, hash) in files {
        h.update([0]);
        h.update(path.as_bytes());
        h.update([0]);
        h.update(hash.as_bytes());
    }
    hex(&h.finalize())
}

fn load_trust(file: &Path) -> BTreeMap<String, Trust> {
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
            tracing::warn!("{}: not read ({e}): no hook is allowed", file.display());
            BTreeMap::new()
        }),
        Err(_) => BTreeMap::new(),
    }
}

impl UserCtx {
    fn hook_dir(&self, slug: &str) -> PathBuf {
        self.paths.configuration_dir(slug).join(HOOKS_DIR)
    }

    /// The hook of bot profile `slug` as the protocol shows it: its settings, whether it is as
    /// the user allowed it, and how its last run went.
    pub(crate) fn hook_info(&self, slug: &str, hook: &BotHook) -> BotHookInfo {
        let dir = self.hook_dir(slug);
        let mut info = BotHookInfo {
            command: hook.command.clone(),
            tick: hook.tick,
            dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let Some(command) = hook.command() else {
            // No command yet: the files that wait for one are shown all the same.
            info.files = scan(&dir).map(|f| f.into_keys().collect()).unwrap_or_default();
            return info;
        };
        if let Some(last) = self.signals.lock().unwrap().hook_last(slug) {
            info.error = last.error;
            info.ran_at = last.ran_at;
        }
        let files = match scan(&dir) {
            Ok(f) => f,
            Err(e) => {
                info.state = BotHookState::Unreadable;
                info.error = e;
                return info;
            }
        };
        info.files = files.keys().cloned().collect();
        info.token = token(command, &files);
        let trust = load_trust(&self.paths.hook_trust_file()).remove(slug).unwrap_or_default();
        let (command_changed, changes) = trust.changes(command, &files);
        info.state = if !command_changed && changes.is_empty() {
            BotHookState::Trusted
        } else {
            BotHookState::Untrusted
        };
        info.command_changed = command_changed;
        info.changes = changes
            .into_iter()
            .map(|c| BotHookChange {
                path: c.path,
                kind: match c.kind {
                    ChangeKind::Changed => BotHookChangeKind::Changed,
                    ChangeKind::Added => BotHookChangeKind::Added,
                    ChangeKind::Removed => BotHookChangeKind::Removed,
                },
            })
            .collect();
        info
    }

    /// `bot.hook_trust`: allow the hook of bot profile `slug` as it is now, when that is what
    /// `seen` (a `BotHookInfo::token`) describes.
    pub(crate) fn hook_trust(&self, slug: &str, seen: &str) -> Result<(), ProtoError> {
        let hook = {
            let store = self.configs.lock().unwrap();
            let c = store.require(slug).map_err(|e| super::core_error(&e))?;
            c.bot.as_ref().map(|b| b.hook.clone()).unwrap_or_default()
        };
        let changed = || ProtoError::new("hook-changed");
        let command = hook.command().ok_or_else(changed)?;
        let files = scan(&self.hook_dir(slug)).map_err(|_| changed())?;
        if token(command, &files) != seen {
            return Err(changed());
        }
        {
            let _one = TRUST.lock().unwrap();
            let file = self.paths.hook_trust_file();
            let mut all = load_trust(&file);
            all.insert(slug.to_owned(), Trust { command: command.to_owned(), files });
            let text = serde_json::to_vec_pretty(&all).map_err(|e| ProtoError::new("io").arg("detail", e.to_string()))?;
            let tmp = file.with_extension("json.tmp");
            std::fs::write(&tmp, text)
                .and_then(|()| std::fs::rename(&tmp, &file))
                .map_err(|e| ProtoError::new("io").arg("detail", e.to_string()))?;
        }
        self.signals.lock().unwrap().hook_forget(slug);
        self.audit("bot.hook_trust", &format!("{slug} {}", &seen[..seen.len().min(12)]));
        self.notify(Notify::ConfigurationsChanged);
        Ok(())
    }

    /// `bot.hook_import`: copy the text file `path` into the hooks folder of bot profile
    /// `slug` (a change of the profile like any other, kept in its history), replacing one of
    /// that name. A profile without a hook command gets one that runs the file. Nothing is
    /// allowed by this: the hook waits for the user's approval as after every change.
    pub(crate) fn hook_import(&self, slug: &str, path: &str) -> Result<(), ProtoError> {
        use meninx_core::profile_files::{self, EditOp};
        use meninx_core::profile_history::{ChangeNote, ChangeSource};
        let failed = |detail: String| ProtoError::new("hook-import").arg("detail", detail);
        let src = Path::new(path.trim());
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|_| src.is_absolute())
            .ok_or_else(|| failed(format!("{path}: not a file's path")))?;
        let size = std::fs::metadata(src).map_err(|e| failed(format!("{path}: {e}")))?;
        if !size.is_file() || size.len() > profile_files::MAX_FILE as u64 {
            return Err(failed(format!("{name}: not a file of at most {} KiB", profile_files::MAX_FILE / 1024)));
        }
        let content = std::fs::read(src)
            .map_err(|e| failed(format!("{path}: {e}")))
            .and_then(|b| String::from_utf8(b).map_err(|_| failed(format!("{name}: not a text file (UTF-8)"))))?;
        let rel = format!("{HOOKS_DIR}/{name}");
        {
            let mut store = self.configs.lock().unwrap();
            let c = store.require(slug).map_err(|e| super::core_error(&e))?.clone();
            let Some(bot) = c.bot.clone() else {
                return Err(failed("not a bot profile".to_owned()));
            };
            let dir = store.folder(slug).map_err(|e| super::core_error(&e))?;
            let rev = profile_files::read(&dir, &rel).ok().map(|(_, rev)| rev);
            let note = ChangeNote::new(ChangeSource::Ui, format!("Add hook file {name}"));
            match store.edit_files(slug, &[EditOp::Write { path: rel, content, rev }], &note) {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return Err(failed(e.to_string())),
                Err(e) => return Err(super::core_error(&e)),
            }
            if bot.hook.command().is_none() {
                let hook = BotHook { command: meninx_proto::agents::suggested_hook_command(&name), ..bot.hook.clone() };
                let c = store.require(slug).map_err(|e| super::core_error(&e))?.clone();
                store
                    .update(meninx_core::Configuration { bot: Some(meninx_core::BotSettings { hook, ..bot }), ..c })
                    .map_err(|e| super::core_error(&e))?;
            }
        }
        self.audit("bot.hook_import", &format!("{slug} {name}"));
        self.configuration_changed(slug);
        Ok(())
    }

    /// Run a bot's hook in the background; the answer goes to [`Self::signal_hook_done`].
    pub(super) fn signal_hook_run(&self, run: HookRun) {
        let Some(me) = self.this.get().cloned() else {
            self.signal_hook_done(run, HookOutcome::Failed("the server is not ready".to_owned()));
            return;
        };
        let spawned = std::thread::Builder::new().name("signal-hook".into()).spawn(move || {
            let Some(c) = me.upgrade() else {
                return;
            };
            let outcome = c.hook_outcome(&run);
            c.signal_hook_done(run, outcome);
        });
        if let Err(e) = spawned {
            tracing::warn!("signal hook: no thread: {e}");
        }
    }

    fn hook_outcome(&self, run: &HookRun) -> HookOutcome {
        let dir = self.hook_dir(&run.slug);
        let files = match scan(&dir) {
            Ok(f) => f,
            Err(e) => return HookOutcome::Failed(e),
        };
        let trusted = load_trust(&self.paths.hook_trust_file())
            .get(&run.slug)
            .is_some_and(|t| t.allows(&run.command, &files));
        if !trusted {
            return HookOutcome::Untrusted;
        }
        let state = self.paths.hook_state_dir(&run.slug);
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::create_dir_all(&state)) {
            return HookOutcome::Failed(format!("its folders are not there: {e}"));
        }
        let mut env: Vec<(OsString, OsString)> = self
            .profile_secrets(&run.slug)
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        env.extend([
            ("MENINX_HOOK_STATE".into(), state.into_os_string()),
            ("MENINX_BOT_SESSION".into(), run.bot.clone().into()),
            ("MENINX_PROFILE".into(), run.slug.clone().into()),
            // Python: no cache files in the hooks folder (they would be changes of it), and
            // UTF-8 on its pipes whatever the system's code page is.
            ("PYTHONDONTWRITEBYTECODE".into(), "1".into()),
            ("PYTHONUTF8".into(), "1".into()),
            ("PYTHONIOENCODING".into(), "utf-8".into()),
        ]);
        if let Some(p) = &self.launch_env.path {
            env.push(("PATH".into(), p.clone()));
        }
        if let Some(p) = &self.launch_env.pathext {
            env.push(("PATHEXT".into(), p.clone()));
        }
        match run_command(&dir, &run.command, self.launch_env.comspec.as_deref(), &run.input, env) {
            Ok(out) => HookOutcome::Answered(out),
            Err(e) => HookOutcome::Failed(e),
        }
    }
}

/// `command` as the system's shell runs it.
fn shell(command: &str, comspec: Option<&std::ffi::OsStr>) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(comspec.unwrap_or(std::ffi::OsStr::new("cmd.exe")));
        // As typed: cmd's own quoting rules, not the C runtime's.
        cmd.raw_arg(format!("/D /S /C \"{command}\""));
        cmd.creation_flags(meninx_core::background::no_window_flags());
        cmd
    }
    #[cfg(not(windows))]
    {
        let _ = comspec;
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd
    }
}

/// End a hook that did not answer, with what it started.
fn kill(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(meninx_core::background::no_window_flags())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Run `command` in `dir` with `input` on its standard input and return its standard output.
fn run_command(
    dir: &Path,
    command: &str,
    comspec: Option<&std::ffi::OsStr>,
    input: &str,
    env: Vec<(OsString, OsString)>,
) -> Result<String, String> {
    let mut cmd = shell(command, comspec);
    cmd.current_dir(dir)
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("it did not start: {e}"))?;
    let reader = |r: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(r) = r {
                let _ = r.take(MAX_OUTPUT).read_to_end(&mut buf);
            }
            let _ = tx.send(buf);
        });
        rx
    };
    let out = reader(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = reader(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_owned();
        // A hook that does not read its input must not block the write.
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                kill(&mut child);
                return Err(format!("no answer in {} seconds: it was stopped", TIMEOUT.as_secs()));
            }
            Err(e) => {
                kill(&mut child);
                return Err(format!("it was lost: {e}"));
            }
        }
    };
    // Something it started may hold the pipes open: what came so far is the answer.
    let grace = Duration::from_secs(2);
    let out = out.recv_timeout(grace).unwrap_or_default();
    let err = err.recv_timeout(grace).unwrap_or_default();
    if !status.success() {
        let text = String::from_utf8_lossy(&err);
        let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(3)..].join(" / ");
        let code = status.code().map_or_else(|| "a signal".to_owned(), |c| format!("exit code {c}"));
        return Err(if tail.is_empty() { format!("it failed ({code})") } else { format!("it failed ({code}): {tail}") });
    }
    String::from_utf8(out).map_err(|_| "its output is not UTF-8".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let base = std::env::var_os("MENINX_TEST_TMP").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("mx-hook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scans_and_tokens() {
        let dir = tmp("scan");
        assert!(scan(&dir.join("missing")).unwrap().is_empty());
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("hook.py"), "print(1)").unwrap();
        std::fs::write(dir.join("lib").join("x.py"), "x = 1").unwrap();
        std::fs::write(dir.join(".env"), "A=1").unwrap();
        let a = scan(&dir).unwrap();
        assert_eq!(a.keys().map(String::as_str).collect::<Vec<_>>(), [".env", "hook.py", "lib/x.py"]);
        let t = token(" python hook.py ", &a);
        assert_eq!(t, token("python hook.py", &a));
        assert_ne!(t, token("python hook.py --x", &a));
        std::fs::write(dir.join("lib").join("x.py"), "x = 2").unwrap();
        let b = scan(&dir).unwrap();
        assert_ne!(t, token("python hook.py", &b));
        assert_eq!(a["hook.py"], b["hook.py"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runs_a_command() {
        let dir = tmp("run");
        // Its standard input comes back; its environment is what was given.
        let (echo, var, fail) = if cfg!(windows) {
            ("findstr a", "echo %MX_T%", "echo oops 1>&2 & exit /b 3")
        } else {
            ("cat", "echo $MX_T", "echo oops 1>&2; exit 3")
        };
        let run = |c: &str, input: &str| run_command(&dir, c, None, input, vec![("MX_T".into(), "v 1".into())]);
        assert_eq!(run(echo, "{\"a\": 1}").unwrap().trim(), "{\"a\": 1}");
        assert_eq!(run(var, "").unwrap().trim(), "v 1");
        let e = run(fail, "").unwrap_err();
        assert!(e.contains("exit code 3") && e.contains("oops"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
