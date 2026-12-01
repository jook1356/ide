//! Spike for `docs/remote-browser.md` (phase 1): does a `BrowserContext` of its own route
//! `localhost` through a SOCKS5 proxy in CEF, while the global context keeps this PC's
//! `localhost`? No window, no input: views load off-screen and the page titles are read.
//!
//! Run: `cargo run -p meninx-web --example proxy_spike` (`MENINX_SPIKE_DATA=<scratch dir>` for
//! CEF's data, default `<temp>/meninx-proxy-spike`). Prints one line per check and exits 1
//! when one fails.
//!
//! In process: `pc` (an HTTP server standing for this PC's `localhost:<X>`), `server` and
//! `server2` (standing for the remote host's `localhost:<X>`, before and after a reconnect), and
//! two SOCKS5 proxies that send every connection to port X to `server` / `server2` (other
//! targets are dialled as asked). Each proxy logs the targets it was asked for.

use meninx_web::{BrowserContext, Proxy, SchemeResponse, ViewOptions, WebView};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const SCHEME: &str = "meninx-spike";

/// A tiny HTTP server: answers every request with a page titled `<name>`, plus the
/// request path; logs request lines. A page at `/ws-page` opens a WebSocket to its own host
/// (the upgrade request shows up in the log; no handshake answer needed).
fn http_server(name: &'static str, log: Arc<Mutex<Vec<String>>>) -> SocketAddr {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            let log = log.clone();
            thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    return;
                }
                let mut upgrade = false;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                    upgrade |= h.to_ascii_lowercase().starts_with("upgrade: websocket");
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                log.lock().unwrap().push(format!(
                    "{name} {path}{}",
                    if upgrade { " (websocket)" } else { "" }
                ));
                if upgrade {
                    return; // the page only needs the request to arrive
                }
                let script = if path == "/ws-page" {
                    "<script>new WebSocket('ws://'+location.host+'/ws');</script>"
                } else {
                    ""
                };
                let body = format!("<!doctype html><title>{name}{path}</title>{script}");
                let mut s = s;
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    addr
}

/// A SOCKS5 proxy (no auth, CONNECT only). Port `x` goes to `target`; other ports are dialled
/// as asked (names resolved here).
fn socks5(
    x: u16,
    target: SocketAddr,
    log: Arc<Mutex<Vec<String>>>,
    tag: &'static str,
) -> SocketAddr {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            let log = log.clone();
            thread::spawn(move || {
                let _ = socks_conn(s, x, target, &log, tag);
            });
        }
    });
    addr
}

fn socks_conn(
    mut s: TcpStream,
    x: u16,
    target: SocketAddr,
    log: &Mutex<Vec<String>>,
    tag: &str,
) -> std::io::Result<()> {
    let mut b = [0u8; 2];
    s.read_exact(&mut b)?;
    let mut methods = vec![0u8; b[1] as usize];
    s.read_exact(&mut methods)?;
    s.write_all(&[5, 0])?;
    let mut h = [0u8; 4];
    s.read_exact(&mut h)?;
    let host = match h[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a)?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut n = [0u8; 1];
            s.read_exact(&mut n)?;
            let mut d = vec![0u8; n[0] as usize];
            s.read_exact(&mut d)?;
            String::from_utf8_lossy(&d).into_owned()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a)?;
            format!("[{}]", std::net::Ipv6Addr::from(a))
        }
        _ => return Ok(()),
    };
    let mut p = [0u8; 2];
    s.read_exact(&mut p)?;
    let port = u16::from_be_bytes(p);
    log.lock()
        .unwrap()
        .push(format!("{tag} CONNECT {host}:{port}"));
    let up = if port == x {
        TcpStream::connect(target)
    } else {
        TcpStream::connect((host.trim_matches(['[', ']']), port))
    };
    let Ok(up) = up else {
        s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0])?;
        return Ok(());
    };
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    let (mut a, mut b2) = (s.try_clone()?, up.try_clone()?);
    let (mut s2, mut up2) = (s, up);
    thread::spawn(move || {
        let _ = std::io::copy(&mut a, &mut up2);
        let _ = up2.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut b2, &mut s2);
    let _ = s2.shutdown(std::net::Shutdown::Write);
    Ok(())
}

/// Waits until `view`'s title starts with one of `want` or is something else that is not the
/// URL (a page loaded), at most `secs`.
fn title(view: &WebView, secs: u64) -> String {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let t = view.title();
        let u = view.url();
        let done = !t.is_empty() && !u.contains(&t) && !view.is_loading();
        if done || Instant::now() > end {
            return t;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn main() -> anyhow::Result<()> {
    meninx_web::register_custom_schemes(&[SCHEME]);
    if let Some(code) = meninx_web::maybe_run_subprocess() {
        std::process::exit(code);
    }
    tracing_subscriber::fmt()
        .with_env_filter("meninx_web=info")
        .init();
    let data = std::env::var_os("MENINX_SPIKE_DATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("meninx-proxy-spike"));
    let mut settings = meninx_web::RuntimeSettings::new(&data);
    settings.force_cpu = true;
    let runtime = meninx_web::initialize(settings)?;
    meninx_web::set_scheme_handler(
        SCHEME,
        Arc::new(|_req, r| {
            r.respond(SchemeResponse::new(
                200,
                "text/html",
                "<title>SCHEME</title>",
            ))
        }),
    );

    let log = Arc::new(Mutex::new(Vec::new()));
    let pc = http_server("PC", log.clone());
    let x = pc.port();
    let server = http_server("SERVER", log.clone());
    let server2 = http_server("SERVER2", log.clone());
    let p1 = socks5(x, server, log.clone(), "proxy1");
    let p2 = socks5(x, server2, log.clone(), "proxy2");
    println!("pc=localhost:{x} proxy1={p1} proxy2={p2}");

    let remote = BrowserContext::new(&runtime, "spike-remote", Proxy::Socks5(p1))?;
    let open = |url: &str, ctx: Option<&BrowserContext>| {
        WebView::with_options(
            &runtime,
            url,
            ViewOptions {
                context: ctx.cloned(),
                caret_probe: false,
                ..Default::default()
            },
        )
    };

    let mut failed = 0;
    let mut check = |name: &str, got: String, ok: bool| {
        println!("{} {name}: {got}", if ok { "PASS" } else { "FAIL" });
        failed += (!ok) as i32;
    };

    // Let the contexts initialise (the proxy preference is set then).
    thread::sleep(Duration::from_millis(500));

    let g = open(&format!("http://localhost:{x}/global"), None)?;
    let t = title(&g, 15);
    check(
        "global context: localhost is this PC",
        t.clone(),
        t.starts_with("PC"),
    );

    let l1 = open(&format!("http://localhost:{x}/name"), Some(&remote))?;
    let t = title(&l1, 15);
    check(
        "remote context: localhost goes to the server",
        t.clone(),
        t.starts_with("SERVER/"),
    );

    let l2 = open(&format!("http://127.0.0.1:{x}/ipv4"), Some(&remote))?;
    let t = title(&l2, 15);
    check(
        "remote context: 127.0.0.1 goes to the server",
        t.clone(),
        t.starts_with("SERVER/"),
    );

    let a1 = open(&format!("http://[::1]:{x}/ipv6"), Some(&remote))?;
    let t = title(&a1, 15);
    check(
        "remote context: [::1] goes to the server",
        t.clone(),
        t.starts_with("SERVER/"),
    );

    let ws = open(&format!("http://localhost:{x}/ws-page"), Some(&remote))?;
    let _ = title(&ws, 15);
    thread::sleep(Duration::from_secs(2));
    let got = log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l == "SERVER /ws (websocket)");
    check(
        "remote context: WebSocket to localhost reaches the server",
        got.to_string(),
        got,
    );

    let ext = open("http://example.com/", Some(&remote))?;
    let t = title(&ext, 20);
    let asked = log
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.contains("CONNECT example.com:80"));
    check(
        "remote context: other sites reach the proxy by name (it dials them)",
        format!("title={t:?} asked={asked}"),
        asked,
    );

    let sc = open(&format!("{SCHEME}://x/"), Some(&remote))?;
    let t = title(&sc, 10);
    check(
        "custom scheme in a context of its own",
        t.clone(),
        t == "SCHEME",
    );

    remote.set_proxy(Proxy::Socks5(p2));
    thread::sleep(Duration::from_millis(500));
    l1.navigate(&format!("http://localhost:{x}/after-switch"));
    thread::sleep(Duration::from_millis(300));
    let t = title(&l1, 15);
    check(
        "set_proxy: a new proxy port takes effect",
        t.clone(),
        t.starts_with("SERVER2/"),
    );

    let g2 = open(&format!("http://localhost:{x}/global-again"), None)?;
    let t = title(&g2, 15);
    check(
        "global context unchanged afterwards",
        t.clone(),
        t.starts_with("PC"),
    );

    println!("--- log");
    for l in log.lock().unwrap().iter() {
        println!("{l}");
    }
    drop((g, g2, l1, l2, a1, ws, ext, sc, remote));
    thread::sleep(Duration::from_millis(500));
    runtime.shutdown();
    std::process::exit(if failed == 0 { 0 } else { 1 });
}
