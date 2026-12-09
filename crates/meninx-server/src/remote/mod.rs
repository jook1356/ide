//! 원격(SSH) work folders (`docs/ssh-workspace.md`): the daemon keeps one `ssh -s <host> sftp`
//! per host and serves the file requests of 원격(SSH) sessions and the agents'
//! `meninx_remote_*` tools through it. Nothing is installed on the host; `~/.ssh/config`, keys
//! and ssh-agent are used as they are (the system `ssh`). Remote commands
//! (`meninx_remote_exec`) run in an `ssh <host> -- <command>` of their own.

pub mod askpass;
pub mod sftp;

use std::collections::HashMap;
use std::io::Read as _;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use meninx_proto::{BrowseEntry, BrowseListing, EntryKind, FileContent, FsEntry, FsStat, ProtoError, TextEncoding};

use crate::fsops::{DEFAULT_MAX_READ, MAX_READ_LIMIT, decode, encode};
use crate::jail::normalize_rel;
use sftp::{Attrs, FX_NO_SUCH_FILE, FX_PERMISSION_DENIED, Sftp, SftpError};

/// How long ssh may take to connect (askpass answers come from saved secrets, so no user
/// waits in between).
const CONNECT_TIMEOUT_SECS: u32 = 20;
/// Most folders a remote folder picker lists.
const PICK_MAX: usize = 2000;
/// Most bytes of output `exec` keeps per stream.
pub const EXEC_MAX_OUTPUT: usize = 256 * 1024;

type Channel = Sftp<ChildStdout, ChildStdin>;

struct Conn {
    sftp: Channel,
    child: Child,
    _ticket: Option<askpass::Ticket>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Builds the process that speaks SFTP on stdin / stdout for a host (tests: a local
/// `sftp-server`).
pub type Launcher = Arc<dyn Fn(&str) -> Command + Send + Sync>;

/// The remote connections of one daemon.
pub struct Remote {
    conns: Mutex<HashMap<String, Arc<Mutex<Option<Conn>>>>>,
    broker: Option<askpass::Broker>,
    launcher: Option<Launcher>,
    /// The login account of each host (`name(uid)`), for a refused folder's message.
    accounts: Mutex<HashMap<String, String>>,
}

/// `ssh` with the options every remote process gets (`-F $MENINX_SSH_CONFIG` for tests).
pub fn ssh_command(batch: bool) -> Command {
    let mut c = Command::new("ssh");
    c.args([
        "-o",
        &format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"),
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
    ]);
    if batch {
        c.args(["-o", "BatchMode=yes"]);
    }
    if let Some(f) = std::env::var_os("MENINX_SSH_CONFIG").filter(|v| !v.is_empty()) {
        c.arg("-F").arg(f);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Quote `s` for a POSIX shell.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `root` joined with the root-relative `rel` (already normalized).
pub fn join(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        return root.to_owned();
    }
    format!("{}/{rel}", root.trim_end_matches('/'))
}

/// The parent of an absolute POSIX path (`None` for `/`).
fn parent(p: &str) -> Option<String> {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return None;
    }
    match t.rfind('/') {
        Some(0) => Some("/".into()),
        Some(i) => Some(t[..i].to_owned()),
        None => None,
    }
}

/// The version of a remote file: size and modification time (SFTP v3 has seconds only).
pub fn version(a: &Attrs) -> String {
    format!("s{:x}-{:x}", a.size.unwrap_or(0), a.mtime.unwrap_or(0))
}

fn kind(a: &Attrs) -> EntryKind {
    if a.is_link() {
        EntryKind::Symlink
    } else if a.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    }
}

/// A file request's error for `rel`.
fn fs_error(rel: &str, e: SftpError, host: &str) -> ProtoError {
    match e {
        SftpError::Status { code: FX_NO_SUCH_FILE, .. } => ProtoError::new("fs-not-found").arg("path", rel),
        SftpError::Status {
            code: FX_PERMISSION_DENIED,
            ..
        } => ProtoError::new("fs-permission").arg("path", rel),
        SftpError::Status { message, code } => ProtoError::new("fs-io")
            .arg("path", rel)
            .arg("detail", if message.is_empty() { format!("SFTP status {code}") } else { message }),
        SftpError::Io(e) => ProtoError::new("ssh-failed").arg("host", host).arg("detail", e.to_string()),
    }
}

impl Remote {
    /// `broker`: answers ssh's questions from saved secrets (`None`: `BatchMode=yes`).
    pub fn new(broker: Option<askpass::Broker>) -> Self {
        Remote {
            conns: Mutex::new(HashMap::new()),
            accounts: Mutex::new(HashMap::new()),
            broker,
            launcher: None,
        }
    }

    /// Connections made by `launcher` instead of `ssh` (tests).
    pub fn with_launcher(launcher: Launcher) -> Self {
        Remote {
            conns: Mutex::new(HashMap::new()),
            accounts: Mutex::new(HashMap::new()),
            broker: None,
            launcher: Some(launcher),
        }
    }

    /// `ssh` (with the askpass environment) for `host`.
    pub fn ssh(&self, host: &str) -> (Command, Option<askpass::Ticket>) {
        let mut c = ssh_command(self.broker.is_none());
        let ticket = self.broker.as_ref().map(|b| b.ticket(host));
        if let Some(t) = &ticket {
            c.envs(t.env.iter().map(|(k, v)| (k, v)));
        }
        (c, ticket)
    }

    fn connect(&self, host: &str) -> Result<Conn, ProtoError> {
        let (mut cmd, ticket) = match &self.launcher {
            Some(l) => (l(host), None),
            None => {
                let (mut c, t) = self.ssh(host);
                c.args(["-T", "-s", "--", host, "sftp"]);
                (c, t)
            }
        };
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| ProtoError::new("ssh-failed").arg("host", host).arg("detail", e.to_string()))?;
        let err_tail = Arc::new(Mutex::new(String::new()));
        if let Some(mut e) = child.stderr.take() {
            let tail = err_tail.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while let Ok(n) = e.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut t = tail.lock().unwrap();
                    t.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if t.len() > 4096 {
                        let cut = t.len() - 2048;
                        let cut = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                        t.drain(..cut);
                    }
                }
            });
        }
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err(ProtoError::new("ssh-failed").arg("host", host).arg("detail", "no pipes"));
        };
        match Sftp::handshake(stdout, stdin) {
            Ok(sftp) => Ok(Conn {
                sftp,
                child,
                _ticket: ticket,
            }),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                // Let the stderr reader catch up with ssh's last words.
                std::thread::sleep(Duration::from_millis(100));
                let outcome = ticket.as_ref().map(askpass::Ticket::outcome).unwrap_or_default();
                Err(connect_error(host, outcome, &err_tail.lock().unwrap(), &e))
            }
        }
    }

    fn slot(&self, host: &str) -> Arc<Mutex<Option<Conn>>> {
        self.conns
            .lock()
            .unwrap()
            .entry(host.to_owned())
            .or_default()
            .clone()
    }

    /// Run `f` on `host`'s connection (made when missing). A connection that broke is made
    /// again once and `f` repeated.
    pub fn with<T>(
        &self,
        host: &str,
        f: impl Fn(&mut Channel) -> Result<T, SftpError>,
        on_err: impl Fn(SftpError) -> ProtoError,
    ) -> Result<T, ProtoError> {
        let slot = self.slot(host);
        let mut g = slot.lock().unwrap();
        for attempt in 0..2 {
            let fresh = g.is_none();
            if fresh {
                *g = Some(self.connect(host)?);
            }
            let conn = g.as_mut().expect("connected");
            match f(&mut conn.sftp) {
                Ok(v) => return Ok(v),
                Err(SftpError::Io(e)) => {
                    *g = None;
                    if fresh || attempt == 1 {
                        return Err(on_err(SftpError::Io(e)));
                    }
                    tracing::info!("remote {host}: connection lost ({e}); reconnecting");
                }
                Err(e) => return Err(on_err(e)),
            }
        }
        unreachable!("two attempts")
    }

    /// Close the connection to `host` (the next request connects again).
    pub fn forget(&self, host: &str) {
        if let Some(slot) = self.conns.lock().unwrap().remove(host) {
            *slot.lock().unwrap() = None;
        }
    }

    // ------------------------------------------------------------------------------------
    // File requests of a session: `root` is its remote folder, `rel` root-relative.

    pub fn list(&self, host: &str, root: &str, dir: &str) -> Result<Vec<FsEntry>, ProtoError> {
        let rel = normalize_rel(dir)?;
        let abs = join(root, &rel);
        let mut out: Vec<FsEntry> = self
            .with(host, |s| s.list(&abs), |e| fs_error(&rel, e, host))
            .map_err(|e| self.why_refused(e, host, &abs))?
            .into_iter()
            .filter(|e| !e.name.eq_ignore_ascii_case(".git"))
            .map(|e| FsEntry {
                kind: kind(&e.attrs),
                size: if e.attrs.is_file() { e.attrs.size.unwrap_or(0) } else { 0 },
                mtime: u64::from(e.attrs.mtime.unwrap_or(0)) * 1000,
                git: None,
                ignored: false,
                name: e.name,
            })
            .collect();
        out.sort_by(|a, b| {
            (a.kind != EntryKind::Dir)
                .cmp(&(b.kind != EntryKind::Dir))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    /// A refused folder (`fs-permission`) with whose it is and who asked:
    /// `fs-permission-owner` (owner `10000:10000`, mode `0700`, account `mzcadm(1000)`). Any
    /// other error, or one whose details cannot be read, as it is.
    fn why_refused(&self, e: ProtoError, host: &str, abs: &str) -> ProtoError {
        if e.id != "fs-permission" {
            return e;
        }
        let Ok(a) = self.with(host, |s| s.lstat(abs), |e| fs_error(abs, e, host)) else {
            return e;
        };
        let (Some(uid), Some(gid), Some(perm)) = (a.uid, a.gid, a.perm) else {
            return e;
        };
        let me = self.account_of(host).unwrap_or_default();
        let path = e.get("path").unwrap_or("").to_owned();
        ProtoError::new("fs-permission-owner")
            .arg("path", path)
            .arg("owner", format!("{uid}:{gid}"))
            .arg("mode", format!("{:04o}", perm & 0o7777))
            .arg("me", me)
    }

    /// `name(uid)` of the account ssh logs in to `host` as (asked once per host).
    fn account_of(&self, host: &str) -> Option<String> {
        if let Some(a) = self.accounts.lock().unwrap().get(host) {
            return Some(a.clone());
        }
        let r = self.exec(host, "/", "id -un; id -u", Duration::from_secs(15)).ok()?;
        let mut lines = r.stdout.lines().map(str::trim).filter(|l| !l.is_empty());
        let a = format!("{}({})", lines.next()?, lines.next()?);
        self.accounts.lock().unwrap().insert(host.to_owned(), a.clone());
        Some(a)
    }

    pub fn stat(&self, host: &str, root: &str, path: &str) -> Result<FsStat, ProtoError> {
        let rel = normalize_rel(path)?;
        let a = self.with(host, |s| s.lstat(&join(root, &rel)), |e| fs_error(&rel, e, host))?;
        Ok(FsStat {
            kind: kind(&a),
            size: if a.is_file() { a.size.unwrap_or(0) } else { 0 },
            mtime: u64::from(a.mtime.unwrap_or(0)) * 1000,
            readonly: a.readonly(),
            path: rel,
        })
    }

    /// Read a file by absolute path: bytes (at most `max`), size, version.
    pub fn read_abs(&self, host: &str, abs: &str, shown: &str, max: u64) -> Result<(Vec<u8>, u64, String), ProtoError> {
        self.with(
            host,
            |s| {
                let a = s.stat(abs)?;
                if a.is_dir() {
                    return Ok(None);
                }
                let bytes = s.read(abs, max)?;
                Ok(Some((bytes, a.size.unwrap_or(0), version(&a))))
            },
            |e| fs_error(shown, e, host),
        )?
        .ok_or_else(|| ProtoError::new("fs-is-a-dir").arg("path", shown))
    }

    pub fn read(&self, host: &str, root: &str, path: &str, max_bytes: u64) -> Result<FileContent, ProtoError> {
        let rel = normalize_rel(path)?;
        let max = if max_bytes == 0 { DEFAULT_MAX_READ } else { max_bytes.min(MAX_READ_LIMIT) };
        // One byte more than shown tells a cut file even when the size changed meanwhile.
        let (bytes, size, version) = self.read_abs(host, &join(root, &rel), &rel, max + 1)?;
        let truncated = bytes.len() as u64 > max || size > bytes.len() as u64;
        let cut = &bytes[..bytes.len().min(max as usize)];
        let (text, encoding, binary) = decode(cut, truncated);
        Ok(FileContent {
            path: rel,
            text,
            encoding,
            binary,
            truncated,
            size: size.max(bytes.len() as u64),
            version,
        })
    }

    /// Write `bytes` to absolute `abs` when its version is still `expected` (`Some("")` = it
    /// must not exist); parent folders are made. Returns the new version.
    pub fn write_abs(
        &self,
        host: &str,
        abs: &str,
        shown: &str,
        bytes: &[u8],
        expected: Option<&str>,
        exclusive: bool,
    ) -> Result<String, ProtoError> {
        self.with(
            host,
            |s| {
                if let Some(exp) = expected {
                    let actual = match s.stat(abs) {
                        Ok(a) if a.is_dir() => return Ok(Err(ProtoError::new("fs-is-a-dir").arg("path", shown))),
                        Ok(a) => version(&a),
                        Err(SftpError::Status { code: FX_NO_SUCH_FILE, .. }) => String::new(),
                        Err(e) => return Err(e),
                    };
                    if actual != exp {
                        return Ok(Err(ProtoError::new("fs-conflict")
                            .arg("path", shown)
                            .arg("expected", exp)
                            .arg("actual", actual)));
                    }
                }
                mkdirs(s, parent(abs).as_deref().unwrap_or("/"))?;
                s.write(abs, bytes, exclusive)?;
                Ok(Ok(version(&s.stat(abs)?)))
            },
            |e| match e {
                SftpError::Status { code: sftp::FX_FAILURE, .. } if exclusive => {
                    ProtoError::new("fs-exists").arg("path", shown)
                }
                e => fs_error(shown, e, host),
            },
        )?
    }

    pub fn write(
        &self,
        host: &str,
        root: &str,
        path: &str,
        content: &str,
        expected: Option<&str>,
        encoding: Option<&TextEncoding>,
    ) -> Result<String, ProtoError> {
        let rel = normalize_rel(path)?;
        if rel.is_empty() {
            return Err(ProtoError::new("fs-is-a-dir").arg("path", rel));
        }
        let bytes = encode(content, encoding.unwrap_or(&TextEncoding::utf8()), &rel)?;
        self.write_abs(host, &join(root, &rel), &rel, &bytes, expected, false)
    }

    pub fn create_file(&self, host: &str, root: &str, path: &str, content: &str) -> Result<String, ProtoError> {
        let rel = normalize_rel(path)?;
        self.write_abs(host, &join(root, &rel), &rel, content.as_bytes(), None, true)
    }

    pub fn create_dir(&self, host: &str, root: &str, path: &str) -> Result<(), ProtoError> {
        let rel = normalize_rel(path)?;
        let abs = join(root, &rel);
        let existed = self.with(
            host,
            |s| match s.lstat(&abs) {
                Ok(_) => Ok(true),
                Err(SftpError::Status { code: FX_NO_SUCH_FILE, .. }) => mkdirs(s, &abs).map(|_| false),
                Err(e) => Err(e),
            },
            |e| fs_error(&rel, e, host),
        )?;
        if existed {
            return Err(ProtoError::new("fs-exists").arg("path", rel));
        }
        Ok(())
    }

    pub fn rename(&self, host: &str, root: &str, from: &str, to: &str) -> Result<(), ProtoError> {
        let (f, t) = (normalize_rel(from)?, normalize_rel(to)?);
        if f.is_empty() || t.is_empty() {
            return Err(crate::jail::denied(""));
        }
        let (af, at) = (join(root, &f), join(root, &t));
        let exists = self.with(
            host,
            |s| match s.lstat(&at) {
                Ok(_) => Ok(true),
                Err(SftpError::Status { code: FX_NO_SUCH_FILE, .. }) => {
                    mkdirs(s, parent(&at).as_deref().unwrap_or("/"))?;
                    s.rename(&af, &at, false).map(|_| false)
                }
                Err(e) => Err(e),
            },
            |e| fs_error(&f, e, host),
        )?;
        if exists {
            return Err(ProtoError::new("fs-exists").arg("path", t));
        }
        Ok(())
    }

    pub fn delete(&self, host: &str, root: &str, path: &str, recursive: bool) -> Result<(), ProtoError> {
        let rel = normalize_rel(path)?;
        if rel.is_empty() {
            return Err(crate::jail::denied(""));
        }
        let abs = join(root, &rel);
        let not_empty = self.with(
            host,
            |s| {
                let a = s.lstat(&abs)?;
                if a.is_dir() {
                    if !recursive && !s.list(&abs)?.is_empty() {
                        return Ok(true);
                    }
                    remove_tree(s, &abs)?;
                } else {
                    s.remove(&abs)?;
                }
                Ok(false)
            },
            |e| fs_error(&rel, e, host),
        )?;
        if not_empty {
            return Err(ProtoError::new("fs-dir-not-empty").arg("path", rel));
        }
        Ok(())
    }

    /// The remote folder picker: the sub-folders of absolute `dir` (`None` / empty: the login
    /// folder).
    pub fn browse(&self, host: &str, dir: Option<&str>) -> Result<BrowseListing, ProtoError> {
        let dir = dir.map(str::trim).filter(|d| !d.is_empty());
        if let Some(d) = dir
            && (!d.starts_with('/') || d.chars().any(char::is_control))
        {
            return Err(crate::jail::invalid(d));
        }
        let shown = dir.unwrap_or(".").to_owned();
        self.with(
            host,
            |s| {
                let path = s.realpath(dir.unwrap_or("."))?;
                let all = s.list(&path)?;
                let is_git_repo = all.iter().any(|e| e.name == ".git");
                let mut entries = Vec::new();
                for e in all {
                    if e.name.starts_with('.') {
                        continue;
                    }
                    let full = join(&path, &e.name);
                    let is_dir = e.attrs.is_dir() || (e.attrs.is_link() && s.stat(&full).is_ok_and(|a| a.is_dir()));
                    if is_dir {
                        entries.push(BrowseEntry {
                            name: e.name,
                            path: full,
                            is_git_repo: false,
                            is_file: false,
                        });
                    }
                }
                entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
                let truncated = entries.len() > PICK_MAX;
                entries.truncate(PICK_MAX);
                Ok(BrowseListing {
                    parent: parent(&path),
                    path,
                    is_git_repo,
                    entries,
                    truncated,
                })
            },
            |e| fs_error(&shown, e, host),
        )
    }

    /// Run `command` with the remote login shell in folder `dir`: (exit code, stdout,
    /// stderr, timed out). Output past [`EXEC_MAX_OUTPUT`] per stream is dropped.
    pub fn exec(&self, host: &str, dir: &str, command: &str, timeout: Duration) -> Result<ExecResult, ProtoError> {
        let (mut cmd, ticket) = self.ssh(host);
        let line = format!("cd {} && {{\n{command}\n}}", sh_quote(dir));
        cmd.args(["-T", "--", host, &line]);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| ProtoError::new("ssh-failed").arg("host", host).arg("detail", e.to_string()))?;
        let grab = |r: Option<Box<dyn std::io::Read + Send>>| {
            std::thread::spawn(move || {
                let mut out = Vec::new();
                let mut more = false;
                if let Some(mut r) = r {
                    let mut buf = [0u8; 8192];
                    while let Ok(n) = r.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let room = EXEC_MAX_OUTPUT.saturating_sub(out.len());
                        out.extend_from_slice(&buf[..n.min(room)]);
                        more |= n > room;
                    }
                }
                (out, more)
            })
        };
        let so = grab(child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>));
        let se = grab(child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>));
        let start = Instant::now();
        let (code, timed_out) = loop {
            match child.try_wait() {
                Ok(Some(st)) => break (st.code(), false),
                Ok(None) if start.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (None, true);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    return Err(ProtoError::new("ssh-failed").arg("host", host).arg("detail", e.to_string()));
                }
            }
        };
        let (stdout, more_out) = so.join().unwrap_or_default();
        let (stderr, more_err) = se.join().unwrap_or_default();
        let stderr = String::from_utf8_lossy(&stderr).into_owned();
        // 255: ssh itself failed (could not connect / authenticate).
        if code == Some(255) {
            let outcome = ticket.as_ref().map(askpass::Ticket::outcome).unwrap_or_default();
            if outcome != askpass::Outcome::None {
                return Err(connect_error(host, outcome, &stderr, &SftpError::Io(std::io::ErrorKind::BrokenPipe.into())));
            }
        }
        Ok(ExecResult {
            code,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr,
            timed_out,
            truncated: more_out || more_err,
        })
    }
}

/// `exec`'s result.
#[derive(Debug)]
pub struct ExecResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub truncated: bool,
}

/// Make folder `abs` and its missing parents.
fn mkdirs(s: &mut Channel, abs: &str) -> Result<(), SftpError> {
    match s.stat(abs) {
        Ok(_) => return Ok(()),
        Err(SftpError::Status { code: FX_NO_SUCH_FILE, .. }) => {}
        Err(e) => return Err(e),
    }
    if let Some(p) = parent(abs) {
        mkdirs(s, &p)?;
    }
    s.mkdir(abs)
}

/// Remove folder `abs` with everything in it (links are removed, not followed).
fn remove_tree(s: &mut Channel, abs: &str) -> Result<(), SftpError> {
    for e in s.list(abs)? {
        let p = join(abs, &e.name);
        if e.attrs.is_dir() {
            remove_tree(s, &p)?;
        } else {
            s.remove(&p)?;
        }
    }
    s.rmdir(abs)
}

/// The error of a connection that did not come up.
fn connect_error(host: &str, outcome: askpass::Outcome, stderr: &str, e: &SftpError) -> ProtoError {
    match outcome {
        askpass::Outcome::HostKey => return ProtoError::new("ssh-host-key").arg("host", host),
        askpass::Outcome::NoSecret | askpass::Outcome::WrongSecret => {
            return ProtoError::new("ssh-auth").arg("host", host);
        }
        askpass::Outcome::None => {}
    }
    let tail: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let detail = tail
        .iter()
        .rev()
        .take(3)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join(" / ");
    let lower = detail.to_lowercase();
    if lower.contains("permission denied") {
        return ProtoError::new("ssh-auth").arg("host", host);
    }
    if lower.contains("host key verification failed") {
        return ProtoError::new("ssh-host-key").arg("host", host);
    }
    ProtoError::new("ssh-failed")
        .arg("host", host)
        .arg("detail", if detail.is_empty() { e.to_string() } else { detail })
}

/// The `Host` names of `~/.ssh/config` (and the files it `Include`s, without wildcards in
/// the include path): candidates for the host field. Patterns (`*`, `?`, `!`) are left out.
pub fn ssh_hosts() -> Vec<String> {
    let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) else {
        return Vec::new();
    };
    let dir = std::path::PathBuf::from(home).join(".ssh");
    let file = std::env::var_os("MENINX_SSH_CONFIG")
        .filter(|v| !v.is_empty())
        .map_or_else(|| dir.join("config"), std::path::PathBuf::from);
    let mut out = Vec::new();
    let mut seen_files = Vec::new();
    hosts_of(&file, &dir, &mut out, &mut seen_files);
    out
}

/// [`ssh_hosts`], then `extra` (hosts sessions were made with) not already there, with the
/// account each reaches (`ssh -G`, resolved side by side).
pub fn ssh_host_accounts(extra: Vec<String>) -> Vec<meninx_proto::rpc::SshHost> {
    let mut names = ssh_hosts();
    for h in extra {
        let h = h.trim();
        if !h.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(h)) {
            names.push(h.to_owned());
        }
    }
    let accounts: Vec<Option<String>> = std::thread::scope(|s| {
        let jobs: Vec<_> = names
            .iter()
            .take(64)
            .map(|n| s.spawn(move || meninx_proto::askpass::ssh_resolve(n)))
            .collect();
        jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
    });
    let mut accounts = accounts.into_iter();
    names
        .into_iter()
        .map(|name| meninx_proto::rpc::SshHost { name, account: accounts.next().flatten() })
        .collect()
}

fn hosts_of(file: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>, seen: &mut Vec<std::path::PathBuf>) {
    if seen.iter().any(|f| f == file) || seen.len() > 16 {
        return;
    }
    seen.push(file.to_path_buf());
    let Ok(text) = std::fs::read_to_string(file) else { return };
    for (key, value) in config_lines(&text) {
        if key.eq_ignore_ascii_case("host") {
            for h in value.split_whitespace() {
                let h = h.trim_matches('"');
                if !h.contains(['*', '?', '!']) && !out.iter().any(|o| o == h) {
                    out.push(h.to_owned());
                }
            }
        } else if key.eq_ignore_ascii_case("include") {
            for inc in value.split_whitespace() {
                if inc.contains(['*', '?']) {
                    continue;
                }
                let inc = inc.trim_matches('"');
                let p = if let Some(rest) = inc.strip_prefix("~/") {
                    dir.parent().map_or_else(|| dir.join(rest), |h| h.join(rest))
                } else if std::path::Path::new(inc).is_absolute() {
                    std::path::PathBuf::from(inc)
                } else {
                    dir.join(inc)
                };
                hosts_of(&p, dir, out, seen);
            }
        }
    }
}

/// `(keyword, arguments)` of each meaningful line of an ssh config (`Key value` or
/// `Key=value`).
fn config_lines(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let i = l.find(|c: char| c.is_whitespace() || c == '=')?;
            let (k, v) = l.split_at(i);
            Some((k, v.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim()))
        })
        .collect()
}

#[cfg(test)]
mod tests;
