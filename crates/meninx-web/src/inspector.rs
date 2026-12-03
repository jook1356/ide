//! DevTools of off-screen pages ([`crate::WebView::open_dev_tools_view`]; windowed pages get
//! CEF's own DevTools in a child window instead): Chrome's DevTools front end
//! (`devtools://devtools/bundled/devtools_app.html`) in an ordinary off-screen view, talking
//! the DevTools protocol to the inspected page over a WebSocket this process serves. Goes with
//! the off-screen browser (stage 11 of the windowed browser plan, `docs/windowed-browser.md`).
//!
//! CEF 156 cannot render its own DevTools off screen (`ShowDevTools` with a windowless
//! `WindowInfo` logs "Windowless rendering is not supported for this DevTools window"), so the
//! front end is loaded like a remote-debugging one (`?ws=`), but no remote-debugging port is
//! opened: the socket listens on 127.0.0.1 only, each page gets its own random 128-bit path,
//! and only the DevTools front end's origin (`devtools://devtools`) is let in. Requests go to
//! the page with `send_dev_tools_message` (their ids renumbered into this crate's id space, so
//! they never collide with the agent bridge's calls in `devtools.rs`); answers to them and all
//! events come back through a message observer of the page.

use cef::*;
use serde_json::Value;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tungstenite::Message;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};

use crate::devtools::{SendRegistration, next_message_id, on_ui};
use crate::view::ViewShared;

/// The front end's page; `?ws=` is filled in per page.
const FRONT_END: &str = "devtools://devtools/bundled/devtools_app.html";
/// The only origin let in: the DevTools front end itself.
const FRONT_END_ORIGIN: &str = "devtools://devtools";
/// How long a socket read waits before the connection sends what the page answered.
const POLL: Duration = Duration::from_millis(15);

/// The listening port, once started.
static SERVER: OnceLock<Result<u16, String>> = OnceLock::new();
/// Pages by their socket path (without the leading `/`).
static ROUTES: Mutex<Vec<(String, Weak<ViewShared>)>> = Mutex::new(Vec::new());
static NEXT_CONN: AtomicU64 = AtomicU64::new(1);

/// Per-page bridge state (in [`crate::devtools::CdpState`]).
#[derive(Default)]
pub(crate) struct Bridge {
    /// The page's socket path, made on first use.
    token: Mutex<Option<String>>,
    /// Connected front ends: id and where their messages go.
    conns: Arc<Conns>,
    /// Requests sent for a front end: our id -> (connection, the front end's id).
    pending: Arc<Pending>,
    /// The observer's registration and the browser generation it was made for.
    registration: Mutex<Option<(u64, SendRegistration)>>,
}

/// The address of a front end inspecting `page` (starts the socket server on first use).
pub(crate) fn front_end_url(page: &Arc<ViewShared>) -> anyhow::Result<String> {
    let port = SERVER
        .get_or_init(start)
        .clone()
        .map_err(|e| anyhow::anyhow!("DevTools socket: {e}"))?;
    let token = {
        let mut t = page.cdp.bridge.token.lock().unwrap();
        match &*t {
            Some(t) => t.clone(),
            None => {
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("random token: {e}"))?;
                let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                let mut routes = ROUTES.lock().unwrap();
                routes.retain(|(_, p)| p.strong_count() > 0);
                routes.push((token.clone(), Arc::downgrade(page)));
                *t = Some(token.clone());
                token
            }
        }
    };
    Ok(format!("{FRONT_END}?ws=127.0.0.1:{port}/{token}"))
}

fn start() -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    std::thread::Builder::new()
        .name("devtools-socket".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = std::thread::Builder::new()
                    .name("devtools-conn".into())
                    .spawn(move || serve(stream));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(port)
}

fn refuse(status: u16) -> ErrorResponse {
    let mut r = ErrorResponse::new(None);
    *r.status_mut() = tungstenite::http::StatusCode::from_u16(status).unwrap_or_default();
    r
}

/// One front end's connection: its requests to the page, the page's answers and events back.
// The handshake callback's error type is tungstenite's.
#[allow(clippy::result_large_err)]
fn serve(stream: TcpStream) {
    // Filled by the handshake (the error type keeps the callback, so it owns its slot).
    let slot: Arc<Mutex<Option<Arc<ViewShared>>>> = Arc::default();
    let found_slot = slot.clone();
    let ws = tungstenite::accept_hdr(stream, move |req: &Request, resp: Response| {
        let origin = req.headers().get("origin").and_then(|v| v.to_str().ok());
        if origin != Some(FRONT_END_ORIGIN) {
            return Err(refuse(403));
        }
        let path = req.uri().path().trim_start_matches('/');
        let found = ROUTES
            .lock()
            .unwrap()
            .iter()
            .find(|(t, _)| t == path)
            .and_then(|(_, p)| p.upgrade());
        match found {
            Some(p) => {
                *found_slot.lock().unwrap() = Some(p);
                Ok(resp)
            }
            None => Err(refuse(404)),
        }
    });
    let page = slot.lock().unwrap().take();
    let (Ok(mut ws), Some(page)) = (ws, page) else { return };
    let page = Arc::downgrade(&page);
    let conn = NEXT_CONN.fetch_add(1, Relaxed);
    let (tx, rx) = mpsc::channel::<String>();
    {
        let Some(p) = page.upgrade() else { return };
        p.cdp.bridge.conns.lock().unwrap().push((conn, tx));
    }
    let _ = ws.get_ref().set_read_timeout(Some(POLL));
    let _ = ws.get_ref().set_nodelay(true);
    loop {
        let Some(p) = page.upgrade().filter(|p| !p.closed.load(SeqCst)) else { break };
        match ws.read() {
            Ok(Message::Text(t)) => request(&p, conn, t.as_str()),
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
        drop(p);
        let mut failed = false;
        while let Ok(out) = rx.try_recv() {
            if ws.send(Message::text(out)).is_err() {
                failed = true;
                break;
            }
        }
        if failed {
            break;
        }
    }
    if let Some(p) = page.upgrade() {
        let b = &p.cdp.bridge;
        b.conns.lock().unwrap().retain(|(c, _)| *c != conn);
        b.pending.lock().unwrap().retain(|_, (c, _)| *c != conn);
    }
}

/// A front end's request: renumbered and sent to the page on CEF's UI thread.
fn request(page: &Arc<ViewShared>, conn: u64, text: &str) {
    let Ok(mut msg) = serde_json::from_str::<Value>(text) else { return };
    let Some(their) = msg.get("id").cloned() else { return };
    let ours = next_message_id() as i64;
    msg["id"] = Value::from(ours);
    page.cdp.bridge.pending.lock().unwrap().insert(ours, (conn, their));
    let bytes = msg.to_string().into_bytes();
    let sh = page.clone();
    on_ui(move || {
        let Some(host) = sh.host() else {
            return fail(&sh, ours, "the page is not ready yet");
        };
        observe(&sh, &host);
        if host.send_dev_tools_message(Some(&bytes)) != 1 {
            fail(&sh, ours, "DevTools did not take the request");
        }
    });
}

/// Answers request `ours` with a protocol error.
fn fail(page: &ViewShared, ours: i64, why: &str) {
    let b = &page.cdp.bridge;
    let Some((conn, their)) = b.pending.lock().unwrap().remove(&ours) else { return };
    let answer = serde_json::json!({"id": their, "error": {"code": -32000, "message": why}});
    send_to(&b.conns, conn, answer.to_string());
}

fn send_to(conns: &Conns, conn: u64, text: String) {
    if let Some((_, tx)) = conns.lock().unwrap().iter().find(|(c, _)| *c == conn) {
        let _ = tx.send(text);
    }
}

/// Registers the page's bridge observer for its current browser (on the UI thread).
fn observe(page: &ViewShared, host: &BrowserHost) {
    let generation = page.generation.load(SeqCst);
    let b = &page.cdp.bridge;
    let mut reg = b.registration.lock().unwrap();
    if reg.as_ref().map(|r| r.0) != Some(generation) {
        let mut observer = Observer::new(Arc::downgrade(&b.conns), Arc::downgrade(&b.pending));
        *reg = host
            .add_dev_tools_message_observer(Some(&mut observer))
            .map(|r| (generation, SendRegistration(r)));
    }
}

type Conns = Mutex<Vec<(u64, mpsc::Sender<String>)>>;
type Pending = Mutex<HashMap<i64, (u64, Value)>>;

wrap_dev_tools_message_observer! {
    struct Observer {
        conns: Weak<Conns>,
        pending: Weak<Pending>,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(
            &self,
            _browser: Option<&mut Browser>,
            message: Option<&[u8]>,
        ) -> ::std::os::raw::c_int {
            let (Some(conns), Some(pending)) = (self.conns.upgrade(), self.pending.upgrade()) else {
                return 0;
            };
            let Some(message) = message else { return 0 };
            let Ok(mut msg) = serde_json::from_slice::<Value>(message) else { return 0 };
            match msg.get("id").and_then(Value::as_i64) {
                // An answer: only ours (the agent bridge's observer takes the others).
                Some(id) => {
                    let Some((conn, their)) = pending.lock().unwrap().remove(&id) else { return 0 };
                    msg["id"] = their;
                    send_to(&conns, conn, msg.to_string());
                    1
                }
                // An event: every front end of the page gets it.
                None => {
                    let text = String::from_utf8_lossy(message).into_owned();
                    for (_, tx) in conns.lock().unwrap().iter() {
                        let _ = tx.send(text.clone());
                    }
                    0
                }
            }
        }
    }
}
