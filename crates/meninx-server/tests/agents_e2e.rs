//! Providers, accounts and configurations through the client: legacy profile migration on
//! server start, Claude/Codex launch specs (fake programs on the server's `PATH`; nothing is
//! launched) with a configuration's skills, MCP servers and instructions.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::*;
use meninx_client::{
    Client, ClientOptions, ConfigurationInfo, McpServerInfo, NewSession, SessionKind, SessionMode,
};
use meninx_core::{LaunchEnv, Paths};
use meninx_server::{Server, ServerConfig};

fn fake_exe(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    std::fs::write(&p, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

fn server_with_fake_clis(data: &Path, bin: &Path) -> Arc<Server> {
    std::fs::create_dir_all(bin).unwrap();
    fake_exe(bin, "claude");
    fake_exe(bin, "codex");
    let mut cfg = ServerConfig::for_paths(Paths::new(data));
    let real = LaunchEnv::from_process();
    cfg.launch_env = Some(LaunchEnv {
        path: Some(bin.as_os_str().to_owned()),
        pathext: Some(".EXE".into()),
        ..real
    });
    Server::new(cfg)
}

async fn connect(server: &Arc<Server>) -> Client {
    Client::connect(
        memory(server),
        ClientOptions {
            reconnect: false,
            ..ClientOptions::default()
        },
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_profiles_are_migrated_on_start() {
    let dir = tmp_dir("agents-migrate");
    let data = dir.join("data");
    for sub in ["claude", "codex"] {
        std::fs::create_dir_all(data.join("profiles").join("work").join(sub)).unwrap();
    }
    std::fs::write(
        data.join("profiles.json"),
        r#"{"profiles":[{"name":"work","claude_config_dir":"","codex_home":"","created_at":3}]}"#,
    )
    .unwrap();
    std::fs::write(
        data.join("sessions.json"),
        // Absolute paths in the temp dir: a relative worktree once made the launch write the
        // session guidance (AGENTS.md) into the test's working directory (this crate).
        format!(
            r#"{{"sessions":[{{"id":"abc","title":"old","profile":"work","repo_path":{:?},"worktree_path":{:?},"branch":"meninx/abc","agent":"codex","created_at":1,"last_active":2}}]}}"#,
            dir.join("R").display().to_string(),
            dir.join("W").display().to_string(),
        ),
    )
    .unwrap();
    let server = server(&data);
    let c = connect(&server).await;
    let accounts = c.accounts().await.unwrap();
    let ids: Vec<_> = accounts
        .iter()
        .map(|a| format!("{}/{}", a.provider, a.slug))
        .collect();
    assert_eq!(ids, ["claude/work", "codex/work"]);
    let configs = c.configurations().await.unwrap();
    assert_eq!(configs.len(), 1);
    assert_eq!(
        (configs[0].slug.as_str(), configs[0].created_at),
        ("work", 3)
    );
    let s = &c.sessions().await.unwrap()[0];
    assert_eq!(
        (
            s.provider.as_str(),
            s.account.as_deref(),
            s.configuration.as_str(),
            s.kind
        ),
        ("codex", Some("work"), "work", SessionKind::Agent)
    );
    // The account still uses the old dir: the server knows it, the client never sees paths.
    let ctx = server.authorize(server.user()).unwrap();
    let spec = ctx.launch_spec(&ctx.resolve_session("abc").unwrap());
    // codex is not on the (real) PATH of every machine; either way the error names it.
    if let Ok(spec) = spec {
        let home = spec.env.iter().find(|(k, _)| k == "CODEX_HOME").unwrap();
        assert_eq!(
            PathBuf::from(&home.1),
            data.join("profiles").join("work").join("codex")
        );
    }
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_and_codex_specs_from_a_configuration() {
    let dir = tmp_dir("agents-specs");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = server_with_fake_clis(&data, &dir.join("bin"));
    let c = connect(&server).await;

    let providers = c.providers(true).await.unwrap();
    for id in ["claude", "codex"] {
        let p = providers.iter().find(|p| p.id == id).unwrap();
        // Found on PATH, but the empty fake program prints no version: not usable.
        assert!(p.detection.path.is_some(), "{id}: {:?}", p.detection);
        assert!(!p.detection.usable);
        assert!(p.caps.accounts && p.caps.login);
    }

    let skill = dir.join("skills").join("review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: review\ndescription: Review diffs.\n---\nCheck tests.\n",
    )
    .unwrap();
    let cfg = c.create_configuration("Reviewer").await.unwrap();
    let cfg = c
        .update_configuration(ConfigurationInfo {
            skills: Vec::new(),
            mcp_servers: vec![McpServerInfo {
                name: "docs".into(),
                command: "node".into(),
                args: vec!["docs.js".into()],
                env: vec![("TOKEN".into(), "t".into())],
            }],
            instructions: "Review only.".into(),
            ..cfg
        })
        .await
        .unwrap();
    let cfg = c
        .skill_import(&cfg.slug, &skill.display().to_string())
        .await
        .unwrap();

    let repo_id = c
        .register_repo(&repo.display().to_string())
        .await
        .unwrap()
        .id;
    let files = |d: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != ".git")
            .collect();
        v.sort();
        v
    };
    for provider in ["claude", "codex"] {
        let acct = c.create_account(provider, "Team").await.unwrap();
        // Original-repo mode: a session folder as cwd, nothing written into the repo.
        let (s, _) = c
            .create_session(NewSession {
                provider: provider.into(),
                account: Some(acct.slug.clone()),
                configuration: cfg.slug.clone(),
                repos: Vec::new(),
                originals: vec![repo_id.clone()],
                work_paths: Vec::new(),
                refresh_base: false,
                background: false,
                bases: Default::default(),
                title: String::new(),
                start: false,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap();
        let ctx = server.authorize(server.user()).unwrap();
        let session = ctx.resolve_session(&s.id).unwrap();
        let mut spec = ctx.launch_spec(&session).unwrap();
        handoff_dir_passed(&mut spec.args, &data, &s.id);
        let scratch = data.join("sessions").join(&s.id).join("agent");
        let acct_dir = data.join("accounts").join(provider).join("team");
        let env = |k: &str| {
            spec.env
                .iter()
                .find(|(x, _)| x == k)
                .map(|(_, v)| PathBuf::from(v))
        };
        assert_eq!(s.mode, SessionMode::Workspace);
        assert_eq!(s.repos[0].kind, meninx_proto::TargetKind::Original);
        // Its cwd is its own session folder, set up like a workspace's (skills and guidance
        // there); the repository is worked on in place and passed with --add-dir.
        let root = PathBuf::from(&s.root);
        assert!(meninx_core::same_path(&spec.cwd, &root));
        assert!(!meninx_core::same_path(&root, &repo));
        let (skills_dir, guide) = if provider == "claude" {
            (".claude", "CLAUDE.md")
        } else {
            (".agents", "AGENTS.md")
        };
        assert!(root.join(skills_dir).join("skills").join("review").join("SKILL.md").is_file());
        let g = std::fs::read_to_string(root.join(guide)).unwrap();
        let repo_shown = repo.display().to_string().replace('\\', "/");
        assert!(g.contains(&repo_shown) && !g.contains(&format!("meninx/{}", s.id)), "{g}");
        let add: Vec<&String> = spec
            .args
            .windows(2)
            .filter(|w| w[0] == "--add-dir")
            .map(|w| &w[1])
            .collect();
        assert!(
            add.iter().any(|a| meninx_core::same_path(Path::new(a), &repo)),
            "{:?}",
            spec.args
        );
        if provider == "claude" {
            assert_eq!(s.title, "Claude Code · repo");
            assert_eq!(env("CLAUDE_CONFIG_DIR"), Some(acct_dir.clone()));
        } else {
            assert_eq!(env("CODEX_HOME"), Some(acct_dir.clone()));
        }
        // Nothing generated inside the repository (only its own file).
        assert_eq!(files(&repo), ["README.md"]);
        assert_eq!(
            c.delete_account(provider, "team", false)
                .await
                .unwrap_err()
                .id,
            "account-in-use"
        );
        c.delete_session(&s.id, true, true).await.unwrap();
        assert!(!scratch.exists(), "generated files removed with the session");
        assert!(!root.exists(), "the session folder removed with the session");
        assert_eq!(files(&repo), ["README.md"], "the repo is kept");

        // 지정 경로: a session folder as cwd, no repository, the work folder passed with
        // --add-dir and browsed like a repository by its key; it is never removed.
        let work = dir.join("work");
        std::fs::create_dir_all(work.join("notes")).unwrap();
        std::fs::write(work.join("a.txt"), "a").unwrap();
        let (s, _) = c
            .create_session(NewSession {
                provider: provider.into(),
                account: Some(acct.slug.clone()),
                configuration: cfg.slug.clone(),
                // Ignored: a 지정 경로 session has no repository.
                repos: vec![repo_id.clone()],
                originals: Vec::new(),
                work_paths: vec![meninx_client::WorkPath::Dir(work.display().to_string())],
                refresh_base: true,
                background: false,
                bases: Default::default(),
                title: String::new(),
                start: false,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap();
        assert_eq!(s.mode, SessionMode::Workspace);
        let key = meninx_core::work_dir_key(&work);
        assert_eq!(s.repos.len(), 1);
        assert_eq!((s.repos[0].repo.as_str(), s.repos[0].branch.as_str()), (key.as_str(), ""));
        assert!(meninx_core::same_path(Path::new(&s.repos[0].path), &work));
        let ctx = server.authorize(server.user()).unwrap();
        let session = ctx.resolve_session(&s.id).unwrap();
        let spec = ctx.launch_spec(&session).unwrap();
        let root = PathBuf::from(&s.root);
        assert!(meninx_core::same_path(&spec.cwd, &root));
        assert!(root.join(guide).is_file() && root.join(skills_dir).join("skills").join("review").is_dir());
        let g = std::fs::read_to_string(root.join(guide)).unwrap();
        let work_shown = work.display().to_string().replace('\\', "/");
        assert!(g.contains("## Folders on this PC") && g.contains(&format!("- `{work_shown}")), "{g}");
        let add: Vec<&String> = spec
            .args
            .windows(2)
            .filter(|w| w[0] == "--add-dir")
            .map(|w| &w[1])
            .collect();
        assert!(add.iter().any(|a| meninx_core::same_path(Path::new(a), &work)), "{:?}", spec.args);
        assert!(!add.iter().any(|a| meninx_core::same_path(Path::new(a), &repo)), "{:?}", spec.args);
        // The explorer lists the work folder; git requests find no repository; never watched.
        let mut names: Vec<String> = c
            .fs_list_plain(&s.id, &key, "", true)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        names.sort();
        assert_eq!(names, ["a.txt", "notes"]);
        assert!(c.fs_list_plain(&s.id, &repo_id, "", true).await.is_err());
        assert!(c.fs_watch(&s.id, &key).await.is_err());
        assert!(!s.repos[0].git && !s.git_target(&s.repos[0].repo));
        assert_eq!(files(&repo), ["README.md"]);
        // The work folder becomes a git root: Changes and History work on it like on a
        // repository (status, log, watching).
        init_repo(&work);
        std::fs::write(work.join("new.txt"), "n").unwrap();
        let listed = c.sessions().await.unwrap();
        let again = listed.iter().find(|x| x.id == s.id).unwrap();
        assert!(again.repos[0].git && again.git_target(&again.repos[0].repo));
        let st = c.git_status(&s.id, &key, None).await.unwrap();
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert!(st.untracked.contains(&"new.txt".to_owned()), "{:?}", st.untracked);
        assert!(c.git_log(&s.id, &key, 0, 10).await.is_ok());
        c.fs_watch(&s.id, &key).await.unwrap();
        c.fs_unwatch(&s.id, &key).await.unwrap();
        c.delete_session(&s.id, true, true).await.unwrap();
        assert!(!root.exists(), "the session folder removed with the session");
        assert!(work.join("a.txt").is_file() && work.join("notes").is_dir(), "the work folder is kept");
        // Windows keeps git's object files read-only: best effort.
        let _ = std::fs::remove_dir_all(&work);

        // 원격(SSH): a session folder as cwd and a folder on an SSH host (nothing connects
        // until a file request; `docs/ssh-workspace.md`). The guidance names the target and
        // the remote tools; no remote folder is passed with --add-dir.
        let bad = c
            .create_session(NewSession {
                provider: provider.into(),
                account: Some(acct.slug.clone()),
                configuration: cfg.slug.clone(),
                repos: Vec::new(),
                originals: Vec::new(),
                work_paths: vec![meninx_client::WorkPath::Ssh {
                    host: "-oProxyCommand=x".into(),
                    path: "/srv".into(),
                    via: None,
                }],
                refresh_base: false,
                background: false,
                bases: Default::default(),
                title: String::new(),
                start: false,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap_err();
        assert_eq!(bad.id, "ssh-target-invalid");
        let (s, _) = c
            .create_session(NewSession {
                provider: provider.into(),
                account: Some(acct.slug.clone()),
                configuration: cfg.slug.clone(),
                repos: vec![repo_id.clone()],
                originals: Vec::new(),
                work_paths: vec![meninx_client::WorkPath::Ssh {
                    host: " box ".into(),
                    path: "/srv/app".into(),
                    via: None,
                }],
                refresh_base: true,
                background: false,
                bases: Default::default(),
                title: String::new(),
                start: false,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap();
        assert_eq!(s.mode, SessionMode::Workspace);
        let remote = s.remote.clone().expect("remote target");
        assert_eq!((remote.host.as_str(), remote.path.as_str()), ("box", "/srv/app"));
        // The host is offered as a chip next time (not in any ~/.ssh/config).
        assert!(c.ssh_hosts().await.unwrap().iter().any(|h| h.name == "box"), "recent SSH host");
        assert_eq!(s.repos.len(), 1);
        assert_eq!(s.repos[0].repo, meninx_core::remote_key("box", "/srv/app"));
        assert_eq!(s.repos[0].path, "box:/srv/app");
        assert!(!s.repos[0].git && !s.git_target(&s.repos[0].repo));
        let session = ctx.resolve_session(&s.id).unwrap();
        let spec = ctx.launch_spec(&session).unwrap();
        let root = PathBuf::from(&s.root);
        let g = std::fs::read_to_string(root.join(guide)).unwrap();
        assert!(g.contains("`box:/srv/app`") && g.contains("meninx_remote_exec") && g.contains("`via`"), "{g}");
        assert!(!spec.args.iter().any(|a| a.contains("srv")), "{:?}", spec.args);
        // Watching and git requests are refused for the remote folder.
        assert!(c.fs_watch(&s.id, &s.repos[0].repo).await.is_err());
        assert!(c.git_status(&s.id, &s.repos[0].repo, None).await.is_err());
        // Through a command prefix (`docs/via.md`): an invalid prefix is refused at once; a
        // write asks the user first (no app connected: refused before anything reaches ssh).
        let r = ctx
            .agent_call(&s.id, "meninx_remote_write", r#"{"path":"/x","content":"y","via":"docker exec box; rm -rf /"}"#)
            .await;
        assert!(r.is_error && r.text.contains("invalid via"), "{}", r.text);
        // The app refuses the question (and records it).
        let asked = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let mut events = c.events().unwrap();
        let (c2, asked2) = (c.clone(), asked.clone());
        let answering = tokio::spawn(async move {
            while let Some(e) = events.next().await {
                if let meninx_client::ClientEvent::Notify(meninx_proto::Notify::AgentRequest { request, tool, args, .. }) = e
                    && tool == meninx_proto::APPROVAL_REQUEST
                {
                    asked2.lock().unwrap().push(serde_json::from_str(&args).unwrap());
                    let _ = c2.agent_reply(request, Err("refused".into())).await;
                }
            }
        });
        let r = ctx
            .agent_call(&s.id, "meninx_remote_exec", r#"{"command":"id","via":"docker exec -i box"}"#)
            .await;
        assert!(r.is_error && r.text.contains("did not allow"), "{}", r.text);
        answering.abort();
        let q = asked.lock().unwrap().pop().expect("asked");
        assert_eq!((q["capability"].as_str(), q["target"].as_str()), (Some("remote.via"), Some("box · docker exec -i box")));
        assert_eq!(q["target_title"].as_str(), Some("box · docker exec -i box"));
        assert!(q["detail"].as_str().unwrap().contains("run: id"), "{q}");
        c.delete_session(&s.id, true, true).await.unwrap();
        assert!(!root.exists(), "the session folder removed with the session");

        // 프로필 없음 (an empty configuration): the session starts without a profile's skills,
        // MCP servers and instructions; an unknown profile is still refused.
        let (s, _) = c
            .create_session(NewSession {
                provider: provider.into(),
                account: Some(acct.slug.clone()),
                configuration: String::new(),
                repos: Vec::new(),
                originals: vec![repo_id.clone()],
                work_paths: Vec::new(),
                refresh_base: false,
                background: false,
                bases: Default::default(),
                title: String::new(),
                start: false,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap();
        assert_eq!(s.configuration, "");
        let ctx = server.authorize(server.user()).unwrap();
        let session = ctx.resolve_session(&s.id).unwrap();
        let spec = ctx.launch_spec(&session).unwrap();
        let root = PathBuf::from(&s.root);
        assert!(!root.join(skills_dir).join("skills").join("review").exists());
        let all = format!("{:?} {:?}", spec.args, spec.env);
        assert!(!all.contains("docs.js") && !all.contains("Review only."), "{all}");
        c.delete_session(&s.id, true, true).await.unwrap();
        let unknown = NewSession {
            provider: provider.into(),
            account: Some(acct.slug.clone()),
            configuration: "no-such-profile".into(),
            repos: Vec::new(),
            originals: vec![repo_id.clone()],
            work_paths: Vec::new(),
            refresh_base: false,
            background: false,
            bases: Default::default(),
            title: String::new(),
            start: false,
            cols: 80,
            rows: 24,
        };
        assert!(c.create_session(unknown).await.is_err());

        // Workspace mode: skills + guidance materialized in the session folder (never in the
        // worktree); the repo's git dir is passed with --add-dir.
        let (s, _) = c
            .create_session(NewSession {
                provider: provider.into(),
                account: Some(acct.slug.clone()),
                configuration: cfg.slug.clone(),
                repos: vec![repo_id.clone()],
                originals: Vec::new(),
                work_paths: Vec::new(),
                refresh_base: false,
                background: false,
                bases: Default::default(),
                title: String::new(),
                start: false,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap();
        let root = PathBuf::from(&s.root);
        let mut spec = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
        handoff_dir_passed(&mut spec.args, &data, &s.id);
        assert!(meninx_core::same_path(&spec.cwd, &root));
        let (skills_dir, guide) = if provider == "claude" {
            (".claude", "CLAUDE.md")
        } else {
            (".agents", "AGENTS.md")
        };
        assert!(root.join(skills_dir).join("skills").join("review").join("SKILL.md").is_file());
        let g = std::fs::read_to_string(root.join(guide)).unwrap();
        assert!(g.contains("`repo/`") && g.contains(&format!("meninx/{}", s.id)), "{g}");
        assert!(!spec.args.contains(&"--plugin-dir".to_owned()));
        let add: Vec<&String> = spec
            .args
            .windows(2)
            .filter(|w| w[0] == "--add-dir")
            .map(|w| &w[1])
            .collect();
        assert_eq!(add.len(), 1, "{:?}", spec.args);
        assert!(meninx_core::same_path(Path::new(add[0]), &repo.join(".git")));
        assert_eq!(files(Path::new(&s.repos[0].path)), ["README.md"]);
        c.delete_session(&s.id, true, true).await.unwrap();
        assert!(!root.exists());
        c.delete_account(provider, "team", true).await.unwrap();
    }
    // A login session for an account of a provider without a login command cannot exist;
    // for a missing account the error names it.
    let e = c.login_account("claude", Some("nope"), 80, 24).await.unwrap_err();
    assert_eq!(
        (e.id.as_str(), e.get("provider")),
        ("account-not-found", Some("claude"))
    );
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The session's handoff folder (`docs/session-handoff.md`) is passed with `--add-dir`;
/// removed from `args` so the rest can be compared.
fn handoff_dir_passed(args: &mut Vec<String>, data: &Path, session: &str) {
    let dir = data.join("sessions").join(session).join("handoff");
    let at = args
        .windows(2)
        .position(|w| w[0] == "--add-dir" && meninx_core::same_path(Path::new(&w[1]), &dir))
        .unwrap_or_else(|| panic!("no --add-dir {}: {args:?}", dir.display()));
    args.drain(at..at + 2);
}

/// `account.usage` from an account's own files (no network: Codex reads its session logs, a
/// Claude login without credentials is logged out), the server's kept copy, and providers
/// without usage.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_usage_from_the_cli_files() {
    use meninx_client::UsageProblemInfo;
    let dir = tmp_dir("agents-usage");
    let data = dir.join("data");
    let server = server_with_fake_clis(&data, &dir.join("bin"));
    let c = connect(&server).await;

    let claude = c.create_account("claude", "Work").await.unwrap();
    let u = c.account_usage("claude", Some(&claude.slug), false).await.unwrap().unwrap();
    if !cfg!(target_os = "macos") {
        assert_eq!(u.problem, Some(UsageProblemInfo::LoggedOut));
    }

    let codex = c.create_account("codex", "Personal").await.unwrap();
    let home = data.join("accounts").join("codex").join(&codex.slug);
    let logs = home.join("sessions").join("2026").join("11").join("30");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(home.join("auth.json"), "{}").unwrap();
    let reset = meninx_core::now_unix() + 3600;
    let event = format!(
        r#"{{"timestamp":"2026-11-30T00:00:00Z","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":24.4,"window_minutes":300,"resets_at":{reset}}},"secondary":{{"used_percent":55.0,"window_minutes":10080,"resets_at":{reset}}},"plan_type":"plus"}}}}}}"#
    );
    std::fs::write(logs.join("rollout-a.jsonl"), &event).unwrap();
    let u = c.account_usage("codex", Some(&codex.slug), false).await.unwrap().unwrap();
    assert_eq!(u.plan.as_deref(), Some("plus"));
    let w: Vec<(u32, u8)> = u.windows.iter().map(|w| (w.minutes, w.used_percent)).collect();
    assert_eq!(w, [(300, 24), (10080, 55)]);
    assert_eq!(u.windows[0].resets_at, Some(reset));

    // The kept copy answers within the minute; a refresh only after a few seconds.
    std::fs::write(logs.join("rollout-a.jsonl"), event.replace("24.4", "80")).unwrap();
    let again = c.account_usage("codex", Some(&codex.slug), true).await.unwrap().unwrap();
    assert_eq!(again.windows[0].used_percent, 24);

    // A provider without usage, and an unknown account.
    assert_eq!(c.account_usage("shell", None, false).await.unwrap(), None);
    assert!(c.account_usage("codex", Some("nope"), false).await.is_err());
}

/// Every file under `dir` whose text contains `needle` (a launch's generated files).
fn files_with(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_with(&p, needle));
        } else if std::fs::read_to_string(&p).is_ok_and(|t| t.contains(needle)) {
            out.push(p);
        }
    }
    out
}

/// The common profile (`docs/profile-editing.md` "Common profile"): apart from the list, under
/// every session of every profile (instructions first, the profile's names win), never a
/// session's own; and the SSH passwords kept beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn common_profile_under_every_session() {
    let dir = tmp_dir("agents-common");
    let data = dir.join("data");
    let server = server_with_fake_clis(&data, &dir.join("bin"));
    let c = connect(&server).await;

    let common = c.common_configuration().await.unwrap();
    assert!(common.common);
    assert_eq!(common.slug, meninx_core::COMMON_CONFIGURATION);
    assert!(c.configurations().await.unwrap().iter().all(|x| !x.common));
    c.update_configuration(ConfigurationInfo {
        instructions: "Common rule: answer briefly.".into(),
        mcp_servers: vec![
            McpServerInfo { name: "shared-docs".into(), command: "node".into(), args: vec!["shared.js".into()], env: Vec::new() },
            McpServerInfo { name: "docs".into(), command: "node".into(), args: vec!["common-docs.js".into()], env: Vec::new() },
        ],
        ..common
    })
    .await
    .unwrap();
    c.secret_set(meninx_core::COMMON_CONFIGURATION, "COMMON_ONLY", "c1").await.unwrap();
    c.secret_set(meninx_core::COMMON_CONFIGURATION, "BOTH", "from-common").await.unwrap();
    let own = c.configurations().await.unwrap().remove(0);
    c.update_configuration(ConfigurationInfo {
        instructions: "Own rule.".into(),
        mcp_servers: vec![McpServerInfo { name: "DOCS".into(), command: "node".into(), args: vec!["own-docs.js".into()], env: Vec::new() }],
        ..own.clone()
    })
    .await
    .unwrap();
    c.secret_set(&own.slug, "BOTH", "from-profile").await.unwrap();
    // Sealed on disk.
    let raw = std::fs::read_to_string(data.join("secrets").join("_common.env")).unwrap();
    assert!(!raw.contains("from-common") && raw.contains("BOTH=v2:"), "{raw}");

    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let new = |configuration: &str| NewSession {
        provider: "claude".into(),
        account: None,
        configuration: configuration.into(),
        repos: Vec::new(),
        originals: Vec::new(),
        work_paths: vec![meninx_client::WorkPath::Dir(work.display().to_string())],
        refresh_base: false,
        background: false,
        bases: Default::default(),
        title: String::new(),
        start: false,
        cols: 80,
        rows: 24,
    };
    let (s, _) = c.create_session(new(&own.slug)).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let spec = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
    let env = |k: &str| spec.env.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    assert_eq!(env("COMMON_ONLY").as_deref(), Some("c1"));
    assert_eq!(env("BOTH").as_deref(), Some("from-profile"));
    // The instructions and MCP servers of both reach the launch (args or generated files).
    let args = spec.args.join("\n");
    let generated = [data.join("sessions").join(&s.id), PathBuf::from(&s.root)];
    let reaches = |needle: &str| args.contains(needle) || generated.iter().any(|d| !files_with(d, needle).is_empty());
    assert!(reaches("Common rule: answer briefly."), "{args}");
    assert!(reaches("Own rule."));
    assert!(reaches("shared.js") && reaches("own-docs.js"));
    assert!(!reaches("common-docs.js"), "the profile's DOCS wins over the common docs");

    // Never a session's own profile, never deleted.
    assert!(c.create_session(new(meninx_core::COMMON_CONFIGURATION)).await.is_err());
    assert!(c.delete_configuration(meninx_core::COMMON_CONFIGURATION).await.is_err());

    // SSH passwords: listed without values, given to the app's broker with them.
    assert!(c.ssh_secrets().await.unwrap().is_empty());
    // Kept under the account ssh reaches (`ssh <user>@box` here), whatever name it was saved by.
    let account = meninx_proto::askpass::ssh_account("ssh box");
    let listed = c.ssh_secret_set("ssh box", "me@box's password: ", "pw").await.unwrap();
    assert_eq!(listed, [(account.clone(), "*password".to_owned())]);
    assert_eq!(
        c.ssh_secret_values().await.unwrap(),
        [(account.clone(), "*password".to_owned(), "pw".to_owned())]
    );
    assert_eq!(meninx_core::secrets::ssh_answer(&Paths::new(&data), &account, "root@box's password:").as_deref(), Some("pw"));
    let ssh_raw = std::fs::read_to_string(data.join("secrets").join("_common.ssh")).unwrap();
    assert!(!ssh_raw.contains("pw\n") && !ssh_raw.contains("box"), "{ssh_raw}");
    assert!(c.ssh_secret_delete("ssh box", None).await.unwrap().is_empty());
    // Not in any session's environment.
    assert!(env("pw").is_none() && spec.env.iter().all(|(_, v)| v != "pw"));

    c.delete_session(&s.id, true, true).await.unwrap();
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}
