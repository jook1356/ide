//! Folders entered through a command prefix (`docs/via.md`): the roots a session's explorer
//! shows beside its own folder ([`ViaRoot`], kept with the session) and the server's saved
//! 들어가기 list ([`ViaEntry`], `via-entries.json`). What a prefix is and how files are handled
//! behind it is the server's (`meninx-server/src/via`); here are only the records.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::paths::{Paths, read_json, write_json};

/// Where a prefix's processes start.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViaRunner {
    /// The Meninx server's own machine (`wsl -e`, Docker Desktop's `docker exec` …).
    #[default]
    Local,
    /// An SSH host (a `~/.ssh/config` Host or `user@host`).
    Ssh {
        /// The SSH target.
        host: String,
    },
}

impl ViaRunner {
    /// `local` or the host, for keys and logs.
    pub fn label(&self) -> &str {
        match self {
            ViaRunner::Local => "local",
            ViaRunner::Ssh { host } => host,
        }
    }
}

/// A folder behind a prefix shown in a session's explorer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ViaRoot {
    /// Where the prefix runs.
    #[serde(default)]
    pub runner: ViaRunner,
    /// The command prefix (`docker exec -i -u 10000:10000 box`).
    pub prefix: String,
    /// The folder behind it (absolute, `/` separators).
    pub path: String,
    /// What the explorer calls it (a container's name).
    #[serde(default)]
    pub name: String,
}

impl ViaRoot {
    /// The key its files are asked by (in the place of a repository id, as
    /// [`crate::work_dir_key`]).
    pub fn key(&self) -> String {
        via_key(&self.runner, &self.prefix, &self.path)
    }
}

/// The key of a folder behind a prefix: 8 hex digits of runner, prefix and path.
pub fn via_key(runner: &ViaRunner, prefix: &str, path: &str) -> String {
    // The prefix and the path are case-sensitive, unlike a work folder's.
    let text = format!("via://{}\n{}\n{}", runner.label(), prefix.trim(), path.trim_end_matches('/'));
    let mut h: u32 = 0x811c_9dc5;
    for b in text.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

/// The user a prefix runs as, when it names one: `-u <user>` / `--user <user>` /
/// `--user=<user>` (docker, podman, sudo). For the explorer's badge.
pub fn prefix_user(words: &[String]) -> Option<String> {
    let mut it = words.iter().skip(1);
    while let Some(w) = it.next() {
        if w == "--" {
            break;
        }
        if w == "-u" || w == "--user" {
            return it.next().cloned().filter(|u| !u.is_empty());
        }
        if let Some(u) = w.strip_prefix("--user=") {
            return Some(u.to_owned()).filter(|u| !u.is_empty());
        }
    }
    None
}

/// A name for a prefix without one: its last word that is no option (a container, a distro, a
/// user), else its command.
pub fn prefix_name(words: &[String]) -> String {
    words
        .iter()
        .skip(1)
        .rev()
        .find(|w| !w.starts_with('-'))
        .or(words.first())
        .cloned()
        .unwrap_or_default()
}

/// One saved 들어가기 of a server (설정 → 서버).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ViaEntry {
    /// Its name in the lists.
    pub name: String,
    /// Where the prefix runs.
    #[serde(default)]
    pub runner: ViaRunner,
    /// The command prefix.
    pub prefix: String,
    /// The folder opened first (empty: `/`).
    #[serde(default)]
    pub path: String,
}

/// Most saved entries.
pub const MAX_ENTRIES: usize = 200;

fn file(paths: &Paths) -> PathBuf {
    paths.root().join("via-entries.json")
}

/// The server's saved 들어가기 (none when the file is missing or unreadable: logged).
pub fn entries(paths: &Paths) -> Vec<ViaEntry> {
    match read_json::<Vec<ViaEntry>>(&file(paths)) {
        Ok(v) => v.unwrap_or_default(),
        Err(e) => {
            tracing::warn!("saved via entries not read: {e}");
            Vec::new()
        }
    }
}

/// Replace the saved list (trimmed; entries without a prefix dropped, the same runner + prefix
/// + folder kept once).
pub fn set_entries(paths: &Paths, list: &[ViaEntry]) -> Result<Vec<ViaEntry>> {
    let mut out: Vec<ViaEntry> = Vec::new();
    for e in list {
        let e = ViaEntry {
            name: e.name.trim().to_owned(),
            runner: e.runner.clone(),
            prefix: e.prefix.trim().to_owned(),
            path: e.path.trim().to_owned(),
        };
        if e.prefix.is_empty() || out.iter().any(|o| same_entry(o, &e)) {
            continue;
        }
        out.push(e);
        if out.len() == MAX_ENTRIES {
            break;
        }
    }
    write_json(&file(paths), &out)?;
    Ok(out)
}

fn same_entry(a: &ViaEntry, b: &ViaEntry) -> bool {
    a.runner == b.runner && a.prefix == b.prefix && a.path.trim_end_matches('/') == b.path.trim_end_matches('/')
}

/// Add `e` to the saved list unless it is there (same runner, prefix and folder).
pub fn add_entry(paths: &Paths, e: ViaEntry) -> Result<Vec<ViaEntry>> {
    let mut list = entries(paths);
    list.push(e);
    set_entries(paths, &list)
}

/// Whether `path` can be a folder behind a prefix: absolute POSIX, no control characters.
pub fn valid_via_path(path: &str) -> bool {
    Path::new(path).to_str().is_some() && path.starts_with('/') && !path.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_util::TempDir;

    fn words(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn keys_tell_runner_prefix_and_path_apart() {
        let ssh = ViaRunner::Ssh { host: "box".into() };
        let k = via_key(&ssh, "docker exec -i a", "/opt/data");
        assert_eq!(k.len(), 8);
        assert!(k.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(k, via_key(&ssh, " docker exec -i a ", "/opt/data/"));
        assert_ne!(k, via_key(&ViaRunner::Local, "docker exec -i a", "/opt/data"));
        assert_ne!(k, via_key(&ssh, "docker exec -i b", "/opt/data"));
        assert_ne!(k, via_key(&ssh, "docker exec -i a", "/opt/Data"));
    }

    #[test]
    fn users_and_names_of_prefixes() {
        assert_eq!(prefix_user(&words("docker exec -i -u 10000:10000 box")).as_deref(), Some("10000:10000"));
        assert_eq!(prefix_user(&words("podman exec --user=app -i box")).as_deref(), Some("app"));
        assert_eq!(prefix_user(&words("sudo -n -u hermes")).as_deref(), Some("hermes"));
        assert_eq!(prefix_user(&words("wsl -d Ubuntu -e")), None);
        assert_eq!(prefix_user(&words("kubectl exec -i pod -- -u x")), None);
        assert_eq!(prefix_name(&words("docker exec -i -u 10000:10000 box")), "box");
        assert_eq!(prefix_name(&words("wsl -d Ubuntu -e")), "Ubuntu");
        assert_eq!(prefix_name(&words("wsl -e")), "wsl");
    }

    #[test]
    fn entries_are_saved_once() {
        let t = TempDir::new("via-entries");
        let p = Paths::new(&t.0);
        assert!(entries(&p).is_empty());
        let e = |name: &str, prefix: &str, path: &str| ViaEntry {
            name: name.into(),
            runner: ViaRunner::Ssh { host: "box".into() },
            prefix: prefix.into(),
            path: path.into(),
        };
        add_entry(&p, e("게이트웨이", " docker exec -i gw ", "/opt/data")).unwrap();
        add_entry(&p, e("again", "docker exec -i gw", "/opt/data/")).unwrap();
        add_entry(&p, e("empty", "  ", "/")).unwrap();
        let mut local = e("wsl", "wsl -e", "");
        local.runner = ViaRunner::Local;
        add_entry(&p, local.clone()).unwrap();
        let list = entries(&p);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], e("게이트웨이", "docker exec -i gw", "/opt/data"));
        assert_eq!(list[1], local);
        assert_eq!(set_entries(&p, &[]).unwrap(), []);
        assert!(entries(&p).is_empty());
    }
}
