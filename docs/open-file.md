# Showing files: `meninx_open_file`, the explorer follows, what the app shows

Status: implemented (2026-12-10; **protocol 40**: `ui.report`). Code:
`meninx-server/src/service/open_file.rs` (the tool, the reports, `meninx_session`'s `ui`),
`meninx-proto/src/ui.rs` (wire types), `meninx-app/src/follow.rs` (the tool's app side, the
explorer following the tab in use, the report), `meninx-views` `FileTree::follow`.

Three things that belong together: the agent shows the user a file, the explorer shows where
the file in front of the user is, and the agent can ask what the user is looking at ("fix this
file").

## `meninx_open_file {path, line?, column?, via?}`

Offered to every session. Opens the file as an editor tab of the session's detail area and shows
that tab; one already open is shown, not opened twice; `line` (1-based, with `column`) puts the
cursor there. It only shows something in the user's own window: **no approval**, audited like a
canvas (`file.open <session> <root> <path>`; never the content).

The daemon resolves `path` to a **root of the session's explorer** and a root-relative path
(`open_file.rs` `resolve`), then asks `fs.stat` of that root (the same request the explorer
uses: local disk, SFTP or the prefix), so the rules are the explorer's:

| Session | `path` |
|---|---|
| repositories / 지정 경로 (local) | relative to the session folder, else to each repository / work folder (the first that has it); or absolute inside one. Compared after `canonicalize`: the deepest root that holds it. |
| 원격(SSH) | a remote path: relative to the remote folder, or absolute inside it. A session created inside a prefix (`WorkPath::Ssh.via`): its folder behind that prefix. |
| any, with `via` | a path inside a folder **already open** in the explorer through that prefix (an entered root, `docs/via.md`; also a 원격 session's own folder when it was created inside it): absolute behind the prefix (the deepest open folder that holds it), or relative when exactly one folder is open through it. No such folder: an error that names `meninx_explorer_open_via` (which asks the user; this tool never enters a folder). |

Refused, with the reason for the agent: a missing file, a folder, `..`, a path outside the
session's roots. **Outside the roots is refused on purpose**: the editor's files are
`(session, root, path)` and every `fs.*` request is jailed to a root, so the explorer could
neither read nor save such a file; a file of the session folder that is in no repository (notes
beside the worktrees) is refused the same way, with a hint at `meninx_canvas {kind: file}`,
which shows such files.

An app opens it (`Notify::AgentRequest`, tool `meninx_open_file`, args `{root, path, line,
column}`): asked one window after the other, the one in use first (`ask_apps_in_turn`; a window
that does not show the session declines), 60 s at most. No window connected: `no Meninx window is
open`, as for a canvas. The answer: `{"tab": "opened" | "shown", "file": <full path>, "in":
<the root>, "line"?}`.

In the app (`follow.rs` `agent_open_file`) the tab is opened like the agent's other tabs
(`tab_place.rs`): a new one in the app window's pane, one that is open where it is (also a
detached window); with 새 탭 위치's "do not raise" (the default) no window comes forward and
the keyboard stays where the user has it (`FileItem::quiet`: the file loads without focusing the
editor), the cursor is placed with `CodeView::place_cursor`.

The base instructions (`bridge.rs` `INSTRUCTIONS`) and the session guidance
(`workspace.rs`, every kind of session) tell the agent to show files with it.

## The explorer follows the tab in use (auto reveal)

After every update (`ServerApp::follow_active`): when **the tab in use** — the shown tab of the
window used last (`ui_host`: the app window's pane or a detached window, the same notion as
`tab_place.rs`'s focus stamps) — changes to a file of the session the explorer shows, and that
file is in the root the explorer shows, the tree expands to it (listing folders not listed yet),
selects it and scrolls it into view (`FileTree::follow`; a row still being listed is scrolled to
when its folder arrives, `Detail::reveal_pending`).

- A new tab counts like a switch (opening is activating). The agent's tool reveals its file
  even when another window is in use.
- Files of other sessions' tabs (공통), diffs, commits, terminals, canvases, widgets and
  browser tabs: nothing happens.
- The side panel hidden or on 변경 사항 / 히스토리: the selection is still set (the tree is
  state, not view); the panel is never opened or switched.
- Unlike 탐색기에서 보기 (`tree_reveal`) it does not clear Explore's search (clicking a search
  hit must not drop the results) and does not scroll a row that is in view (a click in the
  tree opens the file it already selects: no jump).
- **Another repository or entered root is not switched to.** The explorer's root is
  `Detail::repo`, which is also the repository of 변경 사항, 히스토리, the commit / sync / PR
  footer and the scripts section, and an entered root hides all of those. Switching it because
  a tab was clicked, or because an agent showed a file, would change what the user commits to
  behind their back. The file is revealed as soon as the user picks its root (the root is part
  of what `follow_active` compares). VS Code can switch freely because its explorer shows
  every root at once and its SCM view is separate; here they are one choice.
- A detached window: its shown tab is the tab in use while that window is the one used last, so
  switching tabs there moves the explorer of the app window's selected session the same way; a
  window showing another session's 공통 tab moves nothing.

## `meninx_session`'s `ui`: what the user looks at

Each app sends `ui.report {state}` (`UiState`: the selected session, the tab in use, the
explorer's root and selected entries) when that changed, 400 ms after the change, one report in
flight, again after a reconnect (`ServerApp::report_ui`). Paths, kinds, the cursor and an
"unsaved" flag only: never file content, never a web page's address (reading pages is asked per
site, `docs/browser-control.md`).

The daemon keeps the last report of each app connection in memory (`UiReports`; dropped when
the connection closes) and `meninx_session` adds:

```json
"ui": {
  "reported_at": 1765400000, "reported_secs_ago": 3,
  "active_tab": {"kind": "file", "path": "<full path>", "relative_path": "src/a.rs",
                 "repository": "ide", "line": 12, "column": 3, "unsaved_changes": false},
  "explorer_root": {"name": "ide", "folder": "<worktree>"},
  "explorer_selection": [{"kind": "folder", "path": "<full path>", "relative_path": "src", "repository": "ide"}]
}
```

- `active_tab.kind`: `file`, `diff`, `commit` (`commit`: its hash), `terminal` (`id`: as
  `meninx_terminal_list`), `canvas` (`id`), `widget` (`id`), `browser`; `null`: no tab.
- A remote file has `host`, a file behind a prefix `via` (and `runs_on`); paths are full paths
  as the agent's own tools take them.
- Several windows or clients: the report that arrived last among those showing this session
  (or a session sharing its folder: `shown_session` then names it).
- No app connected, or none showing the session: `"ui": null` with `ui_note`.

## Tests

- `cargo test -p meninx-server --lib open_file`: path rules (prefix roots, remote folders).
- `tests/open_file_e2e.rs`: the tool with a local session (relative to the repository and the
  session folder, absolute, a line; missing, a folder, `..`, outside, no window), an entered
  folder (`wsl -e`; not entered yet, outside it, relative), a 원격(SSH) session's path rules
  without a host; `meninx_session`'s `ui` (two windows, the last report wins, a window that
  left, another session). Opt-in real host (key login, reads `/etc/hostname` only):
  `MENINX_SSH_TEST_HOST=<host> cargo test -p meninx-server --test open_file_e2e real_host --
  --ignored`.
- App script `MENINX_APP_SCRIPT_ONLY=openfile` (`script_open_file.rs`, Korean, screenshots
  `openfile_*`): real tool calls (the bridge's `meninx-server mcp` run in the shell session's
  terminal, no agent CLI): opened at a line and revealed, tab switches, 변경 사항 as the side
  tab, search results kept, errors, `meninx_session`, a detached window, an entered folder
  (skipped where `MENINX_APP_TEST_VIA`, default `wsl -e`, runs no shell).

## Not done

- A file outside the session's roots (see above). Showing the explorer's other roots at once
  (then following could cross roots without changing 변경 사항).
- A setting to turn following off.
- Selection inside the editor (only the cursor is reported).
