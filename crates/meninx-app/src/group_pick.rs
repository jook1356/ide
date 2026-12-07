//! The 부모 세션으로 묶기 dialog's session list: the search box's filter and which sessions
//! cannot join the checked ones. Pure functions so both are unit-tested apart from the view.

use meninx_client::SessionInfo;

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

/// A repository `session` has on another base branch than a checked session: grouping them is
/// refused (the server's `GroupBasesDiffer`: one base per repository).
pub struct BaseClash<'a> {
    /// The repository's name.
    pub name: &'a str,
    /// `session`'s base branch of it.
    pub base: &'a str,
    /// The checked session's.
    pub picked: &'a str,
}

/// Why `session` cannot join the checked sessions `picked`, if it cannot: the first of its
/// repositories that a checked session has on another base branch.
pub fn base_clash<'a>(
    picked: impl IntoIterator<Item = &'a SessionInfo> + Clone,
    session: &'a SessionInfo,
) -> Option<BaseClash<'a>> {
    session.repos.iter().find_map(|r| {
        picked
            .clone()
            .into_iter()
            .filter(|p| p.id != session.id)
            .flat_map(|p| &p.repos)
            .find(|p| p.repo == r.repo && p.base != r.base)
            .map(|p| BaseClash {
                name: &r.name,
                base: &r.base,
                picked: &p.base,
            })
    })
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
    fn clash_is_another_base_of_a_shared_repo() {
        let a = session("a", "A", &[("ide", "main")]);
        let b = session("b", "B", &[("ide", "main"), ("web", "dev")]);
        let c = session("c", "C", &[("web", "main"), ("ide", "release")]);
        let d = session("d", "D", &[("api", "dev")]);
        assert!(base_clash([], &c).is_none(), "nothing checked");
        assert!(base_clash([&a], &b).is_none(), "same base");
        assert!(base_clash([&a], &d).is_none(), "no repo in common");
        let x = base_clash([&a, &b], &c).unwrap();
        assert_eq!((x.name, x.base, x.picked), ("web-name", "main", "dev"), "its first clashing repo");
        let x = base_clash([&a], &c).unwrap();
        assert_eq!((x.name, x.base, x.picked), ("ide-name", "release", "main"));
        assert!(base_clash([&c], &c).is_none(), "not with itself");
    }
}
