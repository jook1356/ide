# Several servers in one app

Status: in progress (2026-12-02). Code: `meninx-app/src/shell.rs` (the app's `Pc` and one
`ServerApp` per server), `pc.rs` (the app's state), `chrome.rs` (the window's frame),
`pc_dialogs.rs` / `pc_settings.rs` (the app's dialogs, settings -> 이 PC), `ui_state.rs`
(`PcPrefs`, `ServerUi`), the title bar's server menu (`server_menu.rs`). Earlier the app had one server (Local or one SSH host) and switching
reloaded the whole app (`close_for_reopen`).

## What lives where

The rule: **data lives where the agents run**. The app stays a client and moves no data.

| Per server (its daemon, as before) | Per PC (the app) |
|---|---|
| sessions, worktrees, terminals, repos, accounts (CLI logins stay on the machine that runs the CLI), profiles (MCP servers are programs of that machine), providers, approvals, auto-answers, widgets (files and data: the app's CEF renders them, their files come through `widget.file`) | the server list, UI language, fonts, window and panel layout, the CEF browser profiles (Local's, and one per remote server: `docs/remote-browser.md`), each server's browser routes, bookmarks |

The same name on two servers is two things (a "기본" profile on each). Copying a profile to
another server is a later addition.

## Model

- **Server list** (`app.json` `servers`): Local (always, first, not stored) and SSH entries
  `{id, name, kind: "ssh", host, command, auto_connect}` or `{..., kind: "exec", via, host, command}`
  (another connection: Tailscale SSH, WSL, Docker or a file's, `docs/connections.md`). `current_server` = the shown one's id
  (`local` = Local). An old `server: {kind: "ssh", ...}` becomes one entry, shown.
  `MENINX_REMOTE=ssh:<host>` replaces the list with that server alone (tests, scripts).
- **The app and its servers** (`shell.rs` `Shell`): the shell owns the app's state once
  (`pc.rs` `Pc`: preferences, windows, drags, the server list's summaries, the notification
  centre, the self-update run, ssh's questions, the app's dialogs) and one `ServerApp` per
  server: its connection, sessions, lists, terminals, browser tabs, detail state and its own
  dialogs. A `ServerApp` gets the `Pc` as a parameter (`update(pc, message)`, `content(pc)`) and
  keeps no copy of it. The shell holds them, shows the current one
  and keeps the others connected in the background (`auto_connect`, default on; a server with
  it off connects when it is picked). Switching is instant (terminals already attached) and a
  background server's events keep arriving.
- **Routing**: each `ServerApp` has a serial; its tasks and subscriptions are tagged with it
  (`ShellMsg::Server(serial, message)`), so a reply always reaches the `ServerApp` that asked, also after a
  switch, and a rebuilt `ServerApp` (new serial) ignores the old one's replies. CEF events and the
  `meninx-widget://` / `meninx-preview://` requests are subscribed to once by the shell and go
  to the `ServerApp` that owns the web view (`ServerApp::owns_view`), else the current one. Window and
  keyboard events go to the current `ServerApp`; window resizes to all.
- **UI state**: the app's in `<data>/app.json` (`ui_state.rs` `PcPrefs`: language, fonts,
  layout sizes and folds, the page and settings tab, the detail window's place, bookmarks, the
  server list, ...), each server's in `<data>/servers/<id>/ui.json` (`ServerUi`, Local's id
  `local`: selected session, active configuration, last repo folder, per-session detail items,
  folded groups / families / archives, script favourites, default shell, recent terminal
  folders, browser routes). An older `<data>/ui.json` is read once into both when they are
  missing (and left as it was).
- **Window frame** (`chrome.rs`): the shell draws each window: the title bar (server tabs /
  menu), rail, footer, toasts, notification centre, ssh's questions and the app's dialogs from
  `Pc`, around the shown server's page, dialogs and menus (`ServerApp::content`). Messages from
  the frame go through the shown `ServerApp`'s serial; the shell takes the app's own
  (`Shell::on_pc_msg`) before any `ServerApp` sees them.
- **Notices**: one notification centre, the app's (`Pc::notices`, `docs/notifications.md`): each
  notice names the server it is about (shown in the list with two servers or more); opening it,
  its session chip or its buttons go to that server, showing it first.
- **Switching** (`Shell::switch_to`): the windows are the app's (`Pc::win`, and the detached
  detail windows `PcPrefs::frames`), so nothing is handed over: the old `ServerApp` hides its
  menus and web views (`ServerApp::suspend`), the new one shows its tabs in the same windows
  (`resume`; a detached window where it has none stays open, empty: `docs/detail-window.md`)
  and is connected if it was not. Its selected session is the one last shown there.
- **Closing the window** (`pc_dialogs.rs`): the app's dialog asks about Local's running
  sessions (ask / keep / stop) whichever server is shown; 모두 종료 stops Local through its
  `ServerApp`.
  Remote servers' sessions keep running anyway.

## UI

- **Title bar**: the server menu beside the brand: the current server's name and a dot for
  its connection; open: every server with its state (connected / connecting / not connected)
  and its non-zero counts (working; waiting for the user in amber; new answers in green), chips on
  the right for approval questions (red, other servers only), waiting and new answers, a retry for a disconnected one, and 서버 관리 (the
  settings page). A count badge on the button for the other connected servers: red with the
  agent questions waiting there (approvals, widget registrations), else amber with the
  sessions waiting for the user, else green with the new answers ("9+" over nine; the tooltip
  gives the questions, else both other counts). A new answer clears when its session is opened (`ServerApp::new_answers`).
  With two servers or more and a window wide enough (the tabs leave
  160 px of the bar to drag by; widths measured from the names), the button becomes **tabs**: one per server with its dot and
  name (the shown one bold), the others with the same count badge for their own sessions, and a
  chevron after them that opens the same menu (its left edge on the chevron's, or its right edge
  on the chevron's when the window has no room on the right). A narrower window goes
  back to the drop-down.
- **Settings tabs** (`PcPrefs::settings_tab`): **서버: <name>** (left, the default) holds
  what the shown server's daemon keeps: its connection status, 자동 응답 (`docs/auto-answers.md`)
  and 권한 with 승인 대기 시간 (`docs/approvals.md`); switching servers in the title bar shows the
  other server's values. **이 PC** holds the app's own settings (`app.json`, drawn from `Pc` by `pc_settings.rs`;
  its messages are the shell's): language, fonts, the server list and closing behaviour. 서버 관리 opens 이 PC, the footer's server indicator the
  server tab.
- **Settings -> 이 PC -> 서버**: the list (Local first, then SSH servers): auto-connect, edit, remove, and
  서버 추가. Adding and editing open a dialog: the connection (`docs/connections.md`), its target and a
  name with hints, the server command
  under 고급 (empty by default: the host's newest server, for Linux or Windows hosts as the check found; `docs/remote-install.md`), auto-connect, 연결 테스트 (a throwaway client: the server version or why not). The dialog is the app's
  (`Pc::modal`); a change rebuilds that server's `ServerApp` (its sessions keep running on the
  server), its browser routes go to that server's `ServerApp`.
- **중지** (each connected server's row) stops that server's daemon. Its `ServerApp` is then
  `Conn::Stopped` (`LinkState::Stopped`, 중지됨): no client, and nothing connects to it on its own
  (showing it in the title bar, auto-connect), since connecting would start a new daemon. Its row
  offers 시작, the server menu 시작, its page "<server> 서버가 꺼져 있어요" with 서버 시작 (`Retry`).
  Only a stop from this app is known for sure: a server that went away otherwise reconnects as
  before. The next app start connects again. Script check: `MENINX_APP_SCRIPT_ONLY=servers`
  (`stopped_local_steps`).
  The stop dialog: a connection lost while waiting for the reply counts as stopped (the daemon
  exits right after replying). No answer for 15 s (`STOP_SLOW_AFTER`): it says the server does not
  answer, 취소 closes it (the stop goes on) and 강제 종료 (`Message::ForceStopServer`, `Target::force`)
  ends the daemon by its pid file without asking it: Local with its process tree
  (`old_server::stop_daemon`), a remote host through `remote_install::restart` (POSIX `kill`, or
  `Stop-Process` on a `windows` entry). Seen 2026-12-03: a Windows host's daemon took 4 minutes to
  start stopping its sessions and the dialog showed 중지하는 중… all along.
- Approvals stay per server: their dialog shows over the asking server only (`docs/approvals.md`).
  A question of another server gives its tab the red count (blinking: bright / faded every
  600 ms, `Message::Blink`, a timer only while the window shows a server and another asks)
  and the shown screen a toast with
  전환 (`Message::GoServer`), gone when the questions are over or that server is shown.
- ssh's questions (key passphrase, password, unknown host key) of any server, a background one too,
  open one at a time over the window with the server's name (`docs/ssh-askpass.md`).
- Every other page shows the current server's data, as before (repos, accounts, profiles,
  widgets, the session list).

## Another machine's sessions (what stays on this PC)

The window, keyboard, clipboard and browser are this PC's; files, processes and ports are the
server's.

- **Terminal copy**: the terminal widget's own selection (drag, Ctrl+C / Ctrl+Shift+C; Shift+drag
  while the program reports the mouse) works for every server. A program that reports the
  mouse and copies itself (Claude Code's own selection) has no clipboard on a remote host and
  sends OSC 52 (`ESC ] 52 ; c ; <base64>`): the client's terminal model (`meninx-term`
  `TermModel::take_clipboard`) hands it to the app, which writes the PC's clipboard, only within
  10 s of the user's input to that terminal (a replayed scrollback does not overwrite it).
  Loads (`?`) are denied. Test: `MENINX_APP_SCRIPT_ONLY=osc52` (Local, or a remote with
  `MENINX_REMOTE=ssh:<host>` + `MENINX_REMOTE_COMMAND` for a test daemon with its own data dir).
- **Terminal size with several clients**: a server's sessions may be shown by more than one app
  (the host's own Meninx and this PC's); the PTY takes the most recent resize. An app sends its
  size again before input when it last sent it over a second ago (`SIZE_REASSERT`; the server
  ignores an unchanged size), so clicks (mouse reports) and the layout match the window the
  user types in. Test: the second half of `MENINX_APP_SCRIPT_ONLY=osc52`.
- **Paste, drop, clipboard images**: files of this PC are sent to the server (`attach.put`);
  a folder cannot be (a notice).
- **탐색기에서 열기, VS Code로 열기, 작업 폴더 열기**: off for another server, with a line saying the
  files are the server's. Explore's copy does not put the server's files on the OS clipboard.
- **Browser tabs** (`docs/remote-browser.md`): a server with `net-connect` gets a browser
  proxy and a CEF browser profile of its own (`<data>/cef/server-<id>`: its own cookies), so
  `localhost` in its tabs is the server's; a badge before the address says where the page went.
  Older servers: tabs on this PC's network, as before.
- **실행 중인 서버** (ports of the session's terminals): opened in the server's tabs once its
  browser proxy runs; for an older server listed but not opened, with a hint about a port forward.
- **Focus**: the window's focus is the app's (`Pc::win`), so a background server's agent notice
  flashes the taskbar while the window is unfocused.

## Later

- One session list with every server's sessions (grouped by server): the per-server `ServerApp`s
  stay; the list draws all of them.
- Copy a profile to another server; a widget cache for remote servers.
