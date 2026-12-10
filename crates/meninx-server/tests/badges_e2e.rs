//! The session list's branch badge follows changes as they happen (`docs/branch-badge.md`):
//! an edit, a commit, a merge into the base from another checkout and a parent's merge of a
//! child each reach the client within seconds, without the old 30 s round. No remote, so no
//! GitHub calls.
//!
//! Run with `MENINX_TEST_TMP=<dir outside any git repository>`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use meninx_client::{BranchBadge, BranchState, Client, ClientOptions, Landed, NewSession, Notify};

/// Well below the 30 s ref round and the 5 min safety check: only events get there in time.
const QUICK: Duration = Duration::from_secs(8);

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn commit(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", file]);
}

fn shell_session(repos: Vec<String>) -> NewSession {
    NewSession {
        provider: "shell".into(),
        account: None,
        configuration: "default".into(),
        repos,
        originals: Vec::new(),
        work_paths: Vec::new(),
        refresh_base: false,
        background: false,
        bases: Default::default(),
        title: "B".into(),
        start: false,
        cols: 80,
        rows: 24,
    }
}

/// The newest badge of `session` the client was told about.
fn last(c: &Shared, session: &str) -> Option<BranchState> {
    c.lock().unwrap().notifies.iter().rev().find_map(|n| match n {
        Notify::Branch { session: s, badge: BranchBadge::Known(b) } if s == session => Some(b.clone()),
        _ => None,
    })
}

async fn wait_badge(c: &Shared, session: &str, what: &str, f: impl Fn(&BranchState) -> bool) -> Duration {
    let t = Instant::now();
    let ok = wait_until(QUICK, || last(c, session).is_some_and(|b| f(&b))).await;
    assert!(ok, "{what}: badge is {:?}", last(c, session));
    t.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn badges_follow_edits_commits_and_merges() {
    let dir = tmp_dir("badges");
    let repo = dir.join("r");
    init_repo(&repo);
    let server = server(&dir.join("data"));
    let opts = ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    };
    let c = Client::connect(memory(&server), opts).await.unwrap();
    let seen = collect(&c, Arc::new(AtomicU64::new(0)));
    let id = c.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (p, _) = c.create_session(shell_session(vec![id.clone()])).await.unwrap();
    let pw = PathBuf::from(&p.repos[0].path);
    let branch = p.repos[0].branch.clone();

    // First check: nothing to do yet.
    wait_badge(&seen, &p.id, "first check", |b| b.dirty == Some(false) && b.unlanded == 0).await;

    // An edit, then a commit: the worktree's watcher, then its refs.
    std::fs::write(pw.join("a.txt"), "a\n").unwrap();
    let took = wait_badge(&seen, &p.id, "edit", |b| b.dirty == Some(true)).await;
    eprintln!("edit shown after {took:?}");
    git(&pw, &["add", "."]);
    git(&pw, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", "a"]);
    let took = wait_badge(&seen, &p.id, "commit", |b| b.dirty == Some(false) && b.unlanded == 1).await;
    eprintln!("commit shown after {took:?}");
    assert_eq!(last(&seen, &p.id).unwrap().repos.len(), 1);

    // An ignored build output makes no change (and no status run is needed for it).
    commit(&pw, ".gitignore", "out/\n");
    wait_badge(&seen, &p.id, "gitignore committed", |b| b.dirty == Some(false) && b.unlanded == 2).await;
    std::fs::create_dir_all(pw.join("out")).unwrap();
    std::fs::write(pw.join("out/build.o"), "x").unwrap();

    // Merged into the base from the original checkout: only the repository's refs move.
    git(&repo, &["merge", "-q", "--ff-only", &branch]);
    let took = wait_badge(&seen, &p.id, "merged into main", |b| {
        b.unlanded == 0 && b.landed == Some(Landed::LocalBase) && b.dirty == Some(false)
    })
    .await;
    eprintln!("merge shown after {took:?}");

    // A child's work merged by its parent: the child's badge follows the parent's branch.
    let (ch, _) = c.create_child_session(&p.id, false, Vec::new(), "C", None, false, 80, 24).await.unwrap();
    let cw = PathBuf::from(&ch.repos[0].path);
    wait_badge(&seen, &ch.id, "child's first check", |b| b.dirty == Some(false)).await;
    commit(&cw, "c.txt", "c\n");
    wait_badge(&seen, &ch.id, "child commit", |b| b.unlanded == 1).await;
    git(&pw, &["merge", "-q", "--ff-only", &ch.repos[0].branch]);
    let took = wait_badge(&seen, &ch.id, "child merged by its parent", |b| {
        b.unlanded == 0 && b.landed == Some(Landed::Parent)
    })
    .await;
    eprintln!("parent merge shown after {took:?}");

    // The list's refresh answers at once.
    c.branch_refresh(Vec::new()).await.unwrap();
    c.branch_focus().await.unwrap();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A branch renamed in a terminal (`git branch -m`) becomes the session's branch: its list
/// entry and its guidance name the new branch; deleting with 브랜치도 삭제 deletes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_renamed_branch_becomes_the_sessions() {
    let dir = tmp_dir("badges-rename");
    let repo = dir.join("r");
    init_repo(&repo);
    let server = server(&dir.join("data"));
    let opts = ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    };
    let c = Client::connect(memory(&server), opts).await.unwrap();
    let seen = collect(&c, Arc::new(AtomicU64::new(0)));
    let id = c.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (p, _) = c.create_session(shell_session(vec![id.clone()])).await.unwrap();
    let pw = PathBuf::from(&p.repos[0].path);
    wait_badge(&seen, &p.id, "first check", |b| b.dirty == Some(false)).await;

    git(&pw, &["branch", "-m", "feat/새-기능"]);
    let t = Instant::now();
    let mut branch = String::new();
    while t.elapsed() < QUICK {
        let list = c.sessions().await.unwrap();
        branch = list.into_iter().find(|s| s.id == p.id).unwrap().repos[0].branch.clone();
        if branch == "feat/새-기능" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ok = branch == "feat/새-기능";
    eprintln!("rename followed after {:?}", t.elapsed());
    assert!(ok, "the session's branch is still {branch}");
    let guidance = std::fs::read_to_string(PathBuf::from(&p.root).join("CLAUDE.md"))
        .or_else(|_| std::fs::read_to_string(PathBuf::from(&p.root).join("AGENTS.md")))
        .unwrap_or_default();
    assert!(guidance.is_empty() || guidance.contains("feat/새-기능"), "{guidance}");

    c.delete_session(&p.id, true, true).await.unwrap();
    let out = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["branch", "--list", "feat/*"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).trim().is_empty(), "branch kept");
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}
