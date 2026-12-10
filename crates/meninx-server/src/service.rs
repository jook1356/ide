//! Sevices: providers, accounts, configurations, sessions and terminals of one user, behind
//! the authorization layer.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meninx_agents::{AgentProvider, Detection, Providers, SessionInput};
use meninx_core::{
    AccountStore, ConfigurationStore, ErrorMessage, LaunchEnv, LaunchSpec, Paths, RegisteredRepo,
    RepoId, RepoStore, Session, SessionId, SessionKind, SessionMode, SessionStore, SessionTarget,
    SessionWorktree,
};
use meninx_proto::{
    AccountInfo, AccountState, ChildAgent, ConfigurationInfo, McpServerInfo, ModeCaps, NewSession, Notify,
    BaseRuleInfo, BaseRulePreview, ProtoError, ProviderCaps, ProviderDetection, ProviderInfo,
    RepoFailureInfo, RepoInfo, Request, SkillInfo,
    Response, SessionInfo, SessionRepo, SessionState, Support, TargetKind, TextSearch, UserInfo, UserTerm,
};
use tokio::sync::broadcast;

use crate::audit::{Audit, FileAudit};
use crate::jail::{RootJail, normalize_rel};
use crate::pty::TermHost;
use crate::runner::{Runner, SameUserRunner, SpawnSpec};
use crate::watch::Watchers;
use crate::{def, fsops, git, scripts, search};


mod approvals;
mod branch_badges;
mod auto_answers;
pub(crate) mod browser;
mod terminals;
mod widget_host;
mod widgets;
mod write_guard;
mod canvases;
mod renderer_install;
mod handoff;
mod integrations;
pub(crate) mod open_file;
mod profile;
pub(crate) mod remote_tools;
mod signal_hook;
mod signals;
pub(crate) mod transfer;
pub(crate) mod via_roots;
mod wait;

const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an agent CLI must wait at its input (and no dialog of it be auto-answered)
/// before a queued prompt is typed in: start dialogs come one after the other, with a blank
/// screen between them (`UserCtx::input_settled`).
const INPUT_SETTLE: Duration = Duration::from_millis(1500);
/// Env var naming the `gh` program ([`ServerConfig::gh`]).
pub const GH_ENV: &str = "MENINX_GH";
const DEFAULT_COLS: u16 = 120;
const DEFAULT_ROWS: u16 = 30;
/// The provider's default login (no account) in audit lines.
const DEFAULT_LOGIN: &str = "(default)";

/// Server setup.
pub struct ServerConfig {
    /// Data dir of the served user.
    pub paths: Paths,
    /// The OS user the server runs as (and serves).
    pub user: UserInfo,
    /// Spawns all processes.
    pub runner: Arc<dyn Runner>,
    /// Audit sink.
    pub audit: Arc<dyn Audit>,
    /// Program resolution environment (`None` = the process environment).
    pub launch_env: Option<LaunchEnv>,
    /// The GitHub CLI, the `pr.*` requests' fallback for hosts git's credential store has no
    /// token for (`MENINX_GH`; `None` = `gh` on `PATH`, else its usual install folders).
    pub gh: Option<PathBuf>,
    /// API root used for every GitHub host instead of `https://api.github.com` /
    /// `https://<host>/api/v3` (`MENINX_GITHUB_API`; tests point it at a local fake GitHub).
    pub github_api: Option<String>,
    /// Extra environment of `git credential fill` (tests isolate git's config with
    /// `GIT_CONFIG_GLOBAL` / `GIT_CONFIG_NOSYSTEM` so the user's credential store is never read).
    pub git_credential_env: Vec<(String, String)>,
    /// The agent bridge's socket and program (`docs/agent-bridge.md`); set by the daemon,
    /// `None` = sessions get no bridge.
    pub bridge: Option<crate::bridge::BridgeConfig>,
    /// Check the sessions' branch badges in the background while a client is connected
    /// (`service/branch_badges.rs`; `MENINX_BRANCH_BADGES=0` turns it off, e.g. for tests
    /// that script every git / GitHub call).
    pub branch_badges: bool,
}

impl ServerConfig {
    /// Data dir from `MENINX_DATA_DIR`/platform default, current OS user, [`SameUserRunner`],
    /// [`FileAudit`] at `<data>/audit.log`.
    pub fn from_env() -> Result<Self, ProtoError> {
        let paths = Paths::from_env().map_err(|e| core_error(&e))?;
        Ok(Self::for_paths(paths))
    }

    /// Like [`ServerConfig::from_env`] with an explicit data dir.
    pub fn for_paths(paths: Paths) -> Self {
        let user = crate::user::current_user();
        let audit: Arc<dyn Audit> = Arc::new(FileAudit::new(paths.root().join("audit.log")));
        ServerConfig {
            runner: Arc::new(SameUserRunner::new(user.clone(), audit.clone())),
            audit,
            paths,
            user,
            launch_env: None,
            gh: std::env::var_os(GH_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            github_api: std::env::var(crate::pr::API_ENV)
                .ok()
                .filter(|v| !v.is_empty()),
            git_credential_env: Vec::new(),
            bridge: None,
            branch_badges: std::env::var(BRANCH_BADGES_ENV).map_or(true, |v| v != "0"),
        }
    }
}

/// `0` turns the background branch badge checks off (`ServerConfig::branch_badges`).
pub const BRANCH_BADGES_ENV: &str = "MENINX_BRANCH_BADGES";

/// The server: per-user contexts, resume tokens, connection bookkeeping.
pub struct Server {
    config: ServerConfig,
    instance: String,
    users: Mutex<HashMap<String, Arc<UserCtx>>>,
    tokens: Mutex<HashSet<String>>,
    connections: AtomicUsize,
    shutdown: tokio::sync::watch::Sender<bool>,
}

impl Server {
    /// A server.
    pub fn new(config: ServerConfig) -> Arc<Self> {
        Arc::new(Server {
            config,
            instance: random_token(),
            users: Mutex::new(HashMap::new()),
            tokens: Mutex::new(HashSet::new()),
            connections: AtomicUsize::new(0),
            shutdown: tokio::sync::watch::channel(false).0,
        })
    }

    /// The served user's data dir.
    pub fn paths(&self) -> &Paths {
        &self.config.paths
    }

    /// The OS user this server runs as.
    pub fn user(&self) -> &UserInfo {
        &self.config.user
    }

    /// Random id of this server process (clients reset terminal offsets when it changes).
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// Authorization: the context of `user` (the identity established by the transport).
    /// Phase 1 serves only the server's own OS user.
    pub fn authorize(&self, user: &UserInfo) -> Result<Arc<UserCtx>, ProtoError> {
        if user.id != self.config.user.id {
            return Err(ProtoError::new("unauthorized"));
        }
        let mut users = self.users.lock().unwrap();
        if let Some(c) = users.get(&user.id) {
            return Ok(c.clone());
        }
        let ctx = Arc::new(UserCtx::open(
            user.clone(),
            self.config.paths.clone(),
            self.config.runner.clone(),
            self.config.audit.clone(),
            self.config
                .launch_env
                .clone()
                .unwrap_or_else(LaunchEnv::from_process),
            GithubSetup {
                gh: self.config.gh.clone(),
                credentials: Arc::new(crate::pr::Credentials::new(
                    self.config.git_credential_env.clone(),
                )),
                http: Arc::new(crate::pr::HttpApi::new(self.config.github_api.clone())),
            },
            self.config.bridge.clone(),
        )?);
        let _ = ctx.this.set(Arc::downgrade(&ctx));
        users.insert(user.id.clone(), ctx.clone());
        crate::bridge::spawn_screen_watch(Arc::downgrade(&ctx));
        spawn_resume_preparing(Arc::downgrade(&ctx));
        if self.config.branch_badges {
            branch_badges::spawn_branch_badges(Arc::downgrade(&ctx));
        }
        Ok(ctx)
    }

    /// Resume bookkeeping: `(token, resumed)`.
    pub(crate) fn resume(&self, token: Option<&str>) -> (String, bool) {
        let mut tokens = self.tokens.lock().unwrap();
        if let Some(t) = token
            && tokens.contains(t)
        {
            return (t.to_owned(), true);
        }
        if tokens.len() > 10_000 {
            tokens.clear();
        }
        let t = random_token();
        tokens.insert(t.clone());
        (t, false)
    }

    pub(crate) fn connection_opened(&self) {
        self.connections.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn connection_closed(&self) {
        self.connections.fetch_sub(1, Ordering::AcqRel);
    }

    /// Open client connections.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Acquire)
    }

    /// Sessions with a running process (all users).
    pub fn running_sessions(&self) -> usize {
        self.users
            .lock()
            .unwrap()
            .values()
            .map(|u| u.running_sessions())
            .sum()
    }

    /// Ask the process serving this server to exit (`server.shutdown`).
    pub fn request_shutdown(&self) {
        self.shutdown.send_replace(true);
    }

    /// Resolves once [`Server::request_shutdown`] was called.
    pub async fn shutdown_requested(&self) {
        let mut rx = self.shutdown.subscribe();
        let _ = rx.wait_for(|s| *s).await;
    }

    /// Stop every running session (graceful, like `session.stop`). Blocking: call from a
    /// blocking thread inside the runtime.
    pub fn stop_all(&self) {
        let users: Vec<Arc<UserCtx>> = self.users.lock().unwrap().values().cloned().collect();
        for u in users {
            u.stop_all();
        }
    }

    /// Kill every session process (server exit).
    pub fn kill_all(&self) {
        for u in self.users.lock().unwrap().values() {
            for h in u.hosts.lock().unwrap().values() {
                h.kill();
            }
        }
    }
}

/// Create the worktrees a server that went away left half-way, and start the bots whose
/// profile asks for it. Other sessions that were running
/// then ([`Session::autostart`]) are not restarted here: a client resumes each one when the
/// user opens it (`SessionInfo::resume_on_open`), so a server start does not launch every
/// agent CLI at once.
fn spawn_resume_preparing(ctx: std::sync::Weak<UserCtx>) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    rt.spawn(async move {
        if let Some(c) = ctx.upgrade() {
            c.resume_preparing();
            // Bots whose profile asks for it start with the server (`docs/bots.md`).
            c.autostart_bots();
        }
    });
}

pub(crate) fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// (provider, account slug or `None` = the provider's default login).
type UsageKey = (String, Option<String>);

/// One user's state. Every resource id in a request is resolved here (in this user's stores
/// only) before a handler runs, so a connection can only reach its own user's resources.
pub struct UserCtx {
    user: UserInfo,
    paths: Paths,
    providers: Providers,
    detections: Mutex<HashMap<String, Detection>>,
    accounts: Mutex<AccountStore>,
    /// Usage per (provider, account slug or `None` = the default login), with when it was
    /// read: the one place usage is kept (`account.usage`, `docs/usage.md`).
    usage: Mutex<HashMap<UsageKey, (std::time::Instant, Option<meninx_proto::UsageInfo>)>>,
    configs: Mutex<ConfigurationStore>,
    repos: Mutex<RepoStore>,
    sessions: Mutex<SessionStore>,
    hosts: Mutex<HashMap<String, Arc<TermHost>>>,
    /// Sessions' user terminals (`uterm.*`).
    uterms: Mutex<UTerms>,
    events: broadcast::Sender<Notify>,
    runner: Arc<dyn Runner>,
    audit: Arc<dyn Audit>,
    launch_env: LaunchEnv,
    watchers: Watchers,
    write_lock: Mutex<()>,
    /// 원격(SSH) sessions' SFTP connections (`docs/ssh-workspace.md`), made on first use.
    remote: std::sync::OnceLock<crate::remote::Remote>,
    github: GithubSetup,
    /// The agent bridge: sessions' tokens, app calls in flight.
    bridge: crate::bridge::BridgeState,
    /// What the user allowed agents to do beyond their session (`docs/approvals.md`).
    grants: Mutex<meninx_core::approval::Grants>,
    /// The user's auto answer choices per agent (`docs/auto-answers.md`) and when each
    /// session's dialog was last answered.
    auto_answers: Mutex<meninx_core::auto_answer::AutoAnswers>,
    answered: Mutex<HashMap<String, std::time::Instant>>,
    /// Since when each running agent session's screen shows its CLI at its input
    /// ([`meninx_agents::screen::ScreenManifest::at_input`]); queued prompts wait for it.
    at_input: Mutex<HashMap<String, std::time::Instant>>,
    /// Session handoffs in progress, by session id (`docs/session-handoff.md`).
    handoffs: Mutex<HashMap<String, handoff::Handoff>>,
    /// Events canvas pages sent to their session's agent (`docs/canvas-renderers.md`).
    canvas_events: canvases::CanvasEvents,
    /// What the connected apps show (`ui.report`, `open_file.rs`).
    ui_reports: open_file::UiReports,
    /// This context itself (set once by [`Server::authorize`]), for tasks that outlive a call.
    this: std::sync::OnceLock<std::sync::Weak<UserCtx>>,
    /// Sessions whose pending worktrees a background job is creating
    /// ([`UserCtx::spawn_prepare`]).
    preparing: Mutex<HashSet<String>>,
    /// The session list's branch badges, kept across restarts (`branch_badges.rs`).
    branch_badges: branch_badges::BranchBadges,
    /// Detected base branches of repos without a configured one, by repo folder, with when
    /// they were detected ([`BASE_CACHE_TTL`]): `repo.list` follows every `ReposChanged`.
    detected_bases: Mutex<HashMap<PathBuf, (std::time::Instant, String)>>,
    /// The file being downloaded from an SSH host or from behind a prefix (`transfer.rs`): read
    /// whole once, kept while its pieces are asked for.
    download: Mutex<Option<(String, Arc<Vec<u8>>)>>,
    /// What the bots' signals are made from (`signals.rs`).
    signals: Mutex<signals::Watch>,
}

/// How long a detected base branch is reused by `repo.list` (detection runs several git
/// commands per repo, seconds per repo on a busy machine).
const BASE_CACHE_TTL: Duration = Duration::from_secs(20);

/// How a user context reaches GitHub: credential-token cache + HTTPS client, `gh` fallback.
struct GithubSetup {
    gh: Option<PathBuf>,
    credentials: Arc<crate::pr::Credentials>,
    http: Arc<crate::pr::HttpApi>,
}

impl UserCtx {
    fn open(
        user: UserInfo,
        paths: Paths,
        runner: Arc<dyn Runner>,
        audit: Arc<dyn Audit>,
        launch_env: LaunchEnv,
        github: GithubSetup,
        bridge: Option<crate::bridge::BridgeConfig>,
    ) -> Result<Self, ProtoError> {
        let report = meninx_core::migrate_profiles(&paths).map_err(|e| core_error(&e))?;
        if report != Default::default() {
            tracing::info!(
                "migrated {} profile(s) to accounts/configurations, {} session(s)",
                report.profiles,
                report.sessions
            );
            audit.record(
                &user,
                "migrate.profiles",
                &format!("profiles={} sessions={}", report.profiles, report.sessions),
            );
        }
        let accounts = AccountStore::open(&paths).map_err(|e| core_error(&e))?;
        let configs = ConfigurationStore::open(&paths).map_err(|e| core_error(&e))?;
        let mut sessions = SessionStore::open(&paths).map_err(|e| core_error(&e))?;
        let repos = RepoStore::open(&paths).map_err(|e| core_error(&e))?;
        // Desk: sessions made before per-session bases get today's base pinned.
        if meninx_core::pin_session_bases(&mut sessions, &repos) {
            sessions.persist().map_err(|e| core_error(&e))?;
        }
        let providers = Providers::load(&paths.providers_dir());
        let grants = meninx_core::approval::Grants::load(&paths);
        let auto_answers = meninx_core::auto_answer::AutoAnswers::load(&paths);
        let branch_badges =
            branch_badges::BranchBadges::load(paths.root().join("branch-badges.json"));
        Ok(UserCtx {
            user,
            paths,
            providers,
            detections: Mutex::new(HashMap::new()),
            accounts: Mutex::new(accounts),
            usage: Mutex::new(HashMap::new()),
            configs: Mutex::new(configs),
            repos: Mutex::new(repos),
            sessions: Mutex::new(sessions),
            hosts: Mutex::new(HashMap::new()),
            uterms: Mutex::new(UTerms::default()),
            events: broadcast::channel(4096).0,
            runner,
            audit,
            launch_env,
            watchers: Watchers::default(),
            write_lock: Mutex::new(()),
            remote: std::sync::OnceLock::new(),
            github,
            bridge: crate::bridge::BridgeState::new(bridge),
            grants: Mutex::new(grants),
            auto_answers: Mutex::new(auto_answers),
            answered: Mutex::new(HashMap::new()),
            at_input: Mutex::new(HashMap::new()),
            handoffs: Mutex::new(HashMap::new()),
            canvas_events: Default::default(),
            ui_reports: Default::default(),
            this:std::sync::OnceLock::new(),
            preparing: Mutex::new(HashSet::new()),
            branch_badges,
            detected_bases: Mutex::new(HashMap::new()),
            download: Mutex::new(None),
            signals: Mutex::new(signals::Watch::default()),
        })
    }

    /// The user.
    pub fn user(&self) -> &UserInfo {
        &self.user
    }

    /// Subscribe to this user's notifications.
    pub fn subscribe(&self) -> broadcast::Receiver<Notify> {
        self.events.subscribe()
    }

    fn notify(&self, n: Notify) {
        // Edits and git changes make the session's branch badge stale.
        if let Notify::FsChanged { session, .. } | Notify::GitChanged { session, .. } = &n {
            self.branch_badges.mark(session);
        }
        let _ = self.events.send(n);
    }

    /// Connections subscribed to this user's notifications (the apps; agent bridge
    /// connections do not subscribe).
    pub fn subscriber_count(&self) -> usize {
        self.events.receiver_count()
    }

    /// Agent bridge: does `token` belong to `session`?
    pub fn agent_check(&self, session: &str, token: &str) -> bool {
        self.bridge.check(session, token)
    }

    /// `meninx_create_child_session`'s agent: `None` when no argument names one (the parent's).
    /// `agent`: a provider id or name; `account`: an account slug or name of it (`default` = the
    /// CLI's own login; missing = the parent's for the parent's provider, else its first
    /// account); `profile`: a configuration slug or name (missing = the parent's).
    fn child_agent_arg(
        &self,
        parent: &Session,
        agent: &str,
        account: &str,
        profile: &str,
    ) -> Result<Option<SessionTarget>, String> {
        if agent.is_empty() && account.is_empty() && profile.is_empty() {
            return Ok(None);
        }
        let provider = if agent.is_empty() {
            parent.provider.clone()
        } else {
            self.providers
                .list()
                .iter()
                .find(|p| p.id().eq_ignore_ascii_case(agent) || p.display_name().eq_ignore_ascii_case(agent))
                .map(|p| p.id().to_owned())
                .ok_or_else(|| {
                    let ids: Vec<&str> = self.providers.list().iter().map(|p| p.id()).collect();
                    format!("no agent `{agent}` (agents: {})", ids.join(", "))
                })?
        };
        let account = {
            let accounts = self.accounts.lock().unwrap();
            let mut of_provider = accounts.of_provider(&provider);
            if account.eq_ignore_ascii_case("default") {
                None
            } else if !account.is_empty() {
                let a = of_provider
                    .find(|a| a.slug.eq_ignore_ascii_case(account) || a.name.eq_ignore_ascii_case(account))
                    .ok_or_else(|| format!("no account `{account}` of agent `{provider}`"))?;
                Some(a.slug.clone())
            } else if provider == parent.provider {
                parent.account.clone()
            } else if self.providers.get(&provider).is_some_and(|p| p.capabilities().accounts) {
                of_provider.next().map(|a| a.slug.clone())
            } else {
                None
            }
        };
        let configuration = if profile.is_empty() {
            parent.configuration.clone()
        } else {
            let configs = self.configs.lock().unwrap();
            configs
                .list()
                .iter()
                .find(|c| c.slug.eq_ignore_ascii_case(profile) || c.name.eq_ignore_ascii_case(profile))
                .map(|c| c.slug.clone())
                .ok_or_else(|| format!("no profile `{profile}`"))?
        };
        Ok(Some(SessionTarget {
            provider,
            account,
            configuration,
        }))
    }

    /// The family tools of the agent bridge (`docs/session-family.md`), answered here;
    /// `None` = not a family tool. Blocking (git, the session store).
    fn family_tool(&self, session: &str, tool: &str, args: &serde_json::Value) -> Option<meninx_proto::AgentToolResult> {
        use crate::bridge::{TOOL_CREATE_CHILD, TOOL_LIST_RELATED, TOOL_MERGE_CHILD, TOOL_SEND, TOOL_SYNC_PARENT};
        let ok = |v: serde_json::Value| meninx_proto::AgentToolResult {
            text: serde_json::to_string_pretty(&v).expect("json"),
            is_error: false,
            image: None,
        };
        let err = |t: String| meninx_proto::AgentToolResult { text: t, is_error: true, image: None };
        let s = match self.resolve_session(session) {
            Ok(s) => s,
            Err(e) => return Some(err(format!("session not available: {e}"))),
        };
        let all = self.sessions.lock().unwrap().list().to_vec();
        let text = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_owned();
        Some(match tool {
            TOOL_LIST_RELATED => {
                let repos = self.repos.lock().unwrap().clone();
                let rows: Vec<serde_json::Value> = meninx_core::family::related(&all, &s)
                    .iter()
                    .map(|x| {
                        let relation = if s.parent.as_ref() == Some(&x.id) {
                            "parent"
                        } else if x.parent.as_ref() == Some(&s.id) {
                            "child"
                        } else if s.bot.as_ref() == Some(&x.id) || x.is_bot() {
                            // Its own bot, or any bot (every session reaches the bots).
                            "bot"
                        } else if x.bot.as_ref() == Some(&s.id) {
                            "worker"
                        } else if s.parent.is_some() && x.parent == s.parent {
                            "sibling"
                        } else {
                            // A bot sees every session (`docs/bots.md`).
                            "session"
                        };
                        let info = self.info(x);
                        serde_json::json!({
                            "id": x.id.to_string(),
                            "title": x.title,
                            "relation": relation,
                            "folder": x.root,
                            "shared_folder": x.shared,
                            "running": info.state == SessionState::Running,
                            "activity": format!("{:?}", info.activity),
                            // Messages (a child's first prompt too) not typed in yet.
                            "queued_messages": self.bridge.pending(x.id.as_str()),
                            "repositories": x.worktrees.iter().map(|w| serde_json::json!({
                                "name": repos.get(&w.repo).map_or_else(|| w.name.clone(), |r| r.name.clone()),
                                "branch": w.branch,
                                "folder": w.path,
                            })).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                ok(serde_json::json!({ "sessions": rows }))
            }
            TOOL_CREATE_CHILD => {
                let shared = args.get("shared").and_then(|v| v.as_bool()).unwrap_or(false);
                let repos = self.repos.lock().unwrap().clone();
                let mut ids = Vec::new();
                let wanted: Vec<&str> = args
                    .get("repos")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                    .collect();
                // A bot's workers pick from every registered repository (`docs/bots.md`).
                if s.is_bot() {
                    match self.registered_repo_ids(&wanted) {
                        Ok(found) => ids = found,
                        Err(e) => return Some(err(e)),
                    }
                }
                for want in wanted.iter().copied().filter(|_| !s.is_bot()) {
                    let found = s.worktrees.iter().find(|w| {
                        w.name.eq_ignore_ascii_case(want)
                            || repos.get(&w.repo).is_some_and(|r| r.name.eq_ignore_ascii_case(want))
                    });
                    match found {
                        Some(w) => ids.push(w.repo.to_string()),
                        None => return Some(err(format!("this session has no repository `{want}`"))),
                    }
                }
                let agent = match self.child_agent_arg(&s, &text("agent"), &text("account"), &text("profile")) {
                    Ok(a) => a,
                    Err(e) => return Some(err(e)),
                };
                let prompt = text("prompt");
                let first = Some(prompt.as_str()).filter(|p| !p.is_empty());
                let created = if s.is_bot() {
                    self.bot_worker(&s, ids, &text("title"), agent, first)
                } else {
                    self.create_child(session, shared, &ids, &text("title"), agent, Some(first), (0, 0))
                };
                match created {
                    Ok((Response::SessionCreated { session: c, failures, .. }, in_args)) => {
                        // On its command line the CLI submits it itself after its start
                        // dialogs; otherwise it is typed in once the CLI is at its input.
                        if first.is_some() && !in_args {
                            self.bridge.enqueue(&c.id, Some(s.id.as_str()), prompt.clone());
                            self.deliver_pending(&c.id);
                        }
                        ok(serde_json::json!({
                            "id": c.id,
                            "title": c.title,
                            "agent": c.provider,
                            "account": c.account,
                            "profile": c.configuration,
                            "shared_folder": c.shared,
                            "folder": c.root,
                            "repositories": c.repos.iter().map(|r| serde_json::json!({
                                "name": r.name, "branch": r.branch, "base": r.base, "folder": r.path,
                            })).collect::<Vec<_>>(),
                            "failed_repositories": failures.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
                            "first_prompt": match (first, in_args) {
                                (None, _) => "none",
                                (Some(_), true) => "passed on its command line: its agent starts on it",
                                (Some(_), false) => "queued until it is ready",
                            },
                        }))
                    }
                    Ok(_) => err("unexpected answer".into()),
                    Err(e) => err(format!("could not create the child session: {e}")),
                }
            }
            crate::bridge::TOOL_ADD_TARGETS => {
                // Original repositories and folders were approved by the user before.
                let repos = self.repos.lock().unwrap().clone();
                let t = match parse_targets(args, &repos) {
                    Ok(t) => t,
                    Err(e) => return Some(err(e)),
                };
                let mut info = None;
                let mut problems: Vec<String> = Vec::new();
                for (repo, base) in &t.worktrees {
                    if s.worktree(repo).is_some() || s.pending.iter().any(|p| &p.repo == repo) {
                        continue;
                    }
                    let req = Request::SessionAttachRepo {
                        id: s.id.to_string(),
                        repo: repo.to_string(),
                        base: base.clone(),
                        background: s.parent.is_none(),
                    };
                    match self.handle_repos(req) {
                        Ok(Response::Session(i)) => info = Some(i),
                        Ok(_) => {}
                        Err(e) => problems.push(format!("worktree {}: {e}", repos.get(repo).map_or_else(|| repo.to_string(), |r| r.name.clone()))),
                    }
                }
                let originals: Vec<String> = t.originals.iter().map(|r| r.to_string()).collect();
                if !originals.is_empty() || !t.work_paths.is_empty() {
                    let cur = self.resolve_session(s.id.as_str()).unwrap_or(s.clone());
                    match self.session_add_targets(&cur, &originals, &t.work_paths) {
                        Ok(i) => info = Some(i),
                        Err(e) => problems.push(e.to_string()),
                    }
                }
                let info = info.unwrap_or_else(|| self.info(&self.resolve_session(s.id.as_str()).unwrap_or(s.clone())));
                let targets: Vec<serde_json::Value> = info
                    .repos
                    .iter()
                    .map(|r| serde_json::json!({ "kind": format!("{:?}", r.kind).to_lowercase(), "name": r.name, "path": r.path }))
                    .collect();
                let body = serde_json::json!({
                    "targets": targets,
                    "being_created": info.pending_repos,
                    "problems": problems,
                });
                if problems.is_empty() { ok(body) } else { meninx_proto::AgentToolResult { is_error: true, ..ok(body) } }
            }
            crate::bridge::TOOL_GROUP => {
                // Sessions other than the caller were approved by the user before (`agent_call`).
                let ids = match group_members(&all, args) {
                    Ok(ids) => ids,
                    Err(e) => return Some(err(e)),
                };
                let agent = match self.child_agent_arg(&s, &text("agent"), &text("account"), &text("profile")) {
                    Ok(a) => a.unwrap_or_else(|| s.target()),
                    Err(e) => return Some(err(e)),
                };
                let prompt = text("prompt");
                let first = Some(prompt.as_str()).filter(|p| !p.is_empty());
                // A worktree session of the sessions' registered repositories (made at once,
                // no fetch), as the new-session dialog's 워크트리 would make it.
                let mut repos: Vec<String> = Vec::new();
                for m in all.iter().filter(|x| ids.iter().any(|i| i == x.id.as_str())) {
                    for w in &m.worktrees {
                        if !repos.contains(&w.repo.to_string()) {
                            repos.push(w.repo.to_string());
                        }
                    }
                }
                let req = NewSession {
                    provider: agent.provider,
                    account: agent.account,
                    configuration: agent.configuration,
                    repos,
                    originals: Vec::new(),
                    work_paths: Vec::new(),
                    refresh_base: false,
                    bases: Default::default(),
                    background: false,
                    title: text("title"),
                    start: true,
                    cols: 0,
                    rows: 0,
                };
                match self.group_sessions(&ids, req, first) {
                    Ok((Response::SessionCreated { session: p, .. }, in_args)) => {
                        if first.is_some() && !in_args {
                            self.bridge.enqueue(&p.id, Some(s.id.as_str()), prompt.clone());
                            self.deliver_pending(&p.id);
                        }
                        ok(serde_json::json!({
                            "id": p.id,
                            "title": p.title,
                            "agent": p.provider,
                            "account": p.account,
                            "profile": p.configuration,
                            "folder": p.root,
                            "children": ids,
                            "repositories": p.repos.iter().map(|r| serde_json::json!({
                                "name": r.name, "branch": r.branch, "base": r.base, "folder": r.path,
                            })).collect::<Vec<_>>(),
                            "first_prompt": match (first, in_args) {
                                (None, _) => "none",
                                (Some(_), true) => "passed on its command line: its agent starts on it",
                                (Some(_), false) => "queued until it is ready",
                            },
                        }))
                    }
                    Ok(_) => err("unexpected answer".into()),
                    Err(e) => err(format!("could not group the sessions: {e}")),
                }
            }
            TOOL_SEND => {
                // `steer` / `interrupt` were approved by the user before (`agent_call`).
                let message = text("message");
                if message.is_empty() {
                    return Some(err("`message` is required".into()));
                }
                let mode = send_mode(args).map_err(err);
                let mode = match mode {
                    Ok(m) => m,
                    Err(e) => return Some(e),
                };
                let target = match self.related_target(&s, &text("session")) {
                    Ok(t) => t,
                    Err(e) => return Some(err(e)),
                };
                let tid = target.id.as_str();
                // Its conversation is being replaced: the new one gets the message.
                if self.in_handoff(tid) {
                    let full = format!(
                        "[Meninx] Message from session \"{}\" ({}):\n{message}",
                        s.title, s.id
                    );
                    let id = self.bridge.enqueue(tid, Some(s.id.as_str()), full);
                    return Some(ok(serde_json::json!({
                        "delivered": false,
                        "message_id": id,
                        "note": "queued: its conversation is being handed off to a new one, which gets the message when it is ready (see meninx_sent_messages)",
                    })));
                }
                // An agent session that is not running is woken by the message, whatever
                // stopped it (a server restart, its CLI exiting by itself, the user): its
                // conversation resumes and the message is typed in once it is ready. A sender
                // handing work to a stopped session (a bot, its parent, a sibling) means it to
                // be done, and nobody else would start it again.
                let mut woken = false;
                if target.kind == SessionKind::Agent
                    && !self.existing_host(tid).is_some_and(|h| h.is_running())
                {
                    if let Err(e) = self.start(&target) {
                        let _ = self.sessions.lock().unwrap().set_autostart(&target.id, false);
                        return Some(err(format!("could not wake session `{tid}`: {e}")));
                    }
                    self.audit("session.wake", &format!("{} -> {tid}", s.id));
                    woken = true;
                }
                let Some(host) = self.existing_host(tid).filter(|h| h.is_running()) else {
                    return Some(err(format!("session `{tid}` is not running")));
                };
                let provider = match self.provider(&target.provider) {
                    Ok(p) => p,
                    Err(e) => return Some(err(e.to_string())),
                };
                let full = format!(
                    "{}\"{}\" ({}):\n{message}",
                    wait::MESSAGE_HEADER,
                    s.title,
                    s.id
                );
                let busy = matches!(
                    self.bridge.activity(tid),
                    meninx_proto::AgentActivity::Working | meninx_proto::AgentActivity::NeedsInput
                );
                let mut note = None;
                match mode {
                    "steer" if busy => {
                        if !provider.steers() {
                            return Some(err(format!(
                                "{}'s agent cannot take messages during its turn: use `queue` or `interrupt`",
                                target.title
                            )));
                        }
                        match self.send_prompt(tid, &full) {
                            Ok(()) => {
                                return Some(ok(serde_json::json!({
                                    "delivered": true,
                                    "note": "typed in during its turn: its agent sees it while working",
                                })));
                            }
                            // A dialog of the CLI is open: wait like `queue`.
                            Err(e) if e.id == "prompt-not-ready" => {
                                note = Some("it could not take it now (waiting for the user?): queued instead");
                            }
                            Err(e) => return Some(err(format!("could not type it in: {e}"))),
                        }
                    }
                    "interrupt" if busy => {
                        let Some(keys) = provider.interrupt_keys() else {
                            return Some(err(format!(
                                "Meninx cannot interrupt {}'s agent: use `queue`",
                                target.title
                            )));
                        };
                        if let Err(e) = host.write(keys.to_vec()) {
                            return Some(err(format!("could not interrupt it: {e}")));
                        }
                        self.audit("agent.interrupt", &format!("{} -> {tid}", s.id));
                        note = Some("its turn was interrupted: the message is typed in when its agent is back at its input");
                    }
                    _ => {}
                }
                let id = self.bridge.enqueue(tid, Some(s.id.as_str()), full);
                self.deliver_pending(tid);
                let queued = self.bridge.pending(tid) > 0;
                if woken {
                    note = Some("woken: it was not running, so Meninx started it (resuming its conversation); the message is queued and typed in as soon as its agent is ready (see meninx_sent_messages)");
                }
                ok(serde_json::json!({
                    "delivered": !queued,
                    "woken": woken,
                    "message_id": id,
                    "note": note.unwrap_or(if queued {
                        "queued: delivered when its current turn ends, or at once in its \
                         meninx_wait_session result when it waits for you (see meninx_sent_messages)"
                    } else {
                        "typed into its terminal"
                    }),
                }))
            }
            crate::bridge::TOOL_READ_SESSION => {
                let target = match self.related_target(&s, &text("session")) {
                    Ok(t) => t,
                    Err(e) => return Some(err(e)),
                };
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(30)
                    .clamp(1, 200) as usize;
                let Some(conversation) = target.conversation.clone() else {
                    return Some(err(format!(
                        "{} has no recorded conversation yet (its agent has not started, or its CLI does not report one)",
                        target.title
                    )));
                };
                let provider = match self.provider(&target.provider) {
                    Ok(p) => p,
                    Err(e) => return Some(err(e.to_string())),
                };
                let account = target.account.as_ref().and_then(|slug| {
                    self.accounts
                        .lock()
                        .unwrap()
                        .require(&target.provider, slug)
                        .ok()
                        .cloned()
                });
                match provider.transcript(account.as_ref(), &conversation, &target.root, limit) {
                    None => err(format!(
                        "Meninx cannot read {}'s conversations",
                        provider.display_name()
                    )),
                    Some(Err(e)) => err(format!("could not read its conversation: {e}")),
                    Some(Ok(entries)) => ok(serde_json::json!({
                        "session": target.id.to_string(),
                        "title": target.title,
                        "activity": format!("{:?}", self.bridge.activity(target.id.as_str())),
                        "entries": entries.iter().map(|e| serde_json::json!({
                            "role": e.role, "text": e.text, "at": e.at,
                        })).collect::<Vec<_>>(),
                    })),
                }
            }
            crate::bridge::TOOL_SENT_MESSAGES => {
                let title = |id: &str| {
                    all.iter()
                        .find(|x| x.id.as_str() == id)
                        .map_or_else(String::new, |x| x.title.clone())
                };
                match text("action").as_str() {
                    "" | "list" => ok(serde_json::json!({
                        "waiting": self.bridge.sent_by(s.id.as_str()).iter().map(|(to, m)| {
                            let preview: String = m.text.chars().take(200).collect();
                            serde_json::json!({
                                "id": m.id,
                                "to": to,
                                "to_title": title(to),
                                "text": preview,
                                "queued_at": m.at,
                            })
                        }).collect::<Vec<_>>(),
                    })),
                    "cancel" => {
                        let Some(id) = args.get("id").and_then(|v| v.as_u64()) else {
                            return Some(err("`id` is required".into()));
                        };
                        if self.bridge.cancel(s.id.as_str(), id) {
                            ok(serde_json::json!({ "cancelled": id }))
                        } else {
                            err(format!("no waiting message {id} of this session (already typed in?)"))
                        }
                    }
                    other => err(format!("unknown action `{other}` (list, cancel)")),
                }
            }
            TOOL_MERGE_CHILD => {
                let child = text("child");
                let squash = args.get("squash").and_then(|v| v.as_bool()).unwrap_or(false);
                if !all.iter().any(|x| x.id.as_str() == child && x.parent.as_ref() == Some(&s.id)) {
                    return Some(err(format!("`{child}` is not a child of this session")));
                }
                match self.merge_child(&child, squash) {
                    Ok(r) => ok(serde_json::json!({ "merges": merges_json(&r) })),
                    Err(e) => err(format!("merge failed: {e}")),
                }
            }
            crate::bridge::TOOL_REQUEST_WRITE | crate::bridge::TOOL_RELEASE_WRITE => {
                if !self.shares_folder(&s) {
                    return Some(ok(serde_json::json!({
                        "result": "this folder is not shared: you may edit freely"
                    })));
                }
                let owner = self.folder_owner(&s);
                let holder = self.bridge.writer(owner.as_str());
                if tool == crate::bridge::TOOL_RELEASE_WRITE {
                    if holder != s.id.as_str() {
                        return Some(ok(serde_json::json!({ "result": "you do not hold it" })));
                    }
                    self.bridge.set_writer(owner.as_str(), owner.as_str());
                    self.notify(Notify::SessionsChanged);
                    return Some(ok(serde_json::json!({ "result": "released to the folder's owner" })));
                }
                if holder == s.id.as_str() {
                    return Some(ok(serde_json::json!({ "result": "you already hold it" })));
                }
                let busy = self.existing_host(&holder).is_some_and(|h| h.is_running())
                    && matches!(
                        self.bridge.activity(&holder),
                        meninx_proto::AgentActivity::Working | meninx_proto::AgentActivity::NeedsInput
                    );
                if busy {
                    return Some(err(format!(
                        "session `{holder}` holds the write access and is working: ask it with \
                         meninx_send_to_session, or try again when it is idle"
                    )));
                }
                self.bridge.set_writer(owner.as_str(), s.id.as_str());
                self.audit("agent.write_access", &format!("{} from {holder}", s.id));
                self.notify(Notify::SessionsChanged);
                ok(serde_json::json!({ "result": "granted: you may edit files in the shared folder" }))
            }
            TOOL_SYNC_PARENT => {
                if s.parent.is_none() {
                    return Some(err("this session has no parent".into()));
                }
                match self.sync_parent(session) {
                    Ok(r) => ok(serde_json::json!({ "merges": merges_json(&r) })),
                    Err(e) => err(format!("sync failed: {e}")),
                }
            }
            _ => return None,
        })
    }

    /// The related session `to` of `s` (parent, child, sibling), or why not.
    fn related_target(&self, s: &Session, to: &str) -> Result<Session, String> {
        let all = self.sessions.lock().unwrap().list().to_vec();
        meninx_core::family::related(&all, s)
            .into_iter()
            .find(|x| x.id.as_str() == to)
            .cloned()
            .ok_or_else(|| format!("`{to}` is not a related session (see meninx_list_related_sessions)"))
    }

    /// `meninx_send_to_session` `steer` / `interrupt`: the user's approval (`docs/approvals.md`),
    /// asked before the family tool runs. `Ok` for other tools and modes.
    async fn approve_family(self: &Arc<Self>, session: &str, tool: &str, args: &serde_json::Value) -> Result<(), String> {
        if tool == crate::bridge::TOOL_ADD_TARGETS {
            // Worktrees are the session's own; original repositories and folders are the
            // user's files: asked, with what exactly.
            let repos = self.repos.lock().unwrap().clone();
            let t = parse_targets(args, &repos)?;
            let mut what: Vec<String> = Vec::new();
            what.extend(t.originals.iter().map(|r| format!("original repository {}", repos.get(r).map_or_else(|| r.to_string(), |x| x.name.clone()))));
            what.extend(t.work_paths.iter().map(|w| match w {
                meninx_proto::WorkPath::Pc => "every drive of this PC".to_owned(),
                meninx_proto::WorkPath::Dir(d) => format!("folder {d}"),
                meninx_proto::WorkPath::Ssh { host, path, via: None } => format!("SSH folder {host}:{path}"),
                meninx_proto::WorkPath::Ssh { host, path, via: Some(v) } => format!("{path} behind `{v}` on {host}"),
            }));
            if what.is_empty() {
                return Ok(());
            }
            return self.approve(session, approvals::CAP_TARGETS, session, &what.join("\n")).await;
        }
        if tool == crate::bridge::TOOL_GROUP {
            // Grouping changes other sessions' families: the user allows each one.
            let all = self.sessions.lock().unwrap().list().to_vec();
            let title = |id: &str| all.iter().find(|s| s.id.as_str() == id).map_or_else(String::new, |s| s.title.clone());
            let ids = group_members(&all, args)?;
            let detail = ids.iter().map(|id| title(id)).collect::<Vec<_>>().join(", ");
            for id in ids.iter().filter(|id| id.as_str() != session) {
                self.approve(session, approvals::CAP_GROUP, id, &detail).await?;
            }
            return Ok(());
        }
        if tool != crate::bridge::TOOL_SEND {
            return Ok(());
        }
        let capability = match send_mode(args)? {
            "steer" => approvals::CAP_STEER,
            "interrupt" => approvals::CAP_INTERRUPT,
            _ => return Ok(()),
        };
        let s = self.resolve_session(session).map_err(|e| e.to_string())?;
        let to = args.get("session").and_then(|v| v.as_str()).unwrap_or("").trim().to_owned();
        let target = self.related_target(&s, &to)?;
        // Not in a turn: both act like `queue`, nothing to ask.
        if !matches!(
            self.bridge.activity(target.id.as_str()),
            meninx_proto::AgentActivity::Working | meninx_proto::AgentActivity::NeedsInput
        ) {
            return Ok(());
        }
        let message = args.get("message").and_then(|v| v.as_str()).unwrap_or("");
        let detail: String = message.chars().take(400).collect();
        self.approve(s.id.as_str(), capability, target.id.as_str(), &detail).await
    }

    /// Messages queued for `session` (tests, diagnostics).
    pub fn queued(&self, session: &str) -> usize {
        self.bridge.pending(session)
    }

    /// Type the next queued message into `session` when it can take one (not working / not
    /// waiting for the user, its TUI at its input); otherwise it stays queued.
    pub(crate) fn deliver_pending(&self, session: &str) {
        use meninx_proto::AgentActivity;
        // Held for the new conversation (`docs/session-handoff.md`).
        if self.in_handoff(session) {
            return;
        }
        if matches!(
            self.bridge.activity(session),
            AgentActivity::Working | AgentActivity::NeedsInput
        ) {
            return;
        }
        if self.bridge.pending(session) == 0 || !self.input_settled(session) {
            return;
        }
        let Some(msg) = self.bridge.dequeue(session) else {
            return;
        };
        match self.send_prompt(session, &msg.text) {
            // Typed in: the turn starts (the screen confirms it).
            Ok(()) => self.begin_turn(session),
            // Not ready, or not running (yet / any more): it waits for the next start.
            Err(e) if e.id == "prompt-not-ready" || e.id == "session-not-running" => {
                self.bridge.requeue(session, msg)
            }
            Err(e) => tracing::warn!("session {session}: a queued message was dropped: {e}"),
        }
    }

    /// `session`'s CLI can take a typed prompt: its screen rules show it at its input
    /// (no start dialog, no auto-answered dialog) for [`INPUT_SETTLE`], and none of its
    /// dialogs was auto-answered within that time (the next one may not be drawn yet).
    /// Providers without screen rules: only the terminal's paste mode decides
    /// (`meninx_agents::prompt_writes`).
    fn input_settled(&self, session: &str) -> bool {
        let Ok(s) = self.resolve_session(session) else {
            return true;
        };
        let Some(m) = self.providers.get(&s.provider).and_then(|p| p.screen_manifest()) else {
            return true;
        };
        let Some(host) = self.existing_host(session) else {
            return true; // `send_prompt` says it is not running
        };
        let lines = host.screen_text();
        let title = host.title();
        let since = {
            let mut at = self.at_input.lock().unwrap();
            if !m.at_input(&meninx_agents::screen::ScreenInput { lines: &lines, title: &title }) {
                at.remove(session);
                return false;
            }
            *at.entry(session.to_owned()).or_insert_with(std::time::Instant::now)
        };
        let prefix = format!("{session} ");
        let answered_now = self
            .answered
            .lock()
            .unwrap()
            .iter()
            .any(|(k, t)| k.starts_with(&prefix) && t.elapsed() < INPUT_SETTLE);
        since.elapsed() >= INPUT_SETTLE && !answered_now
    }

    /// Agent bridge: carry out a tool call of `session`'s agent (the daemon answers itself or
    /// asks the connected apps).
    pub async fn agent_call(self: &Arc<Self>, session: &str, tool: &str, args: &str) -> meninx_proto::AgentToolResult {
        if tool == meninx_proto::browser::OPEN_URL {
            return crate::bridge::open_url(&self.bridge, session, args, |n| self.notify(n)).await;
        }
        if let Some(r) = self.terminal_tool(session, tool, args).await {
            return r;
        }
        if let Some(r) = self.profile_tool(session, tool, args).await {
            return r;
        }
        if let Some(r) = self.remote_tool(session, tool, args).await {
            return r;
        }
        if let Some(r) = self.explorer_tool(session, tool, args).await {
            return r;
        }
        if let Some(r) = self.open_file_tool(session, tool, args).await {
            return r;
        }
        if tool == crate::bridge::TOOL_SESSION {
            // With what the app shows of it (`open_file.rs`); blocking: the session store.
            let (me, sid) = (self.clone(), session.to_owned());
            return tokio::task::spawn_blocking(move || me.session_tool(&sid)).await.unwrap_or_else(|_| {
                meninx_proto::AgentToolResult {
                    text: "the tool failed".into(),
                    is_error: true,
                    image: None,
                }
            });
        }
        if meninx_proto::browser::TOOLS.contains(&tool) {
            return self.browser_tool(session, tool, args).await;
        }
        if tool == crate::bridge::TOOL_WIDGET {
            return match serde_json::from_str::<serde_json::Value>(if args.trim().is_empty() { "{}" } else { args }) {
                Ok(v) => self.widget_tool(session, &v).await,
                Err(e) => meninx_proto::AgentToolResult {
                    text: format!("invalid arguments: {e}"),
                    is_error: true,
                    image: None,
                },
            };
        }
        if tool == crate::bridge::TOOL_WAIT {
            return self.wait_tool(session, args).await;
        }
        if tool == crate::bridge::TOOL_CANVAS {
            return match serde_json::from_str::<serde_json::Value>(if args.trim().is_empty() { "{}" } else { args }) {
                Ok(v) => self.canvas_tool(session, &v).await,
                Err(e) => meninx_proto::AgentToolResult {
                    text: format!("invalid arguments: {e}"),
                    is_error: true,
                    image: None,
                },
            };
        }
        if crate::bridge::is_family_tool(tool) {
            let parsed: serde_json::Value = match serde_json::from_str(if args.trim().is_empty() { "{}" } else { args }) {
                Ok(v) => v,
                Err(e) => {
                    return meninx_proto::AgentToolResult {
                        text: format!("invalid arguments: {e}"),
                        is_error: true,
                        image: None,
                    };
                }
            };
            if let Err(why) = self.approve_family(session, tool, &parsed).await {
                return meninx_proto::AgentToolResult {
                    text: why,
                    is_error: true,
                    image: None,
                };
            }
            let (me, session, tool) = (self.clone(), session.to_owned(), tool.to_owned());
            return tokio::task::spawn_blocking(move || me.family_tool(&session, &tool, &parsed))
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| meninx_proto::AgentToolResult {
                    text: "the tool failed".into(),
                    is_error: true,
                    image: None,
                });
        }
        // Apps subscribe to the notifications; agent connections do not.
        let apps = self.subscriber_count() > 0;
        let info = || self.resolve_session(session).map(|s| self.info(&s));
        crate::bridge::call(&self.bridge, session, tool, args, info, apps, |n| self.notify(n)).await
    }

    /// Agent bridge: a hook of `session`'s agent CLI. Updates the session's activity; the
    /// answer is `Some(reason)` to refuse a tool call (no rule refuses anything yet).
    pub fn agent_hook(&self, session: &str, event: meninx_proto::AgentHookEvent) -> Option<String> {
        self.bridge.mark_hooked(session);
        // The CLI's conversation changed (a new one after `/clear`, another via `/resume`):
        // the next start resumes that one.
        if let meninx_proto::AgentHookEvent::SessionStart {
            conversation: Some(c),
            ..
        } = &event
            && let Ok(id) = SessionId::parse(session)
        {
            let _ = self
                .sessions
                .lock()
                .unwrap()
                .set_conversation(&id, Some(c.clone()));
        }
        if let Some(a) = self.bridge.hook_activity(session, &event, self.screen_led(session)) {
            self.set_activity(session, a);
        }
        self.auto_title(session, &event);
        match &event {
            meninx_proto::AgentHookEvent::PreEdit { paths, .. } => self.edit_refusal(session, paths),
            _ => None,
        }
    }

    /// `session`'s provider has screen rules: its screen alone decides its turn state
    /// (`docs/agent-bridge.md`, "Activity"; `BridgeState::hook_activity`).
    fn screen_led(&self, session: &str) -> bool {
        self.resolve_session(session).is_ok_and(|s| {
            self.providers
                .get(&s.provider)
                .and_then(|p| p.screen_manifest())
                .is_some()
        })
    }

    /// Meninx typed a prompt into `session`: its turn starts (`BridgeState::begin_turn`).
    pub(crate) fn begin_turn(&self, session: &str) {
        self.at_input.lock().unwrap().remove(session);
        self.bridge.begin_turn(session);
        self.set_activity(session, meninx_proto::AgentActivity::Working);
    }

    /// Automatic session titles (`docs/session-titles.md`): a session with a default title is
    /// named by its provider from the first prompt; a CLI that names its conversations
    /// itself replaces that with its own name at the end of a turn. Provider-agnostic: only
    /// trait methods.
    fn auto_title(&self, session: &str, event: &meninx_proto::AgentHookEvent) {
        use meninx_core::AutoTitle;
        use meninx_proto::AgentHookEvent as E;
        let Ok(s) = self.resolve_session(session) else {
            return;
        };
        if s.auto_title.is_off() {
            return;
        }
        let Ok(provider) = self.provider(&s.provider) else {
            return;
        };
        let (title, next) = match (s.auto_title, event) {
            (AutoTitle::Pending, E::PromptSubmitted { prompt: Some(p) }) => {
                let Some(t) = provider.prompt_title(p) else {
                    return;
                };
                let next = if provider.names_conversations() {
                    AutoTitle::Provisional
                } else {
                    AutoTitle::Off
                };
                (t, next)
            }
            // A turn ended (with or without the CLI's list of background work).
            (_, E::Stopped | E::StoppedRunning { .. }) if provider.names_conversations() => {
                let Some(conversation) = s.conversation.as_deref() else {
                    return;
                };
                let account = s.account.as_ref().and_then(|slug| {
                    self.accounts
                        .lock()
                        .unwrap()
                        .require(&s.provider, slug)
                        .ok()
                        .cloned()
                });
                let Some(t) = provider.conversation_title(account.as_ref(), conversation) else {
                    return;
                };
                (t, AutoTitle::Off)
            }
            _ => return,
        };
        let title = title.trim().to_owned();
        if title.is_empty() {
            return;
        }
        if self
            .sessions
            .lock()
            .unwrap()
            .set_auto_title(&s.id, title.clone(), next)
            .is_err()
        {
            return;
        }
        self.audit(
            "session.auto_title",
            &format!("{} {next:?} {title:?}", s.id),
        );
        self.notify(Notify::SessionsChanged);
    }

    /// A tool hook (`PreEdit` / `PreShell`): the shared-folder lease, then the write guard,
    /// which may wait for the user's answer (`docs/write-guard.md`).
    pub async fn agent_tool_hook(
        self: &Arc<Self>,
        session: &str,
        event: meninx_proto::AgentHookEvent,
    ) -> Option<String> {
        // Blocking (the session store's lock): off the async workers.
        let (me, sid, ev) = (self.clone(), session.to_owned(), event.clone());
        let refused = tokio::task::spawn_blocking(move || me.agent_hook(&sid, ev))
            .await
            .unwrap_or(None);
        if let Some(reason) = refused {
            return Some(reason);
        }
        self.write_refusal(session, &event).await
    }

    /// The session whose folder `s` works in (a shared child's owner, else itself).
    pub(crate) fn folder_owner(&self, s: &Session) -> SessionId {
        let sessions = self.sessions.lock().unwrap();
        let mut cur = s.clone();
        for _ in 0..=meninx_core::family::MAX_DEPTH {
            if !cur.shared {
                break;
            }
            match cur.parent.as_ref().and_then(|p| sessions.get(p)) {
                Some(p) => cur = p.clone(),
                None => break,
            }
        }
        cur.id
    }

    /// `s` works in a folder another session shares.
    pub(crate) fn shares_folder(&self, s: &Session) -> bool {
        s.is_workspace()
            && self
                .sessions
                .lock()
                .unwrap()
                .list()
                .iter()
                .any(|x| x.id != s.id && meninx_core::same_path(&x.root, &s.root))
    }

    /// The write lease of shared folders: an edit inside a shared folder by a session that does
    /// not hold its write access is refused (`Some(reason)` for the agent).
    fn edit_refusal(&self, session: &str, paths: &[String]) -> Option<String> {
        let s = self.resolve_session(session).ok()?;
        if !self.shares_folder(&s) {
            return None;
        }
        let owner = self.folder_owner(&s);
        let holder = self.bridge.writer(owner.as_str());
        if holder == s.id.as_str() {
            return None;
        }
        let inside = paths.is_empty()
            || paths.iter().any(|p| {
                let p = std::path::Path::new(p);
                !p.is_absolute() || p.starts_with(&s.root)
            });
        if !inside {
            return None;
        }
        let title = self
            .resolve_session(&holder)
            .map(|h| h.title)
            .unwrap_or_default();
        self.audit("agent.edit_refused", &format!("{session} holder={holder}"));
        Some(format!(
            "This folder is shared with other sessions and session \"{title}\" ({holder}) holds \
             its write access. Ask for it with meninx_request_write_access (granted when that \
             session is not working), coordinate with meninx_send_to_session, or do the work in a \
             separate child session (meninx_create_child_session)."
        ))
    }

    fn set_activity(&self, session: &str, a: meninx_proto::AgentActivity) {
        if self.bridge.set_activity(session, a) {
            self.notify(Notify::Activity {
                session: session.to_owned(),
                activity: a,
            });
        }
    }

    /// Screen detection (`bridge::spawn_screen_watch`): read the screens of running agent
    /// sessions whose provider has screen rules and update their activity. `seen` keeps each
    /// session's last (output end, title): unchanged screens are not read again.
    pub fn screen_tick(&self, seen: &mut HashMap<String, (u64, String)>) {
        let hosts: Vec<(String, Arc<TermHost>)> = self
            .hosts
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, h)| h.state() == SessionState::Running)
            .map(|(k, h)| (k.clone(), h.clone()))
            .collect();
        seen.retain(|k, _| hosts.iter().any(|(id, _)| id == k));
        self.at_input
            .lock()
            .unwrap()
            .retain(|k, _| hosts.iter().any(|(id, _)| id == k));
        for (id, host) in hosts {
            self.screen_read(&id, &host, seen);
            // After the screen was read: a queued message waits for the CLI's input.
            if self.bridge.pending(&id) > 0 {
                self.deliver_pending(&id);
            }
        }
        self.handoff_tick();
        self.signal_tick();
    }

    /// One session's part of [`Self::screen_tick`].
    fn screen_read(&self, id: &str, host: &TermHost, seen: &mut HashMap<String, (u64, String)>) {
        let key = (host.end(), host.title());
        if seen.get(id) == Some(&key) && !self.bridge.screen_overdue(id) {
            return;
        }
        seen.insert(id.to_owned(), key.clone());
        let Ok(s) = self.resolve_session(id) else {
            return;
        };
        if s.kind != SessionKind::Agent {
            return;
        }
        let Some(m) = self
            .providers
            .get(&s.provider)
            .and_then(|p| p.screen_manifest())
        else {
            return;
        };
        let lines = host.screen_text();
        let input = meninx_agents::screen::ScreenInput {
            lines: &lines,
            title: &key.1,
        };
        {
            let mut at = self.at_input.lock().unwrap();
            if m.at_input(&input) {
                at.entry(id.to_owned()).or_insert_with(std::time::Instant::now);
            } else {
                at.remove(id);
            }
        }
        // A dialog Meninx answers by itself (`docs/auto-answers.md`).
        if let Some(ans) = m.answer(&input)
            && self.auto_answer(&s, host, &ans)
        {
            // Answered or held back: read this screen again on the next tick even if it does
            // not change (keys the CLI missed leave the dialog as it was).
            seen.remove(id);
        }
        let Some(state) = m.detect(&input) else {
            return;
        };
        if let Some(a) = self.bridge.screen_says(id, state) {
            self.set_activity(id, a);
        }
        // The turn ended without the CLI's `Stop` (an interrupt): what still runs, from the
        // CLI's own record.
        if self.bridge.take_unstopped_end(id)
            && let Some(transcript) = self.bridge.transcript(id)
            && let Some(running) = self
                .providers
                .get(&s.provider)
                .and_then(|p| p.background_running(&transcript))
        {
            let a = self.bridge.replace_background(id, running);
            self.set_activity(id, a);
        }
    }

    /// Agent bridge: an app's answer to a `Notify::AgentRequest`, from app connection `conn`
    /// ([`UserCtx::app_connected`]).
    pub fn agent_reply(&self, request: u64, conn: u64, result: Result<String, String>) {
        self.bridge.reply(request, conn, result);
    }

    /// An app connected (`token`: its resume token): its connection id for
    /// [`UserCtx::agent_reply`], [`UserCtx::app_left`], [`UserCtx::app_input`] and
    /// [`UserCtx::addressed`].
    pub fn app_connected(&self, token: &str) -> u64 {
        self.bridge.app_connected(token)
    }

    /// An app connection closed.
    pub fn app_left(&self, conn: u64) {
        self.bridge.app_left(conn);
        self.ui_forget(conn);
    }

    /// The user typed in app connection `conn` (the window in use gets calls that act).
    pub fn app_input(&self, conn: u64) {
        self.bridge.app_input(conn);
    }

    /// Is a notification for app connection `conn`? A `Notify::AgentRequest` goes only to the
    /// apps it asks (`docs/browser-control.md`, "Several windows").
    pub fn addressed(&self, n: &Notify, conn: u64) -> bool {
        match n {
            Notify::AgentRequest { request, .. } => self.bridge.addressed(*request, conn),
            _ => true,
        }
    }

    fn audit(&self, action: &str, target: &str) {
        self.audit.record(&self.user, action, target);
    }

    /// Record an action of this user in the audit log.
    pub fn audit_action(&self, action: &str, target: &str) {
        self.audit(action, target);
    }

    fn running_sessions(&self) -> usize {
        self.hosts
            .lock()
            .unwrap()
            .values()
            .filter(|h| h.is_running())
            .count()
    }

    fn stop_all(&self) {
        self.uterm_kill_all();
        let hosts: Vec<(String, Arc<TermHost>)> = self
            .hosts
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (id, h) in hosts {
            if h.is_running() {
                self.audit("session.stop", &id);
                let stopped = tokio::runtime::Handle::current().block_on(h.stop(STOP_TIMEOUT));
                if !stopped {
                    tracing::warn!("session {id} did not stop within {STOP_TIMEOUT:?}");
                }
            }
        }
    }

    /// Resolve a session id of this user.
    pub fn resolve_session(&self, id: &str) -> Result<Session, ProtoError> {
        let not_found = || ProtoError::new("session-not-found").arg("id", id);
        let sid = SessionId::parse(id).map_err(|_| not_found())?;
        self.sessions
            .lock()
            .unwrap()
            .get(&sid)
            .cloned()
            .ok_or_else(not_found)
    }

    /// The jail scope of file, git, search and definition requests: the worktree of `repo`
    /// attached to session `id` of this user. Nothing else is reachable through them.
    pub fn worktree_root(
        &self,
        id: &str,
        repo: &str,
    ) -> Result<(Session, SessionWorktree, RootJail), ProtoError> {
        let s = self.resolve_session(id)?;
        let not_attached = || {
            ProtoError::new("repo-not-attached").arg("name", repo)
        };
        let rid = RepoId::parse(repo).map_err(|_| not_attached())?;
        if let Some(wt) = s.worktree(&rid).cloned() {
            let j = RootJail::new(&wt.path)?;
            return Ok((s, wt, j));
        }
        // A work folder, by its key ([`meninx_core::work_dir_key`]): reachable by the file
        // requests; git requests find a repository there only when it is a work tree's root.
        // Its own folder too (the side panel's 세션 폴더).
        let dir = s
            .work_dirs()
            .into_iter()
            .chain(std::iter::once(s.root.clone()))
            .find(|d| meninx_core::work_dir_key(d) == repo)
            .ok_or_else(not_attached)?;
        let j = RootJail::new(&dir)?;
        let wt = SessionWorktree {
            repo: rid,
            name: work_dir_name(&dir),
            path: dir,
            branch: String::new(),
            base: String::new(),
            original: true,
        };
        Ok((s, wt, j))
    }

    /// The registered repository of a worktree (its main checkout, for base resolution).
    fn repo_path_of(&self, wt: &SessionWorktree) -> Option<PathBuf> {
        self.repos
            .lock()
            .unwrap()
            .get(&wt.repo)
            .map(|r| r.path.clone())
    }

    /// The session's base branch for a worktree (short name, `""` if none): what
    /// `git.status` compares with and 새 브랜치로 이어가기 starts from.
    pub(crate) fn session_base(&self, s: &Session, wt: &SessionWorktree) -> String {
        s.base_of(self.repos.lock().unwrap().get(&wt.repo), wt)
    }

    /// Record the branch a session worktree is now on (Desk's `setWorktreeBranch`): after
    /// 새 브랜치로 이어가기, the app's branch switch / 새 브랜치, and whenever the branch badges
    /// see its HEAD on another branch (a rename or checkout outside Meninx,
    /// `docs/repos-and-workspaces.md`). Saved, the session's (and its parent's) instructions
    /// regenerated, `SessionsChanged`.
    pub(crate) fn set_worktree_branch(
        &self,
        s: &Session,
        wt: &SessionWorktree,
        branch: &str,
    ) -> Result<(), ProtoError> {
        let mut updated = self.resolve_session(s.id.as_str())?;
        let Some(w) = updated.worktrees.iter_mut().find(|w| w.repo == wt.repo) else {
            return Ok(());
        };
        if w.branch == branch {
            return Ok(());
        }
        w.branch = branch.to_owned();
        self.sessions
            .lock()
            .unwrap()
            .upsert(updated.clone())
            .map_err(|e| core_error(&e))?;
        tracing::info!("session {}: {} is now on {branch}", s.id, wt.repo);
        self.refresh_root(&updated);
        // The parent's guidance lists its children's branches.
        if let Some(p) = updated.parent.as_ref().and_then(|p| self.resolve_session(p.as_str()).ok()) {
            self.refresh_root(&p);
        }
        self.notify(Notify::SessionsChanged);
        Ok(())
    }

    /// [`Self::set_worktree_branch`] with the branch the worktree has checked out now (nothing
    /// when detached: a rebase, bisect or commit checkout keeps the last branch).
    pub(crate) fn follow_head(&self, s: &Session, wt: &SessionWorktree, root: &std::path::Path) {
        let branch = crate::git_actions::current_branch(root);
        if branch.is_empty() {
            return;
        }
        if let Err(e) = self.set_worktree_branch(s, wt, &branch) {
            tracing::warn!("session {}: recording branch {branch} failed: {e:?}", s.id);
        }
    }

    /// Start (or join) the watcher of a session's repo worktree for one connection.
    pub fn watch(
        &self,
        id: &str,
        repo: &str,
    ) -> Result<broadcast::Receiver<Notify>, ProtoError> {
        let (s, wt, j) = self.worktree_root(id, repo)?;
        if s.worktree(&wt.repo).is_none() && !s.git_work_dirs().iter().any(|g| g.as_path() == wt.path.as_path()) {
            // A work folder can be a whole drive: never watched (the app refreshes on demand).
            // One that is a git work tree's root is watched like a repository.
            return Err(ProtoError::new("not-supported").arg("what", "fs.watch"));
        }
        self.watchers.acquire(
            s.id.as_str(),
            wt.repo.as_str(),
            &j,
            crate::watch::git_dir_of(j.root()),
        )
    }

    /// Release one connection's watch of a session's repo worktree.
    pub fn unwatch(&self, id: &str, repo: &str) {
        self.watchers.release(&crate::watch::key(id, repo));
    }

    /// Connections watching a session's repo worktree.
    pub fn watching(&self, id: &str, repo: &str) -> usize {
        self.watchers.watching(&crate::watch::key(id, repo))
    }

    /// Validate a text search: the worktrees to search (`q.repo`, else every attached repo, in
    /// attach order) and the compiled query.
    pub fn search_prepare(
        &self,
        q: &TextSearch,
    ) -> Result<(Vec<(String, RootJail)>, search::Prepared), ProtoError> {
        let s = self.resolve_session(&q.session)?;
        let mut roots = Vec::new();
        for wt in &s.worktrees {
            if q.repo.as_deref().is_some_and(|r| r != wt.repo.as_str()) {
                continue;
            }
            if let Ok(j) = RootJail::new(&wt.path) {
                roots.push((wt.repo.to_string(), j));
            }
        }
        if let Some(r) = &q.repo
            && roots.is_empty()
        {
            return Err(ProtoError::new("repo-not-attached").arg("name", r));
        }
        let first = roots
            .first()
            .map_or_else(|| s.root.clone(), |(_, j)| j.root().to_path_buf());
        let p = search::prepare(&first, q)?;
        Ok((roots, p))
    }

    fn audit_fs(&self, action: &str, session: &str, repo: &str, rel: &str) {
        self.audit(action, &format!("{session} {repo} {rel}"));
    }

    /// The terminal host of a resolved session (created idle on first use).
    pub fn host(&self, session: &Session) -> Arc<TermHost> {
        self.host_sized(session.id.as_str(), DEFAULT_COLS, DEFAULT_ROWS)
    }

    /// Session hosts keep their output in `sessions/<id>/output.log`
    /// ([`TermHost::attach_log`]): a host made after a server restart replays what the session
    /// printed before it.
    fn host_sized(&self, id: &str, cols: u16, rows: u16) -> Arc<TermHost> {
        self.hosts
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_insert_with(|| {
                let host = TermHost::new(id, cols, rows, self.events.clone());
                host.attach_log(&self.paths.session_output_log(id));
                host
            })
            .clone()
    }

    fn existing_host(&self, id: &str) -> Option<Arc<TermHost>> {
        self.hosts.lock().unwrap().get(id).cloned()
    }

    fn info(&self, s: &Session) -> SessionInfo {
        let unguarded = self.unguarded(s);
        let host = self.existing_host(s.id.as_str());
        let via_roots = self.via_root_infos(s);
        let repos = self.repos.lock().unwrap();
        let git_dirs = s.git_work_dirs();
        SessionInfo {
            id: s.id.to_string(),
            title: s.title.clone(),
            kind: match s.kind {
                SessionKind::Agent => meninx_proto::SessionKind::Agent,
                SessionKind::Login => meninx_proto::SessionKind::Login,
            },
            provider: s.provider.clone(),
            account: s.account.clone(),
            configuration: s.configuration.clone(),
            mode: match s.mode {
                SessionMode::Workspace => meninx_proto::SessionMode::Workspace,
                SessionMode::OriginalRepo => meninx_proto::SessionMode::OriginalRepo,
                SessionMode::Bot => meninx_proto::SessionMode::Bot,
                SessionMode::Path => meninx_proto::SessionMode::Path,
            },
            root: s.root.display().to_string(),
            // Every work target is browsed like a repository (by its key): worktrees, original
            // repositories, then folders on this machine, then remote folders.
            repos: s
                .worktrees
                .iter()
                .filter(|w| !w.original)
                .chain(s.worktrees.iter().filter(|w| w.original))
                .map(|w| SessionRepo {
                    repo: w.repo.to_string(),
                    name: repos
                        .get(&w.repo)
                        .map_or_else(|| w.name.clone(), |r| r.name.clone()),
                    folder: w.name.clone(),
                    path: w.path.display().to_string(),
                    branch: w.branch.clone(),
                    base: s.base_of(repos.get(&w.repo), w),
                    git: true,
                    kind: if w.original { TargetKind::Original } else { TargetKind::Worktree },
                    remote: None,
                })
                .chain(s.work_dirs().into_iter().map(|d| SessionRepo {
                    repo: meninx_core::work_dir_key(&d),
                    name: work_dir_name(&d),
                    folder: String::new(),
                    path: d.display().to_string(),
                    branch: String::new(),
                    base: String::new(),
                    git: git_dirs.iter().any(|g| g.as_path() == d.as_path()),
                    kind: TargetKind::Dir,
                    remote: None,
                }))
                .chain(s.remotes().into_iter().map(|r| SessionRepo {
                    repo: r.key(),
                    name: remote_name(r.host, r.path),
                    folder: String::new(),
                    path: format!("{}:{}", r.host, r.path),
                    branch: String::new(),
                    base: String::new(),
                    git: false,
                    kind: TargetKind::Remote,
                    remote: Some(remote_target(r)),
                }))
                // A workspace session without targets browses its own folder (not a bot).
                .chain((s.folder_only() && s.is_workspace()).then(|| SessionRepo {
                    repo: meninx_core::work_dir_key(&s.root),
                    name: work_dir_name(&s.root),
                    folder: String::new(),
                    path: s.root.display().to_string(),
                    branch: String::new(),
                    base: String::new(),
                    git: false,
                    kind: TargetKind::SessionFolder,
                    remote: None,
                }))
                .collect(),
            created_at: s.created_at,
            last_active: s.last_active,
            state: host.as_ref().map_or(SessionState::Stopped, |h| h.state()),
            term_title: host.as_ref().map(|h| h.title()).unwrap_or_default(),
            term_end: host.as_ref().map_or(0, |h| h.end()),
            pinned: s.pinned,
            archived: s.archived,
            activity: match host.as_ref().map(|h| h.state()) {
                Some(SessionState::Running) => self.bridge.activity(s.id.as_str()),
                _ => meninx_proto::AgentActivity::Unknown,
            },
            parent: s.parent.as_ref().map(|p| p.to_string()),
            bot: s.bot.as_ref().map(|b| b.to_string()),
            shared: s.shared,
            writer: self.shares_folder(s)
                && self.bridge.writer(self.folder_owner(s).as_str()) == s.id.as_str(),
            preparing: s.preparing(),
            pending_repos: s.pending.iter().map(|p| p.repo.to_string()).collect(),
            unguarded,
            resume_on_open: s.autostart
                && s.kind == SessionKind::Agent
                && !host.as_ref().is_some_and(|h| h.is_running()),
            branch: self.branch_badges.get(s.id.as_str()),
            handoff: self.handoff_status(s.id.as_str()),
            remote: s.remote().map(remote_target),
            via_roots,
            folder_only: s.folder_only(),
            root_key: meninx_core::work_dir_key(&s.root),
        }
    }

    /// The daemon's SFTP connections (made on first use, with the askpass broker).
    pub fn remote(&self) -> &crate::remote::Remote {
        self.remote
            .get_or_init(|| crate::remote::Remote::new(crate::remote::askpass::Broker::start(self.paths.clone())))
    }

    /// The file requests of a 원격(SSH) session's remote folder, over SFTP
    /// (`docs/ssh-workspace.md`), and of folders behind a command prefix (`docs/via.md`: an
    /// entered root, or a 원격(SSH) session made with 들어가기); `None`: not such a request.
    fn handle_remote_files(&self, req: &Request) -> Option<Result<Response, ProtoError>> {
        let (session, repo) = match req {
            Request::FsList { session, repo, .. }
            | Request::FsStat { session, repo, .. }
            | Request::FsRead { session, repo, .. }
            | Request::FsWrite { session, repo, .. }
            | Request::FsCreateFile { session, repo, .. }
            | Request::FsCreateDir { session, repo, .. }
            | Request::FsRename { session, repo, .. }
            | Request::FsDelete { session, repo, .. }
            | Request::FsCopy { session, repo, .. } => (session, repo),
            _ => return None,
        };
        let (host, root) = match self.remote_fs(session, repo) {
            Ok(Some(via_roots::RemoteFs::Sftp { host, root })) => (host, root),
            Ok(Some(via_roots::RemoteFs::Via { runner, prefix, root })) => {
                return Some(self.handle_via_files(req, session, &runner, &prefix, &root));
            }
            Ok(None) => return None,
            Err(e) => return Some(Err(e)),
        };
        let r = self.remote();
        let out = match req {
            Request::FsList { dir, .. } => r.list(&host, &root, dir).map(Response::Entries),
            Request::FsStat { path, .. } => r.stat(&host, &root, path).map(Response::Stat),
            Request::FsRead { path, max_bytes, .. } => r.read(&host, &root, path, *max_bytes).map(Response::File),
            Request::FsWrite {
                path,
                content,
                expected_version,
                encoding,
                ..
            } => r
                .write(&host, &root, path, content, expected_version.as_deref(), encoding.as_ref())
                .inspect(|_| self.audit_fs("fs.write", session, repo, path))
                .map(|version| Response::Written { version }),
            Request::FsCreateFile { path, content, .. } => r
                .create_file(&host, &root, path, content)
                .inspect(|_| self.audit_fs("fs.create_file", session, repo, path))
                .map(|version| Response::Written { version }),
            Request::FsCreateDir { path, .. } => r
                .create_dir(&host, &root, path)
                .inspect(|_| self.audit_fs("fs.create_dir", session, repo, path))
                .map(|_| Response::Unit),
            Request::FsRename { from, to, .. } => r
                .rename(&host, &root, from, to)
                .inspect(|_| self.audit_fs("fs.rename", session, repo, &format!("{from} -> {to}")))
                .map(|_| Response::Unit),
            // No recycle bin over SFTP: 삭제 removes for good (the app says so for remote
            // folders).
            Request::FsDelete { path, recursive, trash, .. } => r
                .delete(&host, &root, path, *recursive || *trash)
                .inspect(|_| self.audit_fs("fs.delete", session, repo, path))
                .map(|_| Response::Unit),
            _ => Err(ProtoError::new("not-supported").arg("what", req.method())),
        };
        Some(out)
    }

    fn repo_info(&self, r: &RegisteredRepo) -> RepoInfo {
        self.repo_infos(std::slice::from_ref(r)).remove(0)
    }

    /// The infos of `list`. Base detection runs git (several commands per repo): it runs
    /// without holding any store lock (every session request needs the session store), in
    /// parallel, and reuses results younger than [`BASE_CACHE_TTL`].
    fn repo_infos(&self, list: &[RegisteredRepo]) -> Vec<RepoInfo> {
        let counts: Vec<u32> = {
            let sessions = self.sessions.lock().unwrap();
            list.iter()
                .map(|r| sessions.count_using_repo(&r.id) as u32)
                .collect()
        };
        let defaults: Vec<Option<String>> = list.iter().map(meninx_core::repo_default_base).collect();
        let mut bases: Vec<Option<String>> = defaults.clone();
        {
            let cache = self.detected_bases.lock().unwrap();
            for (i, r) in list.iter().enumerate() {
                if bases[i].is_none()
                    && let Some((at, b)) = cache.get(&r.path)
                    && at.elapsed() < BASE_CACHE_TTL
                {
                    bases[i] = Some(b.clone());
                }
            }
        }
        let todo: Vec<usize> = (0..list.len()).filter(|&i| bases[i].is_none()).collect();
        let detect = |r: &RegisteredRepo| {
            meninx_core::Repo::open(&r.path)
                .and_then(|repo| meninx_core::detect_base(&repo, None))
                .map(|b| b.name)
                .unwrap_or_default()
        };
        let found: Vec<(usize, String)> = if todo.len() <= 1 {
            todo.iter().map(|&i| (i, detect(&list[i]))).collect()
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = todo
                    .iter()
                    .map(|&i| {
                        let r = &list[i];
                        (i, scope.spawn(move || detect(r)))
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|(i, h)| (i, h.join().unwrap_or_default()))
                    .collect()
            })
        };
        if !found.is_empty() {
            let now = std::time::Instant::now();
            let mut cache = self.detected_bases.lock().unwrap();
            cache.retain(|_, (at, _)| at.elapsed() < BASE_CACHE_TTL);
            for (i, b) in found {
                cache.insert(list[i].path.clone(), (now, b.clone()));
                bases[i] = Some(b);
            }
        }
        list.iter()
            .zip(defaults)
            .zip(bases.into_iter().zip(counts))
            .map(|((r, default_base), (base, count))| self.repo_info_with(r, default_base, base.unwrap_or_default(), count))
            .collect()
    }

    fn repo_info_with(
        &self,
        r: &RegisteredRepo,
        default_base: Option<String>,
        base: String,
        sessions: u32,
    ) -> RepoInfo {
        RepoInfo {
            id: r.id.to_string(),
            name: r.name.clone(),
            path: r.path.display().to_string(),
            base,
            sessions,
            base_branch: r.base_branch.clone(),
            base_rule: r.base_branch_rule.as_ref().map(|x| BaseRuleInfo {
                remote: x.remote.clone(),
                pattern: x.pattern.clone(),
                matches: x.matches.clone(),
            }),
            default_base,
        }
    }

    /// The registered repo `id` (cloned) and its opened git repository.
    fn repo_git(&self, id: &str) -> Result<(RegisteredRepo, meninx_core::Repo), ProtoError> {
        let rid = self.parse_repo(id)?;
        let r = self
            .repos
            .lock()
            .unwrap()
            .require(&rid)
            .map_err(|e| core_error(&e))?
            .clone();
        let repo = meninx_core::Repo::open(&r.path).map_err(|e| core_error(&e))?;
        Ok((r, repo))
    }

    fn parse_repo(&self, id: &str) -> Result<RepoId, ProtoError> {
        RepoId::parse(id).map_err(|e| core_error(&e))
    }

    /// Repository registry requests.
    fn handle_repos(&self, req: Request) -> Result<Response, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        match req {
            Request::RepoList => {
                let list: Vec<RegisteredRepo> = self.repos.lock().unwrap().list().to_vec();
                Ok(Response::Repos(self.repo_infos(&list)))
            }
            Request::RepoRegister { path, init } => {
                // Any folder the user picks (the folder picker is not limited). A git
                // repository's main checkout is registered; a plain folder only with `init`
                // (Desk: "초기화하고 추가" -> git init + first commit).
                let p = crate::jail::canonicalize(std::path::Path::new(path.trim())).map_err(|_| {
                    ProtoError::new("fs-not-found").arg("path", path.clone())
                })?;
                let (r, before) = {
                    let mut repos = self.repos.lock().unwrap();
                    let before: Vec<RepoId> = repos.list().iter().map(|r| r.id.clone()).collect();
                    (repos.register(&p, init).map_err(core)?, before)
                };
                // A new repository (the first one too) starts unchecked in every profile's
                // default repos.
                if !before.contains(&r.id) {
                    let pinned = self.configs.lock().unwrap().pin_default_repos(&before).map_err(core)?;
                    if pinned > 0 {
                        self.notify(Notify::ConfigurationsChanged);
                    }
                }
                self.audit(
                    "repo.register",
                    &format!("{} {}{}", r.id, r.path.display(), if init { " init" } else { "" }),
                );
                // A folder registered again (e.g. after `init`): detect its base afresh.
                self.detected_bases.lock().unwrap().remove(&r.path);
                self.refresh_integrations();
                self.notify(Notify::ReposChanged);
                Ok(Response::Repo(self.repo_info(&r)))
            }
            Request::RepoUnregister { id } => {
                let rid = self.parse_repo(&id)?;
                let sessions = self.sessions.lock().unwrap();
                let mut repos = self.repos.lock().unwrap();
                let name = repos.require(&rid).map_err(core)?.name.clone();
                let count = sessions.count_using_repo(&rid);
                if count > 0 {
                    return Err(core(meninx_core::Error::RepoInUse { name, count }));
                }
                repos.unregister(&rid).map_err(core)?;
                drop((repos, sessions));
                self.audit("repo.unregister", &id);
                self.notify(Notify::ReposChanged);
                Ok(Response::Unit)
            }
            Request::RepoSetBaseBranch { id, base } => {
                let rid = self.parse_repo(&id)?;
                let r = self
                    .repos
                    .lock()
                    .unwrap()
                    .set_base_branch(&rid, base.as_deref())
                    .map_err(core)?;
                self.audit("repo.set_base_branch", &format!("{id} {}", base.as_deref().unwrap_or("-")));
                self.notify(Notify::ReposChanged);
                Ok(Response::Repo(self.repo_info(&r)))
            }
            Request::RepoSetBaseRule { id, rule } => {
                let rid = self.parse_repo(&id)?;
                let rule = rule.map(|x| meninx_core::BaseBranchRule {
                    remote: x.remote,
                    pattern: x.pattern,
                    matches: x.matches,
                });
                // Validated against the remote's live branches (`git ls-remote`, up to 60 s)
                // outside the registry lock, then saved.
                if let Some(rule) = &rule {
                    let (_, repo) = self.repo_git(&id)?;
                    let (res, _) = meninx_core::base::resolve_rule(&repo, rule).map_err(core)?;
                    res.pick.ok_or_else(|| core(meninx_core::Error::BaseRuleNoMatch))?;
                }
                let r = self
                    .repos
                    .lock()
                    .unwrap()
                    .set_base_rule(&rid, rule.as_ref())
                    .map_err(core)?;
                self.audit(
                    "repo.set_base_rule",
                    &format!("{id} {}", rule.as_ref().map_or("-", |x| x.pattern.as_str())),
                );
                self.notify(Notify::ReposChanged);
                Ok(Response::Repo(self.repo_info(&r)))
            }
            Request::RepoPreviewBaseRule { id, rule } => {
                let (_, repo) = self.repo_git(&id)?;
                let rule = meninx_core::BaseBranchRule {
                    remote: rule.remote,
                    pattern: rule.pattern,
                    matches: rule.matches,
                };
                let (res, branches) = meninx_core::base::resolve_rule(&repo, &rule).map_err(core)?;
                Ok(Response::BaseRulePreview(BaseRulePreview {
                    matched: res.matched,
                    excluded: res.excluded,
                    pick: res.pick,
                    branches,
                }))
            }
            Request::RepoBranches { id } => {
                let (_, repo) = self.repo_git(&id)?;
                let (current, branches) = meninx_core::base::branch_refs(&repo).map_err(core)?;
                Ok(Response::Branches { current, branches })
            }
            Request::RepoOriginBranches { id } => {
                let (_, repo) = self.repo_git(&id)?;
                let branches = meninx_core::base::origin_branches(&repo).map_err(core)?;
                Ok(Response::Branches {
                    current: None,
                    branches,
                })
            }
            Request::SessionSetBase { id, repo, base } => {
                let s = self.resolve_session(&id)?;
                let rid = self.parse_repo(&repo)?;
                let r = self.repos.lock().unwrap().require(&rid).map_err(core)?.clone();
                let mut updated = s.clone();
                meninx_core::set_session_base(&mut updated, &r, base.as_deref()).map_err(core)?;
                self.sessions
                    .lock()
                    .unwrap()
                    .upsert(updated.clone())
                    .map_err(core)?;
                self.refresh_root(&updated);
                self.audit(
                    "session.set_base",
                    &format!("{id} {repo} {}", base.as_deref().unwrap_or("-")),
                );
                self.notify(Notify::SessionsChanged);
                Ok(Response::Session(self.info(&updated)))
            }
            Request::SessionAttachRepo { id, repo, base, background } => {
                let s = self.resolve_session(&id)?;
                let rid = self.parse_repo(&repo)?;
                let r = self.repos.lock().unwrap().require(&rid).map_err(core)?.clone();
                if background && s.parent.is_none() {
                    // Recorded as pending; the session's preparing job makes it (it picks up
                    // repos added while it runs).
                    let mut updated = s.clone();
                    if !meninx_core::attach_repo_pending(&mut updated, &r, base.as_deref())
                        .map_err(core)?
                    {
                        return Ok(Response::Session(self.info(&s)));
                    }
                    let pending = updated.pending.last().cloned();
                    let stored = {
                        let mut sessions = self.sessions.lock().unwrap();
                        sessions
                            .update(&s.id, |cur| {
                                if let Some(p) = &pending
                                    && cur.worktree(&p.repo).is_none()
                                    && !cur.pending.iter().any(|x| x.repo == p.repo)
                                {
                                    cur.pending.push(p.clone());
                                }
                            })
                            .map_err(core)?;
                        sessions.get(&s.id).cloned()
                    };
                    let updated = stored.unwrap_or(updated);
                    let _ = meninx_core::write_pending_marker(&updated);
                    self.refresh_root(&updated);
                    self.audit(
                        "session.attach_repo",
                        &format!("{id} {repo} background"),
                    );
                    self.notify(Notify::SessionsChanged);
                    self.spawn_prepare(&updated.id);
                    return Ok(Response::Session(self.info(&updated)));
                }
                Self::not_preparing(&s)?;
                let mut updated = s.clone();
                if let Some(pid) = &s.parent {
                    // A child: only its parent's repos, branched from the parent's.
                    let parent = self.resolve_session(pid.as_str())?;
                    let repos = self.repos.lock().unwrap().clone();
                    meninx_core::family::attach_child_repo(&mut updated, &parent, &repos, &rid)
                        .map_err(core)?;
                } else {
                    let plan =
                        meninx_core::attach_repo(&mut updated, &r, base.as_deref()).map_err(core)?;
                    let _ = self.repos.lock().unwrap().record_plan(
                        &rid,
                        plan.rule_resolved.as_deref(),
                        plan.fixed_upgrade.as_deref(),
                    );
                }
                self.sessions
                    .lock()
                    .unwrap()
                    .upsert(updated.clone())
                    .map_err(core)?;
                self.refresh_root(&updated);
                self.sync_shared_children(&updated);
                self.audit("session.attach_repo", &format!("{id} {repo}"));
                self.notify(Notify::SessionsChanged);
                self.notify(Notify::ReposChanged);
                Ok(Response::Session(self.info(&updated)))
            }
            Request::SessionAddTargets { id, originals, work_paths } => {
                let s = self.resolve_session(&id)?;
                self.session_add_targets(&s, &originals, &work_paths).map(Response::Session)
            }
            Request::SessionDetachRepo { id, repo } => {
                let s = self.resolve_session(&id)?;
                Self::not_preparing(&s)?;
                let rid = self.parse_repo(&repo)?;
                let r = self.repos.lock().unwrap().get(&rid).cloned();
                if s.shared {
                    return Err(core(meninx_core::Error::SharedChildRepos));
                }
                let used = {
                    let sessions = self.sessions.lock().unwrap();
                    meninx_core::family::children_using(sessions.list(), &s.id, &rid)
                };
                if used > 0 {
                    return Err(core(meninx_core::Error::RepoUsedByChildren {
                        name: r.as_ref().map_or_else(|| repo.clone(), |r| r.name.clone()),
                        count: used,
                    }));
                }
                self.watchers.remove_key(&crate::watch::key(&id, &repo));
                let mut updated = s.clone();
                meninx_core::detach_repo(&self.paths, &mut updated, &rid, r.as_ref()).map_err(core)?;
                self.sessions
                    .lock()
                    .unwrap()
                    .upsert(updated.clone())
                    .map_err(core)?;
                self.refresh_root(&updated);
                self.sync_shared_children(&updated);
                self.audit("session.detach_repo", &format!("{id} {repo}"));
                self.notify(Notify::SessionsChanged);
                self.notify(Notify::ReposChanged);
                Ok(Response::Session(self.info(&updated)))
            }
            other => self.handle_files(other),
        }
    }

    /// Regenerate a workspace session's root files (guidance, skills) after its repos changed,
    /// so a restarted agent sees them; the running agent keeps what it read at start.
    fn refresh_root(&self, s: &Session) {
        if s.is_workspace() && let Err(e) = self.launch_spec(s) {
            tracing::warn!("session {}: regenerating its files failed: {e:?}", s.id);
        }
    }

    /// `session.add_targets`: original repositories and folders, added to a workspace session
    /// (one already there is skipped). Its guidance is rewritten for the next start.
    pub(crate) fn session_add_targets(
        &self,
        s: &Session,
        originals: &[String],
        work_paths: &[meninx_proto::WorkPath],
    ) -> Result<SessionInfo, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        if s.shared {
            return Err(core(meninx_core::Error::SharedChildRepos));
        }
        let paths = work_paths.iter().map(core_work_path).collect::<Result<Vec<_>, _>>()?;
        let ids = originals.iter().map(|r| self.parse_repo(r)).collect::<Result<Vec<_>, _>>()?;
        let mut updated = s.clone();
        {
            let repos = self.repos.lock().unwrap();
            for id in &ids {
                if updated.worktree(id).is_some_and(|w| w.original) {
                    continue;
                }
                let r = repos.require(id).map_err(core)?;
                meninx_core::attach_original(&mut updated, r).map_err(core)?;
            }
        }
        for w in paths {
            meninx_core::add_work_path(&mut updated, w).map_err(core)?;
        }
        if updated == *s {
            return Ok(self.info(s));
        }
        // Only what was added goes in: the stored session may have changed meanwhile.
        let (added_wt, added_paths): (Vec<_>, Vec<_>) = (
            updated.worktrees.iter().filter(|w| s.worktree(&w.repo).is_none()).cloned().collect(),
            updated.work_paths.iter().filter(|w| !s.work_paths.contains(w)).cloned().collect(),
        );
        let stored = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions
                .update(&s.id, |cur| {
                    for w in &added_wt {
                        if cur.worktree(&w.repo).is_none() {
                            cur.worktrees.push(w.clone());
                        }
                    }
                    for p in &added_paths {
                        if !cur.work_paths.contains(p) {
                            cur.work_paths.push(p.clone());
                        }
                    }
                })
                .map_err(core)?;
            sessions.get(&s.id).cloned().unwrap_or(updated)
        };
        for r in stored.remotes() {
            let _ = meninx_core::ssh_recent::record(&self.paths, r.host);
        }
        self.refresh_root(&stored);
        self.sync_shared_children(&stored);
        self.audit(
            "session.add_targets",
            &format!(
                "{} originals={} paths={}",
                s.id,
                added_wt.iter().map(|w| w.repo.as_str()).collect::<Vec<_>>().join(","),
                added_paths.len()
            ),
        );
        self.notify(Notify::SessionsChanged);
        Ok(self.info(&stored))
    }

    /// Shared children work in their parent's folder and targets: keep their lists the
    /// parent's.
    fn sync_shared_children(&self, parent: &Session) {
        let mut sessions = self.sessions.lock().unwrap();
        let ids: Vec<SessionId> = meninx_core::family::children(sessions.list(), &parent.id)
            .iter()
            .filter(|c| c.shared)
            .map(|c| c.id.clone())
            .collect();
        for id in ids {
            let _ = sessions.update(&id, |c| {
                c.worktrees = parent.worktrees.clone();
                c.work_paths = parent.work_paths.clone();
                c.bases = parent.bases.clone();
            });
        }
    }

    /// `session.create_child` (`docs/session-family.md`): the parent's agent unless `agent`
    /// names another, shared or own worktrees branched from the parent's.
    #[allow(clippy::too_many_arguments)]
    pub fn session_create_child(
        &self,
        parent: &str,
        shared: bool,
        repos: &[String],
        title: &str,
        agent: Option<ChildAgent>,
        start: bool,
        size: (u16, u16),
    ) -> Result<Response, ProtoError> {
        let agent = agent.map(|a| SessionTarget {
            provider: a.provider,
            account: a.account,
            configuration: a.configuration,
        });
        self.create_child(parent, shared, repos, title, agent, start.then_some(None), size)
            .map(|(r, _)| r)
    }

    /// [`Self::session_create_child`]; `start`: `Some(first prompt)` starts the child (the
    /// prompt, when there is one, on its command line if its provider takes it there). The
    /// `bool`: the prompt went on the command line (else the caller queues it). `agent`: `None`
    /// = the parent's.
    #[allow(clippy::too_many_arguments)]
    fn create_child(
        &self,
        parent: &str,
        shared: bool,
        repos: &[String],
        title: &str,
        agent: Option<SessionTarget>,
        start: Option<Option<&str>>,
        (cols, rows): (u16, u16),
    ) -> Result<(Response, bool), ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        let ps = self.resolve_session(parent)?;
        Self::not_preparing(&ps)?;
        let target = agent.unwrap_or_else(|| ps.target());
        let p = self.check_target(&target)?;
        let repo_ids = repos
            .iter()
            .map(|r| self.parse_repo(r))
            .collect::<Result<Vec<_>, _>>()?;
        let snapshot = self.repos.lock().unwrap().clone();
        let all = self.sessions.lock().unwrap().list().to_vec();
        let req = meninx_core::family::NewChild {
            target,
            title: title.to_owned(),
            shared,
            repos: repo_ids,
        };
        let (session, failures) =
            meninx_core::family::create_child(&self.paths, &snapshot, &all, &ps, &req, |_| {
                p.program_path(&self.launch_env).map(drop)
            })
            .map_err(core)?;
        self.sessions
            .lock()
            .unwrap()
            .upsert(session.clone())
            .map_err(core)?;
        self.host_sized(
            session.id.as_str(),
            if cols == 0 { DEFAULT_COLS } else { cols },
            if rows == 0 { DEFAULT_ROWS } else { rows },
        );
        self.audit(
            "session.create_child",
            &format!(
                "{} parent={} agent={} shared={shared} repos={}",
                session.id,
                ps.id,
                session.provider,
                session
                    .worktrees
                    .iter()
                    .map(|w| w.repo.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        );
        self.notify(Notify::SessionsChanged);
        self.notify(Notify::ReposChanged);
        let prompt_in_args = match start {
            Some(prompt) => self.start_with(&session, prompt)?,
            None => {
                self.refresh_root(&session);
                false
            }
        };
        // The parent's guidance lists its children.
        self.refresh_root(&ps);
        let r = Response::SessionCreated {
            base_changes: Vec::new(),
            session: self.info(&session),
            failures: failures
                .iter()
                .map(|f| RepoFailureInfo {
                    repo: f.repo.to_string(),
                    name: f.name.clone(),
                    error: core_error(&f.error),
                })
                .collect(),
        };
        Ok((r, prompt_in_args))
    }

    /// `session.group` (`docs/session-family.md`): put `ids` under a new parent session made
    /// from `req` exactly as `session.create` makes one (any 작업 방식); the sessions only get
    /// it as their parent (`family::adopt`). An empty title: the sessions' titles joined.
    /// `first_prompt`: the bridge's first task for it (as [`Self::create_child`]); the `bool`:
    /// it went on its command line.
    fn group_sessions(
        &self,
        ids: &[String],
        mut req: NewSession,
        first_prompt: Option<&str>,
    ) -> Result<(Response, bool), ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        let mut member_ids = Vec::new();
        for id in ids {
            let s = self.resolve_session(id)?;
            Self::not_preparing(&s)?;
            member_ids.push(s.id);
        }
        // Checked before anything is made.
        let (old_parent, titles) = {
            let sessions = self.sessions.lock().unwrap();
            let plan = meninx_core::family::check_group(sessions.list(), &member_ids).map_err(core)?;
            (
                plan.parent.cloned(),
                plan.members.iter().map(|m| m.title.as_str()).collect::<Vec<_>>().join(" + "),
            )
        };
        if req.title.trim().is_empty() {
            req.title = titles;
        }
        let start = std::mem::replace(&mut req.start, false);
        let Response::SessionCreated { failures, base_changes, session } = self.session_create(req)? else {
            return Err(ProtoError::new("bad-message").arg("detail", "expected a session"));
        };
        let pid = self.resolve_session(&session.id)?.id;
        let parent = {
            let mut sessions = self.sessions.lock().unwrap();
            // The family as it is now (the new parent exists; a member may have changed).
            let all = sessions.list().to_vec();
            let plan = meninx_core::family::check_group(&all, &member_ids).map_err(core)?;
            let members = meninx_core::family::adopt(&plan, &pid);
            if let Some(op) = &old_parent {
                sessions.update(&pid, |s| s.parent = Some(op.id.clone())).map_err(core)?;
            }
            for m in &members {
                let p = pid.clone();
                sessions.update(&m.id, |s| s.parent = Some(p)).map_err(core)?;
            }
            sessions.get(&pid).cloned()
        }
        .ok_or_else(|| core(meninx_core::Error::SessionNotFound(pid.to_string())))?;
        for m in &member_ids {
            self.branch_badges.mark(m.as_str());
        }
        self.audit(
            "session.group",
            &format!(
                "{} parent={} mode={:?} members={}",
                parent.id,
                parent.parent.as_ref().map_or("-", |p| p.as_str()),
                parent.mode,
                member_ids.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(","),
            ),
        );
        self.notify(Notify::SessionsChanged);
        let prompt_in_args = if start {
            self.start_with(&parent, first_prompt)?
        } else {
            self.refresh_root(&parent);
            false
        };
        // Every member's guidance names its new parent; the old parent lists other children.
        let now = self.sessions.lock().unwrap().list().to_vec();
        for m in now.iter().filter(|s| member_ids.contains(&s.id)) {
            self.refresh_root(m);
        }
        if let Some(op) = old_parent.and_then(|op| now.iter().find(|s| s.id == op.id).cloned()) {
            self.refresh_root(&op);
        }
        let r = Response::SessionCreated {
            base_changes,
            session: self.info(&parent),
            failures,
        };
        Ok((r, prompt_in_args))
    }

    /// A child and its parent (`bad-request` for a session without a parent).
    fn child_and_parent(&self, id: &str) -> Result<(Session, Session), ProtoError> {
        let c = self.resolve_session(id)?;
        let pid = c
            .parent
            .clone()
            .ok_or_else(|| ProtoError::new("bad-request").arg("detail", "not a child session"))?;
        let p = self.resolve_session(pid.as_str())?;
        Ok((c, p))
    }

    /// Merge `(repo, worktree, branch)` triples; the worktrees are `notify_session`'s.
    fn merges(
        &self,
        pairs: Vec<(RepoId, PathBuf, String)>,
        squash: bool,
        message: &str,
        notify_session: &str,
    ) -> Vec<meninx_proto::RepoMerge> {
        use meninx_core::family::MergeOutcome;
        use meninx_proto::MergeResult;
        let repos = self.repos.lock().unwrap().clone();
        pairs
            .into_iter()
            .map(|(rid, dir, branch)| {
                let result = match meninx_core::family::merge_branch(&dir, &branch, squash, message) {
                    MergeOutcome::Merged => MergeResult::Merged,
                    MergeOutcome::UpToDate => MergeResult::UpToDate,
                    MergeOutcome::Conflicts(files) => {
                        self.signal_push(
                            notify_session,
                            meninx_core::signal::Event::MergeConflicts,
                            format!("{} ({message}): {}", dir.display(), files.join(", ")),
                        );
                        MergeResult::Conflicts { files }
                    }
                    MergeOutcome::Failed(error) => MergeResult::Failed { error },
                };
                self.notify(Notify::GitChanged {
                    session: notify_session.to_owned(),
                    repo: rid.to_string(),
                });
                meninx_proto::RepoMerge {
                    repo: rid.to_string(),
                    name: repos
                        .get(&rid)
                        .map_or_else(|| rid.to_string(), |r| r.name.clone()),
                    result,
                }
            })
            .collect()
    }

    /// `session.merge_child`: each of the child's branches into the parent's worktree of that
    /// repo (a shared child has nothing to merge).
    pub fn merge_child(&self, id: &str, squash: bool) -> Result<Vec<meninx_proto::RepoMerge>, ProtoError> {
        let (c, p) = self.child_and_parent(id)?;
        if c.shared {
            return Ok(Vec::new());
        }
        let pairs = c
            .worktrees
            .iter()
            .filter_map(|w| {
                p.worktree(&w.repo)
                    .map(|pw| (w.repo.clone(), pw.path.clone(), w.branch.clone()))
            })
            .collect();
        let message = format!("Merge child session \"{}\"", c.title);
        let r = self.merges(pairs, squash, &message, p.id.as_str());
        self.audit("session.merge_child", &format!("{} into {} squash={squash}", c.id, p.id));
        Ok(r)
    }

    /// `session.sync_parent`: the parent's branches into the child's worktrees.
    pub fn sync_parent(&self, id: &str) -> Result<Vec<meninx_proto::RepoMerge>, ProtoError> {
        let (c, p) = self.child_and_parent(id)?;
        if c.shared {
            return Ok(Vec::new());
        }
        let pairs = c
            .worktrees
            .iter()
            .filter_map(|w| {
                p.worktree(&w.repo)
                    .map(|pw| (w.repo.clone(), w.path.clone(), pw.branch.clone()))
            })
            .collect();
        let message = format!("Sync from parent session \"{}\"", p.title);
        let r = self.merges(pairs, false, &message, c.id.as_str());
        self.audit("session.sync_parent", &format!("{} from {}", c.id, p.id));
        Ok(r)
    }

    /// Detection of a provider (cached; `refresh` re-runs `--version`).
    fn detection(&self, p: &dyn AgentProvider, refresh: bool) -> Detection {
        if !refresh && let Some(d) = self.detections.lock().unwrap().get(p.id()) {
            return d.clone();
        }
        let d = p.detect(&self.launch_env);
        self.detections
            .lock()
            .unwrap()
            .insert(p.id().to_owned(), d.clone());
        d
    }

    fn provider_infos(&self, refresh: bool) -> Vec<ProviderInfo> {
        self.providers
            .list()
            .iter()
            .map(|p| {
                let d = self.detection(p.as_ref(), refresh);
                let c = p.capabilities();
                ProviderInfo {
                    id: p.id().to_owned(),
                    name: p.display_name().to_owned(),
                    glyph: p.glyph().to_owned(),
                    color: p.color(),
                    detection: ProviderDetection {
                        path: d.path.as_ref().map(|p| p.display().to_string()),
                        version: d.version.clone(),
                        min_version: d.min_version.clone(),
                        usable: d.usable(),
                        error: d.error.clone(),
                    },
                    caps: ProviderCaps {
                        accounts: c.accounts,
                        login: c.login,
                        skills: support(c.skills),
                        mcp: support(c.mcp),
                        instructions: support(c.instructions),
                        hooks: support(c.hooks),
                        resume: c.resume,
                        session_name: c.session_name,
                        integration: c.integration,
                        original_repo: ModeCaps {
                            skills: support(c.original_repo.skills),
                            mcp: support(c.original_repo.mcp),
                            instructions: support(c.original_repo.instructions),
                        },
                    },
                    answers: self.answers_of(p.as_ref()),
                }
            })
            .collect()
    }

    fn account_info(a: &meninx_core::Account) -> AccountInfo {
        AccountInfo {
            provider: a.provider.clone(),
            slug: a.slug.clone(),
            name: a.name.clone(),
            created_at: a.created_at,
        }
    }

    fn provider(&self, id: &str) -> Result<&dyn AgentProvider, ProtoError> {
        self.providers.require(id).map_err(|e| core_error(&e))
    }

    /// Account-related requests.
    fn handle_accounts(&self, req: Request) -> Result<Response, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        match req {
            Request::ProviderList { refresh } => {
                Ok(Response::Providers(self.provider_infos(refresh)))
            }
            Request::AccountList => Ok(Response::Accounts(
                self.accounts
                    .lock()
                    .unwrap()
                    .list()
                    .iter()
                    .map(Self::account_info)
                    .collect(),
            )),
            Request::AccountCreate { provider, name } => {
                let p = self.provider(&provider)?;
                if !p.capabilities().accounts {
                    return Err(core(meninx_core::Error::ProviderNoLogin(provider)));
                }
                let a = Self::account_info(
                    self.accounts
                        .lock()
                        .unwrap()
                        .create(&provider, &name)
                        .map_err(core)?,
                );
                self.audit("account.create", &format!("{}/{}", a.provider, a.slug));
                self.notify(Notify::AccountsChanged);
                Ok(Response::Account(a))
            }
            Request::AccountRename {
                provider,
                slug,
                name,
            } => {
                let a = Self::account_info(
                    self.accounts
                        .lock()
                        .unwrap()
                        .rename(&provider, &slug, &name)
                        .map_err(core)?,
                );
                self.audit("account.rename", &format!("{provider}/{slug}"));
                self.notify(Notify::AccountsChanged);
                Ok(Response::Account(a))
            }
            Request::AccountDelete {
                provider,
                slug,
                remove_files,
            } => {
                let sessions = self.sessions.lock().unwrap();
                let mut accounts = self.accounts.lock().unwrap();
                let name = accounts
                    .require(&provider, &slug)
                    .map_err(core)?
                    .name
                    .clone();
                let count = sessions.count_using_account(&provider, &slug);
                if count > 0 {
                    return Err(core(meninx_core::Error::AccountInUse { name, count }));
                }
                accounts
                    .delete(&provider, &slug, remove_files)
                    .map_err(core)?;
                drop((accounts, sessions));
                self.audit(
                    "account.delete",
                    &format!("{provider}/{slug} remove_files={remove_files}"),
                );
                self.notify(Notify::AccountsChanged);
                Ok(Response::Unit)
            }
            Request::AccountIntegration {
                provider,
                slug,
                action,
            } => {
                use meninx_agents::IntegrationStatus as S;
                use meninx_proto::{IntegrationAction as A, IntegrationInfo, IntegrationState as I};
                let p = self.provider(&provider)?;
                let acct = self.account_or_default(&provider, slug.as_deref())?;
                let targets = self.integration_targets();
                if action != A::Status && p.integration_hooks() && targets.program.is_none() {
                    return Err(ProtoError::new("bad-request")
                        .arg("detail", "the integration needs the Meninx daemon"));
                }
                let what = format!("{provider}/{}", slug.as_deref().unwrap_or(DEFAULT_LOGIN));
                let mut approve_with = None;
                match action {
                    A::Status => {}
                    A::Install => {
                        approve_with = p.integration_install(acct.as_ref(), &targets).map_err(core)?.approve_with;
                        self.audit("account.integration_install", &what);
                    }
                    A::Uninstall => {
                        p.integration_uninstall(acct.as_ref()).map_err(core)?;
                        self.audit("account.integration_uninstall", &what);
                    }
                }
                let state = match p.integration_status(acct.as_ref(), &targets) {
                    S::NotNeeded => I::NotNeeded,
                    S::Missing => I::Missing,
                    S::Installed => I::Installed,
                    S::Outdated => I::Outdated,
                };
                if action != A::Status {
                    // Sessions of the account show whether their writes are guarded.
                    self.notify(Notify::SessionsChanged);
                }
                Ok(Response::Integration(IntegrationInfo { state, approve_with }))
            }
            Request::AccountStatus { provider, slug } => {
                let p = self.provider(&provider)?;
                let acct = self.account_or_default(&provider, slug.as_deref())?;
                let st = match p.account_status(acct.as_ref(), &self.launch_env) {
                    meninx_agents::AccountStatus::LoggedIn => AccountState::LoggedIn,
                    meninx_agents::AccountStatus::LoggedOut => AccountState::LoggedOut,
                    meninx_agents::AccountStatus::Unknown => AccountState::Unknown,
                };
                Ok(Response::AccountState(st))
            }
            Request::AccountUsage { provider, slug, refresh } => {
                Ok(Response::Usage(self.account_usage(&provider, slug, refresh)?))
            }
            Request::AccountLogin {
                provider,
                slug,
                cols,
                rows,
            } => self
                .account_login(&provider, slug.as_deref(), cols, rows)
                .map(Response::Session),
            Request::ConfigurationList => {
                let list: Vec<ConfigurationInfo> = {
                    let store = self.configs.lock().unwrap();
                    store.list().iter().map(|c| configuration_info(&store, c)).collect()
                };
                Ok(Response::Configurations(
                    list.into_iter().map(|c| self.with_bot_session(c)).collect(),
                ))
            }
            Request::ConfigurationCommon => {
                let c = {
                    let store = self.configs.lock().unwrap();
                    configuration_info(&store, store.common())
                };
                Ok(Response::Configuration(c))
            }
            Request::SshSecretList => self.ssh_secret_list().map(Response::SshSecrets),
            Request::SshSecretValues => self.ssh_secret_values().map(Response::SshSecretValues),
            Request::SshSecretSet { who, prompt, value } => {
                self.ssh_secret_set(&who, &prompt, &value).map(Response::SshSecrets)
            }
            Request::SshSecretKeep { who, prompt, value } => {
                crate::remote::askpass::ssh_keep(&who, &prompt, &value);
                self.audit("ssh_secret.keep", &meninx_proto::askpass::ssh_account(&who));
                Ok(Response::Unit)
            }
            Request::SshSecretDelete { who, prompt } => {
                self.ssh_secret_delete(&who, prompt.as_deref()).map(Response::SshSecrets)
            }
            Request::ConfigurationCreate { name, bot } => {
                let settings = bot.then(|| self.default_bot_settings());
                let c = {
                    let mut store = self.configs.lock().unwrap();
                    let slug = store.create_kind(&name, settings).map_err(core)?.slug.clone();
                    self.configuration_of(&store, &slug)?
                };
                self.audit("configuration.create", &format!("{} bot={bot}", c.slug));
                self.notify(Notify::ConfigurationsChanged);
                Ok(Response::Configuration(self.with_bot_session(c)))
            }
            Request::ConfigurationUpdate(info) => {
                let c = {
                    let mut store = self.configs.lock().unwrap();
                    let slug = store
                        .update(configuration_from_info(info))
                        .map_err(core)?
                        .slug
                        .clone();
                    self.configuration_of(&store, &slug)?
                };
                self.audit("configuration.update", &c.slug);
                self.configuration_changed(&c.slug);
                Ok(Response::Configuration(self.with_bot_session(c)))
            }
            Request::SkillRead {
                configuration,
                name,
            } => Ok(Response::SkillText(
                self.configs
                    .lock()
                    .unwrap()
                    .skill_read(&configuration, &name)
                    .map_err(core)?,
            )),
            req @ (Request::RendererInstall { .. }
            | Request::RendererUpdate { .. }
            | Request::RendererRemove { .. }
            | Request::RendererEnable { .. }) => self.handle_renderers(req),
            r @ (Request::SkillCreate { .. }
            | Request::SkillImport { .. }
            | Request::SkillWrite { .. }
            | Request::SkillDelete { .. }
            | Request::SkillEnable { .. }) => {
                let mut store = self.configs.lock().unwrap();
                let (what, slug, name) = match r {
                    Request::SkillCreate {
                        configuration,
                        name,
                        description,
                    } => {
                        let n = store
                            .skill_create(&configuration, &name, &description)
                            .map_err(core)?;
                        ("skill.create", configuration, n)
                    }
                    Request::SkillImport {
                        configuration,
                        path,
                    } => {
                        let n = store
                            .skill_import(&configuration, std::path::Path::new(&path))
                            .map_err(core)?;
                        ("skill.import", configuration, n)
                    }
                    Request::SkillWrite {
                        configuration,
                        name,
                        text,
                    } => {
                        store
                            .skill_write(&configuration, &name, &text)
                            .map_err(core)?;
                        ("skill.write", configuration, name)
                    }
                    Request::SkillDelete {
                        configuration,
                        name,
                    } => {
                        store.skill_delete(&configuration, &name).map_err(core)?;
                        ("skill.delete", configuration, name)
                    }
                    Request::SkillEnable {
                        configuration,
                        name,
                        enabled,
                    } => {
                        store
                            .skill_set_enabled(&configuration, &name, enabled)
                            .map_err(core)?;
                        ("skill.enable", configuration, name)
                    }
                    _ => unreachable!("matched above"),
                };
                let c = self.configuration_of(&store, &slug)?;
                drop(store);
                self.audit(what, &format!("{slug}/{name}"));
                self.configuration_changed(&slug);
                Ok(Response::Configuration(c))
            }
            Request::ConfigurationHistory { slug, limit } => self
                .configuration_history(&slug, limit)
                .map(Response::ConfigurationHistory),
            Request::ConfigurationRestore { slug, id } => self
                .configuration_restore(&slug, &id)
                .map(Response::Configuration),
            Request::SecretList { slug } => self.secret_names(&slug).map(Response::SecretNames),
            Request::SecretSet { slug, name, value } => self
                .secret_request(&slug, meninx_core::secrets::SecretChange::Set { name, value })
                .map(Response::SecretNames),
            Request::SecretImport { slug, file, keys } => self
                .secret_request(
                    &slug,
                    meninx_core::secrets::SecretChange::Import {
                        file: file.trim().into(),
                        keys,
                    },
                )
                .map(Response::SecretNames),
            Request::SecretDelete { slug, name } => self
                .secret_request(&slug, meninx_core::secrets::SecretChange::Delete { name })
                .map(Response::SecretNames),
            Request::ConfigurationDelete { slug } => {
                // A bot profile takes its bot session with it (`docs/bots.md`); its workers
                // stay (ordinary sessions of other profiles).
                let is_bot = self.configs.lock().unwrap().require(&slug).map_err(core)?.bot.is_some();
                if is_bot && let Some(b) = self.bot_session_of(&slug) {
                    self.handle_blocking(Request::SessionDelete {
                        id: b.id.to_string(),
                        remove_worktree: true,
                        delete_branch: true,
                    })?;
                }
                let sessions = self.sessions.lock().unwrap();
                let mut configs = self.configs.lock().unwrap();
                let name = configs.require(&slug).map_err(core)?.name.clone();
                let count = sessions.count_using_configuration(&slug);
                if count > 0 {
                    return Err(core(meninx_core::Error::ConfigurationInUse { name, count }));
                }
                configs.delete(&slug).map_err(core)?;
                drop((configs, sessions));
                self.audit("configuration.delete", &slug);
                self.notify(Notify::ConfigurationsChanged);
                Ok(Response::Unit)
            }
            other => self.handle_repos(other),
        }
    }

    /// Configuration `slug` as the protocol shows it (with its skills).
    fn configuration_of(
        &self,
        store: &meninx_core::ConfigurationStore,
        slug: &str,
    ) -> Result<ConfigurationInfo, ProtoError> {
        let c = store.require(slug).map_err(|e| core_error(&e))?;
        Ok(configuration_info(store, c))
    }

    /// The bot session of the bot profile `slug` (`docs/bots.md`), if it was started.
    fn bot_session_of(&self, slug: &str) -> Option<Session> {
        self.sessions
            .lock()
            .unwrap()
            .list()
            .iter()
            .find(|s| s.is_bot() && s.configuration == slug)
            .cloned()
    }

    /// `c` with its bot session and its renderers filled in (takes the session store's lock:
    /// call it without the configuration store's).
    fn with_bot_session(&self, mut c: ConfigurationInfo) -> ConfigurationInfo {
        if let Some(b) = c.bot.as_mut() {
            b.session = self.bot_session_of(&c.slug).map(|s| s.id.to_string());
            let hook = meninx_core::BotHook { command: std::mem::take(&mut b.hook.command), tick: b.hook.tick };
            *b.hook = self.hook_info(&c.slug, &hook);
        }
        c.renderers = self.renderer_infos(&c.slug);
        c
    }

    /// The renderers of profile `slug` as the profile page shows them, with the tools the user
    /// blocked (`docs/canvas.md` "Renderer tools").
    fn renderer_infos(&self, slug: &str) -> Vec<meninx_proto::RendererInfo> {
        use meninx_core::renderer;
        let policy = meninx_core::widget::Policy::load(&self.paths);
        let on = self.profile_renderers(slug);
        let records = renderer::installed(&self.paths);
        let blocked = |id: &str| policy.blocked(&renderer::policy_key(slug, id));
        let mut out: Vec<meninx_proto::RendererInfo> = renderer::list(&renderer::store_dir(&self.paths))
            .into_iter()
            .map(|r| renderer_install::renderer_info(r, &records, &on, blocked))
            .collect();
        // Turned on, but no longer installed.
        for id in on.iter().filter(|id| !out.iter().any(|i| &i.id == *id)).cloned().collect::<Vec<_>>() {
            let gone = Err((id.clone(), format!("renderer `{id}` is not installed")));
            out.push(renderer_install::renderer_info(gone, &records, &on, blocked));
        }
        out
    }

    /// The settings of a new bot profile: the first usable agent (else the first one) with
    /// its CLI's own login, asking before writes (the face comes from the name).
    fn default_bot_settings(&self) -> meninx_core::BotSettings {
        let providers = self.providers.list();
        let provider = providers
            .iter()
            .find(|p| self.detection(p.as_ref(), false).usable())
            .or_else(|| providers.first())
            .map(|p| p.id().to_owned())
            .unwrap_or_default();
        meninx_core::BotSettings {
            provider,
            ..Default::default()
        }
    }

    /// The bot settings of `s`'s profile (`None`: not a bot profile).
    fn bot_settings(&self, s: &Session) -> Option<meninx_core::BotSettings> {
        self.configs
            .lock()
            .unwrap()
            .get(&s.configuration)
            .and_then(|c| c.bot.clone())
    }

    /// `bot.start` (`docs/bots.md`): the bot of the bot profile `slug`. Its session is created
    /// the first time (named after the profile); afterwards it is started again (when not
    /// running) with the profile's current agent and account: a changed agent or account starts
    /// a new conversation.
    fn bot_start(&self, slug: &str, (cols, rows): (u16, u16)) -> Result<Response, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        let (name, settings) = {
            let store = self.configs.lock().unwrap();
            let c = store.require(slug).map_err(core)?;
            let b = c.bot.clone().ok_or_else(|| {
                ProtoError::new("bad-request").arg("method", "bot.start (not a bot profile)")
            })?;
            (c.name.clone(), b)
        };
        let target = SessionTarget {
            provider: settings.provider.clone(),
            account: settings.account.clone(),
            configuration: slug.to_owned(),
        };
        let p = self.check_target(&target)?;
        if let Some(mut s) = self.bot_session_of(slug) {
            if !self.existing_host(s.id.as_str()).is_some_and(|h| h.is_running()) {
                if s.provider != target.provider || s.account != target.account {
                    s.provider = target.provider.clone();
                    s.account = target.account.clone();
                    s.conversation = None;
                }
                s.title = name;
                self.sessions.lock().unwrap().upsert(s.clone()).map_err(core)?;
                self.start(&s)?;
                self.audit("bot.start", &format!("{slug} {}", s.id));
                self.notify(Notify::SessionsChanged);
                self.notify(Notify::ConfigurationsChanged);
            }
            return Ok(Response::SessionCreated {
                base_changes: Vec::new(),
                session: self.info(&s),
                failures: Vec::new(),
            });
        }
        let req = meninx_core::NewBot {
            target,
            title: name,
            provider_name: p.display_name().to_owned(),
        };
        let session = meninx_core::create_bot(&self.paths, &req, |_| {
            p.program_path(&self.launch_env).map(drop)
        })
        .map_err(core)?;
        self.sessions
            .lock()
            .unwrap()
            .upsert(session.clone())
            .map_err(core)?;
        self.host_sized(
            session.id.as_str(),
            if cols == 0 { DEFAULT_COLS } else { cols },
            if rows == 0 { DEFAULT_ROWS } else { rows },
        );
        self.audit(
            "bot.start",
            &format!(
                "{slug} {} {} provider={} account={} (new)",
                session.id,
                session.root.display(),
                session.provider,
                session.account.as_deref().unwrap_or("-"),
            ),
        );
        self.notify(Notify::SessionsChanged);
        self.notify(Notify::ConfigurationsChanged);
        self.start(&session)?;
        Ok(Response::SessionCreated {
            base_changes: Vec::new(),
            session: self.info(&session),
            failures: Vec::new(),
        })
    }

    /// Bots whose profile says so start with the server (`BotSettings::autostart`), resuming
    /// their conversation; a failure is logged.
    fn autostart_bots(&self) {
        let slugs: Vec<String> = self
            .configs
            .lock()
            .unwrap()
            .list()
            .iter()
            .filter(|c| c.bot.as_ref().is_some_and(|b| b.autostart))
            .map(|c| c.slug.clone())
            .collect();
        for slug in slugs {
            if let Err(e) = self.bot_start(&slug, (0, 0)) {
                tracing::warn!("bot {slug} did not start: {e}");
            }
        }
    }

    /// Configuration `slug` changed: workspace sessions using it get their root files (skills,
    /// guidance) regenerated now (a running agent sees them on its next start), and clients
    /// reload the list. A bot session takes the profile's new name.
    fn configuration_changed(&self, slug: &str) {
        // The common profile is under every profile: every session with one gets it.
        let common = slug == meninx_core::COMMON_CONFIGURATION;
        let name = self.configs.lock().unwrap().get(slug).map(|c| c.name.clone());
        if let (Some(b), Some(name)) = (self.bot_session_of(slug), name)
            && b.title != name
        {
            let _ = self.sessions.lock().unwrap().set_title(&b.id, name);
            self.notify(Notify::SessionsChanged);
        }
        let users: Vec<Session> = self
            .sessions
            .lock()
            .unwrap()
            .list()
            .iter()
            .filter(|s| s.configuration == slug || (common && !s.configuration.is_empty()))
            .cloned()
            .collect();
        for s in &users {
            self.refresh_root(s);
        }
        self.notify(Notify::ConfigurationsChanged);
    }

    /// `account.usage`: the kept answer while it is fresh (a minute; a refresh at most every
    /// few seconds), else asks the provider.
    fn account_usage(
        &self,
        provider: &str,
        slug: Option<String>,
        refresh: bool,
    ) -> Result<Option<meninx_proto::UsageInfo>, ProtoError> {
        use std::time::Instant;
        const FRESH: Duration = Duration::from_secs(60);
        const MIN_REFRESH: Duration = Duration::from_secs(5);
        let p = self.provider(provider)?;
        let acct = self.account_or_default(provider, slug.as_deref())?;
        let key = (provider.to_owned(), slug);
        if let Some((at, u)) = self.usage.lock().unwrap().get(&key) {
            let age = at.elapsed();
            if age < MIN_REFRESH || (!refresh && age < FRESH) {
                return Ok(u.clone());
            }
        }
        let u = p.usage(acct.as_ref(), &self.launch_env).map(usage_info);
        self.usage.lock().unwrap().insert(key, (Instant::now(), u.clone()));
        Ok(u)
    }

    /// Account `slug` of `provider`, or `None` for `slug` `None`: the provider's default login
    /// (the CLI's own config home, as sessions without an account use it).
    fn account_or_default(
        &self,
        provider: &str,
        slug: Option<&str>,
    ) -> Result<Option<meninx_core::Account>, ProtoError> {
        let Some(slug) = slug else {
            return Ok(None);
        };
        self.accounts
            .lock()
            .unwrap()
            .require(provider, slug)
            .map(|a| Some(a.clone()))
            .map_err(|e| core_error(&e))
    }

    /// A login session running the provider's login command for account `slug` (`None`: the
    /// CLI's default login).
    fn account_login(
        &self,
        provider: &str,
        slug: Option<&str>,
        cols: u16,
        rows: u16,
    ) -> Result<SessionInfo, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        let p = self.provider(provider)?;
        let acct = self.account_or_default(provider, slug)?;
        // Fail before creating anything if there is no login command / program.
        let probe_cwd = self.paths.root().to_path_buf();
        meninx_agents::login_spec(p, acct.as_ref(), &probe_cwd, &self.launch_env).map_err(core)?;
        let title = match &acct {
            Some(a) => format!("{} · {}", p.display_name(), a.name),
            None => p.display_name().to_owned(),
        };
        let session =
            meninx_core::create_login_session(&self.paths, provider, slug, &title).map_err(core)?;
        self.sessions
            .lock()
            .unwrap()
            .upsert(session.clone())
            .map_err(core)?;
        self.host_sized(
            session.id.as_str(),
            if cols == 0 { DEFAULT_COLS } else { cols },
            if rows == 0 { DEFAULT_ROWS } else { rows },
        );
        self.audit(
            "account.login",
            &format!("{provider}/{} {}", slug.unwrap_or(DEFAULT_LOGIN), session.id),
        );
        self.notify(Notify::SessionsChanged);
        self.start(&session)?;
        Ok(self.info(&session))
    }

    /// Terminal input (fast; called inline so writes stay ordered).
    pub fn term_write(&self, session: &str, bytes: Vec<u8>) -> Result<(), ProtoError> {
        if let Some(h) = self.uterm_host(session) {
            return h.write(bytes);
        }
        // Runs on the connection's request loop: the host map only (hosts are this user's
        // sessions), never the session store, whose lock a slow request may hold.
        let Some(h) = self.existing_host(session) else {
            self.resolve_session(session)?;
            return Err(ProtoError::new("session-not-running").arg("id", session));
        };
        h.write(bytes)?;
        // The user answered a permission prompt / question: the turn goes on.
        if self.bridge.answering(session) {
            self.set_activity(session, meninx_proto::AgentActivity::Working);
        }
        Ok(())
    }

    /// Terminal resize.
    pub fn term_resize(&self, session: &str, cols: u16, rows: u16) -> Result<(), ProtoError> {
        if let Some(h) = self.uterm_host(session) {
            h.resize(cols, rows);
            return Ok(());
        }
        // See `term_write`: the session store only for a session without a host yet.
        let h = match self.existing_host(session) {
            Some(h) => h,
            None => self.host(&self.resolve_session(session)?),
        };
        h.resize(cols, rows);
        Ok(())
    }

    /// Handle a non-terminal request. Blocking (git, disk): run on a blocking thread.
    pub fn handle_blocking(&self, req: Request) -> Result<Response, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        match req {
            Request::SessionList => {
                let list: Vec<Session> = self.sessions.lock().unwrap().list().to_vec();
                Ok(Response::Sessions(
                    list.iter().map(|s| self.info(s)).collect(),
                ))
            }
            Request::SessionCreate(req) => self.session_create(req),
            Request::BotStart {
                configuration,
                cols,
                rows,
            } => self.bot_start(&configuration, (cols, rows)),
            Request::BotHookTrust { configuration, token } => {
                self.hook_trust(&configuration, &token).map(|()| Response::Unit)
            }
            Request::BotHookImport { configuration, path } => {
                self.hook_import(&configuration, &path)?;
                let c = self.configuration_of(&self.configs.lock().unwrap(), &configuration)?;
                Ok(Response::Configuration(self.with_bot_session(c)))
            }
            Request::SessionCreateChild {
                parent,
                shared,
                repos,
                title,
                agent,
                start,
                cols,
                rows,
            } => self.session_create_child(&parent, shared, &repos, &title, agent, start, (cols, rows)),
            Request::SessionGroup { sessions, session } => {
                self.group_sessions(&sessions, session, None).map(|(r, _)| r)
            }
            Request::SessionMergeChild { id, squash } => {
                Ok(Response::Merges(self.merge_child(&id, squash)?))
            }
            Request::SessionSyncParent { id } => Ok(Response::Merges(self.sync_parent(&id)?)),
            Request::SessionHandoff { id, method, agent } => {
                let s = self.session_handoff(&id, method, agent)?;
                Ok(Response::Session(self.info(&s)))
            }
            Request::SessionHandoffCancel { id } => {
                let s = self.session_handoff_cancel(&id)?;
                Ok(Response::Session(self.info(&s)))
            }
            Request::WidgetList => Ok(Response::Widgets(self.widget_list())),
            Request::WidgetFile { session, widget, path } => self.widget_file(&session, &widget, &path),
            Request::WidgetRegister { session, widget, tools } => self.widget_register(&session, &widget, &tools),
            Request::WidgetDelete { widget } => self.widget_delete(&widget),
            Request::WidgetSetOpen { session, widget, open } => self.widget_set_open(&session, &widget, open),
            Request::WidgetData { session, widget, op } => self.widget_data(&session, &widget, op),
            Request::WidgetSetBlocked { widget, name, blocked } => self.widget_set_blocked(&widget, &name, blocked),
            Request::ProviderSetAutoAnswer { provider, answer, enabled } => self.set_auto_answer(&provider, &answer, enabled),
            Request::CanvasFile { session, canvas, path } => self.canvas_file(&session, &canvas, &path),
            Request::CanvasEvent { session, canvas, kind, data } => {
                Ok(Response::AgentResult(self.canvas_event(&session, &canvas, &kind, &data)))
            }
            Request::CanvasContent { session, canvas } => self.canvas_content(&session, &canvas),
            Request::CanvasSetEvents { session, canvas, on } => self.canvas_set_events(&session, &canvas, on),
            Request::ApprovalList => Ok(self.approval_list()),
            Request::ApprovalRevoke { id } => self.approval_revoke(&id),
            Request::ApprovalWait => Ok(Response::ApprovalWait(self.grants.lock().unwrap().wait())),
            Request::ApprovalSetWait { secs } => self.approval_set_wait(secs),
            Request::ScriptsList { session, repo } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                Ok(Response::Scripts(scripts::discover(j.root())))
            }
            r @ (Request::UTermOpen { .. }
            | Request::UTermList { .. }
            | Request::UTermShells
            | Request::UTermPorts { .. }
            | Request::UTermStop { .. }
            | Request::UTermRerun { .. }
            | Request::UTermRemove { .. }) => self.handle_uterm(r),
            Request::AttachPut {
                session,
                name,
                upload,
                data,
            } => self.attach_put(&session, &name, upload.as_deref(), &data),
            Request::SessionStart { id } => {
                let s = self.resolve_session(&id)?;
                if let Err(e) = self.start(&s) {
                    // A session waiting to be resumed that cannot start is not offered again.
                    if s.autostart {
                        tracing::warn!("session {}: resume failed: {e:?}", s.id);
                        let _ = self.sessions.lock().unwrap().set_autostart(&s.id, false);
                    }
                    return Err(e);
                }
                Ok(Response::Session(self.info(&s)))
            }
            Request::SessionStop { id } => {
                let s = self.resolve_session(&id)?;
                self.stop(&s);
                // Stopped by the user: not restarted when the server starts again.
                let _ = self.sessions.lock().unwrap().set_autostart(&s.id, false);
                Ok(Response::Session(self.info(&s)))
            }
            Request::SessionRestart { id } => {
                let s = self.resolve_session(&id)?;
                self.stop(&s);
                self.start(&s)?;
                Ok(Response::Session(self.info(&s)))
            }
            Request::SessionDelete {
                id,
                remove_worktree,
                delete_branch,
            } => {
                let s = self.resolve_session(&id)?;
                let kids = {
                    let sessions = self.sessions.lock().unwrap();
                    meninx_core::family::children(sessions.list(), &s.id).len()
                };
                if kids > 0 {
                    return Err(core(meninx_core::Error::SessionHasChildren { count: kids }));
                }
                // A shared child's folder and worktrees are its parent's: never removed here.
                let remove_worktree = remove_worktree && !s.shared;
                // A branch a worktree has checked out cannot be deleted.
                let delete_branch = delete_branch && remove_worktree;
                self.stop(&s);
                self.uterm_remove_session(s.id.as_str());
                // Watchers hold the worktree folders open: stop them before deleting.
                self.watchers.remove(s.id.as_str());
                // The output log is in the session's folder: close it first.
                if let Some(h) = self.existing_host(s.id.as_str()) {
                    h.detach_log();
                }
                {
                    // A snapshot: removing worktrees runs git, and every session list needs
                    // the registry.
                    let repos = self.repos.lock().unwrap().clone();
                    meninx_core::remove_session_files(
                        &self.paths,
                        &s,
                        &repos,
                        remove_worktree,
                        delete_branch,
                    )
                        .map_err(core)?;
                }
                self.sessions.lock().unwrap().remove(&s.id).map_err(core)?;
                self.hosts.lock().unwrap().remove(s.id.as_str());
                self.bridge.forget(s.id.as_str());
                self.widget_forget_session(s.id.as_str());
                self.approvals_forget_session(s.id.as_str());
                // The parent's guidance lists its children.
                if let Some(p) = s.parent.as_ref().and_then(|p| self.resolve_session(p.as_str()).ok()) {
                    self.refresh_root(&p);
                }
                self.notify(Notify::ReposChanged);
                self.audit(
                    "session.delete",
                    &format!("{id} remove_worktree={remove_worktree} delete_branch={delete_branch}"),
                );
                self.notify(Notify::SessionsChanged);
                Ok(Response::Unit)
            }
            Request::BranchRefresh { sessions } => {
                self.branch_badges.refresh(&sessions);
                Ok(Response::Unit)
            }
            Request::BranchFocus => {
                self.branch_badges.focus(false);
                Ok(Response::Unit)
            }
            Request::SessionRename { id, title } => {
                let s = self.resolve_session(&id)?;
                let title = title.trim().to_owned();
                self.sessions
                    .lock()
                    .unwrap()
                    .set_title(&s.id, title.clone())
                    .map_err(core)?;
                self.notify(Notify::SessionsChanged);
                let s = self.resolve_session(&id)?;
                Ok(Response::Session(self.info(&s)))
            }
            Request::SessionSetFlags {
                id,
                pinned,
                archived,
            } => {
                let s = self.resolve_session(&id)?;
                self.sessions
                    .lock()
                    .unwrap()
                    .set_flags(&s.id, pinned, archived)
                    .map_err(core)?;
                self.notify(Notify::SessionsChanged);
                let s = self.resolve_session(&id)?;
                Ok(Response::Session(self.info(&s)))
            }
            other => self.handle_accounts(other),
        }
    }

    /// Phase 2 requests: files, folder picker, file search, git, go-to-definition. Every
    /// session request is confined to the worktree of `repo` in `session`.
    fn handle_files(&self, req: Request) -> Result<Response, ProtoError> {
        match &req {
            Request::FsCopyBetween {
                from_session,
                from_repo,
                from,
                to_session,
                to_repo,
                to_dir,
                remove,
            } => return self.fs_copy_between(from_session, from_repo, from, to_session, to_repo, to_dir, *remove),
            Request::AttachFrom {
                session,
                from_session,
                from_repo,
                path,
            } => return self.attach_from(session, from_session, from_repo, path),
            Request::FsDownloadList { session, repo, paths } => return self.fs_download_list(session, repo, paths),
            Request::FsDownloadRead {
                session,
                repo,
                path,
                offset,
            } => return self.fs_download_read(session, repo, path, *offset),
            _ => {}
        }
        if let Some(r) = self.handle_remote_files(&req) {
            return r;
        }
        let req = match self.handle_via(req) {
            Ok(r) => return r,
            Err(req) => req,
        };
        match req {
            Request::SshHosts => {
                // `~/.ssh/config`'s, then the hosts sessions were made with (newest first:
                // the recent list, then this server's sessions, for those made before it).
                let mut extra = meninx_core::ssh_recent::list(&self.paths);
                for s in self.sessions.lock().unwrap().list() {
                    extra.extend(s.remotes().iter().map(|r| r.host.to_owned()));
                }
                Ok(Response::SshHosts(crate::remote::ssh_host_accounts(extra)))
            }
            Request::SshHostKey { host } => {
                let host = host.trim();
                if !meninx_core::valid_ssh_target(host, "/") {
                    return Err(ProtoError::new("ssh-target-invalid").arg("host", host).arg("path", ""));
                }
                crate::remote::hostkey::host_key(host).map(Response::SshHostKey)
            }
            Request::SshTrustHost { host, fingerprints } => {
                let host = host.trim();
                if !meninx_core::valid_ssh_target(host, "/") {
                    return Err(ProtoError::new("ssh-target-invalid").arg("host", host).arg("path", ""));
                }
                let address = crate::remote::hostkey::trust(host, &fingerprints)?;
                self.audit("ssh.trust_host", &format!("{host} ({address}) {}", fingerprints.join(" ")));
                Ok(Response::Unit)
            }
            Request::RemoteBrowse { host, dir } => {
                let host = host.trim();
                if !meninx_core::valid_ssh_target(host, "/") {
                    return Err(ProtoError::new("ssh-target-invalid").arg("host", host).arg("path", ""));
                }
                self.remote().browse(host, dir.as_deref()).map(Response::Browse)
            }
            Request::FsList {
                session,
                repo,
                dir,
                include_ignored,
                no_git,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                let rel = normalize_rel(&dir)?;
                let badges = if no_git {
                    Default::default()
                } else {
                    git::badges(j.root(), &rel)
                };
                fsops::list(&j, &rel, include_ignored, &badges).map(Response::Entries)
            }
            Request::FsStat {
                session,
                repo,
                path,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                fsops::stat(&j, &path).map(Response::Stat)
            }
            Request::FsRead {
                session,
                repo,
                path,
                max_bytes,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                fsops::read(&j, &path, max_bytes).map(Response::File)
            }
            Request::FsWrite {
                session,
                repo,
                path,
                content,
                expected_version,
                encoding,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                let version = {
                    let _g = self.write_lock.lock().unwrap();
                    fsops::write(
                        &j,
                        &path,
                        &content,
                        expected_version.as_deref(),
                        encoding.as_ref(),
                    )?
                };
                self.audit_fs("fs.write", &session, &repo, &normalize_rel(&path)?);
                Ok(Response::Written { version })
            }
            Request::FsCreateFile {
                session,
                repo,
                path,
                content,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                let version = {
                    let _g = self.write_lock.lock().unwrap();
                    fsops::create_file(&j, &path, &content)?
                };
                self.audit_fs("fs.create_file", &session, &repo, &normalize_rel(&path)?);
                Ok(Response::Written { version })
            }
            Request::FsCreateDir {
                session,
                repo,
                path,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                fsops::create_dir(&j, &path)?;
                self.audit_fs("fs.create_dir", &session, &repo, &normalize_rel(&path)?);
                Ok(Response::Unit)
            }
            Request::FsRename {
                session,
                repo,
                from,
                to,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                {
                    let _g = self.write_lock.lock().unwrap();
                    fsops::rename(&j, &from, &to)?;
                }
                let target = format!("{} -> {}", normalize_rel(&from)?, normalize_rel(&to)?);
                self.audit_fs("fs.rename", &session, &repo, &target);
                Ok(Response::Unit)
            }
            Request::FsDelete {
                session,
                repo,
                path,
                recursive,
                trash,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                {
                    let _g = self.write_lock.lock().unwrap();
                    if trash {
                        fsops::trash(&j, &path)?;
                    } else {
                        fsops::delete(&j, &path, recursive)?;
                    }
                }
                self.audit_fs("fs.delete", &session, &repo, &normalize_rel(&path)?);
                Ok(Response::Unit)
            }
            Request::FsCopy {
                session,
                repo,
                from,
                external,
                to_dir,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                let to = {
                    let _g = self.write_lock.lock().unwrap();
                    fsops::copy(&j, &from, external, &to_dir)?
                };
                self.audit_fs("fs.copy", &session, &repo, &format!("{from} -> {to}"));
                Ok(Response::FsCopied(to))
            }
            Request::GitRemoteUrl {
                session,
                repo,
                path,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                let rel = normalize_rel(&path)?;
                let origin = crate::pr::origin_repo(j.root())?;
                let branch = meninx_core::git_raw(j.root(), &["rev-parse", "--abbrev-ref", "HEAD"], &[])
                    .ok()
                    .filter(|o| o.code == Some(0))
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                    .filter(|b| !b.is_empty() && b != "HEAD")
                    .unwrap_or_else(|| "HEAD".into());
                let enc = |s: &str| s.replace('%', "%25").replace(' ', "%20").replace('#', "%23");
                let segments: Vec<String> = rel.split('/').map(enc).collect();
                Ok(Response::Url(format!(
                    "{}/blob/{}/{}",
                    origin.web,
                    enc(&branch),
                    segments.join("/")
                )))
            }
            Request::BrowsePickList { abs_dir, files } => {
                fsops::pick_list(abs_dir.as_deref(), home_dir().as_deref(), &files).map(Response::Browse)
            }
            Request::SearchFiles {
                session,
                repo,
                query,
                max_results,
            } => {
                let s = self.resolve_session(&session)?;
                let mut roots: Vec<(String, RootJail)> = Vec::new();
                for wt in &s.worktrees {
                    if repo.as_deref().is_some_and(|r| r != wt.repo.as_str()) {
                        continue;
                    }
                    if let Ok(j) = RootJail::new(&wt.path) {
                        roots.push((wt.repo.to_string(), j));
                    }
                }
                let refs: Vec<(String, &std::path::Path)> =
                    roots.iter().map(|(r, j)| (r.clone(), j.root())).collect();
                Ok(Response::FileMatches(search::files(&refs, &query, max_results)))
            }
            Request::SearchPaths {
                session,
                repo,
                query,
                max_results,
                include_ignored,
            } => {
                let s = self.resolve_session(&session)?;
                let mut roots: Vec<(String, RootJail)> = Vec::new();
                for wt in &s.worktrees {
                    if repo.as_deref().is_some_and(|r| r != wt.repo.as_str()) {
                        continue;
                    }
                    if let Ok(j) = RootJail::new(&wt.path) {
                        roots.push((wt.repo.to_string(), j));
                    }
                }
                let refs: Vec<(String, &std::path::Path)> =
                    roots.iter().map(|(r, j)| (r.clone(), j.root())).collect();
                Ok(Response::PathMatches(search::paths(
                    &refs,
                    &query,
                    max_results,
                    include_ignored,
                )))
            }
            Request::GitStatus {
                session,
                repo,
                base,
            } => {
                let (s, wt, j) = self.worktree_root(&session, &repo)?;
                let main = self.repo_path_of(&wt);
                let base = base.or_else(|| {
                    let b = s.base_of(self.repos.lock().unwrap().get(&wt.repo), &wt);
                    (!b.is_empty()).then_some(b)
                });
                git::status(j.root(), main.as_deref(), base.as_deref()).map(Response::GitStatus)
            }
            Request::GitDiff {
                session,
                repo,
                path,
                against,
                base,
            } => {
                let (s, wt, j) = self.worktree_root(&session, &repo)?;
                let path = match path {
                    Some(p) => {
                        let n = normalize_rel(&p)?;
                        j.resolve(&n)?;
                        Some(n)
                    }
                    None => None,
                };
                let main = self.repo_path_of(&wt);
                let base = base.or_else(|| {
                    let b = s.base_of(self.repos.lock().unwrap().get(&wt.repo), &wt);
                    (!b.is_empty()).then_some(b)
                });
                git::diff(
                    j.root(),
                    main.as_deref(),
                    path.as_deref(),
                    against,
                    base.as_deref(),
                )
                .map(Response::Diff)
            }
            Request::GitFileAt {
                session,
                repo,
                path,
                rev,
                base,
            } => {
                let (s, wt, j) = self.worktree_root(&session, &repo)?;
                let rel = normalize_rel(&path)?;
                if rel.is_empty() {
                    return Err(ProtoError::new("fs-is-a-dir").arg("path", ""));
                }
                j.resolve(&rel)?;
                let main = self.repo_path_of(&wt);
                let base = base.or_else(|| {
                    let b = s.base_of(self.repos.lock().unwrap().get(&wt.repo), &wt);
                    (!b.is_empty()).then_some(b)
                });
                let blob = git::file_at(j.root(), main.as_deref(), &rel, &rev, base.as_deref())?;
                Ok(Response::FileAt(
                    blob.map(|b| fsops::content_from_bytes(&rel, &b, 0)),
                ))
            }
            Request::GitLog {
                session,
                repo,
                skip,
                limit,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                git::log(j.root(), skip, limit).map(Response::GitLog)
            }
            Request::GitUnpushed { session, repo } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                Ok(Response::GitUnpushed(git::unpushed(j.root())))
            }
            Request::GitCommitFiles { session, repo, sha } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                git::commit_files(j.root(), &sha).map(Response::GitChanges)
            }
            Request::GitCommitDiff {
                session,
                repo,
                sha,
                path,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                // Only the syntax is checked: the file may no longer exist in the worktree.
                let path = path.map(|p| normalize_rel(&p)).transpose()?;
                git::commit_diff(j.root(), &sha, path.as_deref()).map(Response::Diff)
            }
            // --- local git actions (Changes / History footer)
            req @ (Request::GitDiscard { .. }
            | Request::GitStashList { .. }
            | Request::GitStashPush { .. }
            | Request::GitStashAction { .. }
            | Request::GitCommitAction { .. }
            | Request::GitSyncStatus { .. }
            | Request::GitPush { .. }
            | Request::GitPull { .. }
            | Request::GitBranches { .. }
            | Request::GitFetchRemotes { .. }
            | Request::GitSwitchBranch { .. }
            | Request::GitCreateBranch { .. }
            | Request::GitBranchRefreshInfo { .. }
            | Request::GitBranchRefreshCheck { .. }
            | Request::GitRefreshBranch { .. }) => {
                // A push (also a commit action's): the branch badge reads the PR again.
                let pushed = match &req {
                    Request::GitPush { session, repo, .. } | Request::GitCommitAction { session, repo, .. } => {
                        Some((session.clone(), repo.clone()))
                    }
                    _ => None,
                };
                let r = self.handle_git_actions(req);
                if let Some((s, repo)) = pushed
                    && r.is_ok()
                {
                    self.branch_badges.pushed(&s, &repo);
                }
                r
            }
            Request::DefLookup {
                session,
                repo,
                path,
                line,
                col,
                text,
            } => {
                let (_, _, j) = self.worktree_root(&session, &repo)?;
                def::lookup(&j, &path, line, col, text).map(Response::Def)
            }
            // --- pull requests and agent prompts
            req @ (Request::PrStatus { .. }
            | Request::PrGate { .. }
            | Request::PrFindOpen { .. }
            | Request::PrRemoteBranches { .. }
            | Request::PrPendingWork { .. }
            | Request::PrLeftover { .. }
            | Request::PrResetFile { .. }
            | Request::PrDrift { .. }
            | Request::PrUnmerged { .. }
            | Request::PrCommitPreview { .. }
            | Request::PrCommitText { .. }
            | Request::PrCreate { .. }
            | Request::PrMerge { .. }
            | Request::PrClose { .. }
            | Request::PrUpdateBranch { .. }
            | Request::PromptCommit { .. }
            | Request::PromptPr { .. }
            | Request::SessionSendPrompt { .. }) => {
                // The branch badge keeps a PR the app read, and reads it again after a PR
                // action (`docs/branch-badge.md`).
                let (read, acted) = match &req {
                    Request::PrStatus { session, repo } => (Some((session.clone(), repo.clone())), None),
                    Request::PrCreate { session, repo, .. }
                    | Request::PrMerge { session, repo, .. }
                    | Request::PrClose { session, repo, .. }
                    | Request::PrUpdateBranch { session, repo, .. } => (None, Some((session.clone(), repo.clone()))),
                    _ => (None, None),
                };
                let r = crate::pr::handle(self, req);
                if let (Some((s, repo)), Ok(Response::PrStatus(pr))) = (&read, &r) {
                    self.branch_badges.observe_pr(s, repo, pr);
                }
                if let Some((s, repo)) = acted {
                    self.branch_badges.pushed(&s, &repo);
                }
                r
            }
            other => Err(ProtoError::new("bad-request").arg("method", other.method())),
        }
    }

    /// The provider of `t`, once its account and configuration exist.
    fn check_target(&self, t: &SessionTarget) -> Result<&dyn AgentProvider, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        let p = self.provider(&t.provider)?;
        if let Some(slug) = &t.account {
            if !p.capabilities().accounts {
                return Err(core(meninx_core::Error::AccountNotFound {
                    provider: t.provider.clone(),
                    slug: slug.clone(),
                }));
            }
            self.accounts
                .lock()
                .unwrap()
                .require(&t.provider, slug)
                .map_err(core)?;
        }
        // An empty configuration: a session without a profile (프로필 없음).
        if !t.configuration.is_empty() {
            // The common profile is layered under every profile, never one of its own.
            if t.configuration == meninx_core::COMMON_CONFIGURATION {
                return Err(core(meninx_core::Error::ConfigurationNotFound(t.configuration.clone())));
            }
            self.configs
                .lock()
                .unwrap()
                .require(&t.configuration)
                .map_err(core)?;
        }
        Ok(p)
    }

    fn session_create(&self, req: NewSession) -> Result<Response, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        let target = SessionTarget {
            provider: req.provider.clone(),
            account: req.account.clone(),
            configuration: req.configuration.clone(),
        };
        let p = self.check_target(&target)?;
        let work_paths = req
            .work_paths
            .iter()
            .map(core_work_path)
            .collect::<Result<Vec<_>, _>>()?;
        // Only registered repositories (the registry is the scope of what sessions reach).
        let parse = |ids: &[String]| ids.iter().map(|r| self.parse_repo(r)).collect::<Result<Vec<_>, _>>();
        let repo_ids = parse(&req.repos)?;
        let originals = parse(&req.originals)?;
        let core_req = meninx_core::NewSession {
            target,
            title: req.title.clone(),
            provider_name: p.display_name().to_owned(),
            repos: repo_ids,
            originals,
            work_paths,
            refresh_base: req.refresh_base,
            bases: req
                .bases
                .iter()
                .filter_map(|(k, v)| RepoId::parse(k).ok().map(|k| (k, v.clone())))
                .collect(),
            background: req.background,
        };
        // The program must resolve before the folder and worktrees are created. Worktrees
        // (and 기준 브랜치 최신화 fetches) run on a snapshot of the registry, not under its lock.
        let snapshot = self.repos.lock().unwrap().clone();
        let (session, failures, plans) =
            meninx_core::create_session(&self.paths, &snapshot, &core_req, |_| {
                p.program_path(&self.launch_env).map(drop)
            })
            .map_err(core)?;
        let base_changes = self.record_plans(&plans);
        self.sessions
            .lock()
            .unwrap()
            .upsert(session.clone())
            .map_err(core)?;
        // A host typed once is a chip next time (`ssh.hosts`).
        for r in session.remotes() {
            if let Err(e) = meninx_core::ssh_recent::record(&self.paths, r.host) {
                tracing::warn!("recent SSH host not kept: {e}");
            }
        }
        self.host_sized(
            session.id.as_str(),
            if req.cols == 0 {
                DEFAULT_COLS
            } else {
                req.cols
            },
            if req.rows == 0 {
                DEFAULT_ROWS
            } else {
                req.rows
            },
        );
        self.audit(
            "session.create",
            &format!(
                "{} {} mode={:?} repos={} provider={} account={} configuration={}",
                session.id,
                session.root.display(),
                session.mode,
                session
                    .worktrees
                    .iter()
                    .map(|w| w.repo.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
                session.provider,
                session.account.as_deref().unwrap_or("-"),
                session.configuration
            ),
        );
        for f in &failures {
            self.audit(
                "session.create.repo_failed",
                &format!("{} {} {}", session.id, f.repo, f.error),
            );
        }
        self.notify(Notify::SessionsChanged);
        self.notify(Notify::ReposChanged);
        if req.start {
            self.start(&session)?;
        } else {
            // Write the session folder's files now (guidance, skills), not only at start.
            self.refresh_root(&session);
        }
        // Background mode: the agent already runs (its guidance lists the worktrees as being
        // created); they follow now.
        if session.preparing() {
            self.spawn_prepare(&session.id);
        }
        Ok(Response::SessionCreated {
            base_changes,
            session: self.info(&session),
            failures: failures
                .iter()
                .map(|f| RepoFailureInfo {
                    repo: f.repo.to_string(),
                    name: f.name.clone(),
                    error: core_error(&f.error),
                })
                .collect(),
        })
    }

    /// The registered repositories named `names` (name, any case, or id), or the first unknown
    /// name.
    fn registered_repo_ids(&self, names: &[&str]) -> Result<Vec<String>, String> {
        let registry = self.repos.lock().unwrap();
        names
            .iter()
            .map(|want| {
                registry
                    .list()
                    .iter()
                    .find(|r| r.name.eq_ignore_ascii_case(want) || r.id.as_str() == *want)
                    .map(|r| r.id.to_string())
                    .ok_or_else(|| format!("no registered repository `{want}`"))
            })
            .collect()
    }

    /// A bot's `meninx_create_child_session` (`docs/bots.md`): a new top-level workspace
    /// session of the registered repositories `ids`, recorded as the bot's worker and started
    /// with `first_prompt`. Answers like `create_child`: the created session and whether the
    /// prompt went on its command line.
    fn bot_worker(
        &self,
        bot: &Session,
        ids: Vec<String>,
        title: &str,
        agent: Option<SessionTarget>,
        first_prompt: Option<&str>,
    ) -> Result<(Response, bool), ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        // The bot picks repositories, agent and profile per task (`docs/bots.md`); by default its
        // own agent and the first ordinary profile: a worker never runs a bot profile.
        let (worker_configuration, picked_ok) = {
            let store = self.configs.lock().unwrap();
            let plain = |slug: &str| store.get(slug).is_some_and(|c| c.bot.is_none());
            (
                store
                    .list()
                    .iter()
                    .find(|c| c.bot.is_none())
                    .map(|c| c.slug.clone())
                    .unwrap_or_else(|| meninx_core::DEFAULT_CONFIGURATION.to_owned()),
                agent.as_ref().is_some_and(|a| plain(&a.configuration)),
            )
        };
        let mut target = agent.unwrap_or_else(|| SessionTarget {
            configuration: worker_configuration.clone(),
            ..bot.target()
        });
        if !picked_ok {
            target.configuration = worker_configuration;
        }
        let background = !ids.is_empty();
        let created = self.session_create(NewSession {
            provider: target.provider,
            account: target.account,
            configuration: target.configuration,
            repos: ids,
            originals: Vec::new(),
            work_paths: Vec::new(),
            refresh_base: false,
            bases: Default::default(),
            background,
            title: title.to_owned(),
            start: false,
            cols: 0,
            rows: 0,
        })?;
        let Response::SessionCreated { session: info, failures, base_changes } = created else {
            return Err(ProtoError::new("bad-request").arg("detail", "unexpected answer"));
        };
        let worker = {
            let mut sessions = self.sessions.lock().unwrap();
            let id = SessionId::parse(&info.id).map_err(core)?;
            let mut w = sessions
                .get(&id)
                .cloned()
                .ok_or_else(|| ProtoError::new("session-not-found").arg("id", info.id.as_str()))?;
            w.bot = Some(bot.id.clone());
            sessions.upsert(w.clone()).map_err(core)?;
            w
        };
        self.audit("bot.worker", &format!("{} -> {}", bot.id, worker.id));
        let in_args = self.start_with(&worker, first_prompt)?;
        self.notify(Notify::SessionsChanged);
        Ok((
            Response::SessionCreated {
                session: self.info(&worker),
                failures,
                base_changes,
            },
            in_args,
        ))
    }

    /// Desk: rule picks that changed are reported ("기준 브랜치가 규칙에 따라 바뀌었습니다").
    /// Records each worktree's base plan in the registry and returns those changes.
    fn record_plans(&self, plans: &[(RepoId, meninx_core::BasePlan)]) -> Vec<String> {
        let mut base_changes = Vec::new();
        let mut repos = self.repos.lock().unwrap();
        for (rid, plan) in plans {
            let before = repos.get(rid).and_then(|r| r.rule_resolved.clone());
            let name = repos.get(rid).map(|r| r.name.clone()).unwrap_or_default();
            if let (Some(b), Some(a)) = (&before, &plan.rule_resolved)
                && b != a
            {
                let short = |x: &str| x.trim_start_matches("refs/remotes/").to_owned();
                base_changes.push(format!("{name}: {} → {}", short(b), short(a)));
            }
            let _ = repos.record_plan(
                rid,
                plan.rule_resolved.as_deref(),
                plan.fixed_upgrade.as_deref(),
            );
        }
        base_changes
    }

    /// `session-preparing` while a session's worktrees are still being created (attach,
    /// detach and children would race the background job).
    fn not_preparing(s: &Session) -> Result<(), ProtoError> {
        if s.preparing() {
            return Err(ProtoError::new("session-preparing").arg("id", s.id.as_str()));
        }
        Ok(())
    }

    /// Start the background job that creates `id`'s pending worktrees (one job per session).
    fn spawn_prepare(&self, id: &SessionId) {
        let Some(ctx) = self.this.get().and_then(std::sync::Weak::upgrade) else {
            tracing::warn!("session {id}: no context for creating its worktrees");
            return;
        };
        if !self.preparing.lock().unwrap().insert(id.to_string()) {
            return;
        }
        let id = id.clone();
        std::thread::spawn(move || {
            loop {
                ctx.prepare_worktrees(&id);
                // Leave the set and its pending list under the set's lock: a repo attached in
                // the background meanwhile either sees the job running (and is picked up by
                // its loop) or starts a new one; one added right before is taken here.
                let mut set = ctx.preparing.lock().unwrap();
                let more = ctx
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&id)
                    .is_some_and(|s| s.preparing());
                if !more {
                    set.remove(id.as_str());
                    break;
                }
            }
        });
    }

    /// Resume the worktree creation of sessions that still have pending worktrees (server
    /// start).
    fn resume_preparing(&self) {
        let ids: Vec<SessionId> = self
            .sessions
            .lock()
            .unwrap()
            .list()
            .iter()
            .filter(|s| s.preparing())
            .map(|s| s.id.clone())
            .collect();
        for id in ids {
            self.spawn_prepare(&id);
        }
    }

    /// Create a session's pending worktrees one after the other (Desk's order of
    /// `createSession`), outside the store's lock: after each one the session gets the worktree
    /// (or loses the pending entry on failure), its guidance is rewritten, the marker file lists
    /// what is left and the app is told. At the end `SessionPrepared` carries the failures and
    /// base changes. A session deleted meanwhile gets the worktree just made removed again.
    fn prepare_worktrees(&self, id: &SessionId) {
        let mut failures = Vec::new();
        let mut base_changes = Vec::new();
        loop {
            let Some(s) = self.sessions.lock().unwrap().get(id).cloned() else {
                return;
            };
            let Some(p) = s.pending.first().cloned() else {
                break;
            };
            let r = self.repos.lock().unwrap().get(&p.repo).cloned();
            let mut work = s.clone();
            work.pending.retain(|x| x.repo != p.repo);
            let result = match &r {
                Some(r) => meninx_core::add_worktree(&mut work, r, p.refresh, p.pick.as_deref()),
                None => Err(meninx_core::Error::RepoNotFound(p.repo.to_string())),
            };
            let wt = result.as_ref().ok().and_then(|_| work.worktree(&p.repo).cloned());
            let base = work.bases.get(&p.repo).cloned();
            // Into the stored session as it is now (it may have changed meanwhile).
            let updated = {
                let mut sessions = self.sessions.lock().unwrap();
                if sessions.get(id).is_some() {
                    let stored = sessions.update(id, |cur| {
                        cur.pending.retain(|x| x.repo != p.repo);
                        if let Some(w) = &wt
                            && cur.worktree(&w.repo).is_none()
                        {
                            cur.worktrees.push(w.clone());
                            if let Some(b) = &base {
                                cur.bases.insert(p.repo.clone(), b.clone());
                            }
                        }
                    });
                    if let Err(e) = stored {
                        tracing::warn!("session {id}: saving its new worktree failed: {e}");
                    }
                    sessions.get(id).cloned()
                } else {
                    None
                }
            };
            let Some(updated) = updated else {
                // Deleted while the worktree was being made: remove it again (with its branch).
                if let Some(w) = wt {
                    let mut gone = work;
                    gone.worktrees = vec![w];
                    let repos = self.repos.lock().unwrap();
                    if let Err(e) = meninx_core::remove_session_files(&self.paths, &gone, &repos, true, true) {
                        tracing::warn!("session {id}: removing a worktree of a deleted session failed: {e}");
                    }
                }
                self.notify(Notify::ReposChanged);
                return;
            };
            match result {
                Ok(plan) => {
                    base_changes.extend(self.record_plans(&[(p.repo.clone(), plan)]));
                    self.audit("session.prepare.repo", &format!("{id} {}", p.repo));
                }
                Err(error) => {
                    self.audit(
                        "session.create.repo_failed",
                        &format!("{id} {} {error}", p.repo),
                    );
                    failures.push(RepoFailureInfo {
                        repo: p.repo.to_string(),
                        name: r.as_ref().map_or_else(|| p.name.clone(), |r| r.name.clone()),
                        error: core_error(&error),
                    });
                }
            }
            // The guidance first, then the marker: once the marker is gone the guidance is
            // final.
            self.refresh_root(&updated);
            if let Err(e) = meninx_core::write_pending_marker(&updated) {
                tracing::warn!("session {id}: updating its pending-worktrees file failed: {e}");
            }
            self.sync_shared_children(&updated);
            self.notify(Notify::SessionsChanged);
            self.notify(Notify::ReposChanged);
            if let Some(w) = updated.worktree(&p.repo) {
                self.notify(Notify::GitChanged {
                    session: id.to_string(),
                    repo: w.repo.to_string(),
                });
            }
        }
        // A marker left behind (e.g. pending emptied elsewhere) goes too.
        if let Some(s) = self.sessions.lock().unwrap().get(id).cloned() {
            let _ = meninx_core::write_pending_marker(&s);
        }
        let failed = match failures.len() {
            0 => String::new(),
            n => format!(
                "{n} of its repositories failed ({})",
                failures.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
            ),
        };
        self.signal_push(id.as_str(), meninx_core::signal::Event::Prepared, failed);
        self.notify(Notify::SessionPrepared {
            session: id.to_string(),
            failures,
            base_changes,
        });
    }

    /// The launch spec of a session (generates its scratch files).
    pub fn launch_spec(&self, s: &Session) -> Result<LaunchSpec, ProtoError> {
        Ok(self.assemble(s, None)?.spec)
    }

    /// The assembled launch of a session: spec + the conversation it starts or resumes (+ the
    /// first prompt on the command line, when the provider takes it there).
    fn assemble(&self, s: &Session, first_prompt: Option<&str>) -> Result<meninx_agents::Assembled, ProtoError> {
        let core = |e: meninx_core::Error| core_error(&e);
        let p = self.provider(&s.provider)?;
        let account = match &s.account {
            Some(slug) => Some(
                self.accounts
                    .lock()
                    .unwrap()
                    .require(&s.provider, slug)
                    .map_err(core)?
                    .clone(),
            ),
            None => None,
        };
        if s.kind == SessionKind::Login {
            // No account: the CLI's default login.
            return meninx_agents::login_spec(p, account.as_ref(), &s.root, &self.launch_env)
                .map(|spec| meninx_agents::Assembled {
                    spec,
                    notes: Vec::new(),
                    conversation: None,
                    prompt_in_args: false,
                })
                .map_err(core);
        }
        // The account's trust of Meninx's folders, written again if the CLI dropped it.
        self.refresh_integration_for(p, account.as_ref());
        // Without a profile (프로필 없음): nothing of Meninx's is layered on the agent but the
        // bridge and the session's guidance.
        let configuration = if s.configuration.is_empty() {
            meninx_core::Configuration::empty("", "")
        } else {
            let mut store = self.configs.lock().unwrap();
            // Picks up skill folders changed on disk since the last skill.* call.
            let _ = store.skills(&s.configuration);
            let _ = store.skills(meninx_core::COMMON_CONFIGURATION);
            // With the common profile under it (`docs/profile-editing.md` "Common profile").
            store.layered(&s.configuration).map_err(core)?
        };
        let family = {
            let sessions = self.sessions.lock().unwrap();
            let all = sessions.list();
            let parent = s.parent.as_ref().and_then(|p| all.iter().find(|x| &x.id == p));
            let kids = meninx_core::family::children(all, &s.id);
            meninx_core::family::family_guidance(s, parent, &kids)
        };
        let bot = if s.is_bot() { self.bot_settings(s) } else { None };
        let repos = self.repos.lock().unwrap();
        let own = meninx_core::session_guidance(s, &repos)
            .or_else(|| meninx_core::bot_guidance(&self.paths, s, bot.as_ref()));
        let guidance = match (own, family) {
            (Some(g), Some(f)) => Some(format!("{g}\n\n{f}")),
            (g, f) => g.or(f),
        };
        let input = SessionInput::for_session(
            &self.paths,
            s,
            account.as_ref(),
            &configuration,
            &repos,
            guidance,
        )
        .with_bridge(self.bridge.for_session(s.id.as_str(), !s.configuration.is_empty()).map(|mut b| {
            // The agent learns its profile's canvas renderers without asking.
            if let Some(note) = self.renderers_note(&s.configuration) {
                b.instructions.push_str("\n\n");
                b.instructions.push_str(&note);
            }
            b
        }))
        .with_first_prompt(first_prompt)
        .with_secrets(self.profile_secrets(&s.configuration));
        drop(repos);
        let built = meninx_agents::assemble(p, &input, &self.launch_env).map_err(core)?;
        for n in &built.notes {
            tracing::warn!("session {}: {n}", s.id);
            self.audit("session.note", &format!("{} {n}", s.id));
        }
        Ok(built)
    }

    fn start(&self, s: &Session) -> Result<(), ProtoError> {
        self.start_with(s, None).map(drop)
    }

    /// [`Self::start`] with a first prompt: `true` when it went on the command line
    /// ([`meninx_agents::Assembled::prompt_in_args`]); otherwise the caller queues it.
    fn start_with(&self, s: &Session, first_prompt: Option<&str>) -> Result<bool, ProtoError> {
        if self
            .existing_host(s.id.as_str())
            .is_some_and(|h| matches!(h.state(), SessionState::Exited(_)))
        {
            self.after_exit(s);
        }
        let built = self.assemble(s, first_prompt)?;
        // A new process: nothing reported yet.
        self.bridge.reset(s.id.as_str());
        let host = self.host(s);
        host.start(|cols, rows| {
            self.runner
                .spawn_pty(&self.user, &SpawnSpec::from_launch(&built.spec, cols, rows))
        })?;
        {
            let mut sessions = self.sessions.lock().unwrap();
            let _ = sessions.touch(&s.id);
            if built.conversation.is_some() {
                let _ = sessions.set_conversation(&s.id, built.conversation.clone());
            }
            if s.kind == SessionKind::Agent && self.resumable(s) {
                let _ = sessions.set_autostart(&s.id, true);
                self.clear_autostart_on_exit(&host, &s.id);
            }
        }
        self.audit("session.start", s.id.as_str());
        if built.prompt_in_args {
            let bytes = first_prompt.map_or(0, str::len);
            self.audit("session.first_prompt_arg", &format!("{} {bytes} bytes", s.id));
            // Its CLI starts on it after its start dialogs: not done before (`meninx_wait_session`).
            self.bridge.expect_turn(s.id.as_str());
        }
        Ok(built.prompt_in_args)
    }

    /// The session's provider resumes conversations (only those sessions are offered for a
    /// resume after a server start: anything else would come back as a fresh conversation).
    fn resumable(&self, s: &Session) -> bool {
        self.provider(&s.provider)
            .is_ok_and(|p| p.capabilities().resume)
    }

    /// Keep [`Session::autostart`] current for the process just started on `host`: when it exits
    /// by itself (`/exit`, a crash) it is not restarted next time. A kill (`session.stop`,
    /// which clears the mark itself, or a server shutdown, which keeps it) ends the watch.
    fn clear_autostart_on_exit(&self, host: &Arc<TermHost>, id: &SessionId) {
        let (Some(me), Ok(rt)) = (
            self.this.get().cloned(),
            tokio::runtime::Handle::try_current(),
        ) else {
            return;
        };
        let mut state = host.subscribe_state();
        let id = id.clone();
        rt.spawn(async move {
            loop {
                let now = *state.borrow_and_update();
                match now {
                    SessionState::Exited(_) => {
                        if let Some(c) = me.upgrade() {
                            let _ = c.sessions.lock().unwrap().set_autostart(&id, false);
                        }
                        return;
                    }
                    SessionState::Stopped => return,
                    _ => {}
                }
                if state.changed().await.is_err() {
                    return;
                }
            }
        });
    }

    fn stop(&self, s: &Session) {
        if let Some(h) = self.existing_host(s.id.as_str())
            && h.is_running()
        {
            self.audit("session.stop", s.id.as_str());
            let stopped = tokio::runtime::Handle::current().block_on(h.stop(STOP_TIMEOUT));
            if !stopped {
                tracing::warn!("session {} did not stop within {STOP_TIMEOUT:?}", s.id);
            }
            self.after_exit(s);
        }
    }

    /// The provider's [`meninx_agents::AgentProvider::after_exit`] for a session that stopped
    /// (here or, before a restart, by itself).
    fn after_exit(&self, s: &Session) {
        let Ok(p) = self.provider(&s.provider) else {
            return;
        };
        let account = s.account.as_ref().and_then(|slug| {
            self.accounts
                .lock()
                .unwrap()
                .require(&s.provider, slug)
                .ok()
                .cloned()
        });
        let repos = self.repos.lock().unwrap();
        let ctx = SessionInput::for_session(
            &self.paths,
            s,
            None,
            &meninx_core::Configuration::empty("x", "x"),
            &repos,
            None,
        )
        .ctx;
        drop(repos);
        p.after_exit(&ctx, account.as_ref());
    }
}

// --- pull requests and agent prompts
impl UserCtx {
    /// A `(session, repo)` worktree as `crate::pr` sees it (jailed like every git request).
    pub(crate) fn pr_target(
        &self,
        session: &str,
        repo: &str,
    ) -> Result<crate::pr::PrTarget, ProtoError> {
        let (s, wt, j) = self.worktree_root(session, repo)?;
        let repos = self.repos.lock().unwrap();
        let reg = repos.get(&wt.repo);
        let repo_name = reg.map_or_else(|| wt.name.clone(), |r| r.name.clone());
        Ok(crate::pr::PrTarget {
            dir: j.root().to_path_buf(),
            session_base: s.base_of(reg, &wt),
            branch: wt.branch.clone(),
            // Not for an original repository: it has no branch of the session's.
            pr_file: (s.is_workspace() && !wt.original)
                .then(|| meninx_core::pr_file_path(&s.root, &repo_name)),
            repo_name,
        })
    }

    /// GitHub for the `pr.*` requests: git's credential token + HTTPS, `gh` as the fallback
    /// (`gh-missing` inside when it cannot be found).
    pub(crate) fn github(&self) -> crate::pr::GithubTransport {
        let gh = crate::pr::resolve_gh(self.github.gh.as_deref(), &self.launch_env).map(|program| {
            Arc::new(crate::pr::GhCli {
                program,
                env: self.launch_env.clone(),
            }) as Arc<dyn crate::pr::GhApi>
        });
        crate::pr::GithubTransport {
            credentials: self.github.credentials.clone(),
            http: self.github.http.clone(),
            gh,
        }
    }

    /// `session.send_prompt`: submit `text` to a running session the way its provider takes
    /// a prompt ([`meninx_agents::AgentProvider::prompt_input`]).
    pub(crate) fn send_prompt(&self, session: &str, text: &str) -> Result<(), ProtoError> {
        let s = self.resolve_session(session)?;
        let host = self
            .existing_host(s.id.as_str())
            .ok_or_else(|| ProtoError::new("session-not-running").arg("id", session))?;
        let input = self.provider(&s.provider)?.prompt_input();
        crate::pr::send_prompt(&host, input, text)?;
        self.audit("session.send_prompt", &format!("{session} {} bytes", text.len()));
        Ok(())
    }
}

/// `meninx_send_to_session`'s `mode` (default `queue`).
fn send_mode(args: &serde_json::Value) -> Result<&'static str, String> {
    match args.get("mode").and_then(|v| v.as_str()).unwrap_or("").trim() {
        "" | "queue" => Ok("queue"),
        "steer" => Ok("steer"),
        "interrupt" => Ok("interrupt"),
        other => Err(format!("unknown mode `{other}` (queue, steer, interrupt)")),
    }
}

/// `meninx_group_sessions`'s `sessions`: each an id, else the exact title (case ignored) of one
/// session; the ids in order, without duplicates.
/// The targets of `meninx_add_work_targets`, checked against the registry.
struct ToolTargets {
    worktrees: Vec<(RepoId, Option<String>)>,
    originals: Vec<RepoId>,
    work_paths: Vec<meninx_proto::WorkPath>,
}

fn parse_targets(args: &serde_json::Value, repos: &meninx_core::RepoStore) -> Result<ToolTargets, String> {
    let list = args.get("targets").and_then(|v| v.as_array()).filter(|a| !a.is_empty());
    let Some(list) = list else {
        return Err("`targets` is required: a list of work targets".into());
    };
    let names = || repos.list().iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
    let repo = |t: &serde_json::Value| -> Result<RepoId, String> {
        let want = t.get("repo").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
        repos
            .list()
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(want) || r.id.as_str() == want)
            .map(|r| r.id.clone())
            .ok_or_else(|| format!("no registered repository `{want}` (registered: {})", names()))
    };
    let mut out = ToolTargets { worktrees: Vec::new(), originals: Vec::new(), work_paths: Vec::new() };
    for t in list {
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
        match s("kind").unwrap_or("") {
            "worktree" => out.worktrees.push((repo(t)?, s("base").map(str::to_owned))),
            "original" => out.originals.push(repo(t)?),
            "folder" => match s("path") {
                Some(p) if p.eq_ignore_ascii_case("pc") => out.work_paths.push(meninx_proto::WorkPath::Pc),
                Some(p) => out.work_paths.push(meninx_proto::WorkPath::Dir(p.to_owned())),
                None => return Err("a `folder` target needs `path`".into()),
            },
            "ssh" => match (s("host"), s("path")) {
                (Some(h), Some(p)) => out.work_paths.push(meninx_proto::WorkPath::Ssh {
                    host: h.to_owned(),
                    path: p.to_owned(),
                    via: s("via").map(str::to_owned),
                }),
                _ => return Err("an `ssh` target needs `host` and `path`".into()),
            },
            k => return Err(format!("unknown target kind `{k}` (worktree, original, folder, ssh)")),
        }
    }
    if let Some((r, _)) = out.worktrees.iter().find(|(r, _)| out.originals.contains(r)) {
        let name = repos.get(r).map_or_else(|| r.to_string(), |x| x.name.clone());
        return Err(format!("`{name}` is asked as a worktree and as an original: pick one"));
    }
    Ok(out)
}

fn group_members(all: &[Session], args: &serde_json::Value) -> Result<Vec<String>, String> {
    let mut ids: Vec<String> = Vec::new();
    for want in args
        .get("sessions")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .map(str::trim)
    {
        let id = match all.iter().find(|s| s.id.as_str() == want) {
            Some(s) => s.id.to_string(),
            None => {
                let named: Vec<&Session> = all.iter().filter(|s| s.title.eq_ignore_ascii_case(want)).collect();
                match named.as_slice() {
                    [s] => s.id.to_string(),
                    [] => return Err(format!("no session `{want}` (give its id or exact title)")),
                    many => {
                        return Err(format!(
                            "{} sessions are titled `{want}`: give one of their ids ({})",
                            many.len(),
                            many.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")
                        ));
                    }
                }
            }
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err("`sessions` is required: the ids or titles of the sessions to group".into());
    }
    Ok(ids)
}

/// Merge results as JSON for the agent.
fn merges_json(r: &[meninx_proto::RepoMerge]) -> Vec<serde_json::Value> {
    r.iter()
        .map(|m| {
            let (result, detail) = match &m.result {
                meninx_proto::MergeResult::Merged => ("merged", serde_json::Value::Null),
                meninx_proto::MergeResult::UpToDate => ("up to date", serde_json::Value::Null),
                meninx_proto::MergeResult::Conflicts { files } => ("conflicts (merge left in progress: resolve, then commit)", serde_json::json!(files)),
                meninx_proto::MergeResult::Failed { error } => ("failed (nothing changed)", serde_json::json!(error)),
            };
            serde_json::json!({ "repository": m.name, "result": result, "detail": detail })
        })
        .collect()
}

/// The user's home dir (`USERPROFILE` / `HOME`), always a browse root.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// The protocol form of a session's remote folder.
fn remote_target(r: meninx_core::RemoteTarget<'_>) -> meninx_proto::RemoteTarget {
    meninx_proto::RemoteTarget { host: r.host.to_owned(), path: r.path.to_owned(), via: r.via.map(str::to_owned) }
}

/// The protocol form of a work folder.
fn proto_work_path(w: &meninx_core::WorkPath) -> meninx_proto::WorkPath {
    match w {
        meninx_core::WorkPath::Pc => meninx_proto::WorkPath::Pc,
        meninx_core::WorkPath::Dir(d) => meninx_proto::WorkPath::Dir(d.display().to_string()),
        meninx_core::WorkPath::Ssh { host, path, via } => {
            meninx_proto::WorkPath::Ssh { host: host.clone(), path: path.clone(), via: via.clone() }
        }
    }
}

/// A work folder of a request, checked: an SSH folder needs a host and an absolute folder; its
/// 들어가기 prefix is kept as it reads once parsed (what runs is what is shown).
pub(crate) fn core_work_path(w: &meninx_proto::WorkPath) -> Result<meninx_core::WorkPath, ProtoError> {
    Ok(match w {
        meninx_proto::WorkPath::Pc => meninx_core::WorkPath::Pc,
        meninx_proto::WorkPath::Dir(d) => meninx_core::WorkPath::Dir(PathBuf::from(d.trim())),
        meninx_proto::WorkPath::Ssh { host, path, via } => {
            if !meninx_core::valid_ssh_target(host.trim(), path.trim()) {
                return Err(ProtoError::new("ssh-target-invalid")
                    .arg("host", host.trim())
                    .arg("path", path.trim()));
            }
            let via = match via.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                Some(v) => Some(crate::via::Prefix::parse(v)?.text()),
                None => None,
            };
            meninx_core::WorkPath::Ssh { host: host.trim().to_owned(), path: path.trim().to_owned(), via }
        }
    })
}

/// Map an `meninx-core` error to a wire error (same ids, named args).
pub fn core_error(e: &meninx_core::Error) -> ProtoError {
    let m = e.i18n();
    let p = ProtoError::new(m.id());
    match m {
        ErrorMessage::Io {
            action,
            path,
            detail,
        } => p
            .arg("action", action.id())
            .arg("path", path.display().to_string())
            .arg("detail", detail),
        ErrorMessage::Json { path, detail } => p
            .arg("path", path.display().to_string())
            .arg("detail", detail),
        ErrorMessage::NoDataDir => p,
        ErrorMessage::InvalidName { name, reason } => {
            p.arg("name", name).arg("reason", reason.id())
        }
        ErrorMessage::AccountNotFound { provider, slug } => {
            p.arg("provider", provider).arg("name", slug)
        }
        ErrorMessage::AccountInUse { name, count }
        | ErrorMessage::ConfigurationInUse { name, count } => {
            p.arg("name", name).arg("count", count.to_string())
        }
        ErrorMessage::ConfigurationNotFound { name }
        | ErrorMessage::LastConfiguration { name }
        | ErrorMessage::SkillNotFound { name }
        | ErrorMessage::SkillExists { name }
        | ErrorMessage::InvalidMcpName { name } => p.arg("name", name),
        ErrorMessage::ProviderNotFound { provider }
        | ErrorMessage::ProviderNoLogin { provider } => p.arg("provider", provider),
        ErrorMessage::SessionNotFound { id } | ErrorMessage::InvalidSessionId { id } => {
            p.arg("id", id)
        }
        ErrorMessage::InvalidSkill { path } => p.arg("path", path.display().to_string()),
        ErrorMessage::NotAGitRepo { path, detail } => p
            .arg("path", path.display().to_string())
            .arg("detail", detail),
        ErrorMessage::GitSpawn { detail } => p.arg("detail", detail),
        ErrorMessage::SandboxSetup { detail } => p.arg("detail", detail),
        ErrorMessage::Git {
            args,
            status,
            detail,
        } => p
            .arg("args", args)
            .arg("status", status)
            .arg("detail", detail),
        ErrorMessage::WorktreeExists { path } => p.arg("path", path.display().to_string()),
        ErrorMessage::ProgramNotFound { program } => p.arg("program", program),
        ErrorMessage::RepoNotFound { id } => p.arg("id", id),
        ErrorMessage::RepoInUse { name, count } => {
            p.arg("name", name).arg("count", count.to_string())
        }
        ErrorMessage::RepoNotAttached { name } => p.arg("name", name),
        ErrorMessage::NotAWorkspaceSession { id } => p.arg("id", id),
        ErrorMessage::FamilyNeedsWorkspace { id } => p.arg("id", id),
        ErrorMessage::FamilyTooDeep
        | ErrorMessage::SharedChildRepos
        | ErrorMessage::GroupNoSessions
        | ErrorMessage::GroupParentsDiffer => p,
        ErrorMessage::GroupSharedChild { title } => p.arg("title", title),
        ErrorMessage::GroupNotAgent { title } => p.arg("title", title),
        ErrorMessage::RepoNotInParent { name } | ErrorMessage::RepoAlreadyAttached { name } => p.arg("name", name),
        ErrorMessage::SessionHasChildren { count } => p.arg("count", count.to_string()),
        ErrorMessage::RepoUsedByChildren { name, count } => {
            p.arg("name", name).arg("count", count.to_string())
        }
        ErrorMessage::NotAGitFolder { path }
        | ErrorMessage::FolderNotFound { path }
        | ErrorMessage::CorruptGitDir { path } => p.arg("path", path.display().to_string()),
        ErrorMessage::GitTimeout { command, secs } => {
            p.arg("command", command).arg("secs", secs.to_string())
        }
        ErrorMessage::BaseRefreshFailed { detail }
        | ErrorMessage::BaseFetchFailed { detail }
        | ErrorMessage::RemoteListFailed { detail } => p.arg("detail", detail),
        ErrorMessage::BaseNoRemote | ErrorMessage::BaseNotBranch | ErrorMessage::BaseRuleNoMatch => p,
        ErrorMessage::InvalidBaseRule { field } => p.arg("field", field),
        ErrorMessage::RemoteNotFound { remote } => p.arg("remote", remote),
        ErrorMessage::InvalidBaseBranch { branch }
        | ErrorMessage::OriginBranchMissing { branch }
        | ErrorMessage::OriginBranchUnknown { branch } => p.arg("branch", branch),
    }
}

fn support(s: meninx_agents::Support) -> Support {
    match s {
        meninx_agents::Support::Native => Support::Native,
        meninx_agents::Support::Fallback => Support::Fallback,
        meninx_agents::Support::Unsupported => Support::Unsupported,
    }
}

/// The name a 지정 경로 session's work folder is shown with: its folder name, or the drive
/// (`C:`, `/`) for the top of one.
/// The name a remote folder is shown by: its last part, else the host.
fn remote_name(host: &str, path: &str) -> String {
    match path.trim_end_matches('/').rsplit('/').next() {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => host.to_owned(),
    }
}

fn work_dir_name(d: &std::path::Path) -> String {
    match d.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => {
            let s = d.display().to_string();
            let t = s.trim_end_matches(['\\', '/']);
            if t.is_empty() { s } else { t.to_owned() }
        }
    }
}

fn configuration_info(
    store: &meninx_core::ConfigurationStore,
    c: &meninx_core::Configuration,
) -> ConfigurationInfo {
    ConfigurationInfo {
        slug: c.slug.clone(),
        name: c.name.clone(),
        skills: store
            .skill_list(&c.slug)
            .into_iter()
            .map(|s| SkillInfo {
                name: s.name,
                title: s.title,
                description: s.description,
                enabled: s.enabled,
            })
            .collect(),
        mcp_servers: c
            .mcp_servers
            .iter()
            .map(|m| McpServerInfo {
                name: m.name.clone(),
                command: m.command.clone(),
                args: m.args.clone(),
                env: m.env.clone(),
            })
            .collect(),
        instructions: c.instructions.clone(),
        default_repos: c
            .default_repos
            .as_ref()
            .map(|v| v.iter().map(|r| r.to_string()).collect()),
        default_originals: c.default_originals.iter().map(|r| r.to_string()).collect(),
        default_work_paths: c.default_work_paths.iter().map(proto_work_path).collect(),
        default_mode: match c.default_mode {
            meninx_core::WorkMode::Worktrees => meninx_proto::WorkMode::Worktrees,
            meninx_core::WorkMode::Original => meninx_proto::WorkMode::Original,
            meninx_core::WorkMode::Path => meninx_proto::WorkMode::Path,
            meninx_core::WorkMode::Ssh => meninx_proto::WorkMode::Ssh,
            meninx_core::WorkMode::SessionFolder => meninx_proto::WorkMode::SessionFolder,
        },
        default_path: c.default_path.clone(),
        default_ssh_host: c.default_ssh_host.clone(),
        default_ssh_path: c.default_ssh_path.clone(),
        created_at: c.created_at,
        bot: c.bot.as_ref().map(bot_info),
        // `UserCtx::with_bot_session` fills them in.
        renderers: Vec::new(),
        common: c.is_common(),
    }
}

fn configuration_from_info(i: ConfigurationInfo) -> meninx_core::Configuration {
    meninx_core::Configuration {
        slug: i.slug,
        name: i.name,
        // Skills change through `skill.*` (the store keeps them).
        skills: Vec::new(),
        disabled_skills: Vec::new(),
        // Renderers change through `renderer.enable`.
        renderers: Vec::new(),
        // The memory files change through the profile tools (the store keeps them).
        memory: Vec::new(),
        mcp_servers: i
            .mcp_servers
            .into_iter()
            .map(|m| meninx_core::McpServer {
                name: m.name.trim().to_owned(),
                command: m.command.trim().to_owned(),
                args: m.args,
                env: m.env,
            })
            .collect(),
        instructions: i.instructions,
        default_repos: i.default_repos.map(|v| {
            v.iter()
                .filter_map(|r| meninx_core::RepoId::parse(r).ok())
                .collect()
        }),
        default_originals: i.default_originals.iter().filter_map(|r| meninx_core::RepoId::parse(r).ok()).collect(),
        // Folders that cannot be one (an SSH folder without a host) are dropped.
        default_work_paths: i.default_work_paths.iter().filter_map(|w| core_work_path(w).ok()).collect(),
        default_mode: match i.default_mode {
            meninx_proto::WorkMode::Worktrees => meninx_core::WorkMode::Worktrees,
            meninx_proto::WorkMode::Original => meninx_core::WorkMode::Original,
            meninx_proto::WorkMode::Path => meninx_core::WorkMode::Path,
            meninx_proto::WorkMode::Ssh => meninx_core::WorkMode::Ssh,
            meninx_proto::WorkMode::SessionFolder => meninx_core::WorkMode::SessionFolder,
        },
        default_path: i.default_path.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()),
        default_ssh_host: i.default_ssh_host.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()),
        default_ssh_path: i.default_ssh_path.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()),
        created_at: i.created_at,
        bot: i.bot.map(bot_from_info),
    }
}

// --- user terminals (Hermes Desk's `main/terminals.ts`)

/// The sessions' user terminals: kept while the server runs.
#[derive(Default)]
struct UTerms {
    /// Last number given to a terminal (ids stay unique while the server runs).
    seq: u64,
    list: Vec<UTermEntry>,
}

struct UTermEntry {
    id: String,
    session: String,
    title: String,
    command: String,
    /// How it is (re)started.
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    /// The shell's name for numbering shells (`None` for a command).
    shell: Option<String>,
    /// Started elevated (`program` is gsudo / sudo).
    admin: bool,
    host: Arc<TermHost>,
}

/// What `uterm.open` asks for.
struct OpenArgs {
    session: String,
    repo: Option<String>,
    folder: Option<String>,
    command: Option<String>,
    title: Option<String>,
    shell: Option<String>,
    /// 공용: the folder to start in.
    start: Option<String>,
    /// Any folder to start in, ahead of the above (a widget's `term.open`, `docs/widgets.md`).
    dir: Option<PathBuf>,
    /// Run elevated ([`elevator`]).
    admin: bool,
}

/// A shell user terminals can run.
struct Shell {
    id: String,
    name: String,
    program: PathBuf,
    /// Arguments of an interactive shell.
    args: Vec<String>,
    /// Arguments before a command line it runs (`-c`, `-Command`, ...).
    run: Vec<String>,
}

/// What [`elevator`] found: the program, or that one has to be set up first.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Elevator {
    Ready(PathBuf),
    NeedsSetup,
}

/// The program that starts a shell elevated inside the terminal's own console (Windows):
/// gsudo when installed, else Windows' sudo when it is on in inline mode (Settings → For
/// developers; its other modes open a new window or take no input). `None` on other systems.
fn elevator() -> Option<Elevator> {
    if !cfg!(windows) {
        return None;
    }
    if let Some(p) = meninx_core::which("gsudo") {
        return Some(Elevator::Ready(p));
    }
    let sudo = std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("sudo.exe"))
        .filter(|p| p.is_file());
    Some(match sudo {
        Some(p) if windows_sudo_mode() == Some(3) => Elevator::Ready(p),
        _ => Elevator::NeedsSetup,
    })
}

/// Windows' sudo mode (`HKLM\...\CurrentVersion\Sudo` value `Enabled`: 0 off, 1 new window,
/// 2 input disabled, 3 inline), read with `reg.exe` (no console window).
fn windows_sudo_mode() -> Option<u32> {
    let mut cmd = std::process::Command::new("reg");
    cmd.args([
        "query",
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Sudo",
        "/v",
        "Enabled",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    parse_sudo_mode(&String::from_utf8_lossy(&out.stdout))
}

/// The `Enabled` value in `reg query`'s output (`    Enabled    REG_DWORD    0x3`).
fn parse_sudo_mode(out: &str) -> Option<u32> {
    out.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        if w.next()? != "Enabled" || w.next()? != "REG_DWORD" {
            return None;
        }
        u32::from_str_radix(w.next()?.trim_start_matches("0x"), 16).ok()
    })
}

/// Whether `shell` can be opened elevated, given [`elevator`]'s answer. WSL is left out:
/// elevating `wsl.exe` does not make its Linux user root.
fn shell_elevation(shell: &Shell, elevator: Option<&Elevator>) -> meninx_proto::Elevation {
    use meninx_proto::Elevation;
    match elevator {
        _ if shell.id == "wsl" => Elevation::Unsupported,
        None => Elevation::Unsupported,
        Some(Elevator::Ready(_)) => Elevation::Available,
        Some(Elevator::NeedsSetup) => Elevation::NeedsSetup,
    }
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

/// The shells of this computer, the default first (Desk's `main/shells.ts`): on Windows
/// PowerShell 7, Windows PowerShell, Command Prompt, Git Bash and WSL when installed; elsewhere
/// the login shell (`$SHELL`) and the other shells of `/etc/shells`.
fn shells() -> Vec<Shell> {
    let mut out: Vec<Shell> = Vec::new();
    if cfg!(windows) {
        if let Some(p) = meninx_core::which("pwsh") {
            out.push(Shell {
                id: "pwsh".into(),
                name: "PowerShell 7".into(),
                program: p,
                args: strings(&["-NoLogo"]),
                run: strings(&["-NoLogo", "-Command"]),
            });
        }
        if let Some(p) = meninx_core::which("powershell") {
            out.push(Shell {
                id: "powershell".into(),
                name: "Windows PowerShell".into(),
                program: p,
                args: strings(&["-NoLogo"]),
                run: strings(&["-NoLogo", "-Command"]),
            });
        }
        if let Some(p) = std::env::var_os("COMSPEC")
            .map(PathBuf::from)
            .or_else(|| meninx_core::which("cmd"))
        {
            out.push(Shell {
                id: "cmd".into(),
                name: "Command Prompt".into(),
                program: p,
                args: Vec::new(),
                run: strings(&["/C"]),
            });
        }
        // Git for Windows: <git>\cmd\git.exe -> <git>\bin\bash.exe.
        let git_bash = meninx_core::which("git")
            .and_then(|g| g.parent()?.parent().map(|d| d.join("bin").join("bash.exe")))
            .filter(|p| p.is_file())
            .or_else(|| {
                let p = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
                p.is_file().then_some(p)
            });
        if let Some(p) = git_bash {
            out.push(Shell {
                id: "git-bash".into(),
                name: "Git Bash".into(),
                program: p,
                args: strings(&["--login", "-i"]),
                run: strings(&["--login", "-c"]),
            });
        }
        if let Some(p) = meninx_core::which("wsl") {
            out.push(Shell {
                id: "wsl".into(),
                name: "WSL".into(),
                program: p,
                args: Vec::new(),
                run: strings(&["-e", "sh", "-lc"]),
            });
        }
        return out;
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(s) = std::env::var_os("SHELL").map(PathBuf::from) {
        paths.push(s);
    }
    if let Ok(text) = std::fs::read_to_string("/etc/shells") {
        paths.extend(
            text.lines()
                .map(str::trim)
                .filter(|l| l.starts_with('/'))
                .map(PathBuf::from),
        );
    }
    paths.push(PathBuf::from("/bin/sh"));
    for p in paths {
        let Some(id) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if !p.is_file() || out.iter().any(|s| s.id == id) {
            continue;
        }
        out.push(Shell {
            name: id.clone(),
            id,
            program: p,
            args: strings(&["-l"]),
            run: strings(&["-lc"]),
        });
    }
    out
}

impl UserCtx {
    /// The terminal behind a `term.*` id: a user terminal, else a session.
    pub fn term_host(&self, id: &str) -> Result<Arc<TermHost>, ProtoError> {
        if let Some(h) = self.uterm_host(id) {
            return Ok(h);
        }
        // See `term_write`: the session store only for a session without a host yet.
        if let Some(h) = self.existing_host(id) {
            return Ok(h);
        }
        let s = self.resolve_session(id)?;
        Ok(self.host(&s))
    }

    fn uterm_host(&self, id: &str) -> Option<Arc<TermHost>> {
        let u = self.uterms.lock().unwrap();
        u.list.iter().find(|t| t.id == id).map(|t| t.host.clone())
    }

    fn uterm_info(t: &UTermEntry) -> UserTerm {
        UserTerm {
            id: t.id.clone(),
            session: t.session.clone(),
            title: t.title.clone(),
            command: t.command.clone(),
            cwd: t.cwd.display().to_string(),
            state: t.host.state(),
            end: t.host.end(),
            admin: t.admin,
        }
    }

    /// Start (or restart) a user terminal's process; when it exits, a line saying so is added
    /// to its output (Desk's `[종료됨: code N]`; terminal content is not translated).
    fn uterm_spawn(
        &self,
        session: &str,
        host: &Arc<TermHost>,
        program: &std::path::Path,
        args: &[String],
        cwd: &std::path::Path,
    ) -> Result<(), ProtoError> {
        // Programs that open a browser (`gh auth login`) open a tab of the window instead.
        let env = self.bridge.browser_env(session);
        host.start(|cols, rows| {
            self.runner.spawn_pty(
                &self.user,
                &SpawnSpec {
                    program: program.to_path_buf(),
                    args: args.to_vec(),
                    cwd: cwd.to_path_buf(),
                    env: env.clone(),
                    env_remove: Vec::new(),
                    cols,
                    rows,
                },
            )
        })?;
        let mut state = host.subscribe_state();
        let host = host.clone();
        tokio::runtime::Handle::current().spawn(async move {
            while state.changed().await.is_ok() {
                let s = *state.borrow();
                if let SessionState::Exited(code) = s {
                    let code = code.map_or_else(|| "?".to_owned(), |c| c.to_string());
                    let line = format!("\r\n\x1b[90m[exited: code {code}]\x1b[0m\r\n");
                    host.ingest(line.as_bytes());
                    break;
                }
            }
        });
        Ok(())
    }

    fn uterm_open(&self, a: OpenArgs) -> Result<UserTerm, ProtoError> {
        let OpenArgs {
            session,
            repo,
            folder,
            command,
            title,
            shell,
            start,
            dir,
            admin,
        } = a;
        let session = session.as_str();
        // An empty session: a 공용 terminal (no session; starts in the home folder).
        let s = if session.is_empty() {
            None
        } else {
            Some(self.resolve_session(session)?)
        };
        // A terminal in a remote folder: `ssh -t <host>` there (`docs/ssh-workspace.md`); the
        // local process runs in the session folder. Without a folder named: the session's
        // first remote folder when it has nothing on this machine (an SSH-only session).
        let remote = match (&s, &dir) {
            (Some(s), None) => match repo.as_deref() {
                Some(r) => s.remote_by_key(r),
                None if s.worktrees.is_empty() && s.work_dirs().is_empty() => s.remote(),
                None => None,
            }
            .map(|r| (r.host.to_owned(), r.path.to_owned(), r.via.is_some())),
            _ => None,
        };
        if let (Some((host, path, behind)), Some(s)) = (&remote, &s) {
            let folder = match folder.as_deref().filter(|f| !f.is_empty()) {
                Some(f) => crate::remote::join(path, &normalize_rel(f)?),
                None => path.clone(),
            };
            return self.uterm_open_ssh(s, host, &folder, *behind, command, title);
        }
        let cwd = match (&dir, &repo) {
            (Some(d), _) => {
                if !d.is_dir() {
                    return Err(ProtoError::new("fs-not-found").arg("path", d.display().to_string()));
                }
                d.clone()
            }
            (None, Some(r)) => {
                let j = self.worktree_root(session, r)?.2;
                match folder.as_deref().filter(|f| !f.is_empty()) {
                    Some(f) => j.resolve(f)?,
                    None => j.root().to_path_buf(),
                }
            }
            (None, None) => match &s {
                Some(s) => s.root.clone(),
                // 공용: the folder picked for it, else the home folder.
                None => match start.as_deref().filter(|p| !p.trim().is_empty()) {
                    Some(p) => crate::jail::canonicalize(std::path::Path::new(p.trim()))
                        .ok()
                        .filter(|p| p.is_dir())
                        .ok_or_else(|| ProtoError::new("fs-not-found").arg("path", p))?,
                    None => home_dir().unwrap_or_else(|| PathBuf::from(".")),
                },
            },
        };
        let all = shells();
        let sh = shell
            .as_deref()
            .and_then(|id| all.iter().find(|s| s.id == id))
            .or_else(|| all.first())
            .ok_or_else(|| ProtoError::new("uterm-no-shell"))?;
        let (program, shell, shell_name) = (sh.program.clone(), sh.id.clone(), sh.name.clone());
        let command = command.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
        let args: Vec<String> = match &command {
            Some(c) => sh.run.iter().cloned().chain([c.clone()]).collect(),
            None => sh.args.clone(),
        };
        // 관리자: the shell started by gsudo / Windows' sudo, which asks UAC and runs it in
        // this terminal's console. 다시 실행 keeps `program` and so asks again.
        let (program, args) = if admin {
            let el = elevator();
            match (shell_elevation(sh, el.as_ref()), el) {
                (meninx_proto::Elevation::Available, Some(Elevator::Ready(e))) => {
                    (e, [program.display().to_string()].into_iter().chain(args).collect())
                }
                _ => {
                    return Err(ProtoError::new("uterm-admin-unavailable").arg("shell", shell_name.as_str()));
                }
            }
        } else {
            (program, args)
        };
        let mut u = self.uterms.lock().unwrap();
        u.seq += 1;
        let id = match &s {
            Some(s) => format!("{}:t{}", s.id, u.seq),
            None => format!("g:t{}", u.seq),
        };
        let title = title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| match &command {
                Some(c) => c.clone(),
                None => {
                    let n = u
                        .list
                        .iter()
                        .filter(|t| {
                            t.session == session && t.shell.as_deref() == Some(shell.as_str())
                        })
                        .count();
                    format!("{shell_name} {}", n + 1)
                }
            });
        let host = TermHost::with_scrollback(&id, DEFAULT_COLS, DEFAULT_ROWS, self.events.clone(), terminals::SCROLLBACK);
        self.uterm_spawn(session, &host, &program, &args, &cwd)?;
        let entry = UTermEntry {
            id: id.clone(),
            session: session.to_owned(),
            title,
            command: command.clone().unwrap_or_else(|| shell.clone()),
            program,
            args,
            cwd,
            shell: command.is_none().then_some(shell),
            admin,
            host,
        };
        let info = Self::uterm_info(&entry);
        u.list.push(entry);
        drop(u);
        // A terminal id given again (after a restart) is a new terminal: no grants carry over.
        self.approvals_forget_target(&id);
        self.audit("uterm.open", &format!("{id} {}", info.command));
        self.notify(Notify::UTermsChanged {
            session: session.to_owned(),
        });
        Ok(info)
    }

    /// A user terminal of 원격(SSH) session `s`: `ssh -t <host>` that changes to `folder` and
    /// starts the login shell there, or runs `command`. ssh asks its questions (host key,
    /// password) in the terminal itself.
    fn uterm_open_ssh(
        &self,
        s: &Session,
        host: &str,
        folder: &str,
        behind_prefix: bool,
        command: Option<String>,
        title: Option<String>,
    ) -> Result<UserTerm, ProtoError> {
        let program = meninx_core::launch::which("ssh").ok_or_else(|| ProtoError::new("ssh-missing"))?;
        let command = command.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
        // 들어가기 (`docs/via.md`): the session's folder is behind a prefix, not on the host;
        // its terminal is the host's own shell, in the login folder.
        let cd = if behind_prefix { String::new() } else { format!("cd {} && ", crate::remote::sh_quote(folder)) };
        let line = match &command {
            Some(c) => format!("{cd}{c}"),
            None => format!("{cd}exec \"${{SHELL:-/bin/sh}}\" -l"),
        };
        let mut args: Vec<String> = Vec::new();
        if let Some(f) = std::env::var_os("MENINX_SSH_CONFIG").filter(|v| !v.is_empty()) {
            args.extend(["-F".to_owned(), f.to_string_lossy().into_owned()]);
        }
        args.extend(["-t".to_owned(), "--".to_owned(), host.to_owned(), line]);
        let session = s.id.as_str();
        let mut u = self.uterms.lock().unwrap();
        u.seq += 1;
        let id = format!("{}:t{}", s.id, u.seq);
        let title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| match &command {
            Some(c) => c.clone(),
            None => {
                let n = u
                    .list
                    .iter()
                    .filter(|t| t.session == session && t.shell.as_deref() == Some("ssh"))
                    .count();
                format!("{host} {}", n + 1)
            }
        });
        let host_term = TermHost::with_scrollback(&id, DEFAULT_COLS, DEFAULT_ROWS, self.events.clone(), terminals::SCROLLBACK);
        self.uterm_spawn(session, &host_term, &program, &args, &s.root)?;
        let entry = UTermEntry {
            id: id.clone(),
            session: session.to_owned(),
            title,
            command: command.clone().unwrap_or_else(|| format!("ssh {host}")),
            program,
            args,
            cwd: s.root.clone(),
            shell: command.is_none().then(|| "ssh".to_owned()),
            admin: false,
            host: host_term,
        };
        let info = Self::uterm_info(&entry);
        u.list.push(entry);
        drop(u);
        self.approvals_forget_target(&id);
        self.audit("uterm.open", &format!("{id} {}", info.command));
        self.notify(Notify::UTermsChanged {
            session: session.to_owned(),
        });
        Ok(info)
    }

    fn uterm_find(&self, id: &str) -> Result<(String, Arc<TermHost>), ProtoError> {
        let u = self.uterms.lock().unwrap();
        u.list
            .iter()
            .find(|t| t.id == id)
            .map(|t| (t.session.clone(), t.host.clone()))
            .ok_or_else(|| ProtoError::new("uterm-not-found").arg("id", id))
    }

    /// Stop and forget the user terminals of `session` (it is being deleted).
    fn uterm_remove_session(&self, session: &str) {
        let gone: Vec<UTermEntry> = {
            let mut u = self.uterms.lock().unwrap();
            let (gone, keep) = std::mem::take(&mut u.list)
                .into_iter()
                .partition(|t| t.session == session);
            u.list = keep;
            gone
        };
        for t in gone {
            t.host.kill();
        }
    }

    /// Kill every user terminal (server shutdown).
    fn uterm_kill_all(&self) {
        for t in &self.uterms.lock().unwrap().list {
            if t.host.is_running() {
                t.host.kill();
            }
        }
    }

    /// `uterm.*` requests.
    /// `attach.put`: store (a piece of) an attachment under the session's data folder.
    fn attach_put(
        &self,
        session: &str,
        name: &str,
        upload: Option<&str>,
        data: &[u8],
    ) -> Result<Response, ProtoError> {
        use std::io::Write as _;
        let s = self.resolve_session(session)?;
        let too_large =
            || ProtoError::new("attach-too-large").arg("max", (meninx_proto::ATTACH_MAX >> 20).to_string());
        if data.len() > meninx_proto::ATTACH_CHUNK {
            return Err(too_large());
        }
        let dir = self.paths.session_dir(&s.id.to_string()).join("attachments");
        let io = |e: std::io::Error| ProtoError::new("io").arg("detail", e.to_string());
        std::fs::create_dir_all(&dir).map_err(io)?;
        let (file_name, mut file) = match upload {
            None => {
                let name = unique_name(&dir, &attachment_name(name));
                let f = std::fs::File::create(dir.join(&name)).map_err(io)?;
                (name, f)
            }
            Some(n) => {
                // Only a name this folder handed out (no separators, existing).
                if attachment_name(n) != n || !dir.join(n).is_file() {
                    return Err(ProtoError::new("attach-not-found").arg("name", n));
                }
                let f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(dir.join(n))
                    .map_err(io)?;
                (n.to_owned(), f)
            }
        };
        file.write_all(data).map_err(io)?;
        let path = dir.join(&file_name);
        if file.metadata().map(|m| m.len()).unwrap_or(0) > meninx_proto::ATTACH_MAX {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(too_large());
        }
        if upload.is_none() {
            self.audit("attach.put", &format!("{session}/{file_name}"));
        }
        Ok(Response::AttachPath {
            name: file_name,
            path: path.display().to_string(),
        })
    }

    fn handle_uterm(&self, req: Request) -> Result<Response, ProtoError> {
        match req {
            Request::UTermOpen {
                session,
                repo,
                folder,
                command,
                title,
                shell,
                cwd,
                admin,
            } => self
                .uterm_open(OpenArgs {
                    session,
                    repo,
                    folder,
                    command,
                    title,
                    shell,
                    start: cwd,
                    dir: None,
                    admin,
                })
                .map(Response::UTerm),
            Request::UTermShells => {
                let el = elevator();
                Ok(Response::Shells(
                    shells()
                        .into_iter()
                        .map(|s| meninx_proto::ShellInfo {
                            admin: shell_elevation(&s, el.as_ref()),
                            id: s.id,
                            name: s.name,
                            path: s.program.display().to_string(),
                        })
                        .collect(),
                ))
            }
            Request::UTermPorts { session } => {
                let mut roots: Vec<u32> = Vec::new();
                if !session.is_empty() {
                    let s = self.resolve_session(&session)?;
                    roots.extend(self.existing_host(s.id.as_str()).and_then(|h| h.pid()));
                }
                roots.extend(
                    self.uterms
                        .lock()
                        .unwrap()
                        .list
                        .iter()
                        .filter(|t| t.session == session)
                        .filter_map(|t| t.host.pid()),
                );
                Ok(Response::Ports(crate::ports::under(&roots)))
            }
            Request::UTermList { session } => {
                if !session.is_empty() {
                    self.resolve_session(&session)?;
                }
                let u = self.uterms.lock().unwrap();
                Ok(Response::UTerms(
                    u.list
                        .iter()
                        .filter(|t| t.session == session)
                        .map(Self::uterm_info)
                        .collect(),
                ))
            }
            Request::UTermStop { id } => {
                let (_, host) = self.uterm_find(&id)?;
                if host.is_running() {
                    self.audit("uterm.stop", &id);
                    host.kill();
                }
                Ok(Response::Unit)
            }
            Request::UTermRerun { id } => {
                let (session, program, args, cwd, host) = {
                    let u = self.uterms.lock().unwrap();
                    let t = u
                        .list
                        .iter()
                        .find(|t| t.id == id)
                        .ok_or_else(|| ProtoError::new("uterm-not-found").arg("id", &id))?;
                    (t.session.clone(), t.program.clone(), t.args.clone(), t.cwd.clone(), t.host.clone())
                };
                if !host.is_running() {
                    self.audit("uterm.rerun", &id);
                    self.uterm_spawn(&session, &host, &program, &args, &cwd)?;
                }
                Ok(Response::Unit)
            }
            Request::UTermRemove { id } => {
                let (session, host) = self.uterm_find(&id)?;
                host.kill();
                self.uterms.lock().unwrap().list.retain(|t| t.id != id);
                self.approvals_forget_target(&id);
                self.audit("uterm.remove", &id);
                self.notify(Notify::UTermsChanged { session });
                Ok(Response::Unit)
            }
            _ => Err(ProtoError::new("bad-request")),
        }
    }
}

/// A safe file name for an attachment: the last component of `name`, characters Windows
/// forbids replaced with `_`, "attachment" when nothing is left.
pub(crate) fn attachment_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last
        .chars()
        .map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_matches('.').to_owned();
    if clean.is_empty() {
        "attachment".into()
    } else {
        clean
    }
}

/// `name` in `dir`, or `stem-2.ext`, `stem-3.ext`, ... when it is taken.
pub(crate) fn unique_name(dir: &std::path::Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_owned();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|n| format!("{stem}-{n}{ext}"))
        .find(|c| !dir.join(c).exists())
        .expect("a free name")
}

#[cfg(test)]
mod attach_tests {
    use super::*;

    #[test]
    fn attachment_names() {
        assert_eq!(attachment_name(r"C:\shots\a b.png"), "a b.png");
        assert_eq!(attachment_name("../../evil.txt"), "evil.txt");
        assert_eq!(attachment_name("a:b?.png"), "a_b_.png");
        assert_eq!(attachment_name(".."), "attachment");
        assert_eq!(attachment_name(""), "attachment");
        let t = std::env::temp_dir().join(format!("meninx-attach-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("x.png"), "").unwrap();
        std::fs::write(t.join("x-2.png"), "").unwrap();
        assert_eq!(unique_name(&t, "x.png"), "x-3.png");
        assert_eq!(unique_name(&t, "y"), "y");
        let _ = std::fs::remove_dir_all(&t);
    }
}

#[cfg(test)]
mod elevation_tests {
    use super::*;
    use meninx_proto::Elevation;

    #[test]
    fn sudo_mode_from_reg_output() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Sudo\r\n    Enabled    REG_DWORD    0x3\r\n\r\n";
        assert_eq!(parse_sudo_mode(out), Some(3));
        assert_eq!(parse_sudo_mode("    Enabled    REG_DWORD    0x1"), Some(1));
        assert_eq!(parse_sudo_mode("    Other    REG_DWORD    0x3"), None);
        assert_eq!(parse_sudo_mode(""), None);
    }

    #[test]
    fn shell_elevation_by_shell_and_elevator() {
        let sh = |id: &str| Shell {
            id: id.into(),
            name: id.into(),
            program: PathBuf::from(id),
            args: Vec::new(),
            run: Vec::new(),
        };
        let ready = Elevator::Ready(PathBuf::from("gsudo.exe"));
        assert_eq!(shell_elevation(&sh("pwsh"), Some(&ready)), Elevation::Available);
        assert_eq!(shell_elevation(&sh("cmd"), Some(&Elevator::NeedsSetup)), Elevation::NeedsSetup);
        assert_eq!(shell_elevation(&sh("wsl"), Some(&ready)), Elevation::Unsupported);
        assert_eq!(shell_elevation(&sh("zsh"), None), Elevation::Unsupported);
    }
}

/// [`meninx_agents::Usage`] on the wire.
fn usage_info(u: meninx_agents::Usage) -> meninx_proto::UsageInfo {
    use meninx_agents::UsageProblem as P;
    use meninx_proto::UsageProblemInfo as I;
    meninx_proto::UsageInfo {
        plan: u.plan,
        windows: u
            .windows
            .into_iter()
            .map(|w| meninx_proto::UsageWindowInfo {
                minutes: w.minutes,
                model: w.model,
                used_percent: w.used_percent.round().clamp(0.0, 100.0) as u8,
                resets_at: w.resets_at,
            })
            .collect(),
        tokens: u.tokens.map(|t| meninx_proto::TokenUsageInfo {
            input: t.input,
            output: t.output,
            cache_read: t.cache_read,
            cache_write: t.cache_write,
            hours: t.hours,
        }),
        as_of: u.as_of,
        fetched_at: meninx_agents::usage::now_secs(),
        problem: u.problem.map(|p| match p {
            P::LoggedOut => I::LoggedOut,
            P::Expired => I::Expired,
            P::NoData => I::NoData,
            P::Unavailable => I::Unavailable,
            P::Failed(d) => I::Failed(d),
        }),
    }
}

/// A bot profile's settings as the protocol shows them (`session`: filled in by
/// `UserCtx::with_bot_session`).
fn bot_info(b: &meninx_core::BotSettings) -> meninx_proto::BotInfo {
    meninx_proto::BotInfo {
        avatar: b.avatar.clone(),
        color: b.color.clone(),
        provider: b.provider.clone(),
        account: b.account.clone(),
        autostart: b.autostart,
        write_policy: match b.write_policy {
            meninx_core::BotWritePolicy::Ask => meninx_proto::BotWritePolicy::Ask,
            meninx_core::BotWritePolicy::ReadOnly => meninx_proto::BotWritePolicy::ReadOnly,
            meninx_core::BotWritePolicy::Allow => meninx_proto::BotWritePolicy::Allow,
        },
        session: None,
        signals: meninx_proto::BotSignalsInfo {
            answer_done: b.signals.answer_done,
            needs_input: b.signals.needs_input,
            exited: b.signals.exited,
            pr: b.signals.pr,
            lifecycle: b.signals.lifecycle,
            git: b.signals.git,
            terminals: b.signals.terminals,
            stuck_minutes: b.signals.stuck_minutes,
            all_sessions: b.signals.all_sessions,
            every_minutes: b.signals.every_minutes,
            daily_at: b.signals.daily_at,
        },
        // The rest of it: `UserCtx::with_bot_session`.
        hook: Box::new(meninx_proto::BotHookInfo {
            command: b.hook.command.clone(),
            tick: b.hook.tick,
            ..Default::default()
        }),
    }
}

fn bot_from_info(b: meninx_proto::BotInfo) -> meninx_core::BotSettings {
    let none_if_empty = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    meninx_core::BotSettings {
        avatar: b.avatar.trim().to_owned(),
        color: b.color.trim().to_owned(),
        purpose: String::new(),
        provider: b.provider.trim().to_owned(),
        account: none_if_empty(b.account),
        autostart: b.autostart,
        write_policy: match b.write_policy {
            meninx_proto::BotWritePolicy::Ask => meninx_core::BotWritePolicy::Ask,
            meninx_proto::BotWritePolicy::ReadOnly => meninx_core::BotWritePolicy::ReadOnly,
            meninx_proto::BotWritePolicy::Allow => meninx_core::BotWritePolicy::Allow,
        },
        signals: meninx_core::BotSignals {
            answer_done: b.signals.answer_done,
            needs_input: b.signals.needs_input,
            exited: b.signals.exited,
            pr: b.signals.pr,
            lifecycle: b.signals.lifecycle,
            git: b.signals.git,
            terminals: b.signals.terminals,
            stuck_minutes: b.signals.stuck_minutes.min(meninx_core::signal::MAX_EVERY_MINUTES),
            all_sessions: b.signals.all_sessions,
            every_minutes: b.signals.every_minutes.min(meninx_core::signal::MAX_EVERY_MINUTES),
            daily_at: b.signals.daily_at.map(|m| m % 1440),
        },
        hook: meninx_core::BotHook {
            command: b.hook.command.trim().chars().filter(|c| !c.is_control()).take(1000).collect(),
            tick: b.hook.tick,
        },
    }
}
