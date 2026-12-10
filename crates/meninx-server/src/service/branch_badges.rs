//! The session list's branch badge, checked by the server (`docs/branch-badge.md`; Hermes
//! Desk's `SessionBranchBadge`, `lib/sessionIndicators.ts`, `lib/sessionBranchSync.ts`).
//!
//! Each repo of a session has three parts, each checked again only when something it depends
//! on changed ([`schedule`]): its edits (`git status`), where its commits are (commits to
//! push, and git's answer to what is merged, see [`landing`]) and its pull request (GitHub).
//! The parts make one [`BranchState`] per repo, aggregated over the session's repos. The last
//! result of every session is kept in `<data>/branch-badges.json`, so a server that starts
//! again (and an app that opens again) shows the previous badges at once instead of 확인 중.

mod schedule;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use meninx_core::{Session, SessionWorktree};
use meninx_proto::{BranchBadge, BranchState, Landed, PrState, PrStatus, ProtoError, RepoBranch, Request, Response};

use crate::git_actions::{succeeds, try_git};

use super::UserCtx;

pub(super) use schedule::spawn_branch_badges;

/// The badges by session id, their file, and what the checks know of each repo.
pub(super) struct BranchBadges {
    file: PathBuf,
    map: Mutex<HashMap<String, BranchBadge>>,
    work: Mutex<schedule::Work>,
    /// Common git dirs whose refs moved, filled by their watchers ([`schedule`]).
    moved: Arc<Mutex<HashSet<PathBuf>>>,
}

impl BranchBadges {
    /// Load the badges kept by the last server (a missing or broken file = none).
    pub(super) fn load(file: PathBuf) -> Self {
        let map = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice::<HashMap<String, BranchBadge>>(&b).ok())
            .unwrap_or_default();
        BranchBadges {
            file,
            map: Mutex::new(map),
            work: Mutex::new(schedule::Work::default()),
            moved: Arc::default(),
        }
    }

    pub(super) fn get(&self, session: &str) -> Option<BranchBadge> {
        self.map.lock().unwrap().get(session).cloned()
    }

    /// Store `badge`; `true` when it changed.
    fn set(&self, session: &str, badge: BranchBadge) -> bool {
        let mut map = self.map.lock().unwrap();
        if map.get(session) == Some(&badge) {
            return false;
        }
        map.insert(session.to_owned(), badge);
        true
    }

    /// Drop the badges of sessions that are gone; `true` when any was dropped.
    fn retain(&self, live: &HashSet<String>) -> bool {
        let mut map = self.map.lock().unwrap();
        let before = map.len();
        map.retain(|k, _| live.contains(k));
        map.len() != before
    }

    fn persist(&self) {
        let json = {
            let map = self.map.lock().unwrap();
            serde_json::to_vec_pretty(&*map).expect("json")
        };
        let tmp = self.file.with_extension("json.tmp");
        let r = std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, &self.file));
        if let Err(e) = r {
            tracing::warn!("branch badges not saved to {}: {e}", self.file.display());
        }
    }
}

/// All repos of a session as one: sums of the counts, any edit / PR / conflict, and the
/// nearest place every worked-in repo's work landed (a repo without work of its own does not
/// count; a repo whose PR was merged on GitHub counts as `pr_merged`, not as unlanded).
pub(crate) fn aggregate(bs: &[BranchState]) -> BranchState {
    if bs.is_empty() {
        return BranchState::default();
    }
    let any = |f: fn(&BranchState) -> Option<bool>| {
        if bs.iter().any(|b| f(b) == Some(true)) {
            Some(true)
        } else if bs.iter().all(|b| f(b) == Some(false)) {
            Some(false)
        } else {
            None
        }
    };
    let pushing: Vec<&BranchState> = bs.iter().filter(|b| b.ahead > 0).collect();
    let pending: Vec<&BranchState> = bs.iter().filter(|b| !b.pr_merged).collect();
    let unlanded = pending.iter().map(|b| b.unlanded).sum();
    BranchState {
        dirty: any(|b| b.dirty),
        ahead: pushing.iter().map(|b| b.ahead).sum(),
        unpublished: !pushing.is_empty() && pushing.iter().all(|b| b.unpublished),
        open_pr: any(|b| b.open_pr),
        pr_conflict: bs.iter().any(|b| b.open_pr == Some(true) && b.pr_conflict),
        unlanded,
        landed: if unlanded == 0 {
            pending.iter().filter_map(|b| b.landed).min()
        } else {
            None
        },
        pr_merged: unlanded == 0 && bs.iter().any(|b| b.pr_merged),
        base_gone: bs.iter().find_map(|b| b.base_gone.clone()),
        base_gone_in: None,
        repos: Vec::new(),
    }
}

/// The aggregate of a session's repo states, carrying each repo's own state (by its name, in
/// the session's worktree order) for the badge's tooltip.
fn with_repos<'a>(names: impl IntoIterator<Item = &'a str>, all: Vec<BranchState>) -> BranchState {
    let mut b = aggregate(&all);
    b.repos = names
        .into_iter()
        .zip(all)
        .map(|(name, state)| RepoBranch { name: name.to_owned(), state })
        .collect();
    b
}

/// Where a repo's commits are: commits to push and what git says is merged ([`landing`]).
/// Local git only.
#[derive(Debug, Clone, PartialEq)]
struct Local {
    ahead: u32,
    unpublished: bool,
    no_remote: bool,
    unlanded: u32,
    landed: Option<Landed>,
    /// The nearest target is a parent session's branch (a child lands there, not on origin).
    child: bool,
    /// The head of the merged PR this was measured with (its commits count as delivered).
    merged_head: Option<String>,
    /// Work was committed on the branch since it was at that head ([`merged_pr_has_new_work`]).
    new_work: bool,
    /// The session's base is not on `origin` any more ([`BranchState::base_gone`]).
    base_gone: Option<String>,
    /// The repo's current default base on `origin` has every commit of the branch.
    base_gone_in: Option<String>,
}

/// What the checks know of one repo of a session (`None`: not checked yet).
#[derive(Debug, Clone, Default)]
struct Parts {
    dirty: Option<Result<bool, ProtoError>>,
    local: Option<Result<Local, ProtoError>>,
    /// Its pull request (`Some(None)`: none; `None`: not asked yet, or GitHub did not answer).
    pr: Option<Option<PrStatus>>,
    /// The last PR lookup failed (no GitHub access): the repo is shown without its PR rather
    /// than waiting for it.
    pr_failed: bool,
}

/// The head of `pr` when it is merged (what [`Local::merged_head`] is measured with).
fn merged_head(pr: Option<&PrStatus>) -> Option<String> {
    pr.filter(|p| p.state == PrState::Merged && !p.head_sha.is_empty())
        .map(|p| p.head_sha.clone())
}

/// One repo's [`BranchState`] from its parts (`None` until its edits and commits are known;
/// a failed check: `Err`). A PR not known yet leaves `open_pr` unknown.
fn repo_state(p: &Parts) -> Option<Result<BranchState, ProtoError>> {
    let dirty = match p.dirty.as_ref()? {
        Ok(d) => *d,
        Err(e) => return Some(Err(e.clone())),
    };
    let l = match p.local.as_ref()? {
        Ok(l) => l,
        Err(e) => return Some(Err(e.clone())),
    };
    // Without its base on the remote the commits cannot be compared (the local base is a
    // stale copy): reported as such, not as unlanded or landed.
    let unlanded = if l.base_gone.is_some() { 0 } else { l.unlanded };
    let mut b = BranchState {
        dirty: Some(dirty),
        ahead: l.ahead,
        unpublished: l.unpublished,
        unlanded,
        landed: if l.base_gone.is_some() { None } else { l.landed },
        base_gone: l.base_gone.clone(),
        base_gone_in: l.base_gone_in.clone(),
        ..Default::default()
    };
    // A branch not on the remote needs publishing only while it has work to land and lands
    // through the remote: a child lands in its parent's local branch.
    if b.unpublished && (l.child || unlanded == 0) {
        b.ahead = 0;
        b.unpublished = false;
    }
    if l.no_remote {
        b.open_pr = Some(false);
        return Some(Ok(b));
    }
    // Not shown yet while the commits may belong to a PR merged on GitHub (a squash): before
    // the PR is read, and while the commits are measured again with its head. Else a restart
    // or a branch switch shows 커밋 보유 for a moment before PR 머지됨; the last badge stays
    // meanwhile.
    if unlanded > 0 {
        match &p.pr {
            None if !p.pr_failed => return None,
            Some(Some(pr)) if merged_head(Some(pr)).is_some() && l.merged_head != merged_head(Some(pr)) => return None,
            _ => {}
        }
    }
    match &p.pr {
        Some(Some(pr)) => {
            b.open_pr = Some(pr.state == PrState::Open);
            b.pr_conflict = pr.state == PrState::Open && pr.mergeable_state == "dirty";
            // Merged on GitHub, yet git does not see the commits in a target (a squash, or
            // not fetched yet): reported apart, while nothing was added since — no edits,
            // nothing to push, and no commit on the branch after it was at the PR's head
            // (rebases / syncs onto others' merges are not new work).
            b.pr_merged = pr.state == PrState::Merged
                && unlanded > 0
                && !dirty
                && l.ahead == 0
                && l.merged_head.as_deref() == Some(pr.head_sha.as_str())
                && !l.new_work;
        }
        Some(None) => b.open_pr = Some(false),
        None => {}
    }
    Some(Ok(b))
}

/// The newest commit made on a branch, from its reflog (`%H<TAB>%gs`, newest first): commits,
/// amends, cherry-picks, reverts, `am`, and a rebase of such work. Merges, fast-forwards,
/// resets and the branch's creation are not work of its own (a child synced from its parent
/// has none).
/// Reflog subjects of work made on the branch itself.
const OWN: [&str; 6] = ["commit:", "commit (amend):", "commit (initial):", "cherry-pick:", "revert:", "am:"];

fn work_tip(reflog: &str) -> Option<&str> {
    let mut work = None;
    for line in reflog.lines().rev() {
        let Some((sha, subject)) = line.trim().split_once('\t') else {
            continue;
        };
        let own = OWN.iter().any(|p| subject.starts_with(p));
        if own || (work.is_some() && subject.starts_with("rebase")) {
            work = Some(sha);
        }
    }
    work
}

/// Work was made on the branch (commits, amends, cherry-picks, reverts, `am`) since it was last
/// at `head` (a merged PR's head), from its reflog (`%H<TAB>%gs`, newest first). Rebases and
/// syncs that only bring in others' merges are not work. `false` when the reflog never had
/// `head` (the PR was pushed from elsewhere).
fn work_since(reflog: &str, head: &str) -> bool {
    let mut own = false;
    for line in reflog.lines() {
        let Some((sha, subject)) = line.trim().split_once('\t') else {
            continue;
        };
        if sha == head {
            return own;
        }
        own |= OWN.iter().any(|p| subject.starts_with(p));
    }
    false
}

/// The branch checked out in `dir` got commits of its own after it was at `head` ([`work_since`]).
fn merged_pr_has_new_work(dir: &Path, head: &str) -> bool {
    let branch = try_git(dir, &["symbolic-ref", "--quiet", "HEAD"]).unwrap_or_default();
    if branch.is_empty() || head.is_empty() {
        return false;
    }
    let reflog = try_git(dir, &["reflog", "show", "--format=%H%x09%gs", &branch]).unwrap_or_default();
    work_since(&reflog, head)
}

/// Where the work checked out in `dir` is, by git's ancestry only (`docs/branch-badge.md`):
/// `targets` are refs nearest first (the parents' branches, the local base, `origin/<base>`).
/// Returns the commits (merges left out) no target contains and, when that is none, the
/// farthest target that contains the branch's own work (`None` without work of its own).
/// Targets that do not exist, or that are the branch itself, are skipped.
fn landing(dir: &Path, targets: &[(String, Landed)]) -> (u32, Option<Landed>) {
    let branch = try_git(dir, &["symbolic-ref", "--quiet", "HEAD"]).unwrap_or_default();
    let present: Vec<&(String, Landed)> = targets
        .iter()
        .filter(|(r, _)| {
            *r != branch && ref_exists(dir, r)
        })
        .collect();
    if present.is_empty() {
        return (0, None);
    }
    let mut args = vec!["rev-list", "--count", "--no-merges", "HEAD", "--not"];
    args.extend(present.iter().map(|(r, _)| r.as_str()));
    let unlanded = try_git(dir, &args).and_then(|n| n.parse().ok()).unwrap_or(0);
    if unlanded > 0 || branch.is_empty() {
        return (unlanded, None);
    }
    let reflog = try_git(dir, &["reflog", "show", "--format=%H%x09%gs", &branch]).unwrap_or_default();
    let Some(work) =
        work_tip(&reflog).filter(|w| succeeds(dir, &["merge-base", "--is-ancestor", w, "HEAD"]))
    else {
        return (0, None);
    };
    let landed = present
        .iter()
        .filter(|(r, _)| succeeds(dir, &["merge-base", "--is-ancestor", work, r]))
        .map(|(_, l)| *l)
        .max();
    (0, landed)
}

fn ref_exists(dir: &Path, r: &str) -> bool {
    try_git(dir, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]).is_some()
}

/// `refs/remotes/origin/<branch>` -> `<branch>`.
fn short_remote(r: &str) -> String {
    r.strip_prefix("refs/remotes/origin/").unwrap_or(r).to_owned()
}

/// The remote base of `targets` when it does not exist (deleted on `origin`), as its name.
fn gone_base(dir: &Path, targets: &[(String, Landed)]) -> Option<String> {
    let (r, _) = targets.iter().find(|(_, l)| *l == Landed::Base)?;
    (!ref_exists(dir, r)).then(|| short_remote(r))
}

/// `r` exists and has every commit of HEAD (merges left out).
fn has_all(dir: &Path, r: &str) -> bool {
    ref_exists(dir, r)
        && try_git(dir, &["rev-list", "--count", "--no-merges", "HEAD", "--not", r]).is_some_and(|n| n == "0")
}

impl UserCtx {
    /// Where a session's work in `wt`'s repo may land, nearest first: the branches of its
    /// parents (separate children; a shared child has its parent's branch), then the base of
    /// the root workspace session, locally and on `origin`. Original-repo sessions: none.
    fn targets(&self, list: &[Session], s: &Session, wt: &SessionWorktree) -> Vec<(String, Landed)> {
        let mut out = Vec::new();
        let mut cur = s;
        while let Some(pid) = &cur.parent {
            let Some(p) = list.iter().find(|x| &x.id == pid) else {
                break;
            };
            if !cur.shared
                && let Some(pw) = p.worktrees.iter().find(|w| w.repo == wt.repo)
                && !pw.branch.is_empty()
            {
                out.push((format!("refs/heads/{}", pw.branch), Landed::Parent));
            }
            cur = p;
        }
        if cur.is_workspace()
            && let Some(rw) = cur.worktrees.iter().find(|w| w.repo == wt.repo && !w.original)
        {
            let base = self.session_base(cur, rw);
            if !base.is_empty() {
                out.push((format!("refs/heads/{base}"), Landed::LocalBase));
                out.push((format!("refs/remotes/origin/{base}"), Landed::Base));
            }
        }
        out
    }

    /// The repo's current default base (its rule's pick, else its fixed setting) as
    /// `refs/remotes/origin/<branch>`, when the root workspace session's base is another branch
    /// (the hint of [`BranchState::base_gone_in`]).
    fn default_base(&self, list: &[Session], s: &Session, wt: &SessionWorktree) -> Option<String> {
        let mut cur = s;
        while let Some(p) = cur.parent.as_ref().and_then(|pid| list.iter().find(|x| &x.id == pid)) {
            cur = p;
        }
        let rw = cur.worktrees.iter().find(|w| w.repo == wt.repo && !w.original).filter(|_| cur.is_workspace())?;
        let base = self.session_base(cur, rw);
        let default = self.repos.lock().unwrap().get(&rw.repo).and_then(meninx_core::base::repo_default_base)?;
        (!base.is_empty() && default != base).then(|| format!("refs/remotes/origin/{default}"))
    }

    /// Where a repo's commits are ([`Local`]): commits to push through the request the app's
    /// footer uses, and [`landing`]. `pr` is the repo's PR as last seen: once it is merged its
    /// head is delivered (the footer does the same), since its branch is often deleted on the
    /// remote then (`gone`) and every commit of the merged PR would count as one to publish,
    /// or the branch tracks the base (`origin/main`) and a squash merge leaves it ahead.
    /// Blocking.
    fn local_part(
        &self,
        session: &str,
        repo: &str,
        root: &Path,
        targets: &[(String, Landed)],
        default_base: Option<&str>,
        pr: Option<&PrStatus>,
    ) -> Result<Local, ProtoError> {
        let unexpected = || ProtoError::new("internal").arg("detail", "unexpected response");
        let sync_status = |merged_head: Option<String>| match self.handle_blocking(Request::GitSyncStatus {
            session: session.to_owned(),
            repo: repo.to_owned(),
            fetch: false,
            merged_head,
        })? {
            Response::GitSyncStatus(sync) => Ok(sync),
            _ => Err(unexpected()),
        };
        let mut sync = sync_status(None)?;
        let merged = merged_head(pr);
        if sync.ahead > 0
            && let Some(head) = &merged
        {
            sync = sync_status(Some(head.clone()))?;
        }
        let (unlanded, landed) = landing(root, targets);
        let child = targets.first().is_some_and(|(_, l)| *l == Landed::Parent);
        let base_gone = if sync.no_remote || child { None } else { gone_base(root, targets) };
        let base_gone_in = base_gone.as_ref().and(default_base).filter(|d| has_all(root, d)).map(short_remote);
        Ok(Local {
            ahead: sync.ahead,
            unpublished: sync.unpublished,
            no_remote: sync.no_remote,
            unlanded,
            landed,
            child,
            base_gone,
            base_gone_in,
            new_work: merged.as_deref().is_some_and(|h| merged_pr_has_new_work(root, h)),
            merged_head: merged,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(f: impl FnOnce(&mut BranchState)) -> BranchState {
        let mut x = BranchState {
            dirty: Some(false),
            open_pr: Some(false),
            ..Default::default()
        };
        f(&mut x);
        x
    }

    #[test]
    fn repos_aggregate() {
        // Counts add up; any edit / PR shows.
        let a = aggregate(&[b(|x| x.unlanded = 1), b(|x| { x.unlanded = 2; x.dirty = Some(true) })]);
        assert_eq!((a.unlanded, a.dirty, a.landed), (3, Some(true), None));
        let a = aggregate(&[b(|x| { x.ahead = 1; x.unpublished = true }), b(|x| x.ahead = 2)]);
        assert_eq!((a.ahead, a.unpublished), (3, false));
        // A conflict needs an open PR.
        assert!(!aggregate(&[b(|x| x.pr_conflict = true)]).pr_conflict);
        assert!(aggregate(&[b(|x| { x.open_pr = Some(true); x.pr_conflict = true })]).pr_conflict);
        // Landed: the nearest place of the worked-in repos; an idle repo does not count.
        let a = aggregate(&[b(|x| x.landed = Some(Landed::Base)), b(|_| {})]);
        assert_eq!(a.landed, Some(Landed::Base));
        let a = aggregate(&[b(|x| x.landed = Some(Landed::Base)), b(|x| x.landed = Some(Landed::Parent))]);
        assert_eq!(a.landed, Some(Landed::Parent));
        // Work left anywhere: not landed.
        let a = aggregate(&[b(|x| x.landed = Some(Landed::Base)), b(|x| x.unlanded = 1)]);
        assert_eq!((a.unlanded, a.landed), (1, None));
        // A PR merged on GitHub (squash) is reported apart and does not count as unlanded.
        let a = aggregate(&[b(|x| { x.unlanded = 2; x.pr_merged = true }), b(|x| x.landed = Some(Landed::Base))]);
        assert_eq!((a.unlanded, a.pr_merged, a.landed), (0, true, Some(Landed::Base)));
        let a = aggregate(&[b(|x| { x.unlanded = 2; x.pr_merged = true }), b(|x| x.unlanded = 1)]);
        assert_eq!((a.unlanded, a.pr_merged), (1, false));
        assert!(a.repos.is_empty());
    }

    /// A base deleted on the remote: reported as such instead of the commits measured against
    /// the stale local base, with the hint when the repo's default base has them all.
    #[test]
    fn a_gone_base_is_reported_instead_of_unlanded() {
        let l = Local {
            ahead: 0,
            unpublished: false,
            no_remote: false,
            unlanded: 3,
            landed: None,
            child: false,
            merged_head: None,
            new_work: false,
            base_gone: Some("release/1".into()),
            base_gone_in: Some("release/2".into()),
        };
        // Not held back waiting for the PR: nothing counts as unlanded.
        let p = Parts { dirty: Some(Ok(false)), local: Some(Ok(l)), ..Default::default() };
        let s = repo_state(&p).unwrap().unwrap();
        assert_eq!(
            (s.unlanded, s.landed, s.base_gone.as_deref(), s.base_gone_in.as_deref()),
            (0, None, Some("release/1"), Some("release/2"))
        );
        let a = aggregate(&[b(|x| x.landed = Some(Landed::Base)), s]);
        assert_eq!(a.base_gone.as_deref(), Some("release/1"));
    }

    #[test]
    fn a_repo_state_from_its_parts() {
        let local = |f: fn(&mut Local)| {
            let mut l = Local {
                ahead: 0,
                unpublished: false,
                no_remote: false,
                unlanded: 0,
                landed: None,
                child: false,
                merged_head: None,
                new_work: false,
                base_gone: None,
                base_gone_in: None,
            };
            f(&mut l);
            Some(Ok(l))
        };
        let pr = |state: PrState| PrStatus {
            number: 1,
            url: String::new(),
            title: String::new(),
            state,
            draft: false,
            head_ref: "b".into(),
            head_sha: "h".into(),
            base_ref: "main".into(),
            mergeable: Some(false),
            mergeable_state: "dirty".into(),
            approved: false,
            changes_requested: false,
            updated_at: String::new(),
            comments: 0,
        };
        // Not known until both the edits and the commits are.
        assert!(repo_state(&Parts::default()).is_none());
        assert!(repo_state(&Parts { dirty: Some(Ok(false)), ..Default::default() }).is_none());
        let p = Parts { dirty: Some(Ok(true)), local: local(|_| {}), ..Default::default() };
        let s = repo_state(&p).unwrap().unwrap();
        assert_eq!((s.dirty, s.open_pr), (Some(true), None), "a PR not read yet stays unknown");
        // With commits, the PR is waited for (they may be in a merged PR), unless it cannot be read.
        let p = Parts { dirty: Some(Ok(false)), local: local(|l| l.unlanded = 1), ..Default::default() };
        assert!(repo_state(&p).is_none());
        let p = Parts { pr_failed: true, ..p };
        assert_eq!(repo_state(&p).unwrap().unwrap().unlanded, 1);
        // A failed check fails the repo.
        let e = ProtoError::new("git-failed");
        assert_eq!(repo_state(&Parts { dirty: Some(Err(e.clone())), local: local(|_| {}), ..Default::default() }), Some(Err(e)));
        // An open PR with a conflict; no remote means no PR.
        let p = Parts { dirty: Some(Ok(false)), local: local(|_| {}), pr: Some(Some(pr(PrState::Open))), pr_failed: false };
        let s = repo_state(&p).unwrap().unwrap();
        assert_eq!((s.open_pr, s.pr_conflict), (Some(true), true));
        let p = Parts { dirty: Some(Ok(false)), local: local(|l| l.no_remote = true), ..Default::default() };
        assert_eq!(repo_state(&p).unwrap().unwrap().open_pr, Some(false));
        // Merged on GitHub (squash): only when the commits were measured with that PR's head;
        // until then nothing is shown.
        let merged = |m: Option<&str>, new_work: bool| {
            let mut l = local(|l| l.unlanded = 2).unwrap().unwrap();
            l.merged_head = m.map(str::to_owned);
            l.new_work = new_work;
            let p = Parts { dirty: Some(Ok(false)), local: Some(Ok(l)), pr: Some(Some(pr(PrState::Merged))), pr_failed: false };
            repo_state(&p).map(|s| s.unwrap().pr_merged)
        };
        assert_eq!(merged(Some("h"), false), Some(true));
        assert_eq!(merged(None, false), None, "not measured with the merged head yet: waits");
        assert_eq!(merged(Some("h"), true), Some(false), "work since the merge");
        // A child's unpublished branch does not ask to be published.
        let p = Parts { dirty: Some(Ok(false)), local: local(|l| { l.ahead = 1; l.unpublished = true; l.unlanded = 1; l.child = true }), pr: Some(None), pr_failed: false };
        let s = repo_state(&p).unwrap().unwrap();
        assert_eq!((s.ahead, s.unpublished), (0, false));
    }

    #[test]
    fn the_aggregate_carries_each_repos_state() {
        let (one, two) = (b(|x| x.dirty = Some(true)), b(|x| x.landed = Some(Landed::Base)));
        let a = with_repos(["api", "web"], vec![one.clone(), two.clone()]);
        assert_eq!((a.dirty, a.landed), (Some(true), Some(Landed::Base)));
        let repos: Vec<(&str, &BranchState)> = a.repos.iter().map(|r| (r.name.as_str(), &r.state)).collect();
        assert_eq!(repos, [("api", &one), ("web", &two)]);
    }

    #[test]
    fn work_is_what_was_committed_on_the_branch() {
        // Newest first, as `git reflog show` prints it.
        let log = "f\tmerge meninx/p: Fast-forward\ne\tcommit: two\nd\tcommit: one\nc\tbranch: Created from meninx/p\n";
        assert_eq!(work_tip(log), Some("e"));
        // Only synced from the parent / created: no work of its own.
        assert_eq!(work_tip("b\tmerge meninx/p: Fast-forward\na\tbranch: Created from HEAD\n"), None);
        assert_eq!(work_tip("b\trebase (finish): refs/heads/x onto 1\na\tbranch: Created from HEAD\n"), None);
        // A rebase of work, an amend, a cherry-pick are work.
        assert_eq!(work_tip("c\trebase (finish): refs/heads/x onto 1\nb\tcommit: w\na\tbranch: Created\n"), Some("c"));
        assert_eq!(work_tip("b\tcommit (amend): w\na\tbranch: Created\n"), Some("b"));
        assert_eq!(work_tip("b\tcherry-pick: w\na\tbranch: Created\n"), Some("b"));
        // A merge commit (e.g. a sync with conflicts) is not.
        assert_eq!(work_tip("b\tcommit (merge): Merge meninx/p\na\tbranch: Created\n"), None);
    }

    #[test]
    fn work_since_a_merged_prs_head() {
        // A commit after the PR's head (`b`), even rebased onto the base since: new work.
        let log = "d\trebase (finish): refs/heads/x onto 9\nc\tcommit: fix\nb\trebase (finish): refs/heads/x onto 8\na\tcommit: one\n";
        assert!(work_since(log, "b"));
        // Only rebased / synced onto others' merges since: no new work.
        let log = "d\trebase (finish): refs/heads/x onto 9\nc\tmerge origin/main: Fast-forward\nb\tcommit: one\n";
        assert!(!work_since(log, "b"));
        // The branch is still at the head.
        assert!(!work_since("b\tcommit: one\na\tbranch: Created\n", "b"));
        // An amend of the merged commit is new work.
        assert!(work_since("c\tcommit (amend): one\nb\tcommit: one\n", "b"));
        // The reflog never had the head (pushed from elsewhere): unknown, not new work.
        assert!(!work_since("c\tcommit: x\n", "z"));
    }

    /// Run git in `dir` with a fixed identity and none of the user's config.
    fn g(dir: &Path, args: &[&str]) {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", dir.join("no-global-config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(o.status.success() || args[0] == "merge", "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    fn commit(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        g(dir, &["add", file]);
        g(dir, &["commit", "-q", "-m", text]);
    }

    #[test]
    fn landing_follows_git_ancestry() {
        let base = std::env::var_os("MENINX_TEST_TMP").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("meninx-landing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        g(&dir, &["init", "-q", "-b", "main"]);
        commit(&dir, "a.txt", "1");
        let targets = |parent: &str| {
            vec![
                (format!("refs/heads/{parent}"), Landed::Parent),
                ("refs/heads/main".to_owned(), Landed::LocalBase),
                ("refs/remotes/origin/main".to_owned(), Landed::Base),
            ]
        };
        let at = |branch: &str, parent: &str| {
            g(&dir, &["checkout", "-q", branch]);
            landing(&dir, &targets(parent))
        };
        g(&dir, &["branch", "meninx/p"]);
        g(&dir, &["checkout", "-q", "-b", "meninx/c", "meninx/p"]);
        assert_eq!(landing(&dir, &targets("meninx/p")), (0, None), "no work yet");
        commit(&dir, "a.txt", "child");
        assert_eq!(landing(&dir, &targets("meninx/p")), (1, None));

        // The parent merges it with a conflict it resolves its own way: still merged for git.
        g(&dir, &["checkout", "-q", "meninx/p"]);
        commit(&dir, "a.txt", "parent");
        g(&dir, &["merge", "-q", "--no-ff", "meninx/c"]);
        std::fs::write(dir.join("a.txt"), "resolved").unwrap();
        g(&dir, &["add", "a.txt"]);
        g(&dir, &["commit", "-q", "--no-edit"]);
        assert_eq!(at("meninx/c", "meninx/p"), (0, Some(Landed::Parent)));

        // The parent lands in the base: so does the child's work.
        g(&dir, &["checkout", "-q", "main"]);
        g(&dir, &["merge", "-q", "--no-ff", "--no-edit", "meninx/p"]);
        assert_eq!(at("meninx/c", "meninx/p"), (0, Some(Landed::LocalBase)));
        // New work: not landed again.
        commit(&dir, "c.txt", "more");
        assert_eq!(landing(&dir, &targets("meninx/p")), (1, None));

        // A squash is not a merge for git.
        g(&dir, &["checkout", "-q", "-b", "meninx/s", "main"]);
        commit(&dir, "s.txt", "s1");
        commit(&dir, "s.txt", "s2");
        g(&dir, &["checkout", "-q", "main"]);
        g(&dir, &["merge", "-q", "--squash", "meninx/s"]);
        g(&dir, &["commit", "-q", "-m", "squashed"]);
        assert_eq!(at("meninx/s", "main"), (2, None));

        // A fast-forward is.
        g(&dir, &["checkout", "-q", "-b", "meninx/f", "main"]);
        commit(&dir, "f.txt", "f");
        g(&dir, &["checkout", "-q", "main"]);
        g(&dir, &["merge", "-q", "--ff-only", "meninx/f"]);
        assert_eq!(at("meninx/f", "main"), (0, Some(Landed::LocalBase)));

        // Only synced from its parent (a fast-forward): no work of its own, nothing landed.
        g(&dir, &["checkout", "-q", "-b", "meninx/y", "meninx/p"]);
        g(&dir, &["merge", "-q", "--ff-only", "main"]);
        assert_eq!(landing(&dir, &targets("meninx/p")), (0, None));

        g(&dir, &["checkout", "-q", "main"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `origin/<base>` deleted (`release/1` replaced by `release/2`): found, and whether the
    /// default base has every commit of the branch.
    #[test]
    fn a_base_deleted_on_the_remote() {
        let base = std::env::var_os("MENINX_TEST_TMP").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("meninx-gone-base-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        g(&dir, &["init", "-q", "-b", "main"]);
        commit(&dir, "a.txt", "1");
        let remote = |name: &str, at: &str| g(&dir, &["update-ref", &format!("refs/remotes/origin/{name}"), at]);
        remote("release/1", "main");
        remote("release/2", "main");
        g(&dir, &["checkout", "-q", "-b", "meninx/s", "main"]);
        commit(&dir, "s.txt", "s");
        let targets = vec![
            ("refs/heads/release/1".to_owned(), Landed::LocalBase),
            ("refs/remotes/origin/release/1".to_owned(), Landed::Base),
        ];
        let next = "refs/remotes/origin/release/2";
        assert_eq!(gone_base(&dir, &targets), None, "still on the remote");
        g(&dir, &["update-ref", "-d", "refs/remotes/origin/release/1"]);
        assert_eq!(gone_base(&dir, &targets).as_deref(), Some("release/1"));
        assert!(!has_all(&dir, next), "release/2 does not have the work yet");
        remote("release/2", "meninx/s");
        assert!(has_all(&dir, next));
        assert!(!has_all(&dir, "refs/remotes/origin/release/3"), "a branch that does not exist");

        g(&dir, &["checkout", "-q", "main"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn badges_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("meninx-badges-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("branch-badges.json");
        let a = BranchBadges::load(file.clone());
        assert!(a.get("s1").is_none());
        assert!(a.set("s1", BranchBadge::Known(b(|x| x.ahead = 2))));
        assert!(!a.set("s1", BranchBadge::Known(b(|x| x.ahead = 2))), "unchanged");
        a.persist();
        let b2 = BranchBadges::load(file);
        assert_eq!(b2.get("s1"), Some(BranchBadge::Known(b(|x| x.ahead = 2))));
        assert!(b2.retain(&HashSet::new()));
        assert!(b2.get("s1").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
