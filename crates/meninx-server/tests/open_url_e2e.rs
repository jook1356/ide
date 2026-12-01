//! `meninx.open_url` (`docs/remote-browser.md`): a program in a terminal of the server opens a
//! URL (`$BROWSER` -> `meninx-server open-url`); the daemon checks it and hands it to the
//! apps, whose answer decides the helper's exit code.
//!
//! Run with `MENINX_TEST_TMP=<dir outside any git repository>`.

mod common;

use std::time::Duration;

use common::*;
use meninx_client::{Client, ClientEvent, ClientOptions, Notify};

fn opts() -> ClientOptions {
    ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    }
}

const OPEN_URL: &str = meninx_proto::browser::OPEN_URL;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_url_goes_to_the_app() {
    let dir = tmp_dir("open-url");
    let server = server(&dir.join("data"));
    let ctx = server.authorize(server.user()).unwrap();
    let call = |session: &'static str, url: &'static str| {
        let ctx = ctx.clone();
        async move {
            let args = serde_json::json!({ "url": url }).to_string();
            ctx.agent_call(session, OPEN_URL, &args).await
        }
    };

    // No app: refused at once (the helper falls back).
    let r = call("", "http://localhost:3000/").await;
    assert!(r.is_error, "{}", r.text);

    let app = Client::connect(memory(&server), opts()).await.unwrap();
    // Only http(s): nothing reaches the app.
    for url in ["javascript:alert(1)", "file:///etc/passwd", ""] {
        let r = call("", url).await;
        assert!(r.is_error && r.text.contains("http"), "{url}: {}", r.text);
    }

    // The app answers: an address of `localhost` is opened, another is declined.
    let mut events = app.events().unwrap();
    let app2 = app.clone();
    let answering = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(e) = events.next().await {
            if let ClientEvent::Notify(Notify::AgentRequest { request, session, tool, args }) = e {
                assert_eq!(tool, OPEN_URL);
                let v: serde_json::Value = serde_json::from_str(&args).unwrap();
                let url = v["url"].as_str().unwrap().to_owned();
                let answer = if url.contains("localhost") {
                    Ok("opened in Meninx".to_owned())
                } else {
                    Err("this Meninx window runs on the same machine".to_owned())
                };
                app2.agent_reply(request, answer).await.unwrap();
                seen.push((session, url));
                if seen.len() == 2 {
                    return seen;
                }
            }
        }
        seen
    });
    let r = call("", "  http://localhost:43210/callback?code=x  ").await;
    assert!(!r.is_error, "{}", r.text);
    let r = call("s1", "https://example.com/").await;
    assert!(r.is_error && r.text.contains("same machine"), "{}", r.text);
    let seen = tokio::time::timeout(Duration::from_secs(10), answering)
        .await
        .expect("answers")
        .unwrap();
    assert_eq!(
        seen,
        vec![
            (String::new(), "http://localhost:43210/callback?code=x".to_owned()),
            ("s1".to_owned(), "https://example.com/".to_owned()),
        ]
    );
}
