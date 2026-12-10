//! `meninx_open_file` and `meninx_session`'s `ui` end to end (`docs/open-file.md`): the agent's
//! tool resolves a path to a root of its session's explorer and hands it to an app; apps
//! report what they show (`ui.report`). The app is this test's client. Run with
//! `MENINX_TEST_TMP=<dir outside any git repository>`. The folder behind a prefix uses `wsl -e`
//! on Windows (`env` elsewhere, `MENINX_VIA_TEST_PREFIX` picks another; skipped when none
//! starts a POSIX `sh`); the real SSH host is opt-in (`MENINX_SSH_TEST_HOST`, key login).

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use meninx_client::{Client, ClientEvent, ClientOptions, NewSession, UiEntry, UiState, UiTab, UiTabKind, ViaRunner, WorkPath};
use meninx_core::Paths;
use meninx_server::{Server, ServerConfig};

const TOOL: &str = "meninx_open_file";

fn opts() -> ClientOptions {
    ClientOptions {
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(500),
        ..ClientOptions::default()
    }
}

fn new_session(work_path: Option<WorkPath>, repos: Vec<String>) -> NewSession {
    NewSession {
        provider: "shell".into(),
        account: None,
        configuration: "default".into(),
        repos,
        originals: Vec::new(),
        work_paths: work_path.into_iter().collect(),
        refresh_base: false,
        background: false,
        bases: Default::default(),
        title: "open".into(),
        start: false,
        cols: 80,
        rows: 24,
    }
}

/// An app that opens what the tool asks: the requests it got (their args), answered `opened`.
fn app(c: &Client) -> (Arc<Mutex<Vec<serde_json::Value>>>, tokio::task::JoinHandle<()>) {
    let got = Arc::new(Mutex::new(Vec::new()));
    let mut events = c.events().unwrap();
    let (c, got2) = (c.clone(), got.clone());
    let task = tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(meninx_proto::Notify::AgentRequest { request, tool, args, .. }) = e
                && tool == TOOL
            {
                got2.lock().unwrap().push(serde_json::from_str(&args).unwrap());
                let _ = c.agent_reply(request, Ok("opened".into())).await;
            }
        }
    });
    (got, task)
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// A local prefix behind which a POSIX `sh` runs.
fn local_prefix() -> Option<String> {
    let p = match std::env::var("MENINX_VIA_TEST_PREFIX") {
        Ok(p) if !p.trim().is_empty() => p,
        _ if cfg!(windows) => "wsl -e".to_owned(),
        _ => "env".to_owned(),
    };
    let mut words = p.split(' ').map(str::to_owned);
    let ok = std::process::Command::new(words.next()?)
        .args(words)
        .args(["sh", "-c", "echo ok"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "ok");
    if !ok {
        eprintln!("{p}: no POSIX sh behind it here, skipped");
    }
    ok.then_some(p)
}

fn sh(prefix: &str, script: &str) {
    let mut words = prefix.split(' ');
    let out = std::process::Command::new(words.next().unwrap()).args(words).args(["sh", "-c", script]).output().unwrap();
    assert!(out.status.success(), "{script}: {}", String::from_utf8_lossy(&out.stderr));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tool_opens_a_file_of_the_sessions_folders() {
    let dir = tmp_dir("open-file");
    let repo = dir.join("repo");
    init_repo(&repo);
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src").join("main.rs"), "fn main() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "src"]);
    let server = Server::new(ServerConfig::for_paths(Paths::new(dir.join("data"))));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let r = c.register_repo(&repo.display().to_string()).await.unwrap();
    let (s, _) = c.create_session(new_session(None, vec![r.id.clone()])).await.unwrap();
    let wt = std::path::PathBuf::from(&s.repos[0].path);
    let key = s.repos[0].repo.clone();
    assert!(meninx_server::bridge::tools_for(false).iter().any(|t| t.name == TOOL));
    let call = |args: serde_json::Value| {
        let (ctx, sid) = (ctx.clone(), s.id.clone());
        async move { ctx.agent_call(&sid, TOOL, &args.to_string()).await }
    };

    // No window answers yet (the client listens to nothing): the request times out only
    // after a minute, so the refusals that need no app come first.
    let r = call(serde_json::json!({})).await;
    assert!(r.is_error && r.text.contains("`path` is required"), "{}", r.text);
    let r = call(serde_json::json!({"path": "src/missing.rs"})).await;
    assert!(r.is_error && r.text.contains("does not exist"), "{}", r.text);
    let r = call(serde_json::json!({"path": "src"})).await;
    assert!(r.is_error && r.text.contains("is a folder"), "{}", r.text);
    let r = call(serde_json::json!({"path": wt.display().to_string()})).await;
    assert!(r.is_error && r.text.contains("is a folder"), "{}", r.text);
    let r = call(serde_json::json!({"path": "../repo/README.md"})).await;
    assert!(r.is_error && r.text.contains("`..`"), "{}", r.text);
    // Outside the session's folders: the original repository, a file of the session folder
    // that is in no repository.
    let r = call(serde_json::json!({"path": repo.join("README.md").display().to_string()})).await;
    assert!(r.is_error && r.text.contains("outside this session's folders"), "{}", r.text);
    std::fs::write(std::path::Path::new(&s.root).join("notes.md"), "n\n").unwrap();
    let r = call(serde_json::json!({"path": "notes.md"})).await;
    assert!(r.is_error && r.text.contains("not inside a repository"), "{}", r.text);
    // A prefix with no folder open through it.
    let r = call(serde_json::json!({"path": "/opt/x", "via": "docker exec -i box"})).await;
    assert!(r.is_error && r.text.contains("meninx_explorer_open_via"), "{}", r.text);
    let r = call(serde_json::json!({"path": "/opt/x", "via": "a; b"})).await;
    assert!(r.is_error && r.text.contains("invalid via"), "{}", r.text);

    let (got, answering) = app(&c);
    // Relative to the repository, to the session folder, absolute; with a line.
    let r = call(serde_json::json!({"path": "src/main.rs", "line": 1, "column": 4})).await;
    assert!(!r.is_error, "{}", r.text);
    let v = json(&r.text);
    assert_eq!(v["tab"].as_str(), Some("opened"));
    assert_eq!(v["line"].as_u64(), Some(1));
    assert_eq!(
        std::fs::canonicalize(v["file"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(wt.join("src").join("main.rs")).unwrap()
    );
    let folder = wt.file_name().unwrap().to_string_lossy().into_owned();
    let r = call(serde_json::json!({"path": format!("{folder}/src/main.rs")})).await;
    assert!(!r.is_error, "{}", r.text);
    let r = call(serde_json::json!({"path": wt.join("README.md").display().to_string()})).await;
    assert!(!r.is_error, "{}", r.text);
    {
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0], serde_json::json!({"root": key, "path": "src/main.rs", "line": 1, "column": 4}));
        assert_eq!(got[1], serde_json::json!({"root": key, "path": "src/main.rs", "line": 0, "column": 0}));
        assert_eq!(got[2], serde_json::json!({"root": key, "path": "README.md", "line": 0, "column": 0}));
    }
    // Audited like a canvas; no approval was asked (the app above answers none).
    let audit = std::fs::read_to_string(dir.join("data").join("audit.log")).unwrap_or_default();
    assert!(audit.contains("file.open") && audit.contains("src/main.rs"), "{audit}");
    assert!(!audit.contains("approval"), "{audit}");

    // No window: said so, as for a canvas.
    answering.abort();
    drop(c);
    let gone = wait_until(Duration::from_secs(10), || ctx.subscriber_count() == 0).await;
    assert!(gone, "the app connection did not close");
    let r = call(serde_json::json!({"path": "src/main.rs"})).await;
    assert!(r.is_error && r.text.contains(meninx_server::bridge::NO_WINDOW), "{}", r.text);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tool_opens_a_file_of_an_entered_folder() {
    let Some(prefix) = local_prefix() else { return };
    let dir = tmp_dir("open-file-via");
    let repo = dir.join("repo");
    init_repo(&repo);
    let server = Server::new(ServerConfig::for_paths(Paths::new(dir.join("data"))));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let r = c.register_repo(&repo.display().to_string()).await.unwrap();
    let (s, _) = c.create_session(new_session(None, vec![r.id.clone()])).await.unwrap();
    let root = format!("/tmp/meninx-open-file-{}", std::process::id());
    sh(&prefix, &format!("rm -rf {root} && mkdir -p {root}/in/deep && printf 'a\\nb\\n' > {root}/in/deep/a.txt"));
    let call = |args: serde_json::Value| {
        let (ctx, sid) = (ctx.clone(), s.id.clone());
        async move { ctx.agent_call(&sid, TOOL, &args.to_string()).await }
    };
    let (got, answering) = app(&c);

    // Not entered yet: a clear error that names the tool that opens it; nothing is entered.
    let file = format!("{root}/in/deep/a.txt");
    let r = call(serde_json::json!({"path": file, "via": prefix})).await;
    assert!(r.is_error && r.text.contains("no folder is open") && r.text.contains("meninx_explorer_open_via"), "{}", r.text);
    assert!(c.sessions().await.unwrap()[0].via_roots.is_empty());

    let v = c.via_root_add(&s.id, ViaRunner::Local, &prefix, &format!("{root}/in"), Some("상자"), false).await.unwrap();
    // Absolute behind the prefix, and relative to the one folder open through it.
    let r = call(serde_json::json!({"path": file, "via": format!(" {prefix} "), "line": 2})).await;
    assert!(!r.is_error, "{}", r.text);
    let answer = json(&r.text);
    assert_eq!(answer["file"].as_str(), Some(file.as_str()));
    assert_eq!(answer["in"]["via"].as_str(), Some(prefix.as_str()));
    let r = call(serde_json::json!({"path": "deep/a.txt", "via": prefix})).await;
    assert!(!r.is_error, "{}", r.text);
    {
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0], serde_json::json!({"root": v.key, "path": "deep/a.txt", "line": 2, "column": 0}));
        assert_eq!(got[1]["root"].as_str(), Some(v.key.as_str()));
    }
    // Outside the entered folder, a folder, a missing file; without `via` the path is looked
    // for in the session's own folders.
    let r = call(serde_json::json!({"path": format!("{root}/other.txt"), "via": prefix})).await;
    assert!(r.is_error && r.text.contains("outside the folder(s) open through"), "{}", r.text);
    let r = call(serde_json::json!({"path": "deep", "via": prefix})).await;
    assert!(r.is_error && r.text.contains("is a folder"), "{}", r.text);
    let r = call(serde_json::json!({"path": "deep/none.txt", "via": prefix})).await;
    assert!(r.is_error && r.text.contains("does not exist"), "{}", r.text);
    let r = call(serde_json::json!({"path": "deep/a.txt"})).await;
    assert!(r.is_error && r.text.contains("does not exist"), "{}", r.text);
    assert_eq!(got.lock().unwrap().len(), 2);

    // What the app shows of the entered folder comes back with the prefix.
    c.ui_report(UiState {
        session: Some(s.id.clone()),
        tab: Some(UiTab {
            kind: UiTabKind::File,
            root: v.key.clone(),
            path: "deep/a.txt".into(),
            line: 2,
            column: 1,
            ..Default::default()
        }),
        explorer_root: v.key.clone(),
        selected: vec![UiEntry { path: "deep".into(), dir: true }],
    })
    .await
    .unwrap();
    let ui = json(&ctx.agent_call(&s.id, "meninx_session", "{}").await.text)["ui"].clone();
    assert_eq!(ui["active_tab"]["path"].as_str(), Some(file.as_str()), "{ui}");
    assert_eq!(ui["active_tab"]["via"].as_str(), Some(prefix.as_str()), "{ui}");
    assert_eq!(ui["explorer_root"]["via"].as_str(), Some(prefix.as_str()), "{ui}");
    assert_eq!(ui["explorer_selection"][0]["path"].as_str(), Some(format!("{root}/in/deep").as_str()), "{ui}");
    assert_eq!(ui["explorer_selection"][0]["kind"].as_str(), Some("folder"), "{ui}");

    answering.abort();
    sh(&prefix, &format!("rm -rf {root}"));
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A 원격(SSH) session: what needs no host (paths outside the remote folder), and that the
/// file is looked at on the host (an unknown host: the failure names it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_remote_sessions_paths_are_remote_paths() {
    let dir = tmp_dir("open-file-ssh");
    let server = Server::new(ServerConfig::for_paths(Paths::new(dir.join("data"))));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let ssh = WorkPath::Ssh {
        host: "meninx-no-such-host.invalid".into(),
        path: "/srv/app".into(),
        via: None,
    };
    let (s, _) = c.create_session(new_session(Some(ssh), Vec::new())).await.unwrap();
    assert!(meninx_server::bridge::tools_for(true).iter().any(|t| t.name == TOOL));
    let call = |args: serde_json::Value| {
        let (ctx, sid) = (ctx.clone(), s.id.clone());
        async move { ctx.agent_call(&sid, TOOL, &args.to_string()).await }
    };
    let (got, answering) = app(&c);
    let r = call(serde_json::json!({"path": "/etc/passwd"})).await;
    assert!(r.is_error && r.text.contains("outside this session's remote folder meninx-no-such-host.invalid:/srv/app"), "{}", r.text);
    let r = call(serde_json::json!({"path": "../x"})).await;
    assert!(r.is_error && r.text.contains("`..`"), "{}", r.text);
    let r = call(serde_json::json!({"path": "/srv/app"})).await;
    assert!(r.is_error && r.text.contains("is a folder"), "{}", r.text);
    // Inside it: asked of the host, which is not there.
    let r = call(serde_json::json!({"path": "src/a.rs"})).await;
    assert!(r.is_error && r.text.contains("/srv/app/src/a.rs") && r.text.contains("ssh-"), "{}", r.text);
    assert!(got.lock().unwrap().is_empty());

    // The app's report of a remote file names the host and the remote path.
    let key = s.repos[0].repo.clone();
    c.ui_report(UiState {
        session: Some(s.id.clone()),
        tab: Some(UiTab {
            kind: UiTabKind::File,
            root: key.clone(),
            path: "src/a.rs".into(),
            line: 7,
            column: 3,
            dirty: true,
            ..Default::default()
        }),
        explorer_root: key,
        selected: Vec::new(),
    })
    .await
    .unwrap();
    let v = json(&ctx.agent_call(&s.id, "meninx_session", "{}").await.text);
    assert_eq!(v["remote_folders"][0]["host"].as_str(), Some("meninx-no-such-host.invalid"), "{v}");
    let tab = &v["ui"]["active_tab"];
    assert_eq!(tab["path"].as_str(), Some("/srv/app/src/a.rs"), "{v}");
    assert_eq!(tab["host"].as_str(), Some("meninx-no-such-host.invalid"), "{v}");
    assert_eq!((tab["line"].as_u64(), tab["column"].as_u64(), tab["unsaved_changes"].as_bool()), (Some(7), Some(3), Some(true)));
    answering.abort();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Opt-in, a real host with a key login: `MENINX_SSH_TEST_HOST=<host> cargo test -p
/// meninx-server --test open_file_e2e real_host -- --ignored`. Reads only (`/etc/hostname`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs MENINX_SSH_TEST_HOST"]
async fn the_tool_opens_a_file_on_a_real_host() {
    let Some(host) = std::env::var("MENINX_SSH_TEST_HOST").ok().filter(|h| !h.is_empty()) else {
        eprintln!("MENINX_SSH_TEST_HOST not set: skipped");
        return;
    };
    let dir = tmp_dir("open-file-real");
    let server = Server::new(ServerConfig::for_paths(Paths::new(dir.join("data"))));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let ssh = WorkPath::Ssh {
        host: host.clone(),
        path: "/etc".into(),
        via: None,
    };
    let (s, _) = c.create_session(new_session(Some(ssh), Vec::new())).await.unwrap();
    let call = |args: serde_json::Value| {
        let (ctx, sid) = (ctx.clone(), s.id.clone());
        async move { ctx.agent_call(&sid, TOOL, &args.to_string()).await }
    };
    let (got, answering) = app(&c);
    let r = call(serde_json::json!({"path": "hostname", "line": 1})).await;
    assert!(!r.is_error, "{}", r.text);
    assert_eq!(json(&r.text)["file"].as_str(), Some("/etc/hostname"));
    let r = call(serde_json::json!({"path": "/etc/hostname"})).await;
    assert!(!r.is_error, "{}", r.text);
    let r = call(serde_json::json!({"path": "meninx-no-such-file"})).await;
    assert!(r.is_error && r.text.contains("does not exist"), "{}", r.text);
    let r = call(serde_json::json!({"path": "ssh"})).await;
    assert!(r.is_error && r.text.contains("is a folder"), "{}", r.text);
    {
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0], serde_json::json!({"root": s.repos[0].repo, "path": "hostname", "line": 1, "column": 0}));
    }
    answering.abort();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_session_tool_tells_what_the_app_shows() {
    let dir = tmp_dir("open-file-ui");
    let repo = dir.join("repo");
    init_repo(&repo);
    let server = Server::new(ServerConfig::for_paths(Paths::new(dir.join("data"))));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let r = c.register_repo(&repo.display().to_string()).await.unwrap();
    let (s, _) = c.create_session(new_session(None, vec![r.id.clone()])).await.unwrap();
    let (other, _) = c.create_session(new_session(None, vec![r.id.clone()])).await.unwrap();
    let wt = std::path::PathBuf::from(&s.repos[0].path);
    let key = s.repos[0].repo.clone();
    let session = |sid: &str| {
        let (ctx, sid) = (ctx.clone(), sid.to_owned());
        async move { json(&ctx.agent_call(&sid, "meninx_session", "{}").await.text) }
    };
    let state = |sid: &str, path: &str, line: u32, selected: Vec<UiEntry>| UiState {
        session: Some(sid.to_owned()),
        tab: Some(UiTab {
            kind: UiTabKind::File,
            root: key.clone(),
            path: path.to_owned(),
            line,
            column: 1,
            ..Default::default()
        }),
        explorer_root: key.clone(),
        selected,
    };

    // Nothing reported yet: the fields are empty, with the reason; the rest is as before.
    let v = session(&s.id).await;
    assert_eq!(v["id"].as_str(), Some(s.id.as_str()));
    assert_eq!(v["repositories"][0]["folder"].as_str(), Some(s.repos[0].path.as_str()));
    assert!(v["ui"].is_null(), "{v}");
    assert_eq!(v["ui_note"].as_str(), Some("no Meninx window is connected"));

    c.ui_report(state(
        &s.id,
        "README.md",
        3,
        vec![UiEntry { path: "src".into(), dir: true }, UiEntry { path: "README.md".into(), dir: false }],
    ))
    .await
    .unwrap();
    let v = session(&s.id).await;
    let ui = &v["ui"];
    assert!(v.get("ui_note").is_none(), "{v}");
    assert!(ui["reported_secs_ago"].as_u64().is_some_and(|n| n < 60), "{v}");
    assert!(ui["reported_at"].as_u64().is_some_and(|n| n > 1_700_000_000), "{v}");
    let tab = &ui["active_tab"];
    assert_eq!(tab["kind"].as_str(), Some("file"));
    assert_eq!(std::path::Path::new(tab["path"].as_str().unwrap()), wt.join("README.md"), "{v}");
    assert_eq!(tab["relative_path"].as_str(), Some("README.md"));
    assert_eq!(tab["repository"].as_str(), Some(s.repos[0].name.as_str()));
    assert_eq!((tab["line"].as_u64(), tab["unsaved_changes"].as_bool()), (Some(3), Some(false)));
    assert!(tab.get("via").is_none(), "{v}");
    let sel = ui["explorer_selection"].as_array().unwrap();
    assert_eq!(sel.len(), 2, "{v}");
    assert_eq!((sel[0]["kind"].as_str(), sel[0]["relative_path"].as_str()), (Some("folder"), Some("src")));
    assert_eq!(std::path::Path::new(sel[1]["path"].as_str().unwrap()), wt.join("README.md"));
    assert_eq!(std::path::Path::new(ui["explorer_root"]["folder"].as_str().unwrap()), wt);
    // The window shows this session, not the other one.
    let o = session(&other.id).await;
    assert!(o["ui"].is_null(), "{o}");
    assert_eq!(o["ui_note"].as_str(), Some("no Meninx window shows this session now"));

    // A second window: the one that reported last counts; other kinds of tabs.
    let c2 = Client::connect(memory(&server), opts()).await.unwrap();
    c2.ui_report(UiState {
        session: Some(s.id.clone()),
        tab: Some(UiTab {
            kind: UiTabKind::Terminal,
            id: "t1".into(),
            ..Default::default()
        }),
        explorer_root: key.clone(),
        selected: Vec::new(),
    })
    .await
    .unwrap();
    let v = session(&s.id).await;
    assert_eq!(v["ui"]["active_tab"], serde_json::json!({"kind": "terminal", "id": "t1"}), "{v}");
    assert_eq!(v["ui"]["explorer_selection"], serde_json::json!([]));
    c.ui_report(state(&s.id, "README.md", 9, Vec::new())).await.unwrap();
    assert_eq!(session(&s.id).await["ui"]["active_tab"]["line"].as_u64(), Some(9));
    // The first window turns to the other session: the second one's report is what is left.
    c.ui_report(state(&other.id, "README.md", 1, Vec::new())).await.unwrap();
    assert_eq!(session(&s.id).await["ui"]["active_tab"]["kind"].as_str(), Some("terminal"));
    assert_eq!(session(&other.id).await["ui"]["active_tab"]["line"].as_u64(), Some(1));
    // A window that went away no longer counts; a window showing no session neither.
    drop(c2);
    let left = wait_until(Duration::from_secs(10), || ctx.subscriber_count() == 1).await;
    assert!(left, "the second app connection did not close");
    // (the connection's end is handled right after its subscription went)
    let mut v = session(&s.id).await;
    for _ in 0..50 {
        if v["ui"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        v = session(&s.id).await;
    }
    assert!(v["ui"].is_null(), "{v}");
    c.ui_report(UiState::default()).await.unwrap();
    let o = session(&other.id).await;
    assert!(o["ui"].is_null(), "{o}");
    // Nothing of a report is content: only paths, kinds and numbers were ever sent.
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}
