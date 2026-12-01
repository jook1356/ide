# The browser of another machine's sessions

Status: design (2026-12-01). Phase 1 (CEF spike + `meninx_web::BrowserContext`) done; the rest
not implemented. Related: `docs/multi-server.md` ("Another machine's
sessions"), `docs/server-architecture.md` (framing, "Preview/mod HTTP ... no per-transport port
forwarding"), `docs/connections.md`, `docs/browser-control.md`.

## Problem

With a remote server shown, the terminal runs on the server but the browser (CEF) runs on this
PC, so `http://localhost:3000` in a session's browser tab is this PC's port. Two cases suffer:

1. **Dev servers**: a server started in a session terminal cannot be opened. 실행 중인 서버 lists
   its ports but only hints at a port forward.
2. **CLI logins** (`gh auth login`, `claude`, `codex login`, cloud CLIs): the CLI starts a callback
   listener on the *server's* `localhost:<port>` and opens a browser. The browser opens on the
   server (or nowhere, headless). If the user copies the URL into Meninx's browser, the login on the
   provider's site works, but its final redirect to `http://localhost:<port>/callback` hits this
   PC and fails. Device-code / paste-a-code flows already work from any browser.

The identity provider does not care which machine the browser runs on. Only the callback has to
reach the listener. So the fix is to make a remote server's browser tabs reach that server's
`localhost`.

## Goals

- A remote server's browser tabs resolve `localhost` / `127.0.0.1` / `[::1]` (every port) on that
  server. WebSockets (HMR) work too. No per-port setup.
- Works for every connection kind (SSH, Tailscale, WSL, Docker, connection files). That rules out
  `ssh -L` / `ssh -D`: the tunnel rides the existing protocol connection.
- A CLI in a remote session that opens a browser opens a tab in that session's detail area instead
  (no copying).
- Local server: no change.

## Design

### 1. Tunnel streams over the protocol (`net.connect`)

The mux already carries bidirectional data streams with flow control. Add one RPC:

- `Request::NetConnect { host: String, port: u16 }` -> `Response::NetConnected { stream }`.
  The daemon resolves and dials `host:port` (TCP, 10 s timeout), opens a data stream (even id, like
  `term.attach`) and pipes both ways until either side closes (`Close` on EOF or error). Errors use
  stable ids: `net-refused`, `net-unreachable`, `net-not-allowed`.
- **Policy** (daemon, per server): default **loopback only** (`localhost`, `127.0.0.0/8`, `::1`; a
  name counts as loopback only when every address it resolves to is). A server setting
  `browser_network: "loopback" | "all"` allows the server's whole network (intranet pages through the
  server). Every connect goes through the audit hook (`audit.rs`) with host:port.
- Capability flag in `Welcome.capabilities` (`net.connect`): an older server -> the app keeps
  today's behaviour (tabs on this PC's network, the existing hint).
- A reconnect of the transport drops open tunnels (the browser retries; logins are single
  requests, HMR reconnects by itself).

Code: `meninx-proto` (`rpc.rs` request/response, error ids), `meninx-server/src/conn.rs`
(handler, policy, pump), `meninx-client` (`Client::net_connect(host, port) -> Stream`).

### 2. A local SOCKS5 proxy per remote server (app side, `meninx-client`)

For each connected remote server the client runs a SOCKS5 listener on `127.0.0.1:0` (a random
port, never another address). Each accepted connection: read the SOCKS5 greeting (no auth) and
`CONNECT` with a domain / IPv4 / IPv6 address, then **route** (the policy lives here, not in
Chromium, see §3):

- loopback target (`localhost`, `*.localhost`, `127.0.0.0/8`, `::1`) -> `net_connect(host, port)`
  on the server;
- any other target: `browser_network: "loopback"` (default) -> dial it from this PC (internet
  sites load as before); `"all"` -> `net_connect` too (the server's network, intranet pages).

Then answer success or the matching SOCKS error and copy bytes both ways. The proxy stops with
the connection's `App`.

Chromium sends names unresolved (SOCKS5 with a domain), so `localhost` is resolved by the
server. IPv6 literals arrive as a domain without brackets (`::1`, seen in the spike).

Exposure: any process on this PC can connect to that port and reach the server's loopback for
as long as the app is connected. That's the same exposure as `ssh -L` and VS Code's forwards. Chromium
does not do SOCKS authentication. If that turns out to matter (shared PCs), switch to an HTTP
CONNECT proxy with a random `Proxy-Authorization` token answered by CEF's
`GetAuthCredentials(isProxy)` (plain `http://` then needs absolute-form request forwarding).

### 3. A CEF request context per remote server (`meninx-web`, `meninx-app`)

Done in phase 1: `meninx_web::BrowserContext` (`meninx-web/src/context.rs`),
`ViewOptions::context`. Views without one use the global context as before. A remote server's
`App` creates its tabs with its own context:

- `BrowserContext::new(runtime, "server-<id>", Proxy::Socks5(addr))`: cache `<data>/cef/server-<id>`
  (its own cookies and logins). The folder must sit directly below CEF's root cache folder (the
  Chrome runtime refuses deeper ones), and the root's spelling must match exactly (CEF compares
  the strings; `initialize` now normalises `/` to `\` on Windows).
- The proxy preference is always `{mode: "fixed_servers", server: "socks5://127.0.0.1:<p>",
  bypass_list: "<-loopback>"}`: every request goes to the client's proxy, which routes (§2).
  Chromium sends loopback hosts direct before any proxy logic: a PAC script is never asked
  about them, and `<-loopback>;*` still sends them direct. Only this setting sends them to the
  proxy, so the loopback-only policy cannot live in Chromium.
- `BrowserContext::set_proxy` when the proxy's port changes (reconnect): applied at once and
  open connections dropped, no browser restart.
- Custom schemes (`meninx-widget://`, `meninx-preview://`): the global factories do not cover
  another context; `install_factories_on` registers them on it when it is initialised.
- DevTools and the agent's CDP tools are per browser and keep working.

**Spike** (`cargo run -p meninx-web --example proxy_spike`, from a folder with CEF's files; CEF
156, Windows, 2026-12-01): global context `localhost` -> this PC; remote context `localhost`,
`127.0.0.1`, `[::1]` and a WebSocket -> the server; other sites reach the proxy by name;
custom scheme served; `set_proxy` to a new port takes effect; global context unchanged; clean
shutdown. Pitfalls found (cef-rs 156.7): `set_preference` with `CefString::default()` as the
error argument (a null pointer) fails without a message, so pass an allocated string; and
`close_all_connections(None)` crashes, so pass a callback.

**Which `localhost`**: tabs of different servers may show the same address (`localhost:3000`
on this PC and on a server, at the same time: nothing on this PC binds 3000, each proxy has a
random port, and each context has its own cookies). So a remote server's tab shows a **server
badge** before the address field (the server's name with the server menu's dot, in the server's
colour; tooltip: "이 탭의 localhost는 <server>예요" through `tr::`). Local tabs have none. The same
badge shows in the open-items switcher and on the detail window's title of a remote tab. Two
sessions of one server still cannot both listen on 3000 (a port clash on the server, as on one PC).

Consequence to document in `docs/multi-server.md`: "the CEF browser profile" moves from purely per
PC to per PC for Local plus one per remote server (its tabs have their own cookies). That is also
correct: a login made in a server's tab belongs to that server's context.

With this, **copying a login URL from a remote terminal into a tab of that server just works**,
and 실행 중인 서버 can open a remote port like a local one (drop the "port forward" hint for servers
with `net.connect`).

### 4. Opening the browser from a remote CLI (`BROWSER` helper)

CLIs open URLs with `$BROWSER` (gh, Python's `webbrowser`, xdg-open's generic fallback, many Node
tools) or `xdg-open` / `open`. The daemon already puts the bridge variables (`MENINX_SESSION_ID`,
token, socket) into session terminals (`bridge.rs::for_session`). Add:

- `meninx-server open-url <url>`: a bridge client mode like `mcp`. It sends `browser.open_url {url}`
  over the bridge socket. The daemon sends `Notify` to the session's connected app, which opens a
  normal tab in the session's detail area (the session's server context, so the callback reaches
  the server) and shows it. Exit 0 once an app took it, **exit 1 when no app is connected** (most
  CLIs then print the URL so the user can copy it). `http(s)` only.
- No approval (like previews: it only shows a page in the user's own window). A notice line on the
  tab says which terminal opened it.
- Environment of remote sessions' terminals (also shells and 공용 terminals; those open a 공용 tab):
  `BROWSER=<data>/bin/meninx-open`, a two-line script that execs `meninx-server open-url "$1"`
  (`BROWSER` with arguments is split differently by every tool, a single path is safe).
- Headless Linux hosts only (no `DISPLAY` / `WAYLAND_DISPLAY`): also put `<data>/bin` first on
  `PATH` with an `xdg-open` shim to the same script, so tools that call `xdg-open` directly are caught.
  With a desktop session, xdg-open stays the host's own.
- Windows hosts: `start` / ShellExecute cannot be redirected. Only `BROWSER` is set. Listed in
  `docs/platforms.md`.
- Local server: not set (the OS browser is this PC's, today's behaviour).
- Provider-specific env (e.g. a CLI that ignores `BROWSER` but has its own variable) goes in
  `meninx-agents`, per AGENTS.md.

## Phases

1. Done (2026-12-01): spike + `meninx_web::BrowserContext` (§3). Not yet used by the app.
2. `net.connect` (proto, server policy + audit, client) + the SOCKS5 proxy. Tests:
   `meninx-proto` (messages), `meninx-server/tests/net_e2e.rs` (dial a test listener, policy
   refusals, close on EOF), a SOCKS5 unit test against an in-memory mux.
3. Per-server request context in the app, 실행 중인 서버 opens remote ports. App script
   `MENINX_APP_SCRIPT_ONLY=remote_browser` against `MENINX_REMOTE=...` with a test daemon: start a
   listener in a session terminal, open `http://localhost:<p>` in a tab, check the page text.
4. `open-url` + `BROWSER` / `xdg-open` shim. Test: a fake CLI in the session terminal that runs
   `$BROWSER http://localhost:<p>/callback?code=x` against its own listener and checks it got
   the request (the full login loop, no real provider).
5. Settings: per server 브라우저 네트워크 (loopback only / all through the server), i18n in every
   locale.

## Rejected

- `ssh -L` / `ssh -D`: SSH only, and per-port forwards collide with this PC's ports.
- Rewriting `localhost:<p>` URLs to a forwarded local port: the login callback's host:port must
  match the registered `redirect_uri`, and it breaks pages that build absolute URLs.
- Serving `localhost` requests through a resource handler (like `meninx-preview://`): no
  WebSockets.
