# Client/server split and multi-user foundation

Status: agreed design. Phase 1 implemented, including the app migration (`meninx-app` is a pure
client) — see "Phase 1 implementation" and "App integration". Phase 2 backend (files, watch,
browse, search, git, go-to-definition) implemented in proto/server/client — see "Phase 2
backend" at the end; the UI widgets (`meninx-views`) are integrated separately.

## Goals
- The app (`meninx`) only draws: terminal rendering, IME, editor views, CEF display, layout, theme, language.
- A backend daemon (`meninx-server`) does all work: agent CLIs (claude, codex, shells) in PTYs, git
  worktrees, files, search, diffs, go-to-definition, preview bundling/serving, mods, dev servers.
- The same server binary runs locally (child of the app) or on a company server (over SSH).
- Transport-agnostic protocol: stdio, SSH, WebSocket and in-memory pipes carry the same frames.

## Topology: one server per user
```
app ──stdio (child process)──────────────► meninx-server   (local, my account)
app ──ssh host meninx-server --stdio─────────► meninx-server   (remote, my account on the server)
phone/browser ─WebSocket+SSO─► gateway ──► meninx-server   (later; gateway connects as the user)
```
- Each user's server runs under that user's OS account. Authentication is done by the transport
  (local: none needed; SSH: the user's key/agent; gateway: SSO). OS accounts isolate users' files,
  logins and agent processes, so one user's agent cannot read another's data.
- A server stays alive after the client disconnects (agents keep running) and is re-attached by the
  next client. `meninx-server --stdio` connects to the already-running per-user daemon through a local
  socket (Unix socket / Windows named pipe) and relays bytes; it starts the daemon if none is running.

## Crates
| Crate | Side | Role |
|---|---|---|
| `meninx-proto` | shared | Frame codec, message types (serde), RPC enum, stream mux + per-stream flow control, resume state, error ids for i18n. Transport-agnostic (`AsyncRead + AsyncWrite`). |
| `meninx-core` | server | Accounts, configurations (+ profile migration), sessions, worktrees, session ops. |
| `meninx-agents` | server | Agent providers (Claude, Codex, shell, declarative TOML): detection, account env, login, configuration -> launch spec. See `docs/agent-providers.md`. |
| `meninx-server` | server | Daemon: local socket listener, `--stdio` relay mode, services (providers, accounts, configurations, sessions, PTY host), `Runner`, path jail, audit hook. |
| `meninx-client` | client | Starts/attaches a server through a `Transport` (local child, `ssh` command, later WebSocket), RPC calls, stream subscriptions as iced `Subscription`s, automatic reconnect + resume. |
| `meninx-term` | client | Terminal widget + client-side VT model fed by bytes (no PTY code). |
| `meninx-web` | client | CEF. Preview/mod HTTP arrives over protocol streams and is served to CEF by a client-local proxy (phase 3). |
| `meninx-i18n` | client | UI strings. The server sends error ids + args, never localized text. |
| `meninx-app` | client | UI only; talks to `meninx-client`; never spawns processes or touches project files. |

## Framing
Every transport carries a sequence of frames:
```
u32 length (big-endian, of the rest) | u8 kind | u32 stream_id | payload
```
- `kind`: `Rpc` (MessagePack `RpcMessage`: Request{id, method}, Response{id, result|error},
  Notify{event}), `Data` (raw stream bytes), `Window` (flow-control credit), `Open`/`Close` (stream lifecycle).
- Stream 0 is the control/RPC stream. Terminal output and, later, HTTP tunnels are separate streams,
  so one busy stream never blocks another.
- Flow control: each stream has a credit window (e.g. 256 KiB); the receiver grants more with
  `Window` frames as it consumes data. A slow client stalls only its own stream; the server keeps
  reading the PTY into the ring buffer, so the agent never blocks.
- WebSocket: one binary WebSocket message = one frame (same codec). Max frame 1 MiB; larger payloads split.

## What each transport must provide vs what the protocol does
| Concern | Where |
|---|---|
| Ordered byte delivery | Transport (stdio, SSH channel, WebSocket, memory pipe) |
| Message boundaries, multiplexing, flow control | Protocol |
| Reconnect + resume from the last offset | Protocol (the transport is simply re-opened) |
| Preview/mod HTTP | Protocol streams + client-local proxy (no per-transport port forwarding) |
| Authentication | Per transport: none for a local child, SSH for remote, SSO at the gateway. The protocol only receives the resulting `UserInfo`. |

## Handshake and versioning
`Hello{proto_version, client_version, resume: Option<ResumeToken>}` ->
`Welcome{proto_version, server_version, user: UserInfo, capabilities, resume_token}`.
A major-version mismatch is a clear error shown to the user.

## Terminal streaming
- The server owns the PTY and an `alacritty_terminal` instance per session. Output bytes go to the
  server-side Term, a per-session ring buffer (8 MiB) addressed by a monotonically increasing byte
  offset, and every attached client stream.
- **Query replies come from the server.** The server-side Term answers DSR/DA/cursor-position and
  similar queries (it sees all output in order, even with no client attached). Client-side Terms only
  render and never write replies back.
- Attach: `term.attach{session, from_offset?}` -> the server replays from `from_offset` if still in the
  ring, otherwise from the ring start with a `reset` flag (the client clears its model first), then
  streams live bytes. Each data chunk carries its start offset, so resume after a reconnect is exact.
  When the ring already dropped older output, that replay ends in a **screen snapshot** of the
  server-side Term (`snapshot.rs`, `TermHost::replay_snapshot`) sent in place of the newest ring bytes
  (same offsets, so old clients take it as plain output): screen, cursor, pen and every mode the
  client tracks (mouse reporting, bracketed paste, cursor keys, alternate screen, kitty keyboard).
  Raw bytes from the middle of the stream alone would start inside a sequence or a redraw frame and
  miss the mode switches the program sent once at start: stacked copies of the agent's status lines
  and clicks taken as local selection (Claude Code's buttons stop working). A synchronized update
  (`?2026`) still open at that point is left open by the snapshot and its bytes follow it from the
  ring. Both Terms also apply a synchronized update whose timeout passed before newer output.
- **Size markers**: the stream says at which size its bytes were made. Every PTY resize (and each
  process start) puts `ESC ] 7795 ; meninx-size ; <cols> ; <rows> BEL` into the ring and the output
  log at the point where the server-side Term changed size (`meninx_proto::term::size_marker`). The
  client model resizes its grid there, not when its widget's layout changes (that size only goes to
  the server, which marks it); before the first marker it resizes locally as before (older servers).
  A replay that starts mid-stream gets the size the dropped part set last in front of it, and a
  snapshot starts with its own size. Without this, output made for one size was read at another
  (live between the layout and the server's resize, and on every replay of a ring or log that saw
  resizes): ConPTY draws with absolute rows, so on a smaller grid Claude Code's status block stacked
  up, and the history replayed after an app or server restart stayed that way whatever the window
  size. Logs written before the markers still replay at the current size.
- **Session size**: the server owns it (the PTY size, kept across server restarts: a host made from
  a restored output log starts at the log's last size marker). It follows the client in use: a
  client sends its terminal size when its widget's grid changes, when the session is shown, when
  its window or terminal gets the focus (`ServerApp::take_size`) and before input after a pause
  (`reassert_size`). A client whose widget is smaller than the session draws the grid scaled down to
  fit (`meninx-term` `Fit`, not below 70 %; below that the bottom rows stay in view) and maps
  pointer positions back to cells; a larger widget shows the grid at its size with the rest blank.
- Input: `term.write{session, bytes}` (committed IME text, keys, paste), `term.resize{session, cols, rows}`.
  IME composition stays client-side. PTY size follows the most recently active client.
- Title, bell and exit status are server events (`Notify`), available without a client.

## Multi-user foundation (now)
| Piece | Rule |
|---|---|
| Identity | `UserInfo` comes from the transport/auth step, never from request fields. Local and SSH: the OS user running the server. `Authenticator` trait reserved for the gateway. |
| Data layout | Per-user data dir (the server's account): `accounts.json` + `accounts/`, `configurations.json`, `providers/`, `sessions.json` + `sessions/<id>/agent/`, `worktrees/`, `ui/`. The model keeps `user_id` so a gateway can address users. |
| Authorization | One layer resolves every resource id (session, account, configuration, stream) for the connection's user before handlers run. |
| Path jail | Client paths resolve inside the user's allowed roots (their worktrees, registered repos); canonicalize; reject `..` and symlink escapes. All file/git/search RPCs go through it (phase 2). |
| Runner | All process spawning goes through `trait Runner`. Now: `SameUserRunner`. Containers/limits are optional later. |
| Secrets | Claude/Codex logins stay in the server-side account dirs; never sent to clients (accounts are listed without paths). |
| Audit | `audit(user, action, target)` hook on session start/stop, process spawn, file writes. Now: a log file. |

Deferred: gateway + SSO, admin UI, quotas/limits, containers, sharing sessions between users.

## Compliance note
Agent CLIs run under each user's own login (per-user accounts on a per-user server). One subscription
account must not be shared by several people; check the Claude/Codex terms for server-side use before
deploying to a company server.

## Phases
1. **Local split**: `meninx-proto`, `meninx-server`, `meninx-client`; sessions/accounts/worktrees and PTYs behind
   RPC; app starts a local server over stdio; detach/re-attach with replay; in-memory transport tests.
   SSH transport = running `ssh <host> meninx-server --stdio` with the system OpenSSH client.
2. **Files**: tree, read/write, watch, search, git status/diff, go-to-definition (port Hermes Desk logic).
3. **Previews/mods**: server-side bundling and dev servers; HTTP over protocol streams to a
   client-local proxy for CEF.
4. **Remote UX**: connection profiles (local / SSH hosts), latency indicators, server install/upgrade over SSH.
5. **Gateway** (optional): WebSocket + SSO for phone/browser, connecting to per-user servers.

## Phase 1 implementation
Implemented in `crates/meninx-proto`, `crates/meninx-server` (lib + bin `meninx-server`) and
`crates/meninx-client`; `meninx-app` uses them (see "App integration").

| Piece | State |
|---|---|
| Frame codec, 1 MiB max, kinds Rpc/Data/Window/Open/Close | done (`meninx_proto::frame`) |
| MessagePack RPC (`rmp-serde`, named fields), typed `Request`/`Response`/`Notify`, `PROTO_VERSION` | done (`meninx_proto::rpc`) |
| Errors as stable id + named args (`ProtoError`); `meninx-core` errors keep their `ErrorMessage` ids | done |
| Mux over `AsyncRead + AsyncWrite`, per-stream credit window (256 KiB), control frames before data | done (`meninx_proto::Mux`) |
| Hello/Welcome with resume token | done |
| `meninx-server --stdio` (relay to the daemon, starts it detached), `--daemon`, `--stdio --no-daemon` | done |
| Providers, accounts (incl. login sessions), configurations; sessions (create via `meninx-core` incl. worktree, start/stop/restart/delete/rename) | done |
| Server-side Term answering queries; 8 MiB ring with byte offsets; attach/resume; title/bell/state notifications | done |
| `UserInfo` from the transport, authorization (`Server::authorize` + `UserCtx::resolve_session`), `Runner`/`SameUserRunner`, file audit, per-user data dir | done |
| Path jail | module + tests (`meninx_server::PathJail`); used by every phase 2 RPC and `session.create` |
| Client transports: local child, SSH (`ssh <host> meninx-server --stdio`), memory; reconnect + exact resume; iced `Subscription` (feature `iced`) | done; SSH not tested against a real host |

Deviations and details fixed during implementation:
- **Handshake** is ordinary RPC on stream 0: the first message must be `Request::Hello`, answered
  by `Response::Welcome` (or an error: `proto-version`, `unauthorized`, `not-handshaken`).
  `Welcome` also carries `resumed` and `server_instance` (random per server process): terminal
  offsets are only valid within one instance, so after a server restart the client re-attaches
  without an offset (full replay starting with a reset).
- **Output log across server restarts**: the ring lives in memory, so each session terminal also
  appends its output to `sessions/<id>/output.log` (`meninx-server/src/outlog.rs`; the last 8 MiB,
  compacted at 12 MiB to a line start; removed with the session folder). A new server seeds the
  session's ring with it when it first makes the host (the server-side `Term` does not parse it:
  its queries, titles and bells belong to a gone process), so the replay after the restart puts
  the old output into the client's scrollback and a stopped session still shows its last screen.
  The next process start first writes `RESUME_TRAILER`: cancel an open sequence, primary screen,
  default modes (scroll region, mouse reporting, bracketed paste, app cursor/keypad, kitty
  keyboard), a dim rule at the bottom row, then `ESC[2J ESC[H` (alacritty moves a cleared
  screen's lines into the scrollback), so the resumed agent draws on a clean screen below the old
  output. A program that clears the scrollback itself (`ESC[3J`, e.g. Claude Code's `/clear`)
  still clears it. User terminals have no log (they end with the server).
- **RPC messages above one frame** are fragmented: `Rpc` frames with `stream_id` 1 = fragment,
  more follows; 0 = last/complete. Max message 16 MiB.
- **Stream lifecycle**: `Open` payload = `u32` initial window the opener grants; the accepter
  answers with a `Window` frame. Client-opened ids are odd, server-opened ids even. `Close` is
  queued behind the stream's data, so it never overtakes it.
- **Terminal stream format**: a byte stream of records `u64 offset | u8 flags (bit0 reset) |
  u32 len | bytes` (records may straddle frames). The session is implied by the stream.
  A reset can be signalled by an empty chunk (`TermChunk { reset: true, bytes: [] }`), which the
  client emits right after an attach that could not resume.
- **Attach** is per connection and session: attaching again replaces the previous stream.
  `term.attach` without an offset always replays from the ring start with `reset`.
- **Local socket name**: `\\.\pipe\meninx-server-<user>`; with `MENINX_DATA_DIR` set, a hash of the data
  dir is appended so separate data dirs get separate daemons; `MENINX_SERVER_SOCKET` overrides it.
  Unix: `<data>/meninx-server.sock` (data dir chmod 700); when that is longer than `sun_path` allows,
  `meninx-<user>-<hash>.sock` in `$XDG_RUNTIME_DIR`, `$TMPDIR` or `/tmp` (`user.rs` `unix_socket_path`).
- **Daemon lifetime**: runs until killed, `server.shutdown` (stops every session, replies, exits;
  it waits at most 20 s for the sessions, then exits anyway and kills what is left; a daemon that
  has not exited 10 s after leaving its loop exits by force, `main.rs` `EXIT_WATCHDOG`),
  or until idle (no connections, no running sessions) for `--idle-exit SECS` /
  `MENINX_SERVER_IDLE_EXIT_SECS` (default 600; 0 = never). Writes `<data>/meninx-server.pid`; logs to
  `<data>/logs/meninx-server.log` (`MENINX_SERVER_LOG` filter); audit to `<data>/audit.log` (JSON lines).
- **Daemon start from outside the desktop** (`desktop.rs`): the daemon is shared by every client of
  the user, so a daemon an SSH relay started used to run outside the desktop (Windows session 0:
  a browser `gh auth login` opened never showed). When the relay is outside the desktop and the same
  user is logged in there, it asks the desktop to start the daemon: Windows through explorer
  (`ShellWindows` COM, only from session 0 and when the console session is this user's), Linux with
  `systemd-run --user` when the user manager has `DISPLAY` / `WAYLAND_DISPLAY`, macOS with a
  LaunchAgent (`launchctl bootstrap` / `kickstart` in `gui/<uid>`) when `SSH_CONNECTION` is set. The
  relay's `MENINX_*` settings go along as `--env NAME=VALUE` (no secrets, no session / agent
  variables), plus the relay's socket name as `MENINX_SERVER_SOCKET` (a long Unix socket path's
  temp-dir fallback depends on the environment). No daemon within 8 s, or any error: the relay starts it detached itself, as before.
  `MENINX_DESKTOP_DAEMON=0` turns it off; off inside a Meninx session (`MENINX_SESSION_ID`) and with
  `MENINX_TEST_TMP`. A daemon already running outside the desktop stays there until it exits.
- **Wire types** are the protocol's own (`SessionInfo` with string paths, `Agent`), not `meninx-core`
  structs, so a Unix server can serve a Windows client.
- **PTY size**: the most recent `term.resize` wins (no separate activity tracking).
- **Locks**: `term.write` / `term.resize` / `term.attach` run on the connection's request loop
  (in order) and look the terminal up in the host map, never the session store. Every other
  request runs on a blocking thread and takes the store locks (`sessions`, `repos`, ...) only
  briefly: git, file IO beyond the store's own JSON and other processes run on a snapshot
  without a store lock held (on a busy Windows machine one `git` start can take hundreds of ms;
  `repo.list` once held the session lock across git runs for every repo and stalled every
  terminal and file request). Agent hooks also run on blocking threads. `repo.list` detects
  base branches in parallel and reuses them for 20 s.
- **No ConPTY call under the `proc` lock on a request**: `term.resize` updates the server Term and
  hands the PTY size to the process' `size` thread (`pty.rs`, newest size wins); only that thread
  calls `ResizePseudoConsole`. It used to run inline, holding the host's `proc` lock, which `kill`,
  `is_running` (every `session.list` entry) and `server.shutdown` take too: a resize that waited on
  conhost would have stalled that connection, the session list and the stop together. Still under
  the `proc` lock: `start` (CreatePseudoConsole + CreateProcess).
- **Colour query replies** (OSC 4/10/11/12) use the client's default dark palette; there is no
  RPC to set the palette yet.
- **UserInfo**: name from `USERNAME`/`USER`, id `DOMAIN\name` on Windows (not a SID/uid).
- **Windows query observation**: conhost (ConPTY) answers a program's own DSR itself; the query
  that reaches the server is ConPTY's startup `ESC[6n` (`PSEUDOCONSOLE_INHERIT_CURSOR`), which the
  server answers so sessions start with no client attached. DA/OSC/size replies are unit-tested
  on the server Term directly.

Known gaps (phase 1):
- `meninx-core` runs `git` itself, so git processes do not go through `Runner`.
- The Windows pipe uses the default DACL (remote clients rejected); restricting it explicitly to
  the owner is still to do. No `Authenticator` trait yet (gateway phase).
- The resume token only reports `resumed`; there is no other per-client server state.
- Stopping a session kills the PTY's direct child; descendants end when the pseudoconsole closes.

## App integration (phase 1 completion)
- `meninx-app` depends on `meninx-client` (+ `meninx-proto`, `meninx-term`, `meninx-web`, `meninx-i18n`), not on
  `meninx-core`/`portable-pty`. It never spawns agents, runs git or touches project files. Local state
  only: `<data>/ui.json` (selection, split, detail collapsed, language, per-session web URL, last
  repo folder, server choice, close behaviour) and the CEF profile (`<data>/web`).
- **Servers** (`docs/multi-server.md`): Local (`meninx-server --stdio` next to `meninx.exe`,
  `MENINX_DATA_DIR` passed through; the relay attaches to the running daemon or starts it detached
  without a console) and any number of SSH servers (`ssh <host> [command]`, `Ssh::new`), listed on
  the settings page; one `ServerApp` per server, all connected, the shown one picked in the title bar.
  `MENINX_REMOTE=ssh:<host>` replaces the list with that server. SSH is verified only for the UI/persistence path
  and "unreachable host -> disconnected, no local `meninx-server` child"; not against a real host.
- **Terminals**: one `TermModel` per session. A session is attached (`client.attach(id,
  last_offset or None)`) once per client when it is shown, running or has output; attachments stay
  open, so background sessions stay current and switching is instant. `ClientEvent::Term` chunks
  are fed in order (`reset` -> `model.reset()` first). Input goes through one ordered pump per
  client that coalesces queued keystrokes (`term.write`), plus `term.resize` from the widget; the
  size is re-sent after every reconnect. A new `server_instance` resets all models (full replay).
- **Connection UX**: sidebar footer = server (Local / `ssh host`) + state: connecting, connected
  (server version), reconnecting, disconnected (translated reason) with a retry button. While not
  connected the terminal stays visible read-only (banner) and server actions are disabled.
- **Errors**: every `ProtoError` id (meninx-core, protocol, client) maps to a `tr::err_*` message in
  `meninx-app/src/i18n.rs`; unknown ids show `err-unknown` with the id and args.
- **Closing the window** never stops agents by itself: with a local server and running sessions
  the app asks "keep running in the background" (default) / "stop all agents and the server" /
  cancel, with "don't ask again" (stored as `on_close` in `app.json`, changeable in Settings). With
  nothing running it exits without asking (and stops the daemon only if `on_close` = stop).
  Reopening re-attaches and replays the scrollback. Settings -> servers has a "Stop…" button (confirm) on each connected server's row.
- **Modal z-order**: while a modal is open the web view's GPU primitive is not drawn (the detail
  area shows a plain panel under the backdrop), so nothing can draw above the backdrop or the
  dialog. Captured before/after in `MENINX_APP_SCRIPT` (`08a`/`08b`). Note: on this machine the
  unfixed build also showed the backdrop over the page (pixel check: page 109 -> 74, linear-space
  blending, so a bright page still looks bright); the fix holds whatever the cause.

## App integration (phase 2)
`meninx-app/src/detail.rs` (state + logic) and `detail_view.rs` (drawing), mirroring Hermes Desk's
`DetailTabs` + `ChangesPanel`:
- **Layout**: sidebar | terminal | divider | detail pane | side panel (290 px by default, resized
  by dragging its left edge, `app.json` `side_width`, min 220 px; hidden with the session header's panel icon or the » in its tab
  row, `app.json` `side_hidden`; outside the split; the divider
  shares the rest; hidden or detached, the detail pane takes no room and the session header's
  "상세 영역" toggle shows it). The detail pane has one header row: the shown item's
  identity (file-type icon, name, dirty dot, "kind · folder") or, for a browser tab, its
  navigation (back / forward / reload / URL); then an "Open items" switcher (popover grouped
  Browser / Changes / History / Explore with close buttons) and the collapse button. No tab
  strip. The side panel has the tabs Changes (count badge) / History (unpushed badge) / Explore
  (file and text search on top of the tree); see `docs/side-panel.md`.
- **Per session** ([`Detail`] in `Live`): open items (nothing is open by default; `Web`, the session's page, opens on demand
  (e.g. a PR link from the footer), closes like any item and is not remembered; files in
  `CodeView`, diffs in `DiffView`, disk-vs-buffer comparisons), the tree, the changes list, the
  search. Open items, the shown item and the side tab are stored in `ui.json`
  (`detail.<session>`) and restored lazily (files are read when shown).
- **Watch**: only the shown session is watched (`fs.watch`; the others are unwatched and
  marked stale, refreshed when shown again; everything is marked stale on reconnect).
  `FsChanged` re-lists the loaded folders on the changed paths' ancestry (all on `rescan`),
  refreshes `git.status`, re-reads open files (clean buffers reload; dirty ones get a "changed on
  disk" bar; a missing file gets a "deleted on disk" bar) and reloads open diffs of those paths.
  `GitChanged` re-lists loaded folders (badges), `git.status` and diffs.
- **Files**: `fs.read` (4 MiB; binary -> placeholder, truncated -> read-only + note), save with
  `fs.write{expected_version}`; `fs-conflict` -> bar with reload (drop edits) / save my version
  (no version check) / compare (DiffView disk -> buffer, computed client-side with `similar`) /
  dismiss. Closing a dirty file asks (save / don't save / cancel).
- **Tree actions** (context menu / F2 / Delete of `FileTree`): new file / folder, rename (open
  items follow), delete (confirm; recursive for folders; open items below are closed).
- **Changes**: `git.status` -> staged / unstaged (+ conflicted) / untracked; click -> `git.diff`
  (`Index` for staged, else `WorkingTree`) plus the whole new side (`fs.read` / `git.file_at`
  Index) so gaps can expand; unified / split from the diff header, remembered per session.
- **Search** (Ctrl+Shift+F): `search.text` streamed into the panel through `Task::run` +
  `abortable` (a new search aborts the old one, dropping the `SearchStream` cancels it on the
  server); results grouped by file (collapsible), matches highlighted; click opens at line:col.
- **Ctrl+P**: quick-open modal over `search.files` (stale replies dropped by sequence number),
  arrows + Enter. Shortcuts are window-wide (`event::listen_with`, physical keys so they work in
  Korean input mode); the terminal also receives the key.
- **Go to definition**: `CodeEvent::Definition` -> `def.lookup` with the buffer text; `One` opens
  the target at line:col, `Many` shows a picker, `None` shows the translated reason as a
  transient message (5 s) at the bottom of the pane.
- **New-session dialog**: picks registered repositories (checkboxes, pre-checked from the
  configuration's default repos), for worktrees or, with the kind 원본 레포, worked on in their
  own checkouts; folders are chosen only
  when registering a repo on the repos page (see `repos-and-workspaces.md`).

## Phase 2 backend (files, search, git, definitions)
Implemented in `meninx-proto` (`files.rs` wire types + `Request`/`Response`/`Notify` variants),
`meninx-server` (`jail`, `fsops`, `watch`, `search`, `git`, `def/`) and `meninx-client` (typed methods,
`SearchStream`). Capabilities in `Welcome`: `files`, `repos`, `browse-pick`, `search`, `git`, `def`.

| Piece | Rule / state |
|---|---|
| Paths on the wire | Every file/git/search/def RPC names `(session, repo)` and a path relative to that repo's worktree in the session, `/`-separated (`""` = root); search requests take `repo: Option` (`None` = every attached repo, hits carry their repo). Absolute only for `browse.pick_list` and `repo.register`. Lines 1-based, columns 1-based **chars**; search match ranges are byte offsets into `line_text`. |
| Jail | `RootJail` per `(session, repo)` worktree (canonical; `repo-not-attached` for a repo the session does not have): rejects absolute/drive/UNC paths, `..`, `:` (ADS), control chars, `<>"|?*`, Windows device names, trailing dot/space; resolves the longest existing prefix (symlinks and junctions) and requires it inside the root. Delete/rename/stat act on the link itself (`resolve_entry`), never its target; recursive delete removes links without descending. Writes into `.git` are denied; `.git` is never listed. The browse-roots `PathJail` is gone: the repository registry replaced it (sessions only get worktrees of registered repos; `server.json`'s `browse_roots` is read once for the migration). |
| fs | list (dirs first; `ignored` from every `.gitignore` root..dir + `info/exclude` + global excludes, ignored parents propagate; git badge per entry, `Modified` for dirs with changes below), stat, read (default 2 MiB, max 8 MiB; BOM/UTF-16/UTF-8, else `chardetng` guess e.g. EUC-KR; binary = NUL in the first 8000 bytes; `truncated`), write (`expected_version` conflict check under a per-user write lock; encodes back to the read encoding), create_file/create_dir/rename/delete. Mutations are audited (`fs.write`, `fs.create_file`, `fs.create_dir`, `fs.rename`, `fs.delete`; target `<session> <path>`). |
| Versions | `h<len>-<fnv1a64>` of the whole file (≤ 16 MiB), else `m<len>-<mtime ns>`; blobs from `git.file_at` use the content hash too. |
| Watch | `fs.watch{session, repo}` per connection (idempotent); one `notify` watcher per `(session, repo)` worktree shared by all watching connections, dropped with the last unwatch/disconnect/session delete. Debounce: 80 ms quiet, ≤ 400 ms delay; > 1000 paths -> `FsChanged{rescan: true}`; events under `.git` and the linked worktree's git dir -> `GitChanged`. Notifications go only to watching connections. The client re-watches after a reconnect (no replay of the gap). |
| Search | `search.text`: client-chosen `search` id, reply `Unit` first, then `Notify::SearchHits` batches (100 lines / 100 ms) and one `SearchDone` to that connection only; `search.cancel` or disconnect stops it. `ignore` walker (gitignore unless `include_ignored`, hidden files included, `.git` skipped, files > 8 MiB skipped, binary files skipped), `grep-regex` (literal unless `regex`, case, whole word), override globs. Default cap 2000 lines. `search.files`: `nucleo-matcher` path matching over non-ignored files (≤ 300k), smart case. |
| Paths (protocol 7) | `search.paths{session, repo, query, max_results, include_ignored}` -> `PathMatches{matches: [{repo, path, dir}], total}`: Explore's 파일 찾기 (Desk): files and folders whose root-relative path contains the query (any case), by path; with `include_ignored` the gitignored files are listed and an ignored folder once (not entered). |
| User terminals (protocol 7) | `uterm.open{session, repo?, folder?, command?, title?, shell?, cwd?, admin?}` (a shell, or `command` run by it, in the worktree / a folder of it / the session folder; empty session = 공용: `cwd` or the home folder, id `g:t<n>`; `admin`: started through gsudo or Windows sudo in inline mode, which asks UAC and runs it in the same ConPTY, refused with `uterm-admin-unavailable` otherwise; `UserTerm.admin` marks it), `uterm.shells` (Windows: PowerShell 7, Windows PowerShell, Command Prompt, Git Bash, WSL when found; else `$SHELL` and `/etc/shells`; each with `admin: Elevation` = `available` / `needs-setup` / `unsupported` (WSL, non-Windows)), `uterm.ports{session}` (listening TCP ports whose process descends from the session's agent / user terminal processes, `listeners` + `sysinfo`: VS Code's `autoForwardPortsSource: process`), `uterm.list`, `uterm.stop`, `uterm.rerun`, `uterm.remove`; `Notify::UTermsChanged{session}`. Id `<session>:t<n>`; output, input and size go through `term.attach/write/resize` with that id (same `TermHost` and ring as sessions); on exit `[exited: code N]` is appended. Kept while the server runs; removed with their session; killed on shutdown. The server-side `Term` of a user terminal keeps 2000 rows of scrollback for the agent's `meninx_terminal_read` (`docs/terminals.md`). `scripts.list{session, repo}` -> one `ScriptGroup{file, folder, kind, scripts: [{name, run, detail}]}` per script file (port of Desk's `scripts.ts`). |
| Skills (protocol 8) | A configuration owns its skills (`meninx-core/src/skill.rs`; Hermes Desk keeps an agent's skills in its profile home). `ConfigurationInfo.skills` is `[{name (folder), title, description, enabled}]`; `configuration.update` ignores it. `skill.create{configuration, name, description}` (a `SKILL.md` with that front matter; folder = slug of the name, `skill-exists`), `skill.import{configuration, path}` (copies a server folder with a `SKILL.md`, `.git` and links skipped; `skill-invalid`), `skill.read` -> `SkillText`, `skill.write{.., text}`, `skill.delete`, `skill.enable{.., enabled}` (`skill-not-found` for an unknown name); each change answers with the configuration, regenerates the root files of its workspace sessions and sends `ConfigurationsChanged`. A launch rescans the folder first (edits on disk count). |
| Attachments (protocol 9) | `attach.put{session, name, upload?, data}` -> `AttachPath{name, path}`: a file for an agent's prompt (a pasted screenshot; a dropped / pasted file when the server is remote; a local server gets the file's own path instead) stored in `<data>/sessions/<id>/attachments/`, sent in pieces of at most `ATTACH_CHUNK` (512 KiB; frames are capped at 1 MiB): the first piece creates the file (`name` reduced to a safe file name, made unique), the next ones append to it (`upload` = the stored name), at most `ATTACH_MAX` (50 MiB; `attach-too-large`, `attach-not-found`). Removed with the session's data folder. |
| Explore file ops (protocol 10) | `fs.copy{session, repo, from, external, to_dir}` -> `FsCopied(path)` (a file or folder, links skipped; `external` = an absolute path outside the worktree, e.g. pasted from the file manager; a taken name gets ` copy` / ` copy N`; not into itself); `fs.delete{trash: true}` moves the entry to the OS recycle bin (`trash` crate); `git.remote_url{session, repo, path}` -> `Url` (`<origin web>/blob/<branch>/<path>`). |
| Pin / archive (protocol 11) | `session.set_flags{id, pinned?, archived?}` -> `Session` (Desk's session PATCH `{pinned}` / `{archived}`; archiving unpins, an archived session stays unpinned; archiving / unarchiving does the same to the session's descendants, so a family keeps its tree in the 보관함); `SessionInfo.pinned` / `.archived`, kept in `sessions.json` only when set. |
| Widgets (protocol 17) | `widget.list` / `file` / `register` / `delete` / `set_open` / `call` / `data`, `Notify::WidgetsChanged`; bridge tool `meninx_widget`. See `docs/widgets.md`. |
| Canvases | `canvas.file{session, canvas, path}` -> `WidgetFile`; `canvas.event{session, canvas, kind, data}` -> `AgentResult` (protocol 31, a page's event for the agent); `canvas.content{session, canvas}` -> `WidgetFile` (protocol 31, a renderer canvas's content); `canvas.call{session, canvas, name, args}` -> `AgentResult` (protocol 31, a renderer page calls a tool it lists, after the user allowed that version of the renderer); `ConfigurationInfo.renderers` (protocol 31, the installed renderers with this profile's switch); `renderer.install{source, replace}` -> `RendererInstall`, `renderer.update{id}`, `renderer.remove{id}`, `renderer.enable{configuration, id, enabled}` -> `Configuration` (protocol 31, `docs/canvas.md` "Install"); `browse.pick_list{abs_dir, files}` (files with these extensions too); bridge tool `meninx_canvas`. See `docs/canvas.md`. |
| Approvals (protocol 18) | `approval.list` / `revoke`; the daemon asks apps with `Notify::AgentRequest` `meninx.approval`. See `docs/approvals.md`. |
| Auto answers (protocol 19) | `ProviderInfo.answers`, `provider.set_auto_answer`. See `docs/auto-answers.md`. |
| Browser control (protocol 19) | `AgentToolResult.image {data, mime_type}` (optional); the daemon asks apps `Notify::AgentRequest` `meninx.browser.site` and the `meninx_browser_*` tools. See `docs/browser-control.md`. |
| Approval wait (protocol 20) | `approval.wait` / `set_wait`; `Notify::AgentRequestEnded {request, timed_out}` when the daemon stops waiting for an app. See `docs/approvals.md`. |
| Account integration (protocol 15) | `account.integration{provider, slug, action}` -> `Integration{state, approve_with}`; `ProviderCaps.integration`. See `docs/agent-bridge.md`. |
| Session handoff (protocol 23) | `session.handoff {id, method, agent?}` / `handoff_cancel`, `SessionInfo.handoff`, `Notify::Handoff`; `Session.previous_conversations`. See `docs/session-handoff.md`. |
| Bots (protocol 27; 28: `BotInfo` has `color`, no purpose or worker defaults; 31: `BotInfo.signals`, what wakes a bot; 32: `BotInfo.hook` and `bot.hook_trust {configuration, token}` -> `Unit`, the bot's signal hook; 34: `bot.hook_import {configuration, path}` -> `Configuration`, `BotHookInfo.files`, `browse.pick_list`'s `files` takes `*` for every file) | Bot profiles: `configuration.create {name, bot}`, `ConfigurationInfo.bot` (`BotInfo`); `bot.start {configuration, cols, rows}` -> `SessionCreated`; `SessionMode::Bot`, `SessionInfo.bot` (a worker's bot). See `docs/bots.md`. |
| Session families (protocol 14) | `session.create_child` / `merge_child` / `sync_parent`, `SessionInfo.parent` / `.shared`; bridge tools `meninx_list_related_sessions`, `meninx_create_child_session`, `meninx_send_to_session`, `meninx_merge_child`, `meninx_sync_from_parent`. See `docs/session-family.md`. |
| Agent hooks (protocol 13) | `agent.hook{event}` from `meninx-server hook` -> `AgentHookDecision`; `SessionInfo.activity` / `Notify::Activity` (Unknown / Idle / Working / NeedsInput). See `docs/agent-bridge.md`. |
| Agent bridge (protocol 12) | `Hello.agent{session, token}` opens an agent connection (only `agent.tools`, `agent.call`); `Notify::AgentRequest` / `agent.reply` let an app carry out a tool; `meninx-server mcp` is the MCP server every agent session gets. See `docs/agent-bridge.md`. |
| Git | `git.status`: porcelain v2 (`--find-renames`, untracked files listed individually), upstream ahead/behind, base = request `base` or the branch checked out in the session's repo (else `main`/`master`), ahead/behind + merge base. `git.diff`: `WorkingTree` (index->worktree), `Index` (HEAD->index), `Head` (HEAD->worktree), `Base` (merge base->worktree); structured hunks with old/new line numbers, `no_newline`, binary flag, renames (the old path is added to the pathspec when asking for one renamed file), untracked files as all-added (`--no-index`). `git.file_at`: `Head`, `Index`, `Base`, `Rev(commit-ish)` -> `Option<FileContent>`. Revisions starting with `-` or containing `:`/`..`/whitespace -> `git-bad-rev`. All via `meninx_core::git_raw` (`-c core.quotepath=false`, `GIT_TERMINAL_PROMPT=0`, stdin closed, `GIT_OPTIONAL_LOCKS=0`, no console window) — **not through `Runner` yet**; move it there when runners isolate users (containers). History tab (`git.log`, `git.unpushed`, `git.commit_files`, `git.commit_diff`, protocol 5): see `git-history.md`. Local git actions of the Changes / History tabs (discard, stash, commit actions, sync / push / pull, branch picker, 새 브랜치로 이어가기; protocol 6): see `changes-actions.md`. |
| Definitions | `def.lookup{session, path, line, col, text?}`: port of Hermes Desk `definitions.ts` + langpacks (JS, TS + tsconfig `paths`/`baseUrl`/`extends`/solution `references`, Python, Vue SFC): import specifier -> module file; `ns.member` of a module import; parameters of the enclosing function win; nearest same-file declaration above; import bindings followed through re-exports (`export {a as b} from`, `export *`, `export default x`, Python `__init__` re-exports) up to 3 hops; external modules -> the import binding; finally `git grep -w --untracked` over the pack's globs, top-level declarations preferred, same directory first, ≤ 50 targets. Reads are jailed and ≤ 2 MiB. The TS unit tests are ported (`def/tests.rs`, `def/{js,py,ts,vue}.rs`). Deviation: identifiers may contain non-ASCII characters (Hermes Desk treated them as separators). |

Error ids added (args): `path-invalid` (`path`), `fs-not-found` / `fs-exists` / `fs-permission` /
`fs-dir-not-empty` / `fs-not-a-dir` / `fs-is-a-dir` (`path`), `fs-io` (`path`, `detail`),
`fs-conflict` (`path`, `expected`, `actual`; `actual` empty = deleted on disk),
`fs-bad-encoding` (`encoding`), `fs-unencodable` (`path`, `encoding`), `watch-failed`
(`detail`), `search-empty`, `search-bad-regex` (`detail`), `search-bad-glob` (`glob`,
`detail`), `git-bad-rev` (`rev`), `git-no-base` (`base`), `bad-request` (`method`). `def.lookup`
"nothing found" reasons (inside `DefResult::None.reason`): `def-invalid-position`,
`def-unsupported-file` (`path`), `def-no-name`, `def-external-module` (`spec`),
`def-module-not-found` (`spec`), `def-external-name` (`spec`), `def-not-found` (`name`).
Existing ids reused: `path-denied` (`path`), `session-not-found` (`id`), `git` / `git-spawn`,
`message-too-large` (now also sent when a reply exceeds 16 MiB).

The browse-roots RPCs (`browse.config`, `browse.set_roots`, `browse.list`) were removed with the
repository registry (`repo.list` / `repo.register` / `repo.unregister`, see
`repos-and-workspaces.md`).

Repositories to register are chosen with a server-side folder picker (the repos page's "레포 추가"; works
over SSH, never a local OS dialog): `browse.pick_list{abs_dir: Option<String>}` (capability
`browse-pick`) lists folders **anywhere the server's OS user can read**, because a repository that is not yet registered has to be reachable. `None`/`""` = the start
list (path `""`): the home dir, then the drives `A:\`..`Z:\` that exist (Windows) or `/` (Unix).
A folder listing returns directories only (links/junctions followed when the target is a
folder), skips dot names and Windows hidden/system folders, sorts case-insensitively, keeps at
most 2000 entries (`truncated`), flags `is_git_repo`, and has `parent = None` at a filesystem
root. Errors: `path-invalid` (relative, control chars), `path-denied` (`..`), `fs-not-found`,
`fs-permission`, `fs-not-a-dir`. This is safe under the per-user-server model: the server runs
as the user, so it shows only what the user's OS account could list anyway, it returns names
only (no file contents), and every other RPC stays jailed. Choosing a folder in the picker
goes through `repo.register` (git top level required, audited).

Known gaps (phase 2): no file-list cache for `search.files` (walks per call); text search is
single-threaded; diff lines strip a trailing `\r` (CRLF is not shown); `fs.list` git marks run one
`git status` per listing (0.1-1 s on Windows, mostly starting git), so the app asks with `no_git`
and marks Explore's tree from its own `git.status` (`meninx_proto::path_marks`, the same rule as
the server's marks), and re-lists only expanded folders on changes; no trash/recycle bin; the watcher does not follow links; writes are not
atomic (in-place, like the editor in Hermes Desk); git runs outside `Runner`.
