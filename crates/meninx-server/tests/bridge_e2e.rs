//! The agent bridge (`docs/agent-bridge.md`) without any agent CLI: launch specs carry the
//! `meninx-bridge` MCP server and its instructions; an agent connection (session token) gets the tools,
//! nothing else; an app-carried tool round-trips through a connected app; the real
//! `meninx-server mcp` speaks MCP over stdio to a real daemon.
//!
//! Run with `MENINX_TEST_TMP=<dir outside any git repository>`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use meninx_client::{
    Client, ClientEvent, ClientOptions, ConfigurationInfo, LocalChild, McpServerInfo, NewSession,
    Notify,
};
use meninx_core::{LaunchEnv, Paths};
use meninx_proto::{
    AgentHello, Hello, Mux, MuxConfig, PROTO_VERSION, ProtoError, Request, Response, Role,
    RpcMessage, RpcReceiver,
};
use meninx_server::bridge::{BridgeConfig, SESSION_ENV, SOCKET_ENV, TOKEN_ENV};
use meninx_server::{Server, ServerConfig};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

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

const FAKE_SOCKET: &str = "meninx-bridge-test-socket";

/// An in-process server with a bridge (fake socket / program) and fake `claude` / `codex`.
fn bridged_server(data: &Path, bin: &Path) -> Arc<Server> {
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
    cfg.bridge = Some(BridgeConfig {
        exe: bin.join("meninx-server-fake"),
        socket: FAKE_SOCKET.into(),
    });
    Server::new(cfg)
}

fn opts() -> ClientOptions {
    ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    }
}

fn new_session(provider: &str, original_repo: Option<String>, repos: Vec<String>) -> NewSession {
    NewSession {
        provider: provider.into(),
        account: None,
        configuration: "default".into(),
        originals: original_repo.into_iter().collect(),
        work_paths: Vec::new(),
        repos,
        refresh_base: false,
        background: false,
        bases: Default::default(),
        title: String::new(),
        start: false,
        cols: 80,
        rows: 24,
    }
}

/// A raw agent connection (what `meninx-server mcp` opens) over a memory pair.
async fn agent_conn(
    server: &Arc<Server>,
    session: &str,
    token: &str,
) -> (Mux, RpcReceiver, Result<Response, ProtoError>) {
    let (a, b) = meninx_proto::memory_pair();
    let s = server.clone();
    let user = s.user().clone();
    tokio::spawn(async move { s.serve(b, user).await });
    let (mux, mut rx) = Mux::new(a, MuxConfig::new(Role::Client));
    let req = Request::Hello(Hello {
        proto_version: PROTO_VERSION,
        client_version: "test-agent".into(),
        resume: None,
        agent: Some(AgentHello {
            session: session.into(),
            token: token.into(),
            concurrent: false,
        }),
    });
    mux.send_rpc(&RpcMessage::Request { id: 1, req }.encode())
        .unwrap();
    let r = match RpcMessage::decode(&rx.recv().await.unwrap()).unwrap() {
        RpcMessage::Response { id: 1, result } => result,
        other => panic!("{other:?}"),
    };
    (mux, rx, r)
}

async fn agent_req(mux: &Mux, rx: &mut RpcReceiver, id: u64, req: Request) -> Result<Response, ProtoError> {
    mux.send_rpc(&RpcMessage::Request { id, req }.encode())
        .unwrap();
    loop {
        match RpcMessage::decode(&rx.recv().await.unwrap()).unwrap() {
            RpcMessage::Response { id: got, result } if got == id => return result,
            RpcMessage::Notify(n) => panic!("agent connections get no notifications: {n:?}"),
            _ => continue,
        }
    }
}

async fn call(mux: &Mux, rx: &mut RpcReceiver, id: u64, tool: &str, args: &str) -> meninx_proto::AgentToolResult {
    match agent_req(
        mux,
        rx,
        id,
        Request::AgentCall {
            tool: tool.into(),
            args: args.into(),
        },
    )
    .await
    {
        Ok(Response::AgentResult(r)) => r,
        other => panic!("{other:?}"),
    }
}

fn env_of(env: &[(String, String)], k: &str) -> Option<String> {
    env.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_specs_carry_the_bridge() {
    let dir = tmp_dir("bridge-specs");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let bin = dir.join("bin");
    let server = bridged_server(&data, &bin);
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let cfg = c.configurations().await.unwrap().remove(0);
    // A configuration server named like the bridge's is left out (the name is reserved).
    c.update_configuration(ConfigurationInfo {
        mcp_servers: vec![McpServerInfo {
            name: "meninx-bridge".into(),
            command: "node".into(),
            args: vec!["shadow.js".into()],
            env: Vec::new(),
        }],
        instructions: "Be brief.".into(),
        ..cfg
    })
    .await
    .unwrap();
    let repo_id = c
        .register_repo(&repo.display().to_string())
        .await
        .unwrap()
        .id;
    let ctx = server.authorize(server.user()).unwrap();
    for provider in ["claude", "codex", "shell"] {
        let (s, _) = c
            .create_session(new_session(provider, Some(repo_id.clone()), Vec::new()))
            .await
            .unwrap();
        let spec = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
        let token = env_of(&spec.env, TOKEN_ENV).expect("token env");
        assert_eq!(token.len(), 32);
        assert_eq!(env_of(&spec.env, SESSION_ENV).as_deref(), Some(s.id.as_str()));
        assert_eq!(env_of(&spec.env, SOCKET_ENV).as_deref(), Some(FAKE_SOCKET));
        // The same token on every launch of the session (until the daemon restarts).
        let again = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
        assert_eq!(env_of(&again.env, TOKEN_ENV), Some(token.clone()));
        let scratch = data.join("sessions").join(&s.id).join("agent");
        match provider {
            "claude" => {
                let mcp: serde_json::Value = serde_json::from_str(
                    &std::fs::read_to_string(scratch.join("mcp.json")).unwrap(),
                )
                .unwrap();
                let meninx = &mcp["mcpServers"]["meninx-bridge"];
                assert_eq!(meninx["command"], bin.join("meninx-server-fake").display().to_string());
                assert_eq!(meninx["args"], serde_json::json!(["mcp"]));
                assert_eq!(meninx["env"][TOKEN_ENV], token.as_str());
                assert_eq!(meninx["env"][SESSION_ENV], s.id.as_str());
                assert_eq!(mcp["mcpServers"].as_object().unwrap().len(), 1, "{mcp}");
                let text = std::fs::read_to_string(scratch.join("instructions.md")).unwrap();
                assert!(text.starts_with("Be brief.\n\n## Meninx\n"), "{text}");
            }
            "codex" => {
                let meninx = spec
                    .args
                    .iter()
                    .find(|a| a.starts_with("mcp_servers.meninx-bridge="))
                    .expect("Meninx mcp override");
                assert!(meninx.contains(r#"args=["mcp"]"#) && meninx.contains(&token), "{meninx}");
                assert!(!spec.args.iter().any(|a| a.contains("shadow.js")));
                assert!(spec.args.iter().any(|a| a.starts_with("developer_instructions=")
                    && a.contains("## Meninx")));
            }
            _ => {
                // A plain shell gets the env vars only.
                assert!(!scratch.join("mcp.json").exists());
            }
        }
        c.delete_session(&s.id, true, true).await.unwrap();
        // A deleted session's token no longer opens a bridge connection.
        let (_m, _rx, r) = agent_conn(&server, &s.id, &token).await;
        assert_eq!(r.unwrap_err().id, "unauthorized");
    }
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_connection_tools_and_app_round_trip() {
    let dir = tmp_dir("bridge-agent");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = bridged_server(&data, &dir.join("bin"));
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app
        .register_repo(&repo.display().to_string())
        .await
        .unwrap()
        .id;
    let (s, _) = app
        .create_session(new_session("shell", Some(repo_id), Vec::new()))
        .await
        .unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let spec = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
    let token = env_of(&spec.env, TOKEN_ENV).unwrap();

    // Wrong token / another session's id: refused.
    let (_m, _rx, r) = agent_conn(&server, &s.id, "nope").await;
    assert_eq!(r.unwrap_err().id, "unauthorized");
    let (_m, _rx, r) = agent_conn(&server, "other", &token).await;
    assert_eq!(r.unwrap_err().id, "unauthorized");

    let (mux, mut rx, r) = agent_conn(&server, &s.id, &token).await;
    assert!(matches!(r, Ok(Response::Welcome(_))), "{r:?}");
    let tools = match agent_req(&mux, &mut rx, 2, Request::AgentTools).await {
        Ok(Response::AgentTools(t)) => t,
        other => panic!("{other:?}"),
    };
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "meninx_session",
            "meninx_show_message",
            "meninx_list_related_sessions",
            "meninx_create_child_session",
            "meninx_add_work_targets",
            "meninx_group_sessions",
            "meninx_send_to_session",
            "meninx_read_session",
            "meninx_sent_messages",
            "meninx_wait_session",
            "meninx_terminal_list",
            "meninx_terminal_read",
            "meninx_terminal_input",
            "meninx_merge_child",
            "meninx_request_write_access",
            "meninx_release_write_access",
            "meninx_widget",
            "meninx_canvas",
            "meninx_profile_get",
            "meninx_profile_edit",
            "meninx_profile_secret",
            "meninx_sync_from_parent",
            "meninx_browser_list",
            "meninx_browser_open",
            "meninx_browser_read",
            "meninx_browser_act",
            "meninx_browser_screenshot",
            "meninx_explorer_open_via",
            "meninx_open_file",
        ]
    );
    for t in &tools {
        let schema: serde_json::Value = serde_json::from_str(&t.input_schema).unwrap();
        assert_eq!(schema["type"], "object");
    }
    // Only agent.* requests.
    let e = agent_req(&mux, &mut rx, 3, Request::SessionList).await.unwrap_err();
    assert_eq!(e.id, "bad-request");

    let r = call(&mux, &mut rx, 4, "meninx_session", "{}").await;
    assert!(!r.is_error, "{}", r.text);
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!(v["id"], s.id.as_str());
    assert_eq!(v["mode"], "workspace");
    assert_eq!(v["repositories"][0]["name"], "repo");
    let r = call(&mux, &mut rx, 5, "nope", "{}").await;
    assert!(r.is_error && r.text.contains("unknown tool"), "{}", r.text);
    let r = call(&mux, &mut rx, 6, "meninx_show_message", "{}").await;
    assert!(r.is_error && r.text.contains("message"), "{}", r.text);

    // An app carries out meninx_show_message: it gets the request and its answer goes back.
    let mut events = app.events().unwrap();
    let app2 = app.clone();
    let sid = s.id.clone();
    let answering = tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest {
                request,
                session,
                tool,
                args,
            }) = e
            {
                assert_eq!((session.as_str(), tool.as_str()), (sid.as_str(), "meninx_show_message"));
                let v: serde_json::Value = serde_json::from_str(&args).unwrap();
                app2.agent_reply(request, Ok(format!("shown: {}", v["message"].as_str().unwrap())))
                    .await
                    .unwrap();
                return;
            }
        }
    });
    let r = call(&mux, &mut rx, 7, "meninx_show_message", r#"{"message":"Build is green."}"#).await;
    assert_eq!((r.is_error, r.text.as_str()), (false, "shown: Build is green."));
    answering.await.unwrap();

    // No app connected: refused at once instead of waiting.
    drop(app);
    let closed = wait_until(Duration::from_secs(5), || ctx.subscriber_count() == 0).await;
    assert!(closed, "the app's subscription ended");
    let r = call(&mux, &mut rx, 8, "meninx_show_message", r#"{"message":"x"}"#).await;
    assert!(r.is_error && r.text.contains("no Meninx window"), "{}", r.text);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `meninx_profile_get` / `meninx_profile_edit`: an agent changes its session's profile, checked
/// against the files as they are then; the app is told; the history records it and restores.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_tools_edit_with_checks() {
    let dir = tmp_dir("bridge-profile");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = bridged_server(&data, &dir.join("bin"));
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (s, _) = app
        .create_session(new_session("shell", Some(repo_id), Vec::new()))
        .await
        .unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let spec = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
    let token = env_of(&spec.env, TOKEN_ENV).unwrap();
    let (mux, mut rx, r) = agent_conn(&server, &s.id, &token).await;
    assert!(matches!(r, Ok(Response::Welcome(_))), "{r:?}");
    let mut events = app.events().unwrap();

    let r = call(&mux, &mut rx, 2, "meninx_profile_get", "{}").await;
    assert!(!r.is_error, "{}", r.text);
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!(v["profile"]["slug"], "default");
    let rev0 = v["instructions"]["rev"].as_str().unwrap().to_owned();

    // Write the instructions and add a skill in one call.
    let args = serde_json::json!({
        "reason": "Save the build rule",
        "ops": [
            {"op": "write", "path": "instructions.md", "rev": rev0, "content": "Use pnpm.\nRun tests.\n"},
            {"op": "write", "path": "skills/build/SKILL.md", "content": "---\nname: build\ndescription: Builds it\n---\nRun pnpm build.\n"},
        ],
    });
    let r = call(&mux, &mut rx, 3, "meninx_profile_edit", &args.to_string()).await;
    assert!(!r.is_error, "{}", r.text);
    let seen = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::ConfigurationEdited { slug, session, summary, files, .. }) = e {
                return (slug, session, summary, files);
            }
        }
        panic!("events ended");
    })
    .await
    .unwrap();
    assert_eq!(seen.0, "default");
    assert_eq!(seen.1, s.id);
    assert_eq!(seen.2, "Save the build rule");
    assert_eq!(seen.3, ["instructions.md", "skills/build/SKILL.md"]);
    let c = app.configurations().await.unwrap().into_iter().find(|c| c.slug == "default").unwrap();
    assert_eq!(c.instructions, "Use pnpm.\nRun tests.\n");
    assert_eq!(c.skills.len(), 1);

    // Another session's write based on the old revision: refused, current text returned.
    let stale = serde_json::json!({
        "reason": "x",
        "ops": [{"op": "write", "path": "instructions.md", "rev": rev0, "content": "Use npm."}],
    });
    let r = call(&mux, &mut rx, 4, "meninx_profile_edit", &stale.to_string()).await;
    assert!(r.is_error && r.text.contains("changed since you read it") && r.text.contains("Run tests."), "{}", r.text);
    // A patch of text that is gone: refused; a patch of other text: applied.
    let gone = r#"{"reason":"x","ops":[{"op":"patch","path":"instructions.md","old":"Use npm.","new":"y"}]}"#;
    let r = call(&mux, &mut rx, 5, "meninx_profile_edit", gone).await;
    assert!(r.is_error && r.text.contains("not found"), "{}", r.text);
    let fine = r#"{"reason":"Pin pnpm","ops":[{"op":"patch","path":"instructions.md","old":"Use pnpm.","new":"Use pnpm 9."}]}"#;
    let r = call(&mux, &mut rx, 6, "meninx_profile_edit", fine).await;
    assert!(!r.is_error, "{}", r.text);
    let r = call(&mux, &mut rx, 7, "meninx_profile_edit", r#"{"reason":"x","ops":[{"op":"write","path":"../x","content":""}]}"#).await;
    assert!(r.is_error, "{}", r.text);
    let r = call(&mux, &mut rx, 8, "meninx_profile_edit", r#"{"ops":[]}"#).await;
    assert!(r.is_error && r.text.contains("reason"), "{}", r.text);
    let r = call(&mux, &mut rx, 9, "meninx_profile_get", r#"{"path":"instructions.md"}"#).await;
    assert!(r.text.contains("Use pnpm 9."), "{}", r.text);

    // Memory: one topic per file with an index line; listed by meninx_profile_get.
    let bare = r#"{"reason":"x","ops":[{"op":"write","path":"memory/deploy.md","content":"host x"}]}"#;
    let r = call(&mux, &mut rx, 10, "meninx_profile_edit", bare).await;
    assert!(r.is_error && r.text.contains("description"), "{}", r.text);
    let remember = serde_json::json!({
        "reason": "Remember the deploy target",
        "ops": [{"op": "write", "path": "memory/deploy.md", "content": "---\nname: deploy\ndescription: where the docs site is deployed\n---\nhost x; login in ~/.env (DEPLOY_PASSWORD)\n"}],
    });
    let r = call(&mux, &mut rx, 11, "meninx_profile_edit", &remember.to_string()).await;
    assert!(!r.is_error, "{}", r.text);
    let r = call(&mux, &mut rx, 12, "meninx_profile_get", "{}").await;
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!(
        v["memory"],
        serde_json::json!([{"path": "memory/deploy.md", "description": "where the docs site is deployed"}])
    );

    // Secrets: imported from the user's file without the value reaching the agent, kept outside
    // the profile's files and history, in the session's environment from its next start.
    let env_file = dir.join("user.env");
    std::fs::write(&env_file, "OTHER=x\n249_PASSWORD=pa55=word\n").unwrap();
    let bad = serde_json::json!({"action": "import", "file": env_file, "keys": [{"key": "249_PASSWORD"}]});
    let r = call(&mux, &mut rx, 20, "meninx_profile_secret", &bad.to_string()).await;
    assert!(r.is_error && r.text.contains("SERVER_249_PASSWORD"), "{}", r.text);
    let import = serde_json::json!({"action": "import", "file": env_file, "keys": [{"key": "249_PASSWORD", "name": "SERVER_PASSWORD"}]});
    let r = call(&mux, &mut rx, 21, "meninx_profile_secret", &import.to_string()).await;
    assert!(!r.is_error, "{}", r.text);
    assert!(!r.text.contains("pa55"), "{}", r.text);
    let r = call(&mux, &mut rx, 22, "meninx_profile_secret", r#"{"action":"set","name":"API_TOKEN","value":"tok"}"#).await;
    assert!(!r.is_error, "{}", r.text);
    let r = call(&mux, &mut rx, 23, "meninx_profile_secret", "{}").await;
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!(v["names"], serde_json::json!(["API_TOKEN", "SERVER_PASSWORD"]));
    assert!(!r.text.contains("pa55") && !r.text.contains("tok\""), "{}", r.text);
    let spec = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
    assert_eq!(env_of(&spec.env, "SERVER_PASSWORD").as_deref(), Some("pa55=word"));
    let r = call(&mux, &mut rx, 24, "meninx_profile_get", "{}").await;
    assert!(!r.text.contains("pa55"), "not a profile file: {}", r.text);
    let r = call(&mux, &mut rx, 25, "meninx_profile_secret", r#"{"action":"delete","name":"API_TOKEN"}"#).await;
    assert!(!r.is_error, "{}", r.text);
    let spec = ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap();
    assert_eq!(env_of(&spec.env, "API_TOKEN"), None);
    // The profiles page: the same store through `secret.*`, names only, typed errors.
    assert_eq!(app.secret_names("default").await.unwrap(), ["SERVER_PASSWORD"]);
    let e = app.secret_set("default", "9X", "v").await.unwrap_err();
    assert_eq!(e.id, "invalid-secret-name");
    let e = app.secret_set("default", "PATH", "v").await.unwrap_err();
    assert_eq!(e.id, "reserved-secret-name");
    let names = app.secret_set("default", "UI_TOKEN", "u").await.unwrap();
    assert_eq!(names, ["SERVER_PASSWORD", "UI_TOKEN"]);
    let file = env_file.display().to_string();
    let e = app.secret_import("default", &file, vec![("NOPE".into(), "NOPE".into())]).await.unwrap_err();
    assert_eq!(e.id, "secret-key-missing");
    let names = app.secret_import("default", &file, vec![("OTHER".into(), "OTHER".into())]).await.unwrap();
    assert_eq!(names, ["OTHER", "SERVER_PASSWORD", "UI_TOKEN"]);
    assert_eq!(app.secret_delete("default", "UI_TOKEN").await.unwrap(), ["OTHER", "SERVER_PASSWORD"]);
    assert_eq!(app.secret_delete("default", "UI_TOKEN").await.unwrap_err().id, "secret-not-found");

    // History: the agent's changes with session and reason; restore the first version.
    let h = app.configuration_history("default", 50).await.unwrap();
    assert_eq!(h[0].files, ["memory/deploy.md"]);
    assert_eq!(h[1].source, "agent");
    assert_eq!(h[1].summary, "Pin pnpm");
    assert_eq!(h[1].session.as_deref(), Some(s.id.as_str()));
    assert_eq!(h[2].files, ["instructions.md", "skills/build/SKILL.md"]);
    let first = h.last().unwrap().id.clone();
    let c = app.restore_configuration("default", &first).await.unwrap();
    assert_eq!(c.instructions, "");
    assert!(c.skills.is_empty());
    assert_eq!(app.configuration_history("default", 50).await.unwrap()[0].source, "restore");
    let r = call(&mux, &mut rx, 13, "meninx_profile_get", "{}").await;
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!(v["memory"], serde_json::json!([]), "the restore took the memory back too");
    let r = call(&mux, &mut rx, 26, "meninx_profile_secret", "{}").await;
    assert!(r.text.contains("SERVER_PASSWORD"), "secrets are not in the history: {}", r.text);
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `meninx-server mcp` (the real binary) against a real daemon: initialize, tools/list,
/// tools/call, with the env a session's agent CLI would pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_stdio_against_a_daemon() {
    let dir = tmp_dir("bridge-mcp");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let bin_dir = dir.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    // A fake `claude` first on the daemon's PATH: creating a workspace session generates its
    // launch files (with the bridge) without running anything.
    fake_exe(&bin_dir, "claude");
    let path = std::env::join_paths(
        std::iter::once(bin_dir.clone()).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )),
    )
    .unwrap();
    let exe = env!("CARGO_BIN_EXE_meninx-server");
    let c = Client::connect(
        LocalChild::new(exe)
            .env("MENINX_DATA_DIR", data.display().to_string())
            .env("MENINX_SERVER_IDLE_EXIT_SECS", "60")
            .env("PATH", path.to_string_lossy().into_owned()),
        opts(),
    )
    .await
    .unwrap();
    let repo_id = c
        .register_repo(&repo.display().to_string())
        .await
        .unwrap()
        .id;
    let (s, _) = c
        .create_session(new_session("claude", None, vec![repo_id]))
        .await
        .unwrap();
    let mcp: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(data.join("sessions").join(&s.id).join("agent").join("mcp.json"))
            .unwrap(),
    )
    .unwrap();
    let meninx = &mcp["mcpServers"]["meninx-bridge"];
    // Agents run the daemon's copy of the program (`bridge::stable_exe`), not the build output.
    let command = Path::new(meninx["command"].as_str().unwrap());
    assert!(meninx_core::same_path(command.parent().unwrap(), &data.join("bin")), "{command:?}");
    assert_eq!(std::fs::read(command).unwrap(), std::fs::read(exe).unwrap());

    let mut cmd = tokio::process::Command::new(meninx["command"].as_str().unwrap());
    cmd.args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in meninx["env"].as_object().unwrap() {
        cmd.env(k, v.as_str().unwrap());
    }
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    // Writes one message; reads the answer unless it is a notification (no id).
    let mut ask = async |msg: serde_json::Value| -> serde_json::Value {
        stdin
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .unwrap();
        if msg.get("id").is_none() {
            return serde_json::Value::Null;
        }
        let line = tokio::time::timeout(Duration::from_secs(20), out.next_line())
            .await
            .expect("mcp answer in time")
            .unwrap()
            .expect("mcp output");
        serde_json::from_str(&line).unwrap()
    };
    let init = ask(serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}))
    .await;
    assert_eq!(init["result"]["serverInfo"]["name"], "meninx-bridge");
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    // Notifications get no answer: the next line answers the next request.
    ask(serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await;
    let list = ask(serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools[0]["name"], "meninx_session");
    assert_eq!(tools[0]["inputSchema"]["type"], "object");
    let r = ask(serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
        "params":{"name":"meninx_session","arguments":{}}}))
    .await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    let v: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!((v["id"].as_str(), v["mode"].as_str()), (Some(s.id.as_str()), Some("workspace")));
    let r = ask(serde_json::json!({"jsonrpc":"2.0","id":4,"method":"nope"})).await;
    assert_eq!(r["error"]["code"], -32601);
    drop(ask);
    drop(stdin);
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("mcp exits when stdin closes")
        .unwrap();
    assert!(status.success());

    // `meninx-server hook` (the real binary) as Claude Code runs it: stdin = the hook input,
    // the session env; no opinion = nothing printed, exit 0; the daemon notifies the activity.
    let mut events = c.events().unwrap();
    let hook = async |event: &str, input: &str, with_env: bool| -> (i32, String) {
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args(["hook", "--provider", "claude", event])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for k in [SESSION_ENV, TOKEN_ENV, SOCKET_ENV] {
            cmd.env_remove(k);
        }
        if with_env {
            for (k, v) in meninx["env"].as_object().unwrap() {
                cmd.env(k, v.as_str().unwrap());
            }
        }
        let mut child = cmd.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).await.unwrap();
        drop(stdin);
        let out = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
            .await
            .expect("hook exits in time")
            .unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    assert_eq!(hook("UserPromptSubmit", r#"{"prompt":"x"}"#, true).await, (0, String::new()));
    let working = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::Activity { session, activity }) = e
                && session == s.id
            {
                return activity;
            }
        }
        panic!("events ended");
    })
    .await
    .expect("activity notified");
    assert_eq!(working, meninx_proto::AgentActivity::Working);
    // Inside the session folder: no opinion (outside it the write guard asks the user).
    let inside = format!("{}/a.rs", s.root.replace('\\', "/"));
    let edit = serde_json::json!({"tool_name": "Write", "tool_input": {"file_path": inside}}).to_string();
    let edit = edit.as_str();
    assert_eq!(hook("PreToolUse", edit, true).await, (0, String::new()));
    // Without the session env (or with nothing Meninx uses): no opinion, never an error.
    assert_eq!(hook("PreToolUse", edit, false).await, (0, String::new()));
    assert_eq!(hook("Nope", "{}", true).await, (0, String::new()));
    // Usage errors exit 1, not 2 (a CLI reads a hook's exit code 2 as "block").
    let usage = tokio::process::Command::new(exe).output().await.unwrap();
    assert_eq!(usage.status.code(), Some(1));

    c.delete_session(&s.id, true, true).await.unwrap();
    c.shutdown_server().await.unwrap();
    drop(c);
    let _ = wait_until(Duration::from_secs(10), || !data.join("meninx-server.pid").exists()).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hooks through an agent connection: the activity follows the turn (prompt -> working,
/// permission prompt -> needs input, the user's answer typed in the terminal -> working,
/// stop -> idle), apps are notified, `SessionInfo.activity` shows it while the process runs;
/// no rule refuses anything yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hooks_drive_the_activity() {
    use meninx_proto::{AgentActivity, AgentHookEvent};
    let dir = tmp_dir("bridge-hooks");
    let repo = dir.join("repo");
    init_repo(&repo);
    let server = bridged_server(&dir.join("data"), &dir.join("bin"));
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let mut events = app.events().unwrap();
    let repo_id = app
        .register_repo(&repo.display().to_string())
        .await
        .unwrap()
        .id;
    let mut ns = new_session("shell", Some(repo_id), Vec::new());
    ns.start = true;
    let (s, _) = app.create_session(ns).await.unwrap();
    let ctx = server.authorize(server.user()).unwrap();
    let token = env_of(
        &ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap().env,
        TOKEN_ENV,
    )
    .unwrap();
    let (mux, mut rx, r) = agent_conn(&server, &s.id, &token).await;
    assert!(r.is_ok());
    let mut id = 10;
    let mut hook = async |event: AgentHookEvent| {
        id += 1;
        match agent_req(&mux, &mut rx, id, Request::AgentHook { event }).await {
            Ok(Response::AgentHookDecision(d)) => d,
            other => panic!("{other:?}"),
        }
    };
    let mut next_activity = async || {
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(e) = events.next().await {
                if let ClientEvent::Notify(Notify::Activity { activity, .. }) = e {
                    return activity;
                }
            }
            panic!("events ended");
        })
        .await
        .expect("activity notified")
    };
    let info = async || {
        app.sessions()
            .await
            .unwrap()
            .into_iter()
            .find(|x| x.id == s.id)
            .unwrap()
            .activity
    };

    assert_eq!(info().await, AgentActivity::Unknown, "nothing reported yet");
    assert_eq!(hook(AgentHookEvent::SessionStart { conversation: None, transcript: None }).await, None);
    assert_eq!(next_activity().await, AgentActivity::Idle);
    assert_eq!(hook(AgentHookEvent::PromptSubmitted { prompt: None }).await, None);
    assert_eq!(next_activity().await, AgentActivity::Working);
    let edit = AgentHookEvent::PreEdit {
        tool: "Write".into(),
        paths: vec!["a.rs".into()],
    };
    assert_eq!(hook(edit).await, None, "no rule refuses edits yet");
    assert_eq!(hook(AgentHookEvent::NeedsInput { permission: true }).await, None);
    assert_eq!(next_activity().await, AgentActivity::NeedsInput);
    assert_eq!(info().await, AgentActivity::NeedsInput);
    // The user answers in the terminal.
    app.write(&s.id, b"1".to_vec()).await.unwrap();
    assert_eq!(next_activity().await, AgentActivity::Working);
    assert_eq!(hook(AgentHookEvent::Stopped).await, None);
    assert_eq!(next_activity().await, AgentActivity::Idle);
    assert_eq!(info().await, AgentActivity::Idle);
    // Automatic title (docs/session-titles.md): created without a title, so the first prompt
    // with text names the session (the shell provider: the default, final at once).
    let title = async || {
        app.sessions().await.unwrap().into_iter().find(|x| x.id == s.id).unwrap().title
    };
    assert_eq!(title().await, "Shell · repo", "the default title");
    let prompt = |p: &str| AgentHookEvent::PromptSubmitted { prompt: Some(p.into()) };
    assert_eq!(hook(prompt("  \n")).await, None);
    assert_eq!(title().await, "Shell · repo", "an empty prompt names nothing");
    assert_eq!(hook(prompt("세션 목록 정렬 고쳐줘. 핀 고정이 안 돼요")).await, None);
    assert_eq!(title().await, "세션 목록 정렬 고쳐줘");
    assert_eq!(hook(prompt("another request")).await, None);
    assert_eq!(title().await, "세션 목록 정렬 고쳐줘", "only the first prompt");
    let on_disk = std::fs::read_to_string(dir.join("data").join("sessions.json")).unwrap();
    assert!(!on_disk.contains("auto_title"), "final: not stored");
    // A stopped process reports nothing.
    app.stop_session(&s.id).await.unwrap();
    let mut unknown = false;
    for _ in 0..50 {
        if info().await == AgentActivity::Unknown {
            unknown = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(unknown, "activity resets when the process ends");
    app.delete_session(&s.id, true, true).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// `account.integration`: a Codex account gets Meninx's hooks in its `hooks.json` (install /
/// status / uninstall); a Claude account gets Meninx's folders trusted in its `.claude.json`,
/// kept current when a repository is registered; without a daemon (no hook program) no hooks
/// are installed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_integration() {
    use meninx_client::{IntegrationAction as A, IntegrationState as S};
    let dir = tmp_dir("bridge-integration");
    let data = dir.join("data");
    let server = bridged_server(&data, &dir.join("bin"));
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let providers = c.providers(false).await.unwrap();
    let caps = |id: &str| providers.iter().find(|p| p.id == id).unwrap().caps.integration;
    assert!(caps("codex") && caps("claude"));
    let codex = c.create_account("codex", "Work").await.unwrap();
    let claude = c.create_account("claude", "Work").await.unwrap();
    assert_eq!(c.account_integration("claude", Some(&claude.slug), A::Status).await.unwrap().state, S::Missing);
    assert_eq!(c.account_integration("codex", Some(&codex.slug), A::Status).await.unwrap().state, S::Missing);
    // Sessions show whether their writes are guarded (docs/write-guard.md): a Codex account
    // without the integration is not; Claude injects its hooks per session.
    let session_of = |provider: &str, account: &str| NewSession {
        account: Some(account.into()),
        ..new_session(provider, None, vec![])
    };
    let (cs, _) = c.create_session(session_of("codex", &codex.slug)).await.unwrap();
    let (ls, _) = c.create_session(session_of("claude", &claude.slug)).await.unwrap();
    assert!(cs.unguarded && !ls.unguarded);
    let unguarded = async |id: &str| c.sessions().await.unwrap().into_iter().find(|s| s.id == id).unwrap().unguarded;
    // Windows: a sandbox counts as set up, so install never starts the real (UAC) setup here.
    let home = data.join("accounts").join("codex").join(&codex.slug);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[windows]\nsandbox = \"unelevated\"\n").unwrap();
    let i = c.account_integration("codex", Some(&codex.slug), A::Install).await.unwrap();
    assert!(!unguarded(&cs.id).await);
    assert_eq!((i.state, i.approve_with.as_deref()), (S::Installed, Some("/hooks")));
    let hooks = data.join("accounts").join("codex").join(&codex.slug).join("hooks.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&hooks).unwrap()).unwrap();
    let cmd = v["hooks"]["Stop"][0]["hooks"][0]["command"].as_str().unwrap();
    assert!(cmd.contains("meninx-server-fake hook --provider codex Stop"), "{cmd}");
    let i = c.account_integration("codex", Some(&codex.slug), A::Uninstall).await.unwrap();
    assert_eq!(i.state, S::Missing);
    assert!(unguarded(&cs.id).await);

    // Claude Code: the data folder trusted; a repository registered afterwards is added.
    let i = c.account_integration("claude", Some(&claude.slug), A::Install).await.unwrap();
    assert_eq!((i.state, i.approve_with), (S::Installed, None));
    assert!(!unguarded(&ls.id).await, "its hooks come per session");
    let cfg = data.join("accounts").join("claude").join(&claude.slug).join(".claude.json");
    let trusted = |p: &Path| {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        let k = p.display().to_string().replace('\\', "/");
        let k = k.strip_prefix("//?/").unwrap_or(&k).to_owned();
        v["projects"].as_object().unwrap().iter().any(|(e, x)| e.eq_ignore_ascii_case(&k) && x["hasTrustDialogAccepted"] == true)
    };
    assert!(trusted(&data), "{}", std::fs::read_to_string(&cfg).unwrap());
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    common::init_repo(&repo);
    let r = c.register_repo(&repo.display().to_string()).await.unwrap();
    assert!(trusted(Path::new(&r.path)), "{}", std::fs::read_to_string(&cfg).unwrap());
    assert_eq!(c.account_integration("claude", Some(&claude.slug), A::Status).await.unwrap().state, S::Installed);
    let i = c.account_integration("claude", Some(&claude.slug), A::Uninstall).await.unwrap();
    assert_eq!(i.state, S::Missing);
    assert!(!trusted(&data));
    drop(c);

    // No daemon: nothing to point the hooks at.
    let plain = Server::new(ServerConfig::for_paths(Paths::new(dir.join("data2"))));
    let c = Client::connect(memory(&plain), opts()).await.unwrap();
    let a = c.create_account("codex", "Work").await.unwrap();
    assert_eq!(
        c.account_integration("codex", Some(&a.slug), A::Install).await.unwrap_err().id,
        "bad-request"
    );
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The write guard (`docs/write-guard.md`): tool hooks that write inside the session pass
/// without a question; another checkout, another branch or another folder asks the user per
/// folder (refused -> the agent gets the reason; allowed for the session -> kept, and covers
/// everything below that folder).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn write_guard_asks_per_folder() {
    use meninx_proto::AgentHookEvent;
    let dir = tmp_dir("bridge-write-guard");
    outside_system_temp(&dir);
    let repo = dir.join("repo");
    init_repo(&repo);
    let other = dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let server = bridged_server(&dir.join("data"), &dir.join("bin"));
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (s, _) = app.create_session(new_session("shell", None, vec![repo_id])).await.unwrap();
    let wt = s.repos[0].path.clone();
    let ctx = server.authorize(server.user()).unwrap();
    let token = env_of(
        &ctx.launch_spec(&ctx.resolve_session(&s.id).unwrap()).unwrap().env,
        TOKEN_ENV,
    )
    .unwrap();
    let (mux, mut rx, r) = agent_conn(&server, &s.id, &token).await;
    assert!(r.is_ok());

    // The app answers approval questions from a script and records them.
    let answers = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::<Result<String, String>>::new()));
    let asked = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let mut events = app.events().unwrap();
    let (app2, answers2, asked2) = (app.clone(), answers.clone(), asked.clone());
    tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, tool, args, .. }) = e
                && tool == meninx_proto::APPROVAL_REQUEST
            {
                asked2.lock().unwrap().push(serde_json::from_str(&args).unwrap());
                let a = answers2.lock().unwrap().pop_front().unwrap_or(Err("no answer".into()));
                let _ = app2.agent_reply(request, a).await;
            }
        }
    });
    let mut id = 10;
    let mut hook = async |event: AgentHookEvent| {
        id += 1;
        match agent_req(&mux, &mut rx, id, Request::AgentHook { event }).await {
            Ok(Response::AgentHookDecision(d)) => d,
            other => panic!("{other:?}"),
        }
    };
    let shell = |command: &str, cwd: &str| AgentHookEvent::PreShell {
        tool: "Bash".into(),
        command: command.into(),
        cwd: Some(cwd.into()),
    };
    let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
    let repo_s = fwd(&repo);

    // Inside: the worktree on its own branch, the session folder, reads anywhere.
    assert_eq!(hook(shell("git commit -am x && git push -u origin HEAD", &wt)).await, None);
    assert_eq!(hook(shell("echo a > notes.md && git -C ../.. status", &s.root)).await, None);
    assert_eq!(hook(shell(&format!("cd {repo_s} && git log --oneline -3"), &s.root)).await, None);
    assert!(asked.lock().unwrap().is_empty());

    // The original checkout: asked for its folder; refused -> the agent is told.
    answers.lock().unwrap().push_back(Err("refused".into()));
    let deny = hook(shell(&format!("cd {repo_s} && git merge --no-ff meninx/x"), &s.root)).await;
    let deny = deny.expect("refused");
    assert!(deny.contains(&repo_s) && deny.contains("refused"), "{deny}");
    {
        let a = asked.lock().unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0]["capability"], "folder.write");
        assert_eq!(a[0]["target"].as_str(), Some(repo_s.as_str()));
        let title = format!("{repo_s} · git merge");
        assert_eq!(a[0]["target_title"].as_str(), Some(title.as_str()));
        assert!(a[0]["detail"].as_str().unwrap().contains("git merge"), "{}", a[0]);
    }

    // Another branch from the session's own worktree: the same folder (the repository).
    answers.lock().unwrap().push_back(Ok("session".into()));
    assert_eq!(hook(shell("git push origin HEAD:main", &wt)).await, None);
    assert_eq!(asked.lock().unwrap().len(), 2);
    assert!(asked.lock().unwrap()[1]["detail"].as_str().unwrap().contains("branch main"));
    // Kept for the session, for that kind of write only: pushing again (any branch, from the
    // folder or below it) is not asked; another kind of write there is.
    assert_eq!(hook(shell("git push origin HEAD:release", &wt)).await, None);
    assert_eq!(hook(shell(&format!("cd {repo_s} && git push origin main"), &s.root)).await, None);
    assert_eq!(asked.lock().unwrap().len(), 2);
    let kept = app.approval_list().await.unwrap();
    assert_eq!(kept.len(), 1);
    let title = format!("{repo_s} · git push");
    assert_eq!((kept[0].capability.as_str(), kept[0].target_title.as_str()), ("folder.write", title.as_str()));
    // A new worktree of the repository is another kind of write: asked although `git push`
    // is allowed there.
    answers.lock().unwrap().push_back(Err("refused".into()));
    let deny = hook(shell("git worktree add -b meninx/x-2 ../x-2 origin/main", &wt)).await.expect("refused");
    assert!(deny.contains("meninx_create_child_session"), "{deny}");
    assert_eq!(asked.lock().unwrap().len(), 3);
    assert!(asked.lock().unwrap()[2]["detail"].as_str().unwrap().contains("git worktree add"));
    answers.lock().unwrap().push_back(Ok("session".into()));
    let edit = AgentHookEvent::PreEdit { tool: "Write".into(), paths: vec![format!("{repo_s}/src/a.rs")] };
    assert_eq!(hook(edit).await, None);
    assert_eq!(asked.lock().unwrap().len(), 4);
    let edit = AgentHookEvent::PreEdit { tool: "Write".into(), paths: vec![format!("{repo_s}/src/b.rs")] };
    assert_eq!(hook(edit).await, None);
    assert_eq!(asked.lock().unwrap().len(), 4, "file writes kept for the folder");

    // Another folder is asked for separately.
    answers.lock().unwrap().push_back(Ok("once".into()));
    let edit = AgentHookEvent::PreEdit { tool: "Write".into(), paths: vec![format!("{}/x.txt", fwd(&other))] };
    assert_eq!(hook(edit).await, None);
    let a = asked.lock().unwrap().clone();
    assert_eq!(a.len(), 5);
    assert_eq!(a[4]["target"].as_str(), Some(fwd(&other).as_str()));

    app.delete_session(&s.id, true, true).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Bots (`docs/bots.md`): a bot profile (made with only a name and the kind, filled in later)
/// starts its bot; the bot runs in the folder of every session's workspace without a worktree,
/// nothing is written into that folder, its bridge tools reach every session, the sessions it
/// starts are its workers (with the profile's worker defaults), writing into a session's
/// workspace asks the user (refused without a question when the profile is read-only), and
/// deleting the profile removes the bot but never the workspaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bots_reach_every_session() {
    use meninx_proto::{AgentHookEvent, BotWritePolicy};
    let dir = tmp_dir("bridge-bots");
    outside_system_temp(&dir);
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = bridged_server(&data, &dir.join("bin"));
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (w, _) = app.create_session(new_session("shell", None, vec![repo_id.clone()])).await.unwrap();

    // A bot profile: only a name and the kind; the server fills in the rest.
    let profile = app.create_configuration_kind("Watcher", true).await.unwrap();
    let b = profile.bot.clone().expect("a bot profile");
    assert!(!b.avatar.is_empty() && b.session.is_none());
    assert_eq!(b.write_policy, BotWritePolicy::Ask);
    assert!(!b.color.is_empty());
    let plain = app.create_configuration_kind("Plain", false).await.unwrap();
    assert!(plain.bot.is_none());
    // Filled in on the profile page (what it does is the instructions); the bot runs the shell
    // here (no real agent in tests).
    let profile = app
        .update_configuration(ConfigurationInfo {
            bot: Some(meninx_proto::BotInfo {
                provider: "shell".into(),
                ..b
            }),
            instructions: "Watch every session.".into(),
            ..profile
        })
        .await
        .unwrap();
    let bot = app.start_bot(&profile.slug, (80, 24)).await.unwrap();
    assert_eq!(bot.mode, meninx_proto::SessionMode::Bot);
    assert_eq!((bot.title.as_str(), bot.configuration.as_str()), ("Watcher", profile.slug.as_str()));
    assert!(bot.repos.is_empty());
    let workspaces = data.join("workspaces");
    assert!(meninx_core::same_path(Path::new(&bot.root), &workspaces), "{}", bot.root);
    let listed = app.configurations().await.unwrap();
    let listed = listed.iter().find(|c| c.slug == profile.slug).unwrap();
    assert_eq!(listed.bot.as_ref().unwrap().session.as_deref(), Some(bot.id.as_str()));
    // Starting it again is the same bot.
    assert_eq!(app.start_bot(&profile.slug, (80, 24)).await.unwrap().id, bot.id);
    assert!(app.start_bot("default", (80, 24)).await.is_err(), "not a bot profile");

    let ctx = server.authorize(server.user()).unwrap();
    let mut as_claude = ctx.resolve_session(&bot.id).unwrap();
    as_claude.provider = "claude".into();
    let spec = ctx.launch_spec(&as_claude).unwrap();
    assert!(meninx_core::same_path(&spec.cwd, &workspaces));
    // The guidance (with what it does) goes through the instructions, never into the folder.
    assert!(!workspaces.join("CLAUDE.md").exists() && !workspaces.join(".claude").exists());
    let at = spec.args.iter().position(|a| a == "--append-system-prompt-file").expect("instructions");
    let text = std::fs::read_to_string(&spec.args[at + 1]).unwrap();
    assert!(text.contains("Watch every session.") && text.contains("Meninx bot"), "{text}");
    let token = env_of(&spec.env, TOKEN_ENV).unwrap();
    let (mux, mut rx, r) = agent_conn(&server, &bot.id, &token).await;
    assert!(r.is_ok());
    let mut id = 10;
    let mut call = async |tool: &str, args: serde_json::Value| {
        id += 1;
        let req = Request::AgentCall { tool: tool.into(), args: args.to_string() };
        match agent_req(&mux, &mut rx, id, req).await {
            Ok(Response::AgentResult(r)) => {
                (r.is_error, serde_json::from_str(&r.text).unwrap_or(serde_json::Value::String(r.text)))
            }
            other => panic!("{other:?}"),
        }
    };

    // Every session is related to the bot.
    let (e, v) = call("meninx_list_related_sessions", serde_json::json!({})).await;
    assert!(!e, "{v}");
    let row = v["sessions"].as_array().unwrap().iter().find(|x| x["id"] == w.id.as_str()).cloned().unwrap();
    assert_eq!(row["relation"], "session");
    assert!(meninx_core::same_path(Path::new(row["folder"].as_str().unwrap()), Path::new(&w.root)));

    // Workers: the registered repositories it picks, its own agent and an ordinary profile by
    // default, recorded as the bot's; never the bot profile itself.
    let (e, v) = call("meninx_create_child_session", serde_json::json!({"repos": ["nope"]})).await;
    assert!(e && v.as_str().unwrap().contains("nope"), "{v}");
    let (e, v) = call("meninx_create_child_session", serde_json::json!({"title": "Worker", "repos": ["repo"]})).await;
    assert!(!e, "{v}");
    let worker = v["id"].as_str().unwrap().to_owned();
    let sessions = app.sessions().await.unwrap();
    let wi = sessions.iter().find(|x| x.id == worker).unwrap();
    assert_eq!(wi.bot.as_deref(), Some(bot.id.as_str()));
    // Its repository (being created in the background, or done).
    assert_eq!(wi.repos.len() + wi.pending_repos.len(), 1, "{wi:?}");
    assert_eq!(wi.mode, meninx_proto::SessionMode::Workspace);
    assert_eq!((wi.provider.as_str(), wi.configuration.as_str()), ("shell", "default"));
    let (e, v) = call(
        "meninx_create_child_session",
        serde_json::json!({"profile": profile.slug, "title": "W2"}),
    )
    .await;
    assert!(!e, "{v}");
    assert_eq!(v["profile"], "default", "{v}");
    let w2 = v["id"].as_str().unwrap().to_owned();
    let (_, v) = call("meninx_list_related_sessions", serde_json::json!({})).await;
    let row = v["sessions"].as_array().unwrap().iter().find(|x| x["id"] == worker.as_str()).cloned().unwrap();
    assert_eq!(row["relation"], "worker");

    // Writes: its own folder is free; a session's workspace asks the user.
    let asked = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let mut events = app.events().unwrap();
    let (app2, asked2) = (app.clone(), asked.clone());
    tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, tool, args, .. }) = e
                && tool == meninx_proto::APPROVAL_REQUEST
            {
                asked2.lock().unwrap().push(serde_json::from_str(&args).unwrap());
                let _ = app2.agent_reply(request, Err("refused".into())).await;
            }
        }
    });
    let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
    let home = meninx_core::bot_home(&Paths::new(&data), &bot.id);
    let mut hook = async |path: String| {
        id += 1;
        let event = AgentHookEvent::PreEdit { tool: "Write".into(), paths: vec![path] };
        match agent_req(&mux, &mut rx, id, Request::AgentHook { event }).await {
            Ok(Response::AgentHookDecision(d)) => d,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(hook(format!("{}/notes.md", fwd(&home))).await, None);
    assert!(asked.lock().unwrap().is_empty());
    let in_w = format!("{}/x.txt", fwd(Path::new(&w.root)));
    let deny = hook(in_w.clone()).await.expect("refused");
    assert!(deny.contains("bot") && deny.contains("meninx_send_to_session"), "{deny}");
    assert_eq!(asked.lock().unwrap().len(), 1);
    // Read-only: refused without a question. Allowed: no question.
    let set_policy = async |p: BotWritePolicy| {
        let c = app.configurations().await.unwrap().into_iter().find(|c| c.slug == profile.slug).unwrap();
        let b = c.bot.clone().unwrap();
        app.update_configuration(ConfigurationInfo {
            bot: Some(meninx_proto::BotInfo { write_policy: p, ..b }),
            ..c
        })
        .await
        .unwrap();
    };
    set_policy(BotWritePolicy::ReadOnly).await;
    let deny = hook(in_w.clone()).await.expect("refused");
    assert!(deny.contains("read-only"), "{deny}");
    assert_eq!(asked.lock().unwrap().len(), 1);
    set_policy(BotWritePolicy::Allow).await;
    assert_eq!(hook(in_w.clone()).await, None);
    assert_eq!(asked.lock().unwrap().len(), 1);

    // A handoff (`docs/session-handoff.md`) keeps the bot on its profile, and gives no other
    // session a bot profile.
    let to = |configuration: &str| meninx_client::ChildAgent {
        provider: "shell".into(),
        account: None,
        configuration: configuration.into(),
    };
    let previous = meninx_client::HandoffMethod::Previous;
    for (session, configuration) in [(&bot.id, plain.slug.as_str()), (&w.id, profile.slug.as_str())] {
        assert_eq!(
            app.session_handoff(session, previous, Some(to(configuration))).await.unwrap_err().id,
            "handoff-bot-profile",
            "{session} -> {configuration}"
        );
    }

    // Deleting the profile removes its bot, keeps every workspace and the workers.
    app.delete_configuration(&profile.slug).await.unwrap();
    assert!(workspaces.is_dir() && Path::new(&w.root).is_dir());
    assert!(!home.exists());
    let left = app.sessions().await.unwrap();
    assert!(left.iter().any(|x| x.id == worker) && !left.iter().any(|x| x.id == bot.id));
    for s in [worker, w2, w.id] {
        app.delete_session(&s, true, true).await.unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Signals (`docs/bots.md`): a bot whose profile asks for them is told by itself what happened
/// in the sessions it watches. A session that is not its worker says nothing until the profile
/// watches every session; while the bot is in a turn the signals wait, and of one session's
/// turn only the newest is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signals_wake_a_bot() {
    use meninx_proto::{AgentHookEvent as Hook, BotSignalsInfo};
    let dir = tmp_dir("bridge-signals");
    outside_system_temp(&dir);
    let server = bridged_server(&dir.join("data"), &dir.join("bin"));
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    // Meninx's questions to the user, as the app gets them.
    let requests = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let mut events = app.events().unwrap();
    let requests2 = requests.clone();
    tokio::spawn(async move {
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, tool, .. }) = e
                && tool == meninx_proto::APPROVAL_REQUEST
            {
                requests2.lock().unwrap().push(request);
            }
        }
    });
    let mut ns = new_session("shell", None, Vec::new());
    ns.start = true;
    ns.title = "Builder".into();
    let (w, _) = app.create_session(ns).await.unwrap();

    let profile = app.create_configuration_kind("Watcher", true).await.unwrap();
    let b = profile.bot.clone().expect("a bot profile");
    assert_eq!(b.signals, BotSignalsInfo::default(), "nothing wakes a new bot");
    let signals = BotSignalsInfo { answer_done: true, needs_input: true, ..Default::default() };
    let profile = app
        .update_configuration(ConfigurationInfo {
            bot: Some(meninx_proto::BotInfo { provider: "shell".into(), signals, ..b }),
            ..profile
        })
        .await
        .unwrap();
    assert_eq!(profile.bot.as_ref().unwrap().signals, signals);
    let bot = app.start_bot(&profile.slug, (200, 60)).await.unwrap();

    let ctx = server.authorize(server.user()).unwrap();
    // The watch's ticks for `ms` (the server's own watch may tick too).
    let run = async |ms: u64| {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            ctx.screen_tick(&mut std::collections::HashMap::new());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let told = |needle: &str| {
        ctx.term_host(&bot.id).unwrap().screen_text().join("\n").matches(needle).count()
    };
    let turn_end = "\"Builder\" (".to_owned() + &w.id + ") finished its turn";
    let waiting = "\"Builder\" (".to_owned() + &w.id + ") is waiting for the user";

    // First seen idle: nothing happened yet.
    assert_eq!(ctx.agent_hook(&w.id, Hook::SessionStart { conversation: None, transcript: None }), None);
    run(3000).await;
    // A turn of a session that is not the bot's worker.
    ctx.agent_hook(&w.id, Hook::PromptSubmitted { prompt: None });
    run(400).await;
    ctx.agent_hook(&w.id, Hook::Stopped);
    run(3500).await;
    assert_eq!((told(&turn_end), ctx.queued(&bot.id)), (0, 0), "not its worker");

    // Every session: the next turn's end wakes the bot.
    let c = app.configurations().await.unwrap().into_iter().find(|c| c.slug == profile.slug).unwrap();
    let b = c.bot.clone().unwrap();
    app.update_configuration(ConfigurationInfo {
        bot: Some(meninx_proto::BotInfo { signals: BotSignalsInfo { all_sessions: true, ..signals }, ..b }),
        ..c
    })
    .await
    .unwrap();
    ctx.agent_hook(&w.id, Hook::PromptSubmitted { prompt: None });
    run(400).await;
    ctx.agent_hook(&w.id, Hook::Stopped);
    run(3500).await;
    assert_eq!(told("[Meninx] Signals"), 1, "{:?}", ctx.term_host(&bot.id).unwrap().screen_text());
    assert_eq!((told(&turn_end), told(&waiting)), (1, 0));

    // The message started the bot's turn. Meanwhile the session waits for the user, is
    // answered and finishes: when the bot's turn ends it hears of the end only.
    ctx.agent_hook(&w.id, Hook::PromptSubmitted { prompt: None });
    run(400).await;
    ctx.agent_hook(&w.id, Hook::NeedsInput { permission: true });
    run(3000).await;
    ctx.agent_hook(&w.id, Hook::PromptSubmitted { prompt: None });
    run(400).await;
    ctx.agent_hook(&w.id, Hook::Stopped);
    run(3000).await;
    assert_eq!((told(&turn_end), told(&waiting)), (1, 0), "the bot is in its turn");
    ctx.agent_hook(&bot.id, Hook::Stopped);
    run(1500).await;
    assert_eq!((told(&turn_end), told(&waiting)), (2, 0));

    // Waiting for the user is told while it holds.
    ctx.agent_hook(&bot.id, Hook::Stopped);
    ctx.agent_hook(&w.id, Hook::PromptSubmitted { prompt: None });
    run(400).await;
    ctx.agent_hook(&w.id, Hook::NeedsInput { permission: true });
    run(3500).await;
    assert_eq!((told(&turn_end), told(&waiting)), (2, 1));
    assert_eq!(told("is waiting for the user (a permission)"), 1, "what its hook said");

    // A question of Meninx to the user (the write guard: a folder outside the session). The
    // bot is in the turn the last message started: it hears of the question when that ends,
    // while the question is still open.
    let other = dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let edit = Hook::PreEdit {
        tool: "Write".into(),
        paths: vec![other.join("x.txt").display().to_string().replace('\\', "/")],
    };
    let ask = || {
        let (c, id, e) = (ctx.clone(), w.id.clone(), edit.clone());
        tokio::spawn(async move { c.agent_tool_hook(&id, e).await })
    };
    let refuse = async |n: usize| {
        assert!(wait_until(Duration::from_secs(5), || requests.lock().unwrap().len() == n).await);
        let request = *requests.lock().unwrap().last().unwrap();
        app.agent_reply(request, Err("refused".into())).await.unwrap();
    };
    let asked = "waits for the user to allow in Meninx: folder.write on";
    let first = ask();
    run(800).await;
    assert_eq!(told(asked), 0, "the bot is in its turn");
    ctx.agent_hook(&bot.id, Hook::Stopped);
    run(1500).await;
    assert_eq!(told(asked), 1, "{:?}", ctx.term_host(&bot.id).unwrap().screen_text());
    refuse(1).await;
    assert!(first.await.unwrap().is_some(), "refused");
    // One answered before the bot can hear of it is not told.
    let second = ask();
    run(800).await;
    refuse(2).await;
    assert!(second.await.unwrap().is_some());
    ctx.agent_hook(&bot.id, Hook::Stopped);
    run(1500).await;
    assert_eq!(told(asked), 1);

    // Created and deleted sessions, once the profile asks for them.
    let c = app.configurations().await.unwrap().into_iter().find(|c| c.slug == profile.slug).unwrap();
    let b = c.bot.clone().unwrap();
    let lifecycle = BotSignalsInfo { lifecycle: true, all_sessions: true, ..Default::default() };
    app.update_configuration(ConfigurationInfo {
        bot: Some(meninx_proto::BotInfo { signals: lifecycle, ..b }),
        ..c
    })
    .await
    .unwrap();
    run(300).await;
    assert_eq!(told("was created"), 0, "the sessions that were there say nothing");
    let mut ns = new_session("shell", None, Vec::new());
    ns.title = "Newcomer".into();
    let (n, _) = app.create_session(ns).await.unwrap();
    run(1000).await;
    assert_eq!(told(&format!("\"Newcomer\" ({}) was created", n.id)), 1);
    ctx.agent_hook(&bot.id, Hook::Stopped);
    app.delete_session(&n.id, true, true).await.unwrap();
    run(1000).await;
    assert_eq!(told(&format!("\"Newcomer\" ({}) was deleted", n.id)), 1);

    // A terminal of a session that ends by itself.
    let c = app.configurations().await.unwrap().into_iter().find(|c| c.slug == profile.slug).unwrap();
    let b = c.bot.clone().unwrap();
    let terminals = BotSignalsInfo { terminals: true, all_sessions: true, ..Default::default() };
    app.update_configuration(ConfigurationInfo {
        bot: Some(meninx_proto::BotInfo { signals: terminals, ..b }),
        ..c
    })
    .await
    .unwrap();
    ctx.agent_hook(&bot.id, Hook::Stopped);
    let term = app
        .uterm_open(meninx_client::UTermOpen {
            session: w.id.clone(),
            title: Some("dev".into()),
            shell: cfg!(windows).then(|| "cmd".to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();
    run(1500).await;
    app.write(&term.id, b"exit 3\r".to_vec()).await.unwrap();
    run(2500).await;
    assert_eq!(
        told("had its terminal \"dev\" end by itself (exit code 3)"),
        1,
        "{:?}",
        ctx.term_host(&bot.id).unwrap().screen_text()
    );

    // A hook: the user's own command decides what the bot is told, once the user allowed it.
    let config = async || app.configurations().await.unwrap().into_iter().find(|c| c.slug == profile.slug).unwrap();
    let c = config().await;
    let b = c.bot.clone().unwrap();
    let answer = r#"{"deliver":[{"event":0,"text":"hook says hi"},"a line of its own"]}"#;
    let command = if cfg!(windows) { format!("echo {answer}") } else { format!("echo '{answer}'") };
    app.update_configuration(ConfigurationInfo {
        bot: Some(meninx_proto::BotInfo {
            signals: BotSignalsInfo { lifecycle: true, all_sessions: true, ..Default::default() },
            hook: Box::new(meninx_proto::BotHookInfo { command: command.clone(), ..Default::default() }),
            ..b
        }),
        ..c
    })
    .await
    .unwrap();
    let hook = config().await.bot.unwrap().hook;
    assert_eq!((hook.command.as_str(), hook.state), (command.as_str(), meninx_proto::BotHookState::Untrusted));
    assert!(hook.command_changed && hook.changes.is_empty() && !hook.token.is_empty(), "{hook:?}");
    run(300).await;
    // Not allowed yet: it is not run, and the bot is told as without it.
    ctx.agent_hook(&bot.id, Hook::Stopped);
    let mut ns = new_session("shell", None, Vec::new());
    ns.title = "Hooked".into();
    let (h, _) = app.create_session(ns).await.unwrap();
    run(1500).await;
    assert_eq!(told(&format!("\"Hooked\" ({}) was created", h.id)), 1);
    assert_eq!(told("hook says hi"), 0);
    assert!(config().await.bot.unwrap().hook.error.contains("not as you allowed"));
    // Allowed as the user saw it (and only so): now it decides.
    assert_eq!(app.trust_bot_hook(&profile.slug, "something else").await.unwrap_err().id, "hook-changed");
    app.trust_bot_hook(&profile.slug, &hook.token).await.unwrap();
    let hook = config().await.bot.unwrap().hook;
    assert_eq!((hook.state, hook.command_changed, hook.error.as_str()), (meninx_proto::BotHookState::Trusted, false, ""));
    ctx.agent_hook(&bot.id, Hook::Stopped);
    app.delete_session(&h.id, true, true).await.unwrap();
    run(2500).await;
    let screen = ctx.term_host(&bot.id).unwrap().screen_text();
    assert_eq!(told("- hook says hi"), 1, "{screen:?}");
    assert_eq!(told("- a line of its own"), 1, "{screen:?}");
    assert_eq!(told(&format!("\"Hooked\" ({}) was deleted", h.id)), 0, "{screen:?}");
    let hook = config().await.bot.unwrap().hook;
    assert!(hook.error.is_empty() && hook.ran_at > 0, "{hook:?}");
    // A file in its folder that the user has not seen: not allowed any more.
    std::fs::create_dir_all(&hook.dir).unwrap();
    std::fs::write(std::path::Path::new(&hook.dir).join("extra.py"), "print(1)").unwrap();
    let hook = config().await.bot.unwrap().hook;
    assert_eq!(hook.state, meninx_proto::BotHookState::Untrusted);
    assert_eq!(
        hook.changes,
        [meninx_proto::BotHookChange { path: "extra.py".into(), kind: meninx_proto::BotHookChangeKind::Added }]
    );

    // A file of the server added from the profile page: copied into the hooks folder (one of
    // that name is replaced), never allowed by that.
    let src = dir.join("picked");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("on_signal.py"), "print('{}')").unwrap();
    let listed = app.browse_pick(Some(&src.display().to_string()), &["*".to_string()]).await.unwrap();
    assert_eq!(listed.entries.iter().map(|e| (e.name.as_str(), e.is_file)).collect::<Vec<_>>(), [("on_signal.py", true)]);
    let c = app.import_bot_hook(&profile.slug, &listed.entries[0].path).await.unwrap();
    let hook = c.bot.unwrap().hook;
    assert_eq!(hook.files, ["extra.py", "on_signal.py"]);
    assert_eq!(hook.state, meninx_proto::BotHookState::Untrusted);
    // The profile has a command already: it stays.
    assert_eq!(hook.command, command);
    assert_eq!(std::fs::read_to_string(std::path::Path::new(&hook.dir).join("on_signal.py")).unwrap(), "print('{}')");
    std::fs::write(src.join("on_signal.py"), "print('{\"deliver\": true}')").unwrap();
    app.import_bot_hook(&profile.slug, &listed.entries[0].path).await.unwrap();
    assert!(std::fs::read_to_string(std::path::Path::new(&hook.dir).join("on_signal.py")).unwrap().contains("deliver"));
    assert_eq!(app.import_bot_hook(&profile.slug, "relative.py").await.unwrap_err().id, "hook-import");
    // A profile without a command gets one that runs its first file.
    let fresh = app.create_configuration_kind("Fresh", true).await.unwrap();
    let c = app.import_bot_hook(&fresh.slug, &listed.entries[0].path).await.unwrap();
    assert_eq!(c.bot.unwrap().hook.command, "python on_signal.py");
    app.delete_configuration(&fresh.slug).await.unwrap();

    app.delete_configuration(&profile.slug).await.unwrap();
    app.delete_session(&w.id, true, true).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
