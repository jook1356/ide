# Bots

Status: implemented (protocol 27). Model: `meninx-core/src/bot.rs`; server: `bot.create`
(`service.rs::bot_create`, `bot_worker`), bridge tools as below, write guard
(`service/write_guard.rs`); app: the sidebar's 봇 / Bots section (`view.rs::bots_section`,
`family_ui.rs::bot_owner`) and the new-session dialog in bot mode. Tests: `meninx-core`
`bot::tests`, `meninx-server/tests/bridge_e2e.rs` `bots_reach_every_session`.

Like Orca's sidebar **Bots** ("Each bot has a name, a purpose, a memory and automations, and
lives in a folder on one computer"; it hands code changes to workers, "a Claude Code or Codex
session in its own new workspace (a git worktree)", which "show up under the bot in the
sidebar"). In Meninx a bot is an agent session that is not tied to one workspace: it works above
all of them.

## Model

- `SessionMode::Bot` (core and wire), `Session::is_bot()`. No worktree, no repositories, no
  workspace of its own: `Session::root` = `<data>/workspaces/` (absolute, `bots_root`), the
  folder that holds every session's workspace. `is_workspace()` stays false, so attach / detach,
  children (`family-needs-workspace`), the pending marker and root files are all off.
- Its own folder: `<data>/sessions/<id>/home/` (`bot_home`), made at creation, free to write,
  removed with the bot. The guidance tells it to keep notes, memory and reports there.
- Guidance (`bot_guidance`) goes through the provider's instructions mechanism (Claude
  `--append-system-prompt-file`, Codex `developer_instructions`), like original-repo sessions:
  `Caps::mode(Bot)` = `Caps::original_repo`, and `prepare_root` runs only for workspaces. Never
  a `CLAUDE.md` / `AGENTS.md` / skills folder in `workspaces/`: Claude Code would load it for
  every session below it.
- Workers: `Session::bot` / `SessionInfo::bot` = the bot that started the session.

## Rules

- **Reads** anywhere (cwd = every workspace).
- **Writes**: the write guard's free area of a bot is its home and `sessions/<id>/` (plus the
  usual accounts / temp folders), not its root. A file write or git write in a session's
  workspace asks the user per folder and kind of write (`docs/write-guard.md`); a refusal tells
  the bot to ask that session's agent with `meninx_send_to_session` instead.
- **Delete**: only `sessions/<id>/` goes. `remove_session_files` never removes a bot's root
  (`is_workspace()` is false, and an explicit `!is_bot()`); the workspaces and the bot's workers
  stay (workers are ordinary sessions afterwards and go back to the normal list).

## Agent bridge

`meninx_core::family::related`: a bot's related sessions are **every other agent session**; a
worker's include its bot. So the family tools reach everything from a bot without new tools:

| Tool | From a bot |
|---|---|
| `meninx_list_related_sessions` | every session; `relation` = `worker` (started by this bot) or `session`; `folder` = the session's workspace |
| `meninx_read_session`, `meninx_terminal_list` / `_read`, `meninx_wait_session` | any session |
| `meninx_send_to_session` | any session (`steer` / `interrupt` of a busy one still ask the user); a stopped worker is started by the message, like a stopped child |
| `meninx_create_child_session` | a new **top-level workspace session** (not a child): `repos` = names (or ids) of registered repositories (default none: an empty workspace), `agent` / `account` / `profile` as for children; recorded as the bot's worker and started with `prompt` |
| `meninx_merge_child`, `meninx_sync_from_parent` | not for bots (no worktrees) |

From a worker, `meninx_list_related_sessions` shows its bot with `relation` = `bot`.

## App

- Sidebar: a foldable 봇 / Bots block above the session groups (fold key `:bots` in
  `ui.json`'s `folded_groups`) with a + (새 봇 / New bot). Each bot is followed by its workers
  and their children, indented. Bots and their workers are left out of the configuration
  groups and are shown whatever the configuration filter is.
- New bot: the new-session dialog with `NewForm::bot` (title 새 봇; agent, account,
  configuration, name; the repository section is replaced by a note on what a bot can do).
- The row menu, detail area and footer treat a bot like a session without repositories (no
  Changes / Explore repos, no PR actions, no child sessions).

## Not ported from Orca

Bot pictures, job descriptions as a separate field (put it in the first prompt or the
configuration's instructions), automations (Slack, Linear, GitHub, schedules), `@` mentions
of a bot in other chats, and the choice of a computer per bot (a bot runs on the server that
holds the workspaces).
