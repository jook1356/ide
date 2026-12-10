//! The 부모 세션으로 묶기 dialog's session list: which sessions it offers, how each works and
//! the search box's filter. Pure functions so they are unit-tested apart from the view.

use meninx_client::{SessionInfo, SessionKind, SessionMode};

/// From this many offered sessions on, the dialog shows a search box and the checked sessions
/// as chips above the (scrolling) list, like the new-session dialog's repositories
/// ([`crate::new_session_repos::SEARCH_MIN_REPOS`]).
pub const SEARCH_MIN_SESSIONS: usize = crate::new_session_repos::SEARCH_MIN_REPOS;

/// The search box's match: every whitespace-separated word of `query` occurs in the session's
/// title or in one of its repositories' names, ignoring case. An empty query matches every
/// session.
pub fn matches(query: &str, session: &SessionInfo) -> bool {
    let title = session.title.to_lowercase();
    let repos: Vec<String> = session.repos.iter().map(|r| r.name.to_lowercase()).collect();
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .all(|w| title.contains(&w) || repos.iter().any(|r| r.contains(&w)))
}

/// Whether `session` can be grouped at all (its parent aside): an agent session of any 작업 방식
/// (워크트리, 원본 레포, 지정 경로, 원격(SSH)), not a bot or a login terminal.
pub fn groupable(session: &SessionInfo) -> bool {
    session.kind == SessionKind::Agent && session.mode != SessionMode::Bot
}

/// The 작업 방식 a session is shown with in the list (the new-session dialog's words).
pub fn kind_label(session: &SessionInfo) -> String {
    use crate::i18n::tr;
    match session.mode {
        SessionMode::Workspace | SessionMode::Bot => tr::session_kind_worktrees(),
        SessionMode::OriginalRepo => tr::session_kind_original(),
        SessionMode::Path if session.remote.is_some() => tr::session_kind_ssh(),
        SessionMode::Path if session.folder_only => tr::session_kind_none(),
        SessionMode::Path => tr::session_kind_path(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, title: &str, repos: &[(&str, &str)]) -> SessionInfo {
        let mut s: SessionInfo = serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "kind": "Agent", "provider": "shell", "account": null,
            "configuration": "", "mode": "Workspace", "root": "", "repos": [],
            "created_at": 0, "last_active": 0, "state": "Stopped",
            "term_title": "", "term_end": 0,
        }))
        .unwrap();
        s.repos = repos
            .iter()
            .map(|(r, base)| {
                serde_json::from_value(serde_json::json!({
                    "repo": r, "name": format!("{r}-name"), "folder": r, "path": "",
                    "branch": "", "base": base,
                }))
                .unwrap()
            })
            .collect();
        s
    }

    #[test]
    fn matches_title_and_repo_names() {
        let s = session("a", "Fix Scroll", &[("ide", "main"), ("web", "main")]);
        assert!(matches("", &s));
        assert!(matches("  ", &s));
        assert!(matches("scroll", &s));
        assert!(matches("WEB-name", &s));
        assert!(matches("fix ide", &s), "each word in the title or a repo name");
        assert!(!matches("fix api", &s));
    }

    #[test]
    fn every_agent_session_can_be_grouped() {
        let w = session("w", "W", &[("ide", "main")]);
        let mut o = session("o", "O", &[("ide", "")]);
        o.mode = SessionMode::OriginalRepo;
        let mut d = session("d", "D", &[]);
        d.mode = SessionMode::Path;
        assert!(groupable(&w) && groupable(&o) && groupable(&d));
        let mut bot = d.clone();
        bot.mode = SessionMode::Bot;
        assert!(!groupable(&bot));
        let mut login = w.clone();
        login.kind = SessionKind::Login;
        assert!(!groupable(&login));
    }
}
