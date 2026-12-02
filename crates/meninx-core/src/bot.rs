//! Bots (Orca's sidebar Bots, `docs/bots.md`). A bot is a profile of the bot kind
//! ([`crate::Configuration::bot`] = its [`BotSettings`]: face, what it does, its agent, its
//! write policy, its workers' defaults) plus at most one session in [`SessionMode::Bot`] that
//! runs it. That session has no workspace of its own: its cwd is the parent folder of every
//! session workspace (`<data>/workspaces/`), so it reads all of them; its related sessions are
//! every other agent session (it lists, reads, messages and waits for them over the agent
//! bridge) and the sessions it starts are its workers ([`Session::bot`]). Its lasting memory is
//! the profile's memory; [`bot_home`] holds scratch files of the current session.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::paths::{Paths, ensure_dir};
use crate::registry::RepoId;
use crate::session::{AutoTitle, Session, SessionId, SessionMode, SessionTarget};

/// What a bot may do in other sessions' workspaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotWritePolicy {
    /// The write guard asks the user per folder and kind of write.
    #[default]
    Ask,
    /// Never: writes outside its own folder are refused without asking.
    ReadOnly,
    /// Freely, like its own folder.
    Allow,
}

/// The bot part of a bot profile (`profile.json` `bot`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotSettings {
    /// Its face: one emoji (empty = picked from the name, [`default_avatar`]).
    #[serde(default)]
    pub avatar: String,
    /// What it does (its job, in the user's words): first in its guidance.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub purpose: String,
    /// The agent it runs (provider id).
    #[serde(default)]
    pub provider: String,
    /// Account slug of that provider (`None` = the CLI's own login).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Started when the server starts (the app opens), resuming its conversation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub autostart: bool,
    /// Writes in other sessions' workspaces.
    #[serde(default)]
    pub write_policy: BotWritePolicy,
    /// Profile of the worker sessions it starts (`None` = the first ordinary profile).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_configuration: Option<String>,
    /// Agent of its workers (`None` = its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_provider: Option<String>,
    /// Repositories its workers get when it names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worker_repos: Vec<RepoId>,
}

/// The faces offered for bots.
pub const AVATARS: &[&str] = &[
    "🦉", "🐙", "🌱", "🔭", "🦊", "🐝", "🧭", "🐋", "🦔", "🛰️", "🍀", "🔥",
];

/// A face for a bot named `name` (stable: the same name, the same face).
pub fn default_avatar(name: &str) -> &'static str {
    let sum = name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
    AVATARS[sum % AVATARS.len()]
}

/// Input of [`create_bot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBot {
    /// Provider, account and configuration (the bot profile).
    pub target: SessionTarget,
    /// Display name (the profile's name); empty = `"<provider_name> bot"`.
    pub title: String,
    /// Provider display name for the default title.
    pub provider_name: String,
}

/// The folder every bot works in: `<data>/workspaces/` (absolute), the parent of every
/// session workspace.
pub fn bots_root(paths: &Paths) -> PathBuf {
    let p = paths.workspaces_dir();
    std::path::absolute(&p).unwrap_or(p)
}

/// `sessions/<id>/home`: a bot session's own folder (scratch files, drafts), free to write and
/// removed with the session.
pub fn bot_home(paths: &Paths, id: &str) -> PathBuf {
    let p = paths.session_dir(id).join("home");
    std::path::absolute(&p).unwrap_or(p)
}

/// A new bot session (not saved; the caller stores it). `precheck` runs before anything is
/// created on disk (e.g. to resolve the agent program).
pub fn create_bot(
    paths: &Paths,
    req: &NewBot,
    precheck: impl FnOnce(&Session) -> Result<()>,
) -> Result<Session> {
    let id = SessionId::new();
    let title = match req.title.trim() {
        "" => format!("{} bot", req.provider_name),
        t => t.to_owned(),
    };
    let mut s = Session::new(id, title, req.target.clone(), SessionMode::Bot, bots_root(paths));
    if req.title.trim().is_empty() {
        s.auto_title = AutoTitle::Pending;
    }
    precheck(&s)?;
    ensure_dir(&s.root)?;
    ensure_dir(&bot_home(paths, s.id.as_str()))?;
    Ok(s)
}

/// The bot's guidance (given through the provider's instructions mechanism, never written into
/// the shared folder: a `CLAUDE.md` there would reach every session below it). `settings`: its
/// profile's bot part. `None` for sessions that are not bots.
pub fn bot_guidance(paths: &Paths, s: &Session, settings: Option<&BotSettings>) -> Option<String> {
    if !s.is_bot() {
        return None;
    }
    let slash = |p: PathBuf| p.display().to_string().replace('\\', "/");
    let root = slash(s.root.clone());
    let home = slash(bot_home(paths, s.id.as_str()));
    let purpose = settings
        .map(|b| b.purpose.trim())
        .filter(|p| !p.is_empty())
        .map(|p| format!("## Your job\n\n{p}\n\n"))
        .unwrap_or_default();
    let writes = match settings.map(|b| b.write_policy).unwrap_or_default() {
        BotWritePolicy::Ask => {
            "- Changing files or running git commands that write in another session's \
             workspace is not your area: Meninx asks the user each time. Prefer asking that \
             session's agent to make the change with meninx_send_to_session."
        }
        BotWritePolicy::ReadOnly => {
            "- You never change files or run git commands that write in another session's \
             workspace (Meninx refuses them): ask that session's agent to make the change with \
             meninx_send_to_session."
        }
        BotWritePolicy::Allow => {
            "- The user allows you to change files in the sessions' workspaces. Still prefer \
             asking a session's agent with meninx_send_to_session while it is working there, so \
             you do not edit the same files at once."
        }
    };
    Some(format!(
        "# Meninx bot \"{title}\" ({id})\n\n\
         {purpose}\
         ## Where you work\n\n\
         You are a bot in Meninx: an agent that is not tied to one workspace. Your working folder \
         is `{root}`, the folder that holds the workspace of every Meninx session: each \
         subfolder `<session-id>/` is one session's workspace, with one git worktree per \
         repository (branch `meninx/<session-id>`). The `CLAUDE.md` / `AGENTS.md` in those \
         folders are the rules of that session's agent, not yours.\n\n\
         Rules:\n\
         - Read anything under `{root}` freely (files, `git log`, `git diff`, searches) to \
         answer questions and keep track of the work across sessions.\n\
         {writes}\n\
         - Your scratch folder is `{home}` (drafts, reports; write freely). What you must \
         remember beyond this conversation goes in your profile's memory (meninx_profile_edit, \
         `memory/<topic>.md`): it stays when your conversation is replaced.\n\
         - The repositories' original checkouts are never changed.\n\n\
         Working with sessions (Meninx bridge tools):\n\
         - meninx_list_related_sessions lists every session (id, title, activity, repositories, \
         folders); the sessions you started are marked as your workers.\n\
         - meninx_read_session reads a session's recent conversation, meninx_terminal_list / \
         meninx_terminal_read its terminals.\n\
         - meninx_send_to_session gives any session a message or a task; meninx_wait_session \
         waits until they are done.\n\
         - meninx_create_child_session starts a new worker session with its own workspace: \
         `repos` are names of registered repositories (default: your profile's worker \
         repositories). It shows under you in the Meninx sidebar.\n",
        title = s.title,
        id = s.id,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> SessionTarget {
        SessionTarget {
            provider: "shell".into(),
            account: None,
            configuration: "default".into(),
        }
    }

    #[test]
    fn bot_runs_in_the_workspaces_folder() {
        let t = crate::paths::test_util::TempDir::new("bot-create");
        let paths = Paths::new(t.0.join("data"));
        let req = NewBot {
            target: target(),
            title: String::new(),
            provider_name: "Shell".into(),
        };
        let s = create_bot(&paths, &req, |_| Ok(())).unwrap();
        assert!(s.is_bot());
        assert!(!s.is_workspace());
        assert!(s.worktrees.is_empty());
        assert!(crate::repo::same_path(&s.root, &paths.workspaces_dir()));
        assert!(s.root.is_dir());
        assert!(bot_home(&paths, s.id.as_str()).is_dir());
        assert_eq!(s.title, "Shell bot");
        assert_eq!(s.auto_title, AutoTitle::Pending);
        let g = bot_guidance(&paths, &s, None).unwrap();
        assert!(g.contains(&s.root.display().to_string().replace('\\', "/")));
        assert!(!g.contains("Your job"));
        let settings = BotSettings {
            purpose: "Review every open PR.".into(),
            write_policy: BotWritePolicy::ReadOnly,
            ..Default::default()
        };
        let g = bot_guidance(&paths, &s, Some(&settings)).unwrap();
        assert!(g.contains("## Your job\n\nReview every open PR."));
        assert!(g.contains("Meninx refuses them"));
        // A failing precheck leaves nothing behind.
        let t2 = crate::paths::test_util::TempDir::new("bot-precheck");
        let paths2 = Paths::new(t2.0.join("data"));
        assert!(create_bot(&paths2, &req, |_| Err(crate::Error::FamilyTooDeep)).is_err());
        assert!(!paths2.workspaces_dir().exists());
    }

    #[test]
    fn deleting_a_bot_keeps_the_workspaces() {
        let t = crate::paths::test_util::TempDir::new("bot-delete");
        let paths = Paths::new(t.0.join("data"));
        let req = NewBot {
            target: target(),
            title: "Watcher".into(),
            provider_name: "Shell".into(),
        };
        let s = create_bot(&paths, &req, |_| Ok(())).unwrap();
        let other = paths.workspace_dir("someone");
        ensure_dir(&other).unwrap();
        let repos = crate::RepoStore::open(&paths).unwrap();
        crate::remove_session_files(&paths, &s, &repos, true).unwrap();
        assert!(other.is_dir());
        assert!(s.root.is_dir());
        assert!(!bot_home(&paths, s.id.as_str()).exists());
    }

    #[test]
    fn settings_round_trip_and_faces() {
        let b = BotSettings {
            avatar: "🦉".into(),
            provider: "claude".into(),
            write_policy: BotWritePolicy::Allow,
            ..Default::default()
        };
        let json = serde_json::to_string(&b).unwrap();
        assert!(json.contains("\"write_policy\":\"allow\"") && !json.contains("purpose"));
        assert_eq!(serde_json::from_str::<BotSettings>(&json).unwrap(), b);
        assert_eq!(serde_json::from_str::<BotSettings>("{}").unwrap(), BotSettings::default());
        assert_eq!(default_avatar("Watcher"), default_avatar("Watcher"));
        assert!(AVATARS.contains(&default_avatar("")));
    }
}
