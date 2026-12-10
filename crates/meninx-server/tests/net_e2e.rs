//! `net.connect` tunnels and the browser proxy (`docs/remote-browser.md`) against an in-process
//! server: echo through a tunnel (also more than one flow-control window), a target that closes,
//! refused and unknown hosts, and a SOCKS5 client through `BrowserProxy` with its routes.
//!
//! Run with `MENINX_TEST_TMP=<dir outside any git repository>`.

mod common;

use std::time::Duration;

use common::*;
use meninx_client::browser_proxy::{BrowserProxy, RouteRules};
use meninx_client::{Client, ClientOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn opts() -> ClientOptions {
    ClientOptions {
        reconnect: false,
        ..ClientOptions::default()
    }
}

/// A TCP echo server on 127.0.0.1.
async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

/// A server that sends `bye` and closes.
async fn bye_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let _ = s.write_all(b"bye").await;
        }
    });
    port
}

/// A port nothing listens on.
async fn closed_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

/// SOCKS5 `CONNECT host:port` through `proxy`; the reply code and the socket.
async fn socks_connect(proxy: std::net::SocketAddr, host: &str, port: u16) -> (u8, TcpStream) {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut greet = [0u8; 2];
    s.read_exact(&mut greet).await.unwrap();
    assert_eq!(greet, [5, 0]);
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await.unwrap();
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.unwrap();
    (rep[1], s)
}

async fn timeout<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), f)
        .await
        .expect("timed out")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnels_and_browser_proxy() {
    let dir = tmp_dir("net");
    let server = server(&dir.join("data"));
    let app = Client::connect(memory(&server), opts()).await.unwrap();
    assert!(app.has_capability("net-connect"));

    // Echo through a tunnel, more than one 256 KiB credit window.
    let echo = echo_server().await;
    let mut t = app.net_connect("localhost", echo).await.unwrap();
    let payload: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
    let sender = t.sender();
    let p = payload.clone();
    tokio::spawn(async move { sender.send(p).await.unwrap() });
    let mut got = Vec::new();
    timeout(async {
        while got.len() < payload.len() {
            got.extend_from_slice(&t.recv().await.expect("tunnel open"));
        }
    })
    .await;
    assert_eq!(got, payload);
    drop(t);

    // IPv4 literal; a target that closes ends the stream after its data.
    let bye = bye_server().await;
    let mut t = app.net_connect("127.0.0.1", bye).await.unwrap();
    let mut got = Vec::new();
    timeout(async {
        while let Some(b) = t.recv().await {
            got.extend_from_slice(&b);
        }
    })
    .await;
    assert_eq!(got, b"bye");

    // Refused and unknown hosts.
    let closed = closed_port().await;
    let e = app.net_connect("127.0.0.1", closed).await.unwrap_err();
    assert_eq!(e.id, "net-refused", "{e}");
    let e = app.net_connect("no-such-host.invalid", 80).await.unwrap_err();
    assert_eq!(e.id, "net-unreachable", "{e}");

    // The browser proxy: loopback through the server (also an IPv6-less `localhost` name).
    let proxy = BrowserProxy::start(app.clone(), RouteRules::default())
        .await
        .unwrap();
    let (code, mut s) = socks_connect(proxy.addr(), "localhost", echo).await;
    assert_eq!(code, 0);
    s.write_all(b"through the server").await.unwrap();
    let mut buf = [0u8; 18];
    timeout(s.read_exact(&mut buf)).await.unwrap();
    assert_eq!(&buf, b"through the server");
    drop(s);
    let st = proxy.stats();
    assert_eq!((st.server, st.local), (1, 0), "{st:?}");

    // A refused port through the server answers "connection refused".
    let (code, _) = socks_connect(proxy.addr(), "127.0.0.1", closed).await;
    assert_eq!(code, 5);
    assert_eq!(proxy.stats().server_failed, 1);

    // A name no route host matches is dialled from this PC (here: not found).
    let (code, _) = socks_connect(proxy.addr(), "no-such-host.invalid", 80).await;
    assert_ne!(code, 0);
    let st = proxy.stats();
    assert_eq!((st.server, st.server_failed, st.local_failed), (1, 1, 1), "{st:?}");

    // After a route host is added, the same name goes to the server instead. A tunnel whose
    // route the change leaves alone stays open (one it moves is closed: unit test).
    let (code, mut held) = socks_connect(proxy.addr(), "localhost", echo).await;
    assert_eq!(code, 0);
    proxy.set_rules(RouteRules {
        all: false,
        hosts: vec!["*.invalid".into()],
    });
    held.write_all(b"still open").await.unwrap();
    let mut buf = [0u8; 10];
    timeout(held.read_exact(&mut buf)).await.unwrap();
    assert_eq!(&buf, b"still open");
    drop(held);
    let (code, _) = socks_connect(proxy.addr(), "no-such-host.invalid", 80).await;
    assert_eq!(code, 4, "host unreachable from the server");
    let st = proxy.stats();
    assert_eq!((st.server_failed, st.local_failed), (2, 1), "{st:?}");

    // Dropping the proxy stops it.
    let addr = proxy.addr();
    drop(proxy);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(TcpStream::connect(addr).await.is_err());
}
