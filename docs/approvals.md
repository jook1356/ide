# Approvals

Status: implemented (protocol 18; the wait and ended questions: protocol 20). One approval system for the Meninx-specific things agents (and
later widgets) ask Meninx to do: typing into another session, interrupting it, and next terminals,
browsers, canvases (`docs/agent-features-roadmap.md`). Code: `meninx-core/src/approval.rs`
(grants), server `meninx-server/src/service/approvals.rs` (`UserCtx::approve`, `approval.*`), app
`meninx-app/src/approvals_ui.rs` (the question, the settings list).

## Why Meninx asks, not the agent CLI

- **The executor enforces.** A CLI's own permission prompt is skipped in its auto / bypass
  modes, and an agent (e.g. after a prompt injection) can claim anything. The daemon, which
  carries the action out, checks the user's grant every time.
- **Context.** The CLI shows a tool name and JSON; Meninx shows which session, which terminal,
  which site, and what is going on there.
- **Scope.** "This session may steer that one until Meninx restarts" or "always": the CLI cannot
  remember Meninx's targets, and each provider (Claude, Codex, shell) differs.
- **Callers without a CLI.** Widget pages call `meninx_*` tools too (`docs/widgets.md`).
- **Visibility.** A question inside a background session's terminal goes unnoticed; Meninx's
  dialog is shown over the window wherever the user is.

To avoid asking twice, the CLI pre-allows the bridge's tools where it can (Claude Code:
`permissions.allow: ["mcp__meninx-bridge"]` in the session's `--settings` file). The CLI keeps
asking for its own tools (shell, edits) as before.

## Tiers

| Tier | Examples | Approval |
|---|---|---|
| Read, own session or its family | `meninx_session`, `meninx_list_related_sessions`, `meninx_read_session`, `meninx_sent_messages`, `meninx_terminal_list`, `meninx_terminal_read` | none |
| Act within the family, as before | `meninx_send_to_session` (queued), create / merge / sync children, write access | none |
| Act on another session's running turn, or outside Meninx | `meninx_send_to_session` `steer` / `interrupt`; `meninx_group_sessions` for sessions other than the caller (`session.group`, target = each such session); `meninx_terminal_input` (`terminal.input`, `docs/terminals.md`) | **asked** |
| Use a site in Meninx's browser | `meninx_browser_open` / `read` / `act` / `screenshot` (`browser.act` / `browser.read`, target = the site's origin; an act grant also allows reading): `docs/browser-control.md` | **asked** |
| Write outside the session (another checkout, another branch, another folder) | file edits and shell commands caught by the CLI's tool hook (`docs/write-guard.md`) | **asked**, per folder and kind of write (`folder.write`, action `file` / `git <subcommand>`) |
| Open a folder behind a command prefix in the session's explorer | `meninx_explorer_open_via` (`explorer.via`, target `<host or local> · <prefix>`, action the folder, `docs/via.md`) | **asked** before anything runs through the prefix; refused: the tool fails |
| Change files or run commands through a command prefix on an SSH host | `meninx_remote_write` / `edit` / `exec` with `via` (`remote.via`, target `<host> · <prefix>`, `docs/via.md`) | **asked**; not for a prefix of one of the session's folders (`WorkPath::Ssh.via`: the user entered or approved it), still audited |
| Add the user's own files to the session | `meninx_add_work_targets` with original repositories, folders or SSH folders (`session.targets`, target = the calling session, the detail lists them; worktrees alone are not asked: `docs/work-targets.md`) | **asked** |
| A renderer canvas page calls the tools it lists | `meninx.call` / `meninx.host` of a renderer with `tools` (`renderer.tools`, asked per version of the renderer's files, kept per profile and renderer: `docs/canvas.md` "Renderer tools") | **asked** |

Adding a feature means picking its tier and, for asked ones, a capability name and the target
key.

## Grants

- Key: `(capability, requester session, target)`, e.g. `("session.interrupt", child-1,
  parent)`. A capability is a dotted name (`session.steer`, `session.interrupt`; later
  `terminal.input`, `browser.act`); the target is what it acts on (a session id; later a
  terminal id, a site origin).
- Answers: 거절 (nothing kept, the agent is told), 이번만 (nothing kept), 이 세션 동안 (kept in
  memory until the daemon restarts or either session is deleted), 항상 (kept in
  `<data>/approvals.json`).
- Settings -> 권한 lists every kept grant (requester, what, target, how long) with 취소.
- Deleting a session removes the grants it requested or that target it or its terminals; removing
  a terminal removes the grants on it.

## Asking

- `UserCtx::approve(requester, capability, target, detail)` (async): a kept grant answers at
  once; otherwise the daemon asks the connected apps (`Notify::AgentRequest`, tool
  `meninx.approval`, args `{capability, requester, requester_title, target, target_title,
  detail}`) and waits as long as the user chose (Settings -> 권한 -> 승인 대기 시간: 1, 5
  (default), 15 minutes, 1 hour or no limit; kept as `wait_secs` in `approvals.json`, at least
  30 s). The app answers `once` / `session` / `always`, or an error (refused, closed). No app
  connected: refused at once ("no Meninx window is open"); the last app gone while waiting: refused.
- "No limit" still ends a day less two minutes later (`bridge::MAX_ASK`): the CLIs need a number
  for their `PreToolUse` hook (`hooks::TOOL_HOOK_SECS`, 1 day), and Meninx refuses before the CLI
  gives up on the hook (a hook that times out lets the tool run). A Codex account installed with
  the older 330 s limit shows its integration as outdated until installed again.
- The app shows one question at a time (a modal); questions arriving meanwhile wait in a queue.
  Closing the dialog (거절 or Escape) refuses and shows the next waiting question; a click on the
  backdrop beside it does nothing, so a stray click never answers.
- When a question is over (answered, perhaps in another window; timed out; its app gone) the
  daemon sends `Notify::AgentRequestEnded {request, timed_out}`; the apps drop it from the
  dialog or the queue (a shown question that timed out leaves a toast).
- Approvals belong to a server (`docs/multi-server.md`): the dialog shows over that server's
  screen only, so the user always sees which server and sessions they answer for. While another
  server is shown, the asking server's title bar tab (or the drop-down button's badge) counts its
  questions in red, its server menu row has a 승인 요청 chip, and the shown screen gets a toast
  with 전환 (`shell.rs` `asking_toasts`; it goes when the questions are over or that server is
  shown). A widget's registration counts as a question too.
- Every answer is audited (`approval <capability> <requester> -> <target>: <answer>`; no answer:
  `refused`, `timed out`, `no window` or `window closed`). The agent is told not to retry or
  work around a refusal and to tell the user.

## Protocol (18)

| Request | Payload |
|---|---|
| `approval.list` | -> `Approvals([ApprovalInfo {id, capability, requester, requester_title, target, target_title, always, created}])` |
| `approval.revoke` | `{id}` -> `Unit` |
| `approval.wait` (20) | -> `ApprovalWait(Option<u64>)` (seconds; `None`: no limit) |
| `approval.set_wait` (20) | `{secs}` -> `Unit` |
