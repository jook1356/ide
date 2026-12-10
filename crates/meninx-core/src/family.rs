//! Session families (`docs/session-family.md`): a workspace session's child sessions either
//! share its folder and work targets or get their own worktrees branched from its branches (and
//! the parent's other targets as they are: original repositories and folders cannot be
//! branched); the parent merges a child back, a child syncs from the parent. A session with no
//! target at all has children too. At most two levels below a root.

use std::path::Path;

use crate::error::{Error, Result};
use crate::paths::{Paths, ensure_dir};
use crate::registry::{RepoId, RepoStore};
use crate::session::{Session, SessionId, SessionKind, SessionMode, SessionTarget};
use crate::workspace::{RepoFailure, add_child_worktree};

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

/// Can `parent` get a child (a workspace session)?
pub fn check_parent(sessions: &[Session], parent: &Session) -> Result<()> {
    if !parent.is_workspace() || !parent.root.is_absolute() {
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
    /// Separate children: the parent's worktree repositories to give worktrees (empty = all of
    /// them).
    pub repos: Vec<RepoId>,
}

/// Create a child of `parent` without persisting it. `precheck` sees the planned session first.
/// Shared: the parent's folder and targets as they are. Separate: its own folder, one worktree
/// per picked worktree repo of the parent, started at the parent's branch (a failing repo is
/// returned, not fatal), and the parent's original repositories and folders as they are.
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
        if parent.worktree(r).is_none_or(|w| w.original) {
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
    let mut s = Session::new(id, title, req.target.clone(), SessionMode::Workspace, root.clone());
    s.work_paths = parent.work_paths.clone();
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
    s.worktrees = parent.worktrees.iter().filter(|w| w.original).cloned().collect();
    let mut failures = Vec::new();
    for w in parent.own_worktrees() {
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
    let w = parent.worktree(repo).filter(|w| !w.original).ok_or_else(|| Error::RepoNotInParent {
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

/// A checked group: the members' common parent (`None` = they are top-level sessions) and the
/// members.
#[derive(Debug)]
pub struct GroupPlan<'a> {
    /// The members' parent, which the new parent becomes a child of.
    pub parent: Option<&'a Session>,
    /// The members, in the request's order, without duplicates.
    pub members: Vec<&'a Session>,
}

/// Check that `ids` can go under one new parent (`docs/session-family.md`): agent sessions of
/// any 작업 방식 (not a bot or a login terminal), none a shared child (it lives in its parent's
/// folder), all with the same parent (none, or one session: the new parent then goes in
/// between), and the family stays within [`MAX_DEPTH`] with the extra level. Nothing about
/// repositories or branches: the new parent is made like any new session, and grouping only
/// sets the members' `parent` ([`adopt`]).
pub fn check_group<'a>(sessions: &'a [Session], ids: &[SessionId]) -> Result<GroupPlan<'a>> {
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
        if m.kind != SessionKind::Agent || m.mode == SessionMode::Bot {
            return Err(Error::GroupNotAgent { title: m.title.clone() });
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
    if members.iter().any(|m| new_depth + 1 + height(sessions, m) > MAX_DEPTH) {
        return Err(Error::FamilyTooDeep);
    }
    Ok(GroupPlan { parent, members })
}

/// The members of `plan` as they are under the new parent `parent` (nothing persisted): only
/// their `parent` changes; folders, worktrees, branches and bases stay.
pub fn adopt(plan: &GroupPlan<'_>, parent: &SessionId) -> Vec<Session> {
    plan.members
        .iter()
        .map(|m| {
            let mut m = (*m).clone();
            m.parent = Some(parent.clone());
            m
        })
        .collect()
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
                "You are a child session of \"{}\" (`{}`) with your own folder. Commit your work \
                 here; the parent merges your branches into its own of the same repositories \
                 (`meninx_merge_child`). Get the parent's newer commits with \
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
                    "own folder"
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
                originals: Vec::new(),
                work_paths: Vec::new(),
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
                originals: Vec::new(),
                work_paths: Vec::new(),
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

    #[test]
    fn grouping_sets_the_parent_only() {
        use crate::session::WorkPath;
        let t = TempDir::new("family-group");
        let paths = Paths::new(t.0.join("data"));
        let r1 = t.0.join("r1");
        repo(&r1);
        let mut repos = RepoStore::open(&paths).unwrap();
        let id1 = repos.register(&r1, false).unwrap().id.clone();
        let w = session(&paths, &repos, "W", std::slice::from_ref(&id1));
        let mut o = w.clone();
        (o.id, o.title, o.mode) = (SessionId::new(), "O".into(), SessionMode::OriginalRepo);
        let mut d = Session::new(SessionId::new(), "D", target(), SessionMode::Workspace, t.0.join("d"));
        d.work_paths = vec![WorkPath::Ssh { host: "box".into(), path: "/srv".into(), via: None }];
        let p = session(&paths, &repos, "P", &[]);
        let mut all = vec![w.clone(), o.clone(), d.clone(), p.clone()];

        assert!(matches!(check_group(&all, &[]), Err(Error::GroupNoSessions)));
        // Every 작업 방식 goes; duplicates are dropped; nothing but `parent` changes.
        let plan = check_group(&all, &[w.id.clone(), o.id.clone(), d.id.clone(), w.id.clone()]).unwrap();
        assert!(plan.parent.is_none());
        let moved = adopt(&plan, &p.id);
        assert_eq!(moved.len(), 3);
        for (m, before) in moved.iter().zip([&w, &o, &d]) {
            assert_eq!(m.parent.as_ref(), Some(&p.id));
            let mut back = m.clone();
            back.parent = None;
            assert_eq!(&back, before, "only the parent changes");
        }
        all.retain(|x| !moved.iter().any(|m| m.id == x.id));
        all.extend(moved.iter().cloned());

        // Mixed parents, shared children, bots and login terminals are refused.
        let c = session(&paths, &repos, "C", std::slice::from_ref(&id1));
        all.push(c.clone());
        assert!(matches!(check_group(&all, &[w.id.clone(), c.id.clone()]), Err(Error::GroupParentsDiffer)));
        let mut shared = c.clone();
        (shared.id, shared.parent, shared.shared) = (SessionId::new(), Some(c.id.clone()), true);
        all.push(shared.clone());
        assert!(matches!(check_group(&all, std::slice::from_ref(&shared.id)), Err(Error::GroupSharedChild { .. })));
        let mut bot = c.clone();
        (bot.id, bot.mode) = (SessionId::new(), SessionMode::Bot);
        let mut login = c.clone();
        (login.id, login.kind) = (SessionId::new(), SessionKind::Login);
        all.extend([bot.clone(), login.clone()]);
        assert!(matches!(check_group(&all, std::slice::from_ref(&bot.id)), Err(Error::GroupNotAgent { .. })));
        assert!(matches!(check_group(&all, std::slice::from_ref(&login.id)), Err(Error::GroupNotAgent { .. })));

        // Between a parent and some of its children: the new parent goes in between.
        let plan = check_group(&all, std::slice::from_ref(&w.id)).unwrap();
        assert_eq!(plan.parent.map(|x| &x.id), Some(&p.id));
        // A root with grandchildren cannot go below a new parent.
        let mut gc = c.clone();
        (gc.id, gc.parent) = (SessionId::new(), Some(shared.id.clone()));
        all.push(gc);
        assert_eq!(height(&all, &c), 2);
        assert!(matches!(check_group(&all, std::slice::from_ref(&c.id)), Err(Error::FamilyTooDeep)));
        assert!(check_group(&all, std::slice::from_ref(&p.id)).is_ok(), "one level of children is fine");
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

    #[test]
    fn mixed_parents_have_children() {
        use crate::session::WorkPath;
        let t = TempDir::new("family-mixed");
        let paths = Paths::new(t.0.join("data"));
        let (r1, r2) = (t.0.join("r1"), t.0.join("r2"));
        repo(&r1);
        repo(&r2);
        let mut repos = RepoStore::open(&paths).unwrap();
        let id1 = repos.register(&r1, false).unwrap().id.clone();
        let id2 = repos.register(&r2, false).unwrap().id.clone();
        let work = t.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let (p, _, _) = crate::workspace::create_session(
            &paths,
            &repos,
            &crate::workspace::NewSession {
                target: target(),
                title: "P".into(),
                provider_name: "Shell".into(),
                repos: vec![id1.clone()],
                originals: vec![id2.clone()],
                work_paths: vec![WorkPath::Dir(work.clone())],
                refresh_base: false,
                background: false,
                bases: Default::default(),
            },
            |_| Ok(()),
        )
        .unwrap();
        check_parent(&[], &p).unwrap();
        let req = |title: &str, shared: bool, repos: Vec<RepoId>| NewChild { target: target(), title: title.into(), shared, repos };
        // Separate: its own worktree of the parent's worktree repo, the original and the folder
        // as they are.
        let (c, f) = create_child(&paths, &repos, std::slice::from_ref(&p), &p, &req("C", false, vec![]), |_| Ok(())).unwrap();
        assert!(f.is_empty() && !c.shared && c.root != p.root);
        assert_eq!(c.own_worktrees().count(), 1);
        assert!(c.worktrees.iter().any(|w| w.original && w.repo == id2));
        assert_eq!(c.work_paths, p.work_paths);
        // An original repository cannot be branched.
        assert!(matches!(
            create_child(&paths, &repos, std::slice::from_ref(&p), &p, &req("X", false, vec![id2]), |_| Ok(())),
            Err(Error::RepoNotInParent { .. })
        ));
        // A session with no target at all has children too: shared in its folder, separate in
        // a folder of its own.
        let (e, _, _) = crate::workspace::create_session(
            &paths,
            &repos,
            &crate::workspace::NewSession { title: "E".into(), repos: vec![], originals: vec![], work_paths: vec![], ..crate::workspace::NewSession {
                target: target(), title: String::new(), provider_name: "Shell".into(), repos: vec![], originals: vec![],
                work_paths: vec![], refresh_base: false, background: false, bases: Default::default() } },
            |_| Ok(()),
        )
        .unwrap();
        assert!(e.folder_only());
        let (sh, _) = create_child(&paths, &repos, std::slice::from_ref(&e), &e, &req("S", true, vec![]), |_| Ok(())).unwrap();
        assert!(sh.shared && sh.root == e.root && sh.folder_only());
        let (c2, _) = create_child(&paths, &repos, std::slice::from_ref(&e), &e, &req("C2", false, vec![]), |_| Ok(())).unwrap();
        assert!(c2.folder_only() && c2.root != e.root && c2.root.is_dir());
        crate::workspace::remove_session_files(&paths, &sh, &repos, true, true).unwrap();
        assert!(e.root.is_dir());
        crate::workspace::remove_session_files(&paths, &c2, &repos, true, true).unwrap();
        assert!(!c2.root.exists());
    }
}
