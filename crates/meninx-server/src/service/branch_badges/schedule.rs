//! When the parts of a badge are checked again (`docs/branch-badge.md`): only what changed,
//! as soon as it changed, and never what did not.
//!
//! | Part | Checked again when |
//! |---|---|
//! | edits (`git status`) | the worktree's watcher reports a file that is not ignored, or git's index / HEAD |
//! | commits (push, merged) | a ref tip it depends on moved: HEAD, `origin/<branch>`, the parents' branches, the base |
//! | pull request (GitHub) | the branch was pushed (and twice after, the PR may follow), the app's PR actions, an open PR every [`OPEN_PR_EVERY`] (a conditional read: `304`s are free), a client's focus, the list's refresh |
//!
//! Signals come from a watcher of every listed session's worktrees (the shared `fs.watch`
//! watchers) and of each repository's common `refs` / `packed-refs`. Missed signals are
//! caught by comparing ref tips every [`REFS_EVERY`] (file reads, no git process) and by a
//! check of edits and commits every [`SAFETY_EVERY`]. Nothing runs while no client is
//! connected (the watchers keep collecting what changed). Checks run on at most [`WORKERS`]
//! threads per kind, with git and gh at a lower priority ([`meninx_core::background`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use meninx_core::Session;
use meninx_proto::{BranchBadge, Landed, Notify, PrState, PrStatus, ProtoError};
use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::broadcast;

use super::{BranchBadges, Parts, merged_head, repo_state, with_repos};
use crate::fsops::IgnoreStack;
use crate::pr::{Gh, PrPoll};
use crate::refs::{Head, Refs};
use crate::service::UserCtx;
use crate::watch::key;

/// How often the loop looks for work.
const TICK: Duration = Duration::from_millis(500);
/// How often the listed sessions are matched with the watched worktrees.
const RECONCILE_EVERY: Duration = Duration::from_secs(2);
/// Ref tips of every repo compared with the last check (file reads only).
pub(crate) const REFS_EVERY: Duration = Duration::from_secs(30);
/// Edits and commits of every repo checked again, for events the OS dropped.
const SAFETY_EVERY: Duration = Duration::from_secs(5 * 60);
/// An open PR read again (conditionally: unchanged answers cost nothing).
const OPEN_PR_EVERY: Duration = Duration::from_secs(2 * 60);
/// A PR lookup that got no answer is tried again after this.
const PR_RETRY: Duration = Duration::from_secs(5 * 60);
/// A client's focus reads the open PRs at most this often.
const FOCUS_GAP: Duration = Duration::from_secs(60);
/// After a push the PR is read at once and again after these: it is often opened just after.
const FOLLOW_UPS: [Duration; 2] = [Duration::from_secs(45), Duration::from_secs(3 * 60)];
/// Edits of a worktree a client shows are checked at most this often.
const STATUS_GAP_SHOWN: Duration = Duration::from_secs(1);
/// Edits of the other worktrees.
const STATUS_GAP: Duration = Duration::from_secs(2);
/// Threads per kind of check (local git, GitHub).
const WORKERS: usize = 3;
/// Paths of one change batch looked at against the ignore rules (more: it matters).
const IGNORE_SAMPLE: usize = 64;

/// What a repo needs checked again.
mod want {
    pub const STATUS: u8 = 1;
    pub const REFS: u8 = 2;
    pub const LOCAL: u8 = 4;
    pub const PR: u8 = 8;
    pub const ALL: u8 = STATUS | REFS | LOCAL | PR;
}

/// The checks' state of every listed repo, and the watchers of the repositories' refs.
#[derive(Default)]
pub(in crate::service) struct Work {
    entries: HashMap<String, Entry>,
    commons: HashMap<PathBuf, Vec<notify::RecommendedWatcher>>,
    focus_at: Option<Instant>,
}

/// One repo of a listed session ([`key`]).
struct Entry {
    session: String,
    repo: String,
    root: PathBuf,
    git_dir: Option<PathBuf>,
    common: Option<PathBuf>,
    want: u8,
    parts: Parts,
    status_at: Option<Instant>,
    /// The ref tips last seen (the commits part follows them).
    tips: Option<Tips>,
    pr_at: Option<Instant>,
    etag: Option<String>,
    /// The merged PR's head the branch's remote branch was last checked for
    /// ([`prune_deleted_upstream`](crate::git_actions::prune_deleted_upstream)): once per
    /// merged PR, again after a remote that did not answer.
    pruned_for: Option<String>,
    follow_ups: Vec<Instant>,
    /// Our watch of the worktree; the flag is set when its channel closed.
    watch: Option<Arc<AtomicBool>>,
    watch_failed_at: Option<Instant>,
}

/// The ref tips a repo's commits part depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Tips {
    head: Head,
    /// `origin/<branch>`.
    upstream: Option<String>,
    /// The targets' tips, nearest first.
    targets: Vec<Option<String>>,
}

fn tips(refs: &Refs, root: &Path, git_dir: Option<&Path>, targets: &[(String, Landed)]) -> Tips {
    let head = git_dir.map(|g| refs.head(g, root)).unwrap_or_default();
    let upstream = head
        .branch
        .as_deref()
        .and_then(|b| b.strip_prefix("refs/heads/"))
        .and_then(|b| refs.tip(&format!("refs/remotes/origin/{b}")));
    Tips {
        head,
        upstream,
        targets: targets.iter().map(|(r, _)| refs.tip(r)).collect(),
    }
}

/// The branch HEAD is on when it is not `recorded` (`None` when detached: a rebase, bisect or
/// commit checkout keeps the recorded branch).
fn head_moved<'a>(head: &'a Head, recorded: &str) -> Option<&'a str> {
    let b = head.branch.as_deref()?.strip_prefix("refs/heads/")?;
    (!b.is_empty() && b != recorded).then_some(b)
}

/// Whether a batch of changed paths (root-relative) touches anything git tracks: ignored
/// files (build output, `node_modules`, test artifacts) do not make a `git status`.
fn edits_matter(root: &Path, paths: &[String]) -> bool {
    let mut stacks: HashMap<PathBuf, IgnoreStack> = HashMap::new();
    for rel in paths.iter().take(IGNORE_SAMPLE) {
        let abs = root.join(rel);
        let dir = abs.parent().unwrap_or(root).to_path_buf();
        let stack = stacks.entry(dir.clone()).or_insert_with(|| IgnoreStack::for_dir(root, &dir));
        if !stack.is_ignored(&abs, abs.is_dir()) {
            return true;
        }
    }
    paths.len() > IGNORE_SAMPLE
}

/// Watch a repository's refs: `refs/` and `packed-refs` of its common git dir. A move adds
/// `common` to `moved`.
fn watch_common(common: &Path, moved: &Arc<Mutex<HashSet<PathBuf>>>) -> Vec<notify::RecommendedWatcher> {
    let mut out = Vec::new();
    let targets = [
        (common.join("refs"), RecursiveMode::Recursive, false),
        (common.to_owned(), RecursiveMode::NonRecursive, true),
    ];
    for (path, mode, packed_only) in targets {
        let (c, m) = (common.to_owned(), moved.clone());
        let w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let hit = match res {
                Ok(ev) if matches!(ev.kind, EventKind::Access(_)) => false,
                Ok(ev) => {
                    !packed_only || ev.paths.iter().any(|p| p.file_name().is_some_and(|n| n == "packed-refs"))
                }
                Err(_) => true,
            };
            if hit {
                m.lock().unwrap().insert(c.clone());
            }
        });
        match w.and_then(|mut w| w.watch(&path, mode).map(|()| w)) {
            Ok(w) => out.push(w),
            Err(e) => tracing::debug!("branch badges: no watch of {}: {e}", path.display()),
        }
    }
    out
}

/// Forward a worktree watcher's notices into what its repo needs checked.
async fn forward(
    ctx: Weak<UserCtx>,
    key: String,
    root: PathBuf,
    mut rx: broadcast::Receiver<Notify>,
    closed: Arc<AtomicBool>,
) {
    loop {
        let bits = match rx.recv().await {
            Ok(Notify::FsChanged { rescan: true, .. }) => want::STATUS,
            Ok(Notify::FsChanged { paths, .. }) => {
                let root = root.clone();
                let matter = tokio::task::spawn_blocking(move || edits_matter(&root, &paths))
                    .await
                    .unwrap_or(true);
                if matter { want::STATUS } else { 0 }
            }
            Ok(Notify::GitChanged { .. }) | Err(broadcast::error::RecvError::Lagged(_)) => {
                want::STATUS | want::REFS
            }
            Ok(_) => 0,
            Err(broadcast::error::RecvError::Closed) => break,
        };
        if bits != 0 {
            let Some(c) = ctx.upgrade() else { break };
            c.branch_badges.want(&key, bits);
        }
    }
    closed.store(true, Ordering::Release);
}

impl BranchBadges {
    fn want(&self, key: &str, bits: u8) {
        if let Some(e) = self.work.lock().unwrap().entries.get_mut(key) {
            e.want |= bits;
        }
    }

    fn want_all(&self, bits: u8) {
        for e in self.work.lock().unwrap().entries.values_mut() {
            e.want |= bits;
        }
    }

    fn wants(&self, bit: u8) -> bool {
        self.work.lock().unwrap().entries.values().any(|e| e.want & bit != 0)
    }

    /// The server changed a session's git state itself (a merge, a worktree): check its repos.
    pub(in crate::service) fn mark(&self, session: &str) {
        for e in self.work.lock().unwrap().entries.values_mut() {
            if e.session == session {
                e.want |= want::STATUS | want::REFS | want::LOCAL;
            }
        }
    }

    /// The app pushed, pulled or acted on the PR of a session's repo: read the PR now and a
    /// little later (a PR is often opened right after a push).
    pub(in crate::service) fn pushed(&self, session: &str, repo: &str) {
        let now = Instant::now();
        if let Some(e) = self.work.lock().unwrap().entries.get_mut(&key(session, repo)) {
            e.want |= want::PR | want::REFS;
            e.follow_ups = FOLLOW_UPS.iter().map(|d| now + *d).collect();
        }
    }

    /// Every listed repo whose pull request is known: (session, repo id, its folder, the pull
    /// request or `None` for none). For the bots' signals (`signals.rs`).
    pub(in crate::service) fn prs(&self) -> Vec<(String, String, PathBuf, Option<PrStatus>)> {
        let work = self.work.lock().unwrap();
        work.entries
            .values()
            .filter_map(|e| Some((e.session.clone(), e.repo.clone(), e.root.clone(), e.parts.pr.clone()?)))
            .collect()
    }

    /// The app read a repo's PR (`pr.status`): keep its answer instead of asking again.
    pub(in crate::service) fn observe_pr(&self, session: &str, repo: &str, pr: &Option<PrStatus>) {
        let mut work = self.work.lock().unwrap();
        let Some(e) = work.entries.get_mut(&key(session, repo)) else {
            return;
        };
        if e.parts.pr.as_ref() != Some(pr) {
            e.parts.pr = Some(pr.clone());
            e.etag = None;
            e.want |= want::LOCAL;
        }
        e.pr_at = Some(Instant::now());
    }

    /// The list's refresh: check every part of `sessions` (all when empty) now.
    pub(in crate::service) fn refresh(&self, sessions: &[String]) {
        for e in self.work.lock().unwrap().entries.values_mut() {
            if sessions.is_empty() || sessions.contains(&e.session) {
                e.want = want::ALL;
                e.status_at = None;
            }
        }
    }

    /// A client's window got the focus (or a client connected: `force`): read the open PRs
    /// (merged or closed on GitHub meanwhile?) and compare every ref tip.
    pub(in crate::service) fn focus(&self, force: bool) {
        let mut work = self.work.lock().unwrap();
        let now = Instant::now();
        if !force && work.focus_at.is_some_and(|t| now.duration_since(t) < FOCUS_GAP) {
            return;
        }
        work.focus_at = Some(now);
        for e in work.entries.values_mut() {
            e.want |= want::REFS;
            if matches!(&e.parts.pr, Some(Some(p)) if p.state == PrState::Open) {
                e.want |= want::PR;
            }
        }
    }

    /// The timed parts: open PRs, unanswered lookups, follow-ups after a push, moved refs.
    fn due(&self, now: Instant) {
        let moved = std::mem::take(&mut *self.moved.lock().unwrap());
        let mut work = self.work.lock().unwrap();
        for e in work.entries.values_mut() {
            if e.common.as_ref().is_some_and(|c| moved.contains(c)) {
                e.want |= want::REFS;
            }
            let older = |d: Duration| e.pr_at.is_none_or(|t| now.duration_since(t) >= d);
            let remote = matches!(&e.parts.local, Some(Ok(l)) if !l.no_remote);
            match &e.parts.pr {
                Some(Some(p)) if p.state == PrState::Open && older(OPEN_PR_EVERY) => e.want |= want::PR,
                None if remote && older(PR_RETRY) => e.want |= want::PR,
                _ => {}
            }
            let before = e.follow_ups.len();
            e.follow_ups.retain(|t| *t > now);
            if e.follow_ups.len() != before {
                e.want |= want::PR;
            }
        }
    }
}

/// The targets and the PR a repo's commits are measured with.
/// The targets, the repo's default base when it is another branch, and the PR.
type LocalInput = (Vec<(String, Landed)>, Option<String>, Option<PrStatus>);

/// A PR read: `None` when unchanged since the ETag, else the PR (or none) and its ETag.
type PrRead = Option<(Option<PrStatus>, Option<String>)>;

/// A repo whose ref tips are compared.
struct RefsTodo {
    key: String,
    session: String,
    repo: String,
    root: PathBuf,
    git_dir: Option<PathBuf>,
    common: Option<PathBuf>,
}

/// A local check to run: edits and / or commits of one repo.
struct LocalJob {
    key: String,
    session: String,
    repo: String,
    root: PathBuf,
    status: bool,
    /// The targets and the PR to measure the commits with.
    local: Option<LocalInput>,
    /// The PR was merged: first forget the branch's remote branch if the remote deleted it.
    prune: bool,
}

/// A PR to read: a known open one by number (conditionally), else looked up.
struct PrJob {
    key: String,
    session: String,
    root: PathBuf,
    open: Option<(u64, Option<String>)>,
}

/// Run `jobs` on up to [`WORKERS`] threads, at background priority.
fn run_all<J: Send>(jobs: Vec<J>, run: impl Fn(J) + Sync) {
    let queue = Mutex::new(VecDeque::from(jobs));
    std::thread::scope(|sc| {
        for _ in 0..WORKERS {
            sc.spawn(|| {
                meninx_core::background::run(|| {
                    while let Some(j) = queue.lock().unwrap().pop_front() {
                        run(j);
                    }
                });
            });
        }
    });
}

impl UserCtx {
    fn session_list(&self) -> Vec<Session> {
        self.sessions.lock().unwrap().list().to_vec()
    }

    /// Match the checked repos with the listed sessions: new ones are checked in full and
    /// watched, gone ones dropped (with their watches); badges of deleted sessions dropped.
    fn reconcile_badges(self: &Arc<Self>) {
        let list = self.session_list();
        let mut desired: HashMap<String, (String, String, PathBuf)> = HashMap::new();
        for s in &list {
            // Worktrees still being created have nothing to check yet; a shared child's are
            // its parent's, whose badge already shows them (the app shows none for it).
            if s.worktrees.is_empty() || s.shared || s.preparing() {
                continue;
            }
            for w in &s.worktrees {
                desired.insert(
                    key(s.id.as_str(), w.repo.as_str()),
                    (s.id.to_string(), w.repo.to_string(), w.path.clone()),
                );
            }
        }
        let bb = &self.branch_badges;
        let now = Instant::now();
        let (gone, to_watch) = {
            let mut work = bb.work.lock().unwrap();
            let gone_keys: Vec<String> = work.entries.keys().filter(|k| !desired.contains_key(*k)).cloned().collect();
            let gone: Vec<Entry> = gone_keys.iter().filter_map(|k| work.entries.remove(k)).collect();
            for (k, (session, repo, root)) in &desired {
                work.entries.entry(k.clone()).or_insert_with(|| Entry {
                    session: session.clone(),
                    repo: repo.clone(),
                    git_dir: crate::fsops::per_worktree_git_dir(root),
                    common: crate::fsops::git_common_dir(root),
                    root: root.clone(),
                    want: want::ALL,
                    parts: Parts::default(),
                    status_at: None,
                    tips: None,
                    pr_at: None,
                    etag: None,
                    pruned_for: None,
                    follow_ups: Vec::new(),
                    watch: None,
                    watch_failed_at: None,
                });
            }
            let to_watch: Vec<(String, String, String, PathBuf)> = work
                .entries
                .iter()
                .filter(|(_, e)| e.watch.as_ref().is_none_or(|c| c.load(Ordering::Acquire)))
                .filter(|(_, e)| e.watch_failed_at.is_none_or(|t| now.duration_since(t) >= REFS_EVERY))
                .map(|(k, e)| (k.clone(), e.session.clone(), e.repo.clone(), e.root.clone()))
                .collect();
            // The repositories' ref watchers follow the repos in use.
            let used: HashSet<PathBuf> = work.entries.values().filter_map(|e| e.common.clone()).collect();
            work.commons.retain(|c, _| used.contains(c));
            for c in used {
                work.commons.entry(c).or_insert_with_key(|c| watch_common(c, &bb.moved));
            }
            (gone, to_watch)
        };
        for e in gone {
            if e.watch.as_ref().is_some_and(|c| !c.load(Ordering::Acquire)) {
                self.unwatch(&e.session, &e.repo);
            }
        }
        for (k, session, repo, root) in to_watch {
            let result = self.watch(&session, &repo);
            let mut work = bb.work.lock().unwrap();
            let Some(e) = work.entries.get_mut(&k) else {
                drop(work);
                if result.is_ok() {
                    self.unwatch(&session, &repo);
                }
                continue;
            };
            match result {
                Ok(rx) => {
                    let closed = Arc::new(AtomicBool::new(false));
                    e.watch = Some(closed.clone());
                    e.watch_failed_at = None;
                    // Changes while it was not watched.
                    e.want |= want::STATUS | want::REFS;
                    tokio::spawn(forward(Arc::downgrade(self), k, root, rx, closed));
                }
                Err(err) => {
                    tracing::debug!("branch badges: no watch of {session}/{repo}: {err:?}");
                    e.watch = None;
                    e.watch_failed_at = Some(now);
                }
            }
        }
        let live: HashSet<String> = list.iter().map(|s| s.id.to_string()).collect();
        if bb.retain(&live) {
            bb.persist();
        }
    }

    /// Compare the ref tips of the repos that want it: a move makes their commits part
    /// stale; a push (its `origin/<branch>` moved) or another branch makes the PR stale.
    fn refs_pass(&self) {
        let todo: Vec<RefsTodo> = {
            let mut work = self.branch_badges.work.lock().unwrap();
            work.entries
                .iter_mut()
                .filter(|(_, e)| e.want & want::REFS != 0)
                .map(|(k, e)| {
                    e.want &= !want::REFS;
                    RefsTodo {
                        key: k.clone(),
                        session: e.session.clone(),
                        repo: e.repo.clone(),
                        root: e.root.clone(),
                        git_dir: e.git_dir.clone(),
                        common: e.common.clone(),
                    }
                })
                .collect()
        };
        if todo.is_empty() {
            return;
        }
        let list = self.session_list();
        let mut opened: HashMap<PathBuf, Refs> = HashMap::new();
        let mut found: Vec<(String, Option<Tips>)> = Vec::new();
        // Worktrees whose HEAD is on another branch than the session records.
        let mut moved: Vec<(Session, meninx_core::SessionWorktree, String)> = Vec::new();
        for RefsTodo { key: k, session, repo, root, git_dir, common } in todo {
            let Some(s) = list.iter().find(|s| s.id.as_str() == session) else { continue };
            let Some(wt) = s.worktrees.iter().find(|w| w.repo.as_str() == repo) else { continue };
            let Some(common) = common else {
                found.push((k, None));
                continue;
            };
            let targets = self.targets(&list, s, wt);
            let refs = opened.entry(common.clone()).or_insert_with(|| Refs::open(&common));
            let t = tips(refs, &root, git_dir.as_deref(), &targets);
            if let Some(b) = head_moved(&t.head, &wt.branch)
                && !s.preparing()
            {
                moved.push((s.clone(), wt.clone(), b.to_owned()));
            }
            found.push((k, Some(t)));
        }
        // The session follows its worktree's branch (a rename or checkout outside Meninx):
        // its record, guidance and list say what git says (`docs/repos-and-workspaces.md`).
        for (s, wt, b) in moved {
            if let Err(e) = self.set_worktree_branch(&s, &wt, &b) {
                tracing::warn!("branch badges: recording {b} for {}/{} failed: {e:?}", s.id, wt.repo);
            }
        }
        let now = Instant::now();
        let mut work = self.branch_badges.work.lock().unwrap();
        for (k, t) in found {
            let Some(e) = work.entries.get_mut(&k) else { continue };
            let Some(t) = t else {
                if e.parts.local.is_none() {
                    e.want |= want::LOCAL;
                }
                continue;
            };
            if e.tips.as_ref() == Some(&t) {
                continue;
            }
            e.want |= want::LOCAL;
            if let Some(old) = &e.tips {
                if old.head.branch != t.head.branch {
                    // Another branch: its PR is another one.
                    e.parts.pr = None;
                    e.parts.pr_failed = false;
                    e.etag = None;
                    e.want |= want::PR;
                } else if old.upstream != t.upstream {
                    e.want |= want::PR;
                    e.follow_ups = FOLLOW_UPS.iter().map(|d| now + *d).collect();
                }
            }
            e.tips = Some(t);
        }
    }

    /// Take the local checks that are due (edits within their gap; commits once their tips
    /// are compared).
    fn take_local(&self, now: Instant) -> Vec<LocalJob> {
        let list = self.session_list();
        let mut work = self.branch_badges.work.lock().unwrap();
        let mut jobs = Vec::new();
        for (k, e) in work.entries.iter_mut() {
            let mut status = false;
            if e.want & want::STATUS != 0 {
                let gap = if self.watching(&e.session, &e.repo) > 1 { STATUS_GAP_SHOWN } else { STATUS_GAP };
                if e.status_at.is_none_or(|t| now.duration_since(t) >= gap) {
                    status = true;
                    e.want &= !want::STATUS;
                    e.status_at = Some(now);
                }
            }
            let mut local = None;
            let mut prune = false;
            if e.want & want::LOCAL != 0 && e.want & want::REFS == 0 {
                e.want &= !want::LOCAL;
                let s = list.iter().find(|s| s.id.as_str() == e.session);
                let wt = s.and_then(|s| s.worktrees.iter().find(|w| w.repo.as_str() == e.repo));
                if let (Some(s), Some(wt)) = (s, wt) {
                    let pr = e.parts.pr.clone().flatten();
                    // A PR seen merged: its branch is usually deleted on the remote with it.
                    let merged = merged_head(pr.as_ref());
                    if merged.is_some() && merged != e.pruned_for {
                        e.pruned_for = merged;
                        prune = true;
                    }
                    local = Some((self.targets(&list, s, wt), self.default_base(&list, s, wt), pr));
                }
            }
            if status || local.is_some() {
                jobs.push(LocalJob {
                    key: k.clone(),
                    session: e.session.clone(),
                    repo: e.repo.clone(),
                    root: e.root.clone(),
                    status,
                    local,
                    prune,
                });
            }
        }
        jobs
    }

    fn run_local(&self, jobs: Vec<LocalJob>) {
        run_all(jobs, |j| {
            let dirty = j.status.then(|| crate::git::dirty(&j.root));
            let prune_failed = j.prune
                && crate::git_actions::prune_deleted_upstream(&j.root)
                    .inspect_err(|err| tracing::debug!("branch badges: remote branch of {} not checked: {err:?}", j.key))
                    .is_err();
            let local = j
                .local
                .as_ref()
                .map(|(targets, default, pr)| {
                    self.local_part(&j.session, &j.repo, &j.root, targets, default.as_deref(), pr.as_ref())
                });
            {
                let mut work = self.branch_badges.work.lock().unwrap();
                let Some(e) = work.entries.get_mut(&j.key) else { return };
                if prune_failed {
                    // Asked again with the next commits check.
                    e.pruned_for = None;
                }
                if let Some(d) = dirty {
                    e.parts.dirty = Some(d);
                }
                if let Some(l) = local {
                    e.parts.local = Some(l);
                }
            }
            self.publish_badge(&j.session);
        });
    }

    /// Take the PR reads that are due (once the repo's commits are known: no remote, no PR).
    fn take_pr(&self, now: Instant) -> Vec<PrJob> {
        let mut work = self.branch_badges.work.lock().unwrap();
        let mut jobs = Vec::new();
        for (k, e) in work.entries.iter_mut() {
            if e.want & want::PR == 0 || e.parts.local.is_none() {
                continue;
            }
            e.want &= !want::PR;
            if matches!(&e.parts.local, Some(Ok(l)) if l.no_remote) {
                continue;
            }
            e.pr_at = Some(now);
            let open = match &e.parts.pr {
                Some(Some(p)) if p.state == PrState::Open && p.number > 0 => Some((p.number, e.etag.clone())),
                _ => None,
            };
            jobs.push(PrJob {
                key: k.clone(),
                session: e.session.clone(),
                root: e.root.clone(),
                open,
            });
        }
        jobs
    }

    fn run_pr(&self, jobs: Vec<PrJob>) {
        let gh = self.github();
        let gh: Gh<'_> = Ok(&gh);
        run_all(jobs, |j| {
            // `None`: unchanged since the ETag.
            let read: Result<PrRead, ProtoError> = match &j.open {
                Some((number, etag)) => crate::pr::poll(&j.root, gh.clone(), *number, etag.as_deref()).map(|p| match p {
                    PrPoll::Unchanged => None,
                    PrPoll::Changed { status, etag } => Some((Some(*status), etag)),
                }),
                None => crate::pr::status(&j.root, gh.clone()).map(|s| Some((s, None))),
            };
            {
                let mut work = self.branch_badges.work.lock().unwrap();
                let Some(e) = work.entries.get_mut(&j.key) else { return };
                match read {
                    Ok(None) => return,
                    Ok(Some((pr, etag))) => {
                        let measured = match &e.parts.local {
                            Some(Ok(l)) => l.merged_head.clone(),
                            _ => None,
                        };
                        if merged_head(pr.as_ref()) != measured {
                            e.want |= want::LOCAL;
                        }
                        e.parts.pr = Some(pr);
                        e.parts.pr_failed = false;
                        e.etag = etag;
                    }
                    Err(err) => {
                        // Left as it was (unknown, or the last answer): tried again later.
                        tracing::debug!("branch badges: PR of {} not read: {err:?}", j.key);
                        if !e.parts.pr_failed {
                            e.parts.pr_failed = true;
                            drop(work);
                            self.publish_badge(&j.session);
                        }
                        return;
                    }
                }
            }
            self.publish_badge(&j.session);
        });
    }

    /// Rebuild a session's badge from its repos' parts; tell clients and save it when it
    /// changed. Nothing while a repo is not checked yet (the last badge stays).
    fn publish_badge(&self, session: &str) {
        let Some(s) = self.session_list().into_iter().find(|s| s.id.as_str() == session) else {
            return;
        };
        let badge = {
            let work = self.branch_badges.work.lock().unwrap();
            let mut states = Vec::with_capacity(s.worktrees.len());
            let mut failed = None;
            for w in &s.worktrees {
                let Some(e) = work.entries.get(&key(s.id.as_str(), w.repo.as_str())) else {
                    return;
                };
                match repo_state(&e.parts) {
                    None => return,
                    Some(Ok(b)) => states.push(b),
                    Some(Err(err)) => {
                        failed = Some(err);
                        break;
                    }
                }
            }
            match failed {
                Some(err) => BranchBadge::Failed(err),
                None => BranchBadge::Known(with_repos(s.worktrees.iter().map(|w| w.name.as_str()), states)),
            }
        };
        if self.branch_badges.set(session, badge.clone()) {
            self.notify(Notify::Branch {
                session: session.to_owned(),
                badge,
            });
            self.branch_badges.persist();
        }
    }
}

/// Keep the badges current while a client is connected (see the module doc).
pub(in crate::service) fn spawn_branch_badges(ctx: Weak<UserCtx>) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        let local_busy = Arc::new(AtomicBool::new(false));
        let pr_busy = Arc::new(AtomicBool::new(false));
        let mut connected = false;
        let mut reconciled: Option<Instant> = None;
        let mut refs_at = Instant::now();
        let mut safety_at = Instant::now();
        loop {
            tokio::time::sleep(TICK).await;
            let Some(c) = ctx.upgrade() else {
                return;
            };
            if c.subscriber_count() == 0 {
                connected = false;
                continue;
            }
            let now = Instant::now();
            if reconciled.is_none_or(|t| now.duration_since(t) >= RECONCILE_EVERY) {
                c.reconcile_badges();
                reconciled = Some(now);
            }
            let bb = &c.branch_badges;
            if !connected {
                // A client (again): what may have changed on GitHub meanwhile.
                connected = true;
                bb.focus(true);
            }
            if now.duration_since(refs_at) >= REFS_EVERY {
                bb.want_all(want::REFS);
                refs_at = now;
            }
            if now.duration_since(safety_at) >= SAFETY_EVERY {
                bb.want_all(want::STATUS | want::LOCAL);
                safety_at = now;
            }
            bb.due(now);
            if bb.wants(want::REFS) {
                let c2 = c.clone();
                let _ = tokio::task::spawn_blocking(move || c2.refs_pass()).await;
            }
            if !local_busy.load(Ordering::Acquire) {
                let jobs = c.take_local(now);
                if !jobs.is_empty() {
                    local_busy.store(true, Ordering::Release);
                    let (c2, busy) = (c.clone(), local_busy.clone());
                    tokio::task::spawn_blocking(move || {
                        c2.run_local(jobs);
                        busy.store(false, Ordering::Release);
                    });
                }
            }
            if !pr_busy.load(Ordering::Acquire) {
                let jobs = c.take_pr(now);
                if !jobs.is_empty() {
                    pr_busy.store(true, Ordering::Release);
                    let (c2, busy) = (c.clone(), pr_busy.clone());
                    tokio::task::spawn_blocking(move || {
                        c2.run_pr(jobs);
                        busy.store(false, Ordering::Release);
                    });
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jail::testutil::*;

    #[test]
    fn ignored_changes_do_not_ask_for_a_status() {
        let t = tmp("badge-ignore");
        let repo = t.join("repo");
        init_repo(&repo, &[(".gitignore", "target/\n*.log\n"), ("a.txt", "a")]);
        std::fs::create_dir_all(repo.join("target/debug")).unwrap();
        let p = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(!edits_matter(&repo, &p(&["target/debug/out.o", "run.log"])));
        assert!(edits_matter(&repo, &p(&["target/debug/out.o", "a.txt"])));
        assert!(edits_matter(&repo, &p(&[".gitignore"])));
        // More than the sample: assumed to matter.
        let many: Vec<String> = (0..=IGNORE_SAMPLE).map(|i| format!("target/{i}.o")).collect();
        assert!(edits_matter(&repo, &many));
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn a_renamed_branch_is_followed() {
        let t = tmp("badge-rename");
        let repo = t.join("repo");
        init_repo(&repo, &[("a.txt", "a")]);
        let wt = t.join("wt");
        git(&repo, &["worktree", "add", "-q", "-b", "meninx/w", wt.to_str().unwrap()]);
        let common = crate::fsops::git_common_dir(&wt).unwrap();
        let gd = crate::fsops::per_worktree_git_dir(&wt);
        let head = || tips(&Refs::open(&common), &wt, gd.as_deref(), &[]).head;
        assert_eq!(head_moved(&head(), "meninx/w"), None);
        git(&wt, &["branch", "-m", "feat/새-기능"]);
        assert_eq!(head_moved(&head(), "meninx/w"), Some("feat/새-기능"));
        assert_eq!(head_moved(&head(), "feat/새-기능"), None);
        // Detached (a rebase, a commit checkout): the recorded branch stays.
        git(&wt, &["checkout", "-q", "--detach"]);
        assert_eq!(head_moved(&head(), "feat/새-기능"), None);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn a_ref_move_shows_in_the_tips() {
        let t = tmp("badge-tips");
        let repo = t.join("repo");
        init_repo(&repo, &[("a.txt", "a")]);
        let wt = t.join("wt");
        git(&repo, &["worktree", "add", "-q", "-b", "meninx/w", wt.to_str().unwrap()]);
        let common = crate::fsops::git_common_dir(&wt).unwrap();
        let gd = crate::fsops::per_worktree_git_dir(&wt);
        let targets = vec![("refs/heads/main".to_owned(), Landed::LocalBase)];
        let read = || tips(&Refs::open(&common), &wt, gd.as_deref(), &targets);
        let first = read();
        assert_eq!(first, read(), "nothing moved");
        assert_eq!(first.upstream, None);
        // A push: origin/<branch> appears.
        git(&repo, &["update-ref", "refs/remotes/origin/meninx/w", "HEAD"]);
        let pushed = read();
        assert!(pushed.upstream.is_some() && pushed.head == first.head);
        // The base moves.
        std::fs::write(repo.join("b.txt"), "b").unwrap();
        git(&repo, &["add", "b.txt"]);
        git(&repo, &["commit", "-q", "-m", "b"]);
        assert_ne!(read().targets, pushed.targets);
        let _ = std::fs::remove_dir_all(&t);
    }
}
