//! Wire types of folders entered through a command prefix (protocol 39, `docs/via.md`): the
//! roots a session's explorer shows beside its own folder, the server's saved 들어가기 and what
//! container detection found.

use serde::{Deserialize, Serialize};

/// Where a prefix's processes start.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ViaRunner {
    /// The Meninx server's own machine.
    #[default]
    Local,
    /// An SSH host (a `~/.ssh/config` Host or `user@host` of the server).
    Ssh { host: String },
}

/// A folder behind a prefix in a session's explorer ([`crate::SessionInfo::via_roots`]). The
/// `fs.*` requests reach its files with `repo` = `key` (list, stat, read, write, create,
/// rename, delete; no git, watching, search or copy).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ViaRootInfo {
    /// The key its files are asked by (8 hex digits, like a work folder's).
    pub key: String,
    /// What the explorer calls it (a container's name).
    pub name: String,
    pub runner: ViaRunner,
    /// The command prefix.
    pub prefix: String,
    /// The folder behind it (absolute, `/` separators).
    pub path: String,
    /// The user the prefix runs as, when it names one (`-u`, `--user`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}

/// One saved 들어가기 of a server (설정 → 서버; `via.entries`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ViaEntry {
    pub name: String,
    pub runner: ViaRunner,
    pub prefix: String,
    /// The folder opened first (empty: `/`).
    #[serde(default)]
    pub path: String,
}

/// A container runtime asked by `via.detect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViaRuntime {
    /// `docker`, `podman`, `wsl`.
    pub name: String,
    /// `ok`, `missing` (not installed) or `error` (e.g. no permission on its socket).
    pub state: String,
    #[serde(default)]
    pub message: String,
}

/// Something `via.detect` found to enter: a running container, a WSL distribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViaTarget {
    pub runtime: String,
    pub name: String,
    /// A container's image (empty for others).
    #[serde(default)]
    pub image: String,
    /// The suggested prefix.
    pub via: String,
    /// Where the asked path is behind it; `None`: it does not mount the path (opened at `/`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The mount holding the path is writable.
    #[serde(default)]
    pub rw: bool,
    /// Who the prefix runs as there, for a target holding the path: `name (uid)` when the name
    /// is known behind the prefix, else the prefix's user as written; empty: not known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
}

/// `via.detect`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ViaDetection {
    pub runtimes: Vec<ViaRuntime>,
    /// What can be entered; the ones holding the asked path first.
    pub targets: Vec<ViaTarget>,
    /// The asked path, resolved on the host (links followed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Its owner there, `uid:gid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

impl ViaDetection {
    /// The targets that hold the asked path.
    pub fn matches(&self) -> impl Iterator<Item = &ViaTarget> {
        self.targets.iter().filter(|t| t.path.is_some())
    }
}
