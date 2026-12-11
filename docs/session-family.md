# Session families (parent / child sessions)

Status: implemented (protocol 14; send modes, sent messages, reading conversations: 18): model and rules (`meninx-core/src/family.rs`), server
(`session.create_child`, `session.merge_child`, `session.sync_parent`), bridge tools, app
(tree, dialog, row menu). Tests: `meninx-core` `family::tests`, `meninx-server/tests/family_e2e.rs`.
Goes beyond Hermes Desk, whose child sessions only share the parent's
folder ("공유 작업 폴더 · 독립 대화"): here a child either shares the parent's workspace or gets
its own worktrees branched from the parent's, and the parent merges them back.

## Model

- A session may have a `parent` (another session). Depth: a root, its children, their
  children (two levels below a root). A child of a grandchild is refused (`family-too-deep`).
- Only workspace sessions have children (`family-needs-workspace`): the parent's worktrees are
  the **integration worktrees** (branch `meninx/<parent>`, base: the repo's base as usual). The
  parent is an ordinary workspace session: repos picked at creation (configuration defaults),
  more attached later in 세션 설정.
- **Separate child** (`shared = false`): its own session folder with one worktree per picked
  repo, **only repos the parent has** (`repo-not-in-parent`); each starts at the parent's
  branch tip and its base is the parent's branch (`meninx/<parent>`, a local branch: status,
  diffs and badges resolve it in the worktree, which shares the repository's refs). Repos
  attached later must also be the parent's; base again the parent's branch.
- **Mixed targets** (protocol 43, `docs/work-targets.md`): every workspace session has children,
  whatever its targets. A separate child branches only the parent's worktree repos and takes its
  original repos and folders as they are; a parent with no target (없음) gives a separate child a
  folder of its own and nothing else.
- **Shared child** (`shared = true`): the parent's folder and worktrees, as they are (no disk
  changes). It cannot attach or detach repos (`shared-child-repos`: change the parent). Its
  provider files are not written into the shared folder (`SessionContext::shared_root`): the
  guidance goes into its instructions instead.
- The child runs the parent's agent (provider, account, configuration) unless the request
  names others (`session.create_child`'s `agent`; checked like `session.create`'s: the provider,
  its account and the configuration must exist). Merging and syncing are git only, so a child
  with another agent merges like any other.

## Rules

- A session with children cannot be deleted (`session-has-children`).
- A parent cannot detach a repo its separate children use (`repo-used-by-children`).
- Deleting a separate child removes its worktrees like any session (with the dialog's choice);
  deleting a shared child never touches the shared folder or worktrees.
- Archiving (보관함) or unarchiving a session does the same to its descendants
  (`SessionStore::set_flags`), so a family moves to and out of the 보관함 whole and keeps its
  tree there. A child archived on its own takes only its own descendants along.

## Integration

- **Merge a child** (parent): per repo of the child, in the parent's worktree,
  `git merge --no-ff meninx/<child>`: always a merge commit ("No squash" below). Result per
  repo: merged, already up to date, conflicts (files; the merge is left in progress for the parent to resolve in its
  Changes panel), failed (e.g. local changes in the way).
- **Sync from the parent** (child): per repo, in the child's worktree, `git merge
  meninx/<parent>`; same results.
- Uncommitted work is never part of either: only commits on the branches.
- Branch badge: a separate child's work is measured against its parents' branches and then the
  root's base, by git's ancestry only: 부모에 머지됨 once its parent's branch contains it, 머지됨
  once the base does, however it was merged (`docs/branch-badge.md`). A shared child shows its
  parent's state (same branch).
- **No squash.** Meninx never squashes a child into its parent (the `squash` option of
  `meninx_merge_child` / `session.merge_child` was removed 2026-12-11). git records only a
  merge commit as a merge: after a squash the child's commits are in no target, so its badge
  stays 커밋 보유, and the next merge or sync of the same child conflicts with its own earlier
  changes (git does not know where the last one was). Little is lost: the parent's branch
  usually reaches the base through a squash-merged PR, one commit there either way. The
  family guidance and the tool's description tell agents not to squash, cherry-pick or copy a
  child's work by hand; one that does still shows 커밋 보유 (git has no record, and Meninx
  does not guess from content).

## Grouping under a new parent

`session.group` / `meninx_group_sessions` (`meninx-core` `family::check_group` / `adopt`, protocol
42): put existing sessions under a **new** parent session. The new parent is made exactly as
`session.create` makes a session (the request carries a `NewSession`: agent, title, 작업 방식
워크트리 / 원본 레포 / 지정 경로 / 원격(SSH), repositories, bases, 기준 브랜치 최신화); an empty
title joins the sessions' titles. The sessions only get it as their `parent`: their folders,
worktrees, branches, bases and conversations stay as they are. Nothing about repositories or
branches is checked or derived from them.

- The sessions must have the **same parent** (`group-parents-differ`), be agent sessions of any
  작업 방식 (not a bot or a login terminal: `group-not-agent`) and not shared children
  (`group-shared-child`: they live in their parent's folder). Duplicates are dropped; none at
  all is `group-no-sessions`. All of this is checked before the new parent is made.
- **None (top-level sessions)**: the new parent is a root. **One parent P**: the new parent
  becomes P's child (only `parent` is set; it is made as asked, not branched from P).
- Depth: the new parent and every session's subtree must stay within two levels below the root
  (`family-too-deep`): a top-level session with grandchildren cannot be grouped.
- Merging and syncing are plain merges of the branches of the same repository
  (`session.merge_child` / `session.sync_parent`), whatever the sessions' and the parent's
  작업 방식; the new parent merges a child whose worktree started elsewhere like any other.
- Guidance files of the sessions, the new parent and the old parent are written again.
- **Exposed**: the app offers only top-level sessions (the middle case is in the server,
  reachable through `session.group`). The bridge tool takes ids or exact titles; it groups the
  calling session at once and asks the user for every other session (`docs/approvals.md`). Its
  new parent is a worktree session of the sessions' registered repositories (default bases, no
  fetch, made before it answers), running the caller's agent unless `agent` / `account` /
  `profile` say otherwise; `prompt` is its first task.

## Agent bridge tools

A bot's related sessions are every other agent session, and a bot's worker also has its bot
(`docs/bots.md`); a bot's `meninx_create_child_session` starts a top-level worker session.

| Tool | Who | What |
|---|---|---|
| `meninx_list_related_sessions` | any | parent, siblings, children: id, title, mode, activity, repos / branches |
| `meninx_create_child_session` | depth allows | `{title?, shared?, repos?, prompt?, agent?, account?, profile?}`: create, start, send the first prompt. `agent`: a provider id or name (default: the caller's); `account`: an account slug or name of it, `default` = the CLI's own login (default: the caller's for the same provider, else that provider's first account); `profile`: a configuration slug or name (default: the caller's) |
| `meninx_group_sessions` | any | `{sessions, title?, prompt?, agent?, account?, profile?}`: top-level sessions (ids or exact titles) under a new worktree parent of their repositories (above); other sessions than the caller are asked |
| `meninx_send_to_session` | related | `{session, message, mode?}`, prefixed with the sender. `queue` (default): at once when the target is idle, else when its turn ends; a target in a `meninx_wait_session` for the sender gets it in that wait's result instead (below). `steer`: typed in now, also during its turn (providers that steer: Claude Code, Codex (a)). `interrupt`: the provider's interrupt keys (Esc), then queued. `steer` / `interrupt` of a busy target ask the user (`docs/approvals.md`); of an idle one they act like `queue`. An agent target that is not running (waiting to be resumed after a server restart, `SessionInfo::resume_on_open`, `docs/agent-providers.md`; its CLI exited by itself; stopped by the user; a bot) is started by the message (`session.wake` audit record, `woken: true` in the result) and gets it queued until its CLI is ready; only a start that fails is an error |
| `meninx_sent_messages` | any | `{action: list / cancel, id?}`: this session's messages still waiting (id, target, text), or drop one |
| `meninx_read_session` | related | `{session, limit?}`: the last N entries (default 30, at most 200) of its stored conversation: user prompts, answers, tool calls and results (shortened). Claude Code: `<config home>/projects/*/<conversation>.jsonl` (subagent and meta records left out); Codex: `<CODEX_HOME>/sessions/**/rollout-*-<thread>.jsonl` (`response_item` records; Codex's own context and reasoning left out; a start placeholder is resolved as a resume does); other CLIs: not supported yet |
| `meninx_wait_session` | related | `{sessions, mode?, timeout?}`: wait until the sessions are done with their turn (below) -> `{done, timed_out, waited_seconds, sessions: [{id, title, state, done, queued_messages}], messages: [{id, from, from_title, at, text}], note?}` |
| `meninx_merge_child` | parent | `{child}` -> per repo result |
| `meninx_sync_from_parent` | separate child | per repo result |

Related = parent, children and siblings. Messages go through the target's terminal (its
provider's prompt input), never through tests (no prompts to real CLIs).

### Waiting (`meninx_wait_session`, `service/wait.rs`)

Herdr's `agent wait --until`, for a parent that gave its children work: one tool call instead
of polling `meninx_list_related_sessions`. Daemon-answered, async (not one of the blocking
family tools); checks every 0.5 s.

- **States**: `working`; `prompt_pending` (a queued message, or a first prompt on the CLI's
  command line it has not started on: `BridgeState::expect_turn`, cleared when the session
  reports working, forgotten after 120 s); `starting` (running, nothing reported yet);
  `handing_off` (`docs/session-handoff.md`); done: `idle`, `needs_input` (a permission or a
  question for the user: it wins over queued messages, which wait for it too), `not_running`,
  `unreadable` (no hooks reported and no screen rules: its activity is never known).
- **Settle**: `idle` / `needs_input` count only after they held for 2 s (a turn can look idle
  between steps); `not_running` / `unreadable` count at once.
- `mode`: `all` (default) or `any`. `timeout`: seconds, default 600, 1-1800. The caller's CLI
  may end tool calls sooner (`AgentProvider::mcp_call_limit`: Codex's `tool_timeout_sec`,
  60 s by default (d)): the wait then ends 5 s before that, with a `note` to call again.
- Ids are taken once; every one must be related (else an error, nothing waited).
- **Reports come in the result** (`messages`): a message a waited-for session sent the caller
  (`meninx_send_to_session`, queued because the caller was in its turn, also one queued
  before the wait began) ends the wait at once (`done` says whether the sessions are done
  too; `timed_out` false) and is taken out of the caller's queue (`BridgeState::take_from`),
  so it reaches the agent once, as a tool result, never typed in again. `text` is the message
  without the `[Meninx] Message from session ...` header. Messages of other senders stay
  queued. Why: a CLI keeps a turn with a running call working (Claude Code moves a long call
  to the background and counts it as background work), so a queued report was typed in only
  after the wait ended; the agent first reported from the wait (reading the child with
  `meninx_read_session`, Claude Code only), then got the same report again, late, one step
  behind when it had started the next wait. A tool result is the one channel every agent CLI
  takes the same way (a Codex wait that ends at 55 s too).
- The bridge runs its calls side by side (`bridge.rs::serve_mcp`, one task per MCP message;
  `AgentLink` pairs the daemon's answers with their requests by id), so a long wait never
  holds back the next tool call. Why: Claude Code moves a call that runs over two minutes to
  the background and the agent calls on; while the bridge ran one call at a time, those
  calls queued behind the wait for up to its whole time limit (seen 2026-12-09: two
  `meninx_canvas` calls answered only when a 1500 s wait timed out, 8 and 5 minutes late).
  The wait runs on in the background and its result still reaches the agent.
  `notifications/cancelled` (the user stopped the agent's turn) drops its call; the bridge
  then sends `agent.cancel_call` (`Request::AgentCancelCall` with the call's request id, not
  waited for) and the daemon aborts that wait (`conn.rs::serve_agent`): a wait nobody waits
  on must not take a report. The daemon also aborts the running waits when the bridge
  disconnects. Other calls run on until they end by themselves. Messages are taken with no
  await before the answer, so an aborted wait has taken none; left: a cancel that crosses
  the answer on the way loses that answer's messages.
- Older bridges (no `AgentHello::concurrent`) run one call at a time: for them the daemon
  still aborts a running wait at the bridge's next call (bridges older than `agent.cancel`)
  and at `agent.cancel` (`Request::AgentCancel`, every wait of the connection).

## App

- Session list: children under their parent (indented per level, the parent folds them with a
  count), as Desk's tree, in a 세션 block that folds like the bots' (shown when empty too).
- Profiles in the list (`view.rs` `sidebar_groups` / `row_note`): a family's members may use
  different profiles, so the list is not split into profile blocks (unlike Desk): under 전체
  it is one tree of every family. The profile shows as faint text at the end of a row's
  second line ("· work") on a root, and on a child only when its parent uses another one.
  One picked profile lists its sessions and, dimmed, their parents of other profiles (the
  tree stays whole; their profile shows). The 프로필 sort criterion orders families by
  their root's profile (the profiles page's order; a deleted one last), members by the
  other criteria.
- Row menu: 하위 세션 만들기 (title; agent, account and profile, the parent's at first, as in
  the new-session dialog; 분리 / 공유; the parent's repos for 분리). The parent's agent is sent
  as no `agent`.
- 부모 세션으로 묶기: the list's edit mode (… menu, the checked top-level sessions; not the row menu: grouping is picking several) opens the new-session dialog (`NewForm::group`, `family_ui::GroupPart`) titled 새 부모 세션으로 묶기: the top-level sessions to group (checkboxes, each with its 작업 방식; search and chips from many sessions), then the new parent's fields as for any new session (agent, account and profile: the first session's at first; title; 워크스페이스: 워크트리 / 원본 레포 / 지정 경로 / 원격(SSH) with the profile's defaults).
- Errors above appear as the usual banner.
- **The detail area is per folder**: the sessions of one folder (a parent and its shared
  children) share one detail area — open items (files, diffs, commits), browser tabs, the web
  page and the side panel (tab, repo, filters, scripts). The app keeps it in the folder owner's
  state (`ServerApp::workspace_owner`: up the parents while `shared`; `detail()` / `detail_mut()` /
  `persist_detail` / the views use it). Terminals stay each session's: the terminal lists show
  the selected session's (`ServerApp::term_live`), another session's terminal that is the folder's
  active item is not shown (the page instead), terminal ids name their session
  (`<session>:t<n>`) for lookups. Separate children have their own folder, so their own detail
  area. 공통 tabs stay global.

## Protocol (14)

| Request | Payload |
|---|---|
| `session.create_child` | `{parent, shared, repos, title, start, cols, rows}` -> `SessionCreated` |
| `session.group` | `{sessions, session: NewSession}` -> `SessionCreated` (the new parent; protocol 42) |
| `session.merge_child` | `{id (child)}` -> `Merges([{repo, name, result}])` (`squash` is still sent as `false` for older servers and ignored) |
| `session.sync_parent` | `{id (child)}` -> `Merges` |

`SessionInfo.parent` / `.shared`; `MergeResult` = `Merged` / `UpToDate` / `Conflicts{files}` /
`Failed{error}`. Messages queued by `meninx_send_to_session` (and a child's first prompt) are typed
in with `session.send_prompt`'s input rules when the target is not working, not waiting for the
user and its TUI is at its input (retried every screen tick, 0.7 s, after the screen was read).
A child's first prompt goes on its command line instead when its provider takes one there
(`AgentProvider::first_prompt_args`: Claude Code and Codex, `-- "<prompt>"`, appended last;
audit `session.first_prompt_arg`): the CLI submits it itself after its start dialogs, so no
timing is involved (Orca does the same). It is typed in as below when the provider takes none,
the CLI runs through `cmd.exe` (a batch file: newlines and `& | < >` are unsafe there), or the
cleaned prompt is longer than 12 000 characters (`MAX_ARG_PROMPT`). Later starts (resume)
never pass it again.
"At its input", for providers with screen rules: an explicit `idle` rule wins and no
auto-answer dialog shows (`ScreenManifest::at_input`), for 1.5 s, and none of its dialogs was
auto-answered within 1.5 s. Bracketed paste alone is not enough: Claude Code turns it on while
its start dialogs (folder trust, one "Adding a new directory" per repository) still show, and a
dialog took the typed prompt (seen 2026-11-24: two of four children stayed idle). A message for
a session that is not running stays queued (it is typed in after its next start) instead of
being dropped; `meninx_list_related_sessions` shows each session's `queued_messages`.
`meninx_send_to_session` to any stopped agent session (a bot, the parent, a sibling, a child)
starts it (resuming its conversation), like a session waiting to be resumed after a server
restart. The bridge instructions tell agents to use it and not their CLI's own messaging
between sessions (Claude Code's `SendMessage`): that reaches only running CLIs, so a stopped
bot looked unreachable (seen 2026-12-07).

## Write lease of a shared folder

A folder shared by a parent and its shared children has one writer at a time (the folder's
owner, i.e. the parent, by default; `SessionInfo.writer`, ✎ in the list).

- Enforced by hooks: a `PreToolUse` file edit (`AgentHookEvent::PreEdit`) by a member that does
  not hold the access, of a path inside the folder (or without a path), is refused with a reason
  that names the holder and the ways out. Edits outside the folder and separate children are not
  guarded. Shell commands are not guarded (hooks cannot tell what a command writes); the
  guidance asks members not to write through the shell without the access.
- `meninx_request_write_access`: granted at once when the holder is not working (not Working /
  NeedsInput, or not running), else refused; `meninx_release_write_access`: back to the owner. A
  deleted holder hands it back too. In memory: a daemon restart gives it back to the owners.
- Codex: its hooks are not registered yet (`docs/agent-bridge.md`), so its edits are not refused;
  it gets the same guidance.

## Handoff

A parent (or any agent session) can hand its conversation off to a new one without
changing the family: `docs/session-handoff.md`.
