# Browser control

Status: implemented (roadmap item 2, `docs/agent-features-roadmap.md`; protocol bump pending:
`AgentToolResult.image` is new). Agents use the pages of Meninx's browser — the session's own web
page and its browser tabs (also 공용 ones and widget tabs) — through bridge tools, like Hermes
Desk's `browser_inspect` / `browser_act`. Everything happens inside the app's CEF views through
the Chrome DevTools protocol (CDP): no OS input (AGENTS.md).

Code: `meninx-web/src/devtools.rs` (CDP channel, console log, `Awake`), `meninx-web/src/cdp.rs`
(messages, mouse / key events, key names; pure), `meninx-proto/src/browser.rs` (tool names,
capabilities, `origin()`), daemon `meninx-server/src/service/browser.rs` (tool list, argument
checks, approvals, screenshot -> image), app `meninx-app/src/browser_agent.rs` (carries the tools
out). Tests: `meninx-web` `cdp::tests`, `meninx-proto` `browser::tests`, `meninx-server`
`service::browser::tests`, `bridge::tests::questions_to_several_apps`, `tests/browser_e2e.rs` and
`tests/browser_apps_e2e.rs` (several windows), `meninx-app` `browser_agent::tests`, app
script `MENINX_APP_SCRIPT_ONLY=browser` (`script_browser.rs`, real CEF, screenshot
`browser_01_tab`).

## Tools

| Tool | Approval | What |
|---|---|---|
| `meninx_browser_list` | none | tabs this session can use in every connected window: `tab-<n>@<window>` (its folder's browser tabs, 공용 tabs, widget tabs) with kind, address, title, shown, loading |
| `meninx_browser_open {url}` | `browser.act` for the address's site | a new browser tab of the session (shown in its detail area); answers `{tab, url, loading}` after the page loaded (at most 15 s) |
| `meninx_browser_read {tab, what, selector?, max_chars?, limit?}` | `browser.read` | `text` (`innerText`, default), `dom` (`outerHTML`) of the page or of the first element matching `selector` (cut at `max_chars`, default 20 000, at most 200 000); `console`: the last `limit` (default 100, at most 300) console messages |
| `meninx_browser_act {tab, action, ...}` | `browser.act` (`wait`: `browser.read`; `navigate`: for the destination's site) | `navigate {url}`, `click {selector \| x, y}`, `type {text, selector?}`, `key {key}`, `scroll {selector \| dx?, dy?, x?, y?}`, `wait {selector \| text \| ms, timeout_ms?}` (at most 45 s), `evaluate {expression}` |
| `meninx_browser_screenshot {tab}` | `browser.read` | a PNG of the viewport as MCP image content |

Addresses: `http(s)://`, `file:`, `data:`, `about:`; a bare host gets `http://` (localhost,
IPs) or `https://`; other schemes (`javascript:`) are refused.

## How a call runs

1. The daemon checks and normalises the arguments (`plan()`): wrong ones never reach the app.
2. Approval (`docs/approvals.md`), target = the site (`meninx_proto::browser::origin`:
   `scheme://host[:port]`, `file://`, `data:`, `about:`):
   - `open` / `navigate`: the destination's site, `browser.act`.
   - tab tools: the daemon asks the app which site the tab shows (`Notify::AgentRequest`
     `meninx.browser.site {tab}` -> `{origin, url, title}`), then asks for that site. A kept
     `browser.act` grant also allows reading.
   - The question shows the requesting session, the site and what (`click #go`, `run
     JavaScript: ...`, `screenshot` with the page's address).
3. The daemon hands the call to the app with the approved `origin`; the app refuses when the
   tab shows another site by now ("call again": a new approval for the new site).
4. The app runs it on the tab's `WebView` (created when the tab was never shown), within 55 s.

## Several windows

One daemon can have several apps (windows) connected: this PC's, and other PCs' through SSH
(`docs/multi-server.md`). Each window has its own CEF tabs and counts their ids itself
(`tab-<n>`), so the same id can name different tabs in two windows. Until 2026-12-03 the daemon
sent every call to every window and took the first answer: a window without the tab answered
"no tab" before the window with it, `open` opened a tab in every window that showed the
session, and `list` returned whichever window was quickest (an `open` gave `tab-7`, the next
`list` showed another window's `tab-2`).

Now the daemon (`service/browser.rs::browser_tool`, `bridge.rs` `ask_apps` / `ask_apps_in_turn`)
picks the windows:

- **Window numbers**: each app connection gets a number (1, 2, ...) by its resume token, so a
  reconnecting window keeps it (`BridgeState::app_connected`). The ids agents see are
  `tab-<n>@<window>` (`public_tab`); the app still sees and answers its own `tab-<n>`.
- **Tab calls** (`read`, `act`, `screenshot`, and the daemon's site question before them): only
  the window in the id. An id without `@<window>` (older ids) goes to every window, and the
  first window that knows the tab answers (its site question decides which window then gets the
  call). The window is not connected: `no tab ...: the Meninx window that has it is not
  connected`, no window asked.
- **`list`**: every window's tabs together (the window typed in last first), each window at most
  10 s; one window failing does not hide the others' tabs.
- **`open`** (and `$BROWSER`'s `meninx.open_url`, `docs/remote-browser.md`): one window at a
  time until one opens it, so the tab exists once. Order: the window the user typed in last (a
  terminal's `term.write`, `BridgeState::app_input`), then the others in connection order. A
  window that does not show the session declines and the next one is asked.
- **Failures wait**: a "no tab" / "not open in this window" answer is final only when every
  asked window failed or went away; the time limit may come after the failures (then the first
  failure is the answer, not "timed out"). A window that disconnects is not waited for.
- `Notify::AgentRequest` goes only to the asked windows (`UserCtx::addressed` in the
  connection's notification forwarder); `AgentRequestEnded` still goes to all.
- Approvals (`approval.request`) and the other app-carried tools keep "the first answer wins":
  the user answers in whichever window they use. `meninx_show_message` waits for a window that
  shows the session, like a tab call without a number.

Daemon-only change: no protocol change, apps of any version work with it.

## CDP in the app

- `WebView::devtools()` -> `DevTools::call(method, params)`: `send_dev_tools_message` with
  `{"id", "method", "params"}`, posted to CEF's UI thread (`post_task`; the runtime uses
  `multi_threaded_message_loop`, on macOS the main thread with an external pump, `docs/platforms.md`); a `DevToolsMessageObserver` registered per browser
  (re-registered after a GPU fallback re-creates the browser) answers the request's future in
  `on_dev_tools_method_result`. The handle does not keep the browser open.
- `evaluate` / `read`: `Runtime.evaluate` (`returnByValue`, `awaitPromise`, `userGesture`);
  exceptions come back as `JavaScript error: ...`. Selectors are passed as JSON string literals.
- `click`: the element is scrolled into view, its centre taken from `getBoundingClientRect`;
  `Input.dispatchMouseEvent` moved / pressed / released.
- `type`: `focus()` the element, `Input.insertText` (IME-free, any script).
- `key`: `Input.dispatchKeyEvent` (`keyDown` with text / `rawKeyDown`, `keyUp`) from a key
  name: `Enter`, `Tab`, `Escape`, `Backspace`, `Delete`, arrows (`up` ...), `Home`, `End`,
  `PageUp`, `PageDown`, `F1`-`F12`, `Space`, one character; modifiers `ctrl+`, `alt+`, `shift+`,
  `meta+` / `cmd+`.
- `scroll`: `scrollIntoView` or a `mouseWheel` event at the viewport's centre; answers the
  scroll position.
- `screenshot`: `Page.captureScreenshot` (PNG). The app answers `{"text", "image": {"data",
  "mime_type"}}`; the daemon turns it into `AgentToolResult.image`, the MCP server into
  `content: [{type: text}, {type: image, data, mimeType}]`.
- Console: every view keeps its last 300 console messages (`on_console_message`, the same
  source as `WebEvent::Console`), from the moment it was created — not only after an agent
  attached (simpler and more useful than `Runtime.consoleAPICalled`).
- Hidden tabs (another tab shown, a modal dims the view) do not paint: while an agent acts on or
  captures a page, `DevTools::awake()` keeps it painting and taking input; it hides again after.

## Not like Desk (yet)

- No element picking / highlighting / recording / raw `cdp` passthrough / `browser_diagnose`.
- No per-site allow list editor beyond Settings -> 권한 (grants are per requesting session).
- The detached detail window shows the same views: no special handling needed.
- `macOS` / Linux: no OS-specific code here (CDP and `post_task` are portable), but only
  checked on Windows.
