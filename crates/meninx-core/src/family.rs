//! Session families (`docs/session-family.md`): a workspace session's child sessions either
//! share its folder and worktrees or get their own worktrees branched from its branches; the
//! parent merges a child back, a child syncs from the parent. At most two levels below a root.

use std::path::Path;

use crate::error::{Error, Result};
use crate::paths::{Paths, ensure_dir};
use crate::registry::{RepoId, RepoStore};
use crate::session::{Session, SessionId, SessionMode, SessionTarget};
use crate::workspace::{RepoFailure, add_child_worktree, add_worktree_at};

/// Levels below a root session (root -> child -> grandchild).
pub const MAX_DEPTH: usize = 2;

/// How many ancestors `s` has (0 = a root).
pub fn depth(sessions: &[Session], s: &Session) -> usize {
    let mut n = 0;
    let mut cur = s.parent.clone();
    while let Some(p) = cur {
        n += 1;
        if n > MAX_DEPTH + 1 {
            break;
        }
        cur = sessions.iter().find(|x| x.id == p).and_then(|x| x.parent.clone());
    }
    n
}

/// The children of `id`.
pub fn children<'a>(sessions: &'a [Session], id: &SessionId) -> Vec<&'a Session> {
    sessions
        .iter()
        .filter(|s| s.parent.as_ref() == Some(id))
        .collect()
}

/// Related sessions of `s`: its parent, its siblings and its children (in list order); for a
/// bot every other agent session; for every session also every bot (so it can report back).
pub fn related<'a>(sessions: &'a [Session], s: &Session) -> Vec<&'a Session> {
    sessions
        .iter()
        .filter(|x| x.id != s.id)
        .filter(|x| {
            // A bot reaches every agent session, and every session reaches the bots (`docs/bots.md`).
            (s.is_bot() && x.kind == crate::session::SessionKind::Agent)
                || x.is_bot()
                || s.bot.as_ref() == Some(&x.id)
                || s.parent.as_ref() == Some(&x.id)
                || x.parent.as_ref() == Some(&s.id)
                || (s.parent.is_some() && x.parent == s.parent)
        })
        .collect()
}

/// Can `parent` get a child?
pub fn check_parent(sessions: &[Session], parent: &Session) -> Result<()> {
    if parent.mode != SessionMode::Workspace || !parent.root.is_absolute() {
        return Err(Error::FamilyNeedsWorkspace(parent.id.to_string()));
    }
    if depth(sessions, parent) + 1 > MAX_DEPTH {
        return Err(Error::FamilyTooDeep);
    }
    Ok(())
}

/// What a new child needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChild {
    /// Provider, account and configuration (the parent's unless chosen otherwise).
    pub target: SessionTarget,
    /// Title; empty = `"<parent title> · <n>"`.
    pub title: String,
    /// Work in the parent's folder and worktrees.
    pub shared: bool,
    /// Separate children: the parent's repositories to give worktrees (empty = all of them).
    pub repos: Vec<RepoId>,
}

/// Create a child of `parent` without persisting it. `precheck` sees the planned session first.
/// Shared: the parent's folder and worktrees as they are. Separate: its own folder, one
/// worktree per picked repo of the parent, started at the parent's branch (a failing repo is
/// returned, not fatal).
pub fn create_child(
    paths: &Paths,
    repos: &RepoStore,
    sessions: &[Session],
    parent: &Session,
    req: &NewChild,
    precheck: impl FnOnce(&Session) -> Result<()>,
) -> Result<(Session, Vec<RepoFailure>)> {
    check_parent(sessions, parent)?;
    for r in &req.repos {
        if parent.worktree(r).is_none() {
            let name = repos.get(r).map_or_else(|| r.to_string(), |x| x.name.clone());
            return Err(Error::RepoNotInParent { name });
        }
    }
    let id = SessionId::new();
    let title = match req.title.trim() {
        "" => format!(
            "{} · {}",
            parent.title,
            children(sessions, &parent.id).len() + 1
        ),
        t => t.to_owned(),
    };
    let root = if req.shared {
        parent.root.clone()
    } else {
        paths.workspace_dir(id.as_str())
    };
    let mut s = Session::new(
        id,
        title,
        req.target.clone(),
        SessionMode::Workspace,
        root.clone(),
    );
    s.parent = Some(parent.id.clone());
    s.shared = req.shared;
    precheck(&s)?;
    if req.shared {
        s.worktrees = parent.worktrees.clone();
        s.bases = parent.bases.clone();
        return Ok((s, Vec::new()));
    }
    if root.exists() {
        return Err(Error::WorktreeExists(root));
    }
    ensure_dir(&root)?;
    let mut failures = Vec::new();
    for w in &parent.worktrees {
        if !req.repos.is_empty() && !req.repos.contains(&w.repo) {
            continue;
        }
        let Some(r) = repos.get(&w.repo) else {
            continue;
        };
        if let Err(error) = add_child_worktree(&mut s, r, &w.branch) {
            failures.push(RepoFailure {
                repo: r.id.clone(),
                name: r.name.clone(),
                error,
            });
        }
    }
    Ok((s, failures))
}

/// Attach one of the parent's repositories to a separate child (its base: the parent's
/// branch). Shared children cannot attach repositories.
pub fn attach_child_repo(
    child: &mut Session,
    parent: &Session,
    repos: &RepoStore,
    repo: &RepoId,
) -> Result<()> {
    if child.shared {
        return Err(Error::SharedChildRepos);
    }
    let r = repos.require(repo)?;
    let w = parent.worktree(repo).ok_or_else(|| Error::RepoNotInParent {
        name: r.name.clone(),
    })?;
    add_child_worktree(child, r, &w.branch)
}

/// Levels of descendants below `s` (0 = no children).
pub fn height(sessions: &[Session], s: &Session) -> usize {
    fn walk(sessions: &[Session], id: &SessionId, level: usize) -> usize {
        // A cycle in a broken store must not recurse for ever.
        if level > MAX_DEPTH + 1 {
            return level;
        }
        children(sessions, id)
            .iter()
            .map(|c| walk(sessions, &c.id, level + 1))
            .max()
            .unwrap_or(level)
    }
    walk(sessions, &s.id, 0)
}

/// What grouping sessions under a new parent needs (`docs/session-family.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewGroup {
    /// The new parent's provider, account and configuration.
    pub target: SessionTarget,
    /// The new parent's title; empty = the members' titles joined with `" + "`.
    pub title: String,
    /// The sessions to put under it, in this order.
    pub members: Vec<SessionId>,
}

/// A checked group: the members' common parent (`None` = they are top-level sessions), the
/// members, and each repository the new parent needs with the branch it starts from (top
/// level: the members' common base; below a parent: that parent's branch).
#[derive(Debug)]
pub struct GroupPlan<'a> {
    /// The members' parent, which the new parent becomes a child of.
    pub parent: Option<&'a Session>,
    /// The members, in the request's order, without duplicates.
    pub members: Vec<&'a Session>,
    /// `(repository, base)` in the order the members name them.
    pub repos: Vec<(RepoId, String)>,
}

/// Check that `ids` can go under one new parent: workspace sessions, none a shared child, all
/// with the same parent (none, or one session: the new parent is then inserted between them),
/// and the family stays within [`MAX_DEPTH`] with the extra level. Top-level members must agree
/// on each repository's base (the new parent starts there).
pub fn check_group<'a>(sessions: &'a [Session], repos: &RepoStore, ids: &[SessionId]) -> Result<GroupPlan<'a>> {
    let mut members: Vec<&Session> = Vec::new();
    for id in ids {
        let s = sessions
            .iter()
            .find(|s| &s.id == id)
            .ok_or_else(|| Error::SessionNotFound(id.to_string()))?;
        if !members.iter().any(|m| m.id == s.id) {
            members.push(s);
        }
    }
    let Some(first) = members.first() else {
        return Err(Error::GroupNoSessions);
    };
    for m in &members {
        if m.mode != SessionMode::Workspace || !m.root.is_absolute() {
            return Err(Error::FamilyNeedsWorkspace(m.id.to_string()));
        }
        if m.shared {
            return Err(Error::GroupSharedChild { title: m.title.clone() });
        }
        if m.parent != first.parent {
            return Err(Error::GroupParentsDiffer);
        }
    }
    let parent = match &first.parent {
        Some(pid) => Some(
            sessions
                .iter()
                .find(|s| &s.id == pid)
                .ok_or_else(|| Error::SessionNotFound(pid.to_string()))?,
        ),
        None => None,
    };
    // The new parent sits where the members are; each member and its descendants go one down.
    let new_depth = parent.map_or(0, |p| depth(sessions, p) + 1);
    if let Some(p) = parent {
        check_parent(sessions, p)?;
    }
    if members.iter().any(|m| new_depth + 1 + height(sessions, m) > MAX_DEPTH) {
        return Err(Error::FamilyTooDeep);
    }
    let mut planned: Vec<(RepoId, Vec<String>)> = Vec::new();
    for m in &members {
        for w in &m.worktrees {
            let base = match parent {
                Some(p) => match p.worktree(&w.repo) {
                    Some(pw) => pw.branch.clone(),
                    None => {
                        let name = repos.get(&w.repo).map_or_else(|| w.repo.to_string(), |r| r.name.clone());
                        return Err(Error::RepoNotInParent { name });
                    }
                },
                None => m.base_of(repos.get(&w.repo), w),
            };
            match planned.iter_mut().find(|(r, _)| r == &w.repo) {
                Some((_, bases)) if !bases.contains(&base) => bases.push(base),
                Some(_) => {}
                None => planned.push((w.repo.clone(), vec![base])),
            }
        }
    }
    let mut out = Vec::new();
    for (repo, bases) in planned {
        if bases.len() > 1 || bases[0].is_empty() {
            let name = repos.get(&repo).map_or_else(|| repo.to_string(), |r| r.name.clone());
            return Err(Error::GroupBasesDiffer {
                name,
                bases: bases.join(", "),
            });
        }
        out.push((repo, bases.into_iter().next().expect("one base")));
    }
    Ok(GroupPlan {
        parent,
        members,
        repos: out,
    })
}

/// A new parent and its members as they are after [`group_sessions`].
#[derive(Debug)]
pub struct Grouped {
    /// The new parent: a top-level workspace session, or a separate child of the members'
    /// former parent.
    pub parent: Session,
    /// The members, now its separate children: each worktree measured against the new
    /// parent's branch of that repository. Their branches and folders are untouched.
    pub members: Vec<Session>,
}

/// Put sessions under a new parent (nothing persisted; see [`check_group`] for what is
/// allowed). The new parent gets a worktree of every repository of the members: top level, from
/// their common base ([`crate::workspace::group_start`], no fetch); below a parent, as a
/// separate child of it. When a worktree cannot be made, everything made is removed again and
/// the error returned. Shared children of a member follow it unchanged (the caller copies the
/// member's new worktree list to them).
pub fn group_sessions(
    paths: &Paths,
    repos: &RepoStore,
    sessions: &[Session],
    req: &NewGroup,
    precheck: impl FnOnce(&Session) -> Result<()>,
) -> Result<Grouped> {
    let plan = check_group(sessions, repos, &req.members)?;
    let title = match req.title.trim() {
        "" => plan
            .members
            .iter()
            .map(|m| m.title.as_str())
            .collect::<Vec<_>>()
            .join(" + "),
        t => t.to_owned(),
    };
    let undo = |s: &Session| {
        let _ = crate::workspace::remove_session_files(paths, s, repos, true, true);
    };
    let parent = match plan.parent {
        Some(p) => {
            let child = NewChild {
                target: req.target.clone(),
                title,
                shared: false,
                repos: plan.repos.iter().map(|(r, _)| r.clone()).collect(),
            };
            let (s, failures) = create_child(paths, repos, sessions, p, &child, precheck)?;
            if let Some(f) = failures.into_iter().next() {
                undo(&s);
                return Err(f.error);
            }
            s
        }
        None => {
            let id = SessionId::new();
            let root = paths.workspace_dir(id.as_str());
            let mut s = Session::new(id, title, req.target.clone(), SessionMode::Workspace, root.clone());
            precheck(&s)?;
            if root.exists() {
                return Err(Error::WorktreeExists(root));
            }
            ensure_dir(&root)?;
            for (rid, base) in &plan.repos {
                let made = repos
                    .require(rid)
                    .and_then(|r| crate::workspace::group_start(r, base).map(|start| (r, start)))
                    .and_then(|(r, start)| add_worktree_at(&mut s, r, &start, base));
                if let Err(e) = made {
                    undo(&s);
                    return Err(e);
                }
            }
            s
        }
    };
    let members = plan
        .members
        .iter()
        .map(|m| {
            let mut m = (*m).clone();
            m.parent = Some(parent.id.clone());
            for w in &mut m.worktrees {
                if let Some(pw) = parent.worktree(&w.repo) {
                    w.base = pw.branch.clone();
                    m.bases.insert(w.repo.clone(), pw.branch.clone());
                }
            }
            m
        })
        .collect();
    Ok(Grouped { parent, members })
}

/// Separate children of `parent` that work in `repo`.
pub fn children_using(sessions: &[Session], parent: &SessionId, repo: &RepoId) -> usize {
    children(sessions, parent)
        .iter()
        .filter(|c| !c.shared && c.worktree(repo).is_some())
        .count()
}

/// What merging a branch into a worktree did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Merged (a merge or squash commit was made).
    Merged,
    /// Nothing to merge.
    UpToDate,
    /// The merge stopped at conflicts in these files (left in progress to resolve).
    Conflicts(Vec<String>),
    /// Git refused or failed (e.g. local changes in the way); nothing changed.
    Failed(String),
}

fn run(dir: &Path, args: &[&str]) -> crate::repo::GitOutput {
    match crate::repo::git_raw(dir, args, &[]) {
        Ok(o) => o,
        Err(e) => crate::repo::GitOutput {
            code: None,
            stdout: Vec::new(),
            stderr: e.to_string().into_bytes(),
        },
    }
}

fn conflicted(dir: &Path) -> Vec<String> {
    let out = run(dir, &["diff", "--name-only", "--diff-filter=U"]);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Merge `branch` into the worktree at `dir`: `--no-ff` with `message`, or `--squash` and a
/// commit with `message`. Uncommitted work is never merged (only commits on `branch`).
pub fn merge_branch(dir: &Path, branch: &str, squash: bool, message: &str) -> MergeOutcome {
    let ahead = run(dir, &["rev-list", "--count", &format!("HEAD..{branch}")]);
    if ahead.code != Some(0) {
        return MergeOutcome::Failed(String::from_utf8_lossy(&ahead.stderr).trim().to_owned());
    }
    if String::from_utf8_lossy(&ahead.stdout).trim() == "0" {
        return MergeOutcome::UpToDate;
    }
    let out = if squash {
        run(dir, &["merge", "--squash", branch])
    } else {
        run(dir, &["merge", "--no-ff", "-m", message, branch])
    };
    if out.code != Some(0) {
        let files = conflicted(dir);
        if !files.is_empty() {
            return MergeOutcome::Conflicts(files);
        }
        let mut why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if why.is_empty() {
            why = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        }
        return MergeOutcome::Failed(why);
    }
    if squash {
        let staged = run(dir, &["diff", "--cached", "--quiet"]);
        if staged.code == Some(0) {
            return MergeOutcome::UpToDate;
        }
        let c = run(dir, &["commit", "-m", message]);
        if c.code != Some(0) {
            return MergeOutcome::Failed(String::from_utf8_lossy(&c.stderr).trim().to_owned());
        }
    }
    MergeOutcome::Merged
}

/// The family part of a session's guidance: who its parent / children are and how work flows
/// between them (`None` for a session without family).
pub fn family_guidance(s: &Session, parent: Option<&Session>, kids: &[&Session]) -> Option<String> {
    if parent.is_none() && kids.is_empty() {
        return None;
    }
    let mut t = String::from("## Session family\n");
    if let Some(p) = parent {
        if s.shared {
            t.push_str(&format!(
                "You are a child session of \"{}\" (`{}`) and share its folder and worktrees. \
                 Only the session holding the folder's write access may edit files (the \
                 parent, unless it was handed over): ask for it with \
                 `meninx_request_write_access`, give it back with `meninx_release_write_access`, and \
                 prefer reading, reviewing and planning otherwise.\n",
                p.title, p.id
            ));
        } else {
            t.push_str(&format!(
                "You are a child session of \"{}\" (`{}`) with your own worktrees: each branch \
                 started at the parent's branch, which is your base. Commit your work here; the \
                 parent merges it (`meninx_merge_child`). Get the parent's newer commits with \
                 `meninx_sync_from_parent`.\n",
                p.title, p.id
            ));
        }
        // One report per task, through one channel: the parent gets it in its
        // `meninx_wait_session` result, or typed in when it does not wait.
        t.push_str(
            "When you finish a task the parent gave you (or stop, blocked), report to it once \
             with `meninx_send_to_session`: what you did, your commits, what is left or what you \
             need. The parent reports to the user from that message.\n",
        );
    }
    if !kids.is_empty() {
        t.push_str("Your child sessions (see `meninx_list_related_sessions`):\n");
        for c in kids {
            t.push_str(&format!(
                "- \"{}\" (`{}`), {}\n",
                c.title,
                c.id,
                if c.shared {
                    "shares your folder"
                } else {
                    "own worktrees branched from yours"
                }
            ));
        }
        t.push_str(
            "Wait for children to finish with `meninx_wait_session` (not by checking \
             `meninx_list_related_sessions` again and again). A child's report \
             (`meninx_send_to_session`) comes in that wait's `messages`, once: report to the \
             user from it; `meninx_read_session` shows more of what a child did. Merge a finished child with `meninx_merge_child`; on \
             conflicts, read both sides (`git diff`, the child's commits) and ask the child \
             before resolving.\n",
        );
        if kids.iter().any(|c| c.shared) {
            t.push_str(
                "You hold this folder's write access by default; a shared child that needs to \
                 edit asks for it when you are idle. Take it back with \
                 `meninx_request_write_access`.\n",
            );
        }
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TempDir;

    fn git(dir: &Path, args: &[&str]) {
        let o = crate::repo::git_raw(dir, args, &[]).unwrap();
        assert_eq!(o.code, Some(0), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "t@example.com"]);
        git(dir, &["config", "user.name", "t"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "init"]);
    }

    fn target() -> SessionTarget {
        SessionTarget {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
        }
    }

    #[test]
    fn family_lifecycle() {
        let t = TempDir::new("family");
        let paths = Paths::new(t.0.join("data"));
        let r1 = t.0.join("r1");
        let r2 = t.0.join("r2");
        repo(&r1);
        repo(&r2);
        let mut repos = RepoStore::open(&paths).unwrap();
        let id1 = repos.register(&r1, false).unwrap().id.clone();
        let id2 = repos.register(&r2, false).unwrap().id.clone();
        let (parent, f, _) = crate::workspace::create_session(
            &paths,
            &repos,
            &crate::workspace::NewSession {
                target: target(),
                title: "P".into(),
                provider_name: "Shell".into(),
                repos: vec![id1.clone()],
                original: false,
                work_path: None,
                refresh_base: false,
                background: false,
                bases: Default::default(),
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(f.is_empty());
        let pw = parent.worktree(&id1).unwrap().clone();
        // The parent commits first: the child starts from it.
        std::fs::write(pw.path.join("p.txt"), "p\n").unwrap();
        git(&pw.path, &["add", "."]);
        git(&pw.path, &["commit", "-q", "-m", "parent work"]);
        let mut all = vec![parent.clone()];

        // Only the parent's repos.
        let bad = NewChild {
            target: target(),
            title: String::new(),
            shared: false,
            repos: vec![id2.clone()],
        };
        assert!(matches!(
            create_child(&paths, &repos, &all, &parent, &bad, |_| Ok(())),
            Err(Error::RepoNotInParent { .. })
        ));
        let req = NewChild {
            repos: Vec::new(),
            ..bad
        };
        let (child, f) = create_child(&paths, &repos, &all, &parent, &req, |_| Ok(())).unwrap();
        assert!(f.is_empty());
        assert_eq!(child.title, "P · 1");
        assert_eq!(child.parent.as_ref(), Some(&parent.id));
        let cw = child.worktree(&id1).unwrap().clone();
        assert_eq!(cw.base, pw.branch, "base = the parent's branch");
        assert!(cw.path.join("p.txt").is_file(), "started at the parent's tip");
        assert!(cw.path.starts_with(&child.root) && child.root != parent.root);
        all.push(child.clone());

        // Shared: the parent's folder and worktrees, nothing on disk.
        let (shared, _) = create_child(
            &paths,
            &repos,
            &all,
            &parent,
            &NewChild {
                target: target(),
                title: "S".into(),
                shared: true,
                repos: Vec::new(),
            },
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!((shared.root.clone(), shared.worktrees.clone()), (parent.root.clone(), parent.worktrees.clone()));
        all.push(shared.clone());
        assert_eq!(children(&all, &parent.id).len(), 2);
        assert_eq!(children_using(&all, &parent.id, &id1), 1, "shared children do not count");
        let mut r: Vec<&str> = related(&all, &child).iter().map(|s| s.title.as_str()).collect();
        r.sort();
        assert_eq!(r, ["P", "S"]);

        // Depth: root -> child -> grandchild; no deeper.
        let (grand, _) = create_child(&paths, &repos, &all, &child, &req, |_| Ok(())).unwrap();
        all.push(grand.clone());
        assert_eq!(depth(&all, &grand), 2);
        assert!(matches!(
            create_child(&paths, &repos, &all, &grand, &req, |_| Ok(())),
            Err(Error::FamilyTooDeep)
        ));

        // The child commits; the parent merges it.
        std::fs::write(cw.path.join("c.txt"), "c\n").unwrap();
        git(&cw.path, &["add", "."]);
        git(&cw.path, &["commit", "-q", "-m", "child work"]);
        assert_eq!(merge_branch(&pw.path, &cw.branch, false, "Merge child"), MergeOutcome::Merged);
        assert!(pw.path.join("c.txt").is_file());
        assert_eq!(merge_branch(&pw.path, &cw.branch, false, "Merge child"), MergeOutcome::UpToDate);

        // Both edit the same line: conflicts are reported and left to resolve.
        std::fs::write(cw.path.join("a.txt"), "child\n").unwrap();
        git(&cw.path, &["commit", "-qam", "child edit"]);
        std::fs::write(pw.path.join("a.txt"), "parent\n").unwrap();
        git(&pw.path, &["commit", "-qam", "parent edit"]);
        assert_eq!(
            merge_branch(&pw.path, &cw.branch, true, "Squash child"),
            MergeOutcome::Conflicts(vec!["a.txt".into()])
        );
        git(&pw.path, &["reset", "-q", "--hard", "HEAD"]);
        // The child syncs from the parent the same way (conflict again here).
        assert!(matches!(
            merge_branch(&cw.path, &pw.branch, false, "Sync"),
            MergeOutcome::Conflicts(_)
        ));
        git(&cw.path, &["merge", "--abort"]);
        // Local changes in the way: refused, nothing changed.
        std::fs::write(pw.path.join("a.txt"), "dirty\n").unwrap();
        assert!(matches!(
            merge_branch(&pw.path, &cw.branch, false, "x"),
            MergeOutcome::Failed(_)
        ));

        // Guidance.
        let g = family_guidance(&child, Some(&parent), &[&grand]).unwrap();
        assert!(g.contains("child session of \"P\"") && g.contains("meninx_merge_child"), "{g}");
        assert!(family_guidance(&shared, Some(&parent), &[]).unwrap().contains("share its folder"));
        let mut lone = parent.clone();
        lone.id = SessionId::new();
        assert!(family_guidance(&lone, None, &[]).is_none());

        // Shared children cannot attach repos; separate ones only the parent's.
        let mut s2 = shared.clone();
        assert!(matches!(
            attach_child_repo(&mut s2, &parent, &repos, &id1),
            Err(Error::SharedChildRepos)
        ));
        let mut c2 = child.clone();
        assert!(matches!(
            attach_child_repo(&mut c2, &parent, &repos, &id2),
            Err(Error::RepoNotInParent { .. })
        ));
    }

    fn session(paths: &Paths, repos: &RepoStore, title: &str, ids: &[RepoId]) -> Session {
        let (s, f, _) = crate::workspace::create_session(
            paths,
            repos,
            &crate::workspace::NewSession {
                target: target(),
                title: title.into(),
                provider_name: "Shell".into(),
                repos: ids.to_vec(),
                original: false,
                work_path: None,
                refresh_base: false,
                background: false,
                bases: Default::default(),
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(f.is_empty());
        s
    }

    fn group(title: &str, members: &[&Session]) -> NewGroup {
        NewGroup {
            target: target(),
            title: title.into(),
            members: members.iter().map(|m| m.id.clone()).collect(),
        }
    }

    /// Replace the stored copies of `new` in `all` (or add them).
    fn put(all: &mut Vec<Session>, new: &[&Session]) {
        for s in new {
            all.retain(|x| x.id != s.id);
            all.push((*s).clone());
        }
    }

    #[test]
    fn grouping_under_a_new_parent() {
        let t = TempDir::new("family-group");
        let paths = Paths::new(t.0.join("data"));
        let (r1, r2) = (t.0.join("r1"), t.0.join("r2"));
        repo(&r1);
        repo(&r2);
        let mut repos = RepoStore::open(&paths).unwrap();
        let id1 = repos.register(&r1, false).unwrap().id.clone();
        let id2 = repos.register(&r2, false).unwrap().id.clone();
        let a = session(&paths, &repos, "A", std::slice::from_ref(&id1));
        let b = session(&paths, &repos, "B", &[id1.clone(), id2.clone()]);
        let aw = a.worktree(&id1).unwrap().clone();
        std::fs::write(aw.path.join("a2.txt"), "a\n").unwrap();
        git(&aw.path, &["add", "."]);
        git(&aw.path, &["commit", "-q", "-m", "a work"]);
        // main moves on after A was made: the new parent starts at today's main.
        std::fs::write(r1.join("m.txt"), "m\n").unwrap();
        git(&r1, &["add", "."]);
        git(&r1, &["commit", "-q", "-m", "main moves"]);
        let mut all = vec![a.clone(), b.clone()];

        assert!(matches!(
            group_sessions(&paths, &repos, &all, &group("", &[]), |_| Ok(())),
            Err(Error::GroupNoSessions)
        ));
        // Top level: one base per repository.
        let mut other_base = b.clone();
        other_base.bases.insert(id1.clone(), "release".into());
        assert!(matches!(
            check_group(&[a.clone(), other_base], &repos, &[a.id.clone(), b.id.clone()]),
            Err(Error::GroupBasesDiffer { .. })
        ));

        let g = group_sessions(&paths, &repos, &all, &group("", &[&a, &b, &a]), |_| Ok(())).unwrap();
        let p = g.parent;
        assert_eq!(p.title, "A + B", "duplicates dropped, titles joined");
        assert_eq!((p.parent.clone(), p.shared), (None, false));
        assert!(p.root.starts_with(paths.workspaces_dir()) && p.root != a.root);
        let (p1, p2) = (p.worktree(&id1).unwrap().clone(), p.worktree(&id2).unwrap().clone());
        assert_eq!((p1.base.as_str(), p2.base.as_str()), ("main", "main"));
        assert_eq!(p.bases.get(&id1).map(String::as_str), Some("main"));
        assert!(p1.path.join("m.txt").is_file(), "started at main's tip");
        let [a2, b2] = [&g.members[0], &g.members[1]];
        assert_eq!((a2.id.clone(), b2.id.clone()), (a.id.clone(), b.id.clone()));
        assert_eq!(a2.parent.as_ref(), Some(&p.id));
        let a2w = a2.worktree(&id1).unwrap();
        assert_eq!((a2w.base.as_str(), a2w.branch.as_str(), a2w.path.as_path()), (p1.branch.as_str(), aw.branch.as_str(), aw.path.as_path()));
        assert_eq!(a2.bases.get(&id1), Some(&p1.branch));
        assert_eq!(b2.worktree(&id2).unwrap().base, p2.branch);
        assert_eq!(a2.root, a.root, "folders stay where they are");
        // The parent merges an adopted child like any other.
        assert_eq!(merge_branch(&p1.path, &aw.branch, false, "Merge A"), MergeOutcome::Merged);
        assert!(p1.path.join("a2.txt").is_file() && p1.path.join("m.txt").is_file());
        put(&mut all, &[&p, a2, b2]);

        // Mixed parents and shared children are refused.
        let c = session(&paths, &repos, "C", std::slice::from_ref(&id1));
        all.push(c.clone());
        assert!(matches!(check_group(&all, &repos, &[a.id.clone(), c.id.clone()]), Err(Error::GroupParentsDiffer)));
        let shared_req = NewChild {
            target: target(),
            title: "S".into(),
            shared: true,
            repos: Vec::new(),
        };
        let (s, _) = create_child(&paths, &repos, &all, a2, &shared_req, |_| Ok(())).unwrap();
        all.push(s.clone());
        assert!(matches!(check_group(&all, &repos, std::slice::from_ref(&s.id)), Err(Error::GroupSharedChild { .. })));
        // A child of a root that has its own children would end up three levels down.
        assert_eq!(height(&all, &p), 2);
        assert!(matches!(check_group(&all, &repos, std::slice::from_ref(&a.id)), Err(Error::FamilyTooDeep)));
        // A root whose grandchildren exist cannot go below a new parent either.
        let (cc, _) = create_child(&paths, &repos, &all, &c, &NewChild { title: "CC".into(), shared: false, ..shared_req.clone() }, |_| Ok(())).unwrap();
        all.push(cc.clone());
        assert!(check_group(&all, &repos, std::slice::from_ref(&c.id)).is_ok(), "one level below is fine");
        let (ccc, _) = create_child(&paths, &repos, &all, &cc, &NewChild { title: "CCC".into(), shared: false, ..shared_req.clone() }, |_| Ok(())).unwrap();
        all.push(ccc);
        assert!(matches!(check_group(&all, &repos, std::slice::from_ref(&c.id)), Err(Error::FamilyTooDeep)));

        // Between a parent and some of its children: a separate child of the parent.
        let m = group_sessions(&paths, &repos, &all, &group("M", &[b2]), |_| Ok(())).unwrap();
        let mp = &m.parent;
        assert_eq!(mp.parent.as_ref(), Some(&p.id));
        assert!(!mp.shared);
        let mw = mp.worktree(&id2).unwrap();
        assert_eq!(mw.base, p2.branch, "the middle parent is measured against the old parent");
        assert_eq!(m.members[0].parent.as_ref(), Some(&mp.id));
        assert_eq!(m.members[0].worktree(&id2).unwrap().base, mw.branch);
        assert_eq!(m.members[0].worktree(&id1).unwrap().base, mp.worktree(&id1).unwrap().branch);
    }

    #[test]
    fn grouping_undoes_a_failed_parent() {
        let t = TempDir::new("family-group-undo");
        let paths = Paths::new(t.0.join("data"));
        let r1 = t.0.join("r1");
        repo(&r1);
        let mut repos = RepoStore::open(&paths).unwrap();
        let id1 = repos.register(&r1, false).unwrap().id.clone();
        let mut a = session(&paths, &repos, "A", std::slice::from_ref(&id1));
        // A base that exists nowhere: the parent's worktree cannot start.
        a.bases.insert(id1.clone(), "gone".into());
        let before = std::fs::read_dir(paths.workspaces_dir()).unwrap().count();
        assert!(matches!(
            group_sessions(&paths, &repos, std::slice::from_ref(&a), &group("", &[&a]), |_| Ok(())),
            Err(Error::OriginBranchMissing(_))
        ));
        assert_eq!(std::fs::read_dir(paths.workspaces_dir()).unwrap().count(), before, "no folder left");
    }

    #[test]
    fn needs_a_workspace_parent() {
        let mut p = Session::new(
            SessionId::new(),
            "p",
            target(),
            SessionMode::OriginalRepo,
            std::env::temp_dir(),
        );
        assert!(matches!(check_parent(&[], &p), Err(Error::FamilyNeedsWorkspace(_))));
        p.mode = SessionMode::Workspace;
        assert!(check_parent(&[], &p).is_ok());
    }
}
