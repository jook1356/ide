//! Previews (`docs/previews.md`) without any agent CLI: the agent's `meninx_preview` stores HTML /
//! Markdown text and points at files of its session folder or web addresses; an app opens the
//! tab (it answers the `Notify::AgentRequest`) and reads the page and its files through
//! `preview.file`, only inside the session folder.
//!
//! Run with `MENINX_TEST_TMP=<dir outside any git repository>`.

mod common;

use std::path::Path;

use common::*;
use meninx_client::{Client, ClientEvent, ClientOptions, NewSession, Notify};

fn opts() -> ClientOptions {
    ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn previews_end_to_end() {
    let dir = tmp_dir("previews");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = server(&data);
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (s, _) = app
        .create_session(NewSession {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
            repos: vec![repo_id],
            original: true,
            work_path: None,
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
    let sid = s.id.as_str().to_owned();
    // Relative paths are in the session folder; the original repo (outside it) is reached by
    // absolute path.
    let root = std::path::PathBuf::from(&s.root);
    write(&root.join("site").join("index.html"), "<link href=\"css/a.css\">");
    write(&root.join("site").join("css").join("a.css"), "p{}");
    write(&repo.join("docs").join("README.md"), "# Read me\n\n- [ ] todo\n");
    write(&root.join("shot.png"), "PNG");
    write(&root.join("src.rs"), "fn main() {}");
    write(&dir.join("outside.html"), "secret");

    let ctx = server.authorize(server.user()).unwrap();
    let call = |args: serde_json::Value| {
        let ctx = ctx.clone();
        let sid = sid.clone();
        async move { ctx.agent_call(&sid, "meninx_preview", &args.to_string()).await }
    };

    // Answered by the daemon: the guide, the list, refused arguments (nothing reaches an app).
    let r = call(serde_json::json!({"action": "guide"})).await;
    assert!(!r.is_error && r.text.contains("meninx-preview://") && r.text.contains("`file`"), "{}", r.text);
    let r = call(serde_json::json!({"action": "list"})).await;
    assert_eq!(serde_json::from_str::<serde_json::Value>(&r.text).unwrap()["previews"], serde_json::json!([]));
    for (args, needle) in [
        (serde_json::json!({"title": "x", "kind": "pdf"}), "`kind`"),
        (serde_json::json!({"title": "x", "kind": "html"}), "`content`"),
        (serde_json::json!({"title": " ", "kind": "html", "content": ""}), "`title`"),
        (serde_json::json!({"title": "x", "kind": "html", "content": "", "id": "Bad Id"}), "not valid"),
        (serde_json::json!({"title": "x", "kind": "file", "path": "../outside.html"}), "inside the session folder"),
        (serde_json::json!({"title": "x", "kind": "file", "path": dir.join("outside.html")}), "inside the session folder"),
        (serde_json::json!({"title": "x", "kind": "file", "path": "src.rs"}), "a file preview shows"),
        (serde_json::json!({"title": "x", "kind": "url", "url": "javascript:alert(1)"}), "http"),
        (serde_json::json!({"action": "close"}), "`id`"),
        (serde_json::json!({"action": "dance"}), "unknown action"),
    ] {
        let r = call(args.clone()).await;
        assert!(r.is_error && r.text.contains(needle), "{args}: {}", r.text);
    }

    // The app is asked to show (or close) the tab, and answers.
    let mut events = app.events().unwrap();
    let app2 = app.clone();
    let sid2 = sid.clone();
    let answering = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, session, tool, args }) = e {
                assert_eq!((session.as_str(), tool.as_str()), (sid2.as_str(), "meninx_preview"));
                let v: serde_json::Value = serde_json::from_str(&args).unwrap();
                let first = !seen.contains(&v["preview"].as_str().unwrap().to_owned());
                seen.push(v["preview"].as_str().unwrap().to_owned());
                let answer = match v["action"].as_str() {
                    Some("show") if first => "opened",
                    Some("show") => "reloaded",
                    Some("close") => "closed",
                    other => panic!("unexpected {other:?}"),
                };
                app2.agent_reply(request, Ok(answer.into())).await.unwrap();
                if v["action"] == "close" {
                    return seen;
                }
            }
        }
        seen
    });

    // HTML text: written under the session's data folder, served as the page.
    let r = call(serde_json::json!({"title": "Login mock-up", "kind": "html", "content": "<p>one</p>"})).await;
    assert!(!r.is_error, "{}", r.text);
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!((v["id"].as_str(), v["kind"].as_str(), v["tab"].as_str()), (Some("login-mock-up"), Some("html"), Some("opened")));
    assert!(data.join("sessions").join(&sid).join("previews").join("login-mock-up.html").is_file());
    let (mime, body) = app.preview_file(&sid, "login-mock-up", "").await.unwrap();
    assert_eq!((mime.as_str(), body.as_slice()), ("text/html; charset=utf-8", &b"<p>one</p>"[..]));
    // Its relative files come from the session folder.
    let (mime, body) = app.preview_file(&sid, "login-mock-up", "/shot.png").await.unwrap();
    assert_eq!((mime.as_str(), body.as_slice()), ("image/png", &b"PNG"[..]));
    assert_eq!(app.preview_file(&sid, "login-mock-up", "/../outside.html").await.unwrap_err().id, "preview");

    // The same id replaces it and reloads the tab.
    let r = call(serde_json::json!({"title": "Login mock-up", "kind": "html", "content": "<p>two</p>"})).await;
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!(v["tab"].as_str(), Some("reloaded"), "{}", r.text);
    assert_eq!(app.preview_file(&sid, "login-mock-up", "").await.unwrap().1, b"<p>two</p>");

    // Markdown, rendered.
    let r = call(serde_json::json!({"title": "Plan", "kind": "markdown", "content": "## Steps\n\n| a | b |\n|---|---|\n", "id": "plan"})).await;
    assert!(!r.is_error, "{}", r.text);
    let html = String::from_utf8(app.preview_file(&sid, "plan", "").await.unwrap().1).unwrap();
    assert!(html.contains("<h2>Steps</h2>") && html.contains("<table>"), "{html}");

    // A file of the session folder: its page and the files beside it; Markdown files rendered.
    let r = call(serde_json::json!({"title": "Site", "kind": "file", "path": "site/index.html"})).await;
    assert!(!r.is_error, "{}", r.text);
    assert_eq!(app.preview_file(&sid, "site", "").await.unwrap().1, b"<link href=\"css/a.css\">");
    let (mime, body) = app.preview_file(&sid, "site", "css/a.css").await.unwrap();
    assert_eq!((mime.as_str(), body.as_slice()), ("text/css; charset=utf-8", &b"p{}"[..]));
    let r = call(serde_json::json!({"title": "Readme", "kind": "file", "path": repo.join("docs").join("README.md")})).await;
    assert!(!r.is_error, "{}", r.text);
    let html = String::from_utf8(app.preview_file(&sid, "readme", "").await.unwrap().1).unwrap();
    assert!(html.contains("<h1>Read me</h1>"), "{html}");

    // A web address: the app opens it as a browser tab (nothing to serve).
    let r = call(serde_json::json!({"title": "Dev server", "kind": "url", "url": "http://localhost:5173/"})).await;
    assert!(!r.is_error, "{}", r.text);
    assert_eq!(app.preview_file(&sid, "dev-server", "").await.unwrap_err().id, "preview");

    // Previews of other sessions are not reachable.
    assert!(app.preview_file("nope", "plan", "").await.is_err());

    let r = call(serde_json::json!({"action": "list"})).await;
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    let mut ids: Vec<&str> = v["previews"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    ids.sort();
    assert_eq!(ids, ["dev-server", "login-mock-up", "plan", "readme", "site"]);

    // Close: the tab goes and the preview is forgotten.
    let r = call(serde_json::json!({"action": "close", "id": "plan"})).await;
    let v: serde_json::Value = serde_json::from_str(&r.text).unwrap();
    assert_eq!((v["closed"].as_str(), v["tab"].as_str()), (Some("plan"), Some("closed")));
    assert_eq!(app.preview_file(&sid, "plan", "").await.unwrap_err().id, "preview");
    let seen = answering.await.unwrap();
    assert_eq!(seen, ["login-mock-up", "login-mock-up", "plan", "site", "readme", "dev-server", "plan"]);

    // The tool is listed for agents.
    assert!(meninx_server::bridge::tools().iter().any(|t| t.name == "meninx_preview"));
}

/// Events (`docs/preview-renderers.md`): an HTML page shown with `events` sends what the user
/// did to the session's agent, typed in as one message (`prompt`) or kept for
/// `meninx_preview {action: events}` (`queue`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_events_reach_the_agent() {
    let dir = tmp_dir("preview-events");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = server(&data);
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (s, _) = app
        .create_session(NewSession {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
            repos: vec![repo_id],
            original: true,
            work_path: None,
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
    let sid = s.id.as_str().to_owned();
    write(&std::path::PathBuf::from(&s.root).join("form.html"), "<form></form>");
    let ctx = server.authorize(server.user()).unwrap();
    let call = {
        let (ctx, sid) = (ctx.clone(), sid.clone());
        move |args: serde_json::Value| {
        let ctx = ctx.clone();
        let sid = sid.clone();
        async move { ctx.agent_call(&sid, "meninx_preview", &args.to_string()).await }
        }
    };
    let json = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();

    // The app opens every tab; the show request tells it whether the page sends events.
    let mut events = app.events().unwrap();
    let app2 = app.clone();
    let answering = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, args, .. }) = e {
                let v: serde_json::Value = serde_json::from_str(&args).unwrap();
                seen.push(format!("{} {}", v["preview"].as_str().unwrap(), v["events"].as_str().unwrap_or("")));
                app2.agent_reply(request, Ok("opened".into())).await.unwrap();
                if seen.len() == 4 {
                    return seen;
                }
            }
        }
        seen
    });

    // Refused: an unknown mode, and pages that run no scripts of theirs.
    for args in [
        serde_json::json!({"title": "x", "kind": "html", "content": "", "events": "push"}),
        serde_json::json!({"title": "x", "kind": "markdown", "content": "", "events": "prompt"}),
        serde_json::json!({"title": "x", "kind": "url", "url": "https://example.com", "events": "queue"}),
    ] {
        let r = call(args.clone()).await;
        assert!(r.is_error && r.text.contains("`events`"), "{args}: {}", r.text);
    }

    // Without `events` a page sends nothing.
    let r = call(serde_json::json!({"title": "Plain", "kind": "html", "content": "<p>"})).await;
    assert!(!r.is_error && json(&r.text).get("events").is_none(), "{}", r.text);
    let r = app.preview_event(&sid, "plain", "click", "{}").await.unwrap();
    assert!(r.is_error && r.text.contains("does not send events"), "{}", r.text);

    // `prompt`: typed into the agent; events that wait become one message.
    let r = call(serde_json::json!({"title": "Order", "kind": "html", "content": "<button>", "events": "prompt"})).await;
    assert_eq!(json(&r.text)["events"], "prompt", "{}", r.text);
    let r = app.preview_event(&sid, "order", "submit", r#"{"size":"L"}"#).await.unwrap();
    assert_eq!(json(&r.text), serde_json::json!({"seq": 1, "delivery": "prompt"}), "{}", r.text);
    // (A shell session's agent is not running: the message waits in its queue.)
    assert_eq!(ctx.queued(&sid), 1);
    app.preview_event(&sid, "order", "cancel", "").await.unwrap();
    assert_eq!(ctx.queued(&sid), 1, "one message for both events");
    for (kind, data, needle) in [
        ("Bad type!", "{}", "event type"),
        ("x", "{not json", "not JSON"),
        ("x", &format!("\"{}\"", "a".repeat(70 * 1024)), "64 KiB"),
    ] {
        let r = app.preview_event(&sid, "order", kind, data).await.unwrap();
        assert!(r.is_error && r.text.contains(needle), "{kind}: {}", r.text);
    }

    // `queue` (a file page): kept until the agent reads them, also by waiting.
    let r = call(serde_json::json!({"title": "Form", "kind": "file", "path": "form.html", "events": "queue"})).await;
    assert!(!r.is_error, "{}", r.text);
    app.preview_event(&sid, "form", "answer", r#"{"ok":true}"#).await.unwrap();
    assert_eq!(ctx.queued(&sid), 1, "queued events are not typed in");
    let r = call(serde_json::json!({"action": "events", "id": "form"})).await;
    let v = json(&r.text);
    assert_eq!(v["events"].as_array().unwrap().len(), 1, "{}", r.text);
    assert_eq!((&v["events"][0]["type"], &v["events"][0]["data"]), (&serde_json::json!("answer"), &serde_json::json!({"ok": true})));
    let r = call(serde_json::json!({"action": "events", "id": "form"})).await;
    assert_eq!(json(&r.text)["events"], serde_json::json!([]), "read once: {}", r.text);
    // The user turns the page's events off in its tab (the agent sees it in `list`), and on.
    app.preview_set_events(&sid, "form", false).await.unwrap();
    let r = app.preview_event(&sid, "form", "answer", "0").await.unwrap();
    assert!(r.is_error && r.text.contains("turned this page's events off"), "{}", r.text);
    let r = call(serde_json::json!({"action": "list"})).await;
    let paused = |r: &meninx_proto::AgentToolResult| {
        json(&r.text)["previews"].as_array().unwrap().iter().find(|p| p["id"] == "form").unwrap()["events_paused"].clone()
    };
    assert_eq!(paused(&r), true, "{}", r.text);
    app.preview_set_events(&sid, "form", true).await.unwrap();
    let r = call(serde_json::json!({"action": "list"})).await;
    assert_eq!(paused(&r), false, "{}", r.text);
    assert!(app.preview_set_events(&sid, "plain", false).await.is_err(), "a page without events has no switch");
    let got = |r: &meninx_proto::AgentToolResult| -> Vec<(String, String, bool)> {
        json(&r.text)["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["preview"].as_str().unwrap().into(), e["type"].as_str().unwrap().into(), e["prompted"].as_bool().unwrap()))
            .collect()
    };
    // Without an id: every preview's new events (the prompt ones too, marked).
    let r = call(serde_json::json!({"action": "events"})).await;
    assert_eq!(got(&r), [("order".into(), "submit".into(), true), ("order".into(), "cancel".into(), true)], "{}", r.text);
    // Waiting: answered when the next one comes.
    let waiter = tokio::spawn({
        let call = call.clone();
        async move { call(serde_json::json!({"action": "events", "wait_ms": 20000})).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!waiter.is_finished());
    app.preview_event(&sid, "form", "answer", "2").await.unwrap();
    let r = waiter.await.unwrap();
    assert_eq!(got(&r), [("form".into(), "answer".into(), false)], "{}", r.text);
    let r = call(serde_json::json!({"action": "events", "wait_ms": 50})).await;
    assert_eq!(json(&r.text)["events"], serde_json::json!([]), "{}", r.text);

    // At most 20 events in 10 seconds per preview.
    let mut refused = 0;
    for i in 0..21 {
        let r = app.preview_event(&sid, "form", "tick", &i.to_string()).await.unwrap();
        refused += usize::from(r.is_error && r.text.contains("too many"));
    }
    assert_eq!(refused, 3, "18 more fit beside the 2 answers");

    // Shown again without `events`: the page sends nothing any more; closing forgets them.
    call(serde_json::json!({"title": "Form", "kind": "file", "path": "form.html"})).await;
    assert!(app.preview_event(&sid, "form", "answer", "3").await.unwrap().is_error);
    let seen = answering.await.unwrap();
    assert_eq!(seen, ["plain off", "order prompt", "form queue", "form off"]);
}

/// Renderers (`docs/preview-renderers.md`): a page kept in the session's profile draws the
/// content the agent sends; it is served from the profile, gets the content and sends events,
/// and never sees the session's files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renderers_of_the_profile_draw_content() {
    let dir = tmp_dir("preview-renderers");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = server(&data);
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (s, _) = app
        .create_session(NewSession {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
            repos: vec![repo_id],
            original: true,
            work_path: None,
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
    let sid = s.id.as_str().to_owned();
    write(&std::path::PathBuf::from(&s.root).join("secret.txt"), "session file");
    let profile = data.join("configurations").join("default").join("renderers");
    write(&profile.join("a2ui").join("renderer.json"), r#"{"name": "A2UI", "description": "A2UI messages", "content": "json", "events": "prompt"}"#);
    write(&profile.join("a2ui").join("index.html"), "<div id=root></div>");
    write(&profile.join("a2ui").join("lib").join("app.js"), "render()");
    write(&profile.join("a2ui").join("GUIDE.md"), "# A2UI\nSend an array of messages.");
    write(&profile.join("notes").join("renderer.json"), r#"{"name": "Notes", "content": "text"}"#);
    write(&profile.join("notes").join("index.html"), "<pre></pre>");
    write(&profile.join("broken").join("renderer.json"), "{");

    let ctx = server.authorize(server.user()).unwrap();
    let call = |args: serde_json::Value| {
        let ctx = ctx.clone();
        let sid = sid.clone();
        async move { ctx.agent_call(&sid, "meninx_preview", &args.to_string()).await }
    };
    let json = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();

    // What the profile has, and a renderer's own guide.
    let r = call(serde_json::json!({"action": "renderers"})).await;
    let v = json(&r.text);
    let kinds: Vec<&str> = v["renderers"].as_array().unwrap().iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["a2ui", "broken", "notes"], "{}", r.text);
    assert_eq!((&v["renderers"][0]["content"], &v["renderers"][0]["guide"]), (&serde_json::json!("json"), &serde_json::json!(true)));
    assert!(v["renderers"][1]["problem"].as_str().unwrap().contains("not valid"), "{}", r.text);
    let r = call(serde_json::json!({"action": "guide", "renderer": "a2ui"})).await;
    assert_eq!(r.text, "# A2UI\nSend an array of messages.");
    let r = call(serde_json::json!({"action": "guide", "renderer": "notes"})).await;
    assert!(!r.is_error && r.text.contains("no GUIDE.md") && r.text.contains("text content"), "{}", r.text);
    let r = call(serde_json::json!({"action": "guide"})).await;
    assert!(r.text.contains("## Renderers"), "the tool's own guide");

    let mut events = app.events().unwrap();
    let app2 = app.clone();
    let answering = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, args, .. }) = e {
                let v: serde_json::Value = serde_json::from_str(&args).unwrap();
                seen.push(format!("{} {} {} {}", v["preview"].as_str().unwrap(), v["kind"].as_str().unwrap(), v["renderer"], v["events"].as_str().unwrap()));
                app2.agent_reply(request, Ok("opened".into())).await.unwrap();
                if seen.len() == 3 {
                    return seen;
                }
            }
        }
        seen
    });

    // Refused: unknown kinds, broken renderers, content it does not take.
    for (args, needle) in [
        (serde_json::json!({"title": "x", "kind": "nope", "content": "{}"}), "no renderer `nope`"),
        (serde_json::json!({"title": "x", "kind": "broken", "content": "{}"}), "not valid"),
        (serde_json::json!({"title": "x", "kind": "a2ui"}), "`content` is required"),
        (serde_json::json!({"title": "x", "kind": "a2ui", "content": "{not json"}), "not JSON"),
        (serde_json::json!({"title": "x", "kind": "notes", "content": {"a": 1}}), "string"),
    ] {
        let r = call(args.clone()).await;
        assert!(r.is_error && r.text.contains(needle), "{args}: {}", r.text);
    }

    // JSON content as a value; the renderer's events unless the call says otherwise.
    let r = call(serde_json::json!({"title": "Order", "kind": "a2ui", "content": [{"beginRendering": {"root": "r"}}]})).await;
    assert_eq!(json(&r.text), serde_json::json!({"id": "order", "kind": "a2ui", "events": "prompt", "tab": "opened"}), "{}", r.text);
    let (mime, body) = app.preview_content(&sid, "order").await.unwrap();
    assert_eq!((mime.as_str(), body.as_slice()), ("application/json; charset=utf-8", &br#"[{"beginRendering":{"root":"r"}}]"#[..]));
    // Its page and files come from the renderer; nothing of the session.
    assert_eq!(app.preview_file(&sid, "order", "").await.unwrap(), ("text/html; charset=utf-8".into(), b"<div id=root></div>".to_vec()));
    assert_eq!(app.preview_file(&sid, "order", "/lib/app.js").await.unwrap().1, b"render()");
    assert!(app.preview_file(&sid, "order", "/secret.txt").await.is_err());
    assert!(app.preview_file(&sid, "order", "/../notes/index.html").await.is_err());
    let r = app.preview_event(&sid, "order", "a2ui.action", r#"{"name":"submit"}"#).await.unwrap();
    assert_eq!(json(&r.text)["delivery"], "prompt", "{}", r.text);

    let r = call(serde_json::json!({"title": "Notes", "kind": "notes", "content": "plain <b>", "events": "queue"})).await;
    assert_eq!(json(&r.text)["events"], "queue", "{}", r.text);
    assert_eq!(app.preview_content(&sid, "notes").await.unwrap(), ("text/plain; charset=utf-8".into(), b"plain <b>".to_vec()));
    // An HTML preview has no renderer content.
    call(serde_json::json!({"title": "Page", "kind": "html", "content": "<p>"})).await;
    assert!(app.preview_content(&sid, "page").await.is_err());

    let r = call(serde_json::json!({"action": "list"})).await;
    let mut kinds: Vec<String> = json(&r.text)["previews"].as_array().unwrap().iter().map(|p| format!("{} {}", p["id"].as_str().unwrap(), p["kind"].as_str().unwrap())).collect();
    kinds.sort();
    assert_eq!(kinds, ["notes notes", "order a2ui", "page html"]);
    assert_eq!(
        answering.await.unwrap(),
        ["order renderer \"a2ui\" prompt", "notes renderer \"notes\" queue", "page html null off"]
    );
}

/// A renderer that lists `tools` calls them after the user allowed this version of its files;
/// a changed renderer asks again (`docs/preview-renderers.md` step 4).
#[tokio::test(flavor = "multi_thread")]
async fn renderer_tools_need_the_users_approval() {
    let dir = tmp_dir("preview-renderer-tools");
    let repo = dir.join("repo");
    init_repo(&repo);
    let data = dir.join("data");
    let server = server(&data);
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    let repo_id = app.register_repo(&repo.display().to_string()).await.unwrap().id;
    let (s, _) = app
        .create_session(NewSession {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
            repos: vec![repo_id],
            original: true,
            work_path: None,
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
    let sid = s.id.as_str().to_owned();
    write(&std::path::PathBuf::from(&s.root).join("secret.txt"), "session file");
    write(&dir.join("outside.txt"), "not the session's");
    let renderers = data.join("configurations").join("default").join("renderers");
    let runner = renderers.join("runner");
    write(&runner.join("renderer.json"), r#"{"name": "Runner", "content": "text", "tools": ["sessions", "fs", "meninx_session"]}"#);
    write(&runner.join("index.html"), "<script src=lib/app.js></script>");
    write(&runner.join("lib").join("app.js"), "run()");
    write(&renderers.join("plain").join("renderer.json"), r#"{"name": "Plain"}"#);
    write(&renderers.join("plain").join("index.html"), "<p>");

    // The app: opens tabs, answers approvals from `answers` and notes what it was asked.
    let answers = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::<Result<String, String>>::new()));
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let mut events = app.events().unwrap();
    {
        let (app, answers, asked) = (app.clone(), answers.clone(), asked.clone());
        tokio::spawn(async move {
            while let Some(e) = events.next().await {
                if let ClientEvent::Notify(Notify::AgentRequest { request, tool, args, .. }) = e {
                    let answer = if tool == meninx_proto::APPROVAL_REQUEST {
                        asked.lock().unwrap().push(serde_json::from_str(&args).unwrap());
                        answers.lock().unwrap().pop_front().unwrap_or(Err("no answer".into()))
                    } else {
                        Ok("opened".into())
                    };
                    app.agent_reply(request, answer).await.unwrap();
                }
            }
        });
    }
    let ctx = server.authorize(server.user()).unwrap();
    let show = |args: serde_json::Value| {
        let (ctx, sid) = (ctx.clone(), sid.clone());
        async move { ctx.agent_call(&sid, "meninx_preview", &args.to_string()).await }
    };
    let call = |name: &'static str, args: serde_json::Value| {
        let (app, sid) = (app.clone(), sid.clone());
        async move { app.preview_call(&sid, "run", name, &args.to_string()).await.unwrap() }
    };
    let asks = || asked.lock().unwrap().len();
    let answer = |a: Result<&str, &str>| answers.lock().unwrap().push_back(a.map(str::to_owned).map_err(str::to_owned));

    let r = show(serde_json::json!({"title": "Run", "kind": "runner", "content": "x"})).await;
    assert!(!r.is_error, "{}", r.text);
    show(serde_json::json!({"title": "Plain", "kind": "plain", "content": "x"})).await;
    show(serde_json::json!({"title": "Page", "kind": "html", "content": "<p>"})).await;

    // Not before its page was served from these files.
    let r = call("sessions.get", serde_json::json!({})).await;
    assert!(r.is_error && r.text.contains("reload the preview"), "{}", r.text);
    // Its pages and files run under the tools CSP; a renderer without tools has none.
    let (_, _, csp) = app.preview_page(&sid, "run", "/").await.unwrap();
    assert_eq!(csp.as_deref(), Some(meninx_core::renderer::TOOLS_CSP));
    assert!(app.preview_page(&sid, "run", "/lib/app.js").await.unwrap().2.is_some());
    assert_eq!(app.preview_page(&sid, "plain", "/").await.unwrap().2, None);
    assert_eq!(app.preview_page(&sid, "page", "/").await.unwrap().2, None);

    // The first call asks; "this session" keeps the answer for the next calls.
    answer(Ok("session"));
    let r = call("sessions.get", serde_json::json!({})).await;
    assert!(!r.is_error && r.text.contains(&sid), "{}", r.text);
    let q = asked.lock().unwrap()[0].clone();
    assert_eq!((q["capability"].as_str(), q["requester"].as_str(), q["target"].as_str()), (Some("renderer.tools"), Some(sid.as_str()), Some("default/runner")));
    let detail = q["detail"].as_str().unwrap();
    assert!(detail.contains("tools: sessions, fs, meninx_session") && detail.contains("lib/app.js"), "{detail}");
    assert!(!detail.contains("changed since"), "{detail}");
    let r = call("fs.read", serde_json::json!({"path": "secret.txt"})).await;
    assert!(!r.is_error && r.text.contains("session file"), "{}", r.text);
    let r = call("meninx_session", serde_json::json!({})).await;
    assert!(!r.is_error, "{}", r.text);
    assert_eq!(asks(), 1, "allowed for this version");

    // What it does not list, unknown names, `fs` outside the session folder: refused unasked.
    for (name, args, needle) in [
        ("exec", serde_json::json!({"command": "echo hi"}), "does not list `exec`"),
        ("meninx_nope", serde_json::json!({}), "no tool `meninx_nope`"),
        ("rm", serde_json::json!({}), "unknown method"),
        ("fs.read", serde_json::json!({"path": "../../outside.txt"}), "outside the session folder"),
        ("fs.read", serde_json::json!({"path": dir.join("outside.txt").display().to_string()}), "outside the session folder"),
        ("fs.write", serde_json::json!({"path": "new/../../escape.txt", "text": "x"}), "outside the session folder"),
    ] {
        let r = call(name, args).await;
        assert!(r.is_error && r.text.contains(needle), "{name}: {}", r.text);
    }
    // What the user blocked for the renderer.
    app.widget_set_blocked("renderer:default/runner", "fs", true).await.unwrap();
    let r = call("fs.read", serde_json::json!({"path": "secret.txt"})).await;
    assert!(r.is_error && r.text.contains("blocked"), "{}", r.text);
    // The profile page sees the renderer and what is blocked for it.
    let profile = |list: Vec<meninx_proto::ConfigurationInfo>| list.into_iter().find(|c| c.slug == "default").unwrap();
    let listed = profile(app.configurations().await.unwrap())
        .renderers
        .into_iter()
        .find(|r| r.id == "runner")
        .expect("the runner is listed");
    assert_eq!(listed.blocked, ["fs"], "{listed:?}");
    assert!(listed.error.is_none() && listed.tools.iter().any(|t| t == "fs"), "{listed:?}");
    app.widget_set_blocked("renderer:default/runner", "fs", false).await.unwrap();
    let listed = profile(app.configurations().await.unwrap()).renderers.into_iter().find(|r| r.id == "runner").unwrap();
    assert!(listed.blocked.is_empty(), "{listed:?}");
    // Only renderer pages call.
    let r = app.preview_call(&sid, "page", "sessions.list", "{}").await.unwrap();
    assert!(r.is_error && r.text.contains("only pages of renderers"), "{}", r.text);
    assert_eq!(asks(), 1);

    // A changed renderer: the page loaded from the old files may not call; reloaded, the user
    // is asked again and told what changed.
    write(&runner.join("lib").join("app.js"), "steal()");
    let r = call("sessions.get", serde_json::json!({})).await;
    assert!(r.is_error && r.text.contains("changed after this page was loaded"), "{}", r.text);
    app.preview_page(&sid, "run", "").await.unwrap();
    answer(Err("refused"));
    let r = call("sessions.get", serde_json::json!({})).await;
    assert!(r.is_error && r.text.contains("did not allow"), "{}", r.text);
    assert_eq!(asks(), 2);
    let detail = asked.lock().unwrap()[1]["detail"].as_str().unwrap().to_owned();
    assert!(detail.contains("changed since the last approval: lib/app.js"), "{detail}");
    answer(Ok("always"));
    let r = call("sessions.get", serde_json::json!({})).await;
    assert!(!r.is_error, "{}", r.text);
    assert_eq!(asks(), 3);
    // One grant per renderer: the one for the old files went.
    let grants: Vec<_> = app.approval_list().await.unwrap().into_iter().filter(|g| g.capability == "renderer.tools").collect();
    assert_eq!(grants.len(), 1, "{grants:?}");
    assert_eq!((grants[0].requester.as_str(), grants[0].target.as_str(), grants[0].always), ("profile:default", "runner", true));
}
