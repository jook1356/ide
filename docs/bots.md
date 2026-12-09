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
  `allow`), `signals` (what wakes it, "Signals" below) and `session` (the bot session once started; filled in by the server, ignored on update). Stored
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

## Signals

Status: implemented (protocol 31). What happens in other sessions, told to a bot so it wakes up
by itself: the bot does not have to poll `meninx_wait_session`, and it hears of sessions it did
not start. Model: `meninx-core/src/signal.rs` (unit-tested); server:
`meninx-server/src/service/signals.rs` (`UserCtx::signal_tick`, on the screen watch's tick);
test: `bridge_e2e.rs` `signals_wake_a_bot`.

- Settings: `BotSettings::signals` (`BotSignals`; wire `BotInfo::signals`, `BotSignalsInfo`),
  the profile page's 자동화 section. Nothing is on by default.

  | Setting | The bot is told when |
  |---|---|
  | `answer_done` | a watched session's turn ended (working, or waiting for the user, to idle) |
  | `needs_input` | a watched session waits for the user: its CLI's permission prompt or question (which of the two when its hook said, `BridgeState::needs`), or a question of Meninx itself about what its agent wants to do (`docs/approvals.md`: the capability and its target) |
  | `exited` | a watched session's process ended by itself (not a stop by the user or Meninx) |
  | `pr` | a pull request of a watched session (per repo, named `#12 in <repo>`) was opened (with its URL), merged, closed without a merge, started to conflict with its base, was approved, got a change request or new comments, or the checks of its head commit are all done: passed, or failed with the failed checks' names |
  | `git` | a watched session's commits were pushed (nothing left to push), all its work landed on a target (its parent session's branch, the local base branch, the remote's base branch: the branch badge's `landed`), or a merge in its worktree (`meninx_merge_child`, `meninx_sync_from_parent`, the app's merge) stopped at conflicts (the folder and the files) |
  | `terminals` | a terminal of a watched session (`docs/terminals.md`) that ran ended by itself, with its exit code: a dev server that died, a long command that is done (not one the user closed) |
  | `lifecycle` | a watched session was created or deleted, or its worktrees made in the background are done (with the repositories that failed) |
  | `stuck_minutes` | a watched session has been in one turn for this long (0: never; told once per turn) |
  | `all_sessions` | (scope) watch every agent session; off: only the bot's workers and the sessions below them |
  | `every_minutes` | (schedule) this much time passed since the last scheduled wake-up (0: never; at most a week) |
  | `daily_at` | (schedule) this minute of the day came, every day. Kept in UTC (the server may run on another computer with another clock zone); the app shows and picks it in the PC's time, on the hour. A zone that changes its offset (summer time) moves the shown hour with it. A time that comes while the bot is in a turn is told after it; one that comes while the bot does not run is skipped |

- Where the events come from: nothing new is measured. A session's turn is its
  `meninx_wait_session` state (`wait.rs` `classify`, with the same 2 s `SETTLE` before an end
  counts; a starting CLI's first input is no answer), its process state is the terminal host's
  (`Exited`), its pull requests are what the branch badges read from GitHub for each repo
  (`docs/branch-badge.md`; `BranchBadges::prs`: the `PrStatus` of each listed repo, which now
  also carries GitHub's `updated_at` and the comment counts). The watch keeps each session's
  turn (`Watch::seen`) and each repo's pull request (`Watch::prs`) as last seen;
  `signal::turn_event` and `signal::pr_events` name what changed.
- Reviews and checks: the badge's read does not have them (a conditional `GET` of the pull
  request, no reviews). When an open pull request changed (a new one, a push, GitHub's
  `updated_at`), the watch reads them once in the background 10 s later
  (`signal_pr_read`: `pr::gate` for the checks, `pr::status` for the latest review per
  reviewer), and again every minute while checks run, for at most two hours after the last
  change (a check that ends does not change the pull request itself, so nothing else would
  say so). `signal::fact_events` tells an approval or a change request once and a head
  commit's check result once. A pull request that was already open at the first look is read
  once without telling anything, so only what changes afterwards is news. A
  session seen for the first time (a server start, the first signal turned on) says nothing.
  What the tick cannot see is reported by the code that does it (`UserCtx::signal_push`, told
  on the next tick): `approve_action` when it asks the user, `prepare_worktrees` when a
  session's worktrees are done, `merges` when a merge stops at conflicts. Pushed and landed
  commits are the branch badge's `ahead` and `landed` against the last look (`Watch::git`),
  ended terminals the user terminals' process state (`Watch::terms`). Created and deleted sessions are the difference to the last
  tick's list (`Watch::known`); how long a turn lasts is counted from when the tick first saw
  it (`Watch::busy`; a prompt that waits to be typed and a handoff count as the turn).
- Delivery: one message typed into the bot like any queued message (`BridgeState::enqueue`
  with no sender, `deliver_pending`), starting with `[Meninx] Signals`, one line per event with
  the session's title and id; the bot reads the rest itself (`meninx_read_session`). Only when
  the bot runs, is not in a turn (working or waiting for the user), has no message queued and
  is not being handed off. Until then the events wait in its inbox (`Inbox`, at most 50).
- Fewer wake-ups (each one is a paid turn):
  - Of one session's turn only the newest event is kept, and the same pull request event once.
  - What no longer holds when the message is written is left out: a finished turn of a
    session that works again (it signals when that turn ends), a wait for the user that is
    over, a question of Meninx that was answered or timed out.
  - A bot never gets signals about a bot (itself included), so two bots cannot keep each
    other busy. A worker the bot gave work still signals its end: that is the point.
  - A bot that is not running gets nothing and nothing is kept for it; its schedule counts
    from its start.
  - While no bot profile has a signal on, no session is looked at.
- The guidance of a bot with signals says what these messages are (from Meninx, not the user;
  nothing to do: one short line). It is part of the instructions, so a bot that already runs
  reads it from its next start; the signals themselves apply at once.
- Audit: `bot.signal <bot> signals=<n>`.
- Limits: `needs_input` says permission or question only when the CLI's hook did (a screen
  alone shows a dialog, not its kind; Claude Code's hook comes a few seconds after it); the
  branch badges are refreshed only while an app is
  connected, so pull request signals wait for one, and an open pull request is asked about
  every two minutes, so they come up to that much later; comments are counted, not read
  (the bot reads them with `gh`), and the session's own comments count too; a session whose CLI Meninx cannot read
  (no hooks, no screen rules) signals only `exited`.
- Not built on purpose: a bot answering Meninx's questions for the user. The approval system
  exists because an agent can be made to claim anything (`docs/approvals.md`, "Why Meninx
  asks"); a bot is an agent too, so its "yes" would be a way around the user. A bot tells the
  user (`meninx_show_message`) or the asking session what to do instead.
- Limits of `git` and `terminals`: pushed and landed commits come from the branch badge, so
  they too wait for a connected app and its refresh; a terminal that ends between two looks
  after it was reopened is not told.
- Later (not built): signals from outside (the "Not ported" list below); a CLI's usage limit,
  expired login or context compaction (Meninx has no reliable reading of these: the hooks do
  not report them and a screen text match would guess); a command's end inside a shell that
  keeps running (only the terminal's own process is known).

## Hook

A bot profile can have a signal hook: a command of the user's own, in any language, that
decides which signals the bot is told and in which words (`meninx_core::signal_hook`,
`service/signal_hook.rs`). Meninx offers only the format below; what the command does with
it (files, the network, a database) is its own business. Without a hook the bot is told
every signal its profile asks for, as before.

- Settings (`profile.json` `bot.hook`; `BotInfo.hook`, protocol 32): `command`, a command line
  the system's shell runs (`cmd /D /S /C` on Windows, `sh -c` elsewhere) in the profile's
  `hooks/` folder, e.g. `python on_signal.py` or `node hook.js`; `tick`: run it every minute
  as well, with no events, for schedules of its own (which weekday, which hour).
- Files: `bot.hook_import {configuration, path}` (protocol 34; the profile page's **파일 선택**)
  copies a text file of the server (at most 256 KiB) into the profile's `hooks/` folder under
  its own name, replacing one of that name, as a change of the profile (`Add hook file …` in
  its history). A profile without a command gets one that runs the file by its extension
  (`meninx_proto::agents::suggested_hook_command`: `python x.py`, `node x.js`, `sh x.sh`, …, else the file
  itself). Adding a file allows nothing: the hook waits for 승인 as after every change. The
  folder's files are `BotHookInfo.files`.
- The signals' checkboxes still say what is watched (a profile without `pr` asks GitHub
  nothing); the hook decides about what they let through. The interval and the daily time
  wake the bot without the hook.
- Runs: on the signal watch's tick the events for a bot with a hook wait for it
  (`BotBox::hook_queue`) instead of going to the bot's inbox. One run at a time per bot takes
  all that wait, in a thread of its own; while it runs, new events wait for the next run. It
  has 10 seconds; then it is stopped (on Windows with what it started).
- Input, one JSON object on standard input (UTF-8):

  ```json
  {
    "version": 1,
    "time": 1765432100,
    "tick": false,
    "bot": {"session": "0mx…", "title": "Watcher", "profile": "watcher"},
    "sessions": [
      {"id": "0my…", "title": "API", "parent": null, "worker": true, "state": "idle",
       "folder": "…", "repos": [{"name": "api", "path": "…", "branch": "meninx/0my…", "base": "main"}]}
    ],
    "events": [
      {"index": 0, "type": "checks_failed", "session": "0my…", "title": "API",
       "subject": "#12 in api", "detail": "test, lint", "code": null, "minutes": null,
       "target": null, "text": "session \"API\" (0my…) has failed checks on pull request #12 in api: test, lint"}
    ]
  }
  ```

  `sessions`: the sessions the bot may hear of (its scope), `state` as the watch last saw
  their turn (`busy`, `idle`, `needs_input`, `exited`, `off`, `unknown`). `events[].type`:
  `answer_done`, `needs_input`, `exited`, `approval_asked`, `pr_opened`, `pr_merged`,
  `pr_closed`, `pr_conflict`, `pr_approved`, `pr_changes_requested`, `pr_comments`,
  `checks_passed`, `checks_failed`, `created`, `deleted`, `prepared`, `stuck`, `pushed`,
  `landed`, `merge_conflicts`, `terminal_exited` (`Event::name`). `code`: the exit code of
  `exited` and `terminal_exited`; `minutes`: of `stuck`; `target`: of `landed` (`parent`,
  `local_base`, `base`); `text`: what the bot is told when the hook words nothing. New fields
  may be added; `version` changes only when one is removed or means something else.
- Output, one JSON object on standard output (UTF-8), exit code 0:

  ```json
  {"deliver": [0, {"event": 2, "text": "API's checks failed: look at lint first"}, "a line of my own"]}
  ```

  A number or `{"event": n}` tells that event in Meninx's words, with `text` in the hook's; a
  string or `{"text": …}` alone adds a line about no event. `"deliver": true` (or `"all"`)
  tells every event; no output, or no `deliver`, tells nothing. Texts: at most 4000
  characters, control characters removed (they would be key presses in the bot's terminal);
  at most 20 lines of its own per run. The lines still go through the bot's inbox: they wait
  while the bot is in a turn, and an event that no longer holds then is dropped as always.
- Environment: `MENINX_HOOK_STATE` (a folder for the hook's own files, `hook-state/<slug>`
  beside the profiles: counters, logs, what it has seen), `MENINX_BOT_SESSION`,
  `MENINX_PROFILE`, the profile's secrets (as its sessions get them: a webhook URL, a token),
  the login shell's `PATH`, and for Python `PYTHONUTF8=1`, `PYTHONIOENCODING=utf-8` and
  `PYTHONDONTWRITEBYTECODE=1`.
- Failing open: a hook that exits with another code (its last error lines are kept), takes
  too long, writes something that is no such JSON, or is not allowed (below) decides
  nothing, and the bot is told every event of that run in Meninx's words. A broken hook
  shows as too many wake-ups and as an error on the profile page (`BotHookInfo.error`,
  `ran_at`; `ConfigurationsChanged` when it changes), never as silence.
- **Allowed by the user.** A hook runs outside every agent's permissions and approvals, and
  an agent can write a profile's files (`meninx_profile_edit` takes `hooks/<file>`, so a bot
  can be asked to write its own hook). So it runs only as the user allowed it: the command
  and the SHA-256 of every file of the `hooks/` folder (hidden ones too) are compared with
  `hook-trust.json` before every run. Any difference (also: never allowed) and it is not run;
  the profile page shows 승인 필요 with what differs (`BotHookInfo.command_changed`,
  `changes`: changed, added, removed files) and **승인** sends `bot.hook_trust
  {configuration, token}`. `token` is a hash of what the page showed; when the hook is
  something else by then, nothing is allowed (`hook-changed`) and the page shows the new
  state. `hook-trust.json` is beside the profiles, not in a profile's folder, so editing a
  profile cannot allow anything; restoring an older version of a profile needs a new
  approval unless the hook's files are the allowed ones again.
- What the approval covers: the `hooks/` folder (at most 500 files, 16 MiB, 8 levels: data
  belongs in `MENINX_HOOK_STATE`, and a file the hook writes into its own folder ends its
  approval) and the command line. Not what the command loads from elsewhere: the
  interpreter, installed packages, a module path outside the folder. An agent runs as the
  same OS user as the server, so this is the same protection as Meninx's other approvals:
  it closes the quiet way (code that runs later, outside the agent's turn and its CLI's
  permission questions), not an agent that already writes any file unasked.
- An example (`hooks/on_signal.py`, command `python on_signal.py`): only the API session's
  finished turns, failed checks in the hook's own words, and a line every weekday at 09:00
  (with `tick` on).

  ```python
  import json, os, sys, time

  data = json.load(sys.stdin)
  out = []
  for e in data["events"]:
      if e["type"] == "answer_done" and "API" in e["title"]:
          out.append(e["index"])
      elif e["type"] == "checks_failed":
          out.append({"event": e["index"], "text": f'{e["subject"]} failed {e["detail"]}: find the cause first'})
  if data["tick"]:
      now = time.localtime(data["time"])
      seen = os.path.join(os.environ["MENINX_HOOK_STATE"], "morning")
      today = time.strftime("%Y-%m-%d", now)
      if now.tm_wday < 5 and now.tm_hour == 9 and not (os.path.exists(seen) and open(seen).read() == today):
          open(seen, "w").write(today)
          out.append("Good morning: summarize what every session did yesterday")
  json.dump({"deliver": out}, sys.stdout)
  ```
- Where it runs: on the server's computer (a remote server: there), so the interpreter must
  be installed there. `dir` in `BotHookInfo` is the folder on that computer.
- Limits: a hook is started once per batch, so it costs a process start (tens to hundreds
  of milliseconds, in the background); what a stopped hook started may live on outside
  Windows; a `tick` comes at most once a minute and not while a run is going.

## App

- 프로필 추가: the dialog asks only for the kind (일반 with the profile icon, 봇 with the robot icon) and the name; the new profile
  opens on the profiles page.
- Bot profile page: the title row has the face, a 봇 badge, the state (시작 전 / 실행 중 / 멈춤)
  and **▶ 봇 시작** (then **대화 열기 →**, which opens the bot's session); before the first start a
  banner says what to do. Sections 봇 (face, name), 하는 일 (the
  profile's instructions), 실행 (agent, account, autostart), 권한 (읽기만 / 매번 물어보기 / 묻지 않고
  허용), 자동화 (깨우는 조건: a list of the triggers that are on, each with ✕ to remove it, and a
  **+ 조건 추가** menu of the others: the seven signals, 세션이 한 턴에 오래 머물 때 (added at 30
  minutes; 10 and 30 minutes, 1 and 2 hours), 주기적으로 깨우기 (added at every hour; 15 and 30
  minutes, 1, 3, 6, 12 and 24 hours), 매일 이 시각에 깨우기 (added at 09:00 of this PC; each hour of
  the day); with no trigger on it says the bot only moves when talked to; 대상 세션 (내 워커만 /
  모든 세션) shows only while a session trigger is on (`bot_profile_ui::Trigger`). Then 훅 with a
  (?) button that opens 훅 입출력 안내 (`Modal::HookHelp`, `bot_profile_ui::hook_help_card`: when it
  runs, the output cases, the input, failing, the environment and a Python example, from "Hook"
  above; keep the two in step): without
  a command a row 훅이 없어요 with **파일 선택** (the folder picker with `PickPurpose::HookFile`:
  `browse.pick_list` with `files: ["*"]` lists a folder's files after its folders, and a file is
  what is picked: double-click, Enter or 이 파일 선택); the picked file is copied into the hooks
  folder and the page's command becomes the one that runs it (`suggested_hook_command`, saved with
  저장). With a command: the command, **다른 파일** (the picker again), ✎ 명령 직접 고치기 (a field
  for arguments, 완료 closes it) and ✕ 훅 빼기 (empties the command); then the folder's files, 1분마다
  실행하기 and, for the saved command, the hooks folder on the server and how the hook does:
  승인됨, or 승인이 필요해요 with the command and the files that differ and **승인**, or the last
  run's error; "Signals" and "Hook" above), then the ordinary 스킬 / MCP / 비밀값 / 변경 이력 (no 기본 / 기본 레포).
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

Automations from outside (Slack, Linear, GitHub; Meninx's own signals and a plain interval are
in "Signals"), `@` mentions of a bot in other chats, and the
choice of a computer per bot (a bot runs on the server that holds the workspaces).
