//! The explorer follows the tab in use and the server knows what the app shows
//! (`docs/open-file.md`):
//!
//! - **Auto reveal**: when the tab in use (the shown tab of the window used last, the app
//!   window's pane or a detached window) becomes a file of the root the explorer shows, the
//!   tree expands to it, selects it and scrolls it into view ([`ServerApp::follow_active`],
//!   after every update). Whether the side panel is shown, or shows another tab, does not
//!   matter: the selection is kept right, nothing is opened. A file of another repository or
//!   entered root does **not** switch the explorer's root: that root is also the one of 변경
//!   사항, 히스토리 and the commit footer (and an entered root hides them), which must not
//!   change under the user because a tab was clicked or an agent showed a file. The file is
//!   revealed when the user picks its root.
//! - **`meninx_open_file`** ([`ServerApp::agent_open_file`]): the session's agent shows a
//!   file; the server resolved it to a root and a path. Opened like the agent's other tabs
//!   (`tab_place.rs`: no window raised, the keyboard stays where it is).
//! - **`ui.report`** ([`ServerApp::report_ui`]): what this app shows (the selected session,
//!   its tab in use, the explorer's selection) is sent when it changed, after a pause.

use std::time::Duration;

use iced::Task;
use meninx_client::{UiEntry, UiState, UiTab, UiTabKind};

use crate::app::{Message, ServerApp};
use crate::detail::{FileItem, Item, ItemKey, qualify, split_q};
use crate::detail_hosts::{Entry, Host};
use crate::pc::Pc;
use crate::tab_place::Opener;

/// How long the shown state must rest before it is reported (a moving cursor, a selection
/// growing by clicks).
const REPORT_PAUSE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone)]
pub enum FollowMsg {
    /// The pause after a change ended: report what is shown now.
    Report,
    /// `ui.report` of connection `.0` (its `link_gen`) answered.
    Reported(u64, UiState, bool),
}

/// What [`ServerApp::report_ui`] keeps.
#[derive(Debug, Default)]
pub struct UiReport {
    /// The state the server has (of connection `link`).
    sent: Option<UiState>,
    link: u64,
    /// A [`FollowMsg::Report`] is on its way.
    waiting: bool,
    /// A report is being sent.
    sending: bool,
}

impl ServerApp {
    /// The tab in use: the shown tab of the window used last.
    fn tab_in_use(&self) -> Option<Entry> {
        let e = match self.ui_host {
            Host::Main => self.area_active(Host::Main),
            Host::Win(n) => self.win_active(n),
        };
        e.filter(|(_, k)| *k != ItemKey::Nothing)
    }

    /// The folder owner of the session the explorer shows.
    fn explorer_owner(&self) -> Option<String> {
        self.selected.as_deref().map(|s| self.workspace_owner(s))
    }

    /// The explorer follows the tab in use (after every update): a change to a file of the
    /// shown root reveals it there.
    pub(crate) fn follow_active(&mut self, pc: &mut Pc) -> Task<Message> {
        // Offline nothing can be listed: tried again once connected.
        if !self.loaded || self.online().is_none() {
            return Task::none();
        }
        // With the root the explorer shows: picking a file's root reveals it there.
        let shown = self.explorer_owner().and_then(|o| self.detail(&o).map(|d| d.repo.clone())).unwrap_or_default();
        let now = self.tab_in_use().map(|e| (e, shown));
        if now == self.follow_last {
            return Task::none();
        }
        self.follow_last = now.clone();
        let Some(((owner, ItemKey::File(path)), _)) = now else {
            return Task::none();
        };
        if self.explorer_owner().as_deref() != Some(owner.as_str()) {
            return Task::none();
        }
        self.follow_file(pc, &owner, &path)
    }

    /// Select `path` ([`qualify`]d) in the explorer of `sid` when its root is the shown one,
    /// expanding (and listing) its folders: [`ServerApp::tree_reveal`] without switching the
    /// root, clearing Explore's search or scrolling a row that is in view.
    pub(crate) fn follow_file(&mut self, pc: &mut Pc, sid: &str, path: &str) -> Task<Message> {
        let (repo, rel) = split_q(path);
        let Some(d) = self.detail_mut(sid) else {
            return Task::none();
        };
        if repo.is_empty() || d.repo != repo {
            return Task::none();
        }
        // Already the selection and a shown row (a click in the tree opened it): as it is.
        if d.tree.selected() == Some(rel) && d.tree.selected_paths().len() == 1 && d.tree.row_of(rel).is_some() {
            return Task::none();
        }
        let (task, events) = d.tree.follow(rel);
        // Folders on the way are listed first: scrolled to when its row is there.
        d.reveal_pending = d.tree.row_of(rel).is_none().then(|| path.to_owned());
        crate::script::log(&format!("explorer {sid}: follows {path}"));
        let sid2 = sid.to_owned();
        let mut tasks = vec![task.map(move |m| crate::detail::msg(&sid2, crate::detail::DetailMsg::Tree(m)))];
        for ev in events {
            tasks.push(self.on_tree_event(pc, sid, ev));
        }
        Task::batch(tasks)
    }

    /// The agent's `meninx_open_file` (the server checked the file): `root` is a repo or an
    /// entered root of the session, `path` root-relative.
    pub(crate) fn agent_open_file(&mut self, pc: &mut Pc, request: u64, session: String, args: &serde_json::Value) -> Task<Message> {
        let text = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let num = |k: &str| args.get(k).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        crate::script::log(&format!("agent {session}: open file {args}"));
        let (root, path, line, column) = (text("root"), text("path"), num("line"), num("column"));
        let owner = self.workspace_owner(&session);
        let known = self.live(&owner).is_some_and(|l| {
            l.info.repos.iter().any(|r| r.repo == root) || l.info.via_roots.iter().any(|r| r.key == root)
        });
        let result = if self.live(&session).is_none() {
            Err("this session is not open in the Meninx window".to_owned())
        } else if !known || path.is_empty() {
            Err("this Meninx window does not show that folder of the session (yet): try again".to_owned())
        } else {
            Ok(())
        };
        if let Err(why) = result {
            return self.reply_open_file(request, Err(why));
        }
        let q = qualify(&root, &path);
        let key = ItemKey::File(q.clone());
        let quiet = pc.prefs.tab_place.no_raise;
        let d = self.detail_mut(&owner).expect("session");
        let new = d.item(&key).is_none();
        if new {
            d.items.push((key.clone(), Item::File(FileItem::new(&q))));
        }
        if let Some(f) = d.file_mut(&q) {
            match (&mut f.view, line) {
                (_, 0) => {}
                (Some(v), _) => v.place_cursor(line, column.max(1)),
                (None, _) => f.pending_goto = Some((line, column.max(1))),
            }
            // Loaded without taking the keyboard (the user may be typing elsewhere).
            f.quiet = f.view.is_none() && quiet;
        }
        self.persist_detail(&owner);
        pc.prefs.page = crate::ui_state::Page::Work;
        self.new_menu = false;
        // Shown where it is (a new one: the app window's pane), as the agent's other tabs.
        let show = self.show_opened(pc, &Opener::Agent, &owner, key.clone());
        let load = self.ensure_loaded(&owner, &key);
        let synced = self.sync_detail(pc);
        // The agent showed it: revealed in the explorer even when another window is in use.
        let reveal = if self.explorer_owner().as_deref() == Some(owner.as_str()) {
            self.follow_file(pc, &owner, &q)
        } else {
            Task::none()
        };
        let how = if new { "opened" } else { "shown" };
        Task::batch([show, load, synced, reveal, self.reply_open_file(request, Ok(how.to_owned()))])
    }

    fn reply_open_file(&self, request: u64, result: Result<String, String>) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(
            async move {
                let _ = c.agent_reply(request, result).await;
            },
            |_| (),
        )
        .discard()
    }

    /// What this app shows now.
    pub(crate) fn ui_state(&self) -> UiState {
        let Some(sid) = self.selected.clone().filter(|s| self.live(s).is_some()) else {
            return UiState::default();
        };
        let owner = self.workspace_owner(&sid);
        let tab = self
            .tab_in_use()
            // Another session's 공통 tab shown here is not this session's.
            .filter(|(o, _)| o.is_empty() || *o == owner)
            .and_then(|(o, k)| self.ui_tab(&o, &k));
        let (explorer_root, selected) = match self.detail(&owner) {
            Some(d) => {
                let selected = d
                    .tree
                    .selected_paths()
                    .into_iter()
                    .take(meninx_proto::UI_SELECTED_MAX)
                    .map(|p| UiEntry {
                        dir: d.tree.is_dir(&p),
                        path: p,
                    })
                    .collect();
                (d.repo.clone(), selected)
            }
            None => Default::default(),
        };
        UiState {
            session: Some(sid),
            tab,
            explorer_root,
            selected,
        }
    }

    fn ui_tab(&self, owner: &str, k: &ItemKey) -> Option<UiTab> {
        let at = |kind: UiTabKind, q: &str| {
            let (root, path) = split_q(q);
            UiTab {
                kind,
                root: root.to_owned(),
                path: path.to_owned(),
                ..Default::default()
            }
        };
        Some(match k {
            ItemKey::Nothing => return None,
            ItemKey::File(q) => {
                let mut t = at(UiTabKind::File, q);
                if let Some(v) = self.detail(owner).and_then(|d| d.file(q)).and_then(|f| f.view.as_ref()) {
                    let (line, column) = v.cursor();
                    t.line = line as u32;
                    t.column = column as u32;
                    t.dirty = v.is_dirty();
                }
                t
            }
            ItemKey::Diff { path, .. } | ItemKey::Compare(path) => at(UiTabKind::Diff, path),
            ItemKey::Commit { repo, sha, path } => UiTab {
                kind: UiTabKind::Commit,
                root: repo.clone(),
                path: path.clone().unwrap_or_default(),
                id: sha.clone(),
                ..Default::default()
            },
            ItemKey::Terminal(id) => UiTab {
                kind: UiTabKind::Terminal,
                id: id.clone(),
                ..Default::default()
            },
            ItemKey::Browser(id) => {
                let b = self.browser_by_id(*id)?;
                let (kind, id) = match (&b.widget, &b.canvas) {
                    (Some(w), _) => (UiTabKind::Widget, w.id.clone()),
                    (_, Some(c)) => (UiTabKind::Canvas, c.id.clone()),
                    // A web page: its address stays here (reading pages is asked per site).
                    _ => (UiTabKind::Browser, String::new()),
                };
                UiTab {
                    kind,
                    id,
                    ..Default::default()
                }
            }
        })
    }

    /// Tell the server what this app shows when it changed (after every update): after
    /// [`REPORT_PAUSE`] without sending, one report at a time.
    pub(crate) fn report_ui(&mut self) -> Task<Message> {
        if !self.loaded || self.online().is_none() {
            return Task::none();
        }
        let r = &mut self.ui_report;
        if r.link != self.link_gen {
            // Another connection knows nothing yet.
            *r = UiReport {
                link: self.link_gen,
                ..Default::default()
            };
        }
        if self.ui_report.waiting || self.ui_report.sending {
            return Task::none();
        }
        let state = self.ui_state();
        match &self.ui_report.sent {
            Some(sent) if *sent == state => return Task::none(),
            // Nothing shown and nothing reported: nothing to say.
            None if state == UiState::default() => return Task::none(),
            _ => {}
        }
        self.ui_report.waiting = true;
        Task::perform(tokio::time::sleep(REPORT_PAUSE), |_| Message::Follow(FollowMsg::Report))
    }

    pub(crate) fn on_follow(&mut self, m: FollowMsg) -> Task<Message> {
        match m {
            FollowMsg::Report => {
                self.ui_report.waiting = false;
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let state = self.ui_state();
                if self.ui_report.link == self.link_gen && self.ui_report.sent.as_ref() == Some(&state) {
                    return Task::none();
                }
                self.ui_report.sending = true;
                let link = self.link_gen;
                crate::script::log(&format!("ui report: {state:?}"));
                Task::perform(
                    {
                        let state = state.clone();
                        async move { c.ui_report(state).await.is_ok() }
                    },
                    move |ok| Message::Follow(FollowMsg::Reported(link, state.clone(), ok)),
                )
            }
            FollowMsg::Reported(link, state, ok) => {
                if link == self.ui_report.link {
                    self.ui_report.sending = false;
                    // A failed one is sent again with the next change (or reconnect).
                    if ok {
                        self.ui_report.sent = Some(state);
                    }
                }
                Task::none()
            }
        }
    }
}
