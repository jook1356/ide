//! Bots (Orca's sidebar Bots, `docs/bots.md`): agent sessions without a workspace of their own.
//! A bot's cwd is the parent folder of every session workspace (`<data>/workspaces/`), so it
//! reads all of them; its related sessions are every other agent session (it lists, reads,
//! messages and waits for them over the agent bridge) and the sessions it starts are its
//! workers ([`Session::bot`]). Writing into other sessions' folders is not its own area: the
//! write guard asks the user. Its own files (notes, memory) go in [`bot_home`].

use std::path::PathBuf;

use crate::error::Result;
use crate::paths::{Paths, ensure_dir};
use crate::session::{AutoTitle, Session, SessionId, SessionMode, SessionTarget};

/// Input of [`create_bot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBot {
    /// Provider, account and configuration.
    pub target: SessionTarget,
    /// Display name; empty = `"<provider_name> bot"` (then renamed from its first task like
    /// other sessions).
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

/// `sessions/<id>/home`: a bot's own folder (notes, memory, scratch files), free to write and
/// removed with the bot.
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
/// the shared folder: a `CLAUDE.md` there would reach every session below it). `None` for
/// sessions that are not bots.
pub fn bot_guidance(paths: &Paths, s: &Session) -> Option<String> {
    if !s.is_bot() {
        return None;
    }
    let slash = |p: PathBuf| p.display().to_string().replace('\\', "/");
    let root = slash(s.root.clone());
    let home = slash(bot_home(paths, s.id.as_str()));
    Some(format!(
        "# Meninx bot \"{title}\" ({id})\n\n\
         You are a bot in Meninx: an agent that is not tied to one workspace. Your working folder \
         is `{root}`, the folder that holds the workspace of every Meninx session: each \
         subfolder `<session-id>/` is one session's workspace, with one git worktree per \
         repository (branch `meninx/<session-id>`). The `CLAUDE.md` / `AGENTS.md` in those \
         folders are the rules of that session's agent, not yours.\n\n\
         Rules:\n\
         - Read anything under `{root}` freely (files, `git log`, `git diff`, searches) to \
         answer questions and keep track of the work across sessions.\n\
         - Your own folder is `{home}`: keep notes, memory, plans and reports there (write \
         freely).\n\
         - Changing files or running git commands that write in another session's workspace is \
         not your area: Meninx asks the user each time. Prefer asking that session's agent to \
         make the change with meninx_send_to_session.\n\
         - The repositories' original checkouts are never changed.\n\n\
         Working with sessions (Meninx bridge tools):\n\
         - meninx_list_related_sessions lists every session (id, title, activity, repositories, \
         folders); the sessions you started are marked as your workers.\n\
         - meninx_read_session reads a session's recent conversation, meninx_terminal_list / \
         meninx_terminal_read its terminals.\n\
         - meninx_send_to_session gives any session a message or a task; meninx_wait_session \
         waits until they are done.\n\
         - meninx_create_child_session starts a new worker session with its own workspace: \
         `repos` are names of registered repositories (default: none, an empty workspace). \
         It shows under you in the Meninx sidebar.\n",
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
        let g = bot_guidance(&paths, &s).unwrap();
        assert!(g.contains(&s.root.display().to_string().replace('\\', "/")));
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
}
