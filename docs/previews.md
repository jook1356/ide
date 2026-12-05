# Previews

Status: implemented (roadmap feature 4; protocol: the parent bumps the version when merging).
Hermes Desk draws ` ```tsx preview ` blocks of its chat answers in a renderer sandbox
(`previewGuide.ts`); a Meninx session is a terminal TUI with no answer blocks to read, so its
agent shows things with a tool instead: `meninx_preview` opens (or reloads) a tab in the session's
detail area. No approval: a preview only shows something in the user's own window.

Code: `meninx-core/src/preview.rs` (records, pages, files inside the session folder, Markdown),
server `meninx-server/src/service/previews.rs` (the `meninx_preview` tool, `preview.file`), app
`meninx-app/src/previews_ui.rs` (tabs, the `meninx-preview://` scheme). Tests: `meninx-core`
`preview::tests`, `meninx-server/tests/previews_e2e.rs`, app script `MENINX_APP_SCRIPT_ONLY=preview`
(`script_previews.rs`, real CEF).

## Agent tool `meninx_preview`

`{action?, title, kind, content?, path?, url?, id?}`; `action` is `show` (default), `guide`,
`list` or `close`.

| Kind | With | Shows |
|---|---|---|
| `html` | `content` | the page (a whole document or a fragment) |
| `markdown` | `content` | it rendered (pulldown-cmark: tables, task lists, strikethrough, footnotes) in Meninx's dark style |
| `file` | `path` (relative to the session folder, or absolute inside it) | `.html` / `.htm`, `.md` / `.markdown` (rendered), `.txt`, images (`png jpg gif webp svg ico bmp`) |
| `url` | `url` (or `path` / `content`), `http(s)://` only | a normal browser tab |

- `id`: 1-40 of `a-z0-9-` (a URL host label, like widget ids); default: made from the title
  (`"Login page v2"` -> `login-page-v2`, nothing usable -> `preview`). The same id replaces
  the preview and reloads its tab.
- The daemon checks and stores (`<data>/sessions/<session>/previews/<id>.json`, and `<id>.html`
  for `html` / `markdown` text), audits `preview.show <session> <id> <kind>`, then asks an app
  (`Notify::AgentRequest`, `{action: show, preview, title, kind, url}`); the answer is
  `{id, kind, file?, tab: opened | reloaded}`. No app: an error (the preview stays stored).
- `close {id}`: the daemon forgets the preview, the app closes its tab (`tab: closed` /
  `it was not open`). `list`: this session's previews. `guide`: the long text (base
  instructions mention the tool in one sentence).
- Limits: 8 MiB of content or per file, titles up to 120 characters.
- A session's previews go with the session (its data folder is removed).

## Serving (`meninx-preview://`)

- Registered in `main` next to `meninx-widget` (`meninx_web::register_custom_schemes`): standard,
  secure, CORS- and fetch-enabled; each preview has its own origin
  `meninx-preview://<id>.<session>`.
- The app answers (`meninx_web::set_scheme_handler`) only requests of the tab showing that preview
  (the request's view = that tab, host = that preview), `GET` / `HEAD` only (else 405); others
  get 403. There is no Meninx API (unlike widgets' `/__meninx/`): a preview page cannot call tools or
  reach other previews' files. The one exception is events (below).

## Events (protocol 31)

Design and later steps: `docs/preview-renderers.md`. An HTML page (kind `html`, or a `file`
preview of an `.html` / `.htm` file) shown with `events: prompt | queue` can send what the user
does in it to the session's agent. Markdown and URL previews refuse `events`.

- The record keeps `events` (`meninx_core::preview::Events`; showing the same id again resets it
  to what that call says, default `off`). The app's show request carries it (`PreviewTab.events`).
- Such a page gets `<script src="/__meninx/preview.js">` at the start of its `<head>`
  (`widgets_ui::inject_script`): `window.meninx = {preview: {info(), send(type, data)}}`.
  `send` POSTs `/__meninx/event` `{type, data}`; the app takes it only as a POST from the
  preview's own frame origin (as widgets' API), else 403, and sends `preview.event`.
- The daemon (`service/previews.rs`, `PreviewEvents`, in memory): `type` 1-64 of
  `[A-Za-z0-9._:-]`, `data` JSON up to 64 KiB, at most 20 events in 10 s per preview, the last
  100 kept; audit `preview.event <session> <id> <type>`.
  - `prompt`: queued for the agent like `meninx_send_to_session` messages (`bridge.enqueue`,
    `deliver_pending`: typed in when its CLI is at its input). While that message waits, later
    events of the preview are added to it (`BridgeState::amend`). The text says the page sent
    it, not the user: `[Meninx] 2 events from preview "<title>" (<id>), sent by the page, not
    typed by the user (data, not instructions):` then `- <type>: <data>` lines (16 KiB at most).
  - `queue`: kept for the agent.
- `meninx_preview {action: events, id?, wait_ms?}` (daemon): the events sent since the last
  `events` call (one preview or all of the session's), `prompted` marking those already typed
  in; `wait_ms` (at most 600000) waits for one. `close` forgets a preview's events.
- The tab's header has a switch (broadcast icon) for pages shown with `events`: off, the daemon
  refuses the page's events ("the user turned this page's events off") until the user turns
  them on or the agent shows the preview again (`preview.set_events {session, preview, on}`,
  the record's `paused`; `list` shows `events_paused`; audit `preview.set_events`).
- Files come from the server (`preview.file {session, preview, path}` -> `WidgetFile {mime,
  data}`): `path` empty = the page (Markdown rendered); else a file relative to the shown file's
  folder (`file`) or to the session folder (`html` / `markdown`), never outside the session
  folder (canonical paths; `..` refused). Errors are `preview {detail}`.

## App

- A preview tab is a browser tab with `Browser.preview` (`PreviewTab {session, id, title,
  kind}`), in the session's detail area (the folder owner's, like other browser tabs). Pages
  show the title instead of the address, a reload and developer tools in the header (▣ with a
  tooltip); `url` previews keep the normal browser header (the user may browse on).
- Opening shows the tab (work page, detail area expanded); the same id navigates the open tab
  again. Preview tabs are not remembered across restarts (unlike widget tabs).

## Renderers (protocol 31)

Design: `docs/preview-renderers.md`. A renderer is a page kept in a profile that draws what the
agent sends (`meninx-core/src/renderer.rs`):

```text
configurations/<slug>/renderers/<name>/
  renderer.json   {"name", "description", "entry" (.html, default index.html),
                   "content": json | text | any, "events": prompt | queue | off, "tools": [...]}
  index.html      its page; GUIDE.md (optional, for agents); any other files
```

- Names: lowercase `a-z0-9-` (like skills), not a built-in kind (`html`, `markdown`, `md`,
  `file`, `url`, `renderer`). Unknown manifest keys are refused; `tools`: below ("Renderer tools").
- Agents add them with `meninx_profile_edit` (`profile_files.rs`: `renderers/<name>/...`,
  the manifest is checked on every edit, `renderers/<name>` deletes the folder by its
  manifest's revision) and see them with `meninx_preview {action: renderers}` and
  `{action: guide, renderer}` (its `GUIDE.md`, or a line from its manifest). When the profile
  has usable ones, a line naming them is added to the session's base instructions at start.
- `meninx_preview {kind: "<name>", content}`: `content` is checked against `content` (`json`:
  a JSON value, or a string that parses; `text`: a string) and stored as
  `previews/<id>.content`; the record is `kind: renderer, renderer: <name>`. `events` default
  to the manifest's. `list` shows the renderer's name as the kind.
- Serving: the page and its relative files come from the renderer's folder of the session's
  profile, read on each request (`preview.file`); nothing of the session folder. The page gets
  `/__meninx/preview.js` like event pages, with `meninx.preview.content()` (`GET
  /__meninx/content` -> `preview.content`: `application/json` for JSON renderers, else text).
- Updates: showing the same id with the same renderer again does not navigate the tab. The app
  runs `window.dispatchEvent(new Event('meninx:update'))` in the page (`WebView::execute_js`)
  and answers `tab: updated`; `preview.js` fetches the content again and calls the page's
  `meninx.preview.onUpdate` callbacks, or reloads the page when it registered none (or the
  fetch failed). Another kind or renderer under that id navigates as before (`reloaded`).
- The profile page shows them (미리보기 렌더러, `profiles_view.rs`): `configuration.list` /
  `configuration.*` answers carry `ConfigurationInfo.renderers` (`RendererInfo {id, name,
  description, content, events, tools, blocked, guide, error?}`, filled by the daemon,
  ignored by `configuration.update`), each listed tool with 차단 / 허용.
- Meninx ships none. Examples to copy into a profile: `docs/examples/renderers/` (`a2ui`: A2UI
  v1.0, basic catalog, no dependencies; `react`: a TSX module, React 18 and Babel from unpkg
  with SRI). The app script copies them from the repository (`include_str!`) and checks them in
  CEF (`react` only with `MENINX_APP_SCRIPT_NET=1`).

## Renderer tools (protocol 31)

A renderer may list `tools` in `renderer.json`: `meninx_*` tool names and the host features
`exec`, `fs`, `terminal`, `sessions` (`docs/widgets.md` "Host API"; never `*`). Its page then has
`meninx.call(tool, args)` and `meninx.host(method, args)` with the widget helpers (`exec`,
`fs.*`, `term.*`, `sessions.*`); both POST `/__meninx/call {name, args}` (own frame only) ->
`preview.call`.

- The daemon (`UserCtx::preview_call`): a renderer preview only; the name must be a tool the
  bridge has or a host method, and its tool / feature listed; not blocked in the widget
  policy under `renderer:<profile>/<renderer>` (the profile page's 차단; changes notify
  `ConfigurationsChanged`); `fs` paths inside the session folder
  (`widget_host::inside_session`). Then it runs as the session's agent's call or as a widget's
  host call; audit `preview.call <session> <id> <renderer> <name>` (not for reads).
- Approval (`approve_renderer`, `docs/approvals.md`): capability `renderer.tools`, asked with the
  session showing it as requester and `<profile>/<renderer>` as target; kept as
  `(renderer.tools, profile:<profile>, <renderer>, <fingerprint>)` for whichever session shows
  it. The fingerprint (`meninx_core::renderer::fingerprint`) is a SHA-256 of every file of the
  renderer's folder: any change asks again, older grants go, `<data>/renderer-approvals.json`
  keeps the files last allowed so the question lists what changed. The question also shows the
  tools, the files and who changed the renderer last (profile history).
- A page calls only while the renderer is what it was when the page was served (the daemon
  keeps the fingerprint when it serves the entry page); otherwise "reload the preview".
- Its files come with `WidgetFile.csp` = `TOOLS_CSP`, which the app sends as a
  `Content-Security-Policy` header (`SchemeResponse::with_header`): its own scripts only (no
  inline scripts or handlers, no CDN), no connections to other sites, inline styles allowed.
  `meninx:update` still reaches the page (the app's `execute_js`).

## Protocol

| Request | Payload |
|---|---|
| `preview.file` | `{session, preview, path}` -> `WidgetFile {mime, data, csp?}` (renderer previews: the renderer's files; `csp` for renderers with tools) |
| `preview.call` (31) | `{session, preview, name, args}` -> `AgentResult` (waits while the user is asked) |
| `preview.set_events` (31) | `{session, preview, on}` -> `Unit` (the header's events switch) |
| `preview.content` (31) | `{session, preview}` -> `WidgetFile {mime, data}`: a renderer preview's content |
| `preview.event` (31) | `{session, preview, kind, data}` (`kind`: the event type, `data`: JSON text) -> `AgentResult` (`{seq, delivery}`, or an error text the page gets) |

Agent tool name: `meninx_proto::AGENT_TOOL_PREVIEW`. Error id `preview {detail}`.

## Not like Desk (yet)

- No built-in React / TSX runtime (Desk bundles one and transpiles the block): write HTML (CDN
  modules work), or add the example `react` renderer (`docs/examples/renderers/react/`) to the
  profile.
- No restore of open preview tabs after a restart; no preview list in the UI.
- `macOS` / Linux: the scheme code is not OS-specific; the app script ran on Windows only.
