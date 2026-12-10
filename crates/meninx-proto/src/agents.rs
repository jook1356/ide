//! Agent providers, accounts and configurations on the wire (see `docs/agent-providers.md`).
//! Account dirs and other server paths of accounts stay on the server.

use serde::{Deserialize, Serialize};

/// How well a provider supports a configuration feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Support {
    /// Passed to the CLI natively.
    Native,
    /// Emulated (e.g. skills listed in the instructions).
    Fallback,
    /// Not passed on.
    Unsupported,
}

/// What a provider can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCaps {
    /// Sessions can use accounts of this provider.
    pub accounts: bool,
    /// Accounts can log in from Meninx (`account.login`).
    pub login: bool,
    /// Configuration skills.
    pub skills: Support,
    /// Configuration MCP servers.
    pub mcp: Support,
    /// Configuration instructions.
    pub instructions: Support,
    /// Status hooks.
    pub hooks: Support,
    /// Resumable sessions.
    pub resume: bool,
    /// The session title is passed as the CLI's session name.
    pub session_name: bool,
    /// Accounts can get a one-time integration (`account.integration`).
    #[serde(default)]
    pub integration: bool,
    /// Support in original-repo sessions (the fields above: workspace sessions).
    pub original_repo: ModeCaps,
}

/// An account's integration (`docs/agent-bridge.md`, "Account integration").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntegrationState {
    NotNeeded,
    Missing,
    Installed,
    /// Installed for another hook program: install again.
    Outdated,
}

/// What `account.integration` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntegrationAction {
    Status,
    Install,
    Uninstall,
}

/// `account.integration`'s answer: the state, and after an install the command that approves
/// the hooks in the CLI (shown as is).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationInfo {
    pub state: IntegrationState,
    pub approve_with: Option<String>,
}

/// Support of the configuration parts in one session mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeCaps {
    /// Skills.
    pub skills: Support,
    /// MCP servers.
    pub mcp: Support,
    /// Instructions.
    pub instructions: Support,
}

/// Installed? Version?
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProviderDetection {
    /// Program path on the server (`None` = not found).
    pub path: Option<String>,
    /// Reported version.
    pub version: Option<String>,
    /// Oldest supported version.
    pub min_version: Option<String>,
    /// Installed and new enough.
    pub usable: bool,
    /// Why not usable (English).
    pub error: Option<String>,
}

/// One agent provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderInfo {
    /// Stable id (`"claude"`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// One-character icon.
    pub glyph: String,
    /// Icon colour `0xRRGGBB` (`None` = dim text colour).
    pub color: Option<u32>,
    /// Detection result.
    pub detection: ProviderDetection,
    /// Capabilities.
    pub caps: ProviderCaps,
    /// Dialogs Meninx can answer for this agent and whether the user left them on (protocol 19,
    /// `docs/auto-answers.md`).
    pub answers: Vec<AutoAnswerInfo>,
}

/// A dialog Meninx can answer for an agent (`ProviderInfo.answers`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoAnswerInfo {
    /// Stable id (`trust_workspace`, ...).
    pub id: String,
    pub enabled: bool,
}

/// One account (login) of a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo {
    /// Provider id.
    pub provider: String,
    /// Unique per provider.
    pub slug: String,
    /// Display name.
    pub name: String,
    /// Unix seconds.
    pub created_at: u64,
}

/// Logged-in state reported by the CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountState {
    /// Logged in.
    LoggedIn,
    /// Not logged in.
    LoggedOut,
    /// Unknown (no status command, CLI missing, unexpected output).
    Unknown,
}

/// What an account (or a provider's default login) has used (`account.usage`,
/// `docs/usage.md`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageInfo {
    /// Plan as the provider names it (`"max"`, `"plus"`, ...).
    pub plan: Option<String>,
    /// Subscription rate-limit windows, shortest first.
    pub windows: Vec<UsageWindowInfo>,
    /// Tokens of the last hours (API keys).
    pub tokens: Option<TokenUsageInfo>,
    /// When the numbers were true (Unix seconds).
    pub as_of: u64,
    /// When the server read them (Unix seconds).
    pub fetched_at: u64,
    /// Why they are missing or old.
    pub problem: Option<UsageProblemInfo>,
}

/// One rate-limit window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageWindowInfo {
    /// Window length in minutes (300 = 5 hours, 10080 = a week).
    pub minutes: u32,
    /// Only this model family's limit (`"Opus"`), `None` = every model.
    pub model: Option<String>,
    /// 0-100, rounded.
    pub used_percent: u8,
    /// Reset time (Unix seconds).
    pub resets_at: Option<u64>,
}

/// Tokens of the last `hours`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(missing_docs)]
pub struct TokenUsageInfo {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub hours: u32,
}

/// Why usage is missing or old.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsageProblemInfo {
    /// No login.
    LoggedOut,
    /// The login's token expired (the CLI renews it when it runs).
    Expired,
    /// The CLI has logged no usage yet.
    NoData,
    /// Not readable on this OS.
    Unavailable,
    /// The query failed (untranslated detail).
    Failed(String),
}

/// A local (stdio) MCP server of a configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpServerInfo {
    /// `[A-Za-z0-9_-]{1,64}`, unique per configuration.
    pub name: String,
    /// Program.
    pub command: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Extra env vars.
    pub env: Vec<(String, String)>,
}

/// A skill of a configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillInfo {
    /// Folder name (identifies it in `skill.*`).
    pub name: String,
    /// `name` of its front matter (else the folder name).
    pub title: String,
    /// `description` of its front matter.
    pub description: String,
    /// Offered to new sessions.
    pub enabled: bool,
}

/// An installed canvas renderer as a profile sees it (`<data>/renderers/<id>/`,
/// `docs/canvas-renderers.md` "7. 렌더러 설치").
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RendererInfo {
    /// Folder name: the `kind` agents show it with.
    pub id: String,
    /// `renderer.json` `name` and `description` (empty when it cannot be used).
    pub name: String,
    pub description: String,
    /// `json`, `text` or `any`.
    pub content: String,
    /// `off`, `prompt` or `queue`.
    pub events: String,
    /// Tools and host features it calls (each version asks the user).
    pub tools: Vec<String>,
    /// Of those, the ones the user blocked (`*`: all).
    pub blocked: Vec<String>,
    /// It has a `GUIDE.md`.
    pub guide: bool,
    /// Why it cannot be used (a broken manifest, a missing entry, turned on but not
    /// installed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// This profile turned it on.
    #[serde(default)]
    pub enabled: bool,
    /// Where it was installed from (`None`: no record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RendererSource>,
    /// Unix seconds.
    #[serde(default)]
    pub installed_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

/// What a renderer is installed from; the user picks `kind` (nothing is guessed).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RendererSource {
    /// `folder` or `zip` (a server path), `url` (an `https://` zip), `git` (a repository).
    pub kind: String,
    pub location: String,
    /// git: a branch or tag (`None`: the default branch).
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// url: the zip's SHA-256 (hex).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The renderer's folder inside what was fetched (`/`-separated; empty: its top).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subpath: String,
}

/// A renderer found in what a source fetched.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RendererCandidate {
    pub subpath: String,
    /// The id it installs as.
    pub id: String,
    pub name: String,
    pub description: String,
    /// Why it cannot be installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A renderer with this id is installed already (installing replaces it).
    #[serde(default)]
    pub installed: bool,
}

/// `renderer.install`: installed, or what the user must choose first.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RendererInstallResult {
    /// The installed renderer (installing does not turn it on anywhere).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<RendererInfo>,
    /// More than one renderer was found and no `subpath` given; or the one found has an id
    /// that is installed already and `replace` was not given. Install again with the chosen
    /// candidate's `subpath` (and `replace`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choose: Vec<RendererCandidate>,
}

/// One change in a configuration's history (`configuration.history`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ConfigurationChange {
    /// Change id (commit hash; for `configuration.restore`).
    pub id: String,
    /// Unix seconds.
    pub time: u64,
    /// Who made it: `ui`, `agent` (a session through `meninx_profile_edit`), `restore`, `import`.
    pub source: String,
    /// One line: the agent's reason, else a fixed English text.
    pub summary: String,
    /// The session whose agent made it, and that session's title then.
    pub session: Option<String>,
    pub session_title: Option<String>,
    /// Changed files, relative to the configuration's folder (`instructions.md`,
    /// `mcp/<name>.json`, `skills/<name>/...`, `profile.json`).
    pub files: Vec<String>,
}

/// What a bot may do in other sessions' workspaces (`docs/bots.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BotWritePolicy {
    /// Ask the user per folder and kind of write.
    #[default]
    Ask,
    /// Refused without asking.
    ReadOnly,
    /// Allowed.
    Allow,
}

/// The bot part of a bot profile (`docs/bots.md`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotInfo {
    /// Its face: a Tabler icon name (`meninx_core::bot::AVATARS`).
    pub avatar: String,
    /// The face's colour: `blue`, `green`, `amber`, `red`, `purple`, `pink`, `teal` or `gray`.
    pub color: String,
    /// Its agent (provider id).
    pub provider: String,
    /// Account slug of that provider (`None` = the CLI's own login).
    pub account: Option<String>,
    /// Started when the server starts.
    pub autostart: bool,
    /// Writes in other sessions' workspaces.
    pub write_policy: BotWritePolicy,
    /// Its session (the one in `SessionMode::Bot` with this profile), if it was started.
    pub session: Option<String>,
    /// What wakes it by itself (protocol 31).
    #[serde(default)]
    pub signals: BotSignalsInfo,
    /// Its signal hook (protocol 32).
    #[serde(default)]
    pub hook: Box<BotHookInfo>,
}

/// A bot's signal hook (`docs/bots.md`, "Hook"): the user's own command that decides which
/// signals the bot is told and in which words. `command` and `tick` are the profile's
/// settings; the rest is what the server says of it and is ignored when sent to it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotHookInfo {
    /// The command line, run in the profile's `hooks/` folder (empty: no hook).
    #[serde(default)]
    pub command: String,
    /// Run it every minute as well, with no events.
    #[serde(default)]
    pub tick: bool,
    #[serde(default)]
    pub state: BotHookState,
    /// What `state` is about: pass it to `bot.hook_trust` to allow exactly this.
    #[serde(default)]
    pub token: String,
    /// The command is not the allowed one.
    #[serde(default)]
    pub command_changed: bool,
    /// The files of the hooks folder that are not as allowed.
    #[serde(default)]
    pub changes: Vec<BotHookChange>,
    /// The hooks folder on the server's computer, and its files (with `/`; protocol 34).
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub files: Vec<String>,
    /// Its last run failed with this (empty: it did not, or it never ran).
    #[serde(default)]
    pub error: String,
    /// When it last ran (Unix seconds; 0: never since the server started).
    #[serde(default)]
    pub ran_at: u64,
}

/// A command line that runs the hook file `name` (in the hooks folder), by its extension:
/// what a profile's empty hook command becomes when its first file is added, and what the
/// profile page sets when a file is picked to run.
pub fn suggested_hook_command(name: &str) -> String {
    let file = if name.contains(' ') { format!("\"{name}\"") } else { name.to_owned() };
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let runner = match ext.as_str() {
        "py" => "python",
        "js" | "mjs" | "cjs" => "node",
        "ts" => "npx tsx",
        "sh" => "sh",
        "rb" => "ruby",
        "php" => "php",
        "pl" => "perl",
        "lua" => "lua",
        "ps1" => "powershell -NoProfile -ExecutionPolicy Bypass -File",
        _ => return file,
    };
    format!("{runner} {file}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotHookState {
    /// No command.
    #[default]
    None,
    /// The command and the files are as the user allowed them: it runs.
    Trusted,
    /// Something changed since (or nothing was allowed yet): it does not run, and the bot is
    /// told every signal.
    Untrusted,
    /// The hooks folder cannot be read (`error` says why): it does not run.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotHookChange {
    /// Inside the hooks folder, with `/`.
    pub path: String,
    pub kind: BotHookChangeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotHookChangeKind {
    Changed,
    Added,
    Removed,
}

/// What wakes a bot by itself (`docs/bots.md`, "Signals"): told to it as one message when it
/// can take one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotSignalsInfo {
    /// A watched session finished its turn.
    #[serde(default)]
    pub answer_done: bool,
    /// A watched session waits for the user.
    #[serde(default)]
    pub needs_input: bool,
    /// A watched session's process ended by itself.
    #[serde(default)]
    pub exited: bool,
    /// A watched session's pull request was opened, merged or closed, or conflicts.
    #[serde(default)]
    pub pr: bool,
    /// A watched session was created or deleted, or its worktrees are ready.
    #[serde(default)]
    pub lifecycle: bool,
    /// A watched session's commits were pushed or landed on a target, or a merge in it stopped
    /// at conflicts.
    #[serde(default)]
    pub git: bool,
    /// A terminal of a watched session ended by itself.
    #[serde(default)]
    pub terminals: bool,
    /// A watched session has been in one turn for this long (minutes; 0: never told).
    #[serde(default)]
    pub stuck_minutes: u32,
    /// Watch every agent session, not only the bot's workers and their children.
    #[serde(default)]
    pub all_sessions: bool,
    /// Wake it this often (minutes; 0: never).
    #[serde(default)]
    pub every_minutes: u32,
    /// Wake it every day at this minute of the day in UTC (`None`: never).
    #[serde(default)]
    pub daily_at: Option<u16>,
}

/// A configuration: skills, MCP servers, instructions.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ConfigurationInfo {
    /// Unique slug (identifies it in `configuration.update`).
    pub slug: String,
    /// Display name.
    pub name: String,
    /// Skills it owns (folder name order).
    pub skills: Vec<SkillInfo>,
    /// MCP servers.
    pub mcp_servers: Vec<McpServerInfo>,
    /// Instructions text.
    pub instructions: String,
    /// Repo ids pre-checked for new sessions (as worktrees); `None` = every registered repo.
    pub default_repos: Option<Vec<String>>,
    /// Repo ids a new session uses in their own checkout (원본) by default (protocol 43,
    /// `docs/work-targets.md`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_originals: Vec<String>,
    /// Folders a new session works in by default: this PC, folders, SSH folders (protocol 43).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_work_paths: Vec<WorkPath>,
    /// The work mode the new-session dialog starts with.
    #[serde(default)]
    pub default_mode: WorkMode,
    /// The work folder a 지정 경로 session starts with; `None` = this PC (every drive).
    #[serde(default)]
    pub default_path: Option<String>,
    /// The SSH host a 원격(SSH) session starts with (protocol 37).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ssh_host: Option<String>,
    /// The remote folder a 원격(SSH) session starts with (protocol 37).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ssh_path: Option<String>,
    /// Unix seconds.
    pub created_at: u64,
    /// A bot profile's settings; `None` = an ordinary profile (fixed at creation).
    #[serde(default)]
    pub bot: Option<BotInfo>,
    /// Its canvas renderers (`docs/canvas.md` "Renderers"; protocol 31): filled by the
    /// daemon, ignored by `configuration.update`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renderers: Vec<RendererInfo>,
    /// The common profile (공용, `docs/profile-editing.md` "Common profile"; protocol 37):
    /// `configuration.common`, never in `configuration.list`; layered under every profile's
    /// sessions, never a session's profile. Edited with the usual requests (its slug).
    #[serde(default)]
    pub common: bool,
}

/// A registered repository (`repo.list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    /// Id (8 hex digits).
    pub id: String,
    /// Name (folder name of the main checkout).
    pub name: String,
    /// Main checkout (server path).
    pub path: String,
    /// Base branch new worktrees start from (empty if it cannot be determined): the rule's last
    /// pick, else the fixed or automatic base.
    pub base: String,
    /// Sessions with this repo attached.
    pub sessions: u32,
    /// Fixed base branch (full ref), `None` = automatic or a rule.
    #[serde(default)]
    pub base_branch: Option<String>,
    /// Base branch rule, if set.
    #[serde(default)]
    pub base_rule: Option<BaseRuleInfo>,
    /// The repo's default base for new sessions (Desk `repoDefaultBase`: rule pick, else fixed
    /// setting), `None` = automatic.
    #[serde(default)]
    pub default_base: Option<String>,
}

/// Rule-based base branch (Desk `BaseBranchRule`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BaseRuleInfo {
    /// Remote whose branches are listed (`git ls-remote --heads`).
    pub remote: String,
    /// Candidate glob (`*` matches anything including `/`, `?` one character).
    pub pattern: String,
    /// Optional regex every candidate must also match.
    #[serde(default)]
    pub matches: Option<String>,
}

/// What a base branch rule picks (`repo.preview_base_rule`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BaseRulePreview {
    /// Matching branches, highest version first.
    pub matched: Vec<String>,
    /// Glob candidates rejected by the regex.
    pub excluded: Vec<String>,
    /// The branch new worktrees would start from.
    pub pick: Option<String>,
    /// The remote's branches.
    pub branches: Vec<String>,
}

/// Where a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SessionMode {
    /// Session folder with one worktree per attached repo.
    #[default]
    Workspace,
    /// The registered repository's own checkout.
    OriginalRepo,
    /// A bot: no workspace of its own, its cwd is the folder of every session's workspace
    /// (`docs/bots.md`).
    Bot,
    /// 지정 경로: a session folder as cwd and a work folder (or every drive) with no
    /// repository; `SessionInfo::repos` lists the work folders (no branch, no base).
    Path,
}

/// How a new session works (the new-session dialog's 작업 방식, a profile's default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum WorkMode {
    /// 워크트리: one worktree per checked repository.
    #[default]
    Worktrees,
    /// 원본 레포: the checked repositories in their own checkouts.
    Original,
    /// 지정 경로: no repository; the agent works under a folder (or this whole PC).
    Path,
    /// 원격(SSH): no repository; a folder on an SSH host (protocol 37,
    /// `docs/ssh-workspace.md`).
    Ssh,
    /// 없음: no repository and no work folder; the session folder only (protocol 43).
    SessionFolder,
}

/// A folder a session works in besides its repositories (protocol 43: a session has any number,
/// `docs/work-targets.md`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkPath {
    /// This PC: every drive (`C:\`, `D:\` ...) on Windows, `/` elsewhere.
    Pc,
    /// One folder (absolute, on the server).
    Dir(String),
    /// A folder on an SSH host (protocol 37, `docs/ssh-workspace.md`): `host` a
    /// `~/.ssh/config` Host or `user@host`, `path` absolute there.
    /// `via` (protocol 39, `docs/via.md`): 들어가기, a command prefix on the host the files are
    /// reached through instead of SFTP; `path` is then the folder behind it.
    Ssh {
        host: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<String>,
    },
}

/// A session's folder on an SSH host (protocol 37).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RemoteTarget {
    /// The SSH host.
    pub host: String,
    /// The remote folder (absolute; behind `via` when there is one).
    pub path: String,
    /// 들어가기 (protocol 39): the command prefix the folder is behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// One repository attached to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRepo {
    /// Repo id.
    pub repo: String,
    /// Repo name.
    pub name: String,
    /// Folder name inside the session folder.
    pub folder: String,
    /// Worktree (server path).
    pub path: String,
    /// Branch at creation.
    pub branch: String,
    /// Base branch (empty for original repositories and folders).
    pub base: String,
    /// A git work tree: Changes and History are shown for it (always for repositories; for a
    /// folder when it is the root of a git work tree).
    #[serde(default)]
    pub git: bool,
    /// What kind of work target this is (protocol 43).
    #[serde(default)]
    pub kind: TargetKind,
    /// A folder on an SSH host: where (`kind` = [`TargetKind::Remote`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteTarget>,
}

/// The kind of a session's work target ([`SessionRepo::kind`], protocol 43).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TargetKind {
    /// A worktree of a registered repository, on the session's branch.
    #[default]
    Worktree,
    /// A registered repository's own checkout (원본).
    Original,
    /// A folder on the server's machine (or one of its drives for 이 PC).
    Dir,
    /// A folder on an SSH host, or behind a command prefix there.
    Remote,
    /// The session's own folder, listed for a session with no other target so its files can
    /// be browsed.
    SessionFolder,
}

/// What a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SessionKind {
    /// An agent (or shell) in a git worktree.
    #[default]
    Agent,
    /// An account's login command (no repository).
    Login,
}

#[cfg(test)]
mod hook_command_tests {
    use super::suggested_hook_command;

    #[test]
    fn hook_command_suggestions() {
        assert_eq!(suggested_hook_command("on_signal.py"), "python on_signal.py");
        assert_eq!(suggested_hook_command("Hook.MJS"), "node Hook.MJS");
        assert_eq!(suggested_hook_command("my hook.ps1"), "powershell -NoProfile -ExecutionPolicy Bypass -File \"my hook.ps1\"");
        assert_eq!(suggested_hook_command("hook.exe"), "hook.exe");
        assert_eq!(suggested_hook_command("run"), "run");
    }
}
