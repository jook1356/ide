//! The browser proxy of a remote server (`docs/remote-browser.md` §2): a SOCKS5 listener on
//! this PC's loopback that a server's browser context sends every request to. Each connection
//! is routed by [`RouteRules`]: to the server (`net.connect`, so `localhost` is the server's)
//! or dialled from this PC.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use meninx_proto::ProtoError;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::Client;

/// How long a connection from this PC may take.
const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a browser may take to send its SOCKS5 request.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Where a connection goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Dialled by the server (`net.connect`).
    Server,
    /// Dialled from this PC.
    Local,
}

/// Which hosts a server's browser reaches through the server. Loopback hosts always do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteRules {
    /// Everything through the server (설정: 모든 주소를 서버로).
    pub all: bool,
    /// Route hosts: `jenkins.corp` (exact), `*.corp` (subdomains), `10.1.2.3`, `10.0.0.0/8`,
    /// `fd00::/8`. Entries [`check_route_host`] refuses are ignored.
    pub hosts: Vec<String>,
}

impl RouteRules {
    /// The route of a connection to `host` (a name, or an IP with or without brackets).
    pub fn route(&self, host: &str) -> Route {
        if self.all || is_loopback(host) {
            return Route::Server;
        }
        let host = normalize(host);
        let ip = host.parse::<IpAddr>().ok();
        let hit = self
            .hosts
            .iter()
            .filter_map(|h| Pattern::parse(h))
            .any(|p| p.matches(&host, ip));
        if hit { Route::Server } else { Route::Local }
    }
}

/// Why a route host is refused (the settings field shows it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteHostError {
    Empty,
    /// `*` alone: use [`RouteRules::all`].
    Everything,
    /// Not a host name, `*.suffix`, IP or CIDR range.
    Invalid,
    /// Loopback: always routed to the server already.
    Loopback,
}

/// Checks a route host typed in the settings; `Ok` is the form to store.
pub fn check_route_host(input: &str) -> Result<String, RouteHostError> {
    let s = normalize(input);
    if s.is_empty() {
        return Err(RouteHostError::Empty);
    }
    if s == "*" || s == "*." {
        return Err(RouteHostError::Everything);
    }
    if is_loopback(&s) {
        return Err(RouteHostError::Loopback);
    }
    match Pattern::parse(&s) {
        Some(Pattern::Ip(ip)) => Ok(ip.to_string()),
        Some(_) => Ok(s),
        None => Err(RouteHostError::Invalid),
    }
}

/// `localhost`, `*.localhost`, `127.0.0.0/8`, `::1` (and `::ffff:127.x`).
pub fn is_loopback(host: &str) -> bool {
    let h = normalize(host);
    if h == "localhost" || h.ends_with(".localhost") {
        return true;
    }
    match h.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback(),
        Ok(IpAddr::V6(v6)) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Err(_) => false,
    }
}

/// Lower case, no brackets, no trailing dot.
fn normalize(host: &str) -> String {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    h.trim_end_matches('.').to_ascii_lowercase()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pattern {
    Exact(String),
    /// `*.suffix`: subdomains of `suffix` (not `suffix` itself).
    Subdomains(String),
    Ip(IpAddr),
    Cidr(IpAddr, u8),
}

impl Pattern {
    fn parse(input: &str) -> Option<Pattern> {
        let s = normalize(input);
        if let Some((ip, bits)) = s.split_once('/') {
            let ip: IpAddr = normalize(ip).parse().ok()?;
            let bits: u8 = bits.parse().ok()?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            return (bits <= max).then_some(Pattern::Cidr(ip, bits));
        }
        if let Ok(ip) = s.parse::<IpAddr>() {
            return Some(Pattern::Ip(ip));
        }
        if let Some(rest) = s.strip_prefix("*.") {
            return is_host_name(rest).then(|| Pattern::Subdomains(rest.to_owned()));
        }
        is_host_name(&s).then_some(Pattern::Exact(s))
    }

    fn matches(&self, host: &str, ip: Option<IpAddr>) -> bool {
        match self {
            Pattern::Exact(h) => host == h,
            Pattern::Subdomains(suffix) => host
                .strip_suffix(suffix.as_str())
                .is_some_and(|rest| rest.ends_with('.') && rest.len() > 1),
            Pattern::Ip(p) => ip == Some(*p),
            Pattern::Cidr(net, bits) => ip.is_some_and(|ip| in_cidr(ip, *net, *bits)),
        }
    }
}

fn is_host_name(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

fn in_cidr(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

// ------------------------------------------------------------------------------ SOCKS5

/// The target of a SOCKS5 `CONNECT`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    /// A name, or an IP (IPv6 without brackets).
    host: String,
    port: u16,
}

/// SOCKS5 reply codes.
mod rep {
    pub const OK: u8 = 0;
    pub const FAILURE: u8 = 1;
    pub const HOST_UNREACHABLE: u8 = 4;
    pub const REFUSED: u8 = 5;
    pub const COMMAND_NOT_SUPPORTED: u8 = 7;
    pub const ADDRESS_NOT_SUPPORTED: u8 = 8;
}

/// Reads the greeting and the request; answers the greeting. `Err(Some(code))`: answer the
/// request with that code, `Err(None)`: just close.
async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) -> Result<Target, Option<u8>> {
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await.map_err(|_| None)?;
    if head[0] != 5 {
        return Err(None);
    }
    let mut methods = vec![0u8; head[1] as usize];
    s.read_exact(&mut methods).await.map_err(|_| None)?;
    if !methods.contains(&0) {
        let _ = s.write_all(&[5, 0xff]).await;
        return Err(None);
    }
    s.write_all(&[5, 0]).await.map_err(|_| None)?;
    let mut req = [0u8; 4];
    s.read_exact(&mut req).await.map_err(|_| None)?;
    if req[0] != 5 {
        return Err(None);
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await.map_err(|_| None)?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut n = [0u8; 1];
            s.read_exact(&mut n).await.map_err(|_| None)?;
            let mut d = vec![0u8; n[0] as usize];
            s.read_exact(&mut d).await.map_err(|_| None)?;
            String::from_utf8(d).map_err(|_| Some(rep::ADDRESS_NOT_SUPPORTED))?
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await.map_err(|_| None)?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => return Err(Some(rep::ADDRESS_NOT_SUPPORTED)),
    };
    let mut port = [0u8; 2];
    s.read_exact(&mut port).await.map_err(|_| None)?;
    if req[1] != 1 {
        return Err(Some(rep::COMMAND_NOT_SUPPORTED));
    }
    Ok(Target {
        host: normalize(&host),
        port: u16::from_be_bytes(port),
    })
}

async fn reply<S: AsyncWrite + Unpin>(s: &mut S, code: u8) -> std::io::Result<()> {
    s.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

fn server_error_code(e: &ProtoError) -> u8 {
    match e.id.as_str() {
        "net-refused" => rep::REFUSED,
        "net-unreachable" | "net-timeout" => rep::HOST_UNREACHABLE,
        _ => rep::FAILURE,
    }
}

fn local_error_code(e: &std::io::Error) -> u8 {
    match e.kind() {
        std::io::ErrorKind::ConnectionRefused => rep::REFUSED,
        std::io::ErrorKind::TimedOut => rep::HOST_UNREACHABLE,
        _ => rep::FAILURE,
    }
}

// ------------------------------------------------------------------------------ proxy

/// Tunnels opened so far, per route (diagnostics, tests).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProxyStats {
    pub server: u64,
    pub local: u64,
    /// Connections the server could not make.
    pub server_failed: u64,
    /// Connections this PC could not make.
    pub local_failed: u64,
}

#[derive(Default)]
struct Counters {
    server: AtomicU64,
    local: AtomicU64,
    server_failed: AtomicU64,
    local_failed: AtomicU64,
}

/// The rules, and a signal for open tunnels when they change.
struct Routes {
    rules: RwLock<RouteRules>,
    changed: watch::Sender<()>,
}

impl Routes {
    fn new(rules: RouteRules) -> Self {
        Self {
            rules: RwLock::new(rules),
            changed: watch::channel(()).0,
        }
    }

    fn get(&self) -> RouteRules {
        self.rules.read().unwrap().clone()
    }

    fn set(&self, rules: RouteRules) {
        *self.rules.write().unwrap() = rules;
        self.changed.send_replace(());
    }

    /// The route of a new tunnel to `host`, and what [`Routes::rerouted`] watches for it.
    fn open(&self, host: &str) -> (Route, watch::Receiver<()>) {
        // Subscribed before the rules are read: a change in between is seen.
        let changes = self.changed.subscribe();
        (self.rules.read().unwrap().route(host), changes)
    }

    /// Returns when the rules send `host` somewhere else than `route`, the way its tunnel
    /// went. The browser keeps connections open (keep-alive, HTTP/2) and would go on using
    /// one made before the change: a host just routed through the server kept loading from
    /// this PC (2026-12-10). Such a tunnel is closed, so the browser connects again.
    async fn rerouted(&self, changes: &mut watch::Receiver<()>, host: &str, route: Route) {
        loop {
            if changes.changed().await.is_err() {
                return std::future::pending().await;
            }
            if self.rules.read().unwrap().route(host) != route {
                return;
            }
        }
    }
}

struct Shared {
    client: Client,
    routes: Routes,
    counters: Counters,
}

/// A running browser proxy. Dropping it stops the listener and its open tunnels.
pub struct BrowserProxy {
    addr: SocketAddr,
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
}

impl std::fmt::Debug for BrowserProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserProxy")
            .field("addr", &self.addr)
            .finish()
    }
}

impl BrowserProxy {
    /// Listens on `127.0.0.1:<random port>` and serves until dropped. Needs a Tokio runtime.
    pub async fn start(client: Client, rules: RouteRules) -> std::io::Result<Self> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            client,
            routes: Routes::new(rules),
            counters: Counters::default(),
        });
        let (stop, stop_rx) = watch::channel(false);
        tokio::spawn(accept_loop(listener, shared.clone(), stop_rx));
        Ok(Self { addr, shared, stop })
    }

    /// The SOCKS5 address (`Proxy::Socks5` of the browser context).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Replaces the rules. Connections made from now on use them, and open tunnels of hosts
    /// whose route changed are closed (the browser would keep using them otherwise).
    pub fn set_rules(&self, rules: RouteRules) {
        self.shared.routes.set(rules);
    }

    /// The current rules.
    pub fn rules(&self) -> RouteRules {
        self.shared.routes.get()
    }

    /// Tunnels opened so far.
    pub fn stats(&self) -> ProxyStats {
        let c = &self.shared.counters;
        ProxyStats {
            server: c.server.load(Ordering::Relaxed),
            local: c.local.load(Ordering::Relaxed),
            server_failed: c.server_failed.load(Ordering::Relaxed),
            local_failed: c.local_failed.load(Ordering::Relaxed),
        }
    }
}

impl Drop for BrowserProxy {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            r = listener.accept() => {
                let Ok((socket, _)) = r else { continue };
                let (shared, mut stop) = (shared.clone(), stop.clone());
                tokio::spawn(async move {
                    tokio::select! {
                        _ = stop.changed() => {}
                        _ = serve(socket, &shared) => {}
                    }
                });
            }
        }
    }
}

async fn serve(mut socket: TcpStream, shared: &Shared) {
    let _ = socket.set_nodelay(true);
    let target = match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(&mut socket)).await {
        Ok(Ok(t)) => t,
        Ok(Err(Some(code))) => {
            let _ = reply(&mut socket, code).await;
            return;
        }
        Ok(Err(None)) | Err(_) => return,
    };
    let (route, mut changes) = shared.routes.open(&target.host);
    let rerouted = shared.routes.rerouted(&mut changes, &target.host, route);
    let c = &shared.counters;
    match route {
        Route::Server => match shared.client.net_connect(&target.host, target.port).await {
            Ok(stream) => {
                c.server.fetch_add(1, Ordering::Relaxed);
                if reply(&mut socket, rep::OK).await.is_ok() {
                    tokio::select! {
                        _ = stream.splice(socket) => {}
                        _ = rerouted => {}
                    }
                }
            }
            Err(e) => {
                c.server_failed.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(host = %target.host, port = target.port, error = %e, "server tunnel failed");
                let _ = reply(&mut socket, server_error_code(&e)).await;
            }
        },
        Route::Local => {
            let dial = TcpStream::connect((target.host.as_str(), target.port));
            let up = match tokio::time::timeout(LOCAL_CONNECT_TIMEOUT, dial).await {
                Ok(r) => r,
                Err(_) => Err(std::io::ErrorKind::TimedOut.into()),
            };
            match up {
                Ok(mut up) => {
                    c.local.fetch_add(1, Ordering::Relaxed);
                    let _ = up.set_nodelay(true);
                    if reply(&mut socket, rep::OK).await.is_ok() {
                        tokio::select! {
                            _ = tokio::io::copy_bidirectional(&mut socket, &mut up) => {}
                            _ = rerouted => {}
                        }
                    }
                }
                Err(e) => {
                    c.local_failed.fetch_add(1, Ordering::Relaxed);
                    let _ = reply(&mut socket, local_error_code(&e)).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(hosts: &[&str]) -> RouteRules {
        RouteRules {
            all: false,
            hosts: hosts.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn loopback_always_goes_to_the_server() {
        let r = RouteRules::default();
        for h in ["localhost", "LOCALHOST.", "app.localhost", "127.0.0.1", "127.9.9.9", "::1", "[::1]", "::ffff:127.0.0.1"] {
            assert_eq!(r.route(h), Route::Server, "{h}");
        }
        for h in ["example.com", "10.0.0.1", "localhost.example.com", "::2"] {
            assert_eq!(r.route(h), Route::Local, "{h}");
        }
    }

    #[test]
    fn all_sends_everything() {
        let r = RouteRules { all: true, hosts: vec![] };
        assert_eq!(r.route("example.com"), Route::Server);
    }

    #[test]
    fn route_hosts() {
        let r = rules(&["Jenkins.Corp", "*.internal.example.com", "10.0.0.0/8", "192.168.1.5", "fd00::/8", "not a host"]);
        assert_eq!(r.route("jenkins.corp"), Route::Server);
        assert_eq!(r.route("jenkins.corp."), Route::Server);
        assert_eq!(r.route("x.jenkins.corp"), Route::Local);
        assert_eq!(r.route("a.internal.example.com"), Route::Server);
        assert_eq!(r.route("a.b.internal.example.com"), Route::Server);
        assert_eq!(r.route("internal.example.com"), Route::Local);
        assert_eq!(r.route("xinternal.example.com"), Route::Local);
        assert_eq!(r.route("10.20.30.40"), Route::Server);
        assert_eq!(r.route("11.0.0.1"), Route::Local);
        assert_eq!(r.route("192.168.1.5"), Route::Server);
        assert_eq!(r.route("192.168.1.6"), Route::Local);
        assert_eq!(r.route("fd12::1"), Route::Server);
        assert_eq!(r.route("[fd12::1]"), Route::Server);
        assert_eq!(r.route("fe80::1"), Route::Local);
        // Names are not resolved to match ranges.
        assert_eq!(r.route("ten.example"), Route::Local);
    }

    #[test]
    fn checking_route_hosts() {
        assert_eq!(check_route_host(" Jenkins.Corp "), Ok("jenkins.corp".into()));
        assert_eq!(check_route_host("*.corp"), Ok("*.corp".into()));
        assert_eq!(check_route_host("10.0.0.0/8"), Ok("10.0.0.0/8".into()));
        assert_eq!(check_route_host("[fd00::1]"), Ok("fd00::1".into()));
        assert_eq!(check_route_host(""), Err(RouteHostError::Empty));
        assert_eq!(check_route_host("*"), Err(RouteHostError::Everything));
        assert_eq!(check_route_host("localhost"), Err(RouteHostError::Loopback));
        assert_eq!(check_route_host("127.0.0.1"), Err(RouteHostError::Loopback));
        assert_eq!(check_route_host("a b"), Err(RouteHostError::Invalid));
        assert_eq!(check_route_host("10.0.0.0/33"), Err(RouteHostError::Invalid));
        assert_eq!(check_route_host("http://x.com"), Err(RouteHostError::Invalid));
    }

    #[tokio::test]
    async fn a_route_change_closes_the_tunnels_it_moves() {
        let routes = Routes::new(rules(&["kept.example"]));
        let (moved, mut moved_rx) = routes.open("moved.example");
        let (kept, mut kept_rx) = routes.open("kept.example");
        let (local, mut local_rx) = routes.open("other.example");
        assert_eq!((moved, kept, local), (Route::Local, Route::Server, Route::Local));
        let moved_done = routes.rerouted(&mut moved_rx, "moved.example", moved);
        let kept_done = routes.rerouted(&mut kept_rx, "kept.example", kept);
        let local_done = routes.rerouted(&mut local_rx, "other.example", local);
        tokio::pin!(moved_done, kept_done, local_done);
        let idle = Duration::from_millis(50);
        assert!(tokio::time::timeout(idle, &mut moved_done).await.is_err());

        // 서버를 거쳐 열기 for one host: only its tunnel ends.
        routes.set(rules(&["kept.example", "moved.example"]));
        tokio::time::timeout(Duration::from_secs(5), &mut moved_done).await.unwrap();
        assert!(tokio::time::timeout(idle, &mut kept_done).await.is_err());
        assert!(tokio::time::timeout(idle, &mut local_done).await.is_err());

        // Back to this PC (here: every route host removed) ends the server's tunnel.
        routes.set(RouteRules::default());
        tokio::time::timeout(Duration::from_secs(5), &mut kept_done).await.unwrap();
        assert!(tokio::time::timeout(idle, &mut local_done).await.is_err());

        // A change made between opening a tunnel and watching it is not missed.
        let (route, mut rx) = routes.open("late.example");
        routes.set(RouteRules { all: true, hosts: vec![] });
        let late = routes.rerouted(&mut rx, "late.example", route);
        tokio::time::timeout(Duration::from_secs(5), late).await.unwrap();
    }

    async fn run_handshake(input: Vec<u8>) -> (Result<Target, Option<u8>>, Vec<u8>) {
        let (mut client, mut server) = tokio::io::duplex(1024);
        client.write_all(&input).await.unwrap();
        let r = handshake(&mut server).await;
        drop(server);
        let mut out = Vec::new();
        client.read_to_end(&mut out).await.unwrap();
        (r, out)
    }

    #[tokio::test]
    async fn socks5_requests() {
        // Domain (as Chromium sends `localhost` and IPv6 literals).
        let mut req = vec![5, 1, 0, 5, 1, 0, 3, 9];
        req.extend_from_slice(b"localhost");
        req.extend_from_slice(&3000u16.to_be_bytes());
        let (r, out) = run_handshake(req).await;
        assert_eq!(r, Ok(Target { host: "localhost".into(), port: 3000 }));
        assert_eq!(out, vec![5, 0]);

        // IPv4 and IPv6.
        let (r, _) = run_handshake(vec![5, 1, 0, 5, 1, 0, 1, 10, 0, 0, 1, 0, 80]).await;
        assert_eq!(r, Ok(Target { host: "10.0.0.1".into(), port: 80 }));
        let mut v6 = vec![5, 1, 0, 5, 1, 0, 4];
        v6.extend_from_slice(&std::net::Ipv6Addr::LOCALHOST.octets());
        v6.extend_from_slice(&[0, 81]);
        let (r, _) = run_handshake(v6).await;
        assert_eq!(r, Ok(Target { host: "::1".into(), port: 81 }));

        // BIND is not supported; no "no auth" method; not SOCKS5.
        let (r, _) = run_handshake(vec![5, 1, 0, 5, 2, 0, 1, 1, 2, 3, 4, 0, 80]).await;
        assert_eq!(r, Err(Some(rep::COMMAND_NOT_SUPPORTED)));
        let (r, out) = run_handshake(vec![5, 1, 2]).await;
        assert_eq!((r, out), (Err(None), vec![5, 0xff]));
        let (r, _) = run_handshake(vec![4, 1, 0, 80]).await;
        assert_eq!(r, Err(None));
    }
}
