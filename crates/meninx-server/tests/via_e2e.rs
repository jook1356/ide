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
        originals: Vec::new(),
        work_paths: work_path.into_iter().collect(),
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

    // The target picker lists folders behind a prefix without a session (`via.browse`):
    // folders only, hidden ones left out, absolute paths, the parent.
    let b = c.via_browse(ViaRunner::Local, &prefix, Some(&format!("{root}/"))).await.unwrap();
    assert_eq!(b.path, root);
    assert_eq!(b.entries.iter().map(|e| (e.name.as_str(), e.path.clone())).collect::<Vec<_>>(), [("sub", format!("{root}/sub"))]);
    assert_eq!(b.parent.as_deref(), Some("/tmp"));
    assert_eq!(c.via_browse(ViaRunner::Local, &prefix, Some("relative")).await.unwrap_err().id, "path-invalid");
    assert_eq!(c.via_browse(ViaRunner::Local, "wsl -e; rm -rf /", None).await.unwrap_err().id, "via-invalid");
    assert!(c.via_browse(ViaRunner::Local, &prefix, None).await.unwrap().entries.iter().any(|e| e.path == "/tmp"));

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
    assert!(g.contains("the first folder listed: `/opt/data` behind `docker exec -i -u 10000:10000 gw` on `box`"), "{g}");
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

/// `fs.copy_between` and `attach.from` (`docs/via.md` "Copy and paste"): entries copied
/// between a session's local folder and folders behind a prefix, of one session and of two;
/// a cut removes the source after its copy, and says so when it cannot; the limits; a file
/// behind a prefix copied to the session's attachments.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entries_are_copied_between_folders_of_any_kind() {
    let Some(prefix) = local_prefix() else { return };
    let dir = tmp_dir("via-copy");
    let (repo_a, repo_b) = (dir.join("a"), dir.join("b"));
    init_repo(&repo_a);
    init_repo(&repo_b);
    let data = dir.join("data");
    let server = Server::new(ServerConfig::for_paths(Paths::new(&data)));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let ra = c.register_repo(&repo_a.display().to_string()).await.unwrap();
    let rb = c.register_repo(&repo_b.display().to_string()).await.unwrap();
    let (a, _) = c.create_session(new_session(None, vec![ra.id.clone()])).await.unwrap();
    let (b, _) = c.create_session(new_session(None, vec![rb.id.clone()])).await.unwrap();
    let (la, lb) = (a.repos[0].repo.clone(), b.repos[0].repo.clone());

    let root = format!("/tmp/meninx-via-copy-{}", std::process::id());
    sh(
        &prefix,
        &format!(
            "rm -rf {root} && mkdir -p {root}/one/sub/deep {root}/two {root}/kept && printf 'one\\n' > {root}/one/a.txt \
             && printf 'deep\\n' > {root}/one/sub/deep/d.txt && printf '\\000\\001\\377bin' > {root}/one/sub/b.bin \
             && ln -s a.txt {root}/one/sub/link && printf 'stay\\n' > {root}/kept/k.txt && chmod 755 {root}/kept"
        ),
    );
    let v1 = c.via_root_add(&a.id, ViaRunner::Local, &prefix, &format!("{root}/one"), None, false).await.unwrap().key;
    let v2 = c.via_root_add(&b.id, ViaRunner::Local, &prefix, &format!("{root}/two"), None, false).await.unwrap().key;
    let names = |l: Vec<meninx_client::FsEntry>| {
        let mut n: Vec<String> = l.into_iter().map(|e| e.name).collect();
        n.sort();
        n
    };
    let list = |s: &str, r: &str, d: &str| {
        let (c, s, r, d) = (c.clone(), s.to_owned(), r.to_owned(), d.to_owned());
        async move { c.fs_list_plain(&s, &r, &d, true).await.unwrap() }
    };
    let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

    // Local -> behind a prefix (the same session): a file and a folder with what is in it.
    c.fs_create_file(&a.id, &la, "notes/한글 메모.txt", "메모\n").await.unwrap();
    c.fs_create_file(&a.id, &la, "notes/inner/x.txt", "x\n").await.unwrap();
    c.fs_create_file(&a.id, &la, "top.txt", "top\n").await.unwrap();
    let t = c.fs_copy_between(&a.id, &la, own(&["notes", "top.txt"]), &a.id, &v1, "sub", false).await.unwrap();
    assert_eq!((t.paths, t.removed.len(), t.kept.len()), (own(&["sub/notes", "sub/top.txt"]), 0, 0));
    assert_eq!(sh(&prefix, &format!("cat '{root}/one/sub/notes/한글 메모.txt' {root}/one/sub/notes/inner/x.txt {root}/one/sub/top.txt")), "메모\nx\ntop\n");
    assert_eq!(c.fs_read(&a.id, &la, "top.txt", 0).await.unwrap().text, "top\n", "a copy leaves the source");

    // Behind a prefix -> local, into another session: bytes as they are; a link is not copied.
    let t = c.fs_copy_between(&a.id, &v1, own(&["sub"]), &b.id, &lb, "", false).await.unwrap();
    assert_eq!(t.paths, own(&["sub"]));
    assert_eq!(names(list(&b.id, &lb, "sub").await), ["b.bin", "deep", "notes", "top.txt"]);
    let sub_b = std::path::PathBuf::from(&b.repos[0].path).join("sub");
    assert_eq!(std::fs::read(sub_b.join("b.bin")).unwrap(), b"\x00\x01\xffbin");
    assert_eq!(std::fs::read_to_string(sub_b.join("deep/d.txt")).unwrap(), "deep\n");

    // Prefix -> prefix, session to session; a taken name gets ` copy`.
    for want in ["a.txt", "a copy.txt", "a copy 2.txt"] {
        let t = c.fs_copy_between(&a.id, &v1, own(&["a.txt"]), &b.id, &v2, "", false).await.unwrap();
        assert_eq!(t.paths, own(&[want]));
    }
    assert_eq!(sh(&prefix, &format!("cat '{root}/two/a copy 2.txt'")), "one\n");
    let t = c.fs_copy_between(&a.id, &v1, own(&["sub/deep"]), &b.id, &v2, "", false).await.unwrap();
    assert_eq!(t.paths, own(&["deep"]));
    assert_eq!(sh(&prefix, &format!("cat {root}/two/deep/d.txt")), "deep\n");

    // Local -> local, session to session, and inside one folder (a copy beside the source).
    let t = c.fs_copy_between(&a.id, &la, own(&["notes"]), &b.id, &lb, "sub", false).await.unwrap();
    assert_eq!(t.paths, own(&["sub/notes copy"]));
    let t = c.fs_copy_between(&a.id, &v1, own(&["a.txt"]), &a.id, &v1, "", false).await.unwrap();
    assert_eq!(t.paths, own(&["a copy.txt"]));

    // A cut: copied, then the source is gone (either side).
    let t = c.fs_copy_between(&a.id, &la, own(&["top.txt"]), &b.id, &v2, "deep", true).await.unwrap();
    assert_eq!((t.paths, t.removed, t.kept.len()), (own(&["deep/top.txt"]), own(&["top.txt"]), 0));
    assert_eq!(c.fs_stat(&a.id, &la, "top.txt").await.unwrap_err().id, "fs-not-found");
    let t = c.fs_copy_between(&b.id, &v2, own(&["deep"]), &a.id, &la, "", true).await.unwrap();
    assert_eq!((t.paths, t.removed), (own(&["deep"]), own(&["deep"])));
    assert_eq!(sh(&prefix, &format!("ls {root}/two | grep -c deep")).trim(), "0");
    assert_eq!(names(list(&a.id, &la, "deep").await), ["d.txt", "top.txt"]);

    // A cut from a folder the prefix's user may not change: copied, the source stays, and the
    // answer says why (Windows: WSL's `nobody` on a folder of root).
    if cfg!(windows) && prefix == "wsl -e" && sh("wsl -u nobody -e", "echo ok").trim() == "ok" {
        let v3 = c
            .via_root_add(&a.id, ViaRunner::Local, "wsl -u nobody -e", &format!("{root}/kept"), None, false)
            .await
            .unwrap()
            .key;
        let t = c.fs_copy_between(&a.id, &v3, own(&["k.txt"]), &a.id, &la, "", true).await.unwrap();
        assert_eq!((t.paths, t.removed.len(), t.kept), (own(&["k.txt"]), 0, own(&["k.txt"])));
        assert_eq!(t.kept_error.as_ref().map(|e| e.id.as_str()), Some("fs-permission"), "{:?}", t.kept_error);
        assert_eq!(sh(&prefix, &format!("cat {root}/kept/k.txt")), "stay\n");
        assert_eq!(c.fs_read(&a.id, &la, "k.txt", 0).await.unwrap().text, "stay\n");
        // Nothing can be written there either: the copy fails, with the reason.
        let e = c.fs_copy_between(&a.id, &la, own(&["k.txt"]), &a.id, &v3, "", false).await.unwrap_err();
        assert_eq!(e.id, "fs-permission", "{e:?}");
    } else {
        eprintln!("no second user behind the prefix here: the refused cut is skipped");
    }

    // What is refused before anything is written: a folder into itself, the repository's
    // internals, a missing source or folder, a file over the limit.
    let e = c.fs_copy_between(&a.id, &v1, own(&["sub"]), &a.id, &v1, "sub/deep", false).await.unwrap_err();
    assert_eq!(e.id, "path-invalid");
    let e = c.fs_copy_between(&a.id, &la, own(&[".git"]), &a.id, &v1, "", false).await.unwrap_err();
    assert_eq!(e.id, "path-denied");
    let e = c.fs_copy_between(&a.id, &v1, own(&["a.txt", "nope"]), &b.id, &lb, "", false).await.unwrap_err();
    assert_eq!((e.id.as_str(), e.get("path")), ("fs-not-found", Some("nope")));
    assert!(c.fs_stat(&b.id, &lb, "a.txt").await.is_err(), "nothing copied when one source is missing");
    let e = c.fs_copy_between(&a.id, &v1, own(&["a.txt"]), &b.id, &lb, "missing", false).await.unwrap_err();
    assert_eq!(e.id, "fs-not-found");
    sh(&prefix, &format!("mkdir {root}/one/big && head -c 68000000 /dev/zero > {root}/one/big/huge.bin"));
    let e = c.fs_copy_between(&a.id, &v1, own(&["big"]), &b.id, &lb, "", false).await.unwrap_err();
    assert_eq!((e.id.as_str(), e.get("path"), e.get("max")), ("fs-copy-too-large", Some("big/huge.bin"), Some("64")));
    assert!(c.fs_stat(&b.id, &lb, "big").await.is_err(), "refused before the folder is made");
    sh(&prefix, &format!("rm -rf {root}/one/big"));

    // 입력창에 첨부 of a file behind a prefix: a copy in the session's attachments.
    let p = c.attach_from(&b.id, &a.id, &v1, "sub/b.bin").await.unwrap();
    assert!(p.replace('\\', "/").contains(&format!("sessions/{}/attachments/b.bin", b.id)), "{p}");
    assert_eq!(std::fs::read(&p).unwrap(), b"\x00\x01\xffbin");
    let p2 = c.attach_from(&b.id, &a.id, &v1, "sub/b.bin").await.unwrap();
    assert_ne!(p, p2, "a second attachment of the same name is its own file");
    assert_eq!(c.attach_from(&a.id, &a.id, &v1, "sub").await.unwrap_err().id, "fs-is-a-dir");
    assert_eq!(c.attach_from(&a.id, &a.id, &v1, "nope.txt").await.unwrap_err().id, "fs-not-found");

    // The audit names every copy, and what went through a prefix.
    let audit = std::fs::read_to_string(data.join("audit.log")).unwrap_or_default();
    for what in ["fs.copy_between", "via.fs.copy_in", "via.fs.delete", "fs.delete", "attach.from"] {
        assert!(audit.contains(what), "{what} missing in the audit log:\n{audit}");
    }

    sh(&prefix, &format!("rm -rf {root}"));
    c.delete_session(&a.id, true, true).await.unwrap();
    c.delete_session(&b.id, true, true).await.unwrap();
}

/// `fs.download_list` / `fs.download_read` (`docs/via.md` "Download"): a file and a folder of a
/// root behind a prefix come to the client byte for byte (sub-folders, a binary file of several
/// pieces, an empty file; a link is left out); what cannot be listed or read is answered beside
/// the rest; a local folder is read the same way; the audit names the paths.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_root_behind_a_prefix_is_downloaded_byte_for_byte() {
    let Some(prefix) = local_prefix() else { return };
    let dir = tmp_dir("via-download");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = Server::new(ServerConfig::for_paths(Paths::new(&data)));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let r = c.register_repo(&repo.display().to_string()).await.unwrap();
    let (s, _) = c.create_session(new_session(None, vec![r.id.clone()])).await.unwrap();
    let root = format!("/tmp/meninx-via-download-{}", std::process::id());
    // 1,299,968 bytes of every byte value: three pieces.
    sh(
        &prefix,
        &format!(
            "rm -rf {root} && mkdir -p '{root}/tree/sub/deep' {root}/tree/empty-dir {root}/secret && printf 'top\\n' > {root}/top.txt \
             && : > {root}/tree/zero && printf '한글\\r\\n' > '{root}/tree/sub/한글 이름.txt' \
             && i=0 && while [ $i -lt 256 ]; do printf \"\\\\$(printf %03o $i)\"; i=$((i+1)); done > {root}/blk \
             && n=0 && while [ $n -lt 5078 ]; do cat {root}/blk; n=$((n+1)); done > {root}/tree/sub/deep/big.bin && rm {root}/blk \
             && ln -s zero {root}/tree/link && printf 'no\\n' > {root}/secret/s.txt && chmod 700 {root}/secret"
        ),
    );
    let k = c.via_root_add(&s.id, ViaRunner::Local, &prefix, &root, None, false).await.unwrap().key;
    let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    // Every file of a list, piece by piece.
    async fn fetch(c: &Client, sid: &str, repo: &str, path: &str) -> Result<(Vec<u8>, usize), meninx_client::ProtoError> {
        let (mut out, mut pieces) = (Vec::new(), 0);
        loop {
            let (data, total, eof) = c.fs_download_read(sid, repo, path, out.len() as u64).await?;
            assert!(data.len() <= meninx_proto::ATTACH_CHUNK);
            out.extend_from_slice(&data);
            pieces += 1;
            if eof {
                assert_eq!(total, out.len() as u64, "{path}");
                return Ok((out, pieces));
            }
        }
    }

    let l = c.fs_download_list(&s.id, &k, own(&["top.txt", "tree", "gone"])).await.unwrap();
    let items: Vec<(&str, bool, u64)> = l.items.iter().map(|i| (i.path.as_str(), i.dir, i.size)).collect();
    assert_eq!(
        items,
        [
            ("top.txt", false, 4),
            ("tree", true, 0),
            ("tree/empty-dir", true, 0),
            ("tree/sub", true, 0),
            ("tree/zero", false, 0),
            ("tree/sub/deep", true, 0),
            ("tree/sub/한글 이름.txt", false, 8),
            ("tree/sub/deep/big.bin", false, 1_299_968),
        ],
        "a folder before what is in it; the link is left out"
    );
    assert_eq!(l.failed.len(), 1);
    assert_eq!((l.failed[0].path.as_str(), l.failed[0].error.id.as_str()), ("gone", "fs-not-found"));
    let want: Vec<u8> = (0..1_299_968u32).map(|i| (i % 256) as u8).collect();
    let (big, pieces) = fetch(&c, &s.id, &k, "tree/sub/deep/big.bin").await.unwrap();
    assert!(big == want, "the binary file is the same ({} bytes)", big.len());
    assert_eq!(pieces, 3);
    assert_eq!(fetch(&c, &s.id, &k, "tree/zero").await.unwrap(), (Vec::new(), 1));
    assert_eq!(fetch(&c, &s.id, &k, "tree/sub/한글 이름.txt").await.unwrap().0, "한글\r\n".as_bytes());
    assert_eq!(fetch(&c, &s.id, &k, "top.txt").await.unwrap().0, b"top\n");
    assert_eq!(fetch(&c, &s.id, &k, "tree").await.unwrap_err().id, "fs-is-a-dir");
    assert_eq!(fetch(&c, &s.id, &k, "../etc/passwd").await.unwrap_err().id, "path-denied");

    // As a user who may not open a folder: it is in `failed`, the rest is listed and read.
    if cfg!(windows) && prefix == "wsl -e" && sh("wsl -u nobody -e", "echo ok").trim() == "ok" {
        sh(&prefix, &format!("chmod 755 {root} {root}/tree && chmod 600 {root}/tree/zero"));
        let n = c.via_root_add(&s.id, ViaRunner::Local, "wsl -u nobody -e", &root, None, false).await.unwrap().key;
        let l = c.fs_download_list(&s.id, &n, own(&["secret", "top.txt"])).await.unwrap();
        let items: Vec<&str> = l.items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(items, ["secret", "top.txt"]);
        assert_eq!(l.failed.iter().map(|f| (f.path.as_str(), f.error.id.as_str())).collect::<Vec<_>>(), [("secret", "fs-permission")]);
        assert_eq!(fetch(&c, &s.id, &n, "tree/zero").await.unwrap_err().id, "fs-permission");
        assert_eq!(fetch(&c, &s.id, &n, "top.txt").await.unwrap().0, b"top\n");
    } else {
        eprintln!("no second user behind the prefix here: the refused folder is skipped");
    }

    // The session's own (local) folder: the same requests, read where asked.
    let lr = s.repos[0].repo.clone();
    let local = std::path::PathBuf::from(&s.repos[0].path);
    std::fs::create_dir_all(local.join("d/e")).unwrap();
    std::fs::write(local.join("d/e/big.bin"), &want).unwrap();
    std::fs::write(local.join("d/zero"), b"").unwrap();
    let l = c.fs_download_list(&s.id, &lr, own(&["d"])).await.unwrap();
    let items: Vec<(&str, bool, u64)> = l.items.iter().map(|i| (i.path.as_str(), i.dir, i.size)).collect();
    assert_eq!(items, [("d", true, 0), ("d/e", true, 0), ("d/zero", false, 0), ("d/e/big.bin", false, 1_299_968)]);
    let (big, pieces) = fetch(&c, &s.id, &lr, "d/e/big.bin").await.unwrap();
    assert!(big == want && pieces == 3);
    assert_eq!(fetch(&c, &s.id, &lr, ".git/HEAD").await.unwrap_err().id, "path-denied");

    // The audit names what was downloaded (the path, once a file), never the content.
    let audit = std::fs::read_to_string(data.join("audit.log")).unwrap_or_default();
    assert_eq!(audit.matches(&format!("{root}/tree/sub/deep/big.bin")).count(), 1, "{audit}");
    assert!(audit.contains("via.fs.download") && audit.contains("fs.download"), "{audit}");

    sh(&prefix, &format!("rm -rf {root}"));
    c.delete_session(&s.id, true, true).await.unwrap();
}
