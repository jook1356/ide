//! Write guard (`docs/write-guard.md`): an agent writes freely only inside its session (the
//! session folder, its worktrees on their own branch, the repository's current branch for
//! original-repo sessions, its scratch and account folders). Every other folder needs the
//! user's approval, per folder and kind of write (`file`, `git push`, `git worktree`, ...),
//! through the approval system (`docs/approvals.md`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use meninx_core::write_guard::{Need, Scope, ScopeRepo, Write, needs, shell_writes};
use meninx_core::{Session, SessionKind};
use meninx_proto::AgentHookEvent;

use super::{UserCtx, home_dir};

/// The capability of writing a folder outside the session.
pub(crate) const CAP_WRITE: &str = "folder.write";

/// The folder as shown and kept (forward slashes).
fn folder_key(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

impl UserCtx {
    /// Whether `s`'s writes go unguarded because its provider's hooks need an account
    /// integration that is not in place (missing or outdated; without an account, that of the
    /// CLI's default config home).
    /// Providers that inject their hooks per session, or have none, are not reported here.
    pub(crate) fn unguarded(&self, s: &Session) -> bool {
        use meninx_agents::IntegrationStatus as S;
        if s.kind != SessionKind::Agent {
            return false;
        }
        let Ok(p) = self.provider(&s.provider) else {
            return false;
        };
        let caps = p.hook_caps();
        if !p.capabilities().integration
            || !p.integration_hooks()
            || (caps.guard_edits == meninx_agents::Support::Unsupported
                && caps.guard_shell == meninx_agents::Support::Unsupported)
        {
            return false;
        }
        let targets = self.integration_targets();
        if targets.program.is_none() {
            // No bridge: no hooks for any provider.
            return false;
        }
        // No account: the integration of the CLI's default config home.
        let acct = match &s.account {
            Some(slug) => match self.accounts.lock().unwrap().get(&s.provider, slug).cloned() {
                Some(a) => Some(a),
                None => return false,
            },
            None => None,
        };
        matches!(p.integration_status(acct.as_ref(), &targets), S::Missing | S::Outdated)
    }

    /// Where `s` writes without asking.
    fn write_scope(&self, s: &Session) -> Scope {
        let repos = self.repos.lock().unwrap().clone();
        // A bot's cwd holds every session's workspace (`docs/bots.md`): only its own folder
        // (under `sessions/<id>`, below) is free, unless its profile allows writing there.
        let bot_allows = s.is_bot()
            && self
                .bot_settings(s)
                .is_some_and(|b| b.write_policy == meninx_core::BotWritePolicy::Allow);
        let mut free: Vec<PathBuf> = vec![
            if s.is_bot() && !bot_allows {
                meninx_core::bot_home(&self.paths, s.id.as_str())
            } else {
                s.root.clone()
            },
            self.paths.session_dir(s.id.as_str()),
            // The agents' own state (memory, plans, settings) lives in their account folders.
            self.paths.root().join("accounts"),
            std::env::temp_dir(),
        ];
        if s.account.is_none()
            && let Ok(p) = self.provider(&s.provider)
        {
            // No account: the CLI keeps its state in its default config home.
            free.extend(p.default_state_dirs());
        }
        // A 지정 경로 session writes freely under its work folder (every drive for this PC).
        free.extend(s.work_dirs());
        let mut scope_repos = Vec::new();
        for w in &s.worktrees {
            if !w.path.starts_with(&s.root) {
                // A repository outside the session folder.
                free.push(w.path.clone());
            }
            scope_repos.push(ScopeRepo {
                path: w.path.clone(),
                // An original repository is worked on on whatever branch it has.
                branch: (s.is_workspace() && !w.original).then(|| w.branch.clone()),
                repo_path: repos.get(&w.repo).map_or_else(|| w.path.clone(), |r| r.path.clone()),
            });
        }
        Scope {
            free,
            repos: scope_repos,
        }
    }

    /// The writes of a tool call that leave `s`'s scope (blocking: git and the disk).
    fn write_needs(&self, s: &Session, event: &AgentHookEvent) -> Vec<Need> {
        let writes: Vec<Write> = match event {
            AgentHookEvent::PreEdit { paths, .. } => paths
                .iter()
                .map(|p| {
                    let p = Path::new(p);
                    Write::Path(if p.is_absolute() { p.to_path_buf() } else { s.root.join(p) })
                })
                .collect(),
            AgentHookEvent::PreShell { command, cwd, .. } => {
                let cwd = cwd.as_deref().map(PathBuf::from).unwrap_or_else(|| s.root.clone());
                shell_writes(command, Some(&cwd), home_dir().as_deref())
            }
            _ => return Vec::new(),
        };
        if writes.is_empty() {
            return Vec::new();
        }
        needs(&self.write_scope(s), &writes)
    }

    /// The write guard of a tool hook: `Some(reason)` refuses the tool call. Writes outside
    /// the session ask the user per folder (a kept grant on the folder or one above answers).
    pub(crate) async fn write_refusal(self: &Arc<Self>, session: &str, event: &AgentHookEvent) -> Option<String> {
        let s = self.resolve_session(session).ok()?;
        if s.kind != SessionKind::Agent {
            return None;
        }
        let (this, ev, sc) = (self.clone(), event.clone(), s.clone());
        let found = tokio::task::spawn_blocking(move || this.write_needs(&sc, &ev))
            .await
            .unwrap_or_default();
        // A read-only bot (`docs/bots.md`) is refused without a question.
        let read_only = s.is_bot()
            && self
                .bot_settings(&s)
                .is_some_and(|b| b.write_policy == meninx_core::BotWritePolicy::ReadOnly);
        if read_only && let Some(n) = found.first() {
            self.audit("agent.write_refused", &format!("{session} {} (read-only bot)", folder_key(&n.folder)));
            return Some(format!(
                "Meninx refused this: this bot is read-only in other sessions' workspaces ({what}); \
                 it writes only in `{home}`. Do not work around this with other commands or tools: \
                 ask that session's agent to make the change (`{send}`).",
                what = n.what.replace('\n', "; "),
                home = folder_key(&meninx_core::bot_home(&self.paths, s.id.as_str())),
                send = crate::bridge::TOOL_SEND,
            ));
        }
        for n in found {
            if self
                .grants
                .lock()
                .unwrap()
                .allows_folder(CAP_WRITE, session, &n.folder, &n.action)
            {
                continue;
            }
            let folder = folder_key(&n.folder);
            if let Err(why) = self.approve_action(session, CAP_WRITE, &folder, &n.action, &n.what).await {
                self.audit("agent.write_refused", &format!("{session} {folder}"));
                if s.is_bot() {
                    return Some(format!(
                        "Meninx refused this: it writes outside this bot's own folder ({what}). A \
                         bot reads every session's workspace but writes freely only in `{home}`; \
                         writing in a session's workspace needs the user's approval for the \
                         folder `{folder}`, and {why}. Do not work around this with other \
                         commands or tools: ask that session's agent to make the change \
                         (`{send}`), or tell the user what you wanted to do there and why.",
                        what = n.what.replace('\n', "; "),
                        home = folder_key(&meninx_core::bot_home(&self.paths, s.id.as_str())),
                        send = crate::bridge::TOOL_SEND,
                    ));
                }
                return Some(format!(
                    "Meninx refused this: it writes outside this session ({what}). This session may \
                     write freely only inside its workspace `{root}` and on its own branches; \
                     anything else (another checkout, another branch such as main, another \
                     folder) needs the user's approval for the folder `{folder}`, and {why}. Do \
                     not work around this with other commands or tools: tell the user what you \
                     wanted to do there and why, and let them do it or approve it. Work that \
                     needs its own checkout or branch belongs in a child session \
                     (`{child}`), never in a worktree or clone you create yourself.",
                    what = n.what.replace('\n', "; "),
                    root = folder_key(&s.root),
                    child = crate::bridge::TOOL_CREATE_CHILD,
                ));
            }
        }
        None
    }
}
