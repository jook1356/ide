//! Folders entered through a command prefix, end to end through `meninx_client::Client`
//! (`docs/via.md` "Explorer"): a root added to a session's explorer with the local runner
//! (`wsl -e` on Windows, `env` elsewhere; `MENINX_VIA_TEST_PREFIX` picks another; skipped when
//! none starts a POSIX `sh`), its file requests with versions, the saved 들어가기, detection and
//! a 원격(SSH) session made with 들어가기. Run with `MENINX_TEST_TMP=<dir outside any git
//! repository>`.

mod common;

use std::time::Duration;

use common::*;
use meninx_client::{Client, ClientOptions, EntryKind, NewSession, ViaEntry, ViaRunner, WorkPath};
use meninx_core::Paths;
use meninx_server::{Server, ServerConfig};

fn opts() -> ClientOptions {
    ClientOptions {
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(500),
        ..ClientOptions::default()
    }
}

/// A local prefix behind which a POSIX `sh` runs, and a scratch folder there.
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

fn sh(prefix: &str, script: &str) -> String {
    let mut words = prefix.split(' ');
    let out = std::process::Command::new(words.next().unwrap())
        .args(words)
        .args(["sh", "-c", script])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn new_session(work_path: Option<WorkPath>, repos: Vec<String>) -> NewSession {
    NewSession {
        provider: "shell".into(),
        account: None,
        configuration: "default".into(),
        repos,
        original: false,
        work_path,
        refresh_base: false,
        background: false,
        bases: Default::default(),
        title: "via".into(),
        start: false,
        cols: 80,
        rows: 24,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entered_folder_is_a_root_of_the_explorer() {
    let Some(prefix) = local_prefix() else { return };
    let dir = tmp_dir("via");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = Server::new(ServerConfig::for_paths(Paths::new(&data)));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let r = c.register_repo(&repo.display().to_string()).await.unwrap();
    let (s, _) = c.create_session(new_session(None, vec![r.id.clone()])).await.unwrap();
    assert!(s.via_roots.is_empty());

    let root = format!("/tmp/meninx-via-e2e-{}", std::process::id());
    sh(&prefix, &format!("rm -rf {root} && mkdir -p {root}/sub/.git && printf 'one\\n' > {root}/a.txt && printf x > {root}/sub/.git/HEAD"));

    // What cannot be entered: an invalid prefix, a prefix that does not run, a missing folder,
    // a file.
    let add = |p: &str, path: &str| {
        let (c, sid, p, path) = (c.clone(), s.id.clone(), p.to_owned(), path.to_owned());
        async move { c.via_root_add(&sid, ViaRunner::Local, &p, &path, None, false).await }
    };
    assert_eq!(add("wsl -e; rm -rf /", &root).await.unwrap_err().id, "via-invalid");
    assert_eq!(add("meninx-no-such-program -x", &root).await.unwrap_err().id, "via-failed");
    assert_eq!(add(&prefix, &format!("{root}/missing")).await.unwrap_err().id, "fs-not-found");
    assert_eq!(add(&prefix, &format!("{root}/a.txt")).await.unwrap_err().id, "fs-io");
    assert_eq!(add(&prefix, "relative").await.unwrap_err().id, "path-invalid");
    assert!(c.sessions().await.unwrap()[0].via_roots.is_empty());

    // Entered (and saved in the server's 들어가기): a root beside the session's repo.
    let v = c
        .via_root_add(&s.id, ViaRunner::Local, &format!(" {prefix} "), &format!("{root}/"), Some("상자"), true)
        .await
        .unwrap();
    assert_eq!((v.name.as_str(), v.path.as_str(), v.prefix.as_str()), ("상자", root.as_str(), prefix.as_str()));
    assert_eq!(v.runner, ViaRunner::Local);
    assert_eq!(v.key.len(), 8);
    let info = c.sessions().await.unwrap().remove(0);
    assert_eq!(info.via_roots, std::slice::from_ref(&v));
    assert_eq!(info.repos.len(), 1, "the session's own repos are as before");
    // The same again: the same root, not a second one.
    let again = c.via_root_add(&s.id, ViaRunner::Local, &prefix, &root, None, false).await.unwrap();
    assert_eq!(again.key, v.key);
    assert_eq!(c.sessions().await.unwrap()[0].via_roots.len(), 1);
    assert_eq!(
        c.via_entries().await.unwrap(),
        [ViaEntry {
            name: "상자".into(),
            runner: ViaRunner::Local,
            prefix: prefix.clone(),
            path: root.clone(),
        }]
    );

    // The explorer's file requests, by the root's key.
    let k = v.key.as_str();
    let names = |l: Vec<meninx_client::FsEntry>| l.into_iter().map(|e| (e.name, e.kind)).collect::<Vec<_>>();
    assert_eq!(
        names(c.fs_list_plain(&s.id, k, "", true).await.unwrap()),
        [("sub".to_owned(), EntryKind::Dir), ("a.txt".to_owned(), EntryKind::File)]
    );
    assert!(c.fs_list_plain(&s.id, k, "sub", true).await.unwrap().is_empty(), ".git is not listed");
    let e = c.fs_list_plain(&s.id, k, "nope", true).await.unwrap_err();
    assert_eq!((e.id.as_str(), e.get("path")), ("fs-not-found", Some("nope")));
    assert_eq!(c.fs_list_plain(&s.id, k, "../etc", true).await.unwrap_err().id, "path-denied");
    let st = c.fs_stat(&s.id, k, "a.txt").await.unwrap();
    assert_eq!((st.path.as_str(), st.kind, st.size), ("a.txt", EntryKind::File, 4));
    let f = c.fs_read(&s.id, k, "a.txt", 0).await.unwrap();
    assert_eq!((f.text.as_str(), f.path.as_str(), f.binary, f.truncated), ("one\n", "a.txt", false, false));

    // Saving: the version it was read at; a file changed behind our back is a conflict.
    let v2 = c.fs_write(&s.id, k, "a.txt", "둘 two\n", Some(&f.version), None).await.unwrap();
    assert_ne!(v2, f.version);
    sh(&prefix, &format!("printf 'elsewhere\\n' > {root}/a.txt"));
    let e = c.fs_write(&s.id, k, "a.txt", "three\n", Some(&v2), None).await.unwrap_err();
    assert_eq!((e.id.as_str(), e.get("path")), ("fs-conflict", Some("a.txt")));
    assert_eq!(sh(&prefix, &format!("cat {root}/a.txt")), "elsewhere\n", "a refused save changes nothing");
    // 덮어쓰기 (no version).
    c.fs_write(&s.id, k, "a.txt", "three\n", None, None).await.unwrap();
    assert_eq!(c.fs_read(&s.id, k, "a.txt", 0).await.unwrap().text, "three\n");

    // New file / folder, rename, delete.
    c.fs_create_file(&s.id, k, "new/한글 file.txt", "").await.unwrap();
    assert_eq!(c.fs_create_file(&s.id, k, "new/한글 file.txt", "").await.unwrap_err().id, "fs-exists");
    c.fs_create_dir(&s.id, k, "new/dir").await.unwrap();
    assert_eq!(c.fs_create_dir(&s.id, k, "new/dir").await.unwrap_err().id, "fs-exists");
    c.fs_rename(&s.id, k, "new/한글 file.txt", "new/dir/renamed.txt").await.unwrap();
    let e = c.fs_rename(&s.id, k, "a.txt", "new/dir/renamed.txt").await.unwrap_err();
    assert_eq!((e.id.as_str(), e.get("path")), ("fs-exists", Some("new/dir/renamed.txt")));
    assert_eq!(c.fs_delete(&s.id, k, "new", false).await.unwrap_err().id, "fs-dir-not-empty");
    // No recycle bin behind a prefix: 삭제 removes.
    c.fs_trash(&s.id, k, "new").await.unwrap();
    assert_eq!(names(c.fs_list_plain(&s.id, k, "", true).await.unwrap()).len(), 2);
    assert_eq!(c.fs_delete(&s.id, k, "", true).await.unwrap_err().id, "path-denied");
    // Nothing else is offered for such a root.
    assert!(c.fs_watch(&s.id, k).await.is_err());
    assert!(c.git_status(&s.id, k, None).await.is_err());
    assert_eq!(c.fs_copy(&s.id, k, "a.txt", false, "").await.unwrap_err().id, "not-supported");

    // Every change is in the audit log (prefix and path, never the content).
    let audit = std::fs::read_to_string(data.join("audit.log")).unwrap_or_default();
    for what in ["via.root.add", "via.fs.write", "via.fs.create_file", "via.fs.create_dir", "via.fs.rename", "via.fs.delete"] {
        assert!(audit.contains(what), "{what} missing in the audit log:\n{audit}");
    }
    assert!(audit.contains(&format!("this PC · {prefix} {root}/a.txt")), "{audit}");
    assert!(!audit.contains("three"), "{audit}");

    // The saved list: replaced as a whole; what cannot run is refused.
    let bad = ViaEntry {
        name: "x".into(),
        runner: ViaRunner::Local,
        prefix: "a | b".into(),
        path: String::new(),
    };
    assert_eq!(c.via_entries_set(vec![bad]).await.unwrap_err().id, "via-invalid");
    let ssh = ViaEntry {
        name: "gw".into(),
        runner: ViaRunner::Ssh { host: "box".into() },
        prefix: "docker exec -i -u 10000:10000 gw".into(),
        path: "/opt/data".into(),
    };
    assert_eq!(c.via_entries_set(vec![ssh.clone(), ssh.clone()]).await.unwrap(), std::slice::from_ref(&ssh));
    assert_eq!(c.via_entries().await.unwrap(), [ssh]);

    // Detection where the server runs: every runtime answers something; nothing fails.
    let d = c.via_detect(ViaRunner::Local, None).await.unwrap();
    assert!(d.runtimes.iter().any(|r| r.name == "docker"), "{d:?}");
    assert!(d.runtimes.iter().all(|r| ["ok", "missing", "error"].contains(&r.state.as_str())), "{d:?}");
    if cfg!(windows) && prefix.starts_with("wsl") {
        assert!(d.targets.iter().any(|t| t.runtime == "wsl" && t.via.starts_with("wsl -d ")), "{d:?}");
    }
    let bad_host = ViaRunner::Ssh { host: "-oProxyCommand=x".into() };
    assert_eq!(c.via_detect(bad_host, None).await.unwrap_err().id, "ssh-target-invalid");

    // Closed: gone from the session, its key no longer reaches anything.
    c.via_root_remove(&s.id, k).await.unwrap();
    assert!(c.sessions().await.unwrap()[0].via_roots.is_empty());
    assert!(c.fs_list_plain(&s.id, k, "", true).await.is_err());
    c.via_root_remove(&s.id, k).await.unwrap();
    assert_eq!(sh(&prefix, &format!("cat {root}/a.txt")), "three\n", "closing a root deletes nothing");
    sh(&prefix, &format!("rm -rf {root}"));

    // 원격(SSH) with 들어가기: the prefix is kept as parsed, named in the guidance as the tools'
    // default, and an invalid one refused (nothing connects until a file request).
    let ssh_path = |via: &str| WorkPath::Ssh {
        host: "box".into(),
        path: "/opt/data".into(),
        via: Some(via.into()),
    };
    assert_eq!(
        c.create_session(new_session(Some(ssh_path("docker exec gw && id")), Vec::new())).await.unwrap_err().id,
        "via-invalid"
    );
    let (r, _) = c
        .create_session(new_session(Some(ssh_path("  docker exec -i  -u 10000:10000 gw ")), Vec::new()))
        .await
        .unwrap();
    let remote = r.remote.clone().unwrap();
    assert_eq!(remote.via.as_deref(), Some("docker exec -i -u 10000:10000 gw"));
    assert_eq!((remote.host.as_str(), remote.path.as_str()), ("box", "/opt/data"));
    let ctx = server.authorize(server.user()).unwrap();
    let session = ctx.resolve_session(&r.id).unwrap();
    let g = meninx_core::session_guidance(&session, &meninx_core::RepoStore::open(&Paths::new(&data)).unwrap()).unwrap();
    assert!(g.contains("`via` defaults to `docker exec -i -u 10000:10000 gw`"), "{g}");
    assert!(g.contains("`/opt/data` behind the command prefix") && g.contains("via: \"-\""), "{g}");
    // A blank prefix is plain SFTP.
    let (p, _) = c.create_session(new_session(Some(ssh_path("  ")), Vec::new())).await.unwrap();
    assert_eq!(p.remote.unwrap().via, None);

    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `meninx_explorer_open_via` (`docs/via.md` "세션에 맡기기"): the agent's tool asks the user;
/// refused, nothing is opened and the call fails; allowed, the folder is a root of the
/// session's explorer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_opens_a_folder_in_the_explorer_only_when_allowed() {
    use std::sync::{Arc, Mutex};
    let Some(prefix) = local_prefix() else { return };
    let dir = tmp_dir("via-tool");
    let repo = dir.join("repo");
    init_repo(&repo);
    let server = Server::new(ServerConfig::for_paths(Paths::new(dir.join("data"))));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let r = c.register_repo(&repo.display().to_string()).await.unwrap();
    let (s, _) = c.create_session(new_session(None, vec![r.id.clone()])).await.unwrap();
    let root = format!("/tmp/meninx-via-tool-{}", std::process::id());
    sh(&prefix, &format!("rm -rf {root} && mkdir -p {root}/in && printf x > {root}/in/a.txt"));
    assert!(meninx_server::bridge::tools_for(false).iter().any(|t| t.name == "meninx_explorer_open_via"));
    let call = |args: serde_json::Value| {
        let (ctx, sid) = (ctx.clone(), s.id.clone());
        async move { ctx.agent_call(&sid, "meninx_explorer_open_via", &args.to_string()).await }
    };

    // What is refused before the user is asked: no arguments, a prefix that is not one, a
    // relative path.
    let r = call(serde_json::json!({})).await;
    assert!(r.is_error && r.text.contains("required"), "{}", r.text);
    let r = call(serde_json::json!({"via": "wsl -e; rm -rf /", "path": root})).await;
    assert!(r.is_error && r.text.contains("invalid via"), "{}", r.text);
    let r = call(serde_json::json!({"via": prefix, "path": "relative"})).await;
    assert!(r.is_error && r.text.contains("invalid path"), "{}", r.text);

    // The app answers the questions: refuses the first, allows the next ones once.
    let asked = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let mut events = c.events().unwrap();
    let (c2, asked2) = (c.clone(), asked.clone());
    let answering = tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let meninx_client::ClientEvent::Notify(meninx_proto::Notify::AgentRequest { request, tool, args, .. }) = e
                && tool == meninx_proto::APPROVAL_REQUEST
            {
                let first = {
                    let mut a = asked2.lock().unwrap();
                    a.push(serde_json::from_str(&args).unwrap());
                    a.len() == 1
                };
                let _ = c2.agent_reply(request, if first { Err("refused".into()) } else { Ok("once".into()) }).await;
            }
        }
    });
    let args = serde_json::json!({"via": format!(" {prefix} "), "path": format!("{root}/in/"), "name": "상자"});
    let r = call(args.clone()).await;
    assert!(r.is_error && r.text.contains("did not allow"), "{}", r.text);
    assert!(c.sessions().await.unwrap()[0].via_roots.is_empty(), "refused: nothing opened");
    {
        let a = asked.lock().unwrap();
        let q = &a[0];
        assert_eq!(q["capability"].as_str(), Some("explorer.via"));
        assert_eq!(q["target"].as_str(), Some(format!("local · {prefix}").as_str()));
        assert_eq!(q["target_title"].as_str(), Some(format!("local · {prefix} · {root}/in").as_str()));
        assert!(q["detail"].as_str().unwrap().contains(&format!("{root}/in")), "{q}");
    }

    // Allowed: the folder is a root, as if the user had entered it.
    let r = call(args.clone()).await;
    assert!(!r.is_error && r.text.contains(&format!("opened {root}/in")), "{}", r.text);
    let info = c.sessions().await.unwrap().remove(0);
    assert_eq!(info.via_roots.len(), 1);
    let v = &info.via_roots[0];
    assert_eq!((v.name.as_str(), v.path.as_str(), v.prefix.as_str()), ("상자", format!("{root}/in").as_str(), prefix.as_str()));
    assert_eq!(v.runner, ViaRunner::Local);
    let names: Vec<String> = c.fs_list(&s.id, &v.key, "", false).await.unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["a.txt"]);
    // Allowed once: asked again (the same root answers, no second one); a folder that is not
    // there fails after the user's leave, with the reason.
    let r = call(args).await;
    assert!(!r.is_error, "{}", r.text);
    assert_eq!(c.sessions().await.unwrap()[0].via_roots.len(), 1);
    let r = call(serde_json::json!({"via": prefix, "path": format!("{root}/missing")})).await;
    assert!(r.is_error && r.text.contains("fs-not-found"), "{}", r.text);
    assert_eq!(asked.lock().unwrap().len(), 4);
    answering.abort();
    // The audit names the agent's opening.
    let audit = std::fs::read_to_string(dir.join("data").join("audit.log")).unwrap_or_default();
    assert!(audit.contains("explorer.via.open") && audit.contains("via.root.add"), "{audit}");

    sh(&prefix, &format!("rm -rf {root}"));
    c.delete_session(&s.id, true, true).await.unwrap();
}
