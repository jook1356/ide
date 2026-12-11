//! Session families (`docs/session-family.md`) through the client and the agent bridge, with
//! shell sessions and real git: separate and shared children, the depth limit, the delete /
//! detach / attach rules, merging a child and syncing from the parent, and the family tools
//! of an agent connection (list, create with a first prompt, send, merge, sync).
//!
//! Run with `MENINX_TEST_TMP=<dir outside any git repository>`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use meninx_client::{Client, ClientOptions, MergeResult, NewSession};
use meninx_core::Paths;
use meninx_proto::{
    AgentHello, Hello, Mux, MuxConfig, PROTO_VERSION, Request, Response, Role, RpcMessage,
    RpcReceiver,
};
use meninx_server::bridge::{BridgeConfig, TOKEN_ENV};
use meninx_server::{Server, ServerConfig};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn commit(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", file]);
}

fn bridged(data: &Path) -> Arc<Server> {
    let mut cfg = ServerConfig::for_paths(Paths::new(data));
    cfg.bridge = Some(BridgeConfig {
        exe: PathBuf::from("meninx-server-fake"),
        socket: "family-test".into(),
    });
    Server::new(cfg)
}

/// [`bridged`] whose shell sessions run nothing they are typed (Windows): the handoff test
/// types its prompts into one, and a real `cmd.exe` runs every line; the line that is only the
/// handoff document's path opened it in the user's Markdown app, whose window then held the
/// session folder (deleting the session failed with os error 32, and the app stayed open).
/// `sort` reads the input and runs none of it.
fn bridged_quiet_shell(data: &Path) -> Arc<Server> {
    let mut cfg = ServerConfig::for_paths(Paths::new(data));
    cfg.bridge = Some(BridgeConfig {
        exe: PathBuf::from("meninx-server-fake"),
        socket: "family-test".into(),
    });
    if cfg!(windows) {
        let mut env = meninx_core::LaunchEnv::from_process();
        env.comspec = Some("sort.exe".into());
        cfg.launch_env = Some(env);
    }
    Server::new(cfg)
}

fn opts() -> ClientOptions {
    ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    }
}

async fn agent(server: &Arc<Server>, session: &str) -> (Mux, RpcReceiver) {
    agent_as(server, session, false).await
}

/// `concurrent`: as a bridge that runs its calls side by side (`AgentHello::concurrent`).
async fn agent_as(server: &Arc<Server>, session: &str, concurrent: bool) -> (Mux, RpcReceiver) {
    let ctx = server.authorize(server.user()).unwrap();
    let spec = ctx.launch_spec(&ctx.resolve_session(session).unwrap()).unwrap();
    let token = spec.env.iter().find(|(k, _)| k == TOKEN_ENV).unwrap().1.clone();
    let (a, b) = meninx_proto::memory_pair();
    let s = server.clone();
    let user = s.user().clone();
    tokio::spawn(async move { s.serve(b, user).await });
    let (mux, mut rx) = Mux::new(a, MuxConfig::new(Role::Client));
    let hello = Request::Hello(Hello {
        proto_version: PROTO_VERSION,
        client_version: "test-agent".into(),
        resume: None,
        agent: Some(AgentHello {
            session: session.into(),
            token,
            concurrent,
        }),
    });
    mux.send_rpc(&RpcMessage::Request { id: 1, req: hello }.encode()).unwrap();
    let _ = rx.recv().await.unwrap();
    (mux, rx)
}

/// One tool call: (is_error, parsed JSON or the text as a JSON string).
async fn tool(mux: &Mux, rx: &mut RpcReceiver, id: u64, name: &str, args: serde_json::Value) -> (bool, serde_json::Value) {
    let req = Request::AgentCall {
        tool: name.into(),
        args: args.to_string(),
    };
    mux.send_rpc(&RpcMessage::Request { id, req }.encode()).unwrap();
    loop {
        if let RpcMessage::Response { id: got, result } = RpcMessage::decode(&rx.recv().await.unwrap()).unwrap()
            && got == id
        {
            let Ok(Response::AgentResult(r)) = result else {
                panic!("{result:?}")
            };
            let v = serde_json::from_str(&r.text).unwrap_or(serde_json::Value::String(r.text));
            return (r.is_error, v);
        }
    }
}

fn shell_session(repos: Vec<String>, start: bool) -> NewSession {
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
        title: "P".into(),
        start,
        cols: 80,
        rows: 24,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn families() {
    let dir = tmp_dir("family");
    let (r1, r2) = (dir.join("r1"), dir.join("r2"));
    init_repo(&r1);
    init_repo(&r2);
    let server = bridged(&dir.join("data"));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = c.register_repo(&r1.display().to_string()).await.unwrap().id;
    let id2 = c.register_repo(&r2.display().to_string()).await.unwrap().id;
    let (p, _) = c.create_session(shell_session(vec![id1.clone()], true)).await.unwrap();
    let pw = PathBuf::from(&p.repos[0].path);
    commit(&pw, "p.txt", "parent\n");

    // A separate child: only the parent's repos; its worktree starts at the parent's branch.
    let e = c
        .create_child_session(&p.id, false, vec![id2.clone()], "", None, false, 80, 24)
        .await
        .unwrap_err();
    assert_eq!(e.id, "repo-not-in-parent");
    let (a, f) = c.create_child_session(&p.id, false, Vec::new(), "A", None, false, 80, 24).await.unwrap();
    assert!(f.is_empty());
    assert_eq!((a.parent.as_deref(), a.shared), (Some(p.id.as_str()), false));
    assert_eq!(a.repos[0].base, p.repos[0].branch);
    let aw = PathBuf::from(&a.repos[0].path);
    assert!(aw.join("p.txt").is_file() && aw != pw);
    // A shared child: the parent's folder and worktrees.
    let (s, _) = c.create_child_session(&p.id, true, Vec::new(), "S", None, true, 80, 24).await.unwrap();
    assert_eq!((s.root.as_str(), s.repos[0].path.as_str()), (p.root.as_str(), p.repos[0].path.as_str()));

    // Rules.
    assert_eq!(c.delete_session(&p.id, true, true).await.unwrap_err().id, "session-has-children");
    assert_eq!(c.detach_repo(&p.id, &id1).await.unwrap_err().id, "repo-used-by-children");
    assert_eq!(c.attach_repo(&s.id, &id2).await.unwrap_err().id, "shared-child-repos");
    assert_eq!(c.attach_repo(&a.id, &id2).await.unwrap_err().id, "repo-not-in-parent");
    // The parent attaches a repo: its shared child follows; the separate child may take it.
    c.attach_repo(&p.id, &id2).await.unwrap();
    let all = c.sessions().await.unwrap();
    let s_now = all.iter().find(|x| x.id == s.id).unwrap();
    assert_eq!(s_now.repos.len(), 2, "the shared child follows the parent");
    let a2 = c.attach_repo(&a.id, &id2).await.unwrap();
    let p_now = all.iter().find(|x| x.id == p.id).unwrap();
    let p_r2 = p_now.repos.iter().find(|r| r.repo == id2).unwrap();
    assert_eq!(a2.repos.iter().find(|r| r.repo == id2).unwrap().base, p_r2.branch);

    // Depth: P -> A -> G; no deeper.
    let (g, _) = c.create_child_session(&a.id, false, Vec::new(), "G", None, false, 80, 24).await.unwrap();
    assert_eq!(
        c.create_child_session(&g.id, false, Vec::new(), "", None, false, 80, 24).await.unwrap_err().id,
        "family-too-deep"
    );

    // Merge a child, sync from the parent.
    commit(&aw, "a.txt", "child\n");
    let m = c.merge_child(&a.id).await.unwrap();
    let m1 = m.iter().find(|x| x.repo == id1).unwrap();
    assert_eq!(m1.result, MergeResult::Merged);
    assert!(pw.join("a.txt").is_file());
    assert_eq!(c.merge_child(&a.id).await.unwrap()[0].result, MergeResult::UpToDate);
    commit(&pw, "p2.txt", "more\n");
    let m = c.sync_parent(&a.id).await.unwrap();
    assert_eq!(m.iter().find(|x| x.repo == id1).unwrap().result, MergeResult::Merged);
    assert!(aw.join("p2.txt").is_file());
    assert!(c.merge_child(&s.id).await.unwrap().is_empty(), "a shared child has nothing to merge");
    assert_eq!(c.merge_child(&p.id).await.unwrap_err().id, "bad-request");

    // The agent bridge's family tools (the parent's agent).
    let (mux, mut rx) = agent(&server, &p.id).await;
    let (bad, v) = tool(&mux, &mut rx, 10, "meninx_list_related_sessions", serde_json::json!({})).await;
    assert!(!bad, "{v}");
    let mut kids: Vec<&str> = v["sessions"].as_array().unwrap().iter().map(|x| x["title"].as_str().unwrap()).collect();
    kids.sort();
    assert_eq!(kids, ["A", "S"]);
    // A running related session gets the message at once (the shared child's shell).
    let (bad, v) = tool(&mux, &mut rx, 11, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "echo hi"})).await;
    assert!(!bad && v["delivered"] == true, "{v}");
    let (bad, v) = tool(&mux, &mut rx, 12, "meninx_send_to_session", serde_json::json!({"session": g.id, "message": "x"})).await;
    assert!(bad && v.as_str().unwrap().contains("not a related session"), "{v}");
    let (bad, v) = tool(&mux, &mut rx, 13, "meninx_merge_child", serde_json::json!({"child": g.id})).await;
    assert!(bad && v.as_str().unwrap().contains("not a child"), "{v}");
    let (bad, v) = tool(&mux, &mut rx, 14, "meninx_merge_child", serde_json::json!({"child": a.id})).await;
    assert!(!bad, "{v}");
    // The child has its sync's merge commit since the last merge: merged again (a merge commit).
    assert_eq!(v["merges"][0]["result"], "merged");
    let (bad, v) = tool(&mux, &mut rx, 14, "meninx_merge_child", serde_json::json!({"child": a.id})).await;
    assert!(!bad && v["merges"][0]["result"] == "up to date", "{v}");
    let (bad, v) = tool(&mux, &mut rx, 15, "meninx_sync_from_parent", serde_json::json!({})).await;
    assert!(bad && v.as_str().unwrap().contains("no parent"), "{v}");
    let (bad, v) = tool(
        &mux,
        &mut rx,
        16,
        "meninx_create_child_session",
        serde_json::json!({"title": "B", "repos": ["r1"], "prompt": "echo first"}),
    )
    .await;
    assert!(!bad, "{v}");
    assert_eq!(v["repositories"].as_array().unwrap().len(), 1);
    let b_id = v["id"].as_str().unwrap().to_owned();
    let (bad, v) = tool(&mux, &mut rx, 17, "meninx_create_child_session", serde_json::json!({"repos": ["nope"]})).await;
    assert!(bad && v.as_str().unwrap().contains("no repository"), "{v}");
    // The first prompt is typed in once the child's shell runs (a shell has no activity).
    let ctx = server.authorize(server.user()).unwrap();
    let delivered = wait_until(Duration::from_secs(10), || {
        let mut seen = std::collections::HashMap::new();
        ctx.screen_tick(&mut seen);
        ctx.queued(&b_id) == 0
    })
    .await;
    assert!(delivered, "the child's first prompt was delivered");

    // The shared folder's write lease: the parent holds it; the shared child's edits inside
    // the folder are refused until it asks for the access (the parent's shell is not working).
    let edit_in = |root: &str| meninx_proto::AgentHookEvent::PreEdit {
        tool: "Write".into(),
        paths: vec![Path::new(root).join("x.txt").display().to_string()],
    };
    let writer = |id: &str| ctx.agent_hook(id, meninx_proto::AgentHookEvent::SessionStart { conversation: None, transcript: None });
    assert_eq!(writer(&p.id), None);
    assert_eq!(ctx.agent_hook(&p.id, edit_in(&p.root)), None, "the owner writes");
    let refused = ctx.agent_hook(&s.id, edit_in(&p.root)).expect("refused");
    assert!(refused.contains("meninx_request_write_access"), "{refused}");
    let outside = std::env::temp_dir().join("elsewhere.txt").display().to_string();
    let elsewhere = meninx_proto::AgentHookEvent::PreEdit {
        tool: "Write".into(),
        paths: vec![outside],
    };
    assert_eq!(ctx.agent_hook(&s.id, elsewhere), None, "edits outside the folder are not guarded");
    assert_eq!(ctx.agent_hook(&a.id, edit_in(&a.root)), None, "a separate child has its own folder");
    let is_writer = async |id: &str| c.sessions().await.unwrap().into_iter().find(|x| x.id == id).unwrap().writer;
    assert!(is_writer(&p.id).await && !is_writer(&s.id).await);
    let (mux_s, mut rx_s) = agent(&server, &s.id).await;
    // An edit hook means the parent's turn runs: it ends before the child asks.
    ctx.agent_hook(&p.id, meninx_proto::AgentHookEvent::Stopped);
    let (bad, v) = tool(&mux_s, &mut rx_s, 20, "meninx_request_write_access", serde_json::json!({})).await;
    assert!(!bad && v["result"].as_str().unwrap().starts_with("granted"), "{v}");
    assert_eq!(ctx.agent_hook(&s.id, edit_in(&p.root)), None);
    assert!(ctx.agent_hook(&p.id, edit_in(&p.root)).is_some(), "now the owner waits");
    assert!(is_writer(&s.id).await && !is_writer(&p.id).await);
    let (bad, v) = tool(&mux_s, &mut rx_s, 21, "meninx_release_write_access", serde_json::json!({})).await;
    assert!(!bad && v["result"].as_str().unwrap().starts_with("released"), "{v}");
    assert_eq!(ctx.agent_hook(&p.id, edit_in(&p.root)), None);
    // A busy holder keeps it.
    ctx.agent_hook(&p.id, meninx_proto::AgentHookEvent::Stopped);
    let (bad, _) = tool(&mux_s, &mut rx_s, 22, "meninx_request_write_access", serde_json::json!({})).await;
    assert!(!bad);
    ctx.agent_hook(&s.id, meninx_proto::AgentHookEvent::PromptSubmitted { prompt: None });
    let (bad, v) = tool(&mux, &mut rx, 23, "meninx_request_write_access", serde_json::json!({})).await;
    assert!(bad && v.as_str().unwrap().contains("is working"), "{v}");
    ctx.agent_hook(&s.id, meninx_proto::AgentHookEvent::Stopped);
    let (bad, _) = tool(&mux, &mut rx, 24, "meninx_request_write_access", serde_json::json!({})).await;
    assert!(!bad, "the parent takes it back once the child is idle");
    // A separate child's folder is not shared.
    let (mux_a, mut rx_a) = agent(&server, &a.id).await;
    let (bad, v) = tool(&mux_a, &mut rx_a, 25, "meninx_request_write_access", serde_json::json!({})).await;
    assert!(!bad && v["result"].as_str().unwrap().contains("not shared"), "{v}");

    // Children first, then the parent; a shared child's delete keeps the parent's folder.
    c.delete_session(&s.id, true, true).await.unwrap();
    assert!(pw.is_dir(), "the shared folder stays");
    for id in [&g.id, &a.id, &b_id] {
        c.delete_session(id, true, true).await.unwrap();
    }
    c.delete_session(&p.id, true, true).await.unwrap();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Grouping sessions under a new parent (`session.group`, `meninx_group_sessions`): top-level
/// sessions under a new root, the rules, the approval for other sessions, and a parent
/// inserted between a parent and one of its children.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn grouping() {
    use meninx_client::{ClientEvent, Notify};

    let dir = tmp_dir("family-group");
    let (r1, r2) = (dir.join("r1"), dir.join("r2"));
    init_repo(&r1);
    init_repo(&r2);
    let server = bridged(&dir.join("data"));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = c.register_repo(&r1.display().to_string()).await.unwrap().id;
    let id2 = c.register_repo(&r2.display().to_string()).await.unwrap().id;
    let top = async |title: &str, repos: Vec<String>| {
        let mut n = shell_session(repos, false);
        n.title = title.into();
        c.create_session(n).await.unwrap().0
    };
    let a = top("A", vec![id1.clone()]).await;
    let b = top("B", vec![id1.clone(), id2.clone()]).await;
    let aw = PathBuf::from(&a.repos[0].path);
    commit(&aw, "a.txt", "a\n");
    let find = async |id: &str| c.sessions().await.unwrap().into_iter().find(|x| x.id == id).unwrap();

    let new = |title: &str, repos: Vec<String>| {
        let mut n = shell_session(repos, false);
        n.title = title.into();
        n
    };
    // Sessions of every 작업 방식: an original-repo and a 지정 경로 one besides A and B.
    let mut on = new("O", vec![id2.clone()]);
    on.originals = std::mem::take(&mut on.repos);
    let o = c.create_session(on).await.unwrap().0;
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut dn = new("W", Vec::new());
    dn.work_paths = vec![meninx_proto::WorkPath::Dir(work.display().to_string())];
    let w = c.create_session(dn).await.unwrap().0;

    assert_eq!(c.group_sessions(Vec::new(), new("", Vec::new())).await.unwrap_err().id, "group-no-sessions");
    // The new parent is made as asked (here: a worktree of r1 only); the sessions only get it
    // as their parent, their worktrees and bases stay.
    let (g, failures, _) =
        c.group_sessions(vec![a.id.clone(), b.id.clone(), o.id.clone(), w.id.clone()], new("G", vec![id1.clone()])).await.unwrap();
    assert!(failures.is_empty());
    assert_eq!((g.title.as_str(), g.parent.as_deref(), g.shared), ("G", None, false));
    assert_eq!(g.mode, meninx_proto::SessionMode::Workspace);
    assert_eq!(g.repos.len(), 1);
    assert_eq!(g.repos[0].base, "main");
    let g1 = g.repos[0].clone();
    for (before, now) in [(&a, find(&a.id).await), (&b, find(&b.id).await), (&o, find(&o.id).await), (&w, find(&w.id).await)] {
        assert_eq!(now.parent.as_deref(), Some(g.id.as_str()), "{}", before.title);
        assert_eq!(now.repos, before.repos, "{}: nothing else changes", before.title);
    }
    // It merges a child's branch like any other.
    let m = c.merge_child(&a.id).await.unwrap();
    assert_eq!(m[0].result, MergeResult::Merged);
    assert!(PathBuf::from(&g1.path).join("a.txt").is_file());
    // An empty title: the sessions' titles joined; the parent may be an original-repo session.
    let solo = top("C", vec![id1.clone()]).await;
    let mut on = new("", vec![id2.clone()]);
    on.originals = std::mem::take(&mut on.repos);
    let (h, _, _) = c.group_sessions(vec![solo.id.clone()], on).await.unwrap();
    assert_eq!(h.title.as_str(), "C");
    assert_eq!(h.repos[0].kind, meninx_proto::TargetKind::Original);
    assert_eq!(find(&solo.id).await.parent.as_deref(), Some(h.id.as_str()));
    // Mixed parents are refused (before anything is made); a shared child cannot move.
    let before = c.sessions().await.unwrap().len();
    assert_eq!(
        c.group_sessions(vec![solo.id.clone(), a.id.clone()], new("", Vec::new())).await.unwrap_err().id,
        "group-parents-differ"
    );
    assert_eq!(c.sessions().await.unwrap().len(), before, "no session made");
    let (s, _) = c.create_child_session(&a.id, true, Vec::new(), "S", None, false, 80, 24).await.unwrap();
    assert_eq!(c.group_sessions(vec![s.id.clone()], new("", Vec::new())).await.unwrap_err().id, "group-shared-child");
    // A below G already has a child: one more level would be too deep.
    assert_eq!(c.group_sessions(vec![a.id.clone()], new("", Vec::new())).await.unwrap_err().id, "family-too-deep");

    // Between G and B: the new parent goes below G, B below it.
    let (mid, _, _) = c.group_sessions(vec![b.id.clone()], new("M", vec![id2.clone()])).await.unwrap();
    assert_eq!(mid.parent.as_deref(), Some(g.id.as_str()));
    assert_eq!(find(&b.id).await.parent.as_deref(), Some(mid.id.as_str()));
    let solo = top("C2", vec![id1.clone()]).await;

    // The bridge tool: the caller groups itself at once; other sessions need the user's yes.
    let answers = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::<Result<String, String>>::new()));
    let asked = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let mut events = c.events().unwrap();
    let (c2, answers2, asked2) = (c.clone(), answers.clone(), asked.clone());
    tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, tool, args, .. }) = e
                && tool == meninx_proto::APPROVAL_REQUEST
            {
                asked2.lock().unwrap().push(serde_json::from_str(&args).unwrap());
                let a = answers2.lock().unwrap().pop_front().unwrap_or(Err("no answer".into()));
                let _ = c2.agent_reply(request, a).await;
            }
        }
    });
    let d = top("D", vec![id1.clone()]).await;
    let (mux, mut rx) = agent(&server, &solo.id).await;
    let (bad, v) = tool(&mux, &mut rx, 10, "meninx_group_sessions", serde_json::json!({"sessions": ["nope"]})).await;
    assert!(bad && v.as_str().unwrap().contains("no session `nope`"), "{v}");
    answers.lock().unwrap().push_back(Err("refused".into()));
    let (bad, v) = tool(&mux, &mut rx, 11, "meninx_group_sessions", serde_json::json!({"sessions": [solo.id, "d"]})).await;
    assert!(bad && v.as_str().unwrap().contains("did not allow"), "{v}");
    assert_eq!(find(&d.id).await.parent, None, "nothing changed");
    {
        let a = asked.lock().unwrap();
        assert_eq!(a.len(), 1, "only the other session is asked");
        assert_eq!((a[0]["capability"].as_str(), a[0]["target"].as_str()), (Some("session.group"), Some(d.id.as_str())));
    }
    answers.lock().unwrap().push_back(Ok("once".into()));
    let (bad, v) = tool(&mux, &mut rx, 12, "meninx_group_sessions", serde_json::json!({"sessions": [solo.id, "D"], "title": "H"})).await;
    assert!(!bad, "{v}");
    assert_eq!((v["title"].as_str(), v["agent"].as_str()), (Some("H"), Some("shell")));
    let h = v["id"].as_str().unwrap().to_owned();
    assert_eq!(find(&solo.id).await.parent.as_deref(), Some(h.as_str()));
    assert_eq!(find(&d.id).await.parent.as_deref(), Some(h.as_str()));

    // `meninx_add_work_targets`: a worktree at once; an original repository is the user's
    // own checkout, so it is asked.
    let t = top("T", Vec::new()).await;
    let before = asked.lock().unwrap().len();
    let (mux, mut rx) = agent(&server, &t.id).await;
    let (bad, v) = tool(&mux, &mut rx, 20, "meninx_add_work_targets", serde_json::json!({"targets": [{"kind": "branch"}]})).await;
    assert!(bad && v.as_str().unwrap().contains("unknown target kind"), "{v}");
    let (bad, v) = tool(&mux, &mut rx, 21, "meninx_add_work_targets", serde_json::json!({"targets": [{"kind": "worktree", "repo": id2.clone()}]})).await;
    assert!(!bad, "{v}");
    assert_eq!(asked.lock().unwrap().len(), before, "a worktree is not asked");
    answers.lock().unwrap().push_back(Err("refused".into()));
    let original = serde_json::json!({"targets": [{"kind": "original", "repo": id1.clone()}]});
    let (bad, v) = tool(&mux, &mut rx, 22, "meninx_add_work_targets", original.clone()).await;
    assert!(bad && v.as_str().unwrap().contains("did not allow"), "{v}");
    assert_eq!(asked.lock().unwrap()[before]["capability"].as_str(), Some("session.targets"));
    answers.lock().unwrap().push_back(Ok("once".into()));
    let (bad, v) = tool(&mux, &mut rx, 23, "meninx_add_work_targets", original).await;
    assert!(!bad, "{v}");
    assert!(v["targets"].as_array().unwrap().iter().any(|x| x["kind"] == "original"), "{v}");
    let mut kinds = Vec::new();
    for _ in 0..100 {
        let now = find(&t.id).await;
        kinds = now.repos.iter().map(|r| r.kind).collect::<Vec<_>>();
        if !now.preparing && kinds.len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    use meninx_proto::TargetKind as K;
    assert_eq!(kinds, [K::Worktree, K::Original]);

    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Mixed work targets (`docs/work-targets.md`): a session with no target at all and one with
/// a worktree, an original repository and a folder are both parents: shared and separate
/// children, and a group's new parent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mixed_and_empty_parents() {
    let dir = tmp_dir("family-mixed");
    let (r1, r2) = (dir.join("r1"), dir.join("r2"));
    init_repo(&r1);
    init_repo(&r2);
    let server = bridged(&dir.join("data"));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = c.register_repo(&r1.display().to_string()).await.unwrap().id;
    let id2 = c.register_repo(&r2.display().to_string()).await.unwrap().id;
    let none = |title: &str| {
        let mut n = shell_session(Vec::new(), false);
        n.title = title.into();
        n
    };
    // No target: its session folder is its one browsable folder.
    let (p, _) = c.create_session(none("P")).await.unwrap();
    assert_eq!(p.mode, meninx_proto::SessionMode::Workspace);
    assert!(p.folder_only && p.remote.is_none());
    assert_eq!(p.repos.len(), 1);
    assert_eq!(p.repos[0].kind, meninx_proto::TargetKind::SessionFolder);
    assert!(meninx_core::repo::same_path(std::path::Path::new(&p.repos[0].path), std::path::Path::new(&p.root)));
    let (sh, _) = c.create_child_session(&p.id, true, Vec::new(), "S", None, false, 80, 24).await.unwrap();
    assert!(sh.shared && sh.folder_only && sh.root == p.root);
    let (sep, _) = c.create_child_session(&p.id, false, Vec::new(), "C", None, false, 80, 24).await.unwrap();
    assert!(!sep.shared && sep.folder_only && sep.root != p.root);
    assert_eq!(sep.parent.as_deref(), Some(p.id.as_str()));
    let err = c.create_child_session(&p.id, false, vec![id1.clone()], "X", None, false, 80, 24).await.unwrap_err();
    assert_eq!(err.id, "repo-not-in-parent");

    // A worktree, an original repository and a folder: every kind listed with its kind.
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut m = shell_session(vec![id1.clone()], false);
    m.originals = vec![id2.clone()];
    m.work_paths = vec![meninx_proto::WorkPath::Dir(work.display().to_string())];
    let (m, failures) = c.create_session(m).await.unwrap();
    assert!(failures.is_empty() && !m.folder_only);
    let kinds: Vec<_> = m.repos.iter().map(|r| r.kind).collect();
    use meninx_proto::TargetKind as K;
    assert_eq!(kinds, [K::Worktree, K::Original, K::Dir]);
    // A repo cannot be both.
    let mut both = shell_session(vec![id1.clone()], false);
    both.originals = vec![id1.clone()];
    assert_eq!(c.create_session(both).await.unwrap_err().id, "repo-already-attached");
    // Its separate child branches the worktree and keeps the original and the folder.
    let (mc, f) = c.create_child_session(&m.id, false, Vec::new(), "MC", None, false, 80, 24).await.unwrap();
    assert!(f.is_empty());
    assert_eq!(mc.repos.iter().map(|r| r.kind).collect::<Vec<_>>(), kinds);
    assert_ne!(mc.repos[0].path, m.repos[0].path);
    assert_eq!(mc.repos[1].path, m.repos[1].path);
    let err = c.create_child_session(&m.id, false, vec![id2.clone()], "X", None, false, 80, 24).await.unwrap_err();
    assert_eq!(err.id, "repo-not-in-parent", "an original repository is not branched");

    // Targets added later (session settings, `meninx_add_work_targets`): the session with none
    // gets an original repository and a folder; its shared child follows; nothing doubles.
    let dir_path = meninx_proto::WorkPath::Dir(work.display().to_string());
    let p2 = c.add_targets(&p.id, vec![id2.clone()], vec![dir_path.clone()]).await.unwrap();
    assert!(!p2.folder_only);
    assert_eq!(p2.repos.iter().map(|r| r.kind).collect::<Vec<_>>(), [K::Original, K::Dir]);
    let again = c.add_targets(&p.id, vec![id2.clone()], vec![dir_path]).await.unwrap();
    assert_eq!(again.repos.len(), 2);
    let all = c.sessions().await.unwrap();
    let shared = all.iter().find(|x| x.id == sh.id).unwrap();
    assert_eq!(shared.repos.iter().map(|r| r.kind).collect::<Vec<_>>(), [K::Original, K::Dir]);
    let err = c.add_targets(&m.id, vec![id1.clone()], Vec::new()).await.unwrap_err();
    assert_eq!(err.id, "repo-already-attached", "a worktree repo is not also an original");
    let err = c.attach_repo(&p.id, &id2).await.unwrap_err();
    assert_eq!(err.id, "repo-already-attached", "an original repo is not also a worktree");
    let err = c.add_targets(&sh.id, vec![id2.clone()], Vec::new()).await.unwrap_err();
    assert_eq!(err.id, "shared-child-repos");

    // A group's new parent can have no target.
    let (w, _) = c.create_session(shell_session(vec![id1], false)).await.unwrap();
    let (g, _, _) = c.group_sessions(vec![w.id.clone(), m.id.clone()], none("G")).await.unwrap();
    assert!(g.folder_only);
    let all = c.sessions().await.unwrap();
    for id in [&w.id, &m.id] {
        assert_eq!(all.iter().find(|x| &x.id == id).unwrap().parent.as_deref(), Some(g.id.as_str()));
    }
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `meninx_send_to_session` modes, `meninx_sent_messages`, `meninx_read_session` and the approvals
/// (`docs/approvals.md`) of `steer` / `interrupt`, answered by an app.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn send_modes_and_approvals() {
    use meninx_client::{ClientEvent, Notify};
    use meninx_proto::AgentHookEvent;

    let dir = tmp_dir("family-send");
    let r1 = dir.join("r1");
    init_repo(&r1);
    let server = bridged(&dir.join("data"));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = c.register_repo(&r1.display().to_string()).await.unwrap().id;
    let (p, _) = c.create_session(shell_session(vec![id1.clone()], true)).await.unwrap();
    let (s, _) = c.create_child_session(&p.id, true, Vec::new(), "S", None, true, 80, 24).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let (mux, mut rx) = agent(&server, &p.id).await;

    // The app answers approval questions from a script of answers; it counts them.
    let answers = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::<Result<String, String>>::new()));
    let asked = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let ended = Arc::new(std::sync::Mutex::new(Vec::<(u64, bool)>::new()));
    let mut events = c.events().unwrap();
    let (c2, answers2, asked2, ended2) = (c.clone(), answers.clone(), asked.clone(), ended.clone());
    tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequestEnded { request, timed_out }) = &e {
                ended2.lock().unwrap().push((*request, *timed_out));
            }
            if let ClientEvent::Notify(Notify::AgentRequest { request, tool, args, .. }) = e
                && tool == meninx_proto::APPROVAL_REQUEST
            {
                asked2.lock().unwrap().push(serde_json::from_str(&args).unwrap());
                let a = answers2.lock().unwrap().pop_front().unwrap_or(Err("no answer".into()));
                let _ = c2.agent_reply(request, a).await;
            }
        }
    });
    let busy = |id: &str| ctx.agent_hook(id, AgentHookEvent::PromptSubmitted { prompt: None });
    let idle = |id: &str| ctx.agent_hook(id, AgentHookEvent::Stopped);

    // Reading: a shell keeps no conversation; only related sessions.
    let (bad, v) = tool(&mux, &mut rx, 10, "meninx_read_session", serde_json::json!({"session": s.id})).await;
    assert!(bad && v.as_str().unwrap().contains("no recorded conversation"), "{v}");
    let (bad, v) = tool(&mux, &mut rx, 11, "meninx_read_session", serde_json::json!({"session": p.id})).await;
    assert!(bad && v.as_str().unwrap().contains("not a related session"), "{v}");

    // Queue while busy: waiting, listed, cancelled.
    busy(&s.id);
    let (bad, v) = tool(&mux, &mut rx, 12, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "echo q"})).await;
    assert!(!bad && v["delivered"] == false, "{v}");
    let mid = v["message_id"].as_u64().unwrap();
    let (_, v) = tool(&mux, &mut rx, 13, "meninx_sent_messages", serde_json::json!({})).await;
    assert_eq!(v["waiting"][0]["id"].as_u64(), Some(mid), "{v}");
    assert_eq!(v["waiting"][0]["to_title"], "S");
    let (bad, _) = tool(&mux, &mut rx, 14, "meninx_sent_messages", serde_json::json!({"action": "cancel", "id": mid})).await;
    assert!(!bad);
    assert_eq!(ctx.queued(&s.id), 0);
    let (bad, _) = tool(&mux, &mut rx, 15, "meninx_sent_messages", serde_json::json!({"action": "cancel", "id": mid})).await;
    assert!(bad, "already gone");
    let (bad, v) = tool(&mux, &mut rx, 16, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "x", "mode": "shout"})).await;
    assert!(bad && v.as_str().unwrap().contains("unknown mode"), "{v}");

    // Steer while busy: asked; refused -> nothing done.
    answers.lock().unwrap().push_back(Err("refused".into()));
    let (bad, v) = tool(&mux, &mut rx, 17, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "now", "mode": "steer"})).await;
    assert!(bad && v.as_str().unwrap().contains("did not allow"), "{v}");
    {
        let a = asked.lock().unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!((a[0]["capability"].as_str(), a[0]["target"].as_str()), (Some("session.steer"), Some(s.id.as_str())));
        assert_eq!((a[0]["requester_title"].as_str(), a[0]["target_title"].as_str(), a[0]["detail"].as_str()), (Some("P"), Some("S"), Some("now")));
    }
    // The apps were told the question is over (not timed out).
    for _ in 0..100 {
        if !ended.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(ended.lock().unwrap().iter().any(|&(_, t)| !t));
    assert_eq!(ctx.queued(&s.id), 0);
    // Allowed for the session: kept; a shell cannot take messages during a turn, though.
    answers.lock().unwrap().push_back(Ok("session".into()));
    let (bad, v) = tool(&mux, &mut rx, 18, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "now", "mode": "steer"})).await;
    assert!(bad && v.as_str().unwrap().contains("cannot take messages"), "{v}");
    let (bad, _) = tool(&mux, &mut rx, 19, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "now", "mode": "steer"})).await;
    assert!(bad);
    assert_eq!(asked.lock().unwrap().len(), 2, "the kept grant answers the third call");
    let list = c.approval_list().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].capability.as_str(), list[0].requester_title.as_str(), list[0].target_title.as_str(), list[0].always), ("session.steer", "P", "S", false));
    // Interrupt: its own capability; a shell has no interrupt keys.
    answers.lock().unwrap().push_back(Ok("always".into()));
    let (bad, v) = tool(&mux, &mut rx, 20, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "stop", "mode": "interrupt"})).await;
    assert!(bad && v.as_str().unwrap().contains("cannot interrupt"), "{v}");
    assert_eq!(c.approval_list().await.unwrap().len(), 2);
    assert!(std::fs::read_to_string(dir.join("data").join("approvals.json")).unwrap().contains("session.interrupt"));

    // How long questions wait: 5 minutes unless changed; kept with the grants.
    assert_eq!(c.approval_wait().await.unwrap(), Some(300));
    c.approval_set_wait(None).await.unwrap();
    assert_eq!(c.approval_wait().await.unwrap(), None);
    c.approval_set_wait(Some(5)).await.unwrap();
    assert_eq!(c.approval_wait().await.unwrap(), Some(30), "at least 30 s");
    c.approval_set_wait(Some(3600)).await.unwrap();
    assert!(std::fs::read_to_string(dir.join("data").join("approvals.json")).unwrap().contains("\"wait_secs\": 3600"));

    // Revoke.
    let steer = c.approval_list().await.unwrap().into_iter().find(|g| g.capability == "session.steer").unwrap();
    c.approval_revoke(&steer.id).await.unwrap();
    assert_eq!(c.approval_revoke(&steer.id).await.unwrap_err().id, "approval-not-found");

    // Not in a turn: steer acts like queue, nothing is asked.
    idle(&s.id);
    let n = asked.lock().unwrap().len();
    let (bad, v) = tool(&mux, &mut rx, 21, "meninx_send_to_session", serde_json::json!({"session": s.id, "message": "echo idle", "mode": "steer"})).await;
    assert!(!bad && v["delivered"] == true, "{v}");
    assert_eq!(asked.lock().unwrap().len(), n);

    // A stopped session is woken by a message, whatever its relation (here: the child's
    // parent, stopped by the user): started again, the message queued for it.
    c.stop_session(&p.id).await.unwrap();
    let (smux, mut srx) = agent(&server, &s.id).await;
    let (bad, v) = tool(&smux, &mut srx, 30, "meninx_send_to_session", serde_json::json!({"session": p.id, "message": "echo woken"})).await;
    assert!(!bad && v["woken"] == true, "{v}");
    assert!(v["note"].as_str().unwrap().starts_with("woken"), "{v}");
    let now = c.sessions().await.unwrap().into_iter().find(|x| x.id == p.id).unwrap();
    assert_eq!(now.state, meninx_client::SessionState::Running);
    // A running one is not woken again.
    let (bad, v) = tool(&smux, &mut srx, 31, "meninx_send_to_session", serde_json::json!({"session": p.id, "message": "echo again"})).await;
    assert!(!bad && v["woken"] == false, "{v}");
    drop(smux);

    // A deleted session takes the grants on it along.
    c.delete_session(&s.id, true, true).await.unwrap();
    assert!(c.approval_list().await.unwrap().is_empty());
    assert!(!std::fs::read_to_string(dir.join("data").join("approvals.json")).unwrap().contains("session.interrupt"));
    c.delete_session(&p.id, true, true).await.unwrap();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `meninx_wait_session`: arguments, a shell nobody can read, a turn that ends during the wait
/// (done only after it held), a time limit, a stopped session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wait_for_children() {
    use meninx_proto::AgentHookEvent;

    let dir = tmp_dir("family-wait");
    let r1 = dir.join("r1");
    init_repo(&r1);
    let server = bridged(&dir.join("data"));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = c.register_repo(&r1.display().to_string()).await.unwrap().id;
    let (p, _) = c.create_session(shell_session(vec![id1.clone()], true)).await.unwrap();
    let (s, _) = c.create_child_session(&p.id, true, Vec::new(), "S", None, true, 80, 24).await.unwrap();
    let (other, _) = c.create_session(shell_session(vec![id1.clone()], false)).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let (mux, mut rx) = agent(&server, &p.id).await;

    let (bad, v) = tool(&mux, &mut rx, 10, "meninx_wait_session", serde_json::json!({"sessions": []})).await;
    assert!(bad && v.as_str().unwrap().contains("required"), "{v}");
    let (bad, v) = tool(&mux, &mut rx, 11, "meninx_wait_session", serde_json::json!({"sessions": [other.id]})).await;
    assert!(bad && v.as_str().unwrap().contains("not a related session"), "{v}");
    let (bad, v) = tool(&mux, &mut rx, 12, "meninx_wait_session", serde_json::json!({"sessions": [s.id], "mode": "some"})).await;
    assert!(bad && v.as_str().unwrap().contains("unknown mode"), "{v}");

    // A shell reports nothing: done at once, as unreadable.
    let (bad, v) = tool(&mux, &mut rx, 13, "meninx_wait_session", serde_json::json!({"sessions": [s.id]})).await;
    assert!(!bad && v["done"] == true, "{v}");
    assert_eq!(v["sessions"][0]["state"], "unreadable", "{v}");

    // Working: the time limit ends the wait.
    ctx.agent_hook(&s.id, AgentHookEvent::PromptSubmitted { prompt: None });
    let (bad, v) = tool(&mux, &mut rx, 14, "meninx_wait_session", serde_json::json!({"sessions": [s.id], "timeout": 1})).await;
    assert!(!bad && v["timed_out"] == true && v["done"] == false, "{v}");
    assert_eq!(v["sessions"][0]["state"], "working", "{v}");

    // The turn ends during the wait: done once idle held for a while.
    let (ctx2, sid) = (ctx.clone(), s.id.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        ctx2.agent_hook(&sid, AgentHookEvent::Stopped);
    });
    let started = std::time::Instant::now();
    let (bad, v) = tool(&mux, &mut rx, 15, "meninx_wait_session", serde_json::json!({"sessions": [s.id], "timeout": 30})).await;
    assert!(!bad && v["done"] == true && v["timed_out"] == false, "{v}");
    assert_eq!(v["sessions"][0]["state"], "idle", "{v}");
    assert!(started.elapsed() >= Duration::from_secs(2), "idle must hold before it counts");
    assert!(started.elapsed() < Duration::from_secs(10));

    // The child's report ends the wait at once and comes in its result, only there: taken out
    // of the parent's queue (the parent is in its turn, so it was queued), never typed in.
    let (smux, mut srx) = agent(&server, &s.id).await;
    ctx.agent_hook(&p.id, AgentHookEvent::PromptSubmitted { prompt: None });
    ctx.agent_hook(&s.id, AgentHookEvent::PromptSubmitted { prompt: None });
    let (mux2, sid) = (smux.clone(), p.id.clone());
    let report = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let req = Request::AgentCall {
            tool: "meninx_send_to_session".into(),
            args: serde_json::json!({"session": sid, "message": "done: abc123"}).to_string(),
        };
        mux2.send_rpc(&RpcMessage::Request { id: 40, req }.encode()).unwrap();
    });
    let started = std::time::Instant::now();
    let (bad, v) = tool(&mux, &mut rx, 17, "meninx_wait_session", serde_json::json!({"sessions": [s.id], "timeout": 30})).await;
    report.await.unwrap();
    assert!(!bad && v["done"] == false && v["timed_out"] == false, "{v}");
    assert!(started.elapsed() < Duration::from_secs(2), "a report needs no settle time");
    assert_eq!(v["sessions"][0]["state"], "working", "{v}");
    assert_eq!(v["messages"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["messages"][0]["from"], s.id.as_str(), "{v}");
    assert_eq!((v["messages"][0]["from_title"].as_str(), v["messages"][0]["text"].as_str()), (Some("S"), Some("done: abc123")), "{v}");
    assert_eq!(ctx.queued(&p.id), 0, "handed over: not typed in later");

    // A report sent before the wait began: returned at once.
    let (bad, v) = tool(&smux, &mut srx, 41, "meninx_send_to_session", serde_json::json!({"session": p.id, "message": "early"})).await;
    assert!(!bad && v["delivered"] == false, "{v}");
    let (bad, v) = tool(&mux, &mut rx, 18, "meninx_wait_session", serde_json::json!({"sessions": [s.id], "timeout": 30})).await;
    assert!(!bad && v["messages"][0]["text"] == "early", "{v}");
    assert_eq!(ctx.queued(&p.id), 0);
    // A wait with nothing to report keeps an empty list.
    let (_, v) = tool(&mux, &mut rx, 19, "meninx_wait_session", serde_json::json!({"sessions": [s.id], "timeout": 1})).await;
    assert!(v["timed_out"] == true && v["messages"].as_array().unwrap().is_empty(), "{v}");

    // A bridge that runs its calls side by side (the agent's CLI moved the wait to the
    // background and calls on): the wait runs on while the next call is answered, and a
    // cancel stops the one wait it names.
    let (cmux, mut crx) = agent_as(&server, &p.id, true).await;
    let wait = |id: u64| {
        let req = Request::AgentCall {
            tool: "meninx_wait_session".into(),
            args: serde_json::json!({"sessions": [s.id], "timeout": 30}).to_string(),
        };
        cmux.send_rpc(&RpcMessage::Request { id, req }.encode()).unwrap();
    };
    wait(30);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = std::time::Instant::now();
    let (bad, v) = tool(&cmux, &mut crx, 31, "meninx_session", serde_json::json!({})).await;
    assert!(!bad && v["id"] == p.id.as_str(), "{v}");
    assert!(started.elapsed() < Duration::from_secs(2), "not held back by the wait");
    wait(32);
    tokio::time::sleep(Duration::from_millis(300)).await;
    cmux.send_rpc(&RpcMessage::Request { id: 33, req: Request::AgentCancelCall { call: 30 } }.encode()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (bad, _) = tool(&smux, &mut srx, 43, "meninx_send_to_session", serde_json::json!({"session": p.id, "message": "side"})).await;
    assert!(!bad);
    let v = loop {
        let m = tokio::time::timeout(Duration::from_secs(10), crx.recv()).await.expect("the other wait runs on").unwrap();
        match RpcMessage::decode(&m).unwrap() {
            RpcMessage::Response { id: 32, result } => {
                let Ok(Response::AgentResult(r)) = result else { panic!("{result:?}") };
                break serde_json::from_str::<serde_json::Value>(&r.text).unwrap();
            }
            RpcMessage::Response { id, .. } => assert_ne!(id, 30, "a cancelled wait answers nothing"),
            _ => {}
        }
    };
    assert_eq!(v["messages"][0]["text"], "side", "{v}");
    assert_eq!(ctx.queued(&p.id), 0);
    drop(cmux);

    // A cancelled wait (the user stopped it) takes nothing: the report stays queued for the
    // parent and is typed in when its turn ends.
    let req = Request::AgentCall {
        tool: "meninx_wait_session".into(),
        args: serde_json::json!({"sessions": [s.id], "timeout": 30}).to_string(),
    };
    mux.send_rpc(&RpcMessage::Request { id: 20, req }.encode()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    mux.send_rpc(&RpcMessage::Request { id: 21, req: Request::AgentCancel }.encode()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (bad, _) = tool(&smux, &mut srx, 42, "meninx_send_to_session", serde_json::json!({"session": p.id, "message": "late"})).await;
    assert!(!bad);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(ctx.queued(&p.id), 1, "the stopped wait must not take it");
    // No answer came for the cancelled call.
    while let Ok(Some(m)) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
        if let Ok(RpcMessage::Response { id, .. }) = RpcMessage::decode(&m) {
            assert_ne!(id, 20, "a cancelled wait answers nothing");
        }
    }
    drop(smux);

    // Stopped: done at once.
    ctx.agent_hook(&s.id, AgentHookEvent::PromptSubmitted { prompt: None });
    c.stop_session(&s.id).await.unwrap();
    let (bad, v) = tool(&mux, &mut rx, 16, "meninx_wait_session", serde_json::json!({"sessions": [s.id, s.id]})).await;
    assert!(!bad && v["done"] == true, "{v}");
    assert_eq!(v["sessions"].as_array().unwrap().len(), 1, "ids are taken once");
    assert_eq!(v["sessions"][0]["state"], "not_running", "{v}");

    c.delete_session(&s.id, true, true).await.unwrap();
    c.delete_session(&p.id, true, true).await.unwrap();
    c.delete_session(&other.id, true, true).await.unwrap();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A child with another agent than its parent's: through the app's request and the bridge tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn child_with_another_agent() {
    let dir = tmp_dir("family-agent");
    let r1 = dir.join("r1");
    init_repo(&r1);
    let server = bridged(&dir.join("data"));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = c.register_repo(&r1.display().to_string()).await.unwrap().id;
    let (p, _) = c.create_session(shell_session(vec![id1.clone()], false)).await.unwrap();
    let review = c.create_configuration("Review").await.unwrap();
    assert_ne!(review.slug, p.configuration);

    // `None`: the parent's agent.
    let (same, _) = c.create_child_session(&p.id, true, Vec::new(), "same", None, false, 80, 24).await.unwrap();
    assert_eq!((same.provider.as_str(), same.configuration.as_str()), ("shell", p.configuration.as_str()));
    // Another configuration.
    let other = meninx_client::ChildAgent {
        provider: "shell".into(),
        account: None,
        configuration: review.slug.clone(),
    };
    let (o, _) = c.create_child_session(&p.id, true, Vec::new(), "other", Some(other), false, 80, 24).await.unwrap();
    assert_eq!(o.configuration, review.slug);
    // Unknown agents and configurations are refused.
    let bad = |provider: &str, configuration: &str| meninx_client::ChildAgent {
        provider: provider.into(),
        account: None,
        configuration: configuration.into(),
    };
    let e = c.create_child_session(&p.id, true, Vec::new(), "", Some(bad("nope", "default")), false, 80, 24).await.unwrap_err();
    assert_eq!(e.id, "provider-not-found");
    let e = c.create_child_session(&p.id, true, Vec::new(), "", Some(bad("shell", "nope")), false, 80, 24).await.unwrap_err();
    assert_ne!(e.id, "", "{e:?}");

    // The bridge tool: `agent` / `profile` by id or name.
    let (mux, mut rx) = agent(&server, &p.id).await;
    let (bad_call, v) = tool(&mux, &mut rx, 10, "meninx_create_child_session", serde_json::json!({"shared": true, "profile": "review"})).await;
    assert!(!bad_call, "{v}");
    assert_eq!((v["agent"].as_str(), v["profile"].as_str()), (Some("shell"), Some(review.slug.as_str())));
    let (bad_call, v) = tool(&mux, &mut rx, 11, "meninx_create_child_session", serde_json::json!({"shared": true, "agent": "nope"})).await;
    assert!(bad_call && v.as_str().unwrap().contains("no agent"), "{v}");
    let (bad_call, v) = tool(&mux, &mut rx, 12, "meninx_create_child_session", serde_json::json!({"shared": true, "profile": "nope"})).await;
    assert!(bad_call && v.as_str().unwrap().contains("no profile"), "{v}");

    for s in c.sessions().await.unwrap().iter().filter(|s| s.parent.as_deref() == Some(p.id.as_str())) {
        c.delete_session(&s.id, true, true).await.unwrap();
    }
    c.delete_session(&p.id, true, true).await.unwrap();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Session handoff (`docs/session-handoff.md`) with shell sessions: the refusals, a child's
/// message held while the conversation is replaced, cancelling, and a `Previous` handoff whose
/// document the test writes in the old agent's place. The session keeps its id and children.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handoff() {
    use meninx_client::{HandoffMethod, HandoffPhase};
    let dir = tmp_dir("family-handoff");
    let r1 = dir.join("r1");
    init_repo(&r1);
    let data = dir.join("data");
    let server = bridged_quiet_shell(&data);
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = c.register_repo(&r1.display().to_string()).await.unwrap().id;
    let (p, _) = c.create_session(shell_session(vec![id1.clone()], true)).await.unwrap();
    let (a, _) = c.create_child_session(&p.id, false, Vec::new(), "A", None, false, 80, 24).await.unwrap();

    // A shell records no conversation: nothing to summarize (`Auto` would ask the running
    // agent itself).
    for m in [HandoffMethod::Summarize, HandoffMethod::Transcript] {
        assert_eq!(c.session_handoff(&p.id, m, None).await.unwrap_err().id, "handoff-no-conversation", "{m:?}");
    }
    let bad = meninx_client::ChildAgent {
        provider: "nope".into(),
        account: None,
        configuration: "default".into(),
    };
    assert_eq!(
        c.session_handoff(&p.id, HandoffMethod::Previous, Some(bad)).await.unwrap_err().id,
        "provider-not-found"
    );
    assert_eq!(c.session_handoff_cancel(&p.id).await.unwrap_err().id, "handoff-none");

    // The running agent is asked to write the document.
    let info = c.session_handoff(&p.id, HandoffMethod::Previous, None).await.unwrap();
    assert_eq!(info.handoff.map(|h| h.method), Some(HandoffMethod::Previous));
    assert_eq!(c.session_handoff(&p.id, HandoffMethod::Previous, None).await.unwrap_err().id, "handoff-busy");
    c.session_handoff_cancel(&p.id).await.unwrap();
    let now = c.sessions().await.unwrap().into_iter().find(|s| s.id == p.id).unwrap();
    assert!(now.handoff.is_none());

    // Again, through to the new conversation.
    let t0 = meninx_core::now_unix();
    c.session_handoff(&p.id, HandoffMethod::Previous, None).await.unwrap();
    let t1 = meninx_core::now_unix();
    // A child's message waits for the new conversation.
    let (mux, mut rx) = agent(&server, &a.id).await;
    let (bad_call, v) = tool(&mux, &mut rx, 10, "meninx_send_to_session", serde_json::json!({"session": p.id, "message": "echo done"})).await;
    assert!(!bad_call && v["delivered"] == false, "{v}");
    assert!(v["note"].as_str().unwrap().contains("handed off"), "{v}");
    let phase = || async {
        c.sessions().await.unwrap().into_iter().find(|s| s.id == p.id).unwrap().handoff.map(|h| h.phase)
    };
    let mut waited = 0;
    while phase().await != Some(HandoffPhase::Writing) {
        assert!(waited < 100, "the request was not typed in");
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += 1;
    }
    let hdir = data.join("sessions").join(&p.id).join("handoff");
    for at in t0..=t1 {
        std::fs::write(hdir.join(format!("{at}-handoff.md")), "# Handoff\n").unwrap();
    }
    let mut waited = 0;
    while phase().await.is_some() {
        assert!(waited < 300, "the handoff did not finish");
        tokio::time::sleep(Duration::from_millis(100)).await;
        waited += 1;
    }
    let all = c.sessions().await.unwrap();
    let now = all.iter().find(|s| s.id == p.id).unwrap();
    assert_eq!(now.state, meninx_client::SessionState::Running);
    assert_eq!(all.iter().find(|s| s.id == a.id).unwrap().parent.as_deref(), Some(p.id.as_str()));
    let store = meninx_core::SessionStore::open(&Paths::new(&data)).unwrap();
    let stored = store.get(&meninx_core::SessionId::parse(&p.id).unwrap()).unwrap();
    assert_eq!(stored.previous_conversations.len(), 1);
    assert_eq!(stored.previous_conversations[0].provider, "shell");

    drop((mux, rx));
    c.delete_session(&a.id, true, true).await.unwrap();
    c.delete_session(&p.id, true, true).await.unwrap();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}
