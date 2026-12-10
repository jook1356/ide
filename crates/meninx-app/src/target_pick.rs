//! 작업 대상 선택 (`docs/work-targets.md`): one dialog, like the folder picker, listing the
//! registered repositories, the SSH hosts and this PC's folders in three sections, each row
//! with a checkbox on the right.
//!
//! - A repository is a tree: its checkbox is a worktree from the default base; opened, it shows
//!   "원본 그대로" and the base branches as radios (a repository is used one way only).
//! - A host is a tree like a drive: its checkbox is its home folder; opened, its folders.
//! - This PC: "이 PC 전체", then the home folder and the drives.
//! - A folder under a chosen folder is locked ("상위 폴더에 포함됨"); a folder that is a
//!   registered repository is chosen in the repositories section instead.
//!
//! Opened from the new-session dialog (the choice goes back into it) and from the session
//! settings (add only: what the session has is locked; 선택 adds the rest).

use std::collections::{BTreeMap, HashMap, HashSet};

use iced::widget::{Column, button, checkbox, column, container, radio, row, space, text, text_input};
use iced::{Alignment, Element, Fill, Task, Widget as _};
use meninx_client::{BrowseEntry, BrowseListing, ProtoError, TargetKind, WorkPath};
use meninx_views::scroll;

use crate::app::{Message, Modal, ServerApp};
use crate::i18n::{self, tr};
use crate::icons::{self, Icon};
use crate::style;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// Every list row is this tall (the section jumps scroll by rows).
const ROW_H: f32 = 30.0;
const LIST_ID: &str = "target-pick-list";
const QUERY_ID: &str = "target-pick-query";

/// How a repository is used: a worktree from a base branch (`None`: the repo's default) or
/// its own checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoUse {
    Worktree(Option<String>),
    Original,
}

/// A folder on an SSH host (`via`: behind a command prefix, e.g. inside a container).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshPick {
    pub host: String,
    /// Absolute; empty while the host's home folder is being looked up.
    pub path: String,
    pub via: Option<String>,
}

/// Chosen work targets (the new-session dialog keeps one; the picker edits a copy).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picked {
    /// Repository ids, in the order chosen.
    pub repos: Vec<(String, RepoUse)>,
    /// 이 PC 전체 (every drive).
    pub pc: bool,
    pub dirs: Vec<String>,
    pub ssh: Vec<SshPick>,
}

impl Picked {
    pub fn is_empty(&self) -> bool {
        self.repos.is_empty() && !self.pc && self.dirs.is_empty() && self.ssh.is_empty()
    }

    pub fn count(&self) -> usize {
        self.repos.len() + usize::from(self.pc) + self.dirs.len() + self.ssh.len()
    }

    pub fn repo(&self, id: &str) -> Option<&RepoUse> {
        self.repos.iter().find(|(r, _)| r == id).map(|(_, u)| u)
    }

    pub fn set_repo(&mut self, id: &str, u: Option<RepoUse>) {
        match (self.repos.iter_mut().find(|(r, _)| r == id), u) {
            (Some(slot), Some(u)) => slot.1 = u,
            (None, Some(u)) => self.repos.push((id.to_owned(), u)),
            (_, None) => self.repos.retain(|(r, _)| r != id),
        }
    }

    /// Repository ids used as worktrees.
    pub fn worktrees(&self) -> Vec<String> {
        self.repos.iter().filter(|(_, u)| matches!(u, RepoUse::Worktree(_))).map(|(r, _)| r.clone()).collect()
    }

    pub fn originals(&self) -> Vec<String> {
        self.repos.iter().filter(|(_, u)| *u == RepoUse::Original).map(|(r, _)| r.clone()).collect()
    }

    /// Base branches picked for worktrees (not the repo's default).
    pub fn bases(&self) -> BTreeMap<String, String> {
        self.repos
            .iter()
            .filter_map(|(r, u)| match u {
                RepoUse::Worktree(Some(b)) => Some((r.clone(), b.clone())),
                _ => None,
            })
            .collect()
    }

    /// The folders, as `NewSession::work_paths` / `session.add_targets` take them.
    pub fn work_paths(&self) -> Vec<WorkPath> {
        let mut v = Vec::new();
        if self.pc {
            v.push(WorkPath::Pc);
        }
        v.extend(self.dirs.iter().map(|d| WorkPath::Dir(d.clone())));
        v.extend(self.ssh.iter().map(|s| WorkPath::Ssh { host: s.host.clone(), path: s.path.clone(), via: s.via.clone() }));
        v
    }

    /// A host's home folder still being looked up.
    pub fn waiting(&self) -> bool {
        self.ssh.iter().any(|s| s.path.is_empty())
    }

    /// What a session has, as the picker locks it in add mode.
    pub fn of_session(info: &meninx_client::SessionInfo) -> Self {
        let mut p = Picked::default();
        for r in &info.repos {
            match r.kind {
                TargetKind::Worktree => p.repos.push((r.repo.clone(), RepoUse::Worktree(None))),
                TargetKind::Original => p.repos.push((r.repo.clone(), RepoUse::Original)),
                TargetKind::Dir => p.dirs.push(r.path.clone()),
                TargetKind::Remote => {
                    if let Some(t) = &r.remote {
                        p.ssh.push(SshPick { host: t.host.clone(), path: t.path.clone(), via: t.via.clone() });
                    }
                }
                TargetKind::SessionFolder => {}
            }
        }
        for id in &info.pending_repos {
            p.repos.push((id.clone(), RepoUse::Worktree(None)));
        }
        p
    }
}

/// Where the picker was opened from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TpFor {
    /// The new-session dialog (its [`Picked`] is edited).
    New,
    /// The session settings of a session: add only.
    Add(String),
}

/// A folder of this PC (`host: None`) or of an SSH host.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    pub host: Option<String>,
    pub path: String,
}

#[derive(Debug, Clone)]
pub enum Listing {
    Loading,
    Ready(Vec<BrowseEntry>, bool),
    Failed(String),
}

/// An openable row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    Repo(String),
    Host(String),
    Dir(Place),
}

pub struct TargetPickForm {
    pub purpose: TpFor,
    /// The dialog shown again when the picker closes.
    pub back: Option<Box<Modal>>,
    pub picked: Picked,
    /// Add mode: what the session has (checked, not changeable).
    pub locked: Picked,
    /// The input on top: a filter, or a path (Enter goes there).
    pub query: String,
    pub open: HashSet<Node>,
    /// Folded sections (repositories, SSH, local).
    pub folded: [bool; 3],
    pub only: bool,
    pub lists: HashMap<Place, Listing>,
    /// Each host's home folder (its row's checkbox).
    pub homes: HashMap<String, Result<String, String>>,
    /// Hosts typed in the input (`user@host:/path`), listed after the known ones.
    pub extra_hosts: Vec<String>,
    /// The folder a typed path went to: the list scrolls to it as its parents load.
    pub goto: Option<Place>,
    /// Where `goto`'s row was when the list was last built.
    pub goto_row: std::cell::Cell<Option<usize>>,
    pub busy: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TpMsg {
    Open(TpFor),
    Query(String),
    QuerySubmit,
    Toggle(Node),
    Fold(usize),
    Jump(usize),
    Only(bool),
    Repo(String, Option<RepoUse>),
    Pc(bool),
    Dir(String, bool),
    /// Host, folder (`""`: its home folder), on.
    Ssh(String, String, bool),
    Listed(Place, Result<BrowseListing, ProtoError>),
    Home(String, Result<BrowseListing, ProtoError>),
    /// "레포에서 고르기": filter the repositories by this repo's name.
    UseRepo(String),
    Confirm,
    Added(Result<(), ProtoError>),
    /// ✕ on a folder of the new-session dialog's list.
    RemoveNew(Chosen),
}

/// A folder chosen in the new-session dialog.
#[derive(Debug, Clone)]
pub enum Chosen {
    Pc,
    Dir(String),
    Ssh(usize),
}

fn tm(m: TpMsg) -> Message {
    Message::Target(m)
}

/// A path as compared: forward slashes, no trailing one, lowercase (Windows paths).
fn norm(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// Is `child` inside `parent` (not the same folder)?
fn under(child: &str, parent: &str) -> bool {
    let (c, p) = (norm(child), norm(parent));
    c != p && c.starts_with(&format!("{p}/"))
}

/// A remote path inside another (case matters).
fn under_remote(child: &str, parent: &str) -> bool {
    let (c, p) = (child.trim_end_matches('/'), parent.trim_end_matches('/'));
    c != p && c.starts_with(&format!("{p}/"))
}

/// A typed path: `C:\…` / `/…` (this PC) or `host:/…` (SSH).
fn typed_path(q: &str) -> Option<Place> {
    let q = q.trim().trim_matches('"');
    let b = q.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/') {
        return Some(Place { host: None, path: q.to_owned() });
    }
    if q.starts_with('/') || q.starts_with("\\\\") {
        return Some(Place { host: None, path: q.to_owned() });
    }
    let (host, path) = q.split_once(':')?;
    let ok = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c));
    (ok && path.starts_with('/')).then(|| Place { host: Some(host.to_owned()), path: path.to_owned() })
}

/// The folders from the top down to `p` (`C:\`, `C:\a`, `C:\a\b`; `/`, `/srv`, `/srv/app`).
fn ancestors(p: &str, remote: bool) -> Vec<String> {
    let mut out = Vec::new();
    if remote || p.starts_with('/') {
        out.push("/".to_owned());
        let mut cur = String::new();
        for part in p.split('/').filter(|s| !s.is_empty()) {
            cur = format!("{cur}/{part}");
            out.push(cur.clone());
        }
        return out;
    }
    // A drive path is listed with `\` (`D:/a` is `D:\a`); a share keeps what was typed.
    let drive = p.as_bytes().get(1) == Some(&b':');
    let sep = if drive || p.contains('\\') || !p.contains('/') { '\\' } else { '/' };
    let mut parts = p.split(['\\', '/']).filter(|s| !s.is_empty());
    let Some(first) = parts.next() else { return out };
    let mut cur = format!("{first}{sep}");
    out.push(cur.clone());
    for part in parts {
        if !cur.ends_with(sep) {
            cur.push(sep);
        }
        cur.push_str(part);
        out.push(cur.clone());
    }
    out
}

impl ServerApp {
    /// The registered repository whose folder is `path`.
    fn repo_at(&self, path: &str) -> Option<&meninx_client::RepoInfo> {
        let p = norm(path);
        self.repos.iter().find(|r| norm(&r.path) == p)
    }

    fn tp(&mut self) -> Option<&mut TargetPickForm> {
        match &mut self.modal {
            Some(Modal::TargetPick(f)) => Some(f),
            _ => None,
        }
    }

    /// List `place` once (opened rows, typed paths).
    fn tp_load(&mut self, place: Place) -> Task<Message> {
        let Some(c) = self.online() else { return Task::none() };
        let Some(f) = self.tp() else { return Task::none() };
        if matches!(f.lists.get(&place), Some(Listing::Ready(..) | Listing::Loading)) {
            return Task::none();
        }
        f.lists.insert(place.clone(), Listing::Loading);
        let p = place.clone();
        Task::perform(
            async move {
                match &p.host {
                    Some(h) => c.remote_browse(h, Some(&p.path)).await,
                    None => c.browse_pick_list(Some(&p.path)).await,
                }
            },
            move |r| tm(TpMsg::Listed(place.clone(), r)),
        )
    }

    fn tp_home(&mut self, host: &str) -> Task<Message> {
        let Some(c) = self.online() else { return Task::none() };
        let Some(f) = self.tp() else { return Task::none() };
        if f.homes.get(host).is_some_and(Result::is_ok) {
            return Task::none();
        }
        let h = host.to_owned();
        Task::perform(async move { c.remote_browse(&h, None).await }, {
            let h = host.to_owned();
            move |r| tm(TpMsg::Home(h.clone(), r))
        })
    }

    /// Open the picker over the dialog shown now (`back`).
    pub(crate) fn open_target_pick(&mut self, purpose: TpFor) -> Task<Message> {
        let (picked, locked) = match (&purpose, &self.modal) {
            (TpFor::New, Some(Modal::NewSession(f))) => (f.targets.clone(), Picked::default()),
            (TpFor::Add(sid), _) => match self.live(sid) {
                Some(l) => (Picked::default(), Picked::of_session(&l.info)),
                None => return Task::none(),
            },
            _ => return Task::none(),
        };
        let back = self.modal.take().map(Box::new);
        // Opened where something is chosen: its rows show without unfolding anything.
        let mut open = HashSet::new();
        for (id, u) in &picked.repos {
            if matches!(u, RepoUse::Worktree(Some(_)) | RepoUse::Original) {
                open.insert(Node::Repo(id.clone()));
            }
        }
        self.modal = Some(Modal::TargetPick(Box::new(TargetPickForm {
            purpose,
            back,
            picked,
            locked,
            query: String::new(),
            open,
            folded: [false; 3],
            only: false,
            lists: HashMap::new(),
            homes: HashMap::new(),
            extra_hosts: Vec::new(),
            goto: None,
            goto_row: Default::default(),
            busy: false,
            error: None,
        })));
        Task::batch([
            iced::widget::operation::focus(QUERY_ID),
            self.load_repos(),
            self.load_origin_branches(),
            self.load_pc_starts(),
            self.load_ssh_hosts(),
        ])
    }

    pub(crate) fn target_pick(&mut self, m: TpMsg) -> Task<Message> {
        match m {
            TpMsg::Open(p) => self.open_target_pick(p),
            TpMsg::Query(q) => {
                if let Some(f) = self.tp() {
                    f.query = q;
                }
                Task::none()
            }
            TpMsg::QuerySubmit => {
                let Some(f) = self.tp() else { return Task::none() };
                let Some(place) = typed_path(&f.query) else { return Task::none() };
                // Open every folder down to it.
                let mut tasks = Vec::new();
                let remote = place.host.is_some();
                if let Some(h) = &place.host {
                    let known = self.ssh_hosts.iter().flatten().any(|x| &x.name == h);
                    let f = self.tp().expect("picker");
                    if !known && !f.extra_hosts.contains(h) {
                        f.extra_hosts.push(h.clone());
                    }
                    f.open.insert(Node::Host(h.clone()));
                    f.folded[1] = false;
                } else {
                    f.folded[2] = false;
                }
                let mut last = None;
                for p in ancestors(&place.path, remote) {
                    let pl = Place { host: place.host.clone(), path: p };
                    self.tp().expect("picker").open.insert(Node::Dir(pl.clone()));
                    tasks.push(self.tp_load(pl.clone()));
                    last = Some(pl);
                }
                let f = self.tp().expect("picker");
                f.query.clear();
                f.goto = last;
                tasks.push(self.tp_scroll_goto());
                Task::batch(tasks)
            }
            TpMsg::Toggle(n) => {
                let Some(f) = self.tp() else { return Task::none() };
                if !f.open.remove(&n) {
                    f.open.insert(n.clone());
                    return match n {
                        Node::Dir(p) => self.tp_load(p),
                        Node::Host(h) => self.tp_load(Place { host: Some(h), path: "/".into() }),
                        Node::Repo(_) => Task::none(),
                    };
                }
                Task::none()
            }
            TpMsg::Fold(i) => {
                if let Some(f) = self.tp() {
                    f.folded[i] = !f.folded[i];
                }
                Task::none()
            }
            TpMsg::Jump(i) => {
                let Some(f) = self.tp() else { return Task::none() };
                f.folded[i] = false;
                let at = self.tp_rows_before(i);
                iced::widget::operation::scrollable::scroll_to(
                    LIST_ID,
                    iced::widget::operation::scrollable::AbsoluteOffset { x: None, y: Some(at as f32 * ROW_H) },
                    iced::widget::operation::Animation::Instant,
                )
            }
            TpMsg::Only(on) => {
                if let Some(f) = self.tp() {
                    f.only = on;
                }
                Task::none()
            }
            TpMsg::Repo(id, u) => {
                if let Some(f) = self.tp() {
                    f.picked.set_repo(&id, u);
                }
                Task::none()
            }
            TpMsg::Pc(on) => {
                if let Some(f) = self.tp() {
                    f.picked.pc = on;
                    // Every folder of this PC is in it.
                    if on {
                        f.picked.dirs.clear();
                    }
                }
                Task::none()
            }
            TpMsg::Dir(p, on) => {
                if let Some(f) = self.tp() {
                    f.picked.dirs.retain(|d| norm(d) != norm(&p));
                    if on {
                        // Its sub-folders are in it now.
                        f.picked.dirs.retain(|d| !under(d, &p));
                        f.picked.dirs.push(p);
                    }
                }
                Task::none()
            }
            TpMsg::Ssh(host, path, on) => {
                let Some(f) = self.tp() else { return Task::none() };
                let path = if path.is_empty() {
                    match f.homes.get(&host) {
                        Some(Ok(h)) => h.clone(),
                        _ => String::new(),
                    }
                } else {
                    path
                };
                f.picked.ssh.retain(|s| !(s.host == host && s.via.is_none() && s.path == path));
                if !on {
                    return Task::none();
                }
                if !path.is_empty() {
                    f.picked.ssh.retain(|s| !(s.host == host && s.via.is_none() && under_remote(&s.path, &path)));
                }
                f.picked.ssh.push(SshPick { host: host.clone(), path: path.clone(), via: None });
                if path.is_empty() {
                    return self.tp_home(&host);
                }
                Task::none()
            }
            TpMsg::Listed(place, r) => {
                let Some(f) = self.tp() else { return Task::none() };
                let l = match r {
                    Ok(l) => Listing::Ready(l.entries.into_iter().filter(|e| !e.is_file).collect(), l.truncated),
                    Err(e) => Listing::Failed(i18n::proto_error(&e)),
                };
                f.lists.insert(place, l);
                self.tp_scroll_goto()
            }
            TpMsg::Home(host, r) => {
                let Some(f) = self.tp() else { return Task::none() };
                match r {
                    Ok(l) => {
                        for s in f.picked.ssh.iter_mut().filter(|s| s.host == host && s.path.is_empty()) {
                            s.path = l.path.clone();
                        }
                        f.homes.insert(host, Ok(l.path));
                    }
                    Err(e) => {
                        let e = i18n::proto_error(&e);
                        f.picked.ssh.retain(|s| !(s.host == host && s.path.is_empty()));
                        f.error = Some(e.clone());
                        f.homes.insert(host, Err(e));
                    }
                }
                Task::none()
            }
            TpMsg::UseRepo(id) => {
                let name = self.repos.iter().find(|r| r.id == id).map(|r| r.name.clone()).unwrap_or_default();
                if let Some(f) = self.tp() {
                    f.query = name;
                    f.folded[0] = false;
                }
                iced::widget::operation::scrollable::scroll_to(
                    LIST_ID,
                    iced::widget::operation::scrollable::AbsoluteOffset { x: None, y: Some(0.0) },
                    iced::widget::operation::Animation::Instant,
                )
            }
            TpMsg::Confirm => self.tp_confirm(),
            TpMsg::RemoveNew(c) => self.with_new(|f| {
                match c {
                    Chosen::Pc => f.targets.pc = false,
                    Chosen::Dir(d) => f.targets.dirs.retain(|x| *x != d),
                    Chosen::Ssh(i) if i < f.targets.ssh.len() => {
                        f.targets.ssh.remove(i);
                    }
                    Chosen::Ssh(_) => {}
                }
            }),
            TpMsg::Added(r) => {
                let Some(f) = self.tp() else { return Task::none() };
                f.busy = false;
                match r {
                    Ok(()) => {
                        let back = f.back.take();
                        // The session list follows the server's notice.
                        self.modal = back.map(|b| *b);
                        Task::none()
                    }
                    Err(e) => {
                        f.error = Some(i18n::proto_error(&e));
                        Task::none()
                    }
                }
            }
        }
    }

    /// 선택: back into the new-session dialog, or (add mode) the targets added to the session.
    fn tp_confirm(&mut self) -> Task<Message> {
        let client = self.online();
        let Some(f) = self.tp() else { return Task::none() };
        if f.busy || f.picked.waiting() {
            return Task::none();
        }
        match f.purpose.clone() {
            TpFor::New => {
                let picked = f.picked.clone();
                let back = f.back.take();
                self.modal = back.map(|b| *b);
                if let Some(Modal::NewSession(n)) = &mut self.modal {
                    crate::script::log(&format!("targets picked: {picked:?}"));
                    n.targets = picked;
                    n.error = None;
                }
                Task::none()
            }
            TpFor::Add(sid) => {
                let Some(c) = client else { return Task::none() };
                let picked = f.picked.clone();
                if picked.is_empty() {
                    let back = f.back.take();
                    self.modal = back.map(|b| *b);
                    return Task::none();
                }
                f.busy = true;
                f.error = None;
                crate::script::log(&format!("targets add {sid}: {picked:?}"));
                Task::perform(
                    async move {
                        let (originals, paths) = (picked.originals(), picked.work_paths());
                        if !originals.is_empty() || !paths.is_empty() {
                            c.add_targets(&sid, originals, paths).await?;
                        }
                        let bases = picked.bases();
                        for id in picked.worktrees() {
                            c.attach_repo_background(&sid, &id, bases.get(&id).map(String::as_str)).await?;
                        }
                        Ok(())
                    },
                    |r| tm(TpMsg::Added(r)),
                )
            }
        }
    }

    /// The rows above section `i` (its header's row), for the jumps.
    /// Scroll to the folder a typed path went to (a few rows above it stay in view); done
    /// once every folder down to it was listed.
    fn tp_scroll_goto(&mut self) -> Task<Message> {
        let Some(Modal::TargetPick(f)) = &self.modal else { return Task::none() };
        let Some(goal) = f.goto.clone() else { return Task::none() };
        let remote = goal.host.is_some();
        let done = ancestors(&goal.path, remote)
            .into_iter()
            .all(|p| matches!(f.lists.get(&Place { host: goal.host.clone(), path: p }), Some(Listing::Ready(..) | Listing::Failed(_))));
        f.goto_row.set(None);
        let _ = self.tp_rows(f);
        let row = f.goto_row.get();
        if done && let Some(f) = self.tp() {
            f.goto = None;
        }
        match row {
            Some(r) => iced::widget::operation::scrollable::scroll_to(
                LIST_ID,
                iced::widget::operation::scrollable::AbsoluteOffset { x: None, y: Some(r.saturating_sub(3) as f32 * ROW_H) },
                iced::widget::operation::Animation::Instant,
            ),
            None => Task::none(),
        }
    }

    fn tp_rows_before(&self, i: usize) -> usize {
        match &self.modal {
            Some(Modal::TargetPick(f)) => self.tp_rows(f).1[i],
            _ => 0,
        }
    }

    /// Hosts listed: `~/.ssh/config` and recent ones, typed ones, and those of chosen folders.
    fn tp_hosts(&self, f: &TargetPickForm) -> Vec<(String, Option<String>)> {
        let mut v: Vec<(String, Option<String>)> =
            self.ssh_hosts.iter().flatten().map(|h| (h.name.clone(), h.account.clone())).collect();
        for h in f.extra_hosts.iter().chain(f.picked.ssh.iter().map(|s| &s.host)).chain(f.locked.ssh.iter().map(|s| &s.host)) {
            if !v.iter().any(|(n, _)| n == h) {
                v.push((h.clone(), None));
            }
        }
        v
    }

    /// The list's rows and where each section starts.
    fn tp_rows<'a>(&'a self, f: &'a TargetPickForm) -> (Vec<El<'a>>, [usize; 3]) {
        let mut rows: Vec<El<'a>> = Vec::new();
        let mut at = [0usize; 3];
        let q = f.query.trim();
        let filter = if typed_path(q).is_some() { String::new() } else { q.to_lowercase() };
        let filter = filter.as_str();

        // Repositories.
        at[0] = rows.len();
        let chosen = f.picked.repos.len();
        rows.push(section(0, tr::tp_sec_repos(), chosen, tr::tp_repos_count(self.repos.len() as i64), f.folded[0]));
        if !f.folded[0] {
            let before = rows.len();
            for r in self.repos_by_recent() {
                let locked = f.locked.repo(&r.id);
                let mine = f.picked.repo(&r.id);
                if f.only && locked.is_none() && mine.is_none() {
                    continue;
                }
                if !crate::new_session_repos::matches(filter, r) {
                    continue;
                }
                self.tp_repo_rows(f, r, &mut rows);
            }
            if rows.len() == before {
                let t = if self.repos.is_empty() { tr::tp_no_repos_registered() } else { tr::tp_no_repos() };
                rows.push(note_row(t));
            }
        }

        // SSH hosts.
        at[1] = rows.len();
        let hosts = self.tp_hosts(f);
        rows.push(section(1, tr::tp_sec_ssh(), f.picked.ssh.len(), tr::tp_hosts_count(hosts.len() as i64), f.folded[1]));
        if !f.folded[1] {
            let before = rows.len();
            for (h, account) in &hosts {
                let has = f.picked.ssh.iter().chain(&f.locked.ssh).any(|s| &s.host == h);
                if f.only && !has {
                    continue;
                }
                let place = Place { host: Some(h.clone()), path: "/".into() };
                let hit = filter.is_empty()
                    || h.to_lowercase().contains(filter)
                    || account.as_deref().is_some_and(|a| a.to_lowercase().contains(filter))
                    || (f.open.contains(&Node::Host(h.clone())) && self.tp_deep(f, &place, filter));
                if !hit {
                    continue;
                }
                self.tp_host_rows(f, h, account.as_deref(), filter, &mut rows);
            }
            if rows.len() == before {
                let t = if hosts.is_empty() { tr::tp_no_hosts_config() } else { tr::tp_no_hosts() };
                rows.push(note_row(t));
            }
        }

        // This PC.
        at[2] = rows.len();
        let n = f.picked.dirs.len() + usize::from(f.picked.pc);
        rows.push(section(2, tr::tp_sec_local(), n, String::new(), f.folded[2]));
        if !f.folded[2] {
            let pc_text = tr::tp_pc();
            if (!f.only || f.picked.pc || f.locked.pc) && (filter.is_empty() || pc_text.to_lowercase().contains(filter)) {
                let locked = f.locked.pc;
                let on = f.picked.pc || locked;
                let mut right: Vec<El<'a>> = Vec::new();
                if on {
                    right.push(hint(tr::tp_pc_covers(), false));
                }
                right.push(check(on, (!locked).then_some(move |v| tm(TpMsg::Pc(v)))));
                rows.push(line(0, None, Icon::DeviceLaptop, pc_text, tr::tp_pc_sub(), right, false));
            }
            if f.only {
                for d in f.locked.dirs.iter().chain(&f.picked.dirs) {
                    let locked = f.locked.dirs.contains(d);
                    let p = d.clone();
                    let right = vec![check(true, (!locked).then_some(move |v| tm(TpMsg::Dir(p.clone(), v))))];
                    rows.push(line(0, None, Icon::Folder, d.clone(), String::new(), right, false));
                }
            } else {
                for e in self.pc_starts.iter().flatten() {
                    let place = Place { host: None, path: e.path.clone() };
                    let hit = filter.is_empty() || e.name.to_lowercase().contains(filter) || self.tp_deep(f, &place, filter);
                    if hit {
                        self.tp_dir_rows(f, &place, e.name.clone(), e.path.clone(), 0, filter, &mut rows);
                    }
                }
            }
        }
        (rows, at)
    }

    /// Does an open, loaded folder below `place` match the filter?
    fn tp_deep(&self, f: &TargetPickForm, place: &Place, filter: &str) -> bool {
        if filter.is_empty() || !f.open.contains(&Node::Dir(place.clone())) && place.path != "/" {
            return false;
        }
        let Some(Listing::Ready(entries, _)) = f.lists.get(place) else { return false };
        entries.iter().any(|e| {
            let c = Place { host: place.host.clone(), path: e.path.clone() };
            e.name.to_lowercase().contains(filter) || self.tp_deep(f, &c, filter)
        })
    }

    fn tp_repo_rows<'a>(&'a self, f: &'a TargetPickForm, r: &'a meninx_client::RepoInfo, rows: &mut Vec<El<'a>>) {
        let locked = f.locked.repo(&r.id);
        let u = locked.or(f.picked.repo(&r.id));
        let node = Node::Repo(r.id.clone());
        let open = f.open.contains(&node);
        let default_base = r.default_base.clone().unwrap_or_else(|| r.base.clone());
        let mut right: Vec<El<'a>> = Vec::new();
        if locked.is_some() {
            right.push(hint(tr::tp_has(), false));
        }
        match u {
            Some(RepoUse::Worktree(b)) => {
                let b = b.clone().unwrap_or_else(|| default_base.clone());
                right.push(hint(tr::tp_sum_worktree(&b), false));
            }
            Some(RepoUse::Original) => right.push(hint(tr::tp_sum_original(), false)),
            None => {}
        }
        let id = r.id.clone();
        right.push(check(
            u.is_some(),
            locked.is_none().then_some(move |v: bool| tm(TpMsg::Repo(id.clone(), v.then_some(RepoUse::Worktree(None))))),
        ));
        rows.push(line(0, Some((open, tm(TpMsg::Toggle(node)))), Icon::GitBranch, r.name.clone(), r.path.clone(), right, false));
        if !open {
            return;
        }
        let can = locked.is_none();
        // 원본 그대로, then the worktree bases (radios: one use per repository).
        let pick = |want: RepoUse| -> Option<Message> { can.then(|| tm(TpMsg::Repo(r.id.clone(), Some(want)))) };
        rows.push(line(
            1,
            None,
            Icon::FolderOpen,
            tr::tp_original(),
            tr::tp_original_sub(),
            vec![dot(u == Some(&RepoUse::Original), pick(RepoUse::Original))],
            false,
        ));
        rows.push(label_row(1, tr::tp_worktree_bases()));
        let mut branches: Vec<String> = vec![default_base.clone()];
        for b in self.origin_branches.get(&r.id).into_iter().flatten() {
            if !branches.contains(b) {
                branches.push(b.clone());
            }
        }
        if let Some(RepoUse::Worktree(Some(b))) = u
            && !branches.contains(b)
        {
            branches.push(b.clone());
        }
        for b in branches {
            let is_default = b == default_base;
            let on = match u {
                Some(RepoUse::Worktree(None)) => is_default,
                Some(RepoUse::Worktree(Some(x))) => *x == b,
                _ => false,
            };
            let want = RepoUse::Worktree((!is_default).then(|| b.clone()));
            let sub = if is_default { tr::tp_default() } else { String::new() };
            rows.push(line(1, None, Icon::GitBranch, b, sub, vec![dot(on, pick(want))], false));
        }
    }

    fn tp_host_rows<'a>(&'a self, f: &'a TargetPickForm, h: &str, account: Option<&str>, filter: &str, rows: &mut Vec<El<'a>>) {
        let node = Node::Host(h.to_owned());
        let open = f.open.contains(&node);
        let home = match f.homes.get(h) {
            Some(Ok(p)) => Some(p.as_str()),
            _ => None,
        };
        let is_home = |s: &SshPick| s.host == h && s.via.is_none() && (s.path.is_empty() || Some(s.path.as_str()) == home);
        let locked = f.locked.ssh.iter().any(is_home);
        let on = locked || f.picked.ssh.iter().any(is_home);
        let mut right: Vec<El<'a>> = Vec::new();
        if f.picked.ssh.iter().any(|s| s.host == h && s.path.is_empty()) {
            right.push(hint(tr::tree_loading(), false));
        } else if locked {
            right.push(hint(tr::tp_has(), false));
        }
        let host = h.to_owned();
        right.push(tip(check(on, (!locked).then_some(move |v| tm(TpMsg::Ssh(host.clone(), String::new(), v)))), tr::tp_host_home()));
        let sub = account.map(str::to_owned).unwrap_or_default();
        rows.push(line(0, Some((open, tm(TpMsg::Toggle(node)))), Icon::Server, h.to_owned(), sub, right, false));
        if !open {
            return;
        }
        if f.only {
            for s in f.locked.ssh.iter().chain(&f.picked.ssh).filter(|s| s.host == h && !s.path.is_empty()) {
                let locked = f.locked.ssh.contains(s);
                let (host, path) = (s.host.clone(), s.path.clone());
                let right = vec![check(true, (!locked).then_some(move |v| tm(TpMsg::Ssh(host.clone(), path.clone(), v))))];
                rows.push(line(1, None, Icon::Folder, s.path.clone(), s.via.clone().unwrap_or_default(), right, false));
            }
            return;
        }
        rows.push(label_row(1, tr::tp_folders()));
        let root = Place { host: Some(h.to_owned()), path: "/".into() };
        self.tp_children(f, &root, 1, filter, rows);
    }

    /// A folder row and, when open, its sub-folders.
    #[allow(clippy::too_many_arguments)]
    fn tp_dir_rows<'a>(
        &'a self,
        f: &'a TargetPickForm,
        place: &Place,
        name: String,
        path: String,
        depth: u16,
        filter: &str,
        rows: &mut Vec<El<'a>>,
    ) {
        let node = Node::Dir(place.clone());
        let open = f.open.contains(&node);
        if f.goto.as_ref() == Some(place) {
            f.goto_row.set(Some(rows.len()));
        }
        let mut right: Vec<El<'a>> = Vec::new();
        let mut dim = false;
        let (on, enabled) = match &place.host {
            None => {
                let mine = f.picked.dirs.iter().any(|d| norm(d) == norm(&path));
                let locked = f.locked.dirs.iter().any(|d| norm(d) == norm(&path));
                let parent = f.picked.pc
                    || f.locked.pc
                    || f.picked.dirs.iter().chain(&f.locked.dirs).any(|d| under(&path, d));
                if let Some(r) = self.repo_at(&path) {
                    // A registered repository is chosen as a repository.
                    right.push(hint(tr::tp_is_repo(), false));
                    right.push(
                        button(text(tr::tp_use_repo()).size(11).color(style::ACCENT_TEXT))
                            .padding([0, 4])
                            .style(button::text)
                            .on_press(tm(TpMsg::UseRepo(r.id.clone())))
                            .boxed(),
                    );
                    dim = true;
                    (false, false)
                } else if locked {
                    right.push(hint(tr::tp_has(), false));
                    (true, false)
                } else if parent {
                    right.push(hint(tr::tp_in_parent(), false));
                    dim = true;
                    (true, false)
                } else {
                    (mine, true)
                }
            }
            Some(h) => {
                let same = |s: &SshPick| &s.host == h && s.via.is_none();
                let mine = f.picked.ssh.iter().any(|s| same(s) && s.path == path);
                let locked = f.locked.ssh.iter().any(|s| same(s) && s.path == path);
                let parent = f.picked.ssh.iter().chain(&f.locked.ssh).any(|s| same(s) && !s.path.is_empty() && under_remote(&path, &s.path));
                if locked {
                    right.push(hint(tr::tp_has(), false));
                    (true, false)
                } else if parent {
                    right.push(hint(tr::tp_in_parent(), false));
                    dim = true;
                    (true, false)
                } else {
                    (mine, true)
                }
            }
        };
        let (host, p) = (place.host.clone(), path.clone());
        let toggle = move |v: bool| match &host {
            Some(h) => tm(TpMsg::Ssh(h.clone(), p.clone(), v)),
            None => tm(TpMsg::Dir(p.clone(), v)),
        };
        right.push(check(on, enabled.then_some(toggle)));
        let sub = if depth == 0 { path.clone() } else { String::new() };
        let icon = if open { Icon::FolderOpen } else { Icon::Folder };
        rows.push(line(depth, Some((open, tm(TpMsg::Toggle(node)))), icon, name, sub, right, dim));
        if open {
            self.tp_children(f, place, depth + 1, filter, rows);
        }
    }

    fn tp_children<'a>(&'a self, f: &'a TargetPickForm, place: &Place, depth: u16, filter: &str, rows: &mut Vec<El<'a>>) {
        match f.lists.get(place) {
            None | Some(Listing::Loading) => rows.push(note_at(depth, tr::tree_loading())),
            Some(Listing::Failed(e)) => rows.push(note_at(depth, e.clone())),
            Some(Listing::Ready(entries, truncated)) => {
                let before = rows.len();
                for e in entries {
                    let c = Place { host: place.host.clone(), path: e.path.clone() };
                    if filter.is_empty() || e.name.to_lowercase().contains(filter) || self.tp_deep(f, &c, filter) {
                        self.tp_dir_rows(f, &c, e.name.clone(), e.path.clone(), depth, filter, rows);
                    }
                }
                if rows.len() == before && filter.is_empty() {
                    rows.push(note_at(depth, tr::browse_empty()));
                }
                if *truncated {
                    rows.push(note_at(depth, tr::pick_truncated()));
                }
            }
        }
    }

    /// The chosen targets as chips (✕ takes one out).
    fn tp_chips<'a>(&'a self, f: &'a TargetPickForm) -> El<'a> {
        let mut chips = row![].spacing(4).align_y(Alignment::Center);
        let chip = |label: String, msg: Message| -> El<'a> {
            button(row![text(label).size(12), icons::icon(Icon::X, 11.0, style::DIM)].spacing(4).align_y(Alignment::Center))
                .padding([2, 8])
                .style(style::choice(false))
                .on_press(msg)
                .boxed()
        };
        for (id, u) in &f.picked.repos {
            let name = self.repos.iter().find(|r| &r.id == id).map_or_else(|| id.clone(), |r| r.name.clone());
            let kind = match u {
                RepoUse::Worktree(_) => tr::session_kind_worktrees(),
                RepoUse::Original => tr::tp_sum_original(),
            };
            chips = chips.push(chip(format!("{name} · {kind}"), tm(TpMsg::Repo(id.clone(), None))));
        }
        if f.picked.pc {
            chips = chips.push(chip(tr::tp_pc(), tm(TpMsg::Pc(false))));
        }
        for d in &f.picked.dirs {
            chips = chips.push(chip(d.clone(), tm(TpMsg::Dir(d.clone(), false))));
        }
        for s in &f.picked.ssh {
            let label = if s.path.is_empty() { format!("{}:~", s.host) } else { format!("{}:{}", s.host, s.path) };
            chips = chips.push(chip(label, tm(TpMsg::Ssh(s.host.clone(), s.path.clone(), false))));
        }
        scroll(chips)
            .direction(iced::widget::scrollable::Direction::Horizontal(
                iced::widget::scrollable::Scrollbar::new().width(3).scroller_width(3),
            ))
            .width(Fill)
            .boxed()
    }

    pub(crate) fn target_pick_card<'a>(&'a self, f: &'a TargetPickForm) -> El<'a> {
        let add = matches!(f.purpose, TpFor::Add(_));
        let (rows, _) = self.tp_rows(f);
        let list = Column::with_children(rows);
        let jump = |i: usize, label: String| -> El<'a> {
            button(text(label).size(12))
                .padding([2, 10])
                .style(style::choice(false))
                .on_press(tm(TpMsg::Jump(i)))
                .boxed()
        };
        let bar = row![
            jump(0, tr::tp_sec_repos()),
            jump(1, tr::tp_sec_ssh()),
            jump(2, tr::tp_sec_local()),
            space().width(Fill),
            checkbox(f.only).label(tr::tp_only()).on_toggle(|v| tm(TpMsg::Only(v))).size(14).text_size(12),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut c = column![
            text(if add { tr::tp_add_title() } else { tr::tp_title() }).size(18).font(style::bold()),
            text(if add { tr::tp_add_note() } else { tr::tp_note() }).size(12).color(style::DIM),
            text_input(tr::tp_query(), &f.query)
                .id(QUERY_ID)
                .on_input(|v| tm(TpMsg::Query(v)))
                .on_submit(tm(TpMsg::QuerySubmit))
                .size(12)
                .font(style::mono())
                .padding([6, 8])
                .style(style::input)
                .width(Fill),
            bar,
            container(scroll(list).id(LIST_ID).height(crate::view::fit_up_to_room().min(460.0)))
                .padding(2)
                .width(Fill)
                .style(style::card),
        ]
        .spacing(8);
        if let Some(e) = &f.error {
            c = c.push(crate::view::error_box(e));
        }
        let ready = self.connected() && !f.busy && !f.picked.waiting();
        c = c.push(
            row![
                self.tp_chips(f),
                text(tr::tp_chosen(f.picked.count() as i64)).size(12).color(style::DIM),
                button(text(tr::cancel()).size(13)).padding([6, 14]).style(style::secondary).on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                button(text(if f.busy { tr::tp_adding() } else { tr::tp_select() }).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(ready.then_some(tm(TpMsg::Confirm))),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed(),
        );
        c.width(720).boxed()
    }
}

/// A section header (click folds it): its name, how many are chosen, a count on the right.
fn section<'a>(i: usize, name: String, chosen: usize, right: String, folded: bool) -> El<'a> {
    let mut r = row![
        icons::icon(if folded { Icon::ChevronRight } else { Icon::ChevronDown }, 12.0, style::DIM),
        text(name).size(12).font(style::bold()),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if chosen > 0 {
        r = r.push(
            container(text(chosen.to_string()).size(11).color(iced::Color::WHITE))
                .padding([0, 6])
                .style(|_| container::Style {
                    background: Some(style::ACCENT.into()),
                    border: iced::Border { radius: 8.0.into(), ..Default::default() },
                    ..Default::default()
                })
                .boxed(),
        );
    }
    r = r.push(space().width(Fill).boxed()).push(text(right).size(11).color(style::FAINT).boxed());
    button(r)
        .padding([0, 10])
        .height(ROW_H)
        .width(Fill)
        .style(|t, s| {
            let mut st = button::text(t, s);
            st.background = Some(style::HEADER.into());
            st
        })
        .on_press(tm(TpMsg::Fold(i)))
        .boxed()
}

/// A row: indent, ▸/▾ (when it opens), icon, name, faint sub-text, then `right`.
fn line<'a>(depth: u16, chevron: Option<(bool, Message)>, icon: Icon, name: String, sub: String, right: Vec<El<'a>>, dim: bool) -> El<'a> {
    let color = if dim { style::FAINT } else { style::TEXT };
    let ch: El<'a> = match chevron {
        Some((open, msg)) => button(icons::icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, 12.0, style::DIM))
            .padding(2)
            .style(button::text)
            .on_press(msg)
            .boxed(),
        None => space().width(16).boxed(),
    };
    let mut r = row![
        space().width(f32::from(depth) * 18.0),
        ch,
        icons::icon(icon, 14.0, if dim { style::FAINT } else { style::DIM }),
        text(name).size(13).color(color).wrapping(text::Wrapping::None),
        text(sub)
            .size(11)
            .color(style::FAINT)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
            .width(Fill),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    for e in right {
        r = r.push(e);
    }
    container(r).padding([0, 10]).height(ROW_H).width(Fill).align_y(Alignment::Center).boxed()
}

fn label_row<'a>(depth: u16, t: String) -> El<'a> {
    container(row![space().width(f32::from(depth) * 18.0 + 22.0), text(t).size(11).color(style::DIM)].align_y(Alignment::Center))
        .padding([0, 10])
        .height(ROW_H)
        .width(Fill)
        .align_y(Alignment::Center)
        .boxed()
}

fn note_at<'a>(depth: u16, t: String) -> El<'a> {
    container(row![space().width(f32::from(depth) * 18.0 + 22.0), text(t).size(12).color(style::FAINT)].align_y(Alignment::Center))
        .padding([0, 10])
        .height(ROW_H)
        .width(Fill)
        .align_y(Alignment::Center)
        .boxed()
}

fn note_row<'a>(t: String) -> El<'a> {
    note_at(0, t)
}

fn hint<'a>(t: String, warn: bool) -> El<'a> {
    text(t).size(11).color(if warn { style::AMBER } else { style::FAINT }).wrapping(text::Wrapping::None).boxed()
}

fn check<'a, F: Fn(bool) -> Message + 'a>(on: bool, f: Option<F>) -> El<'a> {
    checkbox(on).on_toggle_maybe(f).size(15).boxed()
}

/// A radio (`msg`: `None` when it cannot change).
fn dot<'a>(on: bool, msg: Option<Message>) -> El<'a> {
    match msg {
        Some(m) => radio("", 0u8, on.then_some(0u8), move |_| m).size(14).spacing(0).boxed(),
        None => icons::icon(if on { Icon::Check } else { Icon::Minus }, 13.0, style::FAINT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_paths_and_their_folders() {
        assert_eq!(typed_path("D:\\data").unwrap().host, None);
        assert_eq!(typed_path("box:/srv/app").unwrap(), Place { host: Some("box".into()), path: "/srv/app".into() });
        assert_eq!(typed_path("dev@10.0.0.2:/srv").unwrap().host.as_deref(), Some("dev@10.0.0.2"));
        assert!(typed_path("ide").is_none() && typed_path("box:srv").is_none());
        assert_eq!(ancestors("D:\\data\\x", false), ["D:\\", "D:\\data", "D:\\data\\x"]);
        assert_eq!(ancestors("D:/data/x", false), ["D:\\", "D:\\data", "D:\\data\\x"]);
        assert_eq!(ancestors("/srv/app", true), ["/", "/srv", "/srv/app"]);
        assert!(under("D:\\data\\x", "d:/data") && !under("D:\\data", "D:\\data\\") && !under("D:\\database", "D:\\data"));
        assert!(under_remote("/srv/app", "/srv") && !under_remote("/srv", "/srv"));
    }

    #[test]
    fn picked_targets() {
        let mut p = Picked::default();
        p.set_repo("a", Some(RepoUse::Worktree(None)));
        p.set_repo("b", Some(RepoUse::Original));
        p.set_repo("a", Some(RepoUse::Worktree(Some("dev".into()))));
        assert_eq!((p.worktrees(), p.originals()), (vec!["a".to_owned()], vec!["b".to_owned()]));
        assert_eq!(p.bases().get("a").map(String::as_str), Some("dev"));
        p.set_repo("b", None);
        assert_eq!(p.count(), 1);
    }
}
