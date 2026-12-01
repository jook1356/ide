//! Process spawning. Every process the server starts goes through a [`Runner`] so that
//! containers/limits/other-user execution can be plugged in later.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use meninx_proto::{ProtoError, UserInfo};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::audit::Audit;

/// Environment variables that turn colours off in CLIs (`NO_COLOR`, https://no-color.org;
/// `FORCE_COLOR=0` for Node's chalk / supports-color); removed from terminal processes.
const NO_COLOR_VARS: [&str; 2] = ["NO_COLOR", "FORCE_COLOR"];

/// Variables sshd sets for its login session; removed from terminal processes. A daemon started
/// over SSH (another PC's app attaching with `--stdio`) inherits them, but its terminals are
/// Meninx's PTYs, not that SSH session. Claude Code on Windows reads them as "Windows over SSH"
/// and turns its fullscreen UI off (no mouse clicks, no clickable parts).
const SSH_SESSION_VARS: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];

/// What to run in a PTY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    /// Program (resolved path).
    pub program: PathBuf,
    /// Arguments.
    pub args: Vec<String>,
    /// Working directory.
    pub cwd: PathBuf,
    /// Extra environment variables.
    pub env: Vec<(String, String)>,
    /// Inherited environment variables to remove (before `env`).
    pub env_remove: Vec<String>,
    /// Initial size.
    pub cols: u16,
    /// Initial size.
    pub rows: u16,
}

impl SpawnSpec {
    /// From an `meninx-core` launch spec.
    pub fn from_launch(spec: &meninx_core::LaunchSpec, cols: u16, rows: u16) -> Self {
        SpawnSpec {
            program: spec.program.clone(),
            args: spec.args.clone(),
            cwd: spec.cwd.clone(),
            env: spec.env.clone(),
            env_remove: spec.env_remove.clone(),
            cols,
            rows,
        }
    }
}

/// A process running in a PTY.
pub struct PtyChild {
    /// PTY output.
    pub reader: Box<dyn Read + Send>,
    /// PTY input.
    pub writer: Box<dyn Write + Send>,
    /// The PTY (resize; dropping it closes the pseudoconsole).
    pub master: Box<dyn MasterPty + Send>,
    /// The process.
    pub child: Box<dyn Child + Send + Sync>,
}

/// Spawns processes for a user.
pub trait Runner: Send + Sync {
    /// Start `spec` in a new PTY as `user`.
    fn spawn_pty(&self, user: &UserInfo, spec: &SpawnSpec) -> Result<PtyChild, ProtoError>;
}

/// Runs everything as the server's own OS user (the only mode in phase 1). Refuses other
/// users and audits every spawn.
pub struct SameUserRunner {
    user: UserInfo,
    audit: Arc<dyn Audit>,
}

impl SameUserRunner {
    /// A runner for `user` (the server process' user).
    pub fn new(user: UserInfo, audit: Arc<dyn Audit>) -> Self {
        SameUserRunner { user, audit }
    }
}

impl Runner for SameUserRunner {
    fn spawn_pty(&self, user: &UserInfo, spec: &SpawnSpec) -> Result<PtyChild, ProtoError> {
        if user.id != self.user.id {
            return Err(ProtoError::new("unauthorized"));
        }
        let fail = |e: &dyn std::fmt::Display| {
            ProtoError::new("spawn-failed")
                .arg("program", spec.program.display().to_string())
                .arg("detail", e.to_string())
        };
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: spec.rows.max(1),
                cols: spec.cols.max(2),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| fail(&e))?;
        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&spec.cwd);
        // The login shell's environment (macOS / Linux; empty on Windows): `PATH` with Homebrew,
        // nvm, ... for an agent started by a daemon the Dock launched (`meninx_core::login_env`).
        for (k, v) in meninx_core::login_env::vars() {
            cmd.env(k, v);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // The terminal shows colours: a "no colour" setting of whoever started the server (an
        // IDE's tool shell, CI) is about its own output, not this terminal's. Claude Code, codex
        // and most CLIs drop every colour (and Claude its grey prompt background) when they
        // inherit it. A spec may still set it on purpose (`spec.env` is applied after).
        for k in NO_COLOR_VARS.iter().chain(&SSH_SESSION_VARS) {
            cmd.env_remove(k);
        }
        for k in &spec.env_remove {
            cmd.env_remove(k);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        self.audit.record(
            user,
            "process.spawn",
            &format!("{} (cwd {})", spec.program.display(), spec.cwd.display()),
        );
        let child = pair.slave.spawn_command(cmd).map_err(|e| fail(&e))?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader().map_err(|e| fail(&e))?;
        let writer = pair.master.take_writer().map_err(|e| fail(&e))?;
        Ok(PtyChild {
            reader,
            writer,
            master: pair.master,
            child,
        })
    }
}
