# Agent bridge

Status: foundation (protocol 13). Sessions' agents reach Meninx through an MCP server (two
tools prove both paths, daemon-answered and app-answered); what they are doing comes from CLI
hooks (Claude Code) and from reading their terminal screen (Claude Code, Codex). Features built on it (child / parent sessions, the shared
workspace's write lease, task queue, terminals, browser) come next; widgets (Desk's mods) are in `docs/widgets.md`, canvases in `docs/canvas.md`, profile edits (`meninx_profile_get` / `meninx_profile_edit`) and secrets (`meninx_profile_secret`) in `docs/profile-editing.md`.
Marks as in `agent-providers.md`: (v) verified, (d) docs, (a) assumption.

## Why

Hermes Desk injects a Python plugin into Hermes (`resources/hermes-plugin/hermes-desk-guard`):
tools (`create_child_session`, `send_to_session`, `run_task`, `browser_act`, `desk_tab`,
`desk_mod`, ...) that reach Desk through a file mailbox signed with an HMAC key, hooks that guard
writes, plus `HERMES.md` instructions. Claude Code and Codex have no plugin API like Hermes', but
both run MCP servers and take instructions: the bridge is an MCP server every session gets.

## Pieces

```
agent CLI (claude / codex, in the session's PTY)
  └─ runs `meninx-server mcp`            stdio MCP server (bridge.rs::run_mcp_stdio)
        └─ local socket, Hello.agent  agent connection: one session, agent.* only
              └─ daemon (UserCtx)     answers itself (meninx_session)
                    └─ Notify::AgentRequest -> app -> agent.reply   (meninx_show_message)
```

- **Name** `meninx-bridge`, not `ide`: Claude Code takes an MCP server named `ide` for its IDE
  integration (VS Code extension tools such as `closeAllDiffTabs`) and does not offer its tools
  as usual (v: seen in a real session).
- **Injection** (`meninx-agents`, provider-agnostic): `SessionInput::bridge` (`Bridge { server,
  env, instructions }`) is set by the server for every agent session. `assemble()` adds the
  bridge's MCP server after the configuration's servers (a configuration server named `meninx-bridge` is
  left out with a note), appends the bridge instructions after the configuration's, and sets the
  env vars on the agent process. Providers map them as they map configuration MCP servers
  (Claude `--mcp-config <scratch>/mcp.json`, Codex `-c mcp_servers.meninx-bridge={...}`). Plain programs
  (shells) get the env vars only.
- **Env** (agent process and MCP server; MCP clients start servers with a reduced environment,
  so the server entry repeats them): `MENINX_SESSION_ID`, `MENINX_AGENT_TOKEN`, `MENINX_SERVER_SOCKET`.
- **Token**: random per session and daemon run (`BridgeState`, memory only), the same on every
  launch of the session until the daemon restarts (the daemon owns the PTYs, so a restart ends
  the agents anyway); forgotten when the session is deleted. It is written into the session's
  scratch `mcp.json` (Claude) or the Codex command line, both visible only to the same OS user,
  who can reach the daemon anyway.
- **Agent connection** (`conn.rs::serve_agent`): `Hello.agent = {session, token}`; a wrong token
  or session is `unauthorized`. The connection gets no notifications and may send only
  `ping`, `agent.tools`, `agent.call` (anything else: `bad-request`). Tool calls are audited
  (`agent.call <session> <tool>`).
- **Daemon only**: the bridge needs the daemon's socket. `ServerConfig::bridge` is set in
  `--daemon` mode (`exe` = the running `meninx-server`, `socket` = its pipe / socket);
  `--stdio --no-daemon` and in-process servers pass no bridge.
- **App-carried tools**: the daemon sends `Notify::AgentRequest {request, session, tool,
  args}` to the user's connections and waits up to 60 s for the first `agent.reply {request,
  result}`. No app connected = an immediate error for the agent. With several apps connected,
  browser tools, `meninx.open_url` and `meninx_show_message` go to chosen apps and a failure
  waits for another app's success (`docs/browser-control.md`, "Several windows"). An app refuses tools it does
  not know, so an older app does not leave the agent waiting.

## Hooks (protocol 13)

Meninx learns what an agent is doing (and can refuse a tool call) from the CLI's hooks.
Provider-agnostic types are in `meninx-agents/src/hooks.rs`; everything CLI-specific stays in the
provider's file:

| Step | Trait method | Claude Code (`claude.rs`) |
|---|---|---|
| register | `apply_hooks(plan, HookTargets { program })` | `<scratch>/settings.json` `{"hooks": ...}` via `--settings` (d); exec form `{"type":"command","command":<meninx-server>,"args":["hook","--provider","claude",<event>],"timeout":10}` (no shell: no quoting of the path (d)) |
| events | `parse_hook(event, stdin) -> HookEvent` | `SessionStart`, `UserPromptSubmit` -> PromptSubmitted, `Stop` -> StoppedRunning {background: the main conversation's background tasks still running, read from the hook input's `transcript_path`} (no readable transcript: Stopped), `Notification` (`permission_prompt` / `elicitation_dialog`) -> NeedsInput, `PreToolUse` (every tool) -> PreTool (Edit {paths} for `Edit|Write|MultiEdit|NotebookEdit`), `SubagentStart` / `SubagentStop` (`agent_id`) -> BackgroundStarted / BackgroundEnded {id} |
| answer | `hook_reply(event, decision) -> HookReply` | deny: `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":...}}`, exit 0; no opinion: nothing, exit 0 (never "allow": that would skip Claude's permission prompts) (d) |
| caps | `hook_caps()` | status, edit guard: native; shell guard: unsupported |

- The hook program is `meninx-server hook --provider <id> <event>`: the provider parses stdin,
  the event goes to the daemon over an agent connection (`agent.hook`, env of the agent
  process: same session id / token / socket as the MCP server), the provider prints the answer.
  It never breaks the agent: no env, no daemon, a timeout (5 s) or an unknown event = no
  opinion. `meninx-server` usage errors exit 1, never 2 (CLIs read 2 as "block").
- Activity (`SessionInfo.activity`, `Notify::Activity`): Unknown until the process reports
  (reset on every start, Unknown while not running); Working = Desk's 답변 중, NeedsInput =
  Desk's 응답 필요; the user typing in the terminal while NeedsInput -> Working (the answer).
  **One authority per provider** (2026-12-02, like herdr 0.6.7, which made Claude Code's and
  Codex's integrations report session identity only):
  - *Screen-led* (a provider with screen rules: Claude Code, Codex): the screen alone decides
    the turn (`BridgeState::screen_says`, "Screen detection" below). Hooks only start a turn
    (`PromptSubmitted`; a prompt Meninx types does the same, `begin_turn`), count background
    work, guard writes and name sessions; `Stop` has the screen read again. Why: these CLIs do
    not report every turn end through hooks (Claude Code fires no `Stop` when the user
    interrupts with Esc / Ctrl+C), and a turn only a hook can end stays 답변 중 for good when
    that hook never comes: an interrupted session kept a shared folder's write access
    (`meninx_request_write_access` refuses a working holder) until it was restarted. Earlier
    the screen only patched that with an `interrupted` rule (`⎿ Interrupted` ending the last
    answer exactly), which any text below it (a task list) defeated.
  - *Hook-led* (hooks, no screen rules): SessionStart / Stop -> Idle; prompt / tool use ->
    Working; permission prompt / question -> NeedsInput. For a CLI whose hooks report every
    turn end.
- Background work (`HookEvent::BackgroundStarted / BackgroundEnded {id}`, provider-agnostic;
  `BridgeState::hook_activity`): work that can outlive the turn (Claude Code: background
  agents). A Stop while some id runs keeps Working; the last end after the Stop -> Idle; an
  end inside a running turn (a foreground subagent) or of an unknown id changes nothing; tool
  calls (also a background agent's) -> Working without reopening the turn (a CLI resuming on
  its own with a result sends no prompt event); an idle screen while work runs is Working.
  Contract: a provider that reports a start reports its end for the same id, or reports
  `StoppedRunning {background}` at the turn's end: the CLI's own list of what still runs, which
  replaces the counted ids (work whose end no hook reports). SessionStart and
  a new process forget running ids (a lost end cannot hold a session for good). A screen-led
  turn that ends on the screen without its `Stop` (an interrupt) drops the ids started in it
  (a foreground subagent goes with the turn, maybe without its `SubagentStop`), then the
  provider reads what still runs from the conversation's transcript
  (`AgentProvider::background_running`, path from `SessionStart {transcript}`; Claude Code:
  the hook input's `transcript_path`, absolute `.jsonl` only), so a background agent that
  outlives the interrupt keeps the session working.
- Claude Code's background tasks (v: 2.1.331 transcripts): no hook reports a background
  shell (`run_in_background`, or a command moved to the background at its timeout) or its end;
  `SubagentStart` / `SubagentStop` cover agents only. The transcript has both: the tool
  result's `toolUseResult.backgroundTaskId` (shell) / `status: "async_launched"` + `agentId`
  (background agent) starts one; its `<task-notification>` (`<task-id>`, `<status>completed|failed|…`),
  written as a `queue-operation` enqueue the moment the task ends, or a TaskStop result
  (`task_id` + `task_type`) ends it. Each end makes the CLI run a turn for the notification
  (no `UserPromptSubmit`; tool calls and `Stop` fire), so the next `Stop` carries the new
  list and the last end turns the session idle. Sidechains (subagents' own records) are not
  read. Not covered: a background agent resumed by a message after it finished (only
  `SubagentStart` / `SubagentStop`), Monitor / Workflow tasks. The transcript is the CLI's own
  record; the screen rules add what Claude Code shows above its input while such work runs
  ("Waiting for N background agents to finish", "… · N MCP tasks still running", taken from
  herdr's manifest). The app shows the
  phase on the session row and Desk's 새 답변 for a turn that ended while another session was
  shown (cleared when selected).
- Decisions: `agent.hook` answers `Some(reason)` to refuse a tool call: the shared folder's write
  lease (`docs/session-family.md`) refuses edits of members that do not hold it.
- Codex: through the account integration (below). Its docs (developers.openai.com/codex/hooks)
  give hooks only in `hooks.json` / `config.toml` files (system, `$CODEX_HOME`, project), not
  as a command-line override, and every non-managed hook needs trust review (`/hooks`,
  hash-based); `--dangerously-bypass-hook-trust` would also run the user's own untrusted hooks.
  `codex.rs` parses `SessionStart`, `UserPromptSubmit`, `Stop`, `PermissionRequest` and
  `PreToolUse` (`apply_patch` / `Edit` / `Write` -> edits, paths from the patch's `*** Add /
  Update / Delete File:` / `*** Move to:` lines, relative to the hook input's `cwd`) and answers
  a deny like Claude Code (`hookSpecificOutput.permissionDecision`) (d).

## Account integration (protocol 15)

For what a CLI can only be told in its config home. Only on the user's request (agents page:
설치 / 갱신 / 제거), the one exception to "accounts are never written":

- Claude Code (2026-12-01): Meninx's folders trusted in the account's `.claude.json`
  (`projects.<folder>.hasTrustDialogAccepted`, `meninx-agents/src/claude_trust.rs`), so sessions
  start without "Accessing workspace" / "Adding a new directory" (handoff files, repositories'
  git dirs). The folders (`HookTargets::trust_dirs`, server `integration_targets`): the data
  folder (session folders, `sessions/<id>/handoff`), then every registered repository; Claude
  Code takes a trusted parent for its children (checked with the real CLI). Status: missing (data
  folder not trusted), outdated (a repository not trusted), installed. Entries Meninx changed get
  `meninxTrusted: true`; uninstall sets their trust back to false and leaves the user's own.
  The file is written next to itself and moved over (Claude Code rewrites it while running).
  Needs no hook program and no approval in the CLI (`integration_hooks` = false), so registering
  a repository brings installed (outdated) integrations up to date by itself
  (`integration_follows_folders`, `refresh_integrations`). A running Claude Code writes back
  its whole in-memory copy of `.claude.json` and so can drop entries written meanwhile (seen
  2026-12-09: a repository registered while a session ran lost its trust, and the next start
  asked "Adding a new directory" again); so every agent start also brings its own account's
  integration up to date first, if it is installed (`refresh_integration_for`, in the server's
  `assemble`): the CLI reads the trust when it starts. It is not a write guard
  integration: Claude's sessions are never `unguarded` for it. Claude's trust auto answers
  (`docs/auto-answers.md`) are disabled since.

- `AgentProvider::integration_status / integration_install / integration_uninstall`
  (`meninx-agents/src/integration.rs`); `Caps.integration` says a provider has one. Codex writes
  Meninx's entries into `CODEX_HOME/hooks.json` (the account dir): one group per event, command
  `<meninx-server> hook --provider codex <event>` (path quoted only when it has blanks: the command
  runs through a shell (a)), `timeout` 10; `PreToolUse` matcher `apply_patch|Edit|Write`. Meninx's
  entries are found by their command (` hook --provider codex `); the user's own hooks and the
  file's other keys are kept; installing again replaces Meninx's entries; uninstall removes only
  them. Status: missing / installed / outdated (installed for another program path).
- Windows: Codex writes only inside its Windows sandbox, set up once per Codex home. Status is
  `Missing` until it is (`.sandbox/setup_marker.json` with `[windows] sandbox = "elevated"`, or the
  user's own `sandbox_mode` / `windows.sandbox`); install then runs `codex sandbox setup --elevated
  --current-user --codex-home <account>` elevated (Windows asks with its UAC prompt; refused: error
  `sandbox-setup`). Without it every Codex session is read-only and refuses `--add-dir` (v 0.172.0).
  Never run from tests (`MENINX_TEST_TMP`).
- After an install Codex must trust the new hooks once: `approve_with = "/hooks"`, shown on
  the agents page ("Approve Meninx's hooks once in the Codex CLI with /hooks").
- `account.integration {provider, slug, action: Status | Install | Uninstall}` ->
  `Integration {state, approve_with}`; install / uninstall need the daemon (the hook program)
  and are audited. The hooks run for every Codex start with that account, also outside Meninx:
  without a Meninx session's env the hook program exits at once with no opinion.
- Without `slug` the request is about the CLI's default login, the config home sessions without
  an account use (no account env): Claude Code's `$CLAUDE_CONFIG_DIR/.claude.json`, else
  `~/.claude.json` (beside, not inside, `~/.claude`); Codex's `$CODEX_HOME`, else `~/.codex`
  (`hooks.json`, its Windows sandbox). Sessions without an account are `unguarded` by that
  integration's state, and `refresh_integrations` keeps it current like an account's. The agents
  page offers it as the agent's first-run setup, so no account is needed for it.
- (a) Not checked against the real Codex: that it reads the entries, the trust prompt, the
  shell used on Windows, the hook input fields.
- (a) Not yet checked against the real Claude Code: that `--settings` hooks load next to the
  user's settings, that the exec form (`args`) runs on the supported versions, and that the
  events fire as documented. Opening a session in the app shows it (SessionStart -> the row's
  activity; a prompt -> 답변 중). Also not checked: that `SubagentStart` / `SubagentStop` fire
  for background agents with the same `agent_id` (a session that waits for one stays 답변 중
  and turns idle when it ends).

## Screen detection

What a CLI is doing, read from its terminal (`meninx-agents/src/screen.rs`), like herdr's agent
detection (github.com/herdrdev/herdr, Apache-2.0: the approach, the rule model and the UI texts
the rules look for; code and rules are this project's). It needs no hooks, so it gives Codex
its status, and it shows Claude Code's permission prompts at once (its `Notification` hook
fires only after a few seconds).

- Rules per provider: `crates/meninx-agents/screens/<provider>.toml`, returned by
  `AgentProvider::screen_manifest()`. A rule has a state (`idle` / `working` / `blocked` /
  `unknown` = keep the previous state), a priority (the highest matching rule wins, the
  earlier one on a tie), a region and gates: `contains` (all needles, case-insensitive),
  `regex` (all match the region), `line_regex` (each matches some line), `all` / `any` /
  `not` of nested gates. No match: idle.
- Regions: `title` (OSC title), `whole`, `bottom(N)`, `bottom_non_empty(N)`,
  `top_non_empty(N)`, `after_last_prompt`, `before_current_prompt`, `without_current_prompt`, `last_above_prompt_box` (the
  last non-blank row above the prompt box)
  (a prompt line is `>` / `›` alone or followed by a space, also in a `│` box, or `❯`; the
  current one has no response line `•` / `■` / `✗` / `✓` / `⏺` after it), `after_last_rule`
  (`───`), `prompt_box` (between the second rule from the bottom and the next),
  `above_prompt_box`.
- Server: `TermHost::screen_text()` (the server-side terminal model's visible rows);
  `bridge::spawn_screen_watch` reads running agent sessions (not login terminals) every
  0.7 s when their output or title changed. The screen decides the activity of these
  sessions (screen-led, "Activity" above): working and dialogs (-> NeedsInput) at once.
- Turn ends: an idle screen ends a running turn when it stays idle for `IDLE_CONFIRM` (1 s;
  the screen is read again on the next tick even if unchanged): one frame read mid-redraw,
  without its status line, is not an end (herdr holds such a plain idle for a few reads too).
  Interrupted turns (Esc / Ctrl+C, no hook) end like any other.
- Turn starts: right after a prompt (its hook, or Meninx typing it) the screen may still show
  the old input: idle within `UNSEEN_LIMIT` (2 s) of the start does not end the turn. Still idle
  after that (the prompt was cut short before its turn was drawn: Claude Code puts it back in
  the input, the screen may not change), it ends; the unchanged screen is read again then.
- What this costs: a working screen the rules miss reads as idle (after 1 s), and a stale
  working line keeps a session working; both are fixed in the manifest (herdr keeps its
  manifests current for the same reason). Claude Code's title spinner (OSC title) is the
  strongest working signal.
- Answers: `[[answers]]` rules type keys into dialogs the user left on, e.g. Claude Code's folder
  trust questions (`docs/auto-answers.md`).
- (a) The rules are not yet checked against the real CLIs' screens here (tests use screens
  written after the UI texts); a CLI update can change them: fix the manifest.

## Protocol (12, 13)

| Request / event | Who | Payload |
|---|---|---|
| `Hello.agent` | agent | `{session, token}` (`None` for apps) |
| `agent.tools` | agent | -> `AgentTools([{name, description, input_schema (JSON text)}])` |
| `agent.call` | agent | `{tool, args (JSON text)}` -> `AgentResult {text, is_error}` |
| `Notify::AgentRequest` | daemon -> apps | `{request, session, tool, args}` |
| `agent.reply` | app | `{request, result: Ok(text) / Err(text)}` -> `Unit` |
| `agent.hook` (13) | agent | `{event: AgentHookEvent}` -> `AgentHookDecision(Option<reason>)` |
| `Notify::Activity` (13) | daemon -> apps | `{session, activity}`; also `SessionInfo.activity` |

Tool names shared by server and app: `meninx_proto::AGENT_TOOL_*`.

## MCP side (`meninx-server mcp`)

Newline-delimited JSON-RPC 2.0 on stdin / stdout (MCP stdio transport (d)): `initialize`
(echoes the client's `protocolVersion`, `capabilities.tools`), `ping`, `tools/list`,
`tools/call` (`content: [{type: text}]`, `isError`); notifications get no answer; other methods
`-32601`. It connects to the daemon once at start; if that fails (no daemon, refused token) the
server still answers MCP and every tool call reports why. Nothing is logged to stdout; errors at
start go to stderr.

## Tools (foundation)

| Tool | Answered by | What |
|---|---|---|
| `meninx_session` | daemon | this session as JSON: id, title, agent, mode, folder, repositories (name, worktree folder, branch, base), and `ui`: what the app shows of it (the tab in use, the explorer's selection; apps report it with `ui.report`, protocol 40: `docs/open-file.md`) |
| `meninx_open_file` | daemon (resolves and checks the path), app (opens the editor tab) | `{path, line?, column?, via?}`: shows a file of the session in the editor, no approval: `docs/open-file.md` |
| `meninx_show_message` | app | `{message}`: an unread notice of the session with a toast (`docs/notifications.md`) |
| `meninx_list_related_sessions`, `meninx_create_child_session`, `meninx_send_to_session`, `meninx_sent_messages`, `meninx_read_session`, `meninx_merge_child`, `meninx_sync_from_parent` | daemon (the user's approval of `steer` / `interrupt` through the app: `docs/approvals.md`) | session families: `docs/session-family.md` |
| `meninx_widget` | daemon (`guide`, `list`, `register`, `unregister`), app (`open`, `close`, the registration question) | widgets: `docs/widgets.md` |
| `meninx_canvas` | daemon (checks and stores; `guide`, `list`), app (opens, reloads or closes the tab) | canvases: `docs/canvas.md` |
| `meninx_terminal_list`, `meninx_terminal_read`, `meninx_terminal_input` | daemon (input: the user's approval through the app) | the user's terminals of this session (related sessions': read only): `docs/terminals.md` |
| `meninx_remote_list`, `meninx_remote_read`, `meninx_remote_write`, `meninx_remote_edit`, `meninx_remote_exec`, `meninx_remote_containers` | daemon (SFTP / ssh to the session's host; with `via` through a command prefix there, writes and commands after the user's approval `remote.via`), offered only to 원격(SSH) sessions | the remote folder's files and commands: `docs/ssh-workspace.md`, `docs/via.md` |
| `meninx_browser_list`, `meninx_browser_open`, `meninx_browser_read`, `meninx_browser_act`, `meninx_browser_screenshot` | app (CEF pages through DevTools), after the daemon's per-site approval (`browser.act` / `browser.read`) | browser control: `docs/browser-control.md`; screenshots come back as MCP image content (`AgentToolResult.image`) |

Base instructions (`bridge.rs::INSTRUCTIONS`, appended for every bridged session): Meninx manages
this session; use the `meninx_*` tools instead of guessing.

## Verification

- `meninx-server/tests/bridge_e2e.rs`: launch specs (Claude / Codex / shell) carry the bridge;
  agent connections (token checks, forbidden requests, `meninx_session`, app round trip, no app);
  the real `meninx-server mcp` against a real daemon (initialize, tools/list, tools/call).
- (a) Claude Code and Codex start the `meninx-bridge` server and list its tools: not yet checked against
  the real CLIs (no prompts may be sent from tests; opening the TUI and listing MCP servers is
  allowed: `claude mcp list`-style checks are the next step).

## Next

Plan for the features on top of the bridge: `docs/agent-features-roadmap.md`.

1. Codex hooks (see Hooks); the write lease of shared workspaces on `agent.hook`.
2. Pushing to the agent: queued prompts / steering through the PTY (`session.send_prompt`).
3. Feature tools on this transport: related sessions (create child, send, read), run_task,
   terminals, browser (CEF); widgets (`docs/widgets.md`) and canvases (`docs/canvas.md`) are done.
