//! Bots (Orca's sidebar Bots, `docs/bots.md`). A bot is a profile of the bot kind
//! ([`crate::Configuration::bot`] = its [`BotSettings`]: face, agent, write policy;
//! what it does is the profile's instructions) plus at most one session in [`SessionMode::Bot`] that
//! runs it. That session has no workspace of its own: its cwd is the parent folder of every
//! session workspace (`<data>/workspaces/`), so it reads all of them; its related sessions are
//! every other agent session (it lists, reads, messages and waits for them over the agent
//! bridge) and the sessions it starts are its workers ([`Session::bot`]). Its lasting memory is
//! the profile's memory; [`bot_home`] holds scratch files of the current session.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::paths::{Paths, ensure_dir};
use crate::session::{AutoTitle, Session, SessionId, SessionMode, SessionTarget};
use crate::signal::BotSignals;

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
    /// Its face: a Tabler icon of [`AVATARS`] (empty or unknown = picked from the name,
    /// [`default_avatar`]).
    #[serde(default)]
    pub avatar: String,
    /// The face's colour, one of [`AVATAR_COLORS`] (empty or unknown = from the name).
    #[serde(default)]
    pub color: String,
    /// Only read: what an earlier version kept as 'what it does'. Loading moves it to the front
    /// of the profile's instructions ([`crate::configuration`]), and it is never written.
    #[serde(default, skip_serializing)]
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
    /// What wakes it by itself ([`crate::signal`]).
    #[serde(default, skip_serializing_if = "no_signals")]
    pub signals: BotSignals,
    /// The user's own command that decides what the bot is told ([`crate::signal_hook`]).
    #[serde(default, skip_serializing_if = "no_hook")]
    pub hook: crate::signal_hook::BotHook,
}

fn no_hook(h: &crate::signal_hook::BotHook) -> bool {
    *h == crate::signal_hook::BotHook::default()
}

fn no_signals(s: &BotSignals) -> bool {
    *s == BotSignals::default()
}

/// The faces offered for bots: Tabler icon names (the app draws them, `icons.rs`).
pub const AVATARS: &[&str] = &[
    "robot", "message-chatbot", "brain", "sparkles", "eye", "telescope", "radar", "search",
    "bug", "shield-check", "git-pull-request", "code", "terminal-2", "flask", "rocket", "bolt",
    "book", "pencil", "clipboard-check", "list-check", "chart-bar", "bell", "mail", "calendar",
    "compass", "planet", "leaf", "flame", "feather", "ghost", "cat", "dog",
];

/// The colours of a face (the app maps them to its palette).
pub const AVATAR_COLORS: &[&str] = &["blue", "green", "amber", "red", "purple", "pink", "teal", "gray"];

fn name_hash(name: &str) -> usize {
    name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize))
}

/// A face for a bot named `name` (stable: the same name, the same face).
pub fn default_avatar(name: &str) -> &'static str {
    AVATARS[name_hash(name) % AVATARS.len()]
}

/// A face colour for a bot named `name` (stable).
pub fn default_color(name: &str) -> &'static str {
    AVATAR_COLORS[name_hash(name) / AVATARS.len() % AVATAR_COLORS.len()]
}

impl BotSettings {
    /// An empty or unknown face (e.g. an emoji of an earlier version) or colour gets the one
    /// picked from `name`.
    pub fn fill_face(&mut self, name: &str) {
        if !AVATARS.contains(&self.avatar.as_str()) {
            self.avatar = default_avatar(name).to_owned();
        }
        if !AVATAR_COLORS.contains(&self.color.as_str()) {
            self.color = default_color(name).to_owned();
        }
    }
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
    let signals = if settings.is_some_and(|b| b.signals.active() || b.hook.wakes()) {
        "\nSignals: Meninx wakes you by itself with a message that starts with `[Meninx] \
         Signals` (what happened in the sessions you watch, or your schedule). It comes from \
         Meninx, not from the user: do what your instructions say about it, and if nothing is \
         to do, answer with one short line.\n"
    } else {
        ""
    };
    Some(format!(
        "# Meninx bot \"{title}\" ({id})\n\n\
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
         - meninx_send_to_session gives any session a message or a task (a stopped session \
         is started by it and gets the message when ready); meninx_wait_session waits until \
         they are done; a message they send you comes in its result.\n\
         - meninx_create_child_session starts a new worker session with its own workspace: \
         `repos` are names of registered repositories (default none: an \
         empty workspace; pick them for the task). It shows under you in the Meninx sidebar.\n\
         {signals}",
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
        let settings = BotSettings {
            write_policy: BotWritePolicy::ReadOnly,
            ..Default::default()
        };
        let g = bot_guidance(&paths, &s, Some(&settings)).unwrap();
        assert!(g.contains("Meninx refuses them"));
        assert!(!g.contains("[Meninx] Signals"));
        let settings = BotSettings {
            signals: BotSignals { every_minutes: 30, ..Default::default() },
            ..Default::default()
        };
        assert!(bot_guidance(&paths, &s, Some(&settings)).unwrap().contains("[Meninx] Signals"));
        // A failing precheck leaves nothing behind.
        let t2 = crate::paths::test_util::TempDir::new("bot-precheck");
        let paths2 = Paths::new(t2.0.join("data"));
        assert!(create_bot(&paths2, &req, |_| Err(crate::Error::FamilyTooDeep)).is_err());
        assert!(!paths2.workspaces_dir().exists());
    }

    #[test]
    fn every_session_reaches_the_bots() {
        let t = crate::paths::test_util::TempDir::new("bot-related");
        let paths = Paths::new(t.0.join("data"));
        let req = NewBot {
            target: target(),
            title: "Watcher".into(),
            provider_name: "Shell".into(),
        };
        let bot = create_bot(&paths, &req, |_| Ok(())).unwrap();
        let plain = Session::new(SessionId::new(), "Plain", target(), SessionMode::Workspace, paths.workspace_dir("p"));
        let all = vec![bot.clone(), plain.clone()];
        // The bot reaches the session, and the session (not started by it) can report back.
        assert!(crate::family::related(&all, &bot).iter().any(|x| x.id == plain.id));
        assert!(crate::family::related(&all, &plain).iter().any(|x| x.id == bot.id));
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
        crate::remove_session_files(&paths, &s, &repos, true, true).unwrap();
        assert!(other.is_dir());
        assert!(s.root.is_dir());
        assert!(!bot_home(&paths, s.id.as_str()).exists());
    }

    #[test]
    fn settings_round_trip_and_faces() {
        let b = BotSettings {
            avatar: "eye".into(),
            color: "teal".into(),
            provider: "claude".into(),
            write_policy: BotWritePolicy::Allow,
            ..Default::default()
        };
        let json = serde_json::to_string(&b).unwrap();
        assert!(json.contains("\"write_policy\":\"allow\"") && !json.contains("purpose"));
        assert!(!json.contains("signals"));
        assert_eq!(serde_json::from_str::<BotSettings>(&json).unwrap(), b);
        let watching = BotSettings {
            signals: BotSignals { answer_done: true, all_sessions: true, ..Default::default() },
            ..b.clone()
        };
        let json = serde_json::to_string(&watching).unwrap();
        assert!(json.contains(r#""signals":{"answer_done":true,"all_sessions":true}"#));
        assert_eq!(serde_json::from_str::<BotSettings>(&json).unwrap(), watching);
        assert_eq!(serde_json::from_str::<BotSettings>("{}").unwrap(), BotSettings::default());
        assert_eq!(default_avatar("Watcher"), default_avatar("Watcher"));
        assert!(AVATARS.contains(&default_avatar("")) && AVATAR_COLORS.contains(&default_color("x")));
        // An earlier version's emoji face, and its purpose and worker defaults, still load.
        let mut old: BotSettings = serde_json::from_str(
            r#"{"avatar":"🦉","purpose":"Watch.","worker_repos":["0a1b2c3d"],"provider":"claude"}"#,
        )
        .unwrap();
        assert_eq!(old.purpose, "Watch.");
        old.fill_face("Watcher");
        assert_eq!((old.avatar.as_str(), old.color.as_str()), (default_avatar("Watcher"), default_color("Watcher")));
        assert!(!serde_json::to_string(&old).unwrap().contains("purpose"));
    }
}
