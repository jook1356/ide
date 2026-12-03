//! Branch tips read from a repository's git dir files, without starting git: loose refs, then
//! `packed-refs` (`docs/branch-badge.md`). The session list's badge compares them every
//! 30 s to see which repos moved; reading a few small files costs far less than a git process.
//!
//! A repository in the `reftable` format keeps no ref files: [`Refs::open`] then asks git once
//! (`for-each-ref`), and [`Refs::head`] asks it for HEAD.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The refs of one repository (its common git dir), read once.
pub struct Refs {
    common: PathBuf,
    packed: HashMap<String, String>,
    /// `reftable` repositories: every ref, from git.
    table: Option<HashMap<String, String>>,
}

/// What HEAD of a worktree points at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// The branch's ref (`refs/heads/<name>`), `None` when detached.
    pub branch: Option<String>,
    /// The commit, `None` on an unborn branch.
    pub sha: Option<String>,
}

fn is_sha(s: &str) -> bool {
    (40..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `packed-refs`: `<sha> <ref>` lines; `^<sha>` (peeled tags) and `#` lines skipped.
fn parse_packed(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let (sha, name) = l.trim_end().split_once(' ')?;
            is_sha(sha).then(|| (name.to_owned(), sha.to_ascii_lowercase()))
        })
        .collect()
}

impl Refs {
    /// The refs of the repository whose common git dir is `common`.
    pub fn open(common: &Path) -> Refs {
        let table = common.join("reftable").is_dir().then(|| {
            let out = meninx_core::git_raw(common, &["for-each-ref", "--format=%(objectname) %(refname)"], &[])
                .ok()
                .filter(|o| o.code == Some(0))
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            parse_packed(&out)
        });
        let packed = std::fs::read_to_string(common.join("packed-refs"))
            .map(|t| parse_packed(&t))
            .unwrap_or_default();
        Refs {
            common: common.to_owned(),
            packed,
            table,
        }
    }

    /// The commit `name` (`refs/heads/x`, `refs/remotes/origin/x`) points at (`None`: no such
    /// ref). A symbolic ref is followed a few levels.
    pub fn tip(&self, name: &str) -> Option<String> {
        if let Some(t) = &self.table {
            return t.get(name).cloned();
        }
        let mut name = name.to_owned();
        for _ in 0..5 {
            let Ok(text) = std::fs::read_to_string(self.common.join(&name)) else {
                return self.packed.get(&name).cloned();
            };
            let text = text.trim();
            match text.strip_prefix("ref:") {
                Some(target) => name = target.trim().to_owned(),
                None => return is_sha(text).then(|| text.to_ascii_lowercase()),
            }
        }
        None
    }

    /// HEAD of the worktree at `root` whose own git dir is `git_dir`.
    pub fn head(&self, git_dir: &Path, root: &Path) -> Head {
        if self.table.is_some() {
            let git = |args: &[&str]| {
                meninx_core::git_raw(root, args, &[("GIT_OPTIONAL_LOCKS", "0")])
                    .ok()
                    .filter(|o| o.code == Some(0))
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                    .filter(|s| !s.is_empty())
            };
            return Head {
                branch: git(&["symbolic-ref", "--quiet", "HEAD"]),
                sha: git(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]),
            };
        }
        let Ok(text) = std::fs::read_to_string(git_dir.join("HEAD")) else {
            return Head::default();
        };
        let text = text.trim();
        match text.strip_prefix("ref:") {
            Some(target) => {
                let branch = target.trim().to_owned();
                Head {
                    sha: self.tip(&branch),
                    branch: Some(branch),
                }
            }
            None => Head {
                branch: None,
                sha: is_sha(text).then(|| text.to_ascii_lowercase()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jail::testutil::*;

    #[test]
    fn tips_from_loose_and_packed_refs_like_git() {
        let t = tmp("refs");
        let repo = t.join("repo");
        init_repo(&repo, &[("a.txt", "a")]);
        let wt = t.join("wt");
        git(&repo, &["worktree", "add", "-q", "-b", "meninx/w", wt.to_str().unwrap()]);
        let rev = |dir: &Path, r: &str| git(dir, &["rev-parse", r]).trim().to_owned();
        let common = crate::fsops::git_common_dir(&wt).unwrap();
        let wt_git = crate::fsops::per_worktree_git_dir(&wt).unwrap();
        let refs = Refs::open(&common);
        let head = refs.head(&wt_git, &wt);
        assert_eq!(head.branch.as_deref(), Some("refs/heads/meninx/w"));
        assert_eq!(head.sha, Some(rev(&wt, "HEAD")));
        assert_eq!(refs.tip("refs/heads/missing"), None);

        // A commit in the worktree moves its branch; packing moves the refs into packed-refs.
        std::fs::write(wt.join("b.txt"), "b").unwrap();
        git(&wt, &["add", "b.txt"]);
        git(&wt, &["commit", "-q", "-m", "b"]);
        git(&repo, &["update-ref", "refs/remotes/origin/meninx/w", "HEAD"]);
        git(&repo, &["pack-refs", "--all"]);
        let refs = Refs::open(&common);
        assert_eq!(refs.head(&wt_git, &wt).sha, Some(rev(&wt, "HEAD")));
        assert_eq!(refs.tip("refs/remotes/origin/meninx/w"), Some(rev(&repo, "HEAD")));
        // A loose ref written after packing wins over the packed one.
        git(&wt, &["commit", "-q", "--allow-empty", "-m", "c"]);
        let refs = Refs::open(&common);
        assert_eq!(refs.tip("refs/heads/meninx/w"), Some(rev(&wt, "HEAD")));
        // Detached.
        git(&wt, &["checkout", "-q", "--detach"]);
        assert_eq!(
            Refs::open(&common).head(&wt_git, &wt),
            Head {
                branch: None,
                sha: Some(rev(&wt, "HEAD"))
            }
        );
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn packed_refs_lines() {
        let a = "a".repeat(40);
        let b = "B".repeat(40);
        let text = format!("# pack-refs with: peeled fully-peeled sorted\n{a} refs/heads/x\n{b} refs/tags/v1\n^{a}\n");
        let m = parse_packed(&text);
        assert_eq!(m.get("refs/heads/x"), Some(&a));
        assert_eq!(m.get("refs/tags/v1"), Some(&"b".repeat(40)));
        assert_eq!(m.len(), 2);
    }
}
