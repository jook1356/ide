//! One client connection: handshake, request dispatch, notifications and terminal streams.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::BytesMut;
use meninx_proto::{
    AgentHello, Attached, Mux, MuxConfig, Notify, PROTO_VERSION, ProtoError, Request, Response,
    Role, RpcMessage, RpcReceiver, SearchSummary, Stream, TextSearch, UserInfo, Welcome,
    encode_chunk,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::broadcast;
use tokio::task::AbortHandle;

use crate::pty::TermHost;
use crate::service::{Server, UserCtx};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `server.shutdown` waits for the sessions to stop gracefully before it exits
/// anyway (the daemon then kills what is left: `Server::kill_all`). Without a limit, one
/// session that cannot be stopped held the stop dialog for minutes (2026-12-03).
const SHUTDOWN_STOP_WAIT: Duration = Duration::from_secs(20);
const CHUNK: usize = 64 * 1024;

struct Conn {
    mux: Mux,
    ctx: Arc<UserCtx>,
    attachments: Mutex<HashMap<String, AbortHandle>>,
    /// `fs.watch` forwarders of this connection, by session.
    watches: Mutex<HashMap<String, AbortHandle>>,
    /// Running `search.text` of this connection: cancel flags by client search id.
    searches: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

impl Conn {
    fn reply(&self, id: u64, result: Result<Response, ProtoError>) {
        let r = self
            .mux
            .send_rpc(&RpcMessage::Response { id, result }.encode());
        if let Err(meninx_proto::MuxError::TooLarge) = r {
            let result = Err(ProtoError::new("message-too-large"));
            let _ = self
                .mux
                .send_rpc(&RpcMessage::Response { id, result }.encode());
        }
    }

    fn notify(&self, n: Notify) -> bool {
        self.mux.send_rpc(&RpcMessage::Notify(n).encode()).is_ok()
    }

    /// `fs.watch`: idempotent per connection, session and repo.
    fn watch(self: &Arc<Self>, session: &str, repo: &str) -> Result<(), ProtoError> {
        let key = crate::watch::key(session, repo);
        if self.watches.lock().unwrap().contains_key(&key) {
            return Ok(());
        }
        let mut rx = self.ctx.watch(session, repo)?;
        let conn = self.clone();
        let sid = session.to_owned();
        let rid = repo.to_owned();
        let task = tokio::spawn(async move {
            loop {
                let n = match rx.recv().await {
                    Ok(n) => n,
                    Err(broadcast::error::RecvError::Lagged(_)) => Notify::FsChanged {
                        session: sid.clone(),
                        repo: rid.clone(),
                        paths: Vec::new(),
                        rescan: true,
                    },
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                if !conn.notify(n) {
                    return;
                }
            }
        });
        let old = self
            .watches
            .lock()
            .unwrap()
            .insert(key, task.abort_handle());
        if let Some(old) = old {
            // A concurrent watch of the same worktree won the race: keep one reference.
            old.abort();
            self.ctx.unwatch(session, repo);
        }
        Ok(())
    }

    fn unwatch(&self, session: &str, repo: &str) {
        let key = crate::watch::key(session, repo);
        if let Some(h) = self.watches.lock().unwrap().remove(&key) {
            h.abort();
            self.ctx.unwatch(session, repo);
        }
    }

    /// `search.text`: validate, reply, then stream hits and a final `SearchDone`.
    fn search(self: &Arc<Self>, id: u64, search: u64, query: TextSearch) {
        let cancel = Arc::new(AtomicBool::new(false));
        let conn = self.clone();
        tokio::spawn(async move {
            let ctx = conn.ctx.clone();
            let q = query.clone();
            let prepared = tokio::task::spawn_blocking(move || ctx.search_prepare(&q))
                .await
                .unwrap_or_else(|e| Err(ProtoError::internal(e)));
            let (roots, prepared) = match prepared {
                Ok(p) => p,
                Err(e) => {
                    conn.reply(id, Err(e));
                    return;
                }
            };
            if let Some(old) = conn.searches.lock().unwrap().insert(search, cancel.clone()) {
                old.store(true, Ordering::Relaxed);
            }
            conn.reply(id, Ok(Response::Unit));
            let c2 = conn.clone();
            let flag = cancel.clone();
            let summary = tokio::task::spawn_blocking(move || {
                let refs: Vec<(String, &std::path::Path)> =
                    roots.iter().map(|(r, j)| (r.clone(), j.root())).collect();
                crate::search::run_text(&refs, &prepared, &flag, |hits| {
                    c2.notify(Notify::SearchHits { search, hits })
                })
            })
            .await
            .unwrap_or_else(|e| SearchSummary {
                matches: 0,
                files: 0,
                searched: 0,
                truncated: false,
                cancelled: false,
                error: Some(ProtoError::internal(e)),
            });
            {
                let mut s = conn.searches.lock().unwrap();
                if s.get(&search).is_some_and(|f| Arc::ptr_eq(f, &cancel)) {
                    s.remove(&search);
                }
            }
            conn.notify(Notify::SearchDone { search, summary });
        });
    }
}

impl Server {
    /// Serve one connection until it closes. `user` is the identity established by the
    /// transport (local socket / stdio: the server's OS user).
    pub async fn serve<T>(self: &Arc<Self>, io: T, user: UserInfo)
    where
        T: AsyncRead + AsyncWrite + Send + 'static,
    {
        self.connection_opened();
        serve_inner(self.clone(), io, user).await;
        self.connection_closed();
    }
}

async fn serve_inner<T>(server: Arc<Server>, io: T, user: UserInfo)
where
    T: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mux, mut rx) = Mux::new(io, MuxConfig::new(Role::Server));
    let reply = |id, result| {
        let _ = mux.send_rpc(&RpcMessage::Response { id, result }.encode());
    };

    // Handshake.
    let first = match tokio::time::timeout(HANDSHAKE_TIMEOUT, rx.recv()).await {
        Ok(Some(b)) => b,
        _ => return,
    };
    let (id, hello) = match RpcMessage::decode(&first) {
        Ok(RpcMessage::Request {
            id,
            req: Request::Hello(h),
        }) => (id, h),
        Ok(RpcMessage::Request { id, .. }) => {
            reply(id, Err(ProtoError::new("not-handshaken")));
            mux.close();
            return;
        }
        _ => {
            mux.close();
            return;
        }
    };
    if hello.proto_version != PROTO_VERSION {
        reply(
            id,
            Err(ProtoError::new("proto-version")
                .arg("server", PROTO_VERSION.to_string())
                .arg("client", hello.proto_version.to_string())),
        );
        mux.close();
        return;
    }
    let ctx = match server.authorize(&user) {
        Ok(c) => c,
        Err(e) => {
            reply(id, Err(e));
            mux.close();
            return;
        }
    };
    if let Some(agent) = hello.agent {
        serve_agent(&server, ctx, mux.clone(), rx, id, agent).await;
        return;
    }
    let (token, resumed) = server.resume(hello.resume.as_ref().map(|t| t.0.as_str()));
    let app = ctx.app_connected(&token);
    tracing::info!(
        "client connected: user={} client={} resumed={resumed}",
        user.id,
        hello.client_version
    );
    reply(
        id,
        Ok(Response::Welcome(Welcome {
            proto_version: PROTO_VERSION,
            server_version: crate::build().short(),
            user: user.clone(),
            capabilities: [
                "providers",
                "accounts",
                "configurations",
                "sessions",
                "term",
                "files",
                "repos",
                "browse-pick",
                "search",
                "git",
                "def",
                // --- pull requests and agent prompts
                "pr",
                "send-prompt",
                // --- browser tunnels (docs/remote-browser.md)
                "net-connect",
            ]
            .map(String::from)
            .to_vec(),
            resume_token: meninx_proto::ResumeToken(token),
            resumed,
            server_instance: server.instance().to_owned(),
        })),
    );

    let conn = Arc::new(Conn {
        mux: mux.clone(),
        ctx: ctx.clone(),
        attachments: Mutex::new(HashMap::new()),
        watches: Mutex::new(HashMap::new()),
        searches: Mutex::new(HashMap::new()),
    });
    let forwarder = tokio::spawn(forward_notifications(mux.clone(), ctx.subscribe(), ctx.clone(), app));

    while let Some(msg) = rx.recv().await {
        let (id, req) = match RpcMessage::decode(&msg) {
            Ok(RpcMessage::Request { id, req }) => (id, req),
            Ok(_) => continue,
            Err(e) => {
                tracing::warn!("bad message: {e}");
                // A request this build cannot read (a client of other sources): answer it with
                // the error and keep the connection, else the client reconnects and resends it.
                match RpcMessage::request_id(&msg) {
                    Some(id) => {
                        conn.reply(id, Err(e));
                        continue;
                    }
                    None => break,
                }
            }
        };
        match req {
            Request::Hello(_) => conn.reply(id, Err(ProtoError::new("bad-request"))),
            Request::Ping => conn.reply(id, Ok(Response::Pong)),
            Request::TermWrite { session, bytes } => {
                conn.ctx.app_input(app);
                conn.reply(id, conn.ctx.term_write(&session, bytes).map(|_| Response::Unit));
            }
            Request::TermResize {
                session,
                cols,
                rows,
            } => conn.reply(
                id,
                conn.ctx
                    .term_resize(&session, cols, rows)
                    .map(|_| Response::Unit),
            ),
            Request::TermAttach {
                session,
                from_offset,
            } => {
                let r = attach(&conn, &session, from_offset);
                conn.reply(id, r.map(Response::Attached));
            }
            Request::NetConnect { host, port } => {
                let conn = conn.clone();
                tokio::spawn(async move {
                    let r = net_connect(&conn, &host, port).await;
                    conn.reply(id, r.map(|stream| Response::NetConnected { stream }));
                });
            }
            Request::ServerShutdown => {
                let (conn, server) = (conn.clone(), server.clone());
                tokio::spawn(async move {
                    conn.ctx.audit_action("server.shutdown", "");
                    let s = server.clone();
                    let stop = tokio::task::spawn_blocking(move || s.stop_all());
                    if tokio::time::timeout(SHUTDOWN_STOP_WAIT, stop).await.is_err() {
                        tracing::warn!(
                            "sessions did not all stop within {SHUTDOWN_STOP_WAIT:?}; exiting anyway"
                        );
                    }
                    conn.reply(id, Ok(Response::Unit));
                    tracing::info!("shutdown requested by a client");
                    server.request_shutdown();
                });
            }
            Request::FsWatch { session, repo } => {
                let r = conn.watch(&session, &repo).map(|_| Response::Unit);
                conn.reply(id, r);
            }
            Request::FsUnwatch { session, repo } => {
                conn.unwatch(&session, &repo);
                conn.reply(id, Ok(Response::Unit));
            }
            Request::SearchText { search, query } => conn.search(id, search, query),
            Request::SearchCancel { search } => {
                if let Some(f) = conn.searches.lock().unwrap().get(&search) {
                    f.store(true, Ordering::Relaxed);
                }
                conn.reply(id, Ok(Response::Unit));
            }
            Request::AgentReply { request, result } => {
                conn.ctx.agent_reply(request, app, result);
                conn.reply(id, Ok(Response::Unit));
            }
            Request::UiReport { state } => {
                conn.ctx.ui_report(app, state);
                conn.reply(id, Ok(Response::Unit));
            }
            Request::WidgetCall { session, widget, tool, args } => {
                // Async: an app-carried tool waits for an app's answer.
                let conn = conn.clone();
                tokio::spawn(async move {
                    let r = conn.ctx.widget_call(&session, &widget, &tool, &args).await;
                    conn.reply(id, r.map(Response::AgentResult));
                });
            }
            Request::WidgetHost { session, widget, method, args } => {
                // Async: `exec` may run for minutes.
                let conn = conn.clone();
                tokio::spawn(async move {
                    let r = conn.ctx.widget_host(&session, &widget, &method, &args).await;
                    conn.reply(id, r.map(Response::AgentResult));
                });
            }
            Request::CanvasCall { session, canvas, name, args } => {
                // Async: the user may be asked, `exec` may run for minutes.
                let conn = conn.clone();
                tokio::spawn(async move {
                    let r = conn.ctx.canvas_call(&session, &canvas, &name, &args).await;
                    conn.reply(id, Ok(Response::AgentResult(r)));
                });
            }
            Request::TermDetach { session } => {
                if let Some(h) = conn.attachments.lock().unwrap().remove(&session) {
                    h.abort();
                }
                conn.reply(id, Ok(Response::Unit));
            }
            other => {
                let conn = conn.clone();
                tokio::spawn(async move {
                    let ctx = conn.ctx.clone();
                    let r = tokio::task::spawn_blocking(move || ctx.handle_blocking(other))
                        .await
                        .unwrap_or_else(|e| Err(ProtoError::internal(e)));
                    conn.reply(id, r);
                });
            }
        }
    }

    forwarder.abort();
    conn.ctx.app_left(app);
    for (_, h) in conn.attachments.lock().unwrap().drain() {
        h.abort();
    }
    let watched: Vec<String> = conn.watches.lock().unwrap().keys().cloned().collect();
    for k in watched {
        if let Some((s, r)) = k.split_once(':') {
            conn.unwatch(s, r);
        }
    }
    for (_, f) in conn.searches.lock().unwrap().drain() {
        f.store(true, Ordering::Relaxed);
    }
    mux.close();
    tracing::info!("client disconnected: user={}", user.id);
}

/// An agent bridge connection (`meninx-server mcp` of one session's agent): checked against the
/// session's bridge token, then only `agent.*` requests (and pings), no notifications.
async fn serve_agent(
    server: &Arc<Server>,
    ctx: Arc<UserCtx>,
    mux: Mux,
    mut rx: RpcReceiver,
    id: u64,
    agent: AgentHello,
) {
    let send = |id, result| {
        let _ = mux.send_rpc(&RpcMessage::Response { id, result }.encode());
    };
    if !ctx.agent_check(&agent.session, &agent.token) {
        tracing::warn!("agent bridge: refused a connection for session {}", agent.session);
        send(id, Err(ProtoError::new("unauthorized")));
        mux.close();
        return;
    }
    tracing::info!("agent bridge connected: session {}", agent.session);
    send(
        id,
        Ok(Response::Welcome(Welcome {
            proto_version: PROTO_VERSION,
            server_version: crate::build().short(),
            user: ctx.user().clone(),
            capabilities: vec!["agent".to_owned()],
            resume_token: meninx_proto::ResumeToken(String::new()),
            resumed: false,
            server_instance: server.instance().to_owned(),
        })),
    );
    // The running `meninx_wait_session` calls by request id: a wait takes the messages it
    // waits for, so it must stop when the agent no longer waits (`AgentCancelCall`,
    // `AgentCancel`, the bridge gone; a bridge that runs one call at a time: its next call).
    let mut waits: HashMap<u64, tokio::task::AbortHandle> = HashMap::new();
    let stop = |waits: &mut HashMap<u64, tokio::task::AbortHandle>| {
        for (_, w) in waits.drain() {
            w.abort();
        }
    };
    while let Some(msg) = rx.recv().await {
        let (id, req) = match RpcMessage::decode(&msg) {
            Ok(RpcMessage::Request { id, req }) => (id, req),
            Ok(_) => continue,
            Err(e) => {
                // Answer a request this build cannot read so the bridge does not wait for it.
                if let Some(id) = RpcMessage::request_id(&msg) {
                    send(id, Err(e));
                }
                continue;
            }
        };
        match req {
            Request::Ping => send(id, Ok(Response::Pong)),
            Request::AgentTools => {
                let remote = ctx.resolve_session(&agent.session).is_ok_and(|s| s.remote().is_some());
                send(id, Ok(Response::AgentTools(crate::bridge::tools_for(remote))))
            }
            Request::AgentHook { event } => {
                use meninx_proto::AgentHookEvent as E;
                if matches!(event, E::PreEdit { .. } | E::PreShell { .. }) {
                    // May wait for the user (write guard): off the connection's loop.
                    let (ctx, mux, session) = (ctx.clone(), mux.clone(), agent.session.clone());
                    tokio::spawn(async move {
                        let deny = ctx.agent_tool_hook(&session, event).await;
                        let result = Ok(Response::AgentHookDecision(deny));
                        let _ = mux.send_rpc(&RpcMessage::Response { id, result }.encode());
                    });
                } else {
                    // Takes the session store's lock (blocking): off the async workers, which
                    // also carry every terminal stream.
                    let (c, session) = (ctx.clone(), agent.session.clone());
                    let deny = tokio::task::spawn_blocking(move || c.agent_hook(&session, event))
                        .await
                        .unwrap_or(None);
                    send(id, Ok(Response::AgentHookDecision(deny)));
                }
            }
            Request::AgentCall { tool, args } => {
                // A bridge that runs one call at a time: a new call means a wait still running
                // here was given up (an older one does not send `AgentCancel`). Otherwise
                // the wait runs on beside this call (the agent's CLI moved it to the
                // background and still takes its answer).
                if !agent.concurrent {
                    stop(&mut waits);
                }
                waits.retain(|_, w| !w.is_finished());
                let is_wait = tool == crate::bridge::TOOL_WAIT;
                let (ctx, mux, session) = (ctx.clone(), mux.clone(), agent.session.clone());
                let task = tokio::spawn(async move {
                    ctx.audit_action("agent.call", &format!("{session} {tool}"));
                    let r = ctx.agent_call(&session, &tool, &args).await;
                    let result = Ok(Response::AgentResult(r));
                    let _ = mux.send_rpc(&RpcMessage::Response { id, result }.encode());
                });
                if is_wait {
                    waits.insert(id, task.abort_handle());
                }
            }
            Request::AgentCancel => {
                // Only waits stop: other calls (a question to the user, a canvas form) end
                // by themselves, and stopping them halfway could leave work half done.
                stop(&mut waits);
                send(id, Ok(Response::Unit));
            }
            Request::AgentCancelCall { call } => {
                if let Some(w) = waits.remove(&call) {
                    w.abort();
                }
                send(id, Ok(Response::Unit));
            }
            other => send(
                id,
                Err(ProtoError::new("bad-request").arg("method", other.method())),
            ),
        }
    }
    // Nobody is left to answer: a running wait must not take messages.
    stop(&mut waits);
    mux.close();
    tracing::info!("agent bridge disconnected: session {}", agent.session);
}

async fn forward_notifications(mux: Mux, mut rx: broadcast::Receiver<Notify>, ctx: Arc<UserCtx>, app: u64) {
    loop {
        tokio::select! {
            _ = mux.closed() => return,
            n = rx.recv() => match n {
                Ok(n) => {
                    if !ctx.addressed(&n, app) {
                        continue;
                    }
                    if mux.send_rpc(&RpcMessage::Notify(n).encode()).is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Missed events: make the client re-fetch.
                    let _ = mux.send_rpc(&RpcMessage::Notify(Notify::SessionsChanged).encode());
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

/// How long `net.connect` waits for the TCP connection.
const NET_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// `net.connect`: dial `host:port` from this machine and tunnel it over a new data stream
/// (`docs/remote-browser.md`). No host policy: the client is this OS user, who has a shell here.
async fn net_connect(conn: &Arc<Conn>, host: &str, port: u16) -> Result<u32, ProtoError> {
    conn.ctx.audit_action("net.connect", &format!("{host}:{port}"));
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let tcp = match tokio::time::timeout(
        NET_CONNECT_TIMEOUT,
        tokio::net::TcpStream::connect((host, port)),
    )
    .await
    {
        Err(_) => return Err(net_error("net-timeout", host, port)),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            return Err(net_error("net-refused", host, port));
        }
        Ok(Err(e)) => {
            return Err(net_error("net-unreachable", host, port).arg("detail", e.to_string()));
        }
        Ok(Ok(tcp)) => tcp,
    };
    let _ = tcp.set_nodelay(true);
    let stream = conn
        .mux
        .open_stream()
        .map_err(|_| ProtoError::new("disconnected"))?;
    let id = stream.id();
    tokio::spawn(stream.splice(tcp));
    Ok(id)
}

fn net_error(id: &str, host: &str, port: u16) -> ProtoError {
    ProtoError::new(id)
        .arg("host", host)
        .arg("port", port.to_string())
}

fn attach(conn: &Arc<Conn>, session: &str, from: Option<u64>) -> Result<Attached, ProtoError> {
    let host = conn.ctx.term_host(session)?;
    let (start, reset) = host.resolve(from);
    let stream = conn
        .mux
        .open_stream()
        .map_err(|_| ProtoError::new("disconnected"))?;
    let stream_id = stream.id();
    let task = tokio::spawn(pump(host, stream, start, reset));
    if let Some(old) = conn
        .attachments
        .lock()
        .unwrap()
        .insert(session.to_owned(), task.abort_handle())
    {
        old.abort();
    }
    Ok(Attached {
        session: session.to_owned(),
        stream: stream_id,
        start_offset: start,
        reset,
    })
}

/// Stream the ring from `next` onwards. Reads at the client's pace (credit-limited); if the
/// client falls more than the ring size behind, the next chunk restarts at the ring start
/// with the reset flag.
///
/// A replay that starts at the ring start after older output was dropped ends in a screen
/// snapshot ([`TermHost::replay_snapshot`]) sent in place of the newest ring bytes: the
/// dropped part held mode switches (mouse reporting, ...) and the screen the later bytes draw
/// on. The ring bytes before it still give the client its scrollback, read at the size they
/// were made for (size markers, `meninx_proto::term::size_marker`).
async fn pump(host: Arc<TermHost>, stream: Stream, mut next: u64, mut reset: bool) {
    let tx = stream.sender();
    let mut end_rx = host.subscribe_end();
    let mut buf = BytesMut::new();
    let mut snapshot: Option<(u64, Vec<u8>)> = None;
    loop {
        end_rx.borrow_and_update();
        let mut r = host.read(next, CHUNK);
        if reset || r.reset {
            snapshot = host.replay_snapshot(r.offset);
        }
        if let Some((at, _)) = &snapshot
            && r.offset + r.bytes.len() as u64 > *at
        {
            if r.offset >= *at {
                let (at, bytes) = snapshot.take().unwrap();
                encode_chunk(at, reset || r.reset, &bytes, &mut buf);
                reset = false;
                next = at + bytes.len() as u64;
                if tx.send(buf.split().freeze()).await.is_err() {
                    break;
                }
                continue;
            }
            r.bytes.truncate((*at - r.offset) as usize);
        }
        if r.bytes.is_empty() {
            tokio::select! {
                ch = end_rx.changed() => if ch.is_err() { break },
                _ = tx.closed() => break,
            }
            continue;
        }
        // A replay that restarts mid-stream first gets the size the dropped part set last, in
        // front of the ring bytes (the offsets before them are gone, so they take those).
        let marker = (reset || r.reset)
            .then(|| host.size_marker_at(r.offset))
            .flatten()
            .filter(|m| m.len() as u64 <= r.offset);
        match marker {
            Some(mut m) => {
                let at = r.offset - m.len() as u64;
                m.extend_from_slice(&r.bytes);
                encode_chunk(at, true, &m, &mut buf);
            }
            None => encode_chunk(r.offset, reset || r.reset, &r.bytes, &mut buf),
        }
        reset = false;
        next = r.offset + r.bytes.len() as u64;
        if tx.send(buf.split().freeze()).await.is_err() {
            break;
        }
    }
    drop(stream);
}
