//! How a client reaches a server: anything yielding an ordered byte stream.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::io::{AsyncRead, AsyncWrite};

/// A bidirectional byte stream.
pub trait AsyncIo: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> AsyncIo for T {}

/// An open transport connection. A child process, if any, is killed when this is dropped.
pub struct Connection {
    /// The byte stream.
    pub io: Box<dyn AsyncIo>,
    /// Process backing the stream (`meninx-server --stdio`, `ssh ...`).
    pub child: Option<tokio::process::Child>,
    /// The `ssh` process may ask the user (its prompts wait without counting against the
    /// handshake timeout; dropping it cancels them).
    pub askpass: Option<crate::askpass::Spawn>,
}

impl Connection {
    /// A connection without a child process.
    pub fn new(io: impl AsyncIo) -> Self {
        Connection {
            io: Box::new(io),
            child: None,
            askpass: None,
        }
    }
}

/// Boxed connect future.
pub type ConnectFuture = Pin<Box<dyn Future<Output = io::Result<Connection>> + Send>>;

/// Opens connections to a server. Called again for every reconnect.
pub trait Transport: Send + Sync + 'static {
    /// Open a new connection.
    fn connect(&self) -> ConnectFuture;
    /// For logs/UI, e.g. `local` or `ssh devbox`.
    fn describe(&self) -> String;
}

impl<T: Transport + ?Sized> Transport for Arc<T> {
    fn connect(&self) -> ConnectFuture {
        (**self).connect()
    }
    fn describe(&self) -> String {
        (**self).describe()
    }
}

/// Environment variable naming the `meninx-server` binary.
pub const SERVER_BIN_ENV: &str = "MENINX_SERVER_BIN";

/// Runs `meninx-server --stdio` as a child process and talks over its stdin/stdout.
#[derive(Debug, Clone)]
pub struct LocalChild {
    /// Server binary.
    pub program: PathBuf,
    /// Arguments (default `--stdio`).
    pub args: Vec<String>,
    /// Extra environment for the child (e.g. `MENINX_DATA_DIR`).
    pub env: Vec<(String, String)>,
}

impl LocalChild {
    /// `program --stdio`.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        LocalChild {
            program: program.into(),
            args: vec!["--stdio".into()],
            env: Vec::new(),
        }
    }

    /// The server binary from `MENINX_SERVER_BIN`, else `meninx-server[.exe]` next to the current
    /// executable.
    pub fn find() -> io::Result<Self> {
        if let Some(p) = std::env::var_os(SERVER_BIN_ENV).filter(|p| !p.is_empty()) {
            return Ok(Self::new(PathBuf::from(p)));
        }
        let exe = std::env::current_exe()?;
        let name = format!("meninx-server{}", std::env::consts::EXE_SUFFIX);
        let candidate = exe.with_file_name(&name);
        if candidate.is_file() {
            return Ok(Self::new(candidate));
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "{name} not found next to {} (set {SERVER_BIN_ENV})",
                exe.display()
            ),
        ))
    }

    /// Serve directly on stdio without the per-user daemon (`--no-daemon`): sessions end
    /// with the connection.
    pub fn no_daemon(mut self) -> Self {
        self.args.push("--no-daemon".into());
        self
    }

    /// Add an environment variable for the child.
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }
}

fn spawn_stdio(mut cmd: tokio::process::Command) -> io::Result<Connection> {
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    Ok(Connection {
        io: Box::new(tokio::io::join(stdout, stdin)),
        child: Some(child),
        askpass: None,
    })
}

impl Transport for LocalChild {
    fn connect(&self) -> ConnectFuture {
        let mut cmd = tokio::process::Command::new(&self.program);
        cmd.args(&self.args);
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        Box::pin(async move { spawn_stdio(cmd) })
    }

    fn describe(&self) -> String {
        "local".into()
    }
}

/// The remote command of a server without one (SSH or [`Exec`]): the server `~/.meninx/server-path`
/// names (the host's newest: its Meninx app's own, or one [`crate::remote_install`] placed), else
/// the older single-file install `~/.meninx/bin/meninx-server`, else `meninx-server` on `PATH`.
/// Run by `sh` so it does not depend on the login shell.
pub const DEFAULT_REMOTE_COMMAND: &str = "sh -c 'b=$(cat \"$HOME/.meninx/server-path\" 2>/dev/null); \
     [ -x \"$b\" ] || b=\"$HOME/.meninx/bin/meninx-server\"; [ -x \"$b\" ] || b=meninx-server; exec \"$b\" --stdio'";

/// Runs `ssh <host> meninx-server --stdio` with the system OpenSSH client. Authentication is
/// SSH's (keys, agent); a passphrase, password or unknown host key is asked in the app through
/// `SSH_ASKPASS` when its broker runs ([`crate::askpass`]), else `BatchMode` stops ssh from
/// asking (there is no terminal).
#[derive(Debug, Clone)]
pub struct Ssh {
    /// `host` or `user@host` (or an alias from `~/.ssh/config`).
    pub host: String,
    /// Remote command (default [`DEFAULT_REMOTE_COMMAND`]: the installed server, else `meninx-server` on
    /// `PATH`).
    pub server_command: String,
    /// The ssh binary (default `ssh`).
    pub ssh_program: PathBuf,
    /// Extra ssh options placed before the host (e.g. `-p 2222`).
    pub extra_args: Vec<String>,
}

impl Ssh {
    /// Defaults for `host`.
    pub fn new(host: impl Into<String>) -> Self {
        Ssh {
            host: host.into(),
            server_command: DEFAULT_REMOTE_COMMAND.into(),
            ssh_program: PathBuf::from("ssh"),
            extra_args: Vec::new(),
        }
    }

    /// The full argument list passed to ssh.
    pub fn args(&self) -> Vec<String> {
        self.command_args(&self.server_command)
    }

    /// The argument list that runs `remote` on the host (same options as the connection). With
    /// the app's askpass broker running ([`crate::askpass::enabled`]) ssh may ask (key
    /// passphrase, password, unknown host key: the app shows it); else `BatchMode=yes`.
    pub fn command_args(&self, remote: &str) -> Vec<String> {
        self.command_args_with(remote, crate::askpass::enabled())
    }

    /// [`Ssh::command_args`], interactive (askpass) or not.
    pub fn command_args_with(&self, remote: &str, interactive: bool) -> Vec<String> {
        let mut a = vec!["-T".to_owned()];
        if !interactive {
            a.extend(["-o".into(), "BatchMode=yes".into()]);
        }
        a.extend([
            "-o".into(),
            format!("ConnectTimeout={SSH_CONNECT_TIMEOUT_SECS}"),
            "-o".into(),
            "ServerAliveInterval=15".into(),
        ]);
        a.extend(self.extra_args.iter().cloned());
        a.push("--".into());
        a.push(self.host.clone());
        a.push(remote.to_owned());
        a
    }
}

/// ssh's `ConnectTimeout` (TCP connect only; prompts after it may take longer).
pub const SSH_CONNECT_TIMEOUT_SECS: u32 = 20;

impl Transport for Ssh {
    fn connect(&self) -> ConnectFuture {
        let mut cmd = tokio::process::Command::new(&self.ssh_program);
        cmd.args(self.args());
        let askpass = crate::askpass::prepare(&mut cmd, &self.describe());
        Box::pin(async move {
            let mut c = spawn_stdio(cmd)?;
            c.askpass = askpass;
            Ok(c)
        })
    }

    fn describe(&self) -> String {
        format!("ssh {}", self.host)
    }
}

/// Runs a shell command line on a remote host (a connection that execs, `docs/connections.md`):
/// the server ([`Transport`]) and the install steps ([`crate::remote_install`]) use it alike.
pub trait RemoteExec {
    /// The program and its arguments that run `remote` (a shell command line) on the host,
    /// with stdin / stdout connected to it.
    fn argv(&self, remote: &str) -> (PathBuf, Vec<String>);

    /// Let `cmd` (built from [`RemoteExec::argv`]) ask the user through the app
    /// ([`crate::askpass`]); `None` for connections that do not.
    fn prepare(&self, _cmd: &mut tokio::process::Command) -> Option<crate::askpass::Spawn> {
        None
    }
}

impl RemoteExec for Ssh {
    fn argv(&self, remote: &str) -> (PathBuf, Vec<String>) {
        (self.ssh_program.clone(), self.command_args(remote))
    }

    fn prepare(&self, cmd: &mut tokio::process::Command) -> Option<crate::askpass::Spawn> {
        crate::askpass::prepare(cmd, &self.describe())
    }
}

/// A connection defined by a command template (`docs/connections.md`): `run` is the program
/// and its arguments, with `{host}` (the target: a machine, distribution, container, ...) and
/// `{command}` (a shell command line, which the template hands to a shell) replaced. E.g.
/// `tailscale ssh {host} {command}` or `wsl.exe -d {host} --exec sh -c {command}`.
#[derive(Debug, Clone)]
pub struct Exec {
    /// Shown in [`Transport::describe`] before the host (`tailscale`, `wsl`, ...).
    pub label: String,
    pub run: Vec<String>,
    pub host: String,
    /// Remote command (default [`DEFAULT_REMOTE_COMMAND`]).
    pub server_command: String,
}

impl Exec {
    pub fn new(label: impl Into<String>, run: Vec<String>, host: impl Into<String>) -> Self {
        Exec {
            label: label.into(),
            run,
            host: host.into(),
            server_command: DEFAULT_REMOTE_COMMAND.into(),
        }
    }
}

impl RemoteExec for Exec {
    fn argv(&self, remote: &str) -> (PathBuf, Vec<String>) {
        let fill = |a: &String| a.replace("{host}", &self.host).replace("{command}", remote);
        let mut it = self.run.iter().map(fill);
        let program = PathBuf::from(it.next().unwrap_or_default());
        (program, it.collect())
    }
}

impl Transport for Exec {
    fn connect(&self) -> ConnectFuture {
        let (program, args) = self.argv(&self.server_command);
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args);
        Box::pin(async move { spawn_stdio(cmd) })
    }

    fn describe(&self) -> String {
        format!("{} {}", self.label, self.host)
    }
}

/// A remote server's connection: SSH, or a command template.
#[derive(Debug, Clone)]
pub enum Remote {
    Ssh(Ssh),
    Exec(Exec),
}

impl RemoteExec for Remote {
    fn argv(&self, remote: &str) -> (PathBuf, Vec<String>) {
        match self {
            Remote::Ssh(s) => s.argv(remote),
            Remote::Exec(e) => e.argv(remote),
        }
    }

    fn prepare(&self, cmd: &mut tokio::process::Command) -> Option<crate::askpass::Spawn> {
        match self {
            Remote::Ssh(s) => s.prepare(cmd),
            Remote::Exec(e) => e.prepare(cmd),
        }
    }
}

impl Transport for Remote {
    fn connect(&self) -> ConnectFuture {
        match self {
            Remote::Ssh(s) => s.connect(),
            Remote::Exec(e) => e.connect(),
        }
    }

    fn describe(&self) -> String {
        match self {
            Remote::Ssh(s) => s.describe(),
            Remote::Exec(e) => e.describe(),
        }
    }
}

type Factory = dyn Fn() -> io::Result<Box<dyn AsyncIo>> + Send + Sync;

/// In-process transport (tests, embedded servers): `factory` returns the client end of a new
/// connection, typically one side of [`meninx_proto::memory_pair`] whose other side it hands to
/// `Server::serve`.
#[derive(Clone)]
pub struct Memory {
    factory: Arc<Factory>,
}

impl Memory {
    /// A memory transport.
    pub fn new(factory: impl Fn() -> io::Result<Box<dyn AsyncIo>> + Send + Sync + 'static) -> Self {
        Memory {
            factory: Arc::new(factory),
        }
    }
}

impl Transport for Memory {
    fn connect(&self) -> ConnectFuture {
        let r = (self.factory)().map(|io| Connection { io, child: None, askpass: None });
        Box::pin(async move { r })
    }

    fn describe(&self) -> String {
        "memory".into()
    }
}

/// Wraps a transport with an on/off switch: while offline, `connect` fails (simulates a
/// network outage together with [`crate::Client::reconnect`]).
#[derive(Clone)]
pub struct Switchable<T> {
    inner: T,
    online: Arc<AtomicBool>,
}

impl<T: Transport> Switchable<T> {
    /// Online at first.
    pub fn new(inner: T) -> Self {
        Switchable {
            inner,
            online: Arc::new(AtomicBool::new(true)),
        }
    }

    /// Toggle.
    pub fn set_online(&self, online: bool) {
        self.online.store(online, Ordering::Release);
    }
}

impl<T: Transport> Transport for Switchable<T> {
    fn connect(&self) -> ConnectFuture {
        if self.online.load(Ordering::Acquire) {
            self.inner.connect()
        } else {
            Box::pin(async {
                Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "transport offline",
                ))
            })
        }
    }

    fn describe(&self) -> String {
        self.inner.describe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_args() {
        let mut s = Ssh::new("me@devbox");
        s.extra_args = vec!["-p".into(), "2222".into()];
        let interactive = s.command_args_with("x", true);
        assert!(!interactive.iter().any(|a| a.starts_with("BatchMode")), "{interactive:?}");
        assert!(interactive.iter().any(|a| a.starts_with("ConnectTimeout=")));
        assert_eq!(
            s.command_args_with(DEFAULT_REMOTE_COMMAND, false),
            [
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=20",
                "-o",
                "ServerAliveInterval=15",
                "-p",
                "2222",
                "--",
                "me@devbox",
                DEFAULT_REMOTE_COMMAND
            ]
        );
        assert_eq!(s.describe(), "ssh me@devbox");
    }

    #[test]
    fn exec_template() {
        let run = ["wsl.exe", "-d", "{host}", "--exec", "sh", "-c", "{command}"].map(String::from).to_vec();
        let e = Exec::new("wsl", run, "Ubuntu");
        let (program, args) = e.argv("echo hi");
        assert_eq!(program, PathBuf::from("wsl.exe"));
        assert_eq!(args, ["-d", "Ubuntu", "--exec", "sh", "-c", "echo hi"]);
        assert_eq!(e.argv(&e.server_command).1.last().unwrap(), DEFAULT_REMOTE_COMMAND);
        assert_eq!(e.describe(), "wsl Ubuntu");
        let r = Remote::Exec(e);
        assert_eq!(r.describe(), "wsl Ubuntu");
    }
}
