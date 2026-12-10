//! Session workspaces, mirroring Hermes Desk's `Workspace` (`src/main/workspace.ts`):
//! a session folder `<data>/workspaces/<id>/` holding one worktree per attached repository
//! (`<folder>/<repo name>` on branch `meninx/<id>`), the session guidance (Desk's `HERMES.md`
//! text), attach / detach, and deletion cleanup. A session mixes work targets
//! (`docs/work-targets.md`): worktrees in its folder, original repositories worked on in place
//! (Desk's "워크트리 사용" off), folders on this PC (or the whole PC) and folders on SSH hosts.

use std::path::Path;

use crate::error::{Error, IoAction, Result};
use crate::paths::{Paths, ensure_dir};
use crate::base::{BasePlan, plan_base, repo_default_base, short_branch};
use crate::registry::{RegisteredRepo, RepoId, RepoStore, detect_base};
use crate::repo::{Repo, normalize_path};
use crate::session::{AutoTitle, Session, SessionId, SessionMode, SessionTarget, SessionWorktree, WorkPath};

/// Input of [`create_session`] (what the new-session dialog collects).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSession {
    /// Provider, account and configuration.
    pub target: SessionTarget,
    /// Display title; empty = `"<provider_name> · <repo names>"`.
    pub title: String,
    /// Provider display name for the default title.
    pub provider_name: String,
    /// Repositories to give worktrees (may be empty).
    pub repos: Vec<RepoId>,
    /// Repositories worked on in their own checkouts (원본): recorded with their own path and
    /// current branch, nothing is created in them. Not also in `repos`.
    pub originals: Vec<RepoId>,
    /// Folders worked in besides the repositories: on this PC (or every drive,
    /// [`crate::session::pc_roots`]) or on SSH hosts. All empty: the session folder only.
    pub work_paths: Vec<WorkPath>,
    /// 기준 브랜치 최신화: fetch each base from its remote first (Desk default: on).
    pub refresh_base: bool,
    /// Base branch picked per repository (origin's branch name); others use the repo default.
    pub bases: std::collections::BTreeMap<RepoId, String>,
    /// Create only the folder now and record the worktrees as [`Session::pending`] (with
    /// [`PENDING_MARKER`] in the folder); the caller creates them afterwards with
    /// [`add_worktree`], so the session (and its agent) can start right away.
    pub background: bool,
}

/// File in a session folder while its worktrees are still being created in the background
/// (lists their folders, one per line). The session guidance tells the agent to wait for it to
/// disappear before it works in those repositories.
pub const PENDING_MARKER: &str = ".worktrees-pending";

/// Write [`PENDING_MARKER`] in a workspace session's folder while it has pending worktrees,
/// remove it once it has none.
pub fn write_pending_marker(s: &Session) -> Result<()> {
    if !s.is_workspace() || s.shared {
        return Ok(());
    }
    let path = s.root.join(PENDING_MARKER);
    if s.pending.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(Error::io(IoAction::Removing, &path, e))
            }
            _ => Ok(()),
        };
    }
    let body: String = s.pending.iter().map(|p| format!("{}/\n", p.name)).collect();
    std::fs::write(&path, body).map_err(|e| Error::io(IoAction::Writing, &path, e))
}

/// What [`create_session`] returns: the session, the repos whose worktree failed, and each
/// created worktree's base plan.
pub type Created = (Session, Vec<RepoFailure>, Vec<(RepoId, BasePlan)>);

/// A repository whose worktree could not be created (Desk reports these, the session stays).
#[derive(Debug)]
pub struct RepoFailure {
    /// The repository.
    pub repo: RepoId,
    /// Its name.
    pub name: String,
    /// Why.
    pub error: Error,
}

/// Create a session without persisting it. `precheck` sees the planned session first (e.g.
/// resolve the agent program) so a failure leaves nothing behind. Both modes create the
/// session folder (the agent's cwd). Workspace mode: then one worktree per repo in registry
/// order (Desk: `state.repos.filter(...)`); a failing repo is returned in the failures, not
/// fatal. Original-repo mode: each repo is recorded with its own folder and current branch
/// (nothing is created in it; a repo that cannot be opened fails the whole request).
/// Also returns each created worktree's [`BasePlan`] (the caller records rule picks with
/// [`RepoStore::record_plan`]).
pub fn create_session(
    paths: &Paths,
    repos: &RepoStore,
    req: &NewSession,
    precheck: impl FnOnce(&Session) -> Result<()>,
) -> Result<Created> {
    let id = SessionId::new();
    let pick = |ids: &[RepoId]| -> Vec<RegisteredRepo> {
        repos.list().iter().filter(|r| ids.contains(&r.id)).cloned().collect()
    };
    let picked = pick(&req.repos);
    let originals = pick(&req.originals);
    if let Some(missing) = req.repos.iter().chain(&req.originals).find(|r| repos.get(r).is_none()) {
        return Err(Error::RepoNotFound(missing.to_string()));
    }
    if let Some(both) = originals.iter().find(|r| req.repos.contains(&r.id)) {
        return Err(Error::RepoAlreadyAttached { name: both.name.clone() });
    }
    let title = match req.title.trim() {
        "" if picked.is_empty() && originals.is_empty() => req.provider_name.clone(),
        "" => format!(
            "{} · {}",
            req.provider_name,
            picked
                .iter()
                .chain(&originals)
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        t => t.to_owned(),
    };
    let root = paths.workspace_dir(id.as_str());
    let mut s = Session::new(id, title, req.target.clone(), SessionMode::Workspace, root.clone());
    if req.title.trim().is_empty() {
        s.auto_title = AutoTitle::Pending;
    }
    for w in &req.work_paths {
        add_work_path(&mut s, w.clone())?;
    }
    for r in &originals {
        attach_original(&mut s, r)?;
    }
    precheck(&s)?;
    if root.exists() {
        return Err(Error::WorktreeExists(root));
    }
    ensure_dir(&root)?;
    let mut failures = Vec::new();
    let mut plans = Vec::new();
    if req.background {
        for r in picked {
            let name = free_name(&s, &r.name);
            s.pending.push(crate::session::PendingWorktree {
                repo: r.id.clone(),
                name,
                pick: req.bases.get(&r.id).cloned(),
                refresh: req.refresh_base,
            });
        }
        write_pending_marker(&s)?;
        return Ok((s, failures, plans));
    }
    for r in picked {
        let pick = req.bases.get(&r.id).map(String::as_str);
        match add_worktree(&mut s, &r, req.refresh_base, pick) {
            Ok(plan) => plans.push((r.id.clone(), plan)),
            Err(error) => failures.push(RepoFailure {
                repo: r.id.clone(),
                name: r.name.clone(),
                error,
            }),
        }
    }
    Ok((s, failures, plans))
}

/// Desk's `freeName`: the repo name, suffixed `-2`, `-3`... when the session already has a
/// worktree folder of that name (case-insensitive) or the folder exists.
fn free_name(s: &Session, wanted: &str) -> String {
    let taken = |n: &str| {
        s.worktrees.iter().any(|w| w.name.eq_ignore_ascii_case(n))
            || s.pending.iter().any(|p| p.name.eq_ignore_ascii_case(n))
            || s.root.join(n).exists()
    };
    let mut name = wanted.to_owned();
    let mut i = 2;
    while taken(&name) {
        name = format!("{wanted}-{i}");
        i += 1;
    }
    name
}

fn branch_exists(repo: &Repo, branch: &str) -> bool {
    repo.git([
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("refs/heads/{branch}"),
    ])
    .is_ok()
}

/// Add a worktree of `r` to the workspace session `s` (Desk's `addWorktree` / `worktreeAdd`):
/// `<root>/<free name>` on `meninx/<id>` from the base chosen by [`plan_base`] (`refresh` = 기준
/// 브랜치 최신화, `pick` = a base picked for this session), `--no-track`; the session keeps that
/// base (`Session::bases`). An existing `meninx/<id>` branch (kept by an earlier detach) is checked
/// out again instead of created (no fetch). On failure what this call created (folder,
/// registration, new branch) is removed again.
pub fn add_worktree(
    s: &mut Session,
    r: &RegisteredRepo,
    refresh: bool,
    pick: Option<&str>,
) -> Result<BasePlan> {
    if let Some(w) = s.worktree(&r.id) {
        return Ok(BasePlan {
            name: w.base.clone(),
            start: None,
            rule_resolved: None,
            fixed_upgrade: None,
        });
    }
    let repo = Repo::open(&r.path)?;
    let existed = branch_exists(&repo, &s.id.branch());
    let base = if existed {
        let name = match pick.filter(|p| !p.trim().is_empty()) {
            Some(p) => short_branch(p.trim()),
            None => match repo_default_base(r) {
                Some(b) => b,
                None => detect_base(&repo, None)?.name,
            },
        };
        BasePlan {
            name,
            start: None,
            rule_resolved: None,
            fixed_upgrade: None,
        }
    } else {
        plan_base(&repo, r, refresh, pick)?
    };
    let name = free_name(s, &r.name);
    let path = s.root.join(&name);
    let branch = s.id.branch();
    let mut args: Vec<std::ffi::OsString> = vec!["worktree".into(), "add".into()];
    if existed {
        args.push(path.clone().into_os_string());
        args.push(branch.clone().into());
    } else if let Some(start) = &base.start {
        args.extend(["--no-track".into(), "-b".into(), branch.clone().into()]);
        args.push(path.clone().into_os_string());
        args.push(start.into());
    } else {
        args.extend(["--orphan".into(), "-b".into(), branch.clone().into()]);
        args.push(path.clone().into_os_string());
    }
    if let Err(e) = repo.git(&args) {
        let _ = repo.git([
            "worktree".as_ref(),
            "remove".as_ref(),
            "--force".as_ref(),
            path.as_os_str(),
        ]);
        let _ = std::fs::remove_dir_all(&path);
        let _ = repo.prune_worktrees();
        if !existed {
            let _ = repo.git(["branch", "-D", "--", &branch]);
        }
        return Err(e);
    }
    s.worktrees.push(SessionWorktree {
        repo: r.id.clone(),
        name,
        path,
        branch,
        base: base.name.clone(),
        original: false,
    });
    s.bases.insert(r.id.clone(), base.name.clone());
    Ok(base)
}

/// Add a worktree of `r` to `s` (a separate child session) on its branch `meninx/<id>` started at
/// the parent's branch `parent_branch`, which becomes this repo's base (a local branch).
pub fn add_child_worktree(s: &mut Session, r: &RegisteredRepo, parent_branch: &str) -> Result<()> {
    add_worktree_at(s, r, parent_branch, parent_branch)
}

/// Add a worktree of `r` to `s` on its branch `meninx/<id>`, started at `start` (a branch or a
/// commit) and measured against `base` (a separate child: both its parent's branch).
pub fn add_worktree_at(s: &mut Session, r: &RegisteredRepo, start: &str, base: &str) -> Result<()> {
    if s.worktree(&r.id).is_some() {
        return Ok(());
    }
    let repo = Repo::open(&r.path)?;
    let branch = s.id.branch();
    let existed = branch_exists(&repo, &branch);
    let name = free_name(s, &r.name);
    let path = s.root.join(&name);
    let mut args: Vec<std::ffi::OsString> = vec!["worktree".into(), "add".into()];
    if existed {
        args.push(path.clone().into_os_string());
        args.push(branch.clone().into());
    } else {
        args.extend(["--no-track".into(), "-b".into(), branch.clone().into()]);
        args.push(path.clone().into_os_string());
        args.push(start.into());
    }
    if let Err(e) = repo.git(&args) {
        let _ = std::fs::remove_dir_all(&path);
        let _ = repo.prune_worktrees();
        if !existed {
            let _ = repo.git(["branch", "-D", "--", &branch]);
        }
        return Err(e);
    }
    s.worktrees.push(SessionWorktree {
        repo: r.id.clone(),
        name,
        path,
        branch,
        base: base.to_owned(),
        original: false,
    });
    s.bases.insert(r.id.clone(), base.to_owned());
    Ok(())
}

/// Add a folder to a session's [`Session::work_paths`] (already there: no-op). A folder on this
/// PC must exist; an SSH one must be a host and an absolute folder.
pub fn add_work_path(s: &mut Session, w: WorkPath) -> Result<()> {
    if !s.is_workspace() {
        return Err(Error::NotAWorkspaceSession(s.id.to_string()));
    }
    match &w {
        WorkPath::Dir(d) if !d.is_absolute() || !d.is_dir() => {
            return Err(Error::io(
                IoAction::Reading,
                d,
                std::io::Error::new(std::io::ErrorKind::NotFound, "not a folder"),
            ));
        }
        WorkPath::Ssh { host, path, .. } if !crate::session::valid_ssh_target(host, path) => {
            return Err(Error::io(
                IoAction::Reading,
                Path::new(&format!("{host}:{path}")),
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "not an SSH host and absolute folder"),
            ));
        }
        _ => {}
    }
    let same = |a: &WorkPath| match (a, &w) {
        (WorkPath::Dir(x), WorkPath::Dir(y)) => crate::repo::same_path(x, y),
        (x, y) => x == y,
    };
    if !s.work_paths.iter().any(same) {
        s.work_paths.push(w);
    }
    Ok(())
}

/// Attach a registered repository as an original repository (원본): its own checkout, worked on
/// in place; recorded with its current branch. Already attached (either way): refused.
pub fn attach_original(s: &mut Session, r: &RegisteredRepo) -> Result<()> {
    if !s.is_workspace() {
        return Err(Error::NotAWorkspaceSession(s.id.to_string()));
    }
    if s.worktree(&r.id).is_some() || s.pending.iter().any(|p| p.repo == r.id) {
        return Err(Error::RepoAlreadyAttached { name: r.name.clone() });
    }
    let repo = Repo::open(&r.path)?;
    let name = free_name(s, &r.name);
    s.worktrees.push(SessionWorktree {
        repo: r.id.clone(),
        name,
        path: r.path.clone(),
        branch: repo.current_branch()?.unwrap_or_default(),
        base: String::new(),
        original: true,
    });
    Ok(())
}

/// Attach a registered repository to a workspace session (Desk `addRepoToSessions`: no
/// refresh, `base` = the base picked in the session settings, else the repo's). Already
/// attached: no-op.
pub fn attach_repo(s: &mut Session, r: &RegisteredRepo, base: Option<&str>) -> Result<BasePlan> {
    if !s.is_workspace() {
        return Err(Error::NotAWorkspaceSession(s.id.to_string()));
    }
    // Worked on in its own checkout already: one repo is a target one way only.
    if s.worktree(&r.id).is_some_and(|w| w.original) {
        return Err(Error::RepoAlreadyAttached { name: r.name.clone() });
    }
    add_worktree(s, r, false, base)
}

/// [`attach_repo`] in the background: record `r` as a [`Session::pending`] worktree (no
/// refresh, `base` = the picked base) and rewrite [`PENDING_MARKER`]; the caller creates it with
/// [`add_worktree`]. Returns `false` when it is already attached or pending.
pub fn attach_repo_pending(s: &mut Session, r: &RegisteredRepo, base: Option<&str>) -> Result<bool> {
    if !s.is_workspace() {
        return Err(Error::NotAWorkspaceSession(s.id.to_string()));
    }
    if s.worktree(&r.id).is_some_and(|w| w.original) {
        return Err(Error::RepoAlreadyAttached { name: r.name.clone() });
    }
    if s.worktree(&r.id).is_some() || s.pending.iter().any(|p| p.repo == r.id) {
        return Ok(false);
    }
    let name = free_name(s, &r.name);
    s.pending.push(crate::session::PendingWorktree {
        repo: r.id.clone(),
        name,
        pick: base.map(str::trim).filter(|b| !b.is_empty()).map(Into::into),
        refresh: false,
    });
    write_pending_marker(s)?;
    Ok(true)
}

/// Desk `setSessionBase`: the session's base for one repository (`None` = back to the
/// repository's default). Must be one of origin's branches as of the last fetch. Only what the
/// session is measured against changes; its branch is not rebased.
pub fn set_session_base(s: &mut Session, r: &RegisteredRepo, base: Option<&str>) -> Result<()> {
    if s.worktree(&r.id).is_none() {
        return Err(Error::RepoNotAttached {
            name: r.name.clone(),
        });
    }
    match base.map(str::trim).filter(|b| !b.is_empty()) {
        None => {
            s.bases.remove(&r.id);
        }
        Some(b) => {
            let name = short_branch(b);
            let repo = Repo::open(&r.path)?;
            repo.git([
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/remotes/origin/{name}^{{commit}}"),
            ])
            .map_err(|_| Error::OriginBranchUnknown(name.clone()))?;
            s.bases.insert(r.id.clone(), name);
        }
    }
    Ok(())
}

/// Desk's `Workspace` constructor: sessions made before per-session bases get today's base
/// pinned, so a later change of the repo default does not move them. Returns whether any
/// session changed.
pub fn pin_session_bases(sessions: &mut crate::session::SessionStore, repos: &RepoStore) -> bool {
    let mut changed = false;
    for s in sessions.all_mut() {
        if !s.is_workspace() {
            continue;
        }
        let missing: Vec<SessionWorktree> = s
            .own_worktrees()
            .filter(|w| !s.bases.contains_key(&w.repo))
            .cloned()
            .collect();
        for w in missing {
            let mut b = s.base_of(repos.get(&w.repo), &w);
            if b.is_empty() {
                b = "main".into();
            }
            s.bases.insert(w.repo.clone(), b);
            changed = true;
        }
    }
    changed
}

/// Detach a repository from a workspace session: its worktree is removed (`--force`:
/// uncommitted changes are discarded), its branch `meninx/<id>` is kept (no Desk equivalent:
/// Desk only adds repos to live sessions).
pub fn detach_repo(paths: &Paths, s: &mut Session, repo: &RepoId, r: Option<&RegisteredRepo>) -> Result<()> {
    if !s.is_workspace() {
        return Err(Error::NotAWorkspaceSession(s.id.to_string()));
    }
    let idx = s
        .worktrees
        .iter()
        .position(|w| &w.repo == repo)
        .ok_or_else(|| Error::RepoNotAttached {
            name: r.map_or_else(|| repo.to_string(), |r| r.name.clone()),
        })?;
    let wt = s.worktrees[idx].clone();
    // An original repository is the user's own checkout: it only leaves the list.
    if !wt.original {
        remove_worktree(paths, &wt, r, None)?;
    }
    s.worktrees.remove(idx);
    s.bases.remove(repo);
    Ok(())
}

/// Desk's `isManagedPath`: folders this app may delete outright (inside `workspaces/` or the
/// legacy `worktrees/`).
pub fn is_managed_path(paths: &Paths, p: &Path) -> bool {
    is_inside(p, &paths.workspaces_dir()) || is_inside(p, &paths.worktrees_dir())
}

/// Desk's `removeWorktree`: `git worktree remove --force` (folder delete inside managed dirs
/// when git cannot), `worktree prune`, and with `delete_branch = Some(base)` `branch -D` of the
/// worktree's branch, whatever its name, unless it is that base or the repository's main
/// branch.
fn remove_worktree(
    paths: &Paths,
    wt: &SessionWorktree,
    r: Option<&RegisteredRepo>,
    delete_branch: Option<&str>,
) -> Result<()> {
    let repo = r.and_then(|r| Repo::open(&r.path).ok());
    if wt.path.exists() {
        let removed = repo
            .as_ref()
            .map(|repo| repo.remove_worktree(&wt.path, true));
        match removed {
            Some(Ok(())) => {}
            other => {
                if !is_managed_path(paths, &wt.path) {
                    return match other {
                        Some(Err(e)) => Err(e),
                        _ => Err(Error::NotAGitRepo {
                            path: r.map_or_else(|| wt.path.clone(), |r| r.path.clone()),
                            stderr: "repository is gone".into(),
                        }),
                    };
                }
                std::fs::remove_dir_all(&wt.path)
                    .map_err(|e| Error::io(IoAction::Removing, &wt.path, e))?;
            }
        }
    }
    if let Some(repo) = &repo {
        let _ = repo.prune_worktrees();
        if let Some(base) = delete_branch
            && !wt.branch.is_empty()
            && wt.branch != short_branch(base)
            && branch_exists(repo, &wt.branch)
        {
            repo.delete_branch(&wt.branch, true)?;
        }
    }
    Ok(())
}

/// The disk part of deleting a session (Desk's `removeSession`): every worktree removed (and
/// with `delete_branches` its branch too, see [`remove_worktree`]), then the session folder
/// (only inside `workspaces/`) and `sessions/<id>/`. An original-repo session loses only its
/// session folder and `sessions/<id>/`: its repositories are the user's own checkouts and are
/// never touched. Login sessions only lose `sessions/<id>/`. Without `remove_worktrees` the
/// worktrees, their branches and the folder are kept (`delete_branches` needs it: a branch a
/// worktree has checked out cannot be deleted).
pub fn remove_session_files(
    paths: &Paths,
    s: &Session,
    repos: &RepoStore,
    remove_worktrees: bool,
    delete_branches: bool,
) -> Result<()> {
    // A bot's root is the parent of every workspace: it is never removed (`docs/bots.md`).
    let own_folder = s.is_workspace() || s.is_original_in_folder();
    // A session without worktrees has none or no branches to keep: its folder (guidance,
    // outputs) always goes; original repositories and folders are outside it and never touched.
    // The app shows no choice.
    let remove_worktrees = remove_worktrees || s.own_worktrees().next().is_none();
    if remove_worktrees && own_folder && !s.is_bot() && !s.shared {
        if s.is_workspace() {
            for wt in s.own_worktrees() {
                let r = repos.get(&wt.repo);
                let base = delete_branches.then(|| s.base_of(r, wt));
                remove_worktree(paths, wt, r, base.as_deref())?;
            }
        }
        if is_inside(&s.root, &paths.workspaces_dir()) && s.root.exists() {
            std::fs::remove_dir_all(&s.root)
                .map_err(|e| Error::io(IoAction::Removing, &s.root, e))?;
        }
    }
    crate::ops::remove_session_dir(paths, s)
}

fn is_inside(path: &Path, dir: &Path) -> bool {
    let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let p = normalize_path(&abs(path));
    let d = normalize_path(&abs(dir));
    p.len() > d.len() && p.starts_with(&d) && p.as_bytes()[d.len()] == b'/'
}

/// The session guidance (Desk's `sessionInstructions()` / `HERMES.md`): what this folder is,
/// the session's work targets — worktrees (folder, repo, branch, base), original repositories,
/// folders on this PC, folders on SSH hosts — and the working rules for each kind present.
/// Providers put it where their CLI reads project context from the cwd. `None` for sessions
/// without a workspace.
pub fn session_guidance(s: &Session, repos: &RepoStore) -> Option<String> {
    if !s.is_workspace() && !s.is_original_in_folder() {
        return None;
    }
    let slash = |p: &Path| p.display().to_string().replace('\\', "/");
    let root = slash(&s.root);
    let repo_name = |id: &RepoId| repos.get(id).map_or_else(|| "repository".to_owned(), |r| r.name.clone());
    let mut kinds: Vec<&str> = Vec::new();
    let mut sections: Vec<String> = Vec::new();

    // Worktrees (and those still being created).
    let mut rows: Vec<String> = s
        .own_worktrees()
        .map(|w| {
            // A repository outside the session folder: name it by absolute path.
            let folder = if w.path.parent().is_some_and(|p| crate::repo::same_path(p, &s.root)) {
                format!("{}/", w.name)
            } else {
                format!("{}/", slash(&w.path))
            };
            let b = s.base_of(repos.get(&w.repo), w);
            let base = if b.is_empty() { String::new() } else { format!(" (base `{b}`)") };
            format!("- `{folder}` — {}, branch `{}`{base}", repo_name(&w.repo), w.branch)
        })
        .collect();
    rows.extend(s.pending.iter().map(|p| {
        format!(
            "- `{}/` — {}, branch `{}` (**being created** — see \"Worktrees being created\" below)",
            p.name,
            repo_name(&p.repo),
            s.id.branch()
        )
    }));
    if !rows.is_empty() {
        kinds.push("git worktrees in this folder");
        let branches: Vec<&str> = {
            let mut b: Vec<&str> = s.own_worktrees().map(|w| w.branch.as_str()).collect();
            b.dedup();
            b
        };
        let commit = if branches.len() > 1 {
            "listed above".to_owned()
        } else {
            format!("`{}`", branches.first().copied().map_or_else(|| s.id.branch(), str::to_owned))
        };
        let pending = if s.pending.is_empty() {
            String::new()
        } else {
            format!(
                "\n### Worktrees being created\n\n\
                 Meninx is still creating the worktrees marked *being created* in the background \
                 (it started this session first so you could begin right away). While the file \
                 `{root}/{marker}` exists, that is still going on and those folders may be missing or \
                 incomplete.\n\n\
                 - A request that does not need those repositories (questions, planning, other \
                 folders): answer it right away.\n\
                 - A request that needs one of them (reading, searching, changing or running anything \
                 in it): first tell the user in one short line that you are waiting for the worktree \
                 to be created, then wait until `{marker}` is gone — check every few seconds with a \
                 shell loop, e.g. bash `while [ -e '{root}/{marker}' ]; do sleep 3; done` or \
                 PowerShell `while (Test-Path '{root}/{marker}') {{ Start-Sleep 3 }}` (give up after \
                 about 10 minutes and tell the user) — and then do the request.\n\
                 - After the file is gone, a listed folder that still does not exist could not be \
                 created: tell the user (they can attach the repository again from the app).\n",
                marker = PENDING_MARKER,
            )
        };
        sections.push(format!(
            "## Worktrees\n\n\
             Each of these subfolders is a git worktree of one repository:\n\n\
             {list}\n\n\
             - The original repositories of these worktrees are never changed; use the worktrees \
             here. To change several repositories, edit their worktrees here; they can all be \
             modified freely.\n\
             - Commit to each worktree's branch ({commit}). Do not check out branches that are \
             already checked out elsewhere (git will refuse).\n\
             - Never create other checkouts of a repository (`git worktree add`, `git clone`, a \
             copy), in this folder or anywhere else: Meninx does not track them (branch badge, \
             changes, merge, cleanup). For separate work (another branch or base, a second pull \
             request, a clean checkout to verify on, parallel work) start a child session with the \
             Meninx tool `meninx_create_child_session`: it gets its own worktree and branch that \
             Meninx tracks.\n\
             {pending}",
            list = rows.join("\n"),
        ));
    }

    // Original repositories.
    let originals: Vec<String> = s
        .worktrees
        .iter()
        .filter(|w| w.original)
        .map(|w| {
            let branch = if w.branch.is_empty() {
                "detached HEAD at session start".to_owned()
            } else {
                format!("branch `{}` at session start", w.branch)
            };
            format!("- `{}/` — {} ({branch})", slash(&w.path), repo_name(&w.repo))
        })
        .collect();
    if !originals.is_empty() {
        kinds.push("original repositories");
        sections.push(format!(
            "## Original repositories\n\n\
             The session works directly in the original checkouts of these repositories, outside \
             this folder (no worktree, no session branch):\n\n\
             {list}\n\n\
             - Make repository changes in the folders listed above, by absolute path; `cd` there \
             to run git, build and test commands.\n\
             - These are the user's own checkouts: the user and other sessions may be working in \
             them too. Work on the branch that is checked out and commit there. Do not switch \
             branches, reset, stash, or discard changes you did not make, unless the user asks.\n\
             - Never create other checkouts of these repositories (`git worktree add`, `git \
             clone`, a copy): Meninx does not track them (changes, history, cleanup).\n",
            list = originals.join("\n"),
        ));
    }

    // Folders on this PC.
    let dirs: Vec<String> = s
        .work_paths
        .iter()
        .filter_map(|w| match w {
            WorkPath::Dir(d) => Some(format!("- `{}/`", slash(d))),
            WorkPath::Pc => {
                let drives: Vec<String> =
                    crate::session::pc_roots().iter().map(|d| format!("`{}`", slash(d))).collect();
                Some(format!("- anywhere on this PC ({})", drives.join(", ")))
            }
            WorkPath::Ssh { .. } => None,
        })
        .collect();
    if !dirs.is_empty() {
        kinds.push("folders on this PC");
        sections.push(format!(
            "## Folders on this PC\n\n\
             The session also works in these folders, outside this folder, like the agent CLI \
             started on its own. Files there can be read and changed without asking Meninx:\n\n\
             {list}\n\n\
             - Work on files there by absolute path; `cd` to a folder to run commands there.\n\
             - Git repositories there are the user's own checkouts: do not switch branches, \
             reset, stash, or discard changes you did not make, unless the user asks.\n",
            list = dirs.join("\n"),
        ));
    }

    // Folders on SSH hosts.
    let remotes = s.remotes();
    if !remotes.is_empty() {
        kinds.push("folders on SSH hosts");
        let list: Vec<String> = remotes
            .iter()
            .map(|r| match r.via {
                Some(via) => format!(
                    "- `{}` behind the command prefix `{via}` on the SSH host `{}` (e.g. inside a container there)",
                    r.path, r.host
                ),
                None => format!("- `{}:{}` on the SSH host `{}`", r.host, r.path, r.host),
            })
            .collect();
        let first = remotes[0];
        let default = match first.via {
            Some(via) => format!(
                "Without arguments they act on the first folder listed: `{path}` behind `{via}` on \
                 `{host}` (`meninx_remote_exec`: the prefix's `sh`, in `{path}` unless `cwd` says \
                 otherwise). To act on the host `{host}` itself (outside the prefix), pass `via: \
                 \"-\"`; paths are then the host's own (absolute), over SFTP and its login shell.",
                path = first.path,
                host = first.host,
            ),
            None => format!(
                "Without arguments they act on the first folder listed, `{host}:{path}` \
                 (`meninx_remote_exec`: a shell command run on `{host}`, in `{path}` unless it \
                 changes folder).",
                path = first.path,
                host = first.host,
            ),
        };
        let others = if remotes.len() > 1 {
            " For another folder listed, pass its `host` (and its `via`, if it has one): paths are \
             then relative to that folder."
        } else {
            ""
        };
        sections.push(format!(
            "## Folders on SSH hosts\n\n\
             The session also works in these remote folders. Nothing of Meninx is installed \
             there; this PC reaches them over SSH:\n\n\
             {list}\n\n\
             - Do remote work with the Meninx tools `meninx_remote_list`, `meninx_remote_read`, \
             `meninx_remote_write`, `meninx_remote_edit` and `meninx_remote_exec`. {default}{others} \
             Remote paths are relative to the folder or absolute.\n\
             - Your own file tools and shell act on this PC, not on the remote hosts: do not look \
             for the remote files here.\n\
             - Edit a remote file by reading it first (`meninx_remote_read` gives its `rev`) and \
             then `meninx_remote_edit` (one exact replacement) or `meninx_remote_write` with that \
             `rev`: a file changed meanwhile is refused instead of overwritten.\n\
             - A folder the login account may not read (e.g. a container's data folder owned by \
             another uid): give these tools `via`, a command prefix on the host to go through \
             (`docker exec -i -u <uid>:<gid> <container>`, `kubectl exec -i … --`, `sudo -n -u \
             <user>`), with paths as seen behind it. `meninx_remote_containers` maps a host path \
             to a container path and suggests the `via`. Writes and commands through a prefix \
             that is not one of the folders listed are asked once in Meninx; never change \
             permissions (chmod, chown, setfacl) to get around a refusal.\n\
             - When the user asks you to diagnose a folder the explorer could not open: find where \
             it is reachable (`meninx_remote_containers` for its host path), check that the `via` \
             lists it (`meninx_remote_list` with that `via`), then open it in the explorer with \
             `meninx_explorer_open_via` (`via`, the path behind it); the user is asked in Meninx. \
             If no prefix works (no `sh` behind it, no permission to use docker, nothing mounts \
             the folder), do not force it: answer the user with the reason.\n\
             - To show the user a remote file, open it in Meninx's editor with the Meninx tool \
             `meninx_open_file` (`path` as for the remote tools, optional `line`; with `via` a path \
             inside a folder opened in the explorer through that prefix).\n\
             - Git repositories there are the user's own checkouts: do not switch branches, reset, \
             stash, or discard changes you did not make, unless the user asks.\n",
            list = list.join("\n"),
        ));
    }

    let intro = if kinds.is_empty() {
        "The session has no repository or other work folder: it works in this folder only."
            .to_owned()
    } else {
        format!("The session works on {} (below).", join_words(&kinds))
    };
    let body = if sections.is_empty() { String::new() } else { format!("{}\n", sections.join("\n")) };
    Some(format!(
        "# Session workspace {id}\n\n\
         This folder is this session's private workspace. {intro}\n\n\
         Rules:\n\
         - Session output that is not part of the work itself (analysis notes, reports, plans, \
         scratch files, e.g. `analysis/`) goes in this folder's root, written by absolute path: \
         `{root}/analysis/…`.\n\
         - To show the user a file (one you changed, the place something is), open it in \
         Meninx's editor with the Meninx tool `meninx_open_file` (`path`, optional `line`).\n\
         - Before working in a repository or project folder, read its own AGENTS.md / CLAUDE.md \
         / README if present: only this folder's are loaded automatically.\n\
         - If the task needs another repository or folder, ask the user to add it to the session \
         in the app (the session's work targets); it then appears below.\n\n\
         {body}",
        id = s.id,
    ))
}

/// `a`, `a and b`, `a, b and c`.
fn join_words(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_util::TempDir;
    use crate::repo::{same_path, test_repo};
    use crate::session::SessionStore;
    use crate::worktree::worktree_exists;

    fn target() -> SessionTarget {
        SessionTarget {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
        }
    }

    fn req(repos: Vec<RepoId>) -> NewSession {
        NewSession {
            target: target(),
            title: String::new(),
            provider_name: "Shell".into(),
            repos,
            originals: Vec::new(),
            work_paths: Vec::new(),
            refresh_base: false,
            background: false,
            bases: Default::default(),
        }
    }

    #[test]
    fn background_create_leaves_worktrees_pending() {
        let t = TempDir::new("ws-bg");
        let paths = Paths::new(t.0.join("data"));
        let a = t.0.join("one").join("app");
        let b = t.0.join("two").join("app");
        for d in [&a, &b] {
            test_repo::init(d);
        }
        let mut repos = RepoStore::open(&paths).unwrap();
        let ra = repos.register(&a, false).unwrap().clone();
        let rb = repos.register(&b, false).unwrap().clone();
        let (mut s, failures, plans) = create_session(
            &paths,
            &repos,
            &NewSession { background: true, ..req(vec![ra.id.clone(), rb.id.clone()]) },
            |_| Ok(()),
        )
        .unwrap();
        assert!(failures.is_empty() && plans.is_empty() && s.worktrees.is_empty());
        // Planned names already avoid each other; nothing is created yet but the marker.
        let names: Vec<&str> = s.pending.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["app", "app-2"]);
        assert!(s.preparing() && s.root.is_dir() && !s.root.join("app").exists());
        let marker = s.root.join(PENDING_MARKER);
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "app/\napp-2/\n");
        let g = session_guidance(&s, &repos).unwrap();
        assert!(g.contains("`app-2/` — app, branch") && g.contains("being created"), "{g}");
        assert!(g.contains(PENDING_MARKER), "{g}");
        // The caller creates them one by one (as the server's job does).
        for p in s.pending.clone() {
            s.pending.retain(|x| x.repo != p.repo);
            let r = repos.get(&p.repo).unwrap().clone();
            add_worktree(&mut s, &r, p.refresh, p.pick.as_deref()).unwrap();
            assert_eq!(s.worktree(&p.repo).unwrap().name, p.name);
        }
        write_pending_marker(&s).unwrap();
        assert!(!marker.exists());
        let g = session_guidance(&s, &repos).unwrap();
        assert!(!g.contains("being created") && !g.contains(PENDING_MARKER), "{g}");
        let mut store = SessionStore::open(&paths).unwrap();
        store.upsert(s.clone()).unwrap();
        assert_eq!(store.count_using_repo(&ra.id), 1);
        remove_session_files(&paths, &s, &repos, true, true).unwrap();
    }

    #[test]
    fn multi_repo_create_attach_detach_delete() {
        let t = TempDir::new("ws");
        let paths = Paths::new(t.0.join("data"));
        let a = t.0.join("one").join("app");
        let b = t.0.join("two").join("app");
        let c = t.0.join("lib");
        for d in [&a, &b, &c] {
            test_repo::init(d);
        }
        let mut repos = RepoStore::open(&paths).unwrap();
        let ra = repos.register(&a, false).unwrap();
        let rb = repos.register(&b, false).unwrap();
        let rc = repos.register(&c, false).unwrap();

        // Two repos with the same folder name: app, app-2.
        let (mut s, failures, _) =
            create_session(&paths, &repos, &req(vec![rb.id.clone(), ra.id.clone()]), |_| Ok(()))
                .unwrap();
        assert!(failures.is_empty());
        assert_eq!(s.title, "Shell · app, app");
        assert!(same_path(&s.root, &paths.workspace_dir(s.id.as_str())));
        let names: Vec<&str> = s.worktrees.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["app", "app-2"]);
        for w in &s.worktrees {
            assert!(worktree_exists(&w.path));
            assert_eq!(w.branch, s.id.branch());
            assert_eq!(w.base, "main");
            assert!(w.path.starts_with(&s.root));
        }
        let g = session_guidance(&s, &repos).unwrap();
        assert!(g.contains("`app/`") && g.contains("`app-2/`"), "{g}");
        assert!(g.contains(&format!("`{}`", s.id.branch())), "{g}");

        // Attach, attach again (no-op), detach (branch kept), re-attach (branch reused).
        attach_repo(&mut s, &rc, None).unwrap();
        attach_repo(&mut s, &rc, None).unwrap();
        assert_eq!(s.worktrees.len(), 3);
        let lib = s.worktree(&rc.id).unwrap().clone();
        assert_eq!(lib.name, "lib");
        std::fs::write(lib.path.join("x.txt"), "dirty").unwrap();
        detach_repo(&paths, &mut s, &rc.id, Some(&rc)).unwrap();
        assert!(!lib.path.exists());
        assert!(branch_exists(&Repo::open(&c).unwrap(), &s.id.branch()));
        assert!(matches!(
            detach_repo(&paths, &mut s, &rc.id, Some(&rc)),
            Err(Error::RepoNotAttached { .. })
        ));
        attach_repo(&mut s, &rc, None).unwrap();
        assert!(worktree_exists(&s.worktree(&rc.id).unwrap().path));

        // Delete: worktrees, branches and the folder are gone; originals untouched.
        remove_session_files(&paths, &s, &repos, true, true).unwrap();
        assert!(!s.root.exists());
        for d in [&a, &b, &c] {
            let repo = Repo::open(d).unwrap();
            assert!(!branch_exists(&repo, &s.id.branch()));
            assert_eq!(repo.list_worktrees().unwrap().len(), 1);
            assert!(d.join("README.md").is_file());
        }
    }

    #[test]
    fn delete_keeps_or_deletes_branches() {
        let t = TempDir::new("ws-del");
        let paths = Paths::new(t.0.join("data"));
        let a = t.0.join("app");
        test_repo::init(&a);
        let mut repos = RepoStore::open(&paths).unwrap();
        let ra = repos.register(&a, false).unwrap();
        let repo = Repo::open(&a).unwrap();
        let make = || {
            let (s, failures, _) =
                create_session(&paths, &repos, &req(vec![ra.id.clone()]), |_| Ok(())).unwrap();
            assert!(failures.is_empty());
            s
        };

        // Worktree only: the branch stays.
        let s = make();
        remove_session_files(&paths, &s, &repos, true, false).unwrap();
        assert!(!s.root.exists());
        assert!(branch_exists(&repo, &s.id.branch()));
        assert_eq!(repo.list_worktrees().unwrap().len(), 1);

        // A renamed branch (the session follows it) is deleted under its new name.
        let mut s = make();
        let wt = s.worktrees[0].path.clone();
        test_repo::run(&wt, &["branch", "-m", "feat/renamed"]);
        s.worktrees[0].branch = "feat/renamed".into();
        remove_session_files(&paths, &s, &repos, true, true).unwrap();
        assert!(!branch_exists(&repo, "feat/renamed"));

        // The base and the main branch are never deleted.
        let mut s = make();
        s.worktrees[0].branch = "main".into();
        remove_session_files(&paths, &s, &repos, true, true).unwrap();
        assert!(branch_exists(&repo, "main"));
        assert!(repo.delete_branch("main", true).is_err());
    }

    #[test]
    fn empty_workspace_failures_and_original_repo() {
        let t = TempDir::new("ws2");
        let paths = Paths::new(t.0.join("data"));
        let a = t.0.join("a");
        test_repo::init(&a);
        let mut repos = RepoStore::open(&paths).unwrap();
        let ra = repos.register(&a, false).unwrap();

        // Zero repos: an empty workspace (Desk allows it).
        let (s, f, _) = create_session(&paths, &repos, &req(vec![]), |_| Ok(())).unwrap();
        assert!(f.is_empty() && s.worktrees.is_empty() && s.root.is_dir());
        assert!(session_guidance(&s, &repos).unwrap().contains("works in this folder only"));

        // Precheck failure leaves nothing.
        let err = create_session(&paths, &repos, &req(vec![ra.id.clone()]), |_| {
            Err(Error::ProgramNotFound { program: "x".into() })
        })
        .unwrap_err();
        assert!(matches!(err, Error::ProgramNotFound { .. }));
        assert_eq!(Repo::open(&a).unwrap().list_worktrees().unwrap().len(), 1);

        // Unknown repo id.
        assert!(matches!(
            create_session(&paths, &repos, &req(vec![RepoId::new()]), |_| Ok(())),
            Err(Error::RepoNotFound(_))
        ));

        // A repo that fails (moved away after registering) is reported, the session stays.
        let gone = t.0.join("gone");
        test_repo::init(&gone);
        let rg = repos.register(&gone, false).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        let (s2, f, _) =
            create_session(&paths, &repos, &req(vec![ra.id.clone(), rg.id.clone()]), |_| Ok(()))
                .unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].repo, rg.id);
        assert_eq!(s2.worktrees.len(), 1);
        remove_session_files(&paths, &s2, &repos, true, true).unwrap();

        // Original-repo mode: its own session folder as cwd, the repos recorded in place (no
        // worktree; same-named repos get distinct names); deleting removes only the folder.
        let b = t.0.join("b").join("a");
        test_repo::init(&b);
        let rb = repos.register(&b, false).unwrap();
        let (o, f, plans) = create_session(
            &paths,
            &repos,
            &NewSession {
                originals: vec![ra.id.clone(), rb.id.clone()],
                ..req(vec![])
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(f.is_empty() && plans.is_empty());
        assert_eq!(o.mode, SessionMode::Workspace);
        assert!(o.is_workspace() && o.worktrees.iter().all(|w| w.original));
        assert!(o.own_worktrees().next().is_none());
        assert!(same_path(&o.root, &paths.workspace_dir(o.id.as_str())));
        assert!(o.root.is_dir());
        assert_eq!(o.worktrees.len(), 2);
        assert!(same_path(&o.worktrees[0].path, &a) && same_path(&o.worktrees[1].path, &b));
        assert_eq!(o.worktrees[0].branch, "main");
        assert_eq!(
            o.worktrees.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(),
            ["a", "a-2"]
        );
        let g = session_guidance(&o, &repos).unwrap();
        assert!(g.contains(&a.display().to_string().replace('\\', "/")), "{g}");
        assert!(g.contains("branch `main` at session start"), "{g}");
        let mut o2 = o.clone();
        assert!(matches!(attach_original(&mut o2, &ra), Err(Error::RepoAlreadyAttached { .. })));
        // Detaching an original repository only takes it off the list.
        detach_repo(&paths, &mut o2, &ra.id, Some(&ra)).unwrap();
        assert!(a.join("README.md").is_file() && o2.worktrees.len() == 1);
        remove_session_files(&paths, &o, &repos, true, true).unwrap();
        assert!(!o.root.exists());
        for d in [&a, &b] {
            assert!(d.join("README.md").is_file());
            assert_eq!(Repo::open(d).unwrap().list_worktrees().unwrap().len(), 1);
            assert_eq!(Repo::open(d).unwrap().current_branch().unwrap().as_deref(), Some("main"));
        }
    }

    #[test]
    fn path_sessions() {
        let t = TempDir::new("ws-path");
        let paths = Paths::new(t.0.join("data"));
        let a = t.0.join("a");
        test_repo::init(&a);
        let mut repos = RepoStore::open(&paths).unwrap();
        repos.register(&a, false).unwrap();
        let work = t.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let slash = |p: &Path| p.display().to_string().replace('\\', "/");

        // A folder: its own session folder as cwd, no repository.
        let (s, f, plans) = create_session(
            &paths,
            &repos,
            &NewSession {
                work_paths: vec![WorkPath::Dir(work.clone())],
                ..req(vec![])
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(f.is_empty() && plans.is_empty());
        assert_eq!(s.mode, SessionMode::Workspace);
        assert!(s.is_workspace() && !s.is_original_in_folder());
        assert!(s.worktrees.is_empty() && s.root.is_dir());
        assert!(same_path(&s.root, &paths.workspace_dir(s.id.as_str())));
        assert_eq!(s.work_dirs(), vec![work.clone()]);
        assert!(s.area().iter().any(|d| same_path(d, &work)));
        let g = session_guidance(&s, &repos).unwrap();
        assert!(g.contains(&format!("- `{}/`", slash(&work))) && g.contains("## Folders on this PC"), "{g}");
        assert!(!g.contains("## Worktrees") && !g.contains("## Original"), "{g}");
        assert_eq!(Repo::open(&a).unwrap().list_worktrees().unwrap().len(), 1);
        // Deleting removes only the session folder, also without "remove worktrees" (the app
        // shows no such choice for these sessions).
        std::fs::write(work.join("note.txt"), "x").unwrap();
        remove_session_files(&paths, &s, &repos, false, false).unwrap();
        assert!(!s.root.exists() && work.join("note.txt").is_file());

        // This PC: every drive (`/` elsewhere than Windows).
        let (p, _, _) = create_session(
            &paths,
            &repos,
            &NewSession {
                work_paths: vec![WorkPath::Pc],
                ..req(vec![])
            },
            |_| Ok(()),
        )
        .unwrap();
        let roots = crate::session::pc_roots();
        assert!(!roots.is_empty());
        assert_eq!(p.work_dirs(), roots);
        let g = session_guidance(&p, &repos).unwrap();
        assert!(g.contains("anywhere on this PC"), "{g}");
        assert!(g.contains(&format!("`{}`", slash(&roots[0]))), "{g}");

        // A folder that does not exist: refused, nothing created.
        let before = std::fs::read_dir(paths.workspaces_dir()).unwrap().count();
        assert!(create_session(
            &paths,
            &repos,
            &NewSession {
                work_paths: vec![WorkPath::Dir(t.0.join("missing"))],
                ..req(vec![])
            },
            |_| Ok(()),
        )
        .is_err());
        assert_eq!(std::fs::read_dir(paths.workspaces_dir()).unwrap().count(), before);
    }

    #[test]
    fn mixed_targets() {
        let t = TempDir::new("ws-mixed");
        let paths = Paths::new(t.0.join("data"));
        let a = t.0.join("a");
        let b = t.0.join("b");
        test_repo::init(&a);
        test_repo::init(&b);
        let mut repos = RepoStore::open(&paths).unwrap();
        let ra = repos.register(&a, false).unwrap();
        let rb = repos.register(&b, false).unwrap();
        let work = t.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let ssh = WorkPath::Ssh { host: "box".into(), path: "/srv/app".into(), via: None };
        let ct = WorkPath::Ssh { host: "box".into(), path: "/app".into(), via: Some("docker exec -i app".into()) };
        // A repo cannot be both a worktree and an original.
        assert!(matches!(
            create_session(&paths, &repos, &NewSession { originals: vec![ra.id.clone()], ..req(vec![ra.id.clone()]) }, |_| Ok(())),
            Err(Error::RepoAlreadyAttached { .. })
        ));
        let (mut s, f, _) = create_session(
            &paths,
            &repos,
            &NewSession {
                originals: vec![rb.id.clone()],
                work_paths: vec![WorkPath::Dir(work.clone()), ssh.clone(), ct.clone()],
                ..req(vec![ra.id.clone()])
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(f.is_empty() && s.is_workspace());
        assert_eq!(s.own_worktrees().count(), 1);
        assert!(s.worktrees.iter().any(|w| w.original && same_path(&w.path, &b)));
        assert_eq!(s.work_dirs(), vec![work.clone()]);
        let rs = s.remotes();
        assert_eq!(rs.len(), 2);
        assert_ne!(rs[0].key(), rs[1].key());
        assert_eq!(s.remote_by_key(&rs[1].key()).unwrap().via, Some("docker exec -i app"));
        let g = session_guidance(&s, &repos).unwrap();
        for part in ["## Worktrees", "## Original repositories", "## Folders on this PC", "## Folders on SSH hosts", "pass its `host`"] {
            assert!(g.contains(part), "{part}: {g}");
        }
        // Adding: the same folder twice is one target; a missing folder is refused.
        add_work_path(&mut s, WorkPath::Dir(work.clone())).unwrap();
        assert_eq!(s.work_paths.len(), 3);
        assert!(add_work_path(&mut s, WorkPath::Dir(t.0.join("missing"))).is_err());
        // Deleting removes the worktree and the folder, never the original or the folder.
        let wt = s.own_worktrees().next().unwrap().path.clone();
        remove_session_files(&paths, &s, &repos, true, false).unwrap();
        assert!(!wt.exists() && !s.root.exists());
        assert!(b.join("README.md").is_file() && work.is_dir());

        // No target at all: the session folder only.
        let (e, _, _) = create_session(&paths, &repos, &req(vec![]), |_| Ok(())).unwrap();
        assert!(e.folder_only() && e.is_workspace());
        assert!(session_guidance(&e, &repos).unwrap().contains("works in this folder only"));
    }

    #[test]
    fn work_dir_keys() {
        let k = crate::session::work_dir_key(Path::new("C:\\Users\\me"));
        assert_eq!(k.len(), 8);
        assert!(crate::registry::RepoId::parse(&k).is_ok());
        assert_eq!(k, crate::session::work_dir_key(Path::new("c:/users/me/")));
        assert_ne!(k, crate::session::work_dir_key(Path::new("C:\\Users\\you")));
    }

    #[test]
    fn bases_refresh_rules_and_offline() {
        let t = TempDir::new("ws-base");
        let paths = Paths::new(t.0.join("data"));
        let seed = t.0.join("seed");
        test_repo::init(&seed);
        test_repo::run(&t.0, &["clone", "-q", "--bare", &seed.display().to_string(), "origin.git"]);
        let origin = t.0.join("origin.git").display().to_string();
        test_repo::run(&t.0, &["clone", "-q", &origin, "app"]);
        test_repo::run(&t.0, &["clone", "-q", &origin, "pusher"]);
        let a = t.0.join("app");
        let pusher = t.0.join("pusher");
        let rev = |d: &Path, r: &str| test_repo::run(d, &["rev-parse", r]);
        let old = rev(&a, "main");
        // origin moves on (main + a new release branch) after the clone.
        test_repo::run(&pusher, &["commit", "-q", "--allow-empty", "-m", "remote"]);
        test_repo::run(&pusher, &["branch", "release/2026.2.0"]);
        test_repo::run(&pusher, &["branch", "release/2026.10.0"]);
        test_repo::run(&pusher, &["push", "-q", "origin", "main", "release/2026.2.0", "release/2026.10.0"]);
        let new = rev(&pusher, "main");
        let mut repos = RepoStore::open(&paths).unwrap();
        let ra = repos.register(&a, false).unwrap();
        let mk = |refresh: bool, pick: Option<&str>| NewSession {
            refresh_base: refresh,
            bases: pick
                .map(|p| [(ra.id.clone(), p.to_owned())].into_iter().collect())
                .unwrap_or_default(),
            ..req(vec![ra.id.clone()])
        };
        let head = |s: &Session| rev(&s.worktrees[0].path, "HEAD");

        // Without 최신화: the last-fetched state (old). With it: origin's latest; local main unmoved.
        let (s1, f, _) = create_session(&paths, &repos, &mk(false, None), |_| Ok(())).unwrap();
        assert!(f.is_empty());
        assert_eq!(head(&s1), old);
        let (s2, f, _) = create_session(&paths, &repos, &mk(true, None), |_| Ok(())).unwrap();
        assert!(f.is_empty(), "{f:?}");
        assert_eq!(head(&s2), new);
        assert_eq!(rev(&a, "main"), old);
        assert_eq!(s2.bases.get(&ra.id).map(String::as_str), Some("main"));

        // A picked base: unknown to the last fetch without 최신화; fetched with it.
        let (s3, f, _) =
            create_session(&paths, &repos, &mk(false, Some("release/2026.10.0")), |_| Ok(())).unwrap();
        assert!(matches!(f[0].error, Error::OriginBranchMissing(_)), "{f:?}");
        assert!(s3.worktrees.is_empty());
        let (s4, f, _) =
            create_session(&paths, &repos, &mk(true, Some("release/2026.10.0")), |_| Ok(())).unwrap();
        assert!(f.is_empty(), "{f:?}");
        assert_eq!(s4.worktrees[0].base, "release/2026.10.0");

        // Rule: highest version, re-resolved and fetched at every creation.
        let rule = crate::base::BaseBranchRule {
            remote: "origin".into(),
            pattern: "release/*".into(),
            matches: None,
        };
        let r = repos.set_base_rule(&ra.id, Some(&rule)).unwrap();
        assert_eq!(r.rule_resolved.as_deref(), Some("refs/remotes/origin/release/2026.10.0"));
        let (s5, f, plans) = create_session(&paths, &repos, &mk(false, None), |_| Ok(())).unwrap();
        assert!(f.is_empty(), "{f:?}");
        assert_eq!(s5.worktrees[0].base, "release/2026.10.0");
        assert_eq!(plans[0].1.rule_resolved.as_deref(), Some("refs/remotes/origin/release/2026.10.0"));
        // Session base override and resolution order.
        let mut s5 = s5;
        let r = repos.get(&ra.id).unwrap().clone();
        assert!(matches!(
            set_session_base(&mut s5, &r, Some("nope")),
            Err(Error::OriginBranchUnknown(_))
        ));
        set_session_base(&mut s5, &r, Some("origin/main")).unwrap();
        assert_eq!(s5.base_of(Some(&r), &s5.worktrees[0]), "main");
        set_session_base(&mut s5, &r, None).unwrap();
        assert_eq!(s5.base_of(Some(&r), &s5.worktrees[0]), "release/2026.10.0");
        assert!(session_guidance(&s5, &repos).unwrap().contains("(base `release/2026.10.0`)"));
        repos.set_base_rule(&ra.id, None).unwrap();

        // Offline origin: 최신화 fails that repo (no fallback, as Desk); without it, local state.
        test_repo::run(&a, &["remote", "set-url", "origin", &t.0.join("gone.git").display().to_string()]);
        let (s6, f, _) = create_session(&paths, &repos, &mk(true, None), |_| Ok(())).unwrap();
        assert!(matches!(f[0].error, Error::BaseRefreshFailed(_)), "{f:?}");
        assert!(s6.worktrees.is_empty());
        let (s7, f, _) = create_session(&paths, &repos, &mk(false, None), |_| Ok(())).unwrap();
        assert!(f.is_empty());
        assert_eq!(head(&s7), new); // origin/main as fetched by the earlier refresh
        // A repo without any remote: 최신화 is refused with base-no-remote.
        let lone = t.0.join("lone");
        test_repo::init(&lone);
        let rl = repos.register(&lone, false).unwrap();
        let (_, f, _) = create_session(
            &paths,
            &repos,
            &NewSession { refresh_base: true, ..req(vec![rl.id.clone()]) },
            |_| Ok(()),
        )
        .unwrap();
        assert!(matches!(f[0].error, Error::BaseNoRemote), "{f:?}");
        for s in [&s1, &s2, &s3, &s4, &s5, &s6, &s7] {
            remove_session_files(&paths, s, &repos, true, true).unwrap();
        }
    }
}
