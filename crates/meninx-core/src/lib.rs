//! Accounts, configurations, sessions, git worktrees and launch helpers. UI-free.
//!
//! Typical server flow:
//! ```no_run
//! use meninx_core::*;
//! # fn main() -> Result<()> {
//! let paths = Paths::from_env()?;
//! migrate_profiles(&paths)?; // legacy profiles -> accounts + configurations
//! let configs = ConfigurationStore::open(&paths)?;
//! let mut repos = RepoStore::open(&paths)?;
//! let mut sessions = SessionStore::open(&paths)?;
//! let repo = repos.register("C:/src/my-repo".as_ref(), false)?;
//! let req = NewSession {
//!     target: SessionTarget {
//!         provider: "shell".into(),
//!         account: None,
//!         configuration: configs.list()[0].slug.clone(),
//!     },
//!     title: String::new(),
//!     provider_name: "Shell".into(),
//!     repos: vec![repo.id.clone()],
//!     originals: Vec::new(),
//!     work_paths: Vec::new(),
//!     refresh_base: true, // 기준 브랜치 최신화
//!     background: false,
//!     bases: Default::default(),
//! };
//! // The precheck resolves the agent program before anything is created.
//! let (session, _failures, _plans) = create_session(&paths, &repos, &req, |_planned| Ok(()))?;
//! sessions.upsert(session.clone())?;
//! // `meninx-agents` turns (session, account, configuration) into a `LaunchSpec`.
//! // ... later: stop the process, then
//! remove_session_files(&paths, &session, &repos, true, true)?;
//! sessions.remove(&session.id)?;
//! # Ok(()) }
//! ```

pub mod account;
pub mod approval;
pub mod auto_answer;
pub mod background;
pub mod base;
pub mod bot;
pub mod configuration;
pub mod error;
pub mod family;
pub mod handoff;
pub mod launch;
pub mod login_env;
pub mod memory;
pub mod migrate;
pub mod ops;
pub mod paths;
pub mod canvas;
pub mod profile_files;
pub mod profile_history;
pub mod prompts;
pub mod registry;
pub mod renderer;
pub mod repo;
pub mod secret_crypt;
pub mod secrets;
pub mod session;
pub mod signal;
pub mod signal_hook;
pub mod skill;
pub mod slug;
pub mod ssh_recent;
pub mod via;
pub mod widget;
pub mod workspace;
pub mod worktree;
pub mod write_guard;

pub use account::{Account, AccountStore};
pub use configuration::{
    COMMON_CONFIGURATION, Configuration, ConfigurationStore, DEFAULT_CONFIGURATION, McpServer, SkillRef, WorkMode,
    validate_mcp_name,
};
pub use error::{Error, ErrorMessage, IoAction, NameRule, Result};
pub use launch::{
    LaunchEnv, LaunchSpec, is_batch_file, resolve_program, shell_program, which, which_in,
    wrap_batch_file,
};
pub use migrate::{MigrationReport, migrate_profiles};
pub use ops::{create_login_session, remove_session_dir};
pub use signal::BotSignals;
pub use signal_hook::BotHook;
pub use bot::{BotSettings, BotWritePolicy, NewBot, bot_guidance, bot_home, bots_root, create_bot};
pub use base::{BasePlan, BaseBranchRule, BaseRuleResult, repo_default_base, short_branch};
pub use registry::{BaseBranch, RegisteredRepo, RepoId, RepoStore, detect_base};
pub use workspace::{
    NewSession, PENDING_MARKER, RepoFailure, add_work_path, add_worktree, attach_original, attach_repo, attach_repo_pending,
    create_session, detach_repo, is_managed_path, pin_session_bases,
    remove_session_files, session_guidance, set_session_base, write_pending_marker,
};
pub use profile_history::{ChangeNote, ChangeSource, HistoryEntry};
pub use paths::{DATA_DIR_ENV, Paths, TempDir, ensure_dir, now_unix, read_json, write_json};
pub use repo::{GitOutput, Repo, git_raw, same_path};
pub use session::{
    AutoTitle,
    LegacyWorkPath, PendingWorktree, PreviousConversation, RemoteTarget, Session, SessionId, SessionKind, SessionMode, SessionStatus, SessionStore,
    SessionTarget, SessionWorktree, WorkPath, pc_roots, remote_key, valid_ssh_target, work_dir_key,
};
pub use skill::{SKILL_FILE, SkillEntry};
pub use via::{ViaEntry, ViaRoot, ViaRunner, via_key};
pub use slug::{slugify, validate_slug};
// --- pull requests and agent prompts
pub use prompts::{commit_prompt, pr_file_path, pr_prompt};
pub use worktree::{BRANCH_PREFIX, Worktree, WorktreeInfo, worktree_exists};
