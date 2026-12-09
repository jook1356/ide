//! The SSH hosts 원격(SSH) sessions were made with, newest first (`ssh-hosts.json`), so a host
//! typed once (not in `~/.ssh/config`) is offered as a chip next time (`docs/ssh-workspace.md`).

use std::path::PathBuf;

use crate::error::Result;
use crate::paths::{Paths, read_json, write_json};

/// How many are kept.
pub const MAX_RECENT: usize = 12;

fn file(paths: &Paths) -> PathBuf {
    paths.root().join("ssh-hosts.json")
}

/// The hosts, newest first (none when the file is missing or unreadable: logged).
pub fn list(paths: &Paths) -> Vec<String> {
    match read_json::<Vec<String>>(&file(paths)) {
        Ok(v) => v.unwrap_or_default(),
        Err(e) => {
            tracing::warn!("recent SSH hosts not read: {e}");
            Vec::new()
        }
    }
}

/// Put `host` first (once; the same host in another case counts as it).
pub fn record(paths: &Paths, host: &str) -> Result<()> {
    let host = host.trim();
    if host.is_empty() {
        return Ok(());
    }
    let mut v = list(paths);
    v.retain(|h| !h.eq_ignore_ascii_case(host));
    v.insert(0, host.to_owned());
    v.truncate(MAX_RECENT);
    write_json(&file(paths), &v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_util::TempDir;

    #[test]
    fn newest_first_once_and_capped() {
        let t = TempDir::new("ssh-recent");
        let p = Paths::new(&t.0);
        assert!(list(&p).is_empty());
        record(&p, "a@h1").unwrap();
        record(&p, " b@h2 ").unwrap();
        record(&p, "A@H1").unwrap();
        assert_eq!(list(&p), ["A@H1", "b@h2"]);
        for i in 0..20 {
            record(&p, &format!("h{i}")).unwrap();
        }
        assert_eq!(list(&p).len(), MAX_RECENT);
        assert_eq!(list(&p)[0], "h19");
    }
}
