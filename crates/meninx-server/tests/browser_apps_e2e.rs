//! Browser control with several Meninx windows on one daemon (`docs/browser-control.md`,
//! "Several windows"): three fake apps, of which only one has the session's tabs and answers
//! late, the others say "no tab" at once. Every tab call must reach the app that has the tab,
//! `list` gathers every app's tabs under ids that never mix, `open` runs in one app only.
//!
//! Run with `MENINX_TEST_TMP=<dir outside any git repository>`.

mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use meninx_client::{Client, ClientEvent, ClientOptions, NewSession, Notify};
use meninx_core::Paths;
use meninx_proto::browser::{OPEN_URL, TAB_SITE, TOOL_ACT, TOOL_LIST, TOOL_OPEN, TOOL_READ, TOOL_SCREENSHOT, origin};
use meninx_proto::{
    AgentHello, AgentToolResult, Hello, Mux, MuxConfig, PROTO_VERSION, Request, Response, Role,
    RpcMessage, RpcReceiver,
};
use meninx_server::bridge::{BridgeConfig, TOKEN_ENV};
use meninx_server::{Server, ServerConfig};
use serde_json::{Value, json};

fn bridged(data: &std::path::Path) -> Arc<Server> {
    let mut cfg = ServerConfig::for_paths(Paths::new(data));
    cfg.bridge = Some(BridgeConfig {
        exe: PathBuf::from("meninx-server-fake"),
        socket: "browser-apps-test".into(),
    });
    Server::new(cfg)
}

async fn agent(server: &Arc<Server>, session: &str) -> (Mux, RpcReceiver) {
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
            concurrent: false,
        }),
    });
    mux.send_rpc(&RpcMessage::Request { id: 1, req: hello }.encode()).unwrap();
    let _ = rx.recv().await.unwrap();
    (mux, rx)
}

async fn call(mux: &Mux, rx: &mut RpcReceiver, id: u64, name: &str, args: Value) -> AgentToolResult {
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
            return r;
        }
    }
}

/// Every request any fake app got, in order: (app name, tool, args).
type Seen = Arc<Mutex<Vec<(&'static str, String, Value)>>>;

/// A fake app: its tabs (app-local ids, as a real window counts them) and sites, whether it
/// shows the session (opens tabs, opens URLs), and how long it takes to answer.
struct FakeApp {
    name: &'static str,
    tabs: Vec<(&'static str, &'static str)>,
    shows_session: bool,
    delay: Duration,
}

fn run_app(app: FakeApp, c: Client, seen: Seen) -> tokio::task::JoinHandle<()> {
    let mut events = c.events().unwrap();
    let tabs = Arc::new(Mutex::new(
        app.tabs.iter().map(|(t, u)| (t.to_string(), u.to_string())).collect::<HashMap<_, _>>(),
    ));
    tokio::spawn(async move {
        while let Some(e) = events.next().await {
            let ClientEvent::Notify(Notify::AgentRequest { request, tool, args, .. }) = e else {
                continue;
            };
            let args: Value = serde_json::from_str(&args).unwrap();
            seen.lock().unwrap().push((app.name, tool.clone(), args.clone()));
            let tab = args["tab"].as_str().unwrap_or("").to_owned();
            let url = tabs.lock().unwrap().get(&tab).cloned();
            let no_tab = || Err(format!("no tab `{tab}` (see meninx_browser_list)"));
            let answer: Result<String, String> = match tool.as_str() {
                // Every window asks the user; the first answer wins.
                meninx_proto::APPROVAL_REQUEST => Ok("session".into()),
                TAB_SITE => match &url {
                    Some(u) => Ok(json!({"origin": origin(u), "url": u, "title": app.name}).to_string()),
                    None => no_tab(),
                },
                TOOL_LIST => {
                    let mut rows: Vec<Value> = tabs
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|(t, u)| json!({"tab": t, "kind": "tab", "url": u, "title": app.name}))
                        .collect();
                    rows.sort_by_key(|r| r["tab"].as_str().unwrap().to_owned());
                    Ok(json!({ "tabs": rows }).to_string())
                }
                TOOL_OPEN if app.shows_session => {
                    let mut t = tabs.lock().unwrap();
                    let id = format!("tab-{}", 7 + t.len());
                    t.insert(id.clone(), args["url"].as_str().unwrap().to_owned());
                    Ok(json!({"tab": id, "url": args["url"], "loading": false}).to_string())
                }
                TOOL_OPEN => Err("this session is not open in the Meninx window".into()),
                OPEN_URL if app.shows_session => Ok(format!("opened in {}", app.name)),
                OPEN_URL => Err("this Meninx window runs on the same machine".into()),
                TOOL_READ | TOOL_ACT | TOOL_SCREENSHOT if url.is_none() => no_tab(),
                TOOL_READ => Ok(format!("{} read {tab}", app.name)),
                TOOL_ACT => Ok(format!("{} did {} on {tab}", app.name, args["action"].as_str().unwrap())),
                TOOL_SCREENSHOT => Ok(json!({"text": format!("{} shot {tab}", app.name), "image": {"data": "iVBORw0KGgo=", "mime_type": "image/png"}}).to_string()),
                other => Err(format!("unknown {other}")),
            };
            // Negative answers come at once; the app with the tabs is slower (the race the
            // first-answer rule lost).
            let delay = if answer.is_ok() { app.delay } else { Duration::ZERO };
            let c = c.clone();
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = c.agent_reply(request, answer).await;
            });
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn browser_calls_reach_the_window_with_the_tab() {
    let dir = tmp_dir("browser-apps");
    let r1 = dir.join("r1");
    init_repo(&r1);
    let server = bridged(&dir.join("data"));
    let opts = || ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    };
    // Connection order = app numbers: a = 1, b = 2, c = 3.
    let a = Client::connect(memory(&server), opts()).await.unwrap();
    let b = Client::connect(memory(&server), opts()).await.unwrap();
    let c = Client::connect(memory(&server), opts()).await.unwrap();
    let id1 = a.register_repo(&r1.display().to_string()).await.unwrap().id;
    let (p, _) = a
        .create_session(NewSession {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
            repos: vec![id1],
            originals: Vec::new(),
            work_paths: Vec::new(),
            refresh_base: false,
            background: false,
            bases: Default::default(),
            title: "P".into(),
            start: false,
            cols: 80,
            rows: 24,
        })
        .await
        .unwrap();
    let (mux, mut rx) = agent(&server, &p.id).await;

    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    // a: another PC's window with a tab of the same app-local id; b: the window with the
    // session's tabs (slow); c: a window without tabs.
    let _a_app = run_app(
        FakeApp { name: "a", tabs: vec![("tab-2", "https://a.example/")], shows_session: false, delay: Duration::ZERO },
        a.clone(),
        seen.clone(),
    );
    let b_app = run_app(
        FakeApp {
            name: "b",
            tabs: vec![("tab-2", "http://localhost:5173/"), ("tab-5", "http://localhost:5173/five")],
            shows_session: true,
            delay: Duration::from_millis(300),
        },
        b.clone(),
        seen.clone(),
    );
    let _c_app = run_app(FakeApp { name: "c", tabs: vec![], shows_session: false, delay: Duration::ZERO }, c.clone(), seen.clone());
    let got = |tool: &str| -> Vec<&'static str> {
        seen.lock().unwrap().iter().filter(|(_, t, _)| t == tool).map(|(n, _, _)| *n).collect()
    };
    let clear = || seen.lock().unwrap().clear();

    // List: every window's tabs, ids with the window's number, so the two `tab-2` differ.
    let r = call(&mux, &mut rx, 3, TOOL_LIST, json!({})).await;
    assert!(!r.is_error, "{r:?}");
    let v: Value = serde_json::from_str(&r.text).unwrap();
    let mut ids: Vec<String> = v["tabs"].as_array().unwrap().iter().map(|t| t["tab"].as_str().unwrap().to_owned()).collect();
    ids.sort();
    assert_eq!(ids, ["tab-2@1", "tab-2@2", "tab-5@2"]);
    let mut asked = got(TOOL_LIST);
    asked.sort();
    assert_eq!(asked, ["a", "b", "c"]);

    // Open: one window at a time (nobody typed: connection order), until one opens it; the
    // windows after it are not asked, so only one tab appears.
    clear();
    let r = call(&mux, &mut rx, 4, TOOL_OPEN, json!({"url": "localhost:5173/new"})).await;
    assert!(!r.is_error, "{r:?}");
    let v: Value = serde_json::from_str(&r.text).unwrap();
    let opened = v["tab"].as_str().unwrap().to_owned();
    assert_eq!(opened, "tab-9@2");
    assert_eq!(got(TOOL_OPEN), ["a", "b"]);

    // Calls on that tab go to b only, although a and c would answer "no tab" first.
    clear();
    let r = call(&mux, &mut rx, 5, TOOL_READ, json!({"tab": opened})).await;
    assert_eq!((r.is_error, r.text.as_str()), (false, "b read tab-9"), "{r:?}");
    assert_eq!(got(TAB_SITE), ["b"]);
    assert_eq!(got(TOOL_READ), ["b"]);
    let r = call(&mux, &mut rx, 6, TOOL_ACT, json!({"tab": "tab-2@2", "action": "click", "selector": "#go"})).await;
    assert_eq!((r.is_error, r.text.as_str()), (false, "b did click on tab-2"), "{r:?}");
    let r = call(&mux, &mut rx, 7, TOOL_SCREENSHOT, json!({"tab": "tab-5@2"})).await;
    assert!(!r.is_error && r.text == "b shot tab-5" && r.image.is_some(), "{r:?}");
    let r = call(&mux, &mut rx, 8, TOOL_ACT, json!({"tab": "tab-5@2", "action": "navigate", "url": "http://localhost:5173/x"})).await;
    assert_eq!((r.is_error, r.text.as_str()), (false, "b did navigate on tab-5"), "{r:?}");
    {
        let s = seen.lock().unwrap();
        assert!(
            s.iter().filter(|(_, t, _)| t != meninx_proto::APPROVAL_REQUEST).all(|(n, _, _)| *n == "b"),
            "only b got the tab calls: {s:?}"
        );
    }
    // a's own `tab-2` is a's.
    clear();
    let r = call(&mux, &mut rx, 9, TOOL_SCREENSHOT, json!({"tab": "tab-2@1"})).await;
    assert!(!r.is_error && r.text == "a shot tab-2", "{r:?}");
    assert_eq!(got(TOOL_SCREENSHOT), ["a"]);

    // An id without a window number: the window that knows the tab answers, even when the
    // others' "no tab" comes first.
    clear();
    let r = call(&mux, &mut rx, 10, TOOL_READ, json!({"tab": "tab-5"})).await;
    assert_eq!((r.is_error, r.text.as_str()), (false, "b read tab-5"), "{r:?}");
    let mut asked = got(TAB_SITE);
    asked.sort();
    assert_eq!(asked, ["a", "b", "c"]);
    assert_eq!(got(TOOL_READ), ["b"]);
    let r = call(&mux, &mut rx, 11, TOOL_ACT, json!({"tab": "tab-5", "action": "key", "key": "Enter"})).await;
    assert_eq!((r.is_error, r.text.as_str()), (false, "b did key on tab-5"), "{r:?}");

    // Nobody has it: every window said no, the agent gets "no tab" in its own words.
    let r = call(&mux, &mut rx, 12, TOOL_READ, json!({"tab": "tab-42"})).await;
    assert!(r.is_error && r.text.contains("no tab `tab-42`"), "{r:?}");
    let r = call(&mux, &mut rx, 13, TOOL_READ, json!({"tab": "tab-5@1"})).await;
    assert!(r.is_error && r.text.contains("no tab `tab-5@1`"), "{r:?}");
    clear();
    let r = call(&mux, &mut rx, 14, TOOL_READ, json!({"tab": "tab-5@9"})).await;
    assert!(r.is_error && r.text.contains("not connected"), "{r:?}");
    assert!(seen.lock().unwrap().is_empty(), "no window asked");

    // The window the user typed in last is asked first: c (declines), then a, then b.
    let _ = c.write(&p.id, b"x".to_vec()).await;
    clear();
    let r = call(&mux, &mut rx, 15, TOOL_OPEN, json!({"url": "localhost:5173/second"})).await;
    assert!(!r.is_error && r.text.contains("@2"), "{r:?}");
    assert_eq!(got(TOOL_OPEN), ["c", "a", "b"]);
    let _ = b.write(&p.id, b"y".to_vec()).await;
    clear();
    let r = call(&mux, &mut rx, 16, TOOL_OPEN, json!({"url": "localhost:5173/third"})).await;
    assert!(!r.is_error, "{r:?}");
    assert_eq!(got(TOOL_OPEN), ["b"]);

    // `$BROWSER` of a terminal: the same, one window opens it (c typed last, then b; a never).
    let ctx = server.authorize(server.user()).unwrap();
    let _ = c.write(&p.id, b"z".to_vec()).await;
    clear();
    let r = ctx.agent_call(&p.id, OPEN_URL, &json!({"url": "http://localhost:1/cb"}).to_string()).await;
    assert_eq!((r.is_error, r.text.as_str()), (false, "opened in b"), "{r:?}");
    assert_eq!(got(OPEN_URL), ["c", "b"]);

    // The window with the tabs goes: its ids say so; the list has the others' tabs.
    b_app.abort();
    drop(b);
    assert!(wait_until(Duration::from_secs(5), || ctx.subscriber_count() == 2).await);
    let r = call(&mux, &mut rx, 17, TOOL_READ, json!({"tab": "tab-5@2"})).await;
    assert!(r.is_error && r.text.contains("not connected"), "{r:?}");
    let r = call(&mux, &mut rx, 18, TOOL_LIST, json!({})).await;
    let v: Value = serde_json::from_str(&r.text).unwrap();
    let ids: Vec<&str> = v["tabs"].as_array().unwrap().iter().map(|t| t["tab"].as_str().unwrap()).collect();
    assert_eq!(ids, ["tab-2@1"]);

    a.delete_session(&p.id, true, true).await.unwrap();
}
