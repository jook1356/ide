//! Which profile do views without a context of their own open in, after a remote server's
//! context was used? (`docs/remote-browser.md`, "Start-up profile"; 2026-12-04: Local tabs got
//! `ERR_SOCKS_CONNECTION_FAILED` for this PC's `localhost` while Chrome reached it.)
//!
//! Run twice with the same scratch data dir (`MENINX_SPIKE_DATA`, default
//! `<temp>/meninx-profile-spike`), each run is one CEF process:
//!
//! 1. `cargo run -p meninx-web --example profile_spike -- prepare`: makes a context
//!    `server-x` with a SOCKS5 proxy (in process), loads a page in it and quits. Prints which
//!    profile `Local State` names last used. `prepare force` also writes `server-x` there
//!    (when an off-screen view does not make it last used by itself).
//! 2. `... -- check`: no context named `server-x` is made in this run (its proxy is gone with
//!    the first process). Loads this PC's `127.0.0.1:<port>` in a view without a context (the
//!    app before the fix) and in `BrowserContext::local` (the app after it). A view that lands
//!    in `server-x`'s profile fails through the dead proxy.

use meninx_web::{BrowserContext, Proxy, ViewOptions, WebView};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Answers every request with a page titled `PC<path>`.
fn http_server() -> SocketAddr {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    return;
                }
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let body = format!("<!doctype html><title>PC{path}</title>");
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

/// A SOCKS5 proxy (no auth, CONNECT only) that dials what it is asked.
fn socks5() -> SocketAddr {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = l.local_addr().unwrap();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            thread::spawn(move || {
                let _ = socks_conn(s);
            });
        }
    });
    addr
}

fn socks_conn(mut s: TcpStream) -> std::io::Result<()> {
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
            Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut n = [0u8; 1];
            s.read_exact(&mut n)?;
            let mut d = vec![0u8; n[0] as usize];
            s.read_exact(&mut d)?;
            String::from_utf8_lossy(&d).into_owned()
        }
        _ => return Ok(()),
    };
    let mut p = [0u8; 2];
    s.read_exact(&mut p)?;
    let Ok(up) = TcpStream::connect((host.as_str(), u16::from_be_bytes(p))) else {
        s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0])?;
        return Ok(());
    };
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    let (mut a, mut b2) = (s.try_clone()?, up.try_clone()?);
    let (mut s2, mut up2) = (s, up);
    thread::spawn(move || {
        let _ = std::io::copy(&mut a, &mut up2);
    });
    let _ = std::io::copy(&mut b2, &mut s2);
    Ok(())
}

/// The page's title once it loaded (or failed), at most `secs`.
fn title(view: &WebView, secs: u64) -> String {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let t = view.title();
        let done = !t.is_empty() && !view.url().contains(&t) && !view.is_loading();
        if done || Instant::now() > end {
            return t;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn local_state(data: &Path) -> serde_json::Value {
    std::fs::read_to_string(data.join("cef").join("Local State"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(serde_json::Value::Null)
}

fn last_used(data: &Path) -> String {
    let v = local_state(data);
    format!(
        "last_used={} last_active_profiles={}",
        v.pointer("/profile/last_used").unwrap_or(&serde_json::Value::Null),
        v.pointer("/profile/last_active_profiles").unwrap_or(&serde_json::Value::Null)
    )
}

fn open(runtime: &meninx_web::WebRuntime, url: &str, ctx: Option<&BrowserContext>) -> anyhow::Result<WebView> {
    WebView::with_options(
        runtime,
        url,
        ViewOptions {
            context: ctx.cloned(),
            caret_probe: false,
            ..Default::default()
        },
    )
}

fn main() -> anyhow::Result<()> {
    if let Some(code) = meninx_web::maybe_run_subprocess() {
        std::process::exit(code);
    }
    tracing_subscriber::fmt().with_env_filter("meninx_web=info").init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let phase = args.first().map(String::as_str).unwrap_or("");
    let force = args.get(1).is_some_and(|a| a == "force");
    let data = std::env::var_os("MENINX_SPIKE_DATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("meninx-profile-spike"));
    println!("data: {}", data.display());
    println!("before start: {}", last_used(&data));
    let mut settings = meninx_web::RuntimeSettings::new(&data);
    settings.force_cpu = true;
    let runtime = meninx_web::initialize(settings)?;
    let pc = http_server();
    let mut failed = 0;

    match phase {
        "prepare" => {
            let proxy = socks5();
            let remote = BrowserContext::new(&runtime, "server-x", Proxy::Socks5(proxy))?;
            thread::sleep(Duration::from_millis(500));
            let v = open(&runtime, &format!("http://127.0.0.1:{}/remote", pc.port()), Some(&remote))?;
            println!("server-x tab: {}", title(&v, 15));
            thread::sleep(Duration::from_secs(2));
            drop((v, remote));
            thread::sleep(Duration::from_millis(500));
            runtime.shutdown();
            println!("after quitting: {}", last_used(&data));
            if force {
                let mut v = local_state(&data);
                v["profile"]["last_used"] = serde_json::json!("server-x");
                v["profile"]["last_active_profiles"] = serde_json::json!(["server-x"]);
                std::fs::write(data.join("cef").join("Local State"), serde_json::to_string(&v)?)?;
                println!("forced: {}", last_used(&data));
            }
        }
        "check" => {
            thread::sleep(Duration::from_millis(500));
            let url = format!("http://127.0.0.1:{}/", pc.port());
            let g = open(&runtime, &format!("{url}no-context"), None)?;
            let t = title(&g, 20);
            let ok = t.starts_with("PC");
            failed += (!ok) as i32;
            println!("{} no context (the app before the fix): {t:?}", if ok { "PASS" } else { "FAIL" });
            let local = BrowserContext::local(&runtime)?;
            thread::sleep(Duration::from_millis(500));
            let l = open(&runtime, &format!("{url}local-context"), Some(&local))?;
            let t = title(&l, 20);
            let ok = t.starts_with("PC");
            failed += (!ok) as i32;
            println!("{} BrowserContext::local (the fix): {t:?}", if ok { "PASS" } else { "FAIL" });
            drop((g, l, local));
            thread::sleep(Duration::from_millis(500));
            runtime.shutdown();
            println!("after quitting: {}", last_used(&data));
        }
        _ => anyhow::bail!("usage: profile_spike prepare [force] | check"),
    }
    std::process::exit(if failed == 0 { 0 } else { 1 });
}
