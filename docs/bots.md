# Bots

Status: implemented (protocol 28). Model: `meninx-core/src/bot.rs` (`BotSettings`, `create_bot`,
`bot_guidance`) and `configuration.rs` (`Configuration::bot`); server: `configuration.create
{bot}`, `bot.start` (`service.rs::bot_start`, `bot_worker`, `autostart_bots`), bridge tools as
below, write guard (`service/write_guard.rs`); app: `bot_profile_ui.rs` (profile page parts,
add dialog kind), the sidebar's 봇 / Bots section (`view.rs::bots_section`,
`family_ui.rs::bot_owner`). Tests: `meninx-core` `bot::tests`, `configuration::tests::bot_profiles`,
`meninx-server/tests/bridge_e2e.rs` `bots_reach_every_session`.

Like Orca's sidebar **Bots** ("Each bot has a name, a purpose, a memory and automations, and
lives in a folder on one computer"; it hands code changes to workers, "a Claude Code or Codex
session in its own new workspace (a git worktree)", which "show up under the bot in the
sidebar"). In Meninx a bot is an agent session that is not tied to one workspace: it works above
all of them.

## Bot profiles

A bot is set up as a **profile of the kind 봇** (one bot profile = one bot):

- `configuration.create {name, bot: true}` makes it with defaults the server picks: a face from
  the name (`default_avatar`, `default_color`), the first usable agent with its CLI's own login,
  writes asked (`Ask`), no autostart. The kind never changes
  afterwards (`ConfigurationStore::update` keeps it).
- `ConfigurationInfo::bot` (`BotInfo`): `avatar` (a Tabler icon name of `AVATARS`), `color` (one
  of `AVATAR_COLORS`), `provider` / `account`, `autostart`, `write_policy` (`read_only` / `ask` /
  `allow`) and `session` (the bot session once started; filled in by the server, ignored on update). Stored
  in the profile's `profile.json`.
- What the bot does (Orca's "Who it is and what it does") is the profile's **instructions**:
  no separate field. A `purpose` of protocol 27 is moved to the front of the instructions when
  the profile loads; an emoji face of that version becomes an icon from the name (`fill_face`).
- No worker defaults (Orca has none either): the bot picks repositories, agent and profile per
  task when it starts a worker.
- Everything else of the profile (instructions, skills, MCP servers, secrets, memory, history)
  applies to the bot like to any session. Lasting memory goes in the profile's `memory/*.md`
  (`meninx_profile_edit`); `sessions/<id>/home` is scratch space.
- Bot profiles are not offered for sessions (new-session and new-child dialogs, the sidebar's
  configuration filter); the last *ordinary* profile cannot be deleted, bot profiles can.
- `bot.start {configuration, cols, rows}`: the first time it creates the bot session (titled
  with the profile name) and starts it; afterwards it starts it again when it is not running,
  with the profile's current agent and account (a changed agent or account starts a new
  conversation). Returns `SessionCreated` either way. Renaming the profile renames the bot.
- `autostart`: the server starts the bot when it starts (after resuming preparing sessions).
- Deleting the profile deletes its bot session (not its workers, which become ordinary
  sessions).

## Model

- `SessionMode::Bot` (core and wire), `Session::is_bot()`. No worktree, no repositories, no
  workspace of its own: `Session::root` = `<data>/workspaces/` (absolute, `bots_root`), the
  folder that holds every session's workspace. `is_workspace()` stays false, so attach / detach,
  children (`family-needs-workspace`), the pending marker and root files are all off.
- Its own folder: `<data>/sessions/<id>/home/` (`bot_home`), made at creation, free to write,
  removed with the bot.
- Guidance (`bot_guidance`; the profile's instructions follow as for any session) goes through the
  provider's instructions mechanism (Claude `--append-system-prompt-file`, Codex
  `developer_instructions`), like original-repo sessions: `Caps::mode(Bot)` =
  `Caps::original_repo`, and `prepare_root` runs only for workspaces. Never a `CLAUDE.md` /
  `AGENTS.md` / skills folder in `workspaces/`: Claude Code would load it for every session
  below it.
- Workers: `Session::bot` / `SessionInfo::bot` = the bot that started the session.

## Rules

- **Reads** anywhere (cwd = every workspace).
- **Writes**: the write guard's free area of a bot is its home and `sessions/<id>/` (plus the
  usual accounts / temp folders), not its root. Elsewhere, per the profile's `write_policy`:
  `ask` (default) asks the user per folder and kind of write (`docs/write-guard.md`), `read_only`
  refuses without asking, `allow` frees the whole root. A refusal tells the bot to ask that
  session's agent with `meninx_send_to_session` instead.
- **Delete**: only `sessions/<id>/` goes. `remove_session_files` never removes a bot's root
  (`is_workspace()` is false, and an explicit `!is_bot()`); the workspaces and the bot's workers
  stay.

## Agent bridge

`meninx_core::family::related`: a bot's related sessions are **every other agent session**;
every session's include **every bot**, so any session (not only a worker) can answer a bot with
`meninx_send_to_session`. So the family tools reach everything from a bot without new tools:

| Tool | From a bot |
|---|---|
| `meninx_list_related_sessions` | every session; `relation` = `worker` (started by this bot) or `session`; `folder` = the session's workspace |
| `meninx_read_session`, `meninx_terminal_list` / `_read`, `meninx_wait_session` | any session |
| `meninx_send_to_session` | any session (`steer` / `interrupt` of a busy one still ask the user); a stopped worker is started by the message, like a stopped child |
| `meninx_create_child_session` | a new **top-level workspace session** (not a child): `repos` = names (or ids) of registered repositories (default none: an empty workspace), `agent` / `account` / `profile` as for children (defaults: the bot's agent and account, the first ordinary profile; never a bot profile); recorded as the bot's worker and started with `prompt` |
| `meninx_merge_child`, `meninx_sync_from_parent` | not for bots (no worktrees) |

From any session, `meninx_list_related_sessions` shows the bots with `relation` = `bot`, and
`meninx_send_to_session` / `meninx_read_session` reach them (a session a bot messaged can report
back without the user relaying it).

## App

- 프로필 추가: the dialog asks only for the kind (일반 with the profile icon, 봇 with the robot icon) and the name; the new profile
  opens on the profiles page.
- Bot profile page: the title row has the face, a 봇 badge, the state (시작 전 / 실행 중 / 멈춤)
  and **▶ 봇 시작** (then **대화 열기 →**, which opens the bot's session); before the first start a
  banner says what to do. Sections 봇 (face, name), 하는 일 (the
  profile's instructions), 실행 (agent, account, autostart), 권한 (읽기만 / 매번 물어보기 / 묻지 않고
  허용), 자동화 (a later step), then the ordinary 스킬 / MCP / 비밀값 / 변경 이력 (no 기본 / 기본 레포).
  Edits wait for 저장 like the rest of the profile.
- The face: the icon in its colour on a tint of it (`bot_profile_ui::face`). "변경" opens a popup
  under it with a search box (Tabler names and Korean words, `icons::AVATARS`), the 32 icons and
  the 8 colours; picking an icon closes it.
- The profile list shows ordinary profiles, then the bot profiles under 봇, with their faces.
- Sidebar: a foldable 봇 / Bots block above the session groups (fold key `:bots` in the
  server's `servers/<id>/ui.json` `folded_groups`, `docs/multi-server.md`; sorted by the app's
  `session_sort`) listing the started bots (face and row; the row's right-click menu has 봇 설정, which opens the profile, in place of 세션 설정); no
  ＋ there: bots are made on the profiles page. Each bot is followed by its workers and their children,
  indented. A worker shows its profile at the end of its second line (a child of
  a worker only when it differs from its parent's). Bots and their workers are left out of the configuration groups and are shown
  whatever the configuration filter is.
- The row menu, detail area and footer treat a bot like a session without repositories (no
  Changes / Explore repos, no PR actions, no child sessions).

## Not ported from Orca

Automations (Slack, Linear, GitHub, schedules), `@` mentions of a bot in other chats, and the
choice of a computer per bot (a bot runs on the server that holds the workspaces).
