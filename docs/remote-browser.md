# The browser of another machine's sessions

Status: implemented (2026-12-01). Phases 1 (CEF spike + `meninx_web::BrowserContext`), 2
(`net.connect` + the browser proxy), 3 (the app, badge A), 4 (`$BROWSER` of terminals) and 5 (banner C, settings D) done. Related: `docs/multi-server.md` ("Another machine's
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
  `term.attach`) and pipes both ways until either side closes. The mux has no half-close: the
  first end that finishes (EOF or error) closes the whole tunnel after its data is sent. Errors
  use stable ids: `net-refused`, `net-unreachable` (name not found, no route), `net-timeout`.
- **No host policy in the daemon**: the client is the same OS user, who already has a shell
  there, so the daemon dials what it is asked. Which hosts go to the server is the client's
  routing (§2). Every connect goes through the audit hook (`audit.rs`) with host:port.
- Capability flag in `Welcome.capabilities` (`net-connect`): an older server -> the app keeps
  today's behaviour (tabs on this PC's network, the existing hint). Not a protocol version bump.
  The request is only sent to servers that list the flag.
- A reconnect of the transport drops open tunnels (the browser retries; logins are single
  requests, HMR reconnects by itself).

Code: `meninx-proto` (`rpc.rs` request/response), `meninx-server/src/conn.rs` (`net_connect`,
pump), `meninx-client` (`Client::net_connect(host, port) -> Stream`). Test:
`meninx-server/tests/net_e2e.rs`.

### 2. A local SOCKS5 proxy per remote server (app side, `meninx-client`)

For each connected remote server the client runs a SOCKS5 listener on `127.0.0.1:0` (a random
port, never another address). Each accepted connection: read the SOCKS5 greeting (no auth) and
`CONNECT` with a domain / IPv4 / IPv6 address, then **route** with the server's
`RouteRules` (`meninx-client/src/browser_proxy.rs`; the policy lives here, not in Chromium, see §3):

- loopback target (`localhost`, `*.localhost`, `127.0.0.0/8`, `::1`) -> always the server
  (`net_connect`);
- `all` (D's "모든 주소를 서버로") -> every target to the server;
- a target matching one of the server's **route hosts** -> the server. A route host is an exact
  host (`jenkins.corp`, case-insensitive), `*.suffix` (subdomains of `suffix`, not `suffix`
  itself), an IP (`10.1.2.3`) or a CIDR range (`10.0.0.0/8`, `fd00::/8`). IPs and ranges only
  match addresses written as IPs: names are not resolved on this PC to decide;
- anything else -> dialled from this PC (internet sites load as before).

Then answer success or the matching SOCKS error (`net-refused` -> connection refused,
`net-unreachable` -> host unreachable, other -> general failure) and copy bytes both ways. The
rules can be replaced while the proxy runs (`set_rules`; new connections use them, and open
tunnels of hosts whose route changed are closed: Chromium keeps connections alive and reloaded a
host just routed through the server over its old tunnel from this PC, found 2026-12-10). The proxy
counts tunnels per route (`stats`). It stops when dropped (with the connection's `ServerApp`).

The route hosts are stored per server in the app (the server's own UI state
`<data>/servers/<id>/ui.json`, field `browser_routes {all, hosts}`, a field of
`ServerUi`), not on the server: they describe this PC's browser.

Chromium sends names unresolved (SOCKS5 with a domain), so `localhost` is resolved by the
server. IPv6 literals arrive as a domain without brackets (`::1`, seen in the spike).

Exposure: any process on this PC can connect to that port and reach the server's loopback for
as long as the app is connected. That's the same exposure as `ssh -L` and VS Code's forwards. Chromium
does not do SOCKS authentication. If that turns out to matter (shared PCs), switch to an HTTP
CONNECT proxy with a random `Proxy-Authorization` token answered by CEF's
`GetAuthCredentials(isProxy)` (plain `http://` then needs absolute-form request forwarding).

### 3. A CEF request context per remote server (`meninx-web`, `meninx-app`)

Done in phase 1: `meninx_web::BrowserContext` (`meninx-web/src/context.rs`),
`ViewOptions::context`. Views without one use the global context (Local tabs no longer do:
"Start-up profile" below). A remote server's
`ServerApp` creates its tabs with its own context:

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
- Custom schemes (`meninx-widget://`, `meninx-canvas://`): the global factories do not cover
  another context; `install_factories_on` registers them on it when it is initialised.
- DevTools and the agent's CDP tools are per browser and keep working.

**Spike** (`cargo run -p meninx-web --example proxy_spike`, from a folder with CEF's files; CEF
156, Windows, 2026-12-01): global context `localhost` -> this PC; remote context `localhost`,
`127.0.0.1`, `[::1]` and a WebSocket -> the server; other sites reach the proxy by name;
custom scheme served; `set_proxy` to a new port takes effect; global context unchanged; clean
shutdown. Pitfalls found (cef-rs 156.7): `set_preference` with `CefString::default()` as the
error argument (a null pointer) fails without a message, so pass an allocated string; and
`close_all_connections(None)` crashes, so pass a callback.

**Start-up profile** (found 2026-12-04): Local tabs used CEF's *global* context, whose
profile Chrome's runtime picks itself: the one `<data>/web/cef/Local State` names
`profile.last_used`, not `cache_path`'s. A server's tab that was active (windowed browsers)
makes that `server-<id>`, so after the next start every Local tab ran in the server's profile
with its proxy preference: this PC's `localhost` went to the server
(`ERR_SOCKS_CONNECTION_FAILED`) while Chrome reached it. Local tabs, and those of servers without
a browser proxy, now use `BrowserContext::local` (`Pc::local_web`): the `default` profile with
`Proxy::Direct` set explicitly, whatever Chrome picks. Checked by
`cargo run -p meninx-web --example profile_spike -- prepare force` then `-- check` (a view
without a context fails, `BrowserContext::local` loads this PC's page) and by the `browser` app
script's loopback page (calls 40-41) with a data dir whose `web/cef/Local State` names a
`server-x` profile with a dead proxy: it passes, and fails with the global context.

**Which `localhost`**: tabs of different servers may show the same address (`localhost:3000`
on this PC and on a server, at the same time: nothing on this PC binds 3000, each proxy has a
random port, and each context has its own cookies). Two sessions of one server still cannot both
listen on 3000 (a port clash on the server, as on one PC).

### 3a. Route UI (chosen 2026-12-01: A + C + D; mock-up was the `remote-route-ui` preview)

Local tabs show none of this.

- **A. Address badge** (remote server's tabs, inside the address field on its left, before the
  page's icon; `route_badge`, `browser.rs::browser_identity` draws both over the field's left
  padding with a `stack`, so the field keeps its focus border): where
  the current page was opened, as a square with an icon: a teal server (Tabler `server`) when
  its host went to the server, a grey laptop (`device-laptop`) for this PC
  (decided with the same `RouteRules` as the proxy); the tooltip names the server. An icon, not
  the server's name: the browser header is narrow when the detail pane is, and a name squeezed
  the address field (the `rbrowser` screenshots). Clicking it opens a popover for **this
  host**: "“<server>” 서버를 거쳐 열기" / "이 PC에서 열기". The choice adds or removes the host
  in the server's route hosts and reloads the tab. For a loopback host the popover only says
  that localhost always goes to the server. Not yet: the badge in the open-items switcher and
  the detail window's title.
- **C. Suggestion banner** (`route_banner`, `Browser::route_hint`): a remote tab's main-frame
  load of a host routed to this PC that fails with a name / connection error shows a line above
  the page with [서버를 거쳐 열기] (= A's choice + reload) and [닫기]. Through the browser proxy
  Chromium reports a failed dial as `ERR_SOCKS_CONNECTION_FAILED` (seen on `wsl:Ubuntu`), so
  `is_route_error` takes the SOCKS / proxy errors besides `ERR_NAME_NOT_RESOLVED`,
  `ERR_CONNECTION_*` and `ERR_ADDRESS_UNREACHABLE`. The banner goes when a page of the host
  loads (HTTP status), the tab goes to another host, the route is chosen or it is closed.
- **D. Settings** (설정 → 서버 → edit dialog, folded section 브라우저 경로, open when the
  server has routes; `server_browser_section`): the route hosts list (loopback row fixed on
  top, then each host / pattern with ✕), an add field checked by `add_route`
  (`check_route_host`, no duplicates; the reason in amber) and the switch 모든 주소를 서버로
  (off by default; its hint says it can be slower and fails when the server has no internet).
  Existing servers only (a new one: after saving). The dialog reads the routes from that
  server's `ui.json` (its own `ServerApp`'s for the shown server); 저장 sends
  `Message::SetBrowserRoutes(id, routes)`, which the shell hands to that server's `ServerApp`
  (`set_browser_routes`: stored, applied to its proxy). A valid text still in the add field
  counts.
- Changes apply at once: the app calls `BrowserProxy::set_rules` (no browser restart).

Consequence to document in `docs/multi-server.md`: "the CEF browser profile" moves from purely per
PC to per PC for Local plus one per remote server (its tabs have their own cookies). That is also
correct: a login made in a server's tab belongs to that server's context.

With this, **copying a login URL from a remote terminal into a tab of that server just works**,
and 실행 중인 서버 can open a remote port like a local one (drop the "port forward" hint for servers
with `net.connect`).

### 4. Opening the browser from a remote CLI (`BROWSER` helper)

Done 2026-12-01. CLIs open URLs with `$BROWSER` (gh, Python's `webbrowser`, many Node tools) or
`xdg-open`, whose generic mode (no desktop detected, as on a headless server) also runs
`$BROWSER`. So `BROWSER` alone covers headless hosts; no `xdg-open` shim on `PATH`.

- **Environment** (`BridgeState::browser_env`, Unix daemons only): every user terminal
  (`uterm_spawn`: a session's terminals, and 공용 ones with session `""`) and every agent
  process (`for_session`, not the bridge's MCP server) get `BROWSER=<data>/bin/meninx-open` and
  `MENINX_OPEN_SESSION` / `MENINX_OPEN_TOKEN` (the session's bridge token) /
  `MENINX_OPEN_SOCKET`, plus `MENINX_PREV_BROWSER` when the daemon itself had a `BROWSER`. Not
  the agent bridge's `MENINX_SESSION_ID` etc. in user terminals: those make programs think they
  run inside a Meninx agent (`user.rs` socket choice, `desktop.rs`).
- **The helper** `<data>/bin/meninx-open` (beside the agents' `meninx-server` copy, written
  when it differs): runs `meninx-server open-url "$1"`; when that fails and the host has a
  desktop (`DISPLAY` / `WAYLAND_DISPLAY`) it runs `xdg-open` with `BROWSER` set back to
  `MENINX_PREV_BROWSER` (no loop); else exit 1, and CLIs print the URL.
- **`meninx-server open-url <url>`** (`bridge.rs::run_open_url`): connects like `mcp` with the
  `MENINX_OPEN_*` variables (else the agent's) and calls `meninx.open_url {url}`; exit 0 when a
  window opened it, 1 otherwise (reason on stderr), at most 15 s.
- **Daemon** (`bridge.rs::open_url`): `http(s)` only, at most 8 KiB, then
  `Notify::AgentRequest` to one app at a time (at most 12 s in all), the one the user typed in
  last first, until one opens it (`docs/browser-control.md`, "Several windows"). No approval (it only
  shows a page in the user's own window, like canvases); audited as `agent.call`.
- **App** (`remote_browser.rs::open_url_from_terminal`): a remote server's window with its
  browser proxy opens a tab of the session (a 공용 tab for `""` or a session it does not show;
  without a selected session the tab is added without switching to it) and answers; a window on
  the server's own machine declines at once, so the helper falls back to that desktop's
  browser. With both a local and a remote window connected, the local one's refusal no longer
  decides (before 2026-12-03 the first answer did): the remote one is asked next.
- Windows hosts: nothing is set (programs open URLs through ShellExecute, which cannot be
  redirected); `docs/platforms.md`.
- Provider-specific env (a CLI that ignores `BROWSER` but has its own variable) would go in
  `meninx-agents`, per AGENTS.md.

## Phases

1. Done (2026-12-01): spike + `meninx_web::BrowserContext` (§3). Not yet used by the app.
2. Done (2026-12-01): `net.connect` (proto, server + audit, client `net_connect` /
   `has_capability`, `Stream::splice` shared by both ends) + `meninx_client::browser_proxy`
   (`BrowserProxy`, `RouteRules`, `check_route_host`). Tests: `meninx-client` unit tests (rules,
   SOCKS5 parsing), `meninx-server/tests/net_e2e.rs` (700 KB echo through a tunnel, close on EOF,
   refused / unknown hosts, the proxy's routes and `set_rules` over an in-process server). Not
   yet tried over a real SSH / WSL connection (phase 3's app script does that).
3. App (`meninx-app/src/remote_browser.rs`): on connecting to a remote server with
   `net-connect`, `ServerApp` starts its `BrowserProxy` and makes `BrowserContext` `server-<id>`;
   tab views (`sync_browsers`, the agent's `browser_view`) wait while it starts and then use
   it; the A badge (button + popover) in the browser header; 실행 중인 서버 opens remote ports.
   `MENINX_REMOTE` now also takes `<connection>:<target>` (`wsl:Ubuntu`). App script
   `MENINX_APP_SCRIPT_ONLY=rbrowser` (`script_remote_browser.rs`, Korean UI): this PC and the
   server (a 공용 terminal running `python3 -m http.server`) serve different pages on the same
   port; the server's tab must show the server's, the badge says server, a badge choice is
   stored in the server's `ui.json` and reaches the proxy. Passed 2026-12-01 against `wsl:Ubuntu` (the server's audit log shows the `net.connect`s). The script adds the tab without a session (a fresh data dir has none), so the badge's drawing is not in a screenshot yet.
4. Done (2026-12-01): §4. Tests: `bridge.rs` unit tests (the helper script, the env on Unix /
   none on Windows), `meninx-server/tests/open_url_e2e.rs` (no app, refused addresses, an app's
   yes / no), and the `rbrowser` app script: `"$BROWSER" http://localhost:<p>/cli.html` in a
   공용 terminal of `wsl:Ubuntu` exits 0 and opens a tab showing the server's page (the same
   path as a login's callback).
5. Done (2026-12-01): C and D (§3a), i18n in en / ko. Tests: `remote_browser.rs` unit tests
   (`is_route_error`, `add_route`), and the `rbrowser` app script on `wsl:Ubuntu` now also makes
   a shell session of the server (an empty workspace) so its tabs show: the badge on a server
   page, the banner for `meninx-rbrowser.invalid` and its 서버를 거쳐 열기, the badge's popover,
   the settings section with a stand-in entry (two hosts added, `a b` refused) and
   `SetBrowserRoutes` reaching the proxy; screenshots `rbrowser_01`..`04`. The test daemon's data
   dir must be emptied between runs (sessions are kept).

## Rejected

- `ssh -L` / `ssh -D`: SSH only, and per-port forwards collide with this PC's ports.
- Rewriting `localhost:<p>` URLs to a forwarded local port: the login callback's host:port must
  match the registered `redirect_uri`, and it breaks pages that build absolute URLs.
- Serving `localhost` requests through a resource handler (like `meninx-canvas://`): no
  WebSockets.
