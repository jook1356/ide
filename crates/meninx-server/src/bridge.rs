//! The agent bridge (`docs/agent-bridge.md`): connects a session's agent CLI to Meninx.
//!
//! - Every agent session gets an MCP server, `meninx-bridge`, run by the agent CLI as
//!   `meninx-server mcp` ([`run_mcp_stdio`]): a stdio MCP server that connects to the daemon's
//!   local socket as an *agent connection* (`Hello.agent`: session id + the session's bridge
//!   token) and forwards `tools/list` / `tools/call` as `agent.tools` / `agent.call`.
//! - The daemon answers a tool itself (e.g. [`TOOL_SESSION`]) or hands it to the connected
//!   apps as `Notify::AgentRequest` and waits for the first `agent.reply` (tools that act in
//!   the UI, e.g. [`TOOL_SHOW_MESSAGE`]).
//! - Tokens are per session and per daemon run (random, kept in memory): an agent connection
//!   acts for its own session only and may send only `agent.*` requests.
//!
//! The bridge needs the daemon's socket: a server without one (`--stdio --no-daemon`) passes
//! no bridge to its sessions.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use meninx_agents::screen::ScreenState;
use meninx_agents::{Bridge, HookDecision, HookEvent, HookTargets, ToolUse};
use meninx_core::McpServer;
use meninx_proto::{
    AgentActivity, AgentHookEvent, AgentTool, AgentToolResult, Notify, ProtoError, SessionInfo,
};
use tokio::sync::mpsc;

/// Name of the bridge's MCP server (reserved: a configuration server of this name is left out).
/// Not `ide`: Claude Code takes an MCP server of that name for its own IDE integration (VS Code
/// extension: `closeAllDiffTabs`, ...) and does not offer it as a normal tool server.
pub const MCP_NAME: &str = "meninx-bridge";
/// Env vars of the agent process and of the bridge's MCP server.
pub const SESSION_ENV: &str = "MENINX_SESSION_ID";
pub const TOKEN_ENV: &str = "MENINX_AGENT_TOKEN";
pub use crate::user::SOCKET_ENV;
/// `meninx-server open-url` in user terminals (`docs/remote-browser.md`): which session ("" =
/// 공용), its bridge token and the daemon's socket. Not the agent's variables: those make a
/// program think it runs inside a Meninx session (`user.rs`, `desktop.rs`).
pub const OPEN_SESSION_ENV: &str = "MENINX_OPEN_SESSION";
pub const OPEN_TOKEN_ENV: &str = "MENINX_OPEN_TOKEN";
pub const OPEN_SOCKET_ENV: &str = "MENINX_OPEN_SOCKET";
/// The `BROWSER` the daemon itself had: the helper's fallback when no Meninx window takes a URL.
pub const PREV_BROWSER_ENV: &str = "MENINX_PREV_BROWSER";

/// `meninx_session`: this session as JSON (answered by the daemon).
pub use meninx_proto::AGENT_TOOL_SESSION as TOOL_SESSION;
/// `meninx_show_message`: show a short message in the session's panel (answered by an app).
pub use meninx_proto::AGENT_TOOL_SHOW_MESSAGE as TOOL_SHOW_MESSAGE;

/// `meninx_widget`: the session's widgets (`docs/widgets.md`).
pub use meninx_proto::AGENT_TOOL_WIDGET as TOOL_WIDGET;

/// `meninx_canvas`: show a page, Markdown, a file or a site in a tab (`docs/canvas.md`).
pub use meninx_proto::AGENT_TOOL_CANVAS as TOOL_CANVAS;

/// Session family tools (`docs/session-family.md`), answered by the daemon.
pub const TOOL_LIST_RELATED: &str = "meninx_list_related_sessions";
pub const TOOL_CREATE_CHILD: &str = "meninx_create_child_session";
pub const TOOL_GROUP: &str = "meninx_group_sessions";
/// `meninx_add_work_targets`: add worktrees, original repositories, folders and SSH folders to
/// the calling session (`docs/work-targets.md`).
pub const TOOL_ADD_TARGETS: &str = "meninx_add_work_targets";
pub const TOOL_SEND: &str = "meninx_send_to_session";
pub const TOOL_MERGE_CHILD: &str = "meninx_merge_child";
pub const TOOL_SYNC_PARENT: &str = "meninx_sync_from_parent";
pub const TOOL_REQUEST_WRITE: &str = "meninx_request_write_access";
pub const TOOL_RELEASE_WRITE: &str = "meninx_release_write_access";
pub const TOOL_READ_SESSION: &str = "meninx_read_session";
pub const TOOL_SENT_MESSAGES: &str = "meninx_sent_messages";
/// `meninx_wait_session`: wait until related sessions are done with their turn
/// (`service/wait.rs`; async, so not one of the blocking family tools).
pub const TOOL_WAIT: &str = "meninx_wait_session";

/// Terminal tools (`docs/terminals.md`), answered by the daemon (`service/terminals.rs`).
pub const TOOL_TERMINAL_LIST: &str = "meninx_terminal_list";
pub const TOOL_TERMINAL_READ: &str = "meninx_terminal_read";
pub const TOOL_TERMINAL_INPUT: &str = "meninx_terminal_input";

/// Profile tools (`docs/profile-editing.md`), answered by the daemon (`service/profile.rs`).
pub const TOOL_PROFILE_GET: &str = "meninx_profile_get";
pub const TOOL_PROFILE_EDIT: &str = "meninx_profile_edit";
pub const TOOL_PROFILE_SECRET: &str = "meninx_profile_secret";

/// A tool of the session family.
pub fn is_family_tool(tool: &str) -> bool {
    [
        TOOL_LIST_RELATED,
        TOOL_CREATE_CHILD,
        TOOL_GROUP,
        TOOL_ADD_TARGETS,
        TOOL_SEND,
        TOOL_MERGE_CHILD,
        TOOL_SYNC_PARENT,
        TOOL_REQUEST_WRITE,
        TOOL_RELEASE_WRITE,
        TOOL_READ_SESSION,
        TOOL_SENT_MESSAGES,
    ]
    .contains(&tool)
}

/// How long a tool carried out by an app may take.
pub(crate) const APP_TIMEOUT: Duration = Duration::from_secs(60);

/// Base instructions of every bridged session (appended to the configuration's).
const INSTRUCTIONS: &str = "\
## Meninx
You are running inside Meninx, the IDE that manages this session: its terminal, its \
repositories / worktrees and the panels around it. The `meninx-bridge` MCP server connects you to \
Meninx. Use its tools (names start with `meninx_`) instead of guessing about this session or \
Meninx: `meninx_session` describes this session (folder, repositories, branches, base branches); \
`meninx_show_message` shows a short note to the user in Meninx. Child sessions \
(`meninx_create_child_session`) take parallel work and any work that needs its own checkout \
(another branch or base, a second pull request, a clean checkout to verify on): never create \
extra worktrees, clones or copies of a repository yourself (`git worktree add`, ...): Meninx \
does not track them. Talk to other Meninx sessions and bots only with \
`meninx_send_to_session` (find them with `meninx_list_related_sessions`), never with the agent \
CLI's own messaging between sessions (e.g. Claude Code's `SendMessage` / `ListAgents`): that \
reaches only sessions whose CLI runs right now, while `meninx_send_to_session` starts a stopped \
session or bot and queues the message until it is ready. When the user asks to see something (a preview / 미리보기, a UI \
mock-up, a screen or layout draft, design options, a chart, a diagram, a report), show it in a \
Meninx canvas tab with `meninx_canvas`: an HTML page or Markdown you write, a file of this \
session, an image or a site (action `guide` explains it). Do not draw it as ASCII art or text in \
the terminal, nor as previews inside a question dialog. To show the user a file (the one you \
changed, where something is), open it in Meninx's editor with `meninx_open_file` (`path`, \
optional `line`); when the user says \"this file\" or \"what I selected\", `meninx_session`'s \
`ui` has the tab they look at and the explorer's selection. Build a widget (`meninx_widget`, action \
`guide` first) only for something interactive that stays and keeps data (a board, a form, a \
small tool).";

/// Added to [`INSTRUCTIONS`] for a session without a profile (프로필 없음).
const NO_PROFILE_INSTRUCTIONS: &str = " This session was started without a Meninx profile: \
Meninx adds no skills, MCP servers (but `meninx-bridge`), instructions, memory or secrets to it, \
and `meninx_profile_get` / `meninx_profile_edit` / `meninx_profile_secret` have no profile to \
work on. If the user wants something kept for later sessions through Meninx, tell them to start \
a session with a profile.";

/// Added to [`INSTRUCTIONS`] for a session of a profile.
const PROFILE_INSTRUCTIONS: &str = " This session was started with a profile (skills, MCP servers, instructions) that \
Meninx gives every session using it, and Meninx owns the agent's setup: add, change or remove an MCP \
server, a skill or a standing instruction only in that profile, through `meninx_profile_get` / \
`meninx_profile_edit` (read the files' format there first), never with an agent CLI's own \
commands or config (`claude mcp add`, `~/.claude.json`, `.mcp.json`, `~/.codex/config.toml`, \
...), even when that would work sooner. A profile's MCP servers are local programs (stdio): \
reach a remote (HTTP) server through a local proxy program. If the profile cannot hold what is \
asked, say so and ask the user. Also save there what future sessions should know (a working \
procedure, a fix to a skill, a project rule).

The profile's memory is `memory/<topic>.md` in the same profile: when the user asks you to \
remember something, or you learn a fact later sessions need (a server and where its login is \
kept, a deploy procedure, a preference), save it there with `meninx_profile_edit`: one topic per \
file, front matter `name` and a one-line `description` (the index line later sessions see), \
then the facts; patch the existing topic rather than adding a near-duplicate, and remove what \
turned out wrong. It is the only memory in Meninx sessions: never use the agent CLI's own \
memory (`~/.claude/projects/.../memory`, `MEMORY.md` files, Codex memories) or notes in the \
session folder for this. A secret (password, token, key) never goes into memory or any file: \
store it with `meninx_profile_secret` (best `import` from the file the user keeps it in, so the \
value never passes through you; sessions of the profile then have it as an environment \
variable) and write only the variable's name in memory. Never print secret values.";

/// Where the bridge's MCP server connects to: the daemon's socket and the `meninx-server`
/// program (`ServerConfig::bridge`; only a daemon has one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeConfig {
    /// The `meninx-server` executable the agent CLI runs as `meninx-server mcp`.
    pub exe: PathBuf,
    /// The daemon's local socket (pipe name / socket path).
    pub socket: String,
}

/// The `BROWSER` helper's file name (beside the agents' `meninx-server` copy, `<data>/bin/`).
pub const OPEN_HELPER: &str = "meninx-open";

/// The helper `BROWSER` names: asks the Meninx window to open the URL; when none takes it
/// (no window, or a window on this machine), the desktop's own browser if there is a desktop,
/// else exit 1 (CLIs then print the URL).
fn open_helper_script(exe: &std::path::Path) -> String {
    let exe = exe.display().to_string().replace('\'', r"'\''");
    format!(
        "#!/bin/sh\n\
         # Meninx (docs/remote-browser.md): open a URL in the Meninx window showing this server.\n\
         '{exe}' open-url \"$1\" && exit 0\n\
         if [ -n \"$DISPLAY$WAYLAND_DISPLAY\" ] && command -v xdg-open >/dev/null 2>&1; then\n\
         \x20 BROWSER=\"${PREV_BROWSER_ENV}\" exec xdg-open \"$1\"\n\
         fi\n\
         exit 1\n"
    )
}

/// Writes the helper beside `exe` (when it differs) and returns its path.
fn open_helper(exe: &std::path::Path) -> Option<PathBuf> {
    let path = exe.parent()?.join(OPEN_HELPER);
    let script = open_helper_script(exe);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(script.as_str()) {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &script).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).ok()?;
        }
        std::fs::rename(&tmp, &path).ok()?;
    }
    Some(path)
}

/// The `meninx-server` program agents run (hooks, `meninx-server mcp`): a copy of `exe` under
/// `<data>/bin/`, named by its build, made once. Agents must not run the build output itself: a
/// rebuild (`docs/self-update.md`) renames it away for minutes and then replaces it, so hooks
/// fired meanwhile failed (a turn's `Stop` was lost and the session showed 답변 중 after its
/// answer) and later ones ran another build than the daemon. Copies of other builds are removed
/// when no process uses them. Falls back to `exe` when the copy cannot be made.
pub fn stable_exe(data: &std::path::Path, exe: &std::path::Path, build: &str) -> PathBuf {
    let dir = data.join("bin");
    let ext = exe.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let tag: String = build
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let target = dir.join(format!("meninx-server-{tag}{ext}"));
    if !target.is_file() {
        let tmp = dir.join(format!("meninx-server-{tag}.{}.tmp", std::process::id()));
        let made = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::copy(exe, &tmp))
            .and_then(|_| std::fs::rename(&tmp, &target));
        if let Err(e) = made {
            let _ = std::fs::remove_file(&tmp);
            tracing::warn!("agent program copy {}: {e}; agents run {}", target.display(), exe.display());
            return exe.to_path_buf();
        }
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            // In use (Windows) or not: an old copy goes when it can.
            if p != target && name.starts_with("meninx-server-") {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    target
}

/// A user's bridge state: the config, the sessions' tokens and the app calls in flight.
#[derive(Default)]
pub struct BridgeState {
    config: Option<BridgeConfig>,
    tokens: Mutex<HashMap<String, String>>,
    /// What each session's agent is doing (published), until its process ends.
    activity: Mutex<HashMap<String, AgentActivity>>,
    /// Sessions whose CLI reported through hooks since its process started.
    hooked: Mutex<std::collections::HashSet<String>>,
    /// What each session waiting for the user waits for, when its CLI's hook said: a
    /// permission (`true`) or a question. Forgotten when it no longer waits.
    needs: Mutex<HashMap<String, bool>>,
    /// Each screen-led session's turn as its screen shows it ([`BridgeState::screen_says`]).
    screens: Mutex<HashMap<String, ScreenTurn>>,
    /// Work of each session's agent that can outlive its turn (hooks' `Background*`).
    background: Mutex<HashMap<String, Background>>,
    /// The conversation transcript each session's CLI reported (`SessionStart`): what still
    /// runs after a turn that ended without its `Stop` hook is read from it.
    transcripts: Mutex<HashMap<String, PathBuf>>,
    /// Write access of shared folders: folder owner's session id -> the holder's (missing =
    /// the owner).
    leases: Mutex<HashMap<String, String>>,
    /// Sessions given a prompt their CLI starts on by itself (a first prompt on its command
    /// line), since when, until it works: `meninx_wait_session` does not take them for done.
    expecting: Mutex<HashMap<String, std::time::Instant>>,
    /// Messages waiting to be typed into a session (`meninx_send_to_session`, first prompts).
    queue: Mutex<HashMap<String, std::collections::VecDeque<Queued>>>,
    /// Questions to the apps in flight (`Notify::AgentRequest`), by request id.
    pending: Mutex<HashMap<u64, Waiting>>,
    seq: AtomicU64,
    /// The app connections (subscribed clients) of this user: who is asked what
    /// (`docs/browser-control.md`, "Several windows").
    apps: Mutex<AppClients>,
}

/// A question to the apps in flight.
struct Waiting {
    /// The app connections asked (`None`: any app, the first answer wins).
    to: Option<Vec<u64>>,
    tx: mpsc::UnboundedSender<Heard>,
}

/// What a question in flight hears.
enum Heard {
    /// An app connection's answer.
    Answer(u64, Result<String, String>),
    /// An asked app connection went away.
    Left(u64),
}

/// The connected apps.
#[derive(Default)]
struct AppClients {
    /// In connection order.
    list: Vec<AppClient>,
    /// The number each app (by its resume token) got: stays the same when it reconnects.
    numbers: HashMap<String, u32>,
    next_conn: u64,
}

struct AppClient {
    conn: u64,
    number: u32,
    /// The user's last input in this app (typing in a terminal).
    input: Option<std::time::Instant>,
}

/// How [`ask_apps`] decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// The first answer, whatever it says (a question to the user: a refusal is an answer).
    First,
    /// The first success; a failure ("no tab", "not open in this window") waits for the
    /// other apps and is the answer only when every asked app failed (or went, or the time
    /// is up).
    FirstOk,
    /// Every asked app's answer (until the time is up: what came by then).
    All,
}

/// How long a prompt on a CLI's command line counts as not started yet
/// ([`BridgeState::expecting`]): start dialogs and a slow start take a while.
pub const EXPECT_LIMIT: Duration = Duration::from_secs(120);

/// How long after a turn started (a prompt's hook, a prompt Meninx typed) the screen may still
/// show the input without the turn ([`BridgeState::screen_says`]): the old screen. The CLI
/// draws the turn at once, the screen is read every `SCREEN_TICK`; still idle after this, the
/// prompt was cut short (Esc / Ctrl+C at once) or never taken.
pub const UNSEEN_LIMIT: Duration = Duration::from_secs(2);

/// How long a screen-led turn's screen must stay idle before the turn ends
/// ([`BridgeState::screen_says`]): a frame read mid-redraw (no status line yet) is not an end.
pub const IDLE_CONFIRM: Duration = Duration::from_secs(1);

/// A message waiting to be typed into a session.
#[derive(Debug, Clone)]
pub struct Queued {
    pub id: u64,
    /// The sending session (`None`: Meninx itself).
    pub from: Option<String>,
    pub text: String,
    /// Unix seconds.
    pub at: u64,
}

/// A session's background work: the ids still running and whether its turn ended (`Stopped`,
/// or the screen showed the end, since the last `PromptSubmitted`). Provider-agnostic: only the
/// hook events' ids.
#[derive(Debug, Default)]
struct Background {
    running: std::collections::HashSet<String>,
    turn_ended: bool,
    /// Ids started inside the running turn. A turn that ends without the CLI's `Stop` (an
    /// interrupt) may take them with it without their end hook: then they are dropped unless
    /// the CLI's own record says they still run.
    this_turn: std::collections::HashSet<String>,
}

/// A screen-led session's turn: the screen alone ends it; hooks and prompts Meninx types only
/// start it (`docs/agent-bridge.md`, "Activity").
#[derive(Debug, Default)]
struct ScreenTurn {
    /// The turn as the screen shows it (Unknown before the first read).
    fg: AgentActivity,
    /// A turn started that the screen has not shown yet, since when ([`UNSEEN_LIMIT`]).
    started: Option<std::time::Instant>,
    /// The screen turned idle while the turn ran, since when ([`IDLE_CONFIRM`]).
    idle_since: Option<std::time::Instant>,
    /// Read the screen on the next tick even if it did not change (the turn's `Stop` came).
    recheck: bool,
    /// The turn ended on the screen without the CLI's `Stop`: what still runs is read again
    /// from its transcript ([`BridgeState::take_unstopped_end`]).
    unstopped_end: bool,
}

impl ScreenTurn {
    /// A turn started: working, and the screen may show the old input for [`UNSEEN_LIMIT`].
    fn begin(&mut self) {
        self.fg = AgentActivity::Working;
        self.started = Some(std::time::Instant::now());
        self.idle_since = None;
        self.unstopped_end = false;
    }
}

/// A turn that runs or waits for the user.
fn busy(a: AgentActivity) -> bool {
    matches!(a, AgentActivity::Working | AgentActivity::NeedsInput)
}

impl BridgeState {
    pub fn new(config: Option<BridgeConfig>) -> Self {
        BridgeState {
            config,
            ..Default::default()
        }
    }

    /// Where hooks report to: the daemon's `meninx-server` (none without a daemon).
    pub fn hook_targets(&self) -> HookTargets {
        HookTargets {
            program: self.config.as_ref().map(|c| c.exe.clone()),
            trusted_mcp: None,
            trust_dirs: Vec::new(),
        }
    }

    /// Env vars that make programs in a terminal of `session` ("" = a 공용 terminal) open URLs
    /// in the Meninx window showing this server (`docs/remote-browser.md`): `BROWSER` = the
    /// helper script, and what `meninx-server open-url` needs. Empty without a daemon and on
    /// Windows (programs there open URLs through the OS, not `BROWSER`).
    pub fn browser_env(&self, session: &str) -> Vec<(String, String)> {
        let Some(c) = self.config.as_ref().filter(|_| cfg!(unix)) else {
            return Vec::new();
        };
        let Some(helper) = open_helper(&c.exe) else {
            return Vec::new();
        };
        let token = self
            .tokens
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_insert_with(crate::service::random_token)
            .clone();
        let mut env = vec![
            ("BROWSER".to_owned(), helper.display().to_string()),
            (OPEN_SESSION_ENV.to_owned(), session.to_owned()),
            (OPEN_TOKEN_ENV.to_owned(), token),
            (OPEN_SOCKET_ENV.to_owned(), c.socket.clone()),
        ];
        if let Some(prev) = std::env::var("BROWSER")
            .ok()
            .filter(|b| !b.is_empty() && !b.ends_with(OPEN_HELPER))
        {
            env.push((PREV_BROWSER_ENV.to_owned(), prev));
        }
        env
    }

    /// The bridge of a session (creates its token on first use), `None` without a daemon.
    /// `profile`: whether the session has a profile (what its instructions say about it).
    pub fn for_session(&self, session: &str, profile: bool) -> Option<Bridge> {
        let c = self.config.as_ref()?;
        let token = self
            .tokens
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_insert_with(crate::service::random_token)
            .clone();
        let env = vec![
            (SESSION_ENV.to_owned(), session.to_owned()),
            (TOKEN_ENV.to_owned(), token),
            (SOCKET_ENV.to_owned(), c.socket.clone()),
        ];
        // The agent's own commands (`gh auth login`, ...) open URLs in the window too.
        let mut process_env = env.clone();
        process_env.extend(self.browser_env(session));
        Some(Bridge {
            server: McpServer {
                name: MCP_NAME.to_owned(),
                command: c.exe.display().to_string(),
                args: vec!["mcp".to_owned()],
                // MCP clients start servers with a reduced environment: pass ours explicitly.
                env,
            },
            env: process_env,
            instructions: format!(
                "{INSTRUCTIONS}{}",
                if profile { PROFILE_INSTRUCTIONS } else { NO_PROFILE_INSTRUCTIONS }
            ),
            hooks: HookTargets {
                program: Some(c.exe.clone()),
                trusted_mcp: Some(MCP_NAME.to_owned()),
                trust_dirs: Vec::new(),
            },
        })
    }

    /// A session's agent activity.
    pub fn activity(&self, session: &str) -> AgentActivity {
        self.activity
            .lock()
            .unwrap()
            .get(session)
            .copied()
            .unwrap_or_default()
    }

    /// What `session` waits for the user with, as its CLI's hook said: a permission (`true`)
    /// or a question (`None`: not said, or it does not wait).
    pub fn needs(&self, session: &str) -> Option<bool> {
        self.needs.lock().unwrap().get(session).copied()
    }

    /// A new process of `session`: nothing reported yet.
    pub fn reset(&self, session: &str) {
        self.activity.lock().unwrap().remove(session);
        self.expecting.lock().unwrap().remove(session);
        self.hooked.lock().unwrap().remove(session);
        self.needs.lock().unwrap().remove(session);
        self.background.lock().unwrap().remove(session);
        self.screens.lock().unwrap().remove(session);
        self.transcripts.lock().unwrap().remove(session);
    }

    /// The activity a hook event of `session` means (`None`: unchanged). `screen_led`: the
    /// session's provider has screen rules, so its screen alone ends turns
    /// ([`BridgeState::screen_says`]); hooks then only start a turn and count background work.
    /// Otherwise hooks decide (a CLI that reports every turn end). Either way a turn that ends
    /// while background work runs stays working until the last of it ends.
    pub fn hook_activity(
        &self,
        session: &str,
        event: &AgentHookEvent,
        screen_led: bool,
    ) -> Option<AgentActivity> {
        if let AgentHookEvent::SessionStart { transcript, .. } = event {
            let mut t = self.transcripts.lock().unwrap();
            match transcript {
                Some(p) => t.insert(session.to_owned(), PathBuf::from(p)),
                None => t.remove(session),
            };
        }
        if let AgentHookEvent::NeedsInput { permission } = event {
            self.needs.lock().unwrap().insert(session.to_owned(), *permission);
        }
        let hooks_say = self.count_background(session, event);
        if !screen_led {
            return hooks_say;
        }
        let mut screens = self.screens.lock().unwrap();
        let t = screens.entry(session.to_owned()).or_default();
        match event {
            AgentHookEvent::PromptSubmitted { .. } => t.begin(),
            // The turn ran: an idle screen ends it now, even one that did not change.
            AgentHookEvent::Stopped | AgentHookEvent::StoppedRunning { .. } => {
                t.started = None;
                t.recheck = true;
            }
            // A dialog the screen did not show, tool calls (also a background agent's): the
            // screen says what the turn is.
            _ => {}
        }
        drop(screens);
        Some(self.combined(session))
    }

    /// Hooks' account of background work, and (for sessions without screen rules) the turn's
    /// activity it means.
    fn count_background(&self, session: &str, event: &AgentHookEvent) -> Option<AgentActivity> {
        let mut all = self.background.lock().unwrap();
        let bg = all.entry(session.to_owned()).or_default();
        Some(match event {
            AgentHookEvent::SessionStart { .. } => {
                *bg = Background::default();
                AgentActivity::Idle
            }
            AgentHookEvent::PromptSubmitted { .. } => {
                bg.turn_ended = false;
                bg.this_turn.clear();
                AgentActivity::Working
            }
            AgentHookEvent::Stopped | AgentHookEvent::StoppedRunning { .. } => {
                if let AgentHookEvent::StoppedRunning { background } = event {
                    // The CLI's own account replaces what was counted (ends no hook reports).
                    bg.running = background.iter().cloned().collect();
                }
                bg.turn_ended = true;
                bg.this_turn.clear();
                if bg.running.is_empty() {
                    AgentActivity::Idle
                } else {
                    AgentActivity::Working
                }
            }
            // Tool calls also come from background work: they do not reopen the turn.
            AgentHookEvent::PreEdit { .. }
            | AgentHookEvent::PreShell { .. }
            | AgentHookEvent::PreTool { .. } => AgentActivity::Working,
            AgentHookEvent::NeedsInput { .. } => AgentActivity::NeedsInput,
            AgentHookEvent::BackgroundStarted { id } => {
                bg.running.insert(id.clone());
                if !bg.turn_ended {
                    bg.this_turn.insert(id.clone());
                }
                return None;
            }
            AgentHookEvent::BackgroundEnded { id } => {
                bg.this_turn.remove(id);
                // An unknown id (or a repeated end) changes nothing.
                if !bg.running.remove(id) || !(bg.turn_ended && bg.running.is_empty()) {
                    return None;
                }
                AgentActivity::Idle
            }
        })
    }

    /// A screen-led session's activity: its screen's turn, or Working while background work
    /// runs after it.
    fn combined(&self, session: &str) -> AgentActivity {
        let fg = self
            .screens
            .lock()
            .unwrap()
            .get(session)
            .map_or(AgentActivity::Unknown, |t| t.fg);
        if fg == AgentActivity::Idle && self.background_running(session) {
            AgentActivity::Working
        } else {
            fg
        }
    }

    /// The user typed into `session`'s terminal while it waited for them (a permission prompt,
    /// a question): `true` when that answer turns it working (the screen confirms it).
    pub fn answering(&self, session: &str) -> bool {
        if self.activity(session) != AgentActivity::NeedsInput {
            return false;
        }
        if let Some(t) = self.screens.lock().unwrap().get_mut(session)
            && t.fg == AgentActivity::NeedsInput
        {
            t.fg = AgentActivity::Working;
        }
        true
    }

    /// Meninx typed a prompt into `session`: its turn starts (the screen shows it shortly;
    /// until then the old idle screen does not end it).
    pub fn begin_turn(&self, session: &str) {
        self.screens
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_default()
            .begin();
    }

    /// The screen ended `session`'s last turn without the CLI's `Stop` (once): what still runs
    /// should be read again from the transcript ([`BridgeState::transcript`]).
    pub fn take_unstopped_end(&self, session: &str) -> bool {
        self.screens
            .lock()
            .unwrap()
            .get_mut(session)
            .is_some_and(|t| std::mem::take(&mut t.unstopped_end))
    }

    /// The conversation transcript `session`'s CLI reported.
    pub fn transcript(&self, session: &str) -> Option<PathBuf> {
        self.transcripts.lock().unwrap().get(session).cloned()
    }

    /// The CLI's own record of `session`'s background work (read from its transcript):
    /// replaces what was counted; the activity it gives.
    pub fn replace_background(&self, session: &str, running: Vec<String>) -> AgentActivity {
        {
            let mut all = self.background.lock().unwrap();
            let bg = all.entry(session.to_owned()).or_default();
            bg.running = running.into_iter().collect();
            bg.this_turn.clear();
        }
        self.combined(session)
    }

    /// Background work of `session` still runs.
    fn background_running(&self, session: &str) -> bool {
        self.background
            .lock()
            .unwrap()
            .get(session)
            .is_some_and(|b| !b.running.is_empty())
    }

    /// Who holds the write access of `owner`'s folder.
    pub fn writer(&self, owner: &str) -> String {
        self.leases
            .lock()
            .unwrap()
            .get(owner)
            .cloned()
            .unwrap_or_else(|| owner.to_owned())
    }

    /// Give the write access of `owner`'s folder to `holder`.
    pub fn set_writer(&self, owner: &str, holder: &str) {
        let mut l = self.leases.lock().unwrap();
        if holder == owner {
            l.remove(owner);
        } else {
            l.insert(owner.to_owned(), holder.to_owned());
        }
    }

    /// Queue a message for `session` (`from`: the sending session); its id.
    pub fn enqueue(&self, session: &str, from: Option<&str>, text: String) -> u64 {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        self.queue
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_default()
            .push_back(Queued {
                id,
                from: from.map(str::to_owned),
                text,
                at: meninx_core::now_unix(),
            });
        id
    }

    /// Replace the text of queued message `id` of `session`; `false` when it is no longer
    /// queued (typed in already, or dropped).
    pub fn amend(&self, session: &str, id: u64, text: String) -> bool {
        let mut q = self.queue.lock().unwrap();
        match q.get_mut(session).and_then(|q| q.iter_mut().find(|m| m.id == id)) {
            Some(m) => {
                m.text = text;
                true
            }
            None => false,
        }
    }

    /// The next queued message of `session`.
    pub fn dequeue(&self, session: &str) -> Option<Queued> {
        self.queue.lock().unwrap().get_mut(session)?.pop_front()
    }

    /// Whether a message of one of `from` waits for `session`.
    pub fn has_from(&self, session: &str, from: &[String]) -> bool {
        self.queue.lock().unwrap().get(session).is_some_and(|q| {
            q.iter()
                .any(|m| m.from.as_ref().is_some_and(|f| from.contains(f)))
        })
    }

    /// Take the messages of `from` waiting for `session` out of its queue, oldest first (they
    /// go to its agent another way: `meninx_wait_session`'s result); the others stay.
    pub fn take_from(&self, session: &str, from: &[String]) -> Vec<Queued> {
        let mut all = self.queue.lock().unwrap();
        let Some(q) = all.get_mut(session) else {
            return Vec::new();
        };
        let (taken, kept): (Vec<Queued>, Vec<Queued>) = q
            .drain(..)
            .partition(|m| m.from.as_ref().is_some_and(|f| from.contains(f)));
        q.extend(kept);
        taken
    }

    /// Put a message back at the front (it could not be typed yet).
    pub fn requeue(&self, session: &str, msg: Queued) {
        self.queue
            .lock()
            .unwrap()
            .entry(session.to_owned())
            .or_default()
            .push_front(msg);
    }

    /// The messages `from` queued that are still waiting: (target session, message).
    pub fn sent_by(&self, from: &str) -> Vec<(String, Queued)> {
        let q = self.queue.lock().unwrap();
        let mut out: Vec<(String, Queued)> = q
            .iter()
            .flat_map(|(to, msgs)| {
                msgs.iter()
                    .filter(|m| m.from.as_deref() == Some(from))
                    .map(move |m| (to.clone(), m.clone()))
            })
            .collect();
        out.sort_by_key(|(_, m)| m.id);
        out
    }

    /// Drop a waiting message `from` queued (`false`: none with that id).
    pub fn cancel(&self, from: &str, id: u64) -> bool {
        let mut q = self.queue.lock().unwrap();
        for msgs in q.values_mut() {
            if let Some(i) = msgs.iter().position(|m| m.id == id && m.from.as_deref() == Some(from)) {
                msgs.remove(i);
                return true;
            }
        }
        false
    }

    /// Messages queued for `session`.
    pub fn pending(&self, session: &str) -> usize {
        self.queue.lock().unwrap().get(session).map_or(0, |q| q.len())
    }

    /// A hook of `session`'s CLI arrived.
    pub fn mark_hooked(&self, session: &str) {
        self.hooked.lock().unwrap().insert(session.to_owned());
    }

    /// The activity to apply for what a screen-led session's screen shows (`None`: keep the
    /// current one). The screen alone decides the turn: working and dialogs at once; an idle
    /// screen ends a running turn only when it stays idle for [`IDLE_CONFIRM`] (not a frame
    /// read mid-redraw), and not within [`UNSEEN_LIMIT`] of a turn's start (the old screen,
    /// before the CLI drew the turn; still idle after that, the prompt was cut short). No hook
    /// has to report the end, so turns the user interrupts (Esc / Ctrl+C: Claude Code fires no
    /// `Stop`) end like any other. An idle screen while background work runs is working.
    pub fn screen_says(&self, session: &str, state: ScreenState) -> Option<AgentActivity> {
        let ended = {
            let mut screens = self.screens.lock().unwrap();
            let t = screens.entry(session.to_owned()).or_default();
            t.recheck = false;
            match state {
                ScreenState::Working | ScreenState::Blocked => {
                    t.started = None;
                    t.idle_since = None;
                    t.fg = screen_activity(state);
                    false
                }
                ScreenState::Idle => {
                    if t.started.is_some_and(|s| s.elapsed() < UNSEEN_LIMIT) {
                        return None;
                    }
                    t.started = None;
                    let was_busy = busy(t.fg);
                    if was_busy {
                        match t.idle_since {
                            None => {
                                t.idle_since = Some(std::time::Instant::now());
                                return None;
                            }
                            Some(s) if s.elapsed() < IDLE_CONFIRM => return None,
                            Some(_) => {}
                        }
                    }
                    t.idle_since = None;
                    t.fg = AgentActivity::Idle;
                    was_busy
                }
            }
        };
        if ended {
            // Without the CLI's `Stop` the turn may have taken work it started with it (an
            // interrupted foreground subagent reports no end): drop that, and read the CLI's
            // own record again where there is one.
            let unstopped = {
                let mut all = self.background.lock().unwrap();
                let bg = all.entry(session.to_owned()).or_default();
                let unstopped = !bg.turn_ended;
                if unstopped {
                    for id in std::mem::take(&mut bg.this_turn) {
                        bg.running.remove(&id);
                    }
                    bg.turn_ended = true;
                }
                unstopped
            };
            if unstopped && let Some(t) = self.screens.lock().unwrap().get_mut(session) {
                t.unstopped_end = true;
            }
        }
        Some(self.combined(session))
    }

    /// `session`'s CLI was given a prompt it starts on by itself (its command line): until it
    /// works (or [`EXPECT_LIMIT`] passed) its turn is not over.
    pub fn expect_turn(&self, session: &str) {
        self.expecting
            .lock()
            .unwrap()
            .insert(session.to_owned(), std::time::Instant::now());
    }

    /// `session` was given a prompt it has not started on yet. Forgotten after
    /// [`EXPECT_LIMIT`]: a CLI that never reports working must not hold a wait for good.
    pub fn expecting(&self, session: &str) -> bool {
        let mut m = self.expecting.lock().unwrap();
        match m.get(session) {
            Some(t) if t.elapsed() < EXPECT_LIMIT => true,
            Some(_) => {
                m.remove(session);
                false
            }
            None => false,
        }
    }

    /// `session`'s screen is read again even if unchanged ([`BridgeState::screen_says`]): an
    /// idle screen waits for its confirmation, a turn's start was not shown for
    /// [`UNSEEN_LIMIT`], or its `Stop` came.
    pub fn screen_overdue(&self, session: &str) -> bool {
        self.screens.lock().unwrap().get(session).is_some_and(|t| {
            t.recheck
                || t.idle_since.is_some()
                || t.started.is_some_and(|s| s.elapsed() >= UNSEEN_LIMIT)
        })
    }

    /// Test hook: `session`'s turn start and idle screen came `by` earlier.
    #[cfg(test)]
    fn backdate(&self, session: &str, by: Duration) {
        if let Some(t) = self.screens.lock().unwrap().get_mut(session) {
            if let Some(s) = t.started.as_mut() {
                *s -= by;
            }
            if let Some(s) = t.idle_since.as_mut() {
                *s -= by;
            }
        }
    }

    /// A hook of `session`'s CLI arrived since its process started.
    pub fn is_hooked(&self, session: &str) -> bool {
        self.hooked.lock().unwrap().contains(session)
    }

    /// Set a session's agent activity; `true` when it changed.
    pub fn set_activity(&self, session: &str, a: AgentActivity) -> bool {
        if a == AgentActivity::Working {
            self.expecting.lock().unwrap().remove(session);
        }
        // Idle or working again: what it waited for is over. (Unknown: nothing was read; a
        // hook may say what it waits for before its screen shows the dialog.)
        if matches!(a, AgentActivity::Working | AgentActivity::Idle) {
            self.needs.lock().unwrap().remove(session);
        }
        let mut m = self.activity.lock().unwrap();
        let old = m.insert(session.to_owned(), a).unwrap_or_default();
        old != a
    }

    /// Does `token` belong to `session`?
    pub fn check(&self, session: &str, token: &str) -> bool {
        !token.is_empty()
            && self
                .tokens
                .lock()
                .unwrap()
                .get(session)
                .is_some_and(|t| t == token)
    }

    /// Forget a session's token (deleted session).
    pub fn forget(&self, session: &str) {
        self.tokens.lock().unwrap().remove(session);
        // A deleted holder hands the access back to the folder's owner.
        self.leases.lock().unwrap().retain(|_, h| h != session);
        self.queue.lock().unwrap().remove(session);
        self.reset(session);
    }

    /// Register an app call to `to` (`None`: any app): its request id, the asked connections
    /// still there and the receiver of what it hears.
    fn begin(&self, to: Option<Vec<u64>>) -> (u64, Option<Vec<u64>>, mpsc::UnboundedReceiver<Heard>) {
        let apps = self.apps.lock().unwrap();
        let to = to.map(|t| {
            t.into_iter()
                .filter(|c| apps.list.iter().any(|a| a.conn == *c))
                .collect::<Vec<_>>()
        });
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::unbounded_channel();
        self.pending.lock().unwrap().insert(id, Waiting { to: to.clone(), tx });
        (id, to, rx)
    }

    fn end(&self, id: u64) {
        self.pending.lock().unwrap().remove(&id);
    }

    /// An app's answer (`agent.reply`) from connection `conn`; answers of connections not
    /// asked and to requests that ended are ignored.
    pub fn reply(&self, id: u64, conn: u64, result: Result<String, String>) {
        if let Some(w) = self.pending.lock().unwrap().get(&id)
            && w.to.as_ref().is_none_or(|t| t.contains(&conn))
        {
            let _ = w.tx.send(Heard::Answer(conn, result));
        }
    }

    /// Is app connection `conn` asked request `id` (its `Notify::AgentRequest` goes to it)?
    pub fn addressed(&self, id: u64, conn: u64) -> bool {
        self.pending
            .lock()
            .unwrap()
            .get(&id)
            .is_some_and(|w| w.to.as_ref().is_none_or(|t| t.contains(&conn)))
    }

    /// An app connected (`token`: its resume token, which keeps its number across reconnects):
    /// its connection id.
    pub fn app_connected(&self, token: &str) -> u64 {
        let mut apps = self.apps.lock().unwrap();
        apps.next_conn += 1;
        let conn = apps.next_conn;
        let next = apps.numbers.len() as u32 + 1;
        if apps.numbers.len() > 10_000 {
            apps.numbers.clear();
        }
        let number = *apps.numbers.entry(token.to_owned()).or_insert(next);
        // A reconnect of the same app may arrive before its old connection's end.
        apps.list.retain(|a| a.number != number);
        apps.list.push(AppClient { conn, number, input: None });
        conn
    }

    /// An app connection closed: questions waiting for it stop waiting.
    pub fn app_left(&self, conn: u64) {
        let mut apps = self.apps.lock().unwrap();
        apps.list.retain(|a| a.conn != conn);
        for w in self.pending.lock().unwrap().values() {
            if w.to.as_ref().is_some_and(|t| t.contains(&conn)) {
                let _ = w.tx.send(Heard::Left(conn));
            }
        }
    }

    /// The user typed in app connection `conn`.
    pub fn app_input(&self, conn: u64) {
        if let Some(a) = self.apps.lock().unwrap().list.iter_mut().find(|a| a.conn == conn) {
            a.input = Some(std::time::Instant::now());
        }
    }

    /// The connected apps as (connection, number), the one the user typed in last first, then
    /// the others in connection order.
    pub fn apps_by_use(&self) -> Vec<(u64, u32)> {
        let apps = self.apps.lock().unwrap();
        let mut list: Vec<&AppClient> = apps.list.iter().collect();
        // Stable: equal (no input) keep the connection order.
        list.sort_by_key(|a| std::cmp::Reverse(a.input));
        list.iter().map(|a| (a.conn, a.number)).collect()
    }

    /// The connection of the app with `number`, if connected.
    pub fn app_conn(&self, number: u32) -> Option<u64> {
        self.apps.lock().unwrap().list.iter().find(|a| a.number == number).map(|a| a.conn)
    }

    /// The number of the app on connection `conn`.
    pub fn app_number(&self, conn: u64) -> Option<u32> {
        self.apps.lock().unwrap().list.iter().find(|a| a.conn == conn).map(|a| a.number)
    }
}

/// A provider's hook event on the wire.
pub fn wire_event(e: HookEvent) -> AgentHookEvent {
    match e {
        HookEvent::SessionStart { conversation, transcript } => {
            AgentHookEvent::SessionStart { conversation, transcript }
        }
        HookEvent::PromptSubmitted { prompt } => AgentHookEvent::PromptSubmitted { prompt },
        HookEvent::Stopped => AgentHookEvent::Stopped,
        HookEvent::NeedsInput { permission } => AgentHookEvent::NeedsInput { permission },
        HookEvent::PreTool(ToolUse::Edit { tool, paths }) => AgentHookEvent::PreEdit { tool, paths },
        HookEvent::PreTool(ToolUse::Shell { tool, command, cwd }) => {
            AgentHookEvent::PreShell { tool, command, cwd }
        }
        HookEvent::PreTool(ToolUse::Other { tool }) => AgentHookEvent::PreTool { tool },
        HookEvent::BackgroundStarted { id } => AgentHookEvent::BackgroundStarted { id },
        HookEvent::BackgroundEnded { id } => AgentHookEvent::BackgroundEnded { id },
        HookEvent::StoppedRunning { background } => AgentHookEvent::StoppedRunning { background },
    }
}

/// The bridge's tools.
pub fn tools() -> Vec<AgentTool> {
    let mut all = core_tools();
    // Browser control (`docs/browser-control.md`).
    all.extend(crate::service::browser::tools());
    // 원격(SSH) sessions' remote files and commands (`docs/ssh-workspace.md`).
    all.extend(crate::service::remote_tools::tools());
    // A folder behind a prefix opened in the explorer, with the user's approval (`docs/via.md`).
    all.extend(crate::service::via_roots::tools());
    // A file shown in the app's editor (`docs/open-file.md`).
    all.extend(crate::service::open_file::tools());
    all
}

/// The tools offered to one session's agent: the remote tools only to a 원격(SSH) session.
pub fn tools_for(remote: bool) -> Vec<AgentTool> {
    let mut all = tools();
    if !remote {
        all.retain(|t| !crate::service::remote_tools::ALL.contains(&t.name.as_str()));
    }
    all
}

fn core_tools() -> Vec<AgentTool> {
    vec![
        AgentTool {
            name: TOOL_SESSION.into(),
            description: "Describe this Meninx session: id, title, agent, mode (workspace or \
                          original repository), its folder, and every repository with its \
                          worktree folder, branch and base branch. Also `ui`: what the user \
                          looks at in Meninx right now (`active_tab`: the detail tab in use, a \
                          file with its path and cursor line; `explorer_selection`: the files \
                          and folders selected in the explorer; `reported_secs_ago`), `null` \
                          when no Meninx window shows this session. Call it when the user says \
                          \"this file\" or \"the selected files\" without naming them."
                .into(),
            input_schema: r#"{"type":"object","properties":{},"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_SHOW_MESSAGE.into(),
            description: "Show a short message to the user in this session's Meninx panel (a \
                          notice that disappears after a few seconds). Fails when no Meninx \
                          window is open."
                .into(),
            input_schema: r#"{"type":"object","properties":{"message":{"type":"string","description":"The text to show (one or two sentences)."}},"required":["message"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_LIST_RELATED.into(),
            description: "List this session's related sessions: its parent, its children and its \
                          siblings, with id, title, relation, whether it shares the parent's \
                          folder, whether it runs, what its agent is doing, and its repositories \
                          (branch, folder). For a bot: every session (its workers marked \
                          `worker`); for every session also the bots (relation `bot`), which it can \
                          message with meninx_send_to_session to report back."
                .into(),
            input_schema: r#"{"type":"object","properties":{},"additionalProperties":false}"#.into(),
        },
        AgentTool {
            name: TOOL_CREATE_CHILD.into(),
            description: "Create and start a child session of this session. It runs this \
                          session's agent unless `agent` (a provider id such as `claude` or \
                          `codex`), `account` (an account name of that agent, `default` = the \
                          CLI's own login) or `profile` (a profile name) say otherwise. \
                          `shared: true` works in this session's folder and worktrees (for \
                          reviews, research, questions); otherwise the child gets its own \
                          worktrees of `repos` (default: all of this session's), each branched \
                          from this session's branch, to work in parallel; merge it back later \
                          with meninx_merge_child. `prompt` is typed into the child when its agent \
                          is ready; wait for it to finish with meninx_wait_session. Children go \
                          at most two levels below the first session. Called by a bot: a new \
                          top-level worker session with its own workspace, `repos` being names \
                          of registered repositories (default: none)."
                .into(),
            input_schema: r#"{"type":"object","properties":{"title":{"type":"string"},"shared":{"type":"boolean"},"repos":{"type":"array","items":{"type":"string"},"description":"Repository names of this session."},"prompt":{"type":"string","description":"The child's first task."},"agent":{"type":"string","description":"Provider id; default: this session's."},"account":{"type":"string","description":"Account of that agent; default: this session's (same agent) or its first account."},"profile":{"type":"string","description":"Profile (configuration) name; default: this session's."}},"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_ADD_TARGETS.into(),
            description: "Add work targets to this session, when the work needs another \
                          repository or folder (they are listed in meninx_session and in this \
                          session's guidance; nothing is ever removed). Each target is one of: \
                          `{\"kind\":\"worktree\",\"repo\":<registered repository name>,\"base\":<branch, \
                          optional>}` (a worktree in this session's folder on its branch, made \
                          in the background), `{\"kind\":\"original\",\"repo\":<name>}` (the \
                          repository's own checkout, worked on in place), `{\"kind\":\"folder\",\
                          \"path\":<absolute folder on this machine, or \"pc\" for every drive>}`, \
                          `{\"kind\":\"ssh\",\"host\":<SSH host>,\"path\":<absolute folder there>,\
                          \"via\":<command prefix such as `docker exec -i app`, optional: a folder \
                          inside a container>}`. A repository is a worktree or an original, not \
                          both. Worktrees are added at once; the other kinds give access to the \
                          user's own files, so the user is asked first. The guidance file is \
                          rewritten for the next start; read the targets back with \
                          meninx_session."
                .into(),
            input_schema: r#"{"type":"object","properties":{"targets":{"type":"array","minItems":1,"items":{"type":"object","properties":{"kind":{"type":"string","enum":["worktree","original","folder","ssh"]},"repo":{"type":"string"},"base":{"type":"string"},"path":{"type":"string"},"host":{"type":"string"},"via":{"type":"string"}},"required":["kind"],"additionalProperties":false}}},"required":["targets"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_GROUP.into(),
            description: "Put top-level sessions (sessions without a parent) under a new parent \
                          session, when the user asks to group them. `sessions`: their ids or \
                          exact titles; include this session's own id to put it there too. The \
                          new parent is a new worktree session of the sessions' repositories \
                          (each from its default base branch); the sessions of any kind \
                          (worktrees, original repositories, a folder, an SSH folder; not a \
                          bot) keep their folders, branches and conversations and only become \
                          its children, so it can merge their branches (meninx_merge_child). It \
                          runs this session's agent unless `agent`, `account` or `profile` say \
                          otherwise; `prompt` is its first task. Sessions other than this one \
                          need the user's approval. Sessions with grandchildren cannot be \
                          grouped (families go at most two levels below the first session)."
                .into(),
            input_schema: r#"{"type":"object","properties":{"sessions":{"type":"array","minItems":1,"items":{"type":"string"},"description":"Session ids or exact titles of top-level sessions."},"title":{"type":"string","description":"The new parent's title; default: the sessions' titles joined."},"prompt":{"type":"string","description":"The new parent's first task."},"agent":{"type":"string","description":"Provider id; default: this session's."},"account":{"type":"string","description":"Account of that agent; default: this session's (same agent) or its first account."},"profile":{"type":"string","description":"Profile (configuration) name; default: this session's."}},"required":["sessions"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_SEND.into(),
            description: "Send a message to a related session (parent, child or sibling; see \
                          meninx_list_related_sessions), marked as coming from this session. \
                          `mode`: `queue` (default) types it in at once when that agent is \
                          idle, else when its current turn ends; when that session waits for \
                          you (meninx_wait_session), its wait returns with the message instead; `steer` types it in now, \
                          also during its turn (its agent sees it while working); `interrupt` \
                          stops its current turn first, then types it in. `steer` and \
                          `interrupt` ask the user for approval first. A session that is not \
                          running (a bot too) is started by the message (`woken` in the \
                          result): it resumes its conversation and gets the message when it \
                          is ready, so send it even when the session shows as stopped. Check \
                          or cancel waiting messages with meninx_sent_messages."
                .into(),
            input_schema: r#"{"type":"object","properties":{"session":{"type":"string","description":"The session id."},"message":{"type":"string"},"mode":{"type":"string","enum":["queue","steer","interrupt"],"description":"Default queue."}},"required":["session","message"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_READ_SESSION.into(),
            description: "Read the recent conversation of a related session (parent, child or \
                          sibling): user prompts, the agent's answers, tool calls and results \
                          (long ones shortened). Works for agents whose transcripts Meninx can read \
                          (Claude Code)."
                .into(),
            input_schema: r#"{"type":"object","properties":{"session":{"type":"string","description":"The session id."},"limit":{"type":"integer","description":"The last N entries (default 30, at most 200)."}},"required":["session"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_SENT_MESSAGES.into(),
            description: "Messages this session sent with meninx_send_to_session that are still \
                          waiting to be typed in (`list`, the default), or drop one (`cancel` \
                          {id})."
                .into(),
            input_schema: r#"{"type":"object","properties":{"action":{"type":"string","enum":["list","cancel"]},"id":{"type":"integer","description":"The message id, for cancel."}},"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_WAIT.into(),
            description: "Wait until related sessions (e.g. the children you gave work) are done \
                          with their turn, instead of checking meninx_list_related_sessions \
                          again and again. A session is done when its agent is idle with no \
                          message of yours still waiting to be typed in, waits for the user \
                          (a permission or a question: `needs_input`; the user answers it in \
                          Meninx), or is not running. A prompt just sent or given at creation \
                          counts as work until the agent finishes it. `mode`: `all` (default) \
                          returns when every session is done, `any` when the first one is. \
                          `timeout` in seconds (default 600, at most 1800; shorter when your \
                          CLI ends tool calls sooner): on `timed_out` call again to keep \
                          waiting. A message one of these sessions sends you \
                          (meninx_send_to_session) ends the wait at once and comes in the \
                          result's `messages`, also one sent before the wait began: it is \
                          their report, and it is given to you only there, never typed in \
                          again. A session still working after its message (`done` false) \
                          may send more: wait again for it. meninx_read_session shows more \
                          of what a session did."
                .into(),
            input_schema: r#"{"type":"object","properties":{"sessions":{"type":"array","minItems":1,"items":{"type":"string"},"description":"Related session ids (meninx_list_related_sessions)."},"mode":{"type":"string","enum":["all","any"],"description":"Default all."},"timeout":{"type":"integer","description":"Seconds, default 600, at most 1800."}},"required":["sessions"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_TERMINAL_LIST.into(),
            description: "List the user's terminals of this session (the ones in Meninx's terminal \
                          panel, not your own): id, title, command, folder, state, and the TCP \
                          ports their processes listen on. `session`: a related session's \
                          terminals instead (read only)."
                .into(),
            input_schema: r#"{"type":"object","properties":{"session":{"type":"string","description":"A related session's id (default: this session)."}},"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_TERMINAL_READ.into(),
            description: "Read a terminal of this session or of a related session: its visible \
                          screen as text and up to `lines` earlier lines that scrolled above it \
                          (default 50, at most 2000; 0 = the screen only)."
                .into(),
            input_schema: r#"{"type":"object","properties":{"terminal":{"type":"string","description":"The terminal id (meninx_terminal_list)."},"lines":{"type":"integer","description":"Scrollback lines above the screen (default 50)."}},"required":["terminal"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_TERMINAL_INPUT.into(),
            description: "Type into one of this session's terminals: `text` as typed (a line \
                          break presses Enter), then `keys` by name (enter, tab, esc, \
                          backspace, up, down, left, right, home, end, pageup, pagedown, \
                          f1-f12, ctrl+c, alt+f, shift+tab, a single character, ...). The user \
                          is asked to allow it first. Ctrl+C stops a running command: it is \
                          input too. Read the result with meninx_terminal_read."
                .into(),
            input_schema: r#"{"type":"object","properties":{"terminal":{"type":"string","description":"The terminal id (meninx_terminal_list)."},"text":{"type":"string"},"keys":{"type":"array","items":{"type":"string"},"description":"Key names pressed after the text, e.g. [\"enter\"] or [\"ctrl+c\"]."}},"required":["terminal"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_MERGE_CHILD.into(),
            description: "Merge a child session's committed work into this session's worktrees \
                          (per repository: merged, up to date, conflicts left in progress for \
                          you to resolve and commit, or failed with nothing changed). Always a \
                          merge commit, so git knows the child's work is merged and its later \
                          merges do not conflict with it: do not squash, cherry-pick or copy a \
                          child's work in yourself. Uncommitted work is not merged."
                .into(),
            input_schema: r#"{"type":"object","properties":{"child":{"type":"string","description":"The child session's id."}},"required":["child"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_REQUEST_WRITE.into(),
            description: "In a folder shared with other sessions, only the session holding its \
                          write access may edit files (edits of the others are refused). Ask \
                          for it here: granted at once when the holder is not working, else \
                          refused (ask the holder with meninx_send_to_session, or work in a \
                          separate child session)."
                .into(),
            input_schema: r#"{"type":"object","properties":{},"additionalProperties":false}"#.into(),
        },
        AgentTool {
            name: TOOL_RELEASE_WRITE.into(),
            description: "Give the shared folder's write access back to the folder's owner \
                          when you are done editing."
                .into(),
            input_schema: r#"{"type":"object","properties":{},"additionalProperties":false}"#.into(),
        },
        AgentTool {
            name: TOOL_WIDGET.into(),
            description: "Widgets: small web apps (HTML/JS, any framework) you draft in this \
                          session's folder and register once; then every session can open \
                          them as a tab next to the terminal. `guide`: how to build one \
                          (folder, widget.json, the window.meninx API: Meninx tools and stored \
                          data). `list`: registered widgets and this session's drafts. \
                          `register` {widget}: register or update a draft (the user is asked \
                          first for a new widget, another session's widget or changed \
                          tools). `unregister` {widget}: remove one this session registered. \
                          `open` / `close` {widget}: show or close a registered widget here \
                          (open again to reload it after registering changes)."
                .into(),
            input_schema: r#"{"type":"object","properties":{"action":{"type":"string","enum":["guide","list","register","unregister","open","close"]},"widget":{"type":"string","description":"The widget id (its folder name), for register / unregister / open / close."}},"required":["action"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_CANVAS.into(),
            description: "Show the user a canvas (캔버스; a preview / 미리보기) in a Meninx tab next to your \
                          terminal (no approval needed): a UI mock-up, a screen or layout \
                          draft, a chart, a diagram, a report, a page or an image. Use it \
                          instead of drawing ASCII mock-ups in the terminal. `kind` `html` / `markdown` with `content` (a page you write, \
                          Markdown rendered), `file` with `path` (an HTML page, Markdown file or \
                          image inside this session's folder), `url` with `url` (a web page, \
                          e.g. your dev server). The same `id` (default: from the title) \
                          replaces the canvas and reloads its tab. With `events` (prompt / \
                          queue) an HTML page can send you what the user does in it \
                          (`meninx.canvas.send`); `events` {id?, wait_ms?} reads queued ones. \
                          A renderer of the session's profile as `kind` draws the `content` \
                          you send (`renderers` lists them). `guide`: details; `list`; \
                          `close` {id}."
                .into(),
            input_schema: r#"{"type":"object","properties":{"action":{"type":"string","enum":["show","guide","list","close","events","renderers"],"description":"Default show."},"renderer":{"type":"string","description":"guide: a renderer's own guide."},"events":{"type":"string","enum":["off","prompt","queue"],"description":"show, HTML pages: how events the page sends reach you (default off: the page has no Meninx API)."},"wait_ms":{"type":"integer","description":"events: wait up to this long for one (at most 600000)."},"title":{"type":"string","description":"The tab's title (show)."},"kind":{"type":"string","description":"html, markdown, file, url, or a renderer of this session's profile."},"content":{"description":"HTML or Markdown text (kind html / markdown); a renderer's content (a string, or any JSON value for renderers that take JSON)."},"path":{"type":"string","description":"A file inside the session folder (relative to it or absolute), or by absolute path inside one of the session's repositories (kind file)."},"url":{"type":"string","description":"An http(s) address (kind url)."},"id":{"type":"string","description":"1-40 of a-z, 0-9 and -; the same id replaces the canvas."}},"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_PROFILE_GET.into(),
            description: "Read this session's profile: the skills, MCP servers and \
                          instructions Meninx gives every session started with it (the place to add \
                          an MCP server or a skill, not the agent CLI's own config) and its memory \
                          (`memory/<topic>.md`). Without `path`: its name, its files with their \
                          revisions (`rev`), the instructions text, the skills and the memory \
                          topics. With `path`: that file's text and revision (the current one, \
                          also for memory written after this session started). Change it with \
                          meninx_profile_edit."
                .into(),
            input_schema: r#"{"type":"object","properties":{"path":{"type":"string","description":"A file of the profile, e.g. instructions.md, mcp/docs.json, skills/pdf-tools/SKILL.md, memory/deploy.md."}},"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_PROFILE_EDIT.into(),
            description: "Change this session's profile so later sessions benefit: \
                          add or fix a skill, an instruction, an MCP server (the way to add an MCP \
                          server in Meninx: not `claude mcp add` or the CLI's config files). Applied \
                          at once (no approval); the user is notified and can undo it in the \
                          profile's history. Sessions see it when they start next. Other sessions \
                          may edit the same profile, so every operation is checked against the \
                          file as it is now: `patch` replaces `old` (must occur exactly once) with \
                          `new` (preferred for small changes); `write` writes a whole file (`rev` \
                          from meninx_profile_get to replace one, no `rev` to create one); `delete` \
                          removes a file or a whole skill (`skills/<name>`, with its SKILL.md's \
                          `rev`). All operations apply or none does; when one no longer fits you \
                          get the file's current text: apply your change to that and call again. \
                          Files: instructions.md; mcp/<name>.json ({\"command\": \"...\", \
                          \"args\": [...], \"env\": [[\"KEY\", \"value\"]]}: a local stdio server \
                          only; a remote HTTP server goes through a local proxy such as `npx -y \
                          mcp-remote <url> --header \"Authorization:${AUTH}\"` with `AUTH` in \
                          `env`); skills/<name>/SKILL.md (front matter `name` and `description`, \
                          then instructions) and files it refers to; memory/<topic>.md (front \
                          matter `name` and a one-line `description`, then the facts; at most 16 \
                          KiB; never a secret's value); hooks/<file> (a bot profile's signal \
                          hook: the scripts its hook command runs; after a change the hook does \
                          not run until the user allows it again on the bot's profile page, so \
                          say so). A token or password of an MCP server \
                          goes in as `${secret:NAME}` in `args` or an `env` value (e.g. `env` \
                          [[\"AUTH\", \"Bearer ${secret:API_TOKEN}\"]]): a profile secret (see \
                          meninx_profile_secret) Meninx fills in at launch, so the profile's \
                          committed files hold only its name; a server whose secret is missing \
                          is left out. `reason`: one line for the user, what changed \
                          and why."
                .into(),
            input_schema: r#"{"type":"object","properties":{"reason":{"type":"string","description":"One line: what you changed and why (shown to the user and kept in the history)."},"ops":{"type":"array","minItems":1,"items":{"type":"object","properties":{"op":{"type":"string","enum":["patch","write","delete"]},"path":{"type":"string"},"old":{"type":"string","description":"patch: the exact text to replace (unique in the file)."},"new":{"type":"string","description":"patch: its replacement."},"content":{"type":"string","description":"write: the whole file."},"rev":{"type":"string","description":"write (replacing) / delete: the revision you read."}},"required":["op","path"],"additionalProperties":false}}},"required":["reason","ops"],"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_PROFILE_SECRET.into(),
            description: "The profile's secrets (passwords, tokens, keys): kept outside the \
                          profile's files and history, set as environment variables in every \
                          session of the profile from its next start; values are never shown. \
                          `list`: the names. `import` {file, keys: [{key, name?}]}: copy values \
                          from the user's env file (`KEY=value` lines; absolute path) without \
                          reading them yourself (preferred: the value never passes through you); \
                          `name` renames, required when the key is no valid variable name (e.g. \
                          `249_PASSWORD` -> `SERVER_249_PASSWORD`). `set` {name, value}: only for \
                          a value the user gave you. `delete` {name}. Names: a letter or _, then \
                          letters, digits, _. Use a secret as `$NAME` in commands; never print \
                          it or write it into files, commits or memory (memory names the variable)."
                .into(),
            input_schema: r#"{"type":"object","properties":{"action":{"type":"string","enum":["list","set","import","delete"],"description":"Default list."},"name":{"type":"string","description":"set / delete: the variable's name."},"value":{"type":"string","description":"set: the value (one line)."},"file":{"type":"string","description":"import: absolute path of the env file."},"keys":{"type":"array","items":{"type":"object","properties":{"key":{"type":"string","description":"The key in the file."},"name":{"type":"string","description":"The variable's name (default: the key)."}},"required":["key"],"additionalProperties":false},"description":"import: the keys to copy."}},"additionalProperties":false}"#
                .into(),
        },
        AgentTool {
            name: TOOL_SYNC_PARENT.into(),
            description: "Merge the parent session's newer commits into this child session's \
                          worktrees (same results as meninx_merge_child)."
                .into(),
            input_schema: r#"{"type":"object","properties":{},"additionalProperties":false}"#.into(),
        },
    ]
}

fn ok(text: impl Into<String>) -> AgentToolResult {
    AgentToolResult {
        text: text.into(),
        is_error: false,
        image: None,
    }
}

fn err(text: impl Into<String>) -> AgentToolResult {
    AgentToolResult {
        text: text.into(),
        is_error: true,
        image: None,
    }
}

/// `meninx_session`'s answer (without `ui`, what the app shows: `service/open_file.rs`).
pub fn session_json(s: &SessionInfo) -> String {
    serde_json::to_string_pretty(&session_value(s)).expect("json")
}

/// [`session_json`] as a value: the session folder and every work target by kind
/// (`docs/work-targets.md`).
pub fn session_value(s: &SessionInfo) -> serde_json::Value {
    use meninx_proto::TargetKind as K;
    let of = |k: K| s.repos.iter().filter(move |r| r.kind == k);
    let repos: Vec<serde_json::Value> = s
        .repos
        .iter()
        .filter(|r| matches!(r.kind, K::Worktree | K::Original))
        .map(|r| {
            let mut v = serde_json::json!({
                "name": r.name,
                "folder": r.path,
                "branch": r.branch,
                "base": r.base,
            });
            if r.kind == K::Original {
                v["original"] = serde_json::json!(true);
                v["note"] = serde_json::json!("the repository's own checkout, worked on in place: no worktree, no branch of this session");
            }
            v
        })
        .collect();
    let mut v = serde_json::json!({
        "id": s.id,
        "title": s.title,
        "agent": s.provider,
        "mode": match s.mode {
            meninx_proto::SessionMode::Workspace => "workspace",
            meninx_proto::SessionMode::OriginalRepo => "original-repo",
            meninx_proto::SessionMode::Bot => "bot",
            meninx_proto::SessionMode::Path => "path",
        },
        "folder": s.root,
        "repositories": repos,
    });
    let dirs: Vec<&str> = of(K::Dir).map(|r| r.path.as_str()).collect();
    if !dirs.is_empty() {
        v["work_folders"] = serde_json::json!(dirs);
    }
    let remotes: Vec<serde_json::Value> = of(K::Remote)
        .filter_map(|r| r.remote.as_ref())
        .map(|r| {
            let mut x = serde_json::json!({
                "host": r.host,
                "path": r.path,
                "target": format!("{}:{}", r.host, r.path),
            });
            if let Some(via) = &r.via {
                x["via"] = serde_json::json!(via);
            }
            x
        })
        .collect();
    if !remotes.is_empty() {
        v["remote_folders"] = serde_json::json!(remotes);
        v["remote_tools"] = serde_json::json!(crate::service::remote_tools::ALL);
        v["remote_note"] = serde_json::json!(
            "Remote folders are on SSH hosts: use the meninx_remote_* tools for their files and commands (the first folder by default; `host` and `via` pick another); this PC's file tools and shell do not reach them."
        );
    }
    if s.folder_only {
        v["note"] = serde_json::json!("no work target: this session works in its folder only (meninx_add_work_targets adds some)");
    }
    v
}

/// Carry out a tool call of `session`'s agent. `info` resolves the session (blocking); `apps`
/// tells whether an app is connected and `notify` hands a request to the apps.
pub async fn call(
    state: &BridgeState,
    session: &str,
    tool: &str,
    args: &str,
    info: impl FnOnce() -> Result<SessionInfo, ProtoError>,
    apps: bool,
    notify: impl Fn(Notify),
) -> AgentToolResult {
    let args: serde_json::Value = match serde_json::from_str(if args.trim().is_empty() {
        "{}"
    } else {
        args
    }) {
        Ok(v) => v,
        Err(e) => return err(format!("invalid arguments: {e}")),
    };
    match tool {
        TOOL_SESSION => match info() {
            Ok(s) => ok(session_json(&s)),
            Err(e) => err(format!("session not available: {e}")),
        },
        TOOL_SHOW_MESSAGE => {
            let Some(message) = args
                .get("message")
                .and_then(|m| m.as_str())
                .map(str::trim)
                .filter(|m| !m.is_empty())
            else {
                return err("`message` is required");
            };
            let args = serde_json::json!({ "message": message }).to_string();
            if !apps {
                return err(NO_WINDOW);
            }
            // A window that does not show the session declines: another may.
            let to = state.apps_by_use().into_iter().map(|(c, _)| c).collect();
            match ask_apps(state, session, tool, args, to, Wait::FirstOk, notify, Some(APP_TIMEOUT)).await {
                Ok(mut a) => match a.pop() {
                    Some((_, Ok(text))) => ok(text),
                    Some((_, Err(e))) => err(e),
                    None => err(GONE),
                },
                Err(why) => err(why),
            }
        }
        _ => err(format!("unknown tool `{tool}`")),
    }
}

/// Hand a tool call to the connected apps (`Notify::AgentRequest`) and wait for the first
/// answer (`agent.reply`), at most [`APP_TIMEOUT`]. `apps`: an app is connected.
pub async fn ask_app(
    state: &BridgeState,
    session: &str,
    tool: &str,
    args: String,
    apps: bool,
    notify: impl Fn(Notify),
) -> AgentToolResult {
    ask_app_within(state, session, tool, args, || apps, notify, Some(APP_TIMEOUT)).await
}

/// The longest any question waits, even "until answered": below the CLIs' `PreToolUse` hook
/// limit ([`meninx_agents::hooks::TOOL_HOOK_SECS`]), so Meninx's refusal arrives before the CLI gives
/// up on the hook (and runs the tool).
pub const MAX_ASK: Duration = Duration::from_secs(meninx_agents::hooks::TOOL_HOOK_SECS - 120);
/// How often a question without a time limit checks that an app is still connected.
const APPS_CHECK: Duration = Duration::from_secs(2);

/// [`ask_app`] waiting at most `timeout` (a question to the user takes longer). Asks every
/// app; the first answer wins.
pub async fn ask_app_within(
    state: &BridgeState,
    session: &str,
    tool: &str,
    args: String,
    apps: impl Fn() -> bool,
    notify: impl Fn(Notify),
    timeout: Option<Duration>,
) -> AgentToolResult {
    if !apps() {
        return err(NO_WINDOW);
    }
    match ask(state, session, tool, args, None, Wait::First, apps, notify, timeout).await {
        Ok(mut answers) => match answers.pop() {
            Some((_, Ok(text))) => ok(text),
            Some((_, Err(e))) => err(e),
            None => err(GONE),
        },
        Err(why) => err(why),
    }
}

/// Ask the app connections `to` (from [`BridgeState::apps_by_use`]) and wait as `wait`
/// says, at most `timeout` ([`MAX_ASK`] at most): the deciding answers as (connection,
/// answer), one for [`Wait::First`] / [`Wait::FirstOk`] (with `FirstOk` a failure only when
/// no app succeeded), each one that came for [`Wait::All`]. `Err`: [`NO_WINDOW`] (none of
/// them connected), [`TIMED_OUT`], [`GONE`].
#[allow(clippy::too_many_arguments)]
pub async fn ask_apps(
    state: &BridgeState,
    session: &str,
    tool: &str,
    args: String,
    to: Vec<u64>,
    wait: Wait,
    notify: impl Fn(Notify),
    timeout: Option<Duration>,
) -> Result<Vec<(u64, Result<String, String>)>, &'static str> {
    ask(state, session, tool, args, Some(to), wait, || true, notify, timeout).await
}

/// Ask the app connections `order` one after the other until one succeeds (a call that acts,
/// such as opening a tab, runs in one window only), within `timeout` for all of them: that
/// connection and its answer, else the first failure.
pub async fn ask_apps_in_turn(
    state: &BridgeState,
    session: &str,
    tool: &str,
    args: String,
    order: Vec<u64>,
    notify: impl Fn(Notify),
    timeout: Duration,
) -> Result<(u64, Result<String, String>), &'static str> {
    let start = tokio::time::Instant::now();
    let mut failed: Option<(u64, Result<String, String>)> = None;
    let mut why = NO_WINDOW;
    for conn in order {
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            why = TIMED_OUT;
            break;
        }
        match ask(state, session, tool, args.clone(), Some(vec![conn]), Wait::FirstOk, || true, &notify, Some(left)).await {
            Ok(mut a) => match a.pop() {
                Some(ok @ (_, Ok(_))) => return Ok(ok),
                Some(f) => {
                    failed.get_or_insert(f);
                }
                None => {}
            },
            Err(w) => {
                if w != NO_WINDOW {
                    why = w;
                }
            }
        }
    }
    failed.ok_or(why)
}

/// The question itself: `to` `None` asks every app ([`Wait::First`] only).
#[allow(clippy::too_many_arguments)]
async fn ask(
    state: &BridgeState,
    session: &str,
    tool: &str,
    args: String,
    to: Option<Vec<u64>>,
    wait: Wait,
    apps: impl Fn() -> bool,
    notify: impl Fn(Notify),
    timeout: Option<Duration>,
) -> Result<Vec<(u64, Result<String, String>)>, &'static str> {
    let (id, to, mut rx) = state.begin(to);
    // Still waited for (`None`: any app).
    let mut waiting: Option<Vec<u64>> = to;
    if waiting.as_ref().is_some_and(Vec::is_empty) {
        state.end(id);
        return Err(NO_WINDOW);
    }
    notify(Notify::AgentRequest {
        request: id,
        session: session.to_owned(),
        tool: tool.to_owned(),
        args,
    });
    let limit = timeout.unwrap_or(MAX_ASK).min(MAX_ASK);
    let start = tokio::time::Instant::now();
    let mut heard: Vec<(u64, Result<String, String>)> = Vec::new();
    // What the answers decide once nobody else is waited for.
    let settle = |heard: &mut Vec<(u64, Result<String, String>)>| -> Result<Vec<_>, &'static str> {
        match wait {
            Wait::All if !heard.is_empty() => Ok(std::mem::take(heard)),
            // `FirstOk`: no success came, the first failure says why.
            Wait::First | Wait::FirstOk if !heard.is_empty() => Ok(vec![heard.swap_remove(0)]),
            _ => Err(GONE),
        }
    };
    // Waits in steps: a question without a time limit gives up when the last app went (it
    // would wait for nobody).
    let r = loop {
        let left = limit.saturating_sub(start.elapsed());
        if left.is_zero() {
            break match settle(&mut heard) {
                Ok(a) => Ok(a),
                Err(_) => Err(TIMED_OUT),
            };
        }
        let conn = match tokio::time::timeout(left.min(APPS_CHECK), rx.recv()).await {
            Ok(Some(Heard::Answer(conn, answer))) => {
                let decides = match wait {
                    Wait::First => true,
                    Wait::FirstOk => answer.is_ok(),
                    Wait::All => false,
                };
                if decides {
                    break Ok(vec![(conn, answer)]);
                }
                heard.push((conn, answer));
                conn
            }
            Ok(Some(Heard::Left(conn))) => conn,
            Ok(None) => break Err(GONE),
            Err(_) if !apps() => break Err(GONE),
            Err(_) => continue,
        };
        if let Some(w) = waiting.as_mut() {
            w.retain(|c| *c != conn);
            if w.is_empty() {
                break settle(&mut heard);
            }
        }
    };
    state.end(id);
    notify(Notify::AgentRequestEnded {
        request: id,
        timed_out: r == Err(TIMED_OUT),
    });
    r
}

/// Why an app did not answer (also shown in the audit, `docs/approvals.md`).
pub const NO_WINDOW: &str = "no Meninx window is open";
pub const TIMED_OUT: &str = "the user did not answer in time";
pub const GONE: &str = "the Meninx window went away";

// ---------------------------------------------------------------- screen detection

/// How often running agent sessions' screens are read (only those whose output or title
/// changed since).
const SCREEN_TICK: Duration = Duration::from_millis(700);

/// Read the screens of a user's running agent sessions in the background (until the user
/// context goes away). Needs a tokio runtime (none: nothing is watched).
pub fn spawn_screen_watch(ctx: std::sync::Weak<crate::service::UserCtx>) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        let mut seen: HashMap<String, (u64, String)> = HashMap::new();
        let mut tick = tokio::time::interval(SCREEN_TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some(c) = ctx.upgrade() else {
                return;
            };
            seen = tokio::task::spawn_blocking(move || {
                c.screen_tick(&mut seen);
                seen
            })
            .await
            .unwrap_or_default();
        }
    });
}

/// A screen state as an activity.
pub fn screen_activity(s: ScreenState) -> AgentActivity {
    match s {
        ScreenState::Idle => AgentActivity::Idle,
        ScreenState::Working => AgentActivity::Working,
        ScreenState::Blocked => AgentActivity::NeedsInput,
    }
}

// ---------------------------------------------------------------- `meninx-server hook`

/// How long a hook waits for the daemon (a hook blocks the agent's tool call).
const HOOK_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a tool hook waits once connected: a write outside the session waits for the
/// user's answer (`docs/write-guard.md`; the daemon gives up first, [`MAX_ASK`]), and stops
/// before the CLI's own limit for the hook.
const TOOL_HOOK_TIMEOUT: Duration = Duration::from_secs(meninx_agents::hooks::TOOL_HOOK_SECS - 60);

/// `meninx-server hook --provider <id> <event>`: run by the agent CLI for one hook (stdin: the
/// CLI's hook input). The provider turns it into an event, the daemon answers, the provider
/// turns the answer into the CLI's output. Any failure is "no opinion" (exit 0, nothing
/// printed): a hook must never break the agent. Returns the exit code.
pub async fn run_hook(args: &[String]) -> i32 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let provider_id = args
        .iter()
        .position(|a| a == "--provider")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default();
    let event = args
        .iter()
        .skip(1)
        .rfind(|a| !a.starts_with("--") && **a != provider_id)
        .cloned()
        .unwrap_or_default();
    let mut input = Vec::new();
    let _ = tokio::io::stdin()
        .take(4 * 1024 * 1024)
        .read_to_end(&mut input)
        .await;
    let providers = match meninx_core::Paths::from_env() {
        Ok(p) => meninx_agents::Providers::load(&p.providers_dir()),
        Err(_) => meninx_agents::Providers::load(std::path::Path::new("")),
    };
    let Some(provider) = providers.get(&provider_id) else {
        return 0;
    };
    let Some(ev) = provider.parse_hook(&event, &input) else {
        return 0;
    };
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let decision = match (var(SESSION_ENV), var(TOKEN_ENV), var(SOCKET_ENV)) {
        (Some(s), Some(t), Some(k)) => {
            let tool = matches!(&ev, HookEvent::PreTool(ToolUse::Edit { .. } | ToolUse::Shell { .. }));
            let wait = if tool { TOOL_HOOK_TIMEOUT } else { HOOK_TIMEOUT };
            match tokio::time::timeout(HOOK_TIMEOUT, AgentLink::connect(&k, &s, &t)).await {
                Ok(link) => match tokio::time::timeout(wait, link.hook(wire_event(ev))).await {
                    Ok(Ok(Some(reason))) => HookDecision::Deny { reason },
                    // The daemon took longer than any question may (it gives up first): a write
                    // it may still be asking about does not run.
                    Err(_) if tool => HookDecision::Deny {
                        reason: "Meninx did not answer in time: do not retry or work around it; ask the user in your reply".into(),
                    },
                    _ => HookDecision::NoOpinion,
                },
                Err(_) => HookDecision::NoOpinion,
            }
        }
        _ => HookDecision::NoOpinion,
    };
    let reply = provider.hook_reply(&event, &decision);
    if !reply.stdout.is_empty() {
        let mut out = tokio::io::stdout();
        let _ = out.write_all(reply.stdout.as_bytes()).await;
        let _ = out.flush().await;
    }
    reply.exit_code
}

// ---------------------------------------------------------------- `meninx-server open-url`

/// How long `open-url` waits for a window to open the URL.
const OPEN_URL_WAIT: Duration = Duration::from_secs(15);

/// `meninx-server open-url <url>` (the `BROWSER` helper, `docs/remote-browser.md`): ask the
/// Meninx window showing this server to open `url` in a tab. Exit 0 when a window took it,
/// 1 otherwise (the reason on stderr). Uses the `MENINX_OPEN_*` variables of user terminals,
/// else the agent bridge's.
pub async fn run_open_url(args: &[String]) -> i32 {
    let Some(url) = args.get(1).map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()) else {
        eprintln!("usage: meninx-server open-url <url>");
        return 2;
    };
    let var = |k: &str| std::env::var(k).ok();
    let found = match (var(OPEN_SESSION_ENV), var(OPEN_TOKEN_ENV), var(OPEN_SOCKET_ENV)) {
        (Some(s), Some(t), Some(k)) if !t.is_empty() && !k.is_empty() => Some((s, t, k)),
        _ => match (var(SESSION_ENV), var(TOKEN_ENV), var(SOCKET_ENV)) {
            (Some(s), Some(t), Some(k)) if !s.is_empty() && !t.is_empty() => Some((s, t, k)),
            _ => None,
        },
    };
    let Some((session, token, socket)) = found else {
        eprintln!("meninx-server open-url: not in a Meninx terminal");
        return 1;
    };
    let call = async {
        let link = AgentLink::connect(&socket, &session, &token).await;
        let args = serde_json::json!({ "url": url }).to_string();
        link.call(meninx_proto::browser::OPEN_URL, &args).await
    };
    match tokio::time::timeout(OPEN_URL_WAIT, call).await {
        Ok(Ok(r)) if !r.is_error => 0,
        Ok(Ok(r)) => {
            eprintln!("meninx-server open-url: {}", r.text);
            1
        }
        Ok(Err(e)) => {
            eprintln!("meninx-server open-url: {e}");
            1
        }
        Err(_) => {
            eprintln!("meninx-server open-url: no answer from Meninx");
            1
        }
    }
}

/// `meninx.open_url` (from [`run_open_url`]): checked here, opened by an app. The apps are
/// asked one after the other, the one the user typed in last first, until one opens it: a
/// window on this machine declines, and only one window opens the tab.
pub async fn open_url(
    state: &BridgeState,
    session: &str,
    args: &str,
    notify: impl Fn(Notify),
) -> AgentToolResult {
    let url = serde_json::from_str::<serde_json::Value>(args)
        .ok()
        .and_then(|v| v.get("url").and_then(|u| u.as_str()).map(str::trim).map(str::to_owned))
        .unwrap_or_default();
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) || url.len() > 8192 {
        return err("only http(s) addresses up to 8 KiB are opened");
    }
    let args = serde_json::json!({ "url": url }).to_string();
    let wait = OPEN_URL_WAIT - Duration::from_secs(3);
    let order = state.apps_by_use().into_iter().map(|(c, _)| c).collect();
    match ask_apps_in_turn(state, session, meninx_proto::browser::OPEN_URL, args, order, notify, wait).await {
        Ok((_, Ok(text))) => ok(text),
        Ok((_, Err(e))) => err(e),
        Err(why) => err(why),
    }
}

// ---------------------------------------------------------------- `meninx-server mcp`

/// MCP protocol revision answered when the client asks for none we know.
const MCP_PROTOCOL: &str = "2025-06-18";

/// `meninx-server mcp`: a stdio MCP server (newline-delimited JSON-RPC 2.0) for the session in
/// [`SESSION_ENV`], connected to the daemon at [`SOCKET_ENV`] with [`TOKEN_ENV`]. Returns when
/// stdin closes.
pub async fn run_mcp_stdio() -> anyhow::Result<()> {
    use tokio::io::BufReader;

    let var =|k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (session, token, socket) = match (var(SESSION_ENV), var(TOKEN_ENV), var(SOCKET_ENV)) {
        (Some(s), Some(t), Some(k)) => (s, t, k),
        _ => anyhow::bail!(
            "{SESSION_ENV}, {TOKEN_ENV} and {SOCKET_ENV} must be set (run by a Meninx session)"
        ),
    };
    let link = Arc::new(AgentLink::connect(&socket, &session, &token).await);
    serve_mcp(BufReader::new(tokio::io::stdin()), tokio::io::stdout(), move |msg| {
        handle_mcp(link.clone(), msg)
    })
    .await
}

/// The MCP message loop: every message is handled as it comes, calls side by side. A call
/// that takes long (a wait, a question to the user) never holds back the next one: an agent
/// CLI moves a long call to the background and goes on calling tools (Claude Code after two
/// minutes), and those calls must not queue behind it. Answers go out in the order the calls
/// end. `notifications/cancelled` drops its call (no answer, as MCP asks; dropping the call
/// tells the daemon, see [`Asked`]). Returns when stdin closes; the calls still running are
/// dropped (nobody wants their answers).
async fn serve_mcp<R, W, F, Fut>(input: R, mut out: W, handle: F) -> anyhow::Result<()>
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    F: Fn(serde_json::Value) -> Fut,
    Fut: std::future::Future<Output = Option<serde_json::Value>> + Send + 'static,
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    async fn send<W: tokio::io::AsyncWrite + Unpin>(out: &mut W, v: &serde_json::Value) -> std::io::Result<()> {
        let mut text = v.to_string();
        text.push('\n');
        out.write_all(text.as_bytes()).await?;
        out.flush().await
    }

    let mut lines = input.lines();
    // The running calls, and those with a request id by that id (as JSON text) for a cancel.
    let mut calls = tokio::task::JoinSet::new();
    let mut running: HashMap<String, tokio::task::AbortHandle> = HashMap::new();
    loop {
        tokio::select! {
            // `Lines::next_line` is cancel safe: no line is lost when a call ends first.
            line = lines.next_line() => {
                let Some(line) = line? else {
                    // The client went away: nobody wants the answers.
                    return Ok(());
                };
                if line.trim().is_empty() {
                    continue;
                }
                let msg: serde_json::Value = match serde_json::from_str(&line) {
                    Ok(m) => m,
                    Err(e) => {
                        send(&mut out, &rpc_error(serde_json::Value::Null, -32700, &e.to_string())).await?;
                        continue;
                    }
                };
                if msg.get("method").and_then(|v| v.as_str()) == Some("notifications/cancelled") {
                    let call = msg.pointer("/params/requestId").and_then(|id| running.remove(&id.to_string()));
                    if let Some(call) = call {
                        call.abort();
                    }
                    continue;
                }
                let key = msg.get("id").map(|id| id.to_string());
                let call = handle(msg);
                let k = key.clone();
                let task = calls.spawn(async move { (k, call.await) });
                if let Some(k) = key {
                    running.insert(k, task);
                }
            }
            Some(ended) = calls.join_next() => {
                // `Err`: cancelled above (no answer), or the call panicked.
                let Ok((key, answer)) = ended else { continue };
                if let Some(k) = key {
                    running.remove(&k);
                }
                if let Some(a) = answer {
                    send(&mut out, &a).await?;
                }
            }
        }
    }
}

/// A tool result as MCP `tools/call` content: the text, then the image if there is one
/// (`{"type": "image", "data", "mimeType"}`).
pub fn mcp_content(r: AgentToolResult) -> serde_json::Value {
    let mut content = vec![serde_json::json!({"type": "text", "text": r.text})];
    if let Some(img) = r.image {
        content.push(serde_json::json!({"type": "image", "data": img.data, "mimeType": img.mime_type}));
    }
    serde_json::json!({"content": content, "isError": r.is_error})
}

fn rpc_error(id: serde_json::Value, code: i64, message: &str) -> serde_json::Value {
    serde_json::json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// One MCP message; `None` for notifications.
async fn handle_mcp(link: Arc<AgentLink>, msg: serde_json::Value) -> Option<serde_json::Value> {
    let id = msg.get("id").cloned()?;
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(serde_json::Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(MCP_PROTOCOL);
            Ok(serde_json::json!({
                "protocolVersion": asked,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": MCP_NAME, "version": meninx_proto::VERSION},
            }))
        }
        "ping" => Ok(serde_json::json!({})),
        "tools/list" => match link.tools().await {
            Ok(tools) => Ok(serde_json::json!({
                "tools": tools
                    .iter()
                    .map(|t| {
                        let schema: serde_json::Value = serde_json::from_str(&t.input_schema)
                            .unwrap_or_else(|_| serde_json::json!({"type": "object"}));
                        serde_json::json!({
                            "name": t.name,
                            "description": t.description,
                            "inputSchema": schema,
                        })
                    })
                    .collect::<Vec<_>>()
            })),
            Err(e) => Err((-32603, e)),
        },
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let r = match link.call(name, &args.to_string()).await {
                Ok(r) => r,
                Err(e) => err(e),
            };
            Ok(mcp_content(r))
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, m)) => rpc_error(id, code, &m),
    })
}

/// The bridge's connection to the daemon (an agent connection); its error text when the
/// daemon could not be reached or refused the token (reported by every tool call). Requests
/// run side by side: a task reads the answers and hands each to the request with its id.
struct AgentLink {
    conn: Result<meninx_proto::Mux, String>,
    answers: Arc<Mutex<Answers>>,
    next: AtomicU64,
}

/// The requests of an [`AgentLink`] that wait for their answer, by request id.
#[derive(Default)]
struct Answers {
    /// The connection ended: no answer comes any more.
    closed: bool,
    waiting: HashMap<u64, tokio::sync::oneshot::Sender<Result<meninx_proto::Response, String>>>,
}

/// A request of an [`AgentLink`] that waits for its answer. Dropped before the answer came
/// (the agent's CLI cancelled the call): no longer waited for, and for a tool call the daemon
/// is told, which stops a wait there (`AgentCancelCall`; its answer is not waited for).
struct Asked<'a> {
    link: &'a AgentLink,
    id: u64,
    call: bool,
    answered: bool,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        self.link.answers.lock().unwrap().waiting.remove(&self.id);
        if let (true, Ok(mux)) = (self.call, &self.link.conn) {
            let id = self.link.next.fetch_add(1, Ordering::Relaxed);
            let req = meninx_proto::Request::AgentCancelCall { call: self.id };
            let _ = mux.send_rpc(&meninx_proto::RpcMessage::Request { id, req }.encode());
        }
    }
}

const LINK_CLOSED: &str = "the Meninx server connection is closed";

impl AgentLink {
    async fn connect(socket: &str, session: &str, token: &str) -> Self {
        let answers = Arc::new(Mutex::new(Answers::default()));
        let conn = match Self::open(socket, session, token).await {
            Ok((mux, mut rx)) => {
                let answers = answers.clone();
                tokio::spawn(async move {
                    while let Some(msg) = rx.recv().await {
                        if let Ok(meninx_proto::RpcMessage::Response { id, result }) =
                            meninx_proto::RpcMessage::decode(&msg)
                        {
                            let asked = answers.lock().unwrap().waiting.remove(&id);
                            if let Some(asked) = asked {
                                let _ = asked.send(result.map_err(|e| e.to_string()));
                            }
                        }
                    }
                    let mut a = answers.lock().unwrap();
                    a.closed = true;
                    a.waiting.clear();
                });
                Ok(mux)
            }
            Err(e) => Err(format!("Meninx is not reachable: {e:#}")),
        };
        AgentLink {
            conn,
            answers,
            next: AtomicU64::new(2),
        }
    }

    async fn open(
        socket: &str,
        session: &str,
        token: &str,
    ) -> anyhow::Result<(meninx_proto::Mux, meninx_proto::RpcReceiver)> {
        use meninx_proto::{AgentHello, Hello, MuxConfig, PROTO_VERSION, Request, Response, Role, RpcMessage};
        let io = crate::daemon::connect(socket).await?;
        let (mux, mut rx) = meninx_proto::Mux::new(io, MuxConfig::new(Role::Client));
        let hello = Request::Hello(Hello {
            proto_version: PROTO_VERSION,
            client_version: format!("meninx-server-mcp {}", meninx_proto::VERSION),
            resume: None,
            agent: Some(AgentHello {
                session: session.to_owned(),
                token: token.to_owned(),
                concurrent: true,
            }),
        });
        mux.send_rpc(&RpcMessage::Request { id: 1, req: hello }.encode())
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let first = tokio::time::timeout(Duration::from_secs(15), rx.recv())
            .await
            .map_err(|_| anyhow::anyhow!("no answer from the Meninx server"))?
            .ok_or_else(|| anyhow::anyhow!("the Meninx server closed the connection"))?;
        match RpcMessage::decode(&first)? {
            RpcMessage::Response {
                result: Ok(Response::Welcome(_)),
                ..
            } => Ok((mux, rx)),
            RpcMessage::Response { result: Err(e), .. } => Err(anyhow::anyhow!("{e}")),
            _ => Err(anyhow::anyhow!("unexpected answer from the Meninx server")),
        }
    }

    /// One request and its answer; other requests may run meanwhile. `call`: a tool call,
    /// which the daemon is told about when this is dropped before the answer ([`Asked`]).
    async fn request(&self, req: meninx_proto::Request, call: bool) -> Result<meninx_proto::Response, String> {
        use meninx_proto::RpcMessage;
        let mux = self.conn.as_ref().map_err(Clone::clone)?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut a = self.answers.lock().unwrap();
            if a.closed {
                return Err(LINK_CLOSED.to_owned());
            }
            a.waiting.insert(id, tx);
        }
        let mut asked = Asked { link: self, id, call, answered: false };
        if mux.send_rpc(&RpcMessage::Request { id, req }.encode()).is_err() {
            // Nothing was sent: nothing to cancel there.
            asked.call = false;
            return Err(LINK_CLOSED.to_owned());
        }
        let answer = rx.await;
        asked.answered = true;
        answer.unwrap_or_else(|_| Err(LINK_CLOSED.to_owned()))
    }

    async fn tools(&self) -> Result<Vec<AgentTool>, String> {
        match self.request(meninx_proto::Request::AgentTools, false).await? {
            meninx_proto::Response::AgentTools(t) => Ok(t),
            _ => Err("unexpected answer".into()),
        }
    }

    async fn hook(&self, event: AgentHookEvent) -> Result<Option<String>, String> {
        match self.request(meninx_proto::Request::AgentHook { event }, false).await? {
            meninx_proto::Response::AgentHookDecision(d) => Ok(d),
            _ => Err("unexpected answer".into()),
        }
    }

    async fn call(&self, tool: &str, args: &str) -> Result<AgentToolResult, String> {
        let req = meninx_proto::Request::AgentCall {
            tool: tool.to_owned(),
            args: args.to_owned(),
        };
        match self.request(req, true).await? {
            meninx_proto::Response::AgentResult(r) => Ok(r),
            _ => Err("unexpected answer".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meninx_agents::AgentProvider;

    /// The `BROWSER` helper asks the window first and quotes the program path.
    #[test]
    fn helper_script_asks_the_window() {
        let s = open_helper_script(std::path::Path::new("/home/a b/it's/meninx-server"));
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(s.contains("'/home/a b/it'\\''s/meninx-server' open-url \"$1\" && exit 0\n"), "{s}");
        assert!(s.contains("BROWSER=\"$MENINX_PREV_BROWSER\" exec xdg-open \"$1\""), "{s}");
        assert!(s.ends_with("exit 1\n"));
    }

    /// Terminals get `BROWSER` and the open-url variables on Unix daemons only, with the
    /// session's bridge token.
    #[test]
    fn browser_env_of_terminals() {
        let d = crate::jail::testutil::tmp("browser-env");
        let exe = d.join("meninx-server");
        std::fs::write(&exe, "x").unwrap();
        let state = BridgeState::new(Some(BridgeConfig {
            exe: exe.clone(),
            socket: "sock".into(),
        }));
        let env = state.browser_env("s1");
        if cfg!(unix) {
            let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            assert_eq!(get("BROWSER"), Some(d.join(OPEN_HELPER).display().to_string()));
            assert_eq!(get(OPEN_SESSION_ENV).as_deref(), Some("s1"));
            assert_eq!(get(OPEN_SOCKET_ENV).as_deref(), Some("sock"));
            assert!(state.check("s1", &get(OPEN_TOKEN_ENV).unwrap()));
            let script = std::fs::read_to_string(d.join(OPEN_HELPER)).unwrap();
            assert!(script.contains("open-url"));
        } else {
            assert!(env.is_empty(), "{env:?}");
        }
        assert!(BridgeState::new(None).browser_env("s1").is_empty());
    }

    /// Agents get a copy of the program named by its build: a rebuild that renames or replaces
    /// the original does not touch it; the copy of an older build goes.
    #[test]
    fn stable_exe_copies_once_per_build() {
        let d = crate::jail::testutil::tmp("stable-exe");
        let exe = d.join("meninx-server.exe");
        std::fs::write(&exe, b"build a").unwrap();
        let data = d.join("data");
        let a = stable_exe(&data, &exe, "0.1.0 aaa 1");
        assert_ne!(a, exe);
        assert_eq!(std::fs::read(&a).unwrap(), b"build a");
        // The build output moves away (a rebuild): the copy stays.
        std::fs::rename(&exe, d.join("meninx-server.exe.old")).unwrap();
        assert!(a.is_file());
        assert_eq!(stable_exe(&data, &exe, "0.1.0 aaa 1"), a, "made once");
        std::fs::write(&exe, b"build b").unwrap();
        let b = stable_exe(&data, &exe, "0.1.0 bbb 2");
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&b).unwrap(), b"build b");
        assert!(!a.exists(), "the unused copy of the old build is removed");
        // No copy possible (missing program): the program itself.
        let gone = d.join("missing.exe");
        assert_eq!(stable_exe(&data, &gone, "0.1.0 ccc 3"), gone);
    }

    /// The screen as the server's terminal model sees it (escape sequences applied), read by
    /// the providers' screen rules.
    /// A question to the apps ends (and the apps are told) when its time is up or when the
    /// last app went, even without a time limit.
    /// A call that never ends holds back nothing: the calls after it are answered while it
    /// runs (a wait in the background of the agent's CLI, then a canvas). A cancel drops its
    /// call (no answer), which the call sees as its drop.
    #[tokio::test]
    async fn mcp_loop_runs_calls_side_by_side() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        struct Dropped(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let (mut client_in, server_in) = tokio::io::duplex(4096);
        let (server_out, client_out) = tokio::io::duplex(4096);
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = dropped.clone();
        let handle = move |m: serde_json::Value| {
            let seen = seen.clone();
            async move {
                let id = m.get("id").cloned()?;
                if m.pointer("/params/name").and_then(|v| v.as_str()) == Some("slow") {
                    let _dropped = Dropped(seen);
                    std::future::pending::<()>().await;
                }
                Some(serde_json::json!({"jsonrpc": "2.0", "id": id, "result": "done"}))
            }
        };
        let server = tokio::spawn(serve_mcp(BufReader::new(server_in), server_out, handle));
        let mut answers = BufReader::new(client_out).lines();
        let mut say = async |v: serde_json::Value| {
            client_in.write_all(format!("{v}\n").as_bytes()).await.unwrap();
        };
        say(serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "slow"}})).await;
        say(serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "fast"}})).await;
        let next = async |a: &mut tokio::io::Lines<_>| -> serde_json::Value {
            let line = tokio::time::timeout(Duration::from_secs(5), a.next_line()).await.unwrap().unwrap().unwrap();
            serde_json::from_str(&line).unwrap()
        };
        let a = next(&mut answers).await;
        assert_eq!((a["id"].clone(), a["result"].clone()), (serde_json::json!(2), serde_json::json!("done")), "answered during the slow call");
        say(serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "ping"})).await;
        assert_eq!(next(&mut answers).await["id"], 3);
        assert!(!dropped.load(Ordering::Relaxed), "the slow call still runs");
        say(serde_json::json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}})).await;
        say(serde_json::json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "fast"}})).await;
        assert_eq!(next(&mut answers).await["id"], 4, "none for the cancelled one");
        for _ in 0..100 {
            if dropped.load(Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(dropped.load(Ordering::Relaxed), "the cancelled call was dropped");
        drop(say);
        drop(client_in);
        tokio::time::timeout(Duration::from_secs(5), server).await.unwrap().unwrap().unwrap();
    }

    #[tokio::test]
    async fn questions_end() {
        let state = BridgeState::default();
        let sent = Mutex::new(Vec::new());
        let notify = |n: Notify| sent.lock().unwrap().push(n);
        let r = ask_app_within(&state, "s", "t", "{}".into(), || true, notify, Some(Duration::from_millis(50))).await;
        assert!(r.is_error && r.text == TIMED_OUT, "{}", r.text);
        let ended = |n: &Notify| match n {
            Notify::AgentRequestEnded { request, timed_out } => Some((*request, *timed_out)),
            _ => None,
        };
        {
            let s = sent.lock().unwrap();
            assert!(matches!(s[0], Notify::AgentRequest { request: 1, .. }));
            assert_eq!(ended(&s[1]), Some((1, true)));
        }
        // No limit: the app goes away meanwhile.
        let apps = std::sync::atomic::AtomicBool::new(true);
        let ask = ask_app_within(&state, "s", "t", "{}".into(), || apps.load(Ordering::Relaxed), notify, None);
        let gone = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            apps.store(false, Ordering::Relaxed);
        };
        let (r, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(ask, gone) })
            .await
            .expect("ends");
        assert!(r.is_error && r.text == GONE, "{}", r.text);
        assert_eq!(ended(&sent.lock().unwrap()[3]), Some((2, false)));
        // Answered.
        let ask = ask_app_within(&state, "s", "t", "{}".into(), || true, notify, None);
        let answer = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            state.reply(3, 0, Ok("once".into()));
        };
        let (r, ()) = tokio::join!(ask, answer);
        assert!(!r.is_error && r.text == "once");
        assert_eq!(ended(&sent.lock().unwrap()[5]), Some((3, false)));
        // No app at all: refused at once, nothing sent.
        let r = ask_app_within(&state, "s", "t", "{}".into(), || false, notify, None).await;
        assert!(r.is_error && r.text == NO_WINDOW);
        assert_eq!(sent.lock().unwrap().len(), 6);
    }

    /// Several apps (`docs/browser-control.md`, "Several windows"): a failure waits for the
    /// other apps' success, the time limit may come after the failures, `All` gathers, an
    /// app that goes stops being waited for, a request goes only to the apps it asks.
    #[tokio::test]
    async fn questions_to_several_apps() {
        let state = BridgeState::default();
        let (a, b) = (state.app_connected("ta"), state.app_connected("tb"));
        assert_eq!(state.apps_by_use(), vec![(a, 1), (b, 2)]);
        let sent = Mutex::new(Vec::new());
        let notify = |n: Notify| sent.lock().unwrap().push(n);
        let last_request = || {
            sent.lock().unwrap().iter().rev().find_map(|n| match n {
                Notify::AgentRequest { request, .. } => Some(*request),
                _ => None,
            })
        };
        let wait_request = async || loop {
            if let Some(r) = last_request() && state.pending.lock().unwrap().contains_key(&r) {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let long = Some(Duration::from_secs(10));

        // FirstOk: a's "no tab" first, b's success later wins.
        let ask = ask_apps(&state, "s", "t", "{}".into(), vec![a, b], Wait::FirstOk, notify, long);
        let answer = async {
            let r = wait_request().await;
            assert!(state.addressed(r, a) && state.addressed(r, b) && !state.addressed(r, 99));
            state.reply(r, a, Err("no tab".into()));
            tokio::time::sleep(Duration::from_millis(50)).await;
            state.reply(r, 99, Ok("not asked".into()));
            state.reply(r, b, Ok("b".into()));
        };
        let (r, ()) = tokio::join!(ask, answer);
        assert_eq!(r, Ok(vec![(b, Ok("b".into()))]));

        // Every app failed: the first failure, at once.
        let ask = ask_apps(&state, "s", "t", "{}".into(), vec![a, b], Wait::FirstOk, notify, long);
        let answer = async {
            let r = wait_request().await;
            state.reply(r, b, Err("no tab b".into()));
            state.reply(r, a, Err("no tab a".into()));
        };
        let start = std::time::Instant::now();
        let (r, ()) = tokio::join!(ask, answer);
        assert_eq!(r, Ok(vec![(b, Err("no tab b".into()))]));
        assert!(start.elapsed() < Duration::from_secs(5));

        // b never answers: the failure is the answer when the time is up, not before.
        let ask = ask_apps(&state, "s", "t", "{}".into(), vec![a, b], Wait::FirstOk, notify, Some(Duration::from_millis(300)));
        let answer = async {
            let r = wait_request().await;
            state.reply(r, a, Err("no tab".into()));
        };
        let start = std::time::Instant::now();
        let (r, ()) = tokio::join!(ask, answer);
        assert_eq!(r, Ok(vec![(a, Err("no tab".into()))]));
        assert!(start.elapsed() >= Duration::from_millis(250));
        // Nobody answers at all: timed out.
        let r = ask_apps(&state, "s", "t", "{}".into(), vec![a], Wait::FirstOk, notify, Some(Duration::from_millis(50))).await;
        assert_eq!(r, Err(TIMED_OUT));

        // b goes while it is waited for: a's failure at once.
        let ask = ask_apps(&state, "s", "t", "{}".into(), vec![a, b], Wait::FirstOk, notify, long);
        let answer = async {
            let r = wait_request().await;
            state.reply(r, a, Err("no tab".into()));
            state.app_left(b);
        };
        let (r, ()) = tokio::join!(ask, answer);
        assert_eq!(r, Ok(vec![(a, Err("no tab".into()))]));
        assert_eq!(state.apps_by_use(), vec![(a, 1)]);

        // b reconnects: the same number; the last one typed in comes first.
        let b = state.app_connected("tb");
        assert_eq!(state.app_conn(2), Some(b));
        state.app_input(b);
        assert_eq!(state.apps_by_use(), vec![(b, 2), (a, 1)]);

        // All: both answers.
        let ask = ask_apps(&state, "s", "t", "{}".into(), vec![a, b], Wait::All, notify, long);
        let answer = async {
            let r = wait_request().await;
            state.reply(r, a, Ok("a".into()));
            state.reply(r, b, Err("b".into()));
        };
        let (r, ()) = tokio::join!(ask, answer);
        assert_eq!(r, Ok(vec![(a, Ok("a".into())), (b, Err("b".into()))]));

        // In turn: b (typed last) declines, a takes it; a is not asked before b answered.
        let ask = ask_apps_in_turn(&state, "s", "t", "{}".into(), vec![b, a], notify, Duration::from_secs(10));
        let answer = async {
            let r1 = wait_request().await;
            assert!(state.addressed(r1, b) && !state.addressed(r1, a));
            state.reply(r1, b, Err("not here".into()));
            let r2 = loop {
                let r = wait_request().await;
                if r != r1 {
                    break r;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            assert!(state.addressed(r2, a) && !state.addressed(r2, b));
            state.reply(r2, a, Ok("opened".into()));
        };
        let (r, ()) = tokio::join!(ask, answer);
        assert_eq!(r, Ok((a, Ok("opened".into()))));

        // Nobody asked is connected: no request at all.
        let n = sent.lock().unwrap().len();
        let r = ask_apps(&state, "s", "t", "{}".into(), vec![77], Wait::FirstOk, notify, long).await;
        assert_eq!(r, Err(NO_WINDOW));
        assert_eq!(sent.lock().unwrap().len(), n);
    }

    #[test]
    fn screen_of_a_terminal() {
        let (tx, _rx) = tokio::sync::broadcast::channel(16);
        let host = crate::pty::TermHost::new("s", 60, 8, tx);
        // A Claude-like screen: a status line drawn in colour, the input box below.
        host.ingest(
            "\u{1b}[2J\u{1b}[H⏺ Reading files\r\n\r\n\u{1b}[38;5;174m✻\u{1b}[0m Thinking… (3s · esc to interrupt)\r\n\r\n────────\r\n> \r\n────────".as_bytes(),
        );
        let lines = host.screen_text();
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[2], "✻ Thinking… (3s · esc to interrupt)");
        assert_eq!(lines[7], "");
        let claude = meninx_agents::Claude;
        let m = claude.screen_manifest().unwrap();
        let input = meninx_agents::screen::ScreenInput { lines: &lines, title: "" };
        assert_eq!(
            m.detect(&input).map(screen_activity),
            Some(AgentActivity::Working)
        );
        // The turn ends: the status line is replaced.
        host.ingest("\u{1b}[3;1H\u{1b}[2K⏺ Done.".as_bytes());
        let lines = host.screen_text();
        let input = meninx_agents::screen::ScreenInput { lines: &lines, title: "✳ Claude Code" };
        assert_eq!(m.detect(&input).map(screen_activity), Some(AgentActivity::Idle));
    }

    /// A screen-led session (the service applies hooks and screen reads like `hook` / `screen`).
    fn screen_led() -> BridgeState {
        let b = BridgeState::new(None);
        b.mark_hooked("s");
        b
    }
    fn hook(b: &BridgeState, e: AgentHookEvent) -> Option<AgentActivity> {
        let a = b.hook_activity("s", &e, true);
        if let Some(a) = a {
            b.set_activity("s", a);
        }
        a
    }
    fn screen(b: &BridgeState, s: ScreenState) -> Option<AgentActivity> {
        let a = b.screen_says("s", s);
        if let Some(a) = a {
            b.set_activity("s", a);
        }
        a
    }
    /// An idle screen read now and again after [`IDLE_CONFIRM`]: the turn's end.
    fn settle_idle(b: &BridgeState) -> Option<AgentActivity> {
        let first = screen(b, ScreenState::Idle);
        if first.is_some() {
            return first;
        }
        assert!(b.screen_overdue("s"), "an idle screen waiting for its confirmation is read again");
        b.backdate("s", IDLE_CONFIRM);
        screen(b, ScreenState::Idle)
    }

    /// The screen decides; hooks only start a turn.
    #[test]
    fn screen_decides_the_turn() {
        use AgentActivity::{Idle, NeedsInput, Working};
        use AgentHookEvent as E;
        let b = screen_led();
        assert_eq!(screen(&b, ScreenState::Idle), Some(Idle), "a new process: idle at once");
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(screen(&b, ScreenState::Blocked), Some(NeedsInput), "a dialog shows at once");
        assert_eq!(screen(&b, ScreenState::Working), Some(Working), "the dialog went away");
        // One idle frame (read mid-redraw) is not the end.
        assert_eq!(screen(&b, ScreenState::Idle), None);
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert!(!b.screen_overdue("s"));
        assert_eq!(settle_idle(&b), Some(Idle), "idle for IDLE_CONFIRM: the end");
        // Hooks do not set the turn: a tool call or a late dialog hook changes nothing.
        assert_eq!(hook(&b, E::PreTool { tool: "Read".into() }), Some(Idle));
        assert_eq!(hook(&b, E::NeedsInput { permission: true }), Some(Idle));
        // The user answers a dialog in the terminal: working until the screen says otherwise.
        assert_eq!(screen(&b, ScreenState::Blocked), Some(NeedsInput));
        assert!(b.answering("s"));
        assert_eq!(b.combined("s"), Working);
        b.set_activity("s", Working);
        assert!(!b.answering("s"), "only while it waits");
        b.reset("s");
        assert_eq!(b.activity("s"), AgentActivity::Unknown);
    }

    /// A turn the user interrupts (Esc / Ctrl+C) sends no hook: the screen ends it like any
    /// other, whatever text the interrupt left (the bug: a shared folder's write access stayed
    /// with an interrupted session until it was restarted).
    #[test]
    fn interrupted_turn_ends_on_the_screen() {
        use AgentActivity::{Idle, Working};
        use AgentHookEvent as E;
        let b = screen_led();
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(hook(&b, E::PreEdit { tool: "Write".into(), paths: vec![] }), Some(Working));
        // Ctrl+C: no Stop; the input comes back.
        assert_eq!(settle_idle(&b), Some(Idle));
        assert_eq!(b.activity("s"), Idle);
        assert!(b.take_unstopped_end("s"), "no Stop: read what still runs");
        assert!(!b.take_unstopped_end("s"), "once");
        // A turn that ended with its Stop needs no second look.
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(hook(&b, E::Stopped), Some(Working), "the screen ends it");
        assert!(b.screen_overdue("s"), "the Stop has the screen read again");
        assert_eq!(settle_idle(&b), Some(Idle));
        assert!(!b.take_unstopped_end("s"));
    }

    /// Right after a turn starts the screen may still show the old input; a prompt cut short
    /// before its turn was drawn (the screen never changes) ends after UNSEEN_LIMIT.
    #[test]
    fn turn_start_and_prompt_cut_short() {
        use AgentActivity::{Idle, Working};
        use AgentHookEvent as E;
        let b = screen_led();
        assert_eq!(screen(&b, ScreenState::Idle), Some(Idle));
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(screen(&b, ScreenState::Idle), None, "the old screen, just now");
        assert!(!b.screen_overdue("s"));
        b.backdate("s", UNSEEN_LIMIT);
        assert!(b.screen_overdue("s"), "the unchanged screen is read again");
        assert_eq!(settle_idle(&b), Some(Idle), "never drawn: cut short");
        // A prompt Meninx typed starts a turn the same way (no hook needed: Codex without its
        // integration).
        b.begin_turn("s");
        assert_eq!(b.combined("s"), Working);
        assert_eq!(screen(&b, ScreenState::Idle), None);
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(settle_idle(&b), Some(Idle));
    }

    /// Background work holds a screen-led session working after its turn; an interrupted turn
    /// drops the work it started (a foreground subagent ends with it, maybe without its end
    /// hook) unless the CLI's record says it still runs.
    #[test]
    fn screen_led_background_work() {
        use AgentActivity::{Idle, Working};
        use AgentHookEvent as E;
        let b = screen_led();
        let stop_with = |ids: &[&str]| E::StoppedRunning {
            background: ids.iter().map(|i| i.to_string()).collect(),
        };
        // A background shell outlives the turn.
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(hook(&b, stop_with(&["sh1"])), Some(Working));
        assert_eq!(settle_idle(&b), Some(Working), "an idle prompt while a shell runs");
        assert_eq!(hook(&b, stop_with(&[])), Some(Idle), "its notification turn's record");
        // An interrupted turn with a subagent whose end never came.
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(hook(&b, E::BackgroundStarted { id: "fg".into() }), Some(Working));
        assert_eq!(settle_idle(&b), Some(Idle), "the subagent went with the turn");
        assert!(b.take_unstopped_end("s"));
        // ... or a background agent that outlives the interrupt, by the CLI's record.
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(hook(&b, E::BackgroundStarted { id: "bg".into() }), Some(Working));
        assert_eq!(settle_idle(&b), Some(Idle));
        assert!(b.take_unstopped_end("s"));
        assert_eq!(b.replace_background("s", vec!["bg".into()]), Working);
        assert_eq!(hook(&b, E::BackgroundEnded { id: "bg".into() }), Some(Idle));
        // Work started before the turn is not dropped by its interrupt.
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(hook(&b, stop_with(&["sh2"])), Some(Working));
        assert_eq!(hook(&b, E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(screen(&b, ScreenState::Working), Some(Working));
        assert_eq!(settle_idle(&b), Some(Working), "sh2 still runs");
        // The transcript the CLI reported is kept for that.
        let t = std::env::temp_dir().join("c.jsonl").display().to_string();
        hook(&b, E::SessionStart { conversation: None, transcript: Some(t.clone()) });
        assert_eq!(b.transcript("s"), Some(PathBuf::from(&t)));
        assert_eq!(b.combined("s"), Idle, "a new conversation forgets old work");
        b.reset("s");
        assert_eq!(b.transcript("s"), None);
    }

    /// Hook-led sessions (no screen rules): a turn that ends while background work runs stays
    /// working until the last of it ends.
    #[test]
    fn background_work_holds_the_turn() {
        use AgentActivity::{Idle, NeedsInput, Working};
        use AgentHookEvent as E;
        let b = BridgeState::new(None);
        let h = |e: E| b.hook_activity("s", &e, false);
        let start = |id: &str| E::BackgroundStarted { id: id.into() };
        let end = |id: &str| E::BackgroundEnded { id: id.into() };
        let tool = || E::PreTool { tool: "Read".into() };

        // No background work: as before.
        assert_eq!(h(E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(h(E::Stopped), Some(Idle));

        // Work started inside a turn and ended inside it (a foreground subagent).
        assert_eq!(h(E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(h(start("f")), None);
        assert_eq!(h(end("f")), None, "the turn still runs");
        assert_eq!(h(E::Stopped), Some(Idle));

        // Two background agents outlive the turn.
        assert_eq!(h(E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(h(start("a")), None);
        assert_eq!(h(start("b")), None);
        assert_eq!(h(E::Stopped), Some(Working), "held by a and b");
        assert_eq!(h(tool()), Some(Working), "a background agent's tool call");
        assert_eq!(h(E::NeedsInput { permission: true }), Some(NeedsInput));
        assert_eq!(h(end("a")), None, "b still runs");
        // The CLI resumes with a's result (no prompt), ends that turn: b still holds it.
        assert_eq!(h(tool()), Some(Working));
        assert_eq!(h(E::Stopped), Some(Working));
        assert_eq!(h(end("b")), Some(Idle), "the last one ended");
        assert_eq!(h(end("b")), None, "an unknown or repeated end changes nothing");

        // Background shells: no hook starts or ends them, the CLI's record at Stop does.
        let stop_with = |ids: &[&str]| E::StoppedRunning {
            background: ids.iter().map(|i| i.to_string()).collect(),
        };
        assert_eq!(h(E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(h(stop_with(&["sh1", "sh2"])), Some(Working), "2 shells still running");
        // sh1 ends: the CLI resumes with its notification (tools, no prompt) and stops again.
        assert_eq!(h(tool()), Some(Working));
        assert_eq!(h(stop_with(&["sh2"])), Some(Working));
        assert_eq!(h(stop_with(&[])), Some(Idle), "the last one ended");
        // The record replaces what hooks counted: a lost SubagentStop cannot hold the session.
        assert_eq!(h(start("lost")), None);
        assert_eq!(h(stop_with(&[])), Some(Idle));
        // A start reported after the record is still counted until its end.
        assert_eq!(h(E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(h(stop_with(&["sh3"])), Some(Working));
        assert_eq!(h(start("a")), None);
        assert_eq!(h(end("sh3")), None, "a still runs");
        assert_eq!(h(end("a")), Some(Idle));

        // A new conversation forgets work it never saw end.
        assert_eq!(h(start("c")), None);
        assert_eq!(h(E::SessionStart { conversation: None, transcript: None }), Some(Idle));
        assert_eq!(h(E::PromptSubmitted { prompt: None }), Some(Working));
        assert_eq!(h(E::Stopped), Some(Idle));
    }
}
