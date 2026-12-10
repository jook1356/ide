//! 작업 대상 선택 (`docs/work-targets.md`): one tree listing the registered repositories, the
//! SSH hosts and this PC's folders in three sections, each row with a checkbox on the right.
//!
//! - A repository: its checkbox is a worktree from the default base; opened, 원본 레포 on top,
//!   then its branches (one checked: a worktree from it; a repository is used one way only).
//! - A host is a tree like a drive: its checkbox is its home folder; opened, its containers,
//!   then its folders. A host whose listing failed shows the error and 비밀번호 입력….
//! - This PC: "이 PC 전체", then the home folder and the drives.
//! - A folder under a chosen folder is locked ("상위 폴더에 포함됨"); a folder above a chosen
//!   one (and its host, its container) shows a partly checked box; a folder that is a
//!   registered repository is chosen in the repositories section instead.
//! - A click highlights a row, a double click opens or closes it. 고른 것만 shows only the way
//!   down to each chosen target.
//!
//! The new-session dialog shows the tree beside its fields (its [`TargetPickForm`] lives in
//! the dialog); the profile page and the session settings (add only: what the session has is
//! locked; 선택 adds the rest) open it as a dialog of its own.

use std::collections::{BTreeMap, HashMap, HashSet};

use iced::widget::{
    Column, button, checkbox, column, container, mouse_area, row, space, text, text_input,
};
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
const HOST_ID: &str = "target-pick-host";
const VIA_ID: &str = "target-pick-via";
const PASS_ID: &str = "target-pick-pass";
/// Branches listed under a repository before "브랜치 N개 더 보기".
const BRANCHES_SHOWN: usize = 10;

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

    /// A profile's default targets (`docs/work-targets.md`): its worktree repos (`None`: every
    /// registered one), its originals and its folders; a profile still on 원본 레포 over every
    /// repository has them all as originals.
    pub fn of_profile(c: &meninx_client::ConfigurationInfo, registered: &[String]) -> Self {
        let mut p = Picked::default();
        let repos = crate::app::default_repos_for(c.default_repos.as_ref(), registered);
        if c.default_mode == meninx_client::WorkMode::Original {
            p.repos = repos.into_iter().map(|r| (r, RepoUse::Original)).collect();
            return p;
        }
        let originals: Vec<&String> = registered.iter().filter(|r| c.default_originals.contains(r)).collect();
        p.repos = repos.into_iter().filter(|r| !originals.contains(&r)).map(|r| (r, RepoUse::Worktree(None))).collect();
        p.repos.extend(originals.into_iter().map(|r| (r.clone(), RepoUse::Original)));
        for w in &c.default_work_paths {
            match w {
                WorkPath::Pc => p.pc = true,
                WorkPath::Dir(d) => p.dirs.push(d.clone()),
                WorkPath::Ssh { host, path, via } => p.ssh.push(SshPick { host: host.clone(), path: path.clone(), via: via.clone() }),
            }
        }
        p
    }

    /// Without base branches (a profile keeps none).
    pub fn without_bases(mut self) -> Self {
        for (_, u) in &mut self.repos {
            if let RepoUse::Worktree(b) = u {
                *b = None;
            }
        }
        self
    }

    /// Take one target out.
    pub fn remove(&mut self, c: &Chosen) {
        match c {
            Chosen::Repo(id) => self.repos.retain(|(r, _)| r != id),
            Chosen::Pc => self.pc = false,
            Chosen::Dir(d) => self.dirs.retain(|x| x != d),
            Chosen::Ssh(i) => {
                if *i < self.ssh.len() {
                    self.ssh.remove(*i);
                }
            }
        }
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
    /// The profile page's 기본 작업 대상 (no base branches: the repo's default).
    Profile,
}

/// A folder of this PC (`host: None`) or of an SSH host (behind `via`, a command prefix
/// there such as `docker exec -i box`, when given).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    pub host: Option<String>,
    pub path: String,
    pub via: Option<String>,
}

/// A host's containers (`via.detect`).
#[derive(Debug, Clone)]
pub enum Containers {
    Loading,
    Ready(Vec<meninx_client::ViaTarget>),
    Failed(String),
}

/// Where the 새 호스트 추가 box is.
#[derive(Debug, Clone)]
pub enum HostStage {
    Edit,
    /// `ssh.host_key` asked.
    Checking,
    /// A host met for the first time: its keys, to be trusted.
    Confirm(meninx_proto::rpc::SshHostKey),
    /// Trusting or giving the password.
    Connecting,
}

/// The 새 호스트 추가 box (no `Debug`: it holds a password).
pub struct NewHost {
    pub host: String,
    pub password: String,
    /// Keep the password in the server's SSH passwords (설정 → 서버), not only until it exits.
    pub save: bool,
    pub stage: HostStage,
    pub error: Option<String>,
}

impl NewHost {
    fn new() -> Self {
        Self { host: String::new(), password: String::new(), save: false, stage: HostStage::Edit, error: None }
    }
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
    /// A host's 컨테이너 row.
    Containers(String),
    /// A container (host, prefix).
    Container(String, String),
    Dir(Place),
    /// A repository's 원본 레포 row.
    Original(String),
    /// A repository's branch row (repository, branch).
    Branch(String, String),
    /// 이 PC 전체.
    Pc,
    /// A section header (repositories, SSH, this PC).
    Section(usize),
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
    /// Each opened host's containers.
    pub containers: HashMap<String, Containers>,
    /// Prefixes typed under a host (＋ 다른 컨테이너): `(host, prefix)`.
    pub extra_vias: Vec<(String, String)>,
    /// The prefix being typed under a host.
    pub via_input: Option<(String, String)>,
    /// The 새 호스트 추가 box, when open.
    pub new_host: Option<NewHost>,
    /// Where its first row was when the list was last built.
    pub box_row: std::cell::Cell<Option<usize>>,
    /// The highlighted row (a click; a double click also opens it).
    pub sel: Option<Node>,
    /// Where `sel`'s row was when the list was last built.
    pub sel_row: std::cell::Cell<Option<usize>>,
    /// Repositories listing all their branches (브랜치 N개 더 보기).
    pub more: HashSet<String>,
    pub busy: bool,
    pub error: Option<String>,
}

impl TargetPickForm {
    /// A tree with `picked` chosen (`locked`: what a session has, in add mode); repositories
    /// used another way than a worktree from their default base start opened.
    pub fn new(purpose: TpFor, back: Option<Box<Modal>>, picked: Picked, locked: Picked) -> Self {
        let mut open = HashSet::new();
        for (id, u) in &picked.repos {
            if matches!(u, RepoUse::Worktree(Some(_)) | RepoUse::Original) {
                open.insert(Node::Repo(id.clone()));
            }
        }
        TargetPickForm {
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
            containers: HashMap::new(),
            extra_vias: Vec::new(),
            via_input: None,
            new_host: None,
            box_row: Default::default(),
            sel: None,
            sel_row: Default::default(),
            more: HashSet::new(),
            busy: false,
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TpMsg {
    Open(TpFor),
    /// A row clicked (highlighted).
    Select(Node),
    /// A row double-clicked: highlighted and opened or closed.
    Activate(Node),
    /// 브랜치 N개 더 보기 under a repository.
    More(String),
    /// A chosen target clicked in the new-session dialog's list: the tree opens down to it,
    /// highlights it and scrolls to it.
    Reveal(Node),
    /// 비밀번호 입력… under a host that could not be listed: the 새 호스트 추가 box for it.
    PassFor(String),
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
    /// Host, prefix, folder behind it, on.
    InVia(String, String, String, bool),
    /// A host's containers (`via.detect`).
    Detected(String, Result<meninx_client::ViaDetection, ProtoError>),
    /// ＋ 다른 컨테이너: the prefix typed under a host (`None`: closed), then Enter.
    ViaInput(Option<(String, String)>),
    ViaSubmit,
    /// 새 호스트 추가: the box opened / closed, its fields.
    NewHost(bool),
    HostText(String),
    PassText(String),
    SavePass(bool),
    /// 연결: the host's keys asked first.
    Connect,
    HostKey(String, Result<meninx_proto::rpc::SshHostKey, ProtoError>),
    /// 신뢰하고 연결.
    Trust,
    Trusted(String, Result<(), ProtoError>),
    /// The password given (or none): the host is listed and opened.
    HostReady(String),
    Listed(Place, Result<BrowseListing, ProtoError>),
    Home(String, Result<BrowseListing, ProtoError>),
    /// "레포에서 고르기": filter the repositories by this repo's name.
    UseRepo(String),
    Confirm,
    Added(Result<(), ProtoError>),
    /// ✕ on a target of the profile page's 기본 작업 대상.
    RemoveProfile(Chosen),
}

/// A target taken out of a list (the new-session dialog's, the profile page's).
#[derive(Debug, Clone)]
pub enum Chosen {
    Repo(String),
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
        return Some(Place { host: None, path: q.to_owned(), via: None });
    }
    if q.starts_with('/') || q.starts_with("\\\\") {
        return Some(Place { host: None, path: q.to_owned(), via: None });
    }
    let (host, path) = q.split_once(':')?;
    let ok = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c));
    (ok && path.starts_with('/')).then(|| Place { host: Some(host.to_owned()), path: path.to_owned(), via: None })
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
    let Some(first) = parts.next() else {
        return out;
    };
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

    /// The tree shown: the picker dialog's or the new-session dialog's.
    fn tp(&mut self) -> Option<&mut TargetPickForm> {
        match &mut self.modal {
            Some(Modal::TargetPick(f)) => Some(f),
            Some(Modal::NewSession(n)) => Some(&mut n.pick),
            _ => None,
        }
    }

    /// [`Self::tp`], to read.
    pub(crate) fn tp_view(&self) -> Option<&TargetPickForm> {
        match &self.modal {
            Some(Modal::TargetPick(f)) => Some(f),
            Some(Modal::NewSession(n)) => Some(&n.pick),
            _ => None,
        }
    }

    /// List `place` once (opened rows, typed paths).
    fn tp_load(&mut self, place: Place) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let Some(f) = self.tp() else {
            return Task::none();
        };
        if matches!(
            f.lists.get(&place),
            Some(Listing::Ready(..) | Listing::Loading)
        ) {
            return Task::none();
        }
        f.lists.insert(place.clone(), Listing::Loading);
        let p = place.clone();
        Task::perform(
            async move {
                match (&p.host, &p.via) {
                    (Some(h), Some(v)) => {
                        c.via_browse(
                            meninx_client::ViaRunner::Ssh { host: h.clone() },
                            v,
                            Some(&p.path),
                        )
                        .await
                    }
                    (Some(h), None) => c.remote_browse(h, Some(&p.path)).await,
                    (None, _) => c.browse_pick_list(Some(&p.path)).await,
                }
            },
            move |r| tm(TpMsg::Listed(place.clone(), r)),
        )
    }

    /// The profile page's 기본 작업 대상 as edited (`None`: no profile open).
    pub(crate) fn profile_targets(&self) -> Option<Picked> {
        let e = self.settings.cfg_edit.as_ref()?;
        Some(match &e.targets {
            Some(t) => t.clone(),
            None => {
                let registered: Vec<String> = self.repos.iter().map(|r| r.id.clone()).collect();
                Picked::of_profile(&e.base, &registered)
            }
        })
    }

    /// Ask a host's containers once (its row opened).
    fn tp_detect(&mut self, host: &str) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let Some(f) = self.tp() else {
            return Task::none();
        };
        if matches!(
            f.containers.get(host),
            Some(Containers::Ready(_) | Containers::Loading)
        ) {
            return Task::none();
        }
        f.containers.insert(host.to_owned(), Containers::Loading);
        let h = host.to_owned();
        Task::perform(
            async move { c.via_detect(meninx_client::ViaRunner::Ssh { host: h }, None).await },
            {
                let h = host.to_owned();
                move |r| tm(TpMsg::Detected(h.clone(), r))
            },
        )
    }

    fn tp_home(&mut self, host: &str) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let Some(f) = self.tp() else {
            return Task::none();
        };
        if f.homes.get(host).is_some_and(Result::is_ok) {
            return Task::none();
        }
        let h = host.to_owned();
        Task::perform(async move { c.remote_browse(&h, None).await }, {
            let h = host.to_owned();
            move |r| tm(TpMsg::Home(h.clone(), r))
        })
    }

    /// Open the picker over the dialog shown now (`back`): the profile page's and the session
    /// settings' (the new-session dialog shows the tree itself).
    pub(crate) fn open_target_pick(&mut self, purpose: TpFor) -> Task<Message> {
        let (picked, locked) = match &purpose {
            TpFor::Add(sid) => match self.live(sid) {
                Some(l) => (Picked::default(), Picked::of_session(&l.info)),
                None => return Task::none(),
            },
            TpFor::Profile => match self.profile_targets() {
                Some(t) => (t, Picked::default()),
                None => return Task::none(),
            },
            TpFor::New => return Task::none(),
        };
        let back = self.modal.take().map(Box::new);
        self.modal = Some(Modal::TargetPick(Box::new(TargetPickForm::new(
            purpose, back, picked, locked,
        ))));
        Task::batch([iced::widget::operation::focus(QUERY_ID), self.tp_lists()])
    }

    /// What the tree lists: the repositories and their branches, this PC's start folders, the
    /// SSH hosts.
    pub(crate) fn tp_lists(&self) -> Task<Message> {
        Task::batch([
            self.load_repos(),
            self.load_origin_branches(),
            self.load_pc_starts(),
            self.load_ssh_hosts(),
        ])
    }

    pub(crate) fn target_pick(&mut self, m: TpMsg) -> Task<Message> {
        match m {
            TpMsg::Open(p) => self.open_target_pick(p),
            TpMsg::Select(n) => {
                if let Some(f) = self.tp() {
                    f.sel = Some(n);
                }
                Task::none()
            }
            TpMsg::Activate(n) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                f.sel = Some(n.clone());
                match n {
                    Node::Section(i) => {
                        f.folded[i] = !f.folded[i];
                        Task::none()
                    }
                    Node::Repo(_)
                    | Node::Host(_)
                    | Node::Containers(_)
                    | Node::Container(..)
                    | Node::Dir(_) => self.target_pick(TpMsg::Toggle(n)),
                    Node::Original(_) | Node::Branch(..) | Node::Pc => Task::none(),
                }
            }
            TpMsg::More(id) => {
                if let Some(f) = self.tp() {
                    f.more.insert(id);
                }
                Task::none()
            }
            TpMsg::Reveal(n) => self.tp_reveal(n),
            TpMsg::PassFor(host) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                let mut n = NewHost::new();
                n.host = host;
                f.new_host = Some(n);
                f.folded[1] = false;
                Task::batch([
                    iced::widget::operation::focus(PASS_ID),
                    self.tp_scroll_box(),
                ])
            }
            TpMsg::Query(q) => {
                if let Some(f) = self.tp() {
                    f.query = q;
                }
                Task::none()
            }
            TpMsg::QuerySubmit => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                let Some(place) = typed_path(&f.query) else {
                    return Task::none();
                };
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
                    let pl = Place { host: place.host.clone(), path: p, via: None };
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
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                // 고른 것만 shows everything down to what is chosen, opened.
                if f.only {
                    return Task::none();
                }
                if !f.open.remove(&n) {
                    f.open.insert(n.clone());
                    return match n {
                        Node::Dir(p) => self.tp_load(p),
                        Node::Host(h) => Task::batch([
                            self.tp_load(Place { host: Some(h.clone()), path: "/".into(), via: None }),
                            self.tp_detect(&h),
                        ]),
                        Node::Container(h, v) => self.tp_load(Place { host: Some(h), path: "/".into(), via: Some(v) }),
                        _ => Task::none(),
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
                let Some(f) = self.tp() else {
                    return Task::none();
                };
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
                let Some(f) = self.tp() else {
                    return Task::none();
                };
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
                    f.picked.ssh.retain(|s| {
                        !(s.host == host && s.via.is_none() && under_remote(&s.path, &path))
                    });
                }
                f.picked.ssh.push(SshPick { host: host.clone(), path: path.clone(), via: None });
                if path.is_empty() {
                    return self.tp_home(&host);
                }
                Task::none()
            }
            TpMsg::InVia(host, via, path, on) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                let same = |s: &SshPick| s.host == host && s.via.as_deref() == Some(via.as_str());
                f.picked.ssh.retain(|s| !(same(s) && s.path == path));
                if on {
                    f.picked.ssh.retain(|s| !(same(s) && under_remote(&s.path, &path)));
                    f.picked.ssh.push(SshPick { host, path, via: Some(via) });
                }
                Task::none()
            }
            TpMsg::Detected(host, r) => {
                if let Some(f) = self.tp() {
                    let c = match r {
                        Ok(d) => Containers::Ready(d.targets.into_iter().filter(|t| !t.via.is_empty()).collect()),
                        Err(e) => Containers::Failed(i18n::proto_error(&e)),
                    };
                    f.containers.insert(host, c);
                }
                Task::none()
            }
            TpMsg::ViaInput(v) => {
                if let Some(f) = self.tp() {
                    let opened = f.via_input.is_none() && v.is_some();
                    f.via_input = v;
                    if opened {
                        return iced::widget::operation::focus(VIA_ID);
                    }
                }
                Task::none()
            }
            TpMsg::ViaSubmit => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                let Some((host, text)) = f.via_input.take() else {
                    return Task::none();
                };
                let prefix = text.trim().to_owned();
                if prefix.is_empty() {
                    return Task::none();
                }
                if !f.extra_vias.contains(&(host.clone(), prefix.clone())) {
                    f.extra_vias.push((host.clone(), prefix.clone()));
                }
                let node = Node::Container(host.clone(), prefix.clone());
                f.open.insert(node);
                self.tp_load(Place { host: Some(host), path: "/".into(), via: Some(prefix) })
            }
            TpMsg::NewHost(open) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                f.new_host = open.then(NewHost::new);
                f.folded[1] = false;
                if open {
                    return Task::batch([iced::widget::operation::focus(HOST_ID), self.tp_scroll_box()]);
                }
                Task::none()
            }
            TpMsg::HostText(t) => {
                if let Some(n) = self.tp().and_then(|f| f.new_host.as_mut()) {
                    n.host = t;
                    // Another host: its keys are asked again.
                    n.stage = HostStage::Edit;
                    n.error = None;
                }
                Task::none()
            }
            TpMsg::PassText(t) => {
                if let Some(n) = self.tp().and_then(|f| f.new_host.as_mut()) {
                    n.password = t;
                }
                Task::none()
            }
            TpMsg::SavePass(on) => {
                if let Some(n) = self.tp().and_then(|f| f.new_host.as_mut()) {
                    n.save = on;
                }
                Task::none()
            }
            TpMsg::Connect => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(n) = self.tp().and_then(|f| f.new_host.as_mut()) else {
                    return Task::none();
                };
                if matches!(n.stage, HostStage::Confirm(_)) {
                    return Task::done(tm(TpMsg::Trust));
                }
                let host = n.host.trim().to_owned();
                if host.is_empty() || !matches!(n.stage, HostStage::Edit) {
                    return Task::none();
                }
                n.stage = HostStage::Checking;
                n.error = None;
                // The server gets the password first (ssh sends it to the host only after its
                // key was checked), then the host's keys are asked.
                let pass = (!n.password.is_empty()).then(|| {
                    crate::work_path_ui::SshPassword::new(
                        format!("ssh {host}"),
                        n.password.clone(),
                        n.save,
                    )
                });
                let h = host.clone();
                Task::perform(
                    async move {
                        if let Some(p) = pass {
                            crate::work_path_ui::give_ssh_password(&c, p).await;
                        }
                        c.ssh_host_key(&h).await
                    },
                    move |r| tm(TpMsg::HostKey(host.clone(), r)),
                )
            }
            TpMsg::HostKey(host, r) => {
                let Some(n) = self.tp().and_then(|f| f.new_host.as_mut()) else {
                    return Task::none();
                };
                if n.host.trim() != host {
                    return Task::none();
                }
                match r {
                    Ok(k) if k.known => Task::done(tm(TpMsg::HostReady(host))),
                    Ok(k) => {
                        n.stage = HostStage::Confirm(k);
                        self.tp_scroll_box()
                    }
                    Err(e) => {
                        n.stage = HostStage::Edit;
                        n.error = Some(i18n::proto_error(&e));
                        Task::none()
                    }
                }
            }
            TpMsg::Trust => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(n) = self.tp().and_then(|f| f.new_host.as_mut()) else {
                    return Task::none();
                };
                let HostStage::Confirm(k) = &n.stage else {
                    return Task::none();
                };
                let fps: Vec<String> = k.keys.iter().map(|(_, fp)| fp.clone()).collect();
                let host = n.host.trim().to_owned();
                n.stage = HostStage::Connecting;
                let h = host.clone();
                Task::perform(async move { c.ssh_trust_host(&h, fps).await }, move |r| {
                    tm(TpMsg::Trusted(host.clone(), r))
                })
            }
            TpMsg::Trusted(host, r) => match r {
                Ok(()) => Task::done(tm(TpMsg::HostReady(host))),
                Err(e) => {
                    if let Some(n) = self.tp().and_then(|f| f.new_host.as_mut()) {
                        n.stage = HostStage::Edit;
                        n.error = Some(i18n::proto_error(&e));
                    }
                    Task::none()
                }
            },
            TpMsg::HostReady(host) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                f.new_host = None;
                f.folded[1] = false;
                if !f.extra_hosts.contains(&host) {
                    f.extra_hosts.push(host.clone());
                }
                f.open.insert(Node::Host(host.clone()));
                Task::batch([
                    self.tp_load(Place { host: Some(host.clone()), path: "/".into(), via: None }),
                    self.tp_home(&host),
                    self.tp_detect(&host),
                ])
            }
            TpMsg::Listed(place, r) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
                let l = match r {
                    Ok(l) => Listing::Ready(l.entries.into_iter().filter(|e| !e.is_file).collect(), l.truncated),
                    // The host's row says what to do (비밀번호 입력…).
                    Err(e) if e.id == "ssh-auth" => Listing::Failed(tr::tp_login_failed()),
                    Err(e) => Listing::Failed(i18n::proto_error(&e)),
                };
                f.lists.insert(place, l);
                self.tp_scroll_goto()
            }
            TpMsg::Home(host, r) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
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
            TpMsg::RemoveProfile(c) => {
                if let Some(mut t) = self.profile_targets()
                    && let Some(e) = self.settings.cfg_edit.as_mut()
                {
                    t.remove(&c);
                    e.targets = Some(t);
                }
                Task::none()
            }
            TpMsg::Added(r) => {
                let Some(f) = self.tp() else {
                    return Task::none();
                };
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
        let Some(f) = self.tp() else {
            return Task::none();
        };
        if f.busy || f.picked.waiting() {
            return Task::none();
        }
        match f.purpose.clone() {
            // The new-session dialog's tree is its own: nothing to confirm.
            TpFor::New => Task::none(),
            TpFor::Profile => {
                let picked = f.picked.clone().without_bases();
                let back = f.back.take();
                self.modal = back.map(|b| *b);
                if let Some(e) = self.settings.cfg_edit.as_mut() {
                    e.targets = Some(picked);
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
        let Some(f) = self.tp_view() else {
            return Task::none();
        };
        let Some(goal) = f.goto.clone() else {
            return Task::none();
        };
        let remote = goal.host.is_some();
        let done = ancestors(&goal.path, remote).into_iter().all(|p| {
            matches!(
                f.lists.get(&Place {
                    host: goal.host.clone(),
                    path: p,
                    via: goal.via.clone()
                }),
                Some(Listing::Ready(..) | Listing::Failed(_))
            )
        });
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

    /// Scroll the 새 호스트 추가 box into view (the row above it on top).
    fn tp_scroll_box(&self) -> Task<Message> {
        let Some(f) = self.tp_view() else {
            return Task::none();
        };
        f.box_row.set(None);
        let _ = self.tp_rows(f);
        match f.box_row.get() {
            Some(r) => iced::widget::operation::scrollable::scroll_to(
                LIST_ID,
                iced::widget::operation::scrollable::AbsoluteOffset { x: None, y: Some(r.saturating_sub(2) as f32 * ROW_H) },
                iced::widget::operation::Animation::Instant,
            ),
            None => Task::none(),
        }
    }

    fn tp_rows_before(&self, i: usize) -> usize {
        self.tp_view().map_or(0, |f| self.tp_rows(f).1[i])
    }

    /// Open the tree down to `n`, highlight it and scroll to it (a folder: once its parents
    /// are listed).
    fn tp_reveal(&mut self, n: Node) -> Task<Message> {
        let Some(f) = self.tp() else {
            return Task::none();
        };
        let mut loads: Vec<Place> = Vec::new();
        let mut hosts: Vec<String> = Vec::new();
        let open_host = |f: &mut TargetPickForm, h: &str, hosts: &mut Vec<String>| {
            f.folded[1] = false;
            if f.open.insert(Node::Host(h.to_owned())) {
                hosts.push(h.to_owned());
            }
        };
        match &n {
            Node::Original(id) | Node::Branch(id, _) => {
                f.folded[0] = false;
                f.open.insert(Node::Repo(id.clone()));
                f.more.insert(id.clone());
            }
            Node::Repo(_) => f.folded[0] = false,
            Node::Pc => f.folded[2] = false,
            Node::Host(h) => {
                f.folded[1] = false;
                let _ = h;
            }
            Node::Container(h, _) => {
                open_host(f, h, &mut hosts);
                f.open.insert(Node::Containers(h.clone()));
            }
            Node::Dir(p) => {
                match (&p.host, &p.via) {
                    (Some(h), via) => {
                        open_host(f, h, &mut hosts);
                        if let Some(v) = via {
                            f.open.insert(Node::Containers(h.clone()));
                            if f.open.insert(Node::Container(h.clone(), v.clone())) {
                                loads.push(Place {
                                    host: Some(h.clone()),
                                    path: "/".into(),
                                    via: Some(v.clone()),
                                });
                            }
                        }
                    }
                    (None, _) => f.folded[2] = false,
                }
                let remote = p.host.is_some();
                for a in ancestors(&p.path, remote) {
                    if norm(&a) == norm(&p.path) {
                        break;
                    }
                    let pl = Place {
                        host: p.host.clone(),
                        path: a,
                        via: p.via.clone(),
                    };
                    f.open.insert(Node::Dir(pl.clone()));
                    loads.push(pl);
                }
                f.goto = Some(p.clone());
            }
            Node::Containers(_) | Node::Section(_) => {}
        }
        f.sel = Some(n.clone());
        let mut tasks: Vec<Task<Message>> = Vec::new();
        for h in hosts {
            tasks.push(self.tp_load(Place {
                host: Some(h.clone()),
                path: "/".into(),
                via: None,
            }));
            tasks.push(self.tp_detect(&h));
        }
        for pl in loads {
            tasks.push(self.tp_load(pl));
        }
        if matches!(n, Node::Dir(_)) {
            tasks.push(self.tp_scroll_goto());
        } else if let Some(f) = self.tp_view() {
            f.sel_row.set(None);
            let _ = self.tp_rows(f);
            if let Some(r) = f.sel_row.get() {
                tasks.push(iced::widget::operation::scrollable::scroll_to(
                    LIST_ID,
                    iced::widget::operation::scrollable::AbsoluteOffset {
                        x: None,
                        y: Some(r.saturating_sub(3) as f32 * ROW_H),
                    },
                    iced::widget::operation::Animation::Instant,
                ));
            }
        }
        Task::batch(tasks)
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
        let hosts = self.tp_hosts(f);
        let used_host = |h: &str| {
            f.picked
                .ssh
                .iter()
                .chain(&f.locked.ssh)
                .any(|s| s.host == h)
        };
        // 고른 것만: only the sections with something chosen.
        let shown = if f.only {
            [
                !f.picked.repos.is_empty() || !f.locked.repos.is_empty(),
                hosts.iter().any(|(h, _)| used_host(h)),
                f.picked.pc
                    || f.locked.pc
                    || !f.picked.dirs.is_empty()
                    || !f.locked.dirs.is_empty(),
            ]
        } else {
            [true; 3]
        };

        // Repositories.
        at[0] = rows.len();
        if shown[0] {
            section(
                f,
                &mut rows,
                0,
                tr::tp_sec_repos(),
                f.picked.repos.len(),
                tr::tp_repos_count(self.repos.len() as i64),
            );
            if !f.folded[0] {
                let before = rows.len();
                for r in self.repos_by_recent() {
                    let used = f.locked.repo(&r.id).is_some() || f.picked.repo(&r.id).is_some();
                    if f.only && !used {
                        continue;
                    }
                    let name_hit = crate::new_session_repos::matches(filter, r);
                    let branch_hit = !name_hit
                        && !filter.is_empty()
                        && self
                            .tp_branches(f, r)
                            .iter()
                            .any(|b| b.to_lowercase().contains(filter));
                    if !name_hit && !branch_hit {
                        continue;
                    }
                    self.tp_repo_rows(f, r, if branch_hit { filter } else { "" }, &mut rows);
                }
                if rows.len() == before {
                    let t = if self.repos.is_empty() {
                        tr::tp_no_repos_registered()
                    } else {
                        tr::tp_no_repos()
                    };
                    rows.push(note_row(t));
                }
            }
        }

        // SSH hosts.
        at[1] = rows.len();
        if shown[1] {
            section(
                f,
                &mut rows,
                1,
                tr::tp_sec_ssh(),
                f.picked.ssh.len(),
                tr::tp_hosts_count(hosts.len() as i64),
            );
            if !f.folded[1] {
                let before = rows.len();
                for (h, account) in &hosts {
                    if f.only {
                        if used_host(h) {
                            self.tp_only_host(f, h, account.as_deref(), &mut rows);
                        }
                        continue;
                    }
                    let place = Place {
                        host: Some(h.clone()),
                        path: "/".into(),
                        via: None,
                    };
                    let hit = filter.is_empty()
                        || h.to_lowercase().contains(filter)
                        || account
                            .as_deref()
                            .is_some_and(|a| a.to_lowercase().contains(filter))
                        || (f.open.contains(&Node::Host(h.clone()))
                            && self.tp_deep(f, &place, filter));
                    if !hit {
                        continue;
                    }
                    self.tp_host_rows(f, h, account.as_deref(), filter, &mut rows);
                }
                if rows.len() == before {
                    let t = if hosts.is_empty() {
                        tr::tp_no_hosts_config()
                    } else {
                        tr::tp_no_hosts()
                    };
                    rows.push(note_row(t));
                }
                if !f.only {
                    self.tp_new_host_rows(f, &mut rows);
                }
            }
        }

        // This PC.
        at[2] = rows.len();
        if shown[2] {
            let n = f.picked.dirs.len() + usize::from(f.picked.pc);
            section(f, &mut rows, 2, tr::tp_sec_local(), n, String::new());
            if !f.folded[2] {
                let pc_text = tr::tp_pc();
                if (!f.only || f.picked.pc || f.locked.pc)
                    && (filter.is_empty() || pc_text.to_lowercase().contains(filter))
                {
                    let locked = f.locked.pc;
                    let on = f.picked.pc || locked;
                    let mut right: Vec<El<'a>> = Vec::new();
                    if on {
                        right.push(hint(tr::tp_pc_covers(), false));
                    }
                    right.push(check(on, (!locked).then_some(move |v| tm(TpMsg::Pc(v)))));
                    item(
                        f,
                        &mut rows,
                        Node::Pc,
                        0,
                        None,
                        Icon::DeviceLaptop,
                        pc_text,
                        tr::tp_pc_sub(),
                        right,
                        false,
                    );
                }
                if f.only {
                    let dirs: Vec<String> = f
                        .locked
                        .dirs
                        .iter()
                        .chain(&f.picked.dirs)
                        .cloned()
                        .collect();
                    self.tp_only_paths(f, None, None, &dirs, 0, &mut rows);
                } else {
                    for e in self.pc_starts.iter().flatten() {
                        let place = Place {
                            host: None,
                            path: e.path.clone(),
                            via: None,
                        };
                        let hit = filter.is_empty()
                            || e.name.to_lowercase().contains(filter)
                            || self.tp_deep(f, &place, filter);
                        if hit {
                            self.tp_dir_rows(
                                f,
                                &place,
                                e.name.clone(),
                                e.path.clone(),
                                0,
                                filter,
                                &mut rows,
                            );
                        }
                    }
                }
            }
        }
        if f.only && rows.is_empty() {
            rows.push(note_row(tr::tp_only_none()));
        }
        (rows, at)
    }

    /// Does an open, loaded folder below `place` match the filter?
    fn tp_deep(&self, f: &TargetPickForm, place: &Place, filter: &str) -> bool {
        if filter.is_empty() || !f.open.contains(&Node::Dir(place.clone())) && place.path != "/" {
            return false;
        }
        let Some(Listing::Ready(entries, _)) = f.lists.get(place) else {
            return false;
        };
        entries.iter().any(|e| {
            let c = Place {
                host: place.host.clone(),
                path: e.path.clone(),
                via: place.via.clone(),
            };
            e.name.to_lowercase().contains(filter) || self.tp_deep(f, &c, filter)
        })
    }

    /// The branches a repository's worktree can start from: its default base first, then
    /// origin's (and a chosen one origin does not list). A profile keeps no base: only the
    /// default.
    fn tp_branches(&self, f: &TargetPickForm, r: &meninx_client::RepoInfo) -> Vec<String> {
        let mut v = vec![r.default_base.clone().unwrap_or_else(|| r.base.clone())];
        if f.purpose == TpFor::Profile {
            return v;
        }
        for b in self.origin_branches.get(&r.id).into_iter().flatten() {
            if !v.contains(b) {
                v.push(b.clone());
            }
        }
        for u in [f.picked.repo(&r.id), f.locked.repo(&r.id)]
            .into_iter()
            .flatten()
        {
            if let RepoUse::Worktree(Some(b)) = u
                && !v.contains(b)
            {
                v.push(b.clone());
            }
        }
        v
    }

    /// A repository row and, open, 원본 레포 and its branches (`branch_filter`: only the
    /// branches the search matches, the repository's name did not).
    fn tp_repo_rows<'a>(
        &'a self,
        f: &'a TargetPickForm,
        r: &'a meninx_client::RepoInfo,
        branch_filter: &str,
        rows: &mut Vec<El<'a>>,
    ) {
        let locked = f.locked.repo(&r.id);
        let u = locked.or(f.picked.repo(&r.id));
        let node = Node::Repo(r.id.clone());
        let open = f.only || !branch_filter.is_empty() || f.open.contains(&node);
        let branches = self.tp_branches(f, r);
        let default_base = branches[0].clone();
        let can = locked.is_none();
        let mut right: Vec<El<'a>> = Vec::new();
        if locked.is_some() {
            right.push(hint(tr::tp_has(), false));
        }
        match u {
            Some(RepoUse::Worktree(b)) => right.push(hint(
                tr::tp_sum_worktree(b.as_deref().unwrap_or(&default_base)),
                false,
            )),
            Some(RepoUse::Original) => right.push(hint(tr::tp_sum_original(), false)),
            None => {}
        }
        let id = r.id.clone();
        right.push(check(
            u.is_some(),
            can.then_some(move |v: bool| {
                tm(TpMsg::Repo(
                    id.clone(),
                    v.then_some(RepoUse::Worktree(None)),
                ))
            }),
        ));
        item(
            f,
            rows,
            node,
            0,
            Some(open),
            Icon::GitBranch,
            r.name.clone(),
            r.path.clone(),
            right,
            false,
        );
        if !open {
            return;
        }
        let set = |want: RepoUse| {
            let id = r.id.clone();
            move |v: bool| tm(TpMsg::Repo(id.clone(), v.then(|| want.clone())))
        };
        let orig = u == Some(&RepoUse::Original);
        if branch_filter.is_empty() && (!f.only || orig) {
            let right = vec![check(orig, can.then(|| set(RepoUse::Original)))];
            item(
                f,
                rows,
                Node::Original(r.id.clone()),
                1,
                None,
                Icon::FolderOpen,
                tr::tp_original(),
                String::new(),
                right,
                false,
            );
        }
        if branch_filter.is_empty() && !f.only {
            rows.push(sep_row(1));
        }
        let on_branch = |b: &str| match u {
            Some(RepoUse::Worktree(None)) => b == default_base,
            Some(RepoUse::Worktree(Some(x))) => x == b,
            _ => false,
        };
        let mut shown: Vec<&String> = branches
            .iter()
            .filter(|b| {
                if f.only {
                    on_branch(b)
                } else {
                    branch_filter.is_empty() || b.to_lowercase().contains(branch_filter)
                }
            })
            .collect();
        let all = shown.len();
        let cut =
            !f.only && branch_filter.is_empty() && !f.more.contains(&r.id) && all > BRANCHES_SHOWN;
        if cut {
            shown.truncate(BRANCHES_SHOWN);
        }
        for b in shown {
            let on = on_branch(b);
            let is_default = *b == default_base;
            let mut right: Vec<El<'a>> = Vec::new();
            if on {
                right.push(hint(tr::tp_worktree(), false));
            }
            right.push(check(
                on,
                can.then(|| set(RepoUse::Worktree((!is_default).then(|| b.clone())))),
            ));
            let sub = if is_default {
                tr::tp_default()
            } else {
                String::new()
            };
            item(
                f,
                rows,
                Node::Branch(r.id.clone(), b.clone()),
                1,
                None,
                Icon::GitBranch,
                b.clone(),
                sub,
                right,
                false,
            );
        }
        if cut {
            rows.push(link_row(
                1,
                tr::tp_more_branches((all - BRANCHES_SHOWN) as i64),
                tm(TpMsg::More(r.id.clone())),
            ));
        }
    }

    fn tp_host_rows<'a>(&'a self, f: &'a TargetPickForm, h: &str, account: Option<&str>, filter: &str, rows: &mut Vec<El<'a>>) {
        let node = Node::Host(h.to_owned());
        let open = f.open.contains(&node);
        let root = Place {
            host: Some(h.to_owned()),
            path: "/".into(),
            via: None,
        };
        let failed = match f.lists.get(&root) {
            Some(Listing::Failed(e)) => Some(e.clone()),
            _ => None,
        };
        let home = match f.homes.get(h) {
            Some(Ok(p)) => Some(p.as_str()),
            _ => None,
        };
        let is_home = |s: &SshPick| {
            s.host == h && s.via.is_none() && (s.path.is_empty() || Some(s.path.as_str()) == home)
        };
        let locked = f.locked.ssh.iter().any(is_home);
        let on = locked || f.picked.ssh.iter().any(is_home);
        let part = !on
            && f.picked
                .ssh
                .iter()
                .chain(&f.locked.ssh)
                .any(|s| s.host == h);
        let mut right: Vec<El<'a>> = Vec::new();
        if failed.is_some() {
            right.push(
                text(tr::tp_host_failed())
                    .size(11)
                    .color(style::RED)
                    .boxed(),
            );
        } else {
            if f.picked
                .ssh
                .iter()
                .any(|s| s.host == h && s.path.is_empty())
            {
                right.push(hint(tr::tree_loading(), false));
            } else if locked {
                right.push(hint(tr::tp_has(), false));
            }
            let host = h.to_owned();
            right.push(tip(
                mark(
                    on,
                    part,
                    (!locked).then_some(move |v| tm(TpMsg::Ssh(host.clone(), String::new(), v))),
                ),
                tr::tp_host_home(),
            ));
        }
        let sub = account.map(str::to_owned).unwrap_or_default();
        item(
            f,
            rows,
            node,
            0,
            Some(open),
            Icon::Server,
            h.to_owned(),
            sub,
            right,
            false,
        );
        if !open {
            return;
        }
        if let Some(e) = failed {
            rows.push(failed_row(1, e, h.to_owned()));
            return;
        }
        self.tp_container_rows(f, h, filter, rows);
        rows.push(sep_row(1));
        self.tp_children(f, &root, 1, filter, rows);
    }

    /// 고른 것만 under a host: its row, its containers with what is chosen behind them, then
    /// the chosen folders, each with the folders down to it.
    fn tp_only_host<'a>(
        &'a self,
        f: &'a TargetPickForm,
        h: &str,
        account: Option<&str>,
        rows: &mut Vec<El<'a>>,
    ) {
        let picks: Vec<&SshPick> = f
            .locked
            .ssh
            .iter()
            .chain(&f.picked.ssh)
            .filter(|s| s.host == h)
            .collect();
        let home = match f.homes.get(h) {
            Some(Ok(p)) => Some(p.as_str()),
            _ => None,
        };
        let is_home =
            |s: &SshPick| s.via.is_none() && (s.path.is_empty() || Some(s.path.as_str()) == home);
        let on = picks.iter().any(|s| is_home(s));
        let locked = f.locked.ssh.iter().any(|s| s.host == h && is_home(s));
        let host = h.to_owned();
        let right = vec![mark(
            on,
            !on,
            (!locked).then_some(move |v| tm(TpMsg::Ssh(host.clone(), String::new(), v))),
        )];
        let sub = account.map(str::to_owned).unwrap_or_default();
        item(
            f,
            rows,
            Node::Host(h.to_owned()),
            0,
            Some(true),
            Icon::Server,
            h.to_owned(),
            sub,
            right,
            false,
        );
        let mut vias: Vec<&str> = Vec::new();
        for s in &picks {
            if let Some(v) = s.via.as_deref()
                && !vias.contains(&v)
            {
                vias.push(v);
            }
        }
        if !vias.is_empty() {
            item(
                f,
                rows,
                Node::Containers(h.to_owned()),
                1,
                Some(true),
                Icon::Package,
                tr::tp_containers_name(),
                String::new(),
                Vec::new(),
                false,
            );
            for v in &vias {
                let same = |s: &SshPick| s.host == h && s.via.as_deref() == Some(*v);
                let root_on = picks.iter().any(|s| same(s) && s.path == "/");
                let locked = f.locked.ssh.iter().any(|s| same(s) && s.path == "/");
                let (host, via) = (h.to_owned(), v.to_string());
                let right = vec![mark(
                    root_on,
                    !root_on,
                    (!locked).then_some(move |x| {
                        tm(TpMsg::InVia(host.clone(), via.clone(), "/".into(), x))
                    }),
                )];
                let name = self.tp_via_name(f, h, v);
                item(
                    f,
                    rows,
                    Node::Container(h.to_owned(), v.to_string()),
                    2,
                    Some(true),
                    Icon::Package,
                    name,
                    v.to_string(),
                    right,
                    false,
                );
                let paths: Vec<String> = picks
                    .iter()
                    .filter(|s| same(s) && s.path != "/")
                    .map(|s| s.path.clone())
                    .collect();
                self.tp_only_paths(f, Some(h), Some(v), &paths, 3, rows);
            }
        }
        let plain: Vec<String> = picks
            .iter()
            .filter(|s| s.via.is_none() && !is_home(s))
            .map(|s| s.path.clone())
            .collect();
        if !vias.is_empty() && !plain.is_empty() {
            rows.push(sep_row(1));
        }
        self.tp_only_paths(f, Some(h), None, &plain, 1, rows);
    }

    /// A container's name (`via.detect`'s), else its prefix.
    fn tp_via_name(&self, f: &TargetPickForm, h: &str, via: &str) -> String {
        match f.containers.get(h) {
            Some(Containers::Ready(t)) => t
                .iter()
                .find(|t| t.via == via)
                .map_or_else(|| via.to_owned(), |t| t.name.clone()),
            _ => via.to_owned(),
        }
    }

    /// 고른 것만: the chosen folders `paths` (of `host` behind `via`, or of this PC) with the
    /// folders down to each, a tree from `depth`; a folder above a chosen one is partly checked.
    fn tp_only_paths<'a>(
        &'a self,
        f: &'a TargetPickForm,
        host: Option<&str>,
        via: Option<&str>,
        paths: &[String],
        depth: u16,
        rows: &mut Vec<El<'a>>,
    ) {
        let remote = host.is_some();
        let key = |p: &str| {
            if remote {
                p.trim_end_matches('/').to_owned()
            } else {
                norm(p)
            }
        };
        let parts = |p: &str| -> Vec<String> {
            key(p)
                .split(['/', '\\'])
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let mut all: Vec<String> = Vec::new();
        for p in paths {
            for a in ancestors(p, remote) {
                if a == "/" || all.iter().any(|x| key(x) == key(&a)) {
                    continue;
                }
                all.push(a);
            }
        }
        all.sort_by_key(|a| parts(a));
        for a in all {
            let n = parts(&a).len();
            let on = paths.iter().any(|p| key(p) == key(&a));
            let locked = match host {
                Some(h) => f
                    .locked
                    .ssh
                    .iter()
                    .any(|s| s.host == h && s.via.as_deref() == via && key(&s.path) == key(&a)),
                None => f.locked.dirs.iter().any(|d| key(d) == key(&a)),
            };
            let name = if !remote && n == 1 {
                a.clone()
            } else {
                a.rsplit(['/', '\\'])
                    .find(|s| !s.is_empty())
                    .unwrap_or(&a)
                    .to_owned()
            };
            let place = Place {
                host: host.map(str::to_owned),
                path: a.clone(),
                via: via.map(str::to_owned),
            };
            let right = vec![mark(on, !on, (!locked).then(|| dir_toggle(&place)))];
            let d = depth + n.saturating_sub(1) as u16;
            item(
                f,
                rows,
                Node::Dir(place),
                d,
                Some(true),
                Icon::FolderOpen,
                name,
                String::new(),
                right,
                false,
            );
        }
    }

    /// Under an opened host: 컨테이너 N, opened into each container (its folders behind its
    /// prefix) and ＋ 다른 컨테이너 (명령 입력)….
    fn tp_container_rows<'a>(&'a self, f: &'a TargetPickForm, h: &str, filter: &str, rows: &mut Vec<El<'a>>) {
        let node = Node::Containers(h.to_owned());
        let open = f.open.contains(&node);
        let mine: Vec<&(String, String)> = f.extra_vias.iter().filter(|(x, _)| x == h).collect();
        let (name, sub, list): (String, String, &[meninx_client::ViaTarget]) = match f.containers.get(h) {
            Some(Containers::Ready(t)) => (tr::tp_containers(t.len() as i64 + mine.len() as i64), String::new(), t),
            Some(Containers::Failed(e)) => (tr::tp_containers(mine.len() as i64), e.clone(), &[]),
            _ => (tr::tp_containers_name(), tr::tree_loading(), &[]),
        };
        let chosen = f
            .picked
            .ssh
            .iter()
            .filter(|s| s.host == h && s.via.is_some())
            .count();
        let right = if chosen > 0 {
            vec![hint(tr::tp_chosen(chosen as i64), false)]
        } else {
            Vec::new()
        };
        item(
            f,
            rows,
            node,
            1,
            Some(open),
            Icon::Package,
            name,
            sub,
            right,
            false,
        );
        if !open {
            return;
        }
        for t in list {
            self.tp_via_rows(f, h, &t.via, t.name.clone(), t.image.clone(), filter, rows);
        }
        for (_, v) in mine {
            self.tp_via_rows(f, h, v, v.clone(), String::new(), filter, rows);
        }
        match &f.via_input {
            Some((x, text)) if x == h => {
                let input = text_input(tr::tp_via_placeholder(), text)
                    .id(VIA_ID)
                    .style(style::input)
                    .on_submit(tm(TpMsg::ViaSubmit))
                    .size(12)
                    .padding([3, 6])
                    .font(style::mono());
                let host = h.to_owned();
                let input = input.on_input(move |t| tm(TpMsg::ViaInput(Some((host.clone(), t)))));
                rows.push(
                    container(row![space().width(2.0 * 18.0 + 22.0), input].align_y(Alignment::Center))
                        .padding([0, 10])
                        .height(ROW_H)
                        .width(Fill)
                        .align_y(Alignment::Center)
                        .boxed(),
                );
            }
            _ => rows.push(link_row(
                2,
                tr::tp_other_container(),
                tm(TpMsg::ViaInput(Some((h.to_owned(), String::new())))),
            )),
        }
    }

    /// A container row (its checkbox: its `/`) and, when open, its folders.
    #[allow(clippy::too_many_arguments)]
    fn tp_via_rows<'a>(
        &'a self,
        f: &'a TargetPickForm,
        h: &str,
        via: &str,
        name: String,
        sub: String,
        filter: &str,
        rows: &mut Vec<El<'a>>,
    ) {
        let node = Node::Container(h.to_owned(), via.to_owned());
        let open = f.open.contains(&node);
        let in_it = |s: &SshPick| s.host == h && s.via.as_deref() == Some(via);
        let same = |s: &SshPick| in_it(s) && s.path == "/";
        let locked = f.locked.ssh.iter().any(same);
        let on = locked || f.picked.ssh.iter().any(same);
        let part = !on && f.picked.ssh.iter().chain(&f.locked.ssh).any(in_it);
        let mut right: Vec<El<'a>> = Vec::new();
        if locked {
            right.push(hint(tr::tp_has(), false));
        }
        let (host, v) = (h.to_owned(), via.to_owned());
        right.push(tip(
            mark(
                on,
                part,
                (!locked)
                    .then_some(move |x| tm(TpMsg::InVia(host.clone(), v.clone(), "/".into(), x))),
            ),
            via.to_owned(),
        ));
        item(
            f,
            rows,
            node,
            2,
            Some(open),
            Icon::Package,
            name,
            sub,
            right,
            false,
        );
        if open {
            let root = Place { host: Some(h.to_owned()), path: "/".into(), via: Some(via.to_owned()) };
            self.tp_children(f, &root, 3, filter, rows);
        }
    }

    /// ＋ 새 호스트 추가… and, open, its box: 호스트 and 비밀번호 on their own rows, 저장, the
    /// keys of a host met for the first time, then a note on the left and 연결 on the right.
    fn tp_new_host_rows<'a>(&'a self, f: &'a TargetPickForm, rows: &mut Vec<El<'a>>) {
        let open = f.new_host.is_some();
        f.box_row.set(Some(rows.len()));
        rows.push(
            button(
                row![
                    space().width(16),
                    icons::icon(if open { Icon::Minus } else { Icon::Plus }, 13.0, style::ACCENT_TEXT),
                    text(tr::tp_new_host()).size(13).color(style::ACCENT_TEXT),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([0, 10])
            .height(ROW_H)
            .width(Fill)
            .style(button::text)
            .on_press(tm(TpMsg::NewHost(!open)))
            .boxed(),
        );
        let Some(n) = &f.new_host else { return };
        let busy = matches!(n.stage, HostStage::Checking | HostStage::Connecting);
        let boxed = |content: El<'a>| -> El<'a> {
            container(row![space().width(40), content].align_y(Alignment::Center))
                .padding([0, 10])
                .height(ROW_H)
                .width(Fill)
                .align_y(Alignment::Center)
                .boxed()
        };
        let field = |label: String, input: El<'a>| -> El<'a> {
            row![text(label).size(12).color(style::DIM).width(80), input].spacing(8).align_y(Alignment::Center).boxed()
        };
        let mut host = text_input(tr::tp_host_placeholder(), &n.host)
            .id(HOST_ID)
            .size(12)
            .padding([3, 6])
            .font(style::mono())
            .style(style::input);
        let mut pass = text_input(tr::tp_password_placeholder(), &n.password)
            .id(PASS_ID)
            .secure(true)
            .size(12)
            .padding([3, 6])
            .style(style::input);
        if !busy {
            host = host.on_input(|t| tm(TpMsg::HostText(t))).on_submit(tm(TpMsg::Connect));
            pass = pass.on_input(|t| tm(TpMsg::PassText(t))).on_submit(tm(TpMsg::Connect));
        }
        rows.push(boxed(field(tr::tp_host(), host.boxed())));
        rows.push(boxed(field(tr::tp_password(), pass.boxed())));
        rows.push(boxed(
            checkbox(n.save)
                .label(tr::tp_save_password())
                .on_toggle_maybe((!busy).then_some(|v| tm(TpMsg::SavePass(v))))
                .size(14)
                .text_size(12)
                .boxed(),
        ));
        if let HostStage::Confirm(k) = &n.stage {
            rows.push(boxed(text(tr::tp_first_connect(&k.address)).size(12).color(style::AMBER).boxed()));
            for (kind, fp) in &k.keys {
                rows.push(boxed(
                    row![
                        text(kind.clone()).size(11).color(style::DIM).width(150),
                        text(fp.clone()).size(12).font(style::mono()).wrapping(text::Wrapping::None),
                    ]
                    .align_y(Alignment::Center)
                    .boxed(),
                ));
            }
        }
        let note: El<'a> = match (&n.error, &n.stage) {
            (Some(e), _) => text(e.clone()).size(11).color(style::RED).wrapping(text::Wrapping::None).ellipsis(text::Ellipsis::End).width(Fill).boxed(),
            (None, HostStage::Checking | HostStage::Connecting) => hint(tr::tp_connecting(), false),
            (None, _) => text(tr::tp_new_host_note()).size(11).color(style::FAINT).wrapping(text::Wrapping::None).ellipsis(text::Ellipsis::End).width(Fill).boxed(),
        };
        let label = if matches!(n.stage, HostStage::Confirm(_)) { tr::tp_trust_connect() } else { tr::tp_connect() };
        let go = button(text(label).size(12))
            .padding([2, 12])
            .style(button::primary)
            .on_press_maybe((!busy && !n.host.trim().is_empty()).then(|| tm(TpMsg::Connect)));
        rows.push(boxed(row![container(note).width(Fill), go].spacing(8).align_y(Alignment::Center).boxed()));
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
        let (on, part, enabled) = match &place.host {
            None => {
                let mine = f.picked.dirs.iter().any(|d| norm(d) == norm(&path));
                let locked = f.locked.dirs.iter().any(|d| norm(d) == norm(&path));
                let parent = f.picked.pc
                    || f.locked.pc
                    || f.picked.dirs.iter().chain(&f.locked.dirs).any(|d| under(&path, d));
                let part = f
                    .picked
                    .dirs
                    .iter()
                    .chain(&f.locked.dirs)
                    .any(|d| under(d, &path));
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
                    (false, false, false)
                } else if locked {
                    right.push(hint(tr::tp_has(), false));
                    (true, false, false)
                } else if parent {
                    right.push(hint(tr::tp_in_parent(), false));
                    dim = true;
                    (true, false, false)
                } else {
                    (mine, part, true)
                }
            }
            Some(h) => {
                let same = |s: &SshPick| &s.host == h && s.via == place.via;
                let mine = f.picked.ssh.iter().any(|s| same(s) && s.path == path);
                let locked = f.locked.ssh.iter().any(|s| same(s) && s.path == path);
                let parent = f.picked.ssh.iter().chain(&f.locked.ssh).any(|s| same(s) && !s.path.is_empty() && under_remote(&path, &s.path));
                let part = f
                    .picked
                    .ssh
                    .iter()
                    .chain(&f.locked.ssh)
                    .any(|s| same(s) && under_remote(&s.path, &path));
                if locked {
                    right.push(hint(tr::tp_has(), false));
                    (true, false, false)
                } else if parent {
                    right.push(hint(tr::tp_in_parent(), false));
                    dim = true;
                    (true, false, false)
                } else {
                    (mine, part, true)
                }
            }
        };
        let p = Place {
            host: place.host.clone(),
            path: path.clone(),
            via: place.via.clone(),
        };
        right.push(mark(on, part, enabled.then(|| dir_toggle(&p))));
        let sub = if depth == 0 { path.clone() } else { String::new() };
        let icon = if open { Icon::FolderOpen } else { Icon::Folder };
        item(
            f,
            rows,
            node,
            depth,
            Some(open),
            icon,
            name,
            sub,
            right,
            dim,
        );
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
                    let c = Place {
                        host: place.host.clone(),
                        path: e.path.clone(),
                        via: place.via.clone(),
                    };
                    if filter.is_empty()
                        || e.name.to_lowercase().contains(filter)
                        || self.tp_deep(f, &c, filter)
                    {
                        self.tp_dir_rows(
                            f,
                            &c,
                            e.name.clone(),
                            e.path.clone(),
                            depth,
                            filter,
                            rows,
                        );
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

    /// The chosen targets, one row each (the new-session dialog's list beside the tree): an
    /// icon of its kind, its name and, under it, what it is; a click shows it in the tree, ✕
    /// takes it out.
    pub(crate) fn tp_picked_list<'a>(&'a self, f: &'a TargetPickForm, enabled: bool) -> El<'a> {
        let mut list: Column<El<'a>> = Column::new().spacing(2);
        // `kind` stays whole before `t2`, which loses its start when too long (a path).
        let entry = |icon: Icon,
                     color: iced::Color,
                     t1: String,
                     kind: Option<String>,
                     t2: String,
                     node: Node,
                     remove: Message|
         -> El<'a> {
            let badge = container(icons::icon(icon, 13.0, color))
                .center(24)
                .style(move |_| container::Style {
                    background: Some(iced::Color { a: 0.16, ..color }.into()),
                    border: iced::Border {
                        radius: 5.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
            let mut sub = row![].spacing(4);
            if let Some(k) = kind {
                sub = sub.push(
                    text(format!("{k} ·"))
                        .size(11)
                        .color(style::DIM)
                        .wrapping(text::Wrapping::None),
                );
            }
            sub = sub.push(
                text(t2)
                    .size(11)
                    .color(style::FAINT)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::Start)
                    .width(Fill),
            );
            let label = column![
                text(t1)
                    .size(13)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End),
                sub
            ]
            .width(Fill);
            let x = button(icons::icon(Icon::X, 12.0, style::DIM))
                .padding(2)
                .style(button::text)
                .on_press_maybe(enabled.then_some(remove))
                .boxed();
            button(
                row![badge, label, tip(x, tr::targets_remove())]
                    .spacing(8)
                    .align_y(Alignment::Center),
            )
            .padding([4, 6])
            .width(Fill)
            .style(style::row(f.sel.as_ref() == Some(&node)))
            .on_press(tm(TpMsg::Reveal(node)))
            .boxed()
        };
        for (id, u) in &f.picked.repos {
            let repo = self.repos.iter().find(|r| &r.id == id);
            let name = repo.map_or_else(|| id.clone(), |r| r.name.clone());
            let remove = tm(TpMsg::Repo(id.clone(), None));
            list = list.push(match u {
                RepoUse::Worktree(b) => {
                    let base = b
                        .clone()
                        .or_else(|| {
                            repo.map(|r| r.default_base.clone().unwrap_or_else(|| r.base.clone()))
                        })
                        .unwrap_or_default();
                    entry(
                        Icon::GitBranch,
                        style::ACCENT_TEXT,
                        name,
                        None,
                        tr::tp_sum_worktree(&base),
                        Node::Branch(id.clone(), base.clone()),
                        remove,
                    )
                }
                RepoUse::Original => {
                    let path = repo.map(|r| r.path.clone()).unwrap_or_default();
                    entry(
                        Icon::FolderOpen,
                        style::AMBER,
                        name,
                        Some(tr::tp_sum_original()),
                        path,
                        Node::Original(id.clone()),
                        remove,
                    )
                }
            });
        }
        for s in &f.picked.ssh {
            let place = Place {
                host: Some(s.host.clone()),
                path: s.path.clone(),
                via: s.via.clone(),
            };
            let (t1, node) = match &s.via {
                Some(v) if s.path == "/" => (
                    self.tp_via_name(f, &s.host, v),
                    Node::Container(s.host.clone(), v.clone()),
                ),
                _ if s.path.is_empty()
                    || f.homes
                        .get(&s.host)
                        .is_some_and(|h| h.as_deref() == Ok(s.path.as_str())) =>
                {
                    (s.host.clone(), Node::Host(s.host.clone()))
                }
                _ => (
                    s.path
                        .rsplit('/')
                        .find(|x| !x.is_empty())
                        .unwrap_or("/")
                        .to_owned(),
                    Node::Dir(place.clone()),
                ),
            };
            let t2 = if s.path.is_empty() {
                format!("{}:~", s.host)
            } else {
                format!("{}:{}", s.host, s.path)
            };
            let kind = s.via.as_ref().map(|v| self.tp_via_name(f, &s.host, v));
            list = list.push(entry(
                Icon::Server,
                style::CYAN,
                t1,
                kind,
                t2,
                node,
                dir_toggle(&place)(false),
            ));
        }
        if f.picked.pc {
            list = list.push(entry(
                Icon::DeviceLaptop,
                style::PURPLE,
                tr::tp_pc(),
                None,
                tr::tp_pc_sub(),
                Node::Pc,
                tm(TpMsg::Pc(false)),
            ));
        }
        for d in &f.picked.dirs {
            let name = d
                .rsplit(['/', '\\'])
                .find(|x| !x.is_empty())
                .unwrap_or(d)
                .to_owned();
            let place = Place {
                host: None,
                path: d.clone(),
                via: None,
            };
            list = list.push(entry(
                Icon::Folder,
                style::PURPLE,
                name,
                None,
                d.clone(),
                Node::Dir(place),
                tm(TpMsg::Dir(d.clone(), false)),
            ));
        }
        if f.picked.is_empty() {
            list = list.push(
                container(text(tr::targets_none()).size(12).color(style::FAINT))
                    .padding([6, 8])
                    .boxed(),
            );
        }
        let only = button(
            text(if f.only {
                tr::tp_show_all()
            } else {
                tr::tp_show_chosen()
            })
            .size(12)
            .color(style::ACCENT_TEXT),
        )
        .padding([0, 4])
        .style(button::text)
        .on_press(tm(TpMsg::Only(!f.only)));
        let head = row![
            text(tr::tp_chosen_title()).size(12).color(style::DIM),
            text(f.picked.count().to_string())
                .size(12)
                .font(style::bold()),
            space().width(Fill),
            only,
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        container(column![container(head).padding([6, 8]), scroll(list).height(Fill)].spacing(2))
            .padding(2)
            .width(Fill)
            .height(Fill)
            .style(style::card)
            .boxed()
    }

    /// The tree with its input, the section jumps and 고른 것만 (`height`: the list's).
    pub(crate) fn tp_tree<'a>(&'a self, f: &'a TargetPickForm, height: iced::Length) -> El<'a> {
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
        column![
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
            container(scroll(list).id(LIST_ID).height(height))
                .padding(2)
                .width(Fill)
                .style(style::card),
        ]
        .spacing(8)
        .boxed()
    }

    /// The picker dialog (the profile page's, the session settings'): at most 85 % of the
    /// window tall, the tree scrolling inside.
    pub(crate) fn target_pick_card<'a>(&'a self, f: &'a TargetPickForm) -> El<'a> {
        let add = matches!(f.purpose, TpFor::Add(_));
        // The title, the note, the input, the bar and the buttons take about this much.
        let room = (self.win_h * 0.85 - 48.0 - 40.0 - 190.0).max(160.0);
        let mut c = column![
            text(if add { tr::tp_add_title() } else { tr::tp_title() }).size(18).font(style::bold()),
            text(if add { tr::tp_add_note() } else { tr::tp_note() }).size(12).color(style::DIM),
            self.tp_tree(f, iced::Length::Fixed(room)),
        ]
        .spacing(8);
        if let Some(e) = &f.error {
            c = c.push(crate::view::error_box(e));
        }
        let ready = self.connected() && !f.busy && !f.picked.waiting();
        c = c.push(
            row![
                text(tr::tp_chosen(f.picked.count() as i64))
                    .size(12)
                    .color(style::DIM),
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                button(
                    text(if f.busy {
                        tr::tp_adding()
                    } else {
                        tr::tp_select()
                    })
                    .size(13)
                )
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

/// What a folder's checkbox sends: of this PC, of a host, or behind a host's prefix.
fn dir_toggle(place: &Place) -> impl Fn(bool) -> Message + use<> {
    let p = place.clone();
    move |v: bool| match (&p.host, &p.via) {
        (Some(h), Some(x)) => tm(TpMsg::InVia(h.clone(), x.clone(), p.path.clone(), v)),
        (Some(h), None) => tm(TpMsg::Ssh(h.clone(), p.path.clone(), v)),
        (None, _) => tm(TpMsg::Dir(p.path.clone(), v)),
    }
}

/// A section header row: ▸/▾ (folds it), its name, how many are chosen, a count on the right;
/// a click highlights it, a double click folds it.
fn section<'a>(
    f: &TargetPickForm,
    rows: &mut Vec<El<'a>>,
    i: usize,
    name: String,
    chosen: usize,
    right: String,
) {
    let folded = f.folded[i];
    let node = Node::Section(i);
    let selected = f.sel.as_ref() == Some(&node);
    if selected {
        f.sel_row.set(Some(rows.len()));
    }
    let mut r = row![
        button(icons::icon(
            if folded {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            12.0,
            style::DIM
        ))
        .padding(2)
        .style(button::text)
        .on_press(tm(TpMsg::Fold(i))),
        text(name).size(12).font(style::bold()),
    ]
    .spacing(6)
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
    let bg = if selected {
        style::SELECTED
    } else {
        style::HEADER
    };
    let c = container(r)
        .padding([0, 8])
        .height(ROW_H)
        .width(Fill)
        .align_y(Alignment::Center)
        .style(style::bg(bg));
    rows.push(
        mouse_area(c)
            .on_press(tm(TpMsg::Select(node.clone())))
            .on_double_click(tm(TpMsg::Activate(node)))
            .boxed(),
    );
}

/// A tree row ([`line`]): a click highlights it, a double click opens or closes it (`open`:
/// whether it opens and is open).
#[allow(clippy::too_many_arguments)]
fn item<'a>(
    f: &TargetPickForm,
    rows: &mut Vec<El<'a>>,
    node: Node,
    depth: u16,
    open: Option<bool>,
    icon: Icon,
    name: String,
    sub: String,
    right: Vec<El<'a>>,
    dim: bool,
) {
    let selected = f.sel.as_ref() == Some(&node);
    if selected {
        f.sel_row.set(Some(rows.len()));
    }
    let chevron = open.map(|o| (o, tm(TpMsg::Toggle(node.clone()))));
    let content = line(depth, chevron, icon, name, sub, right, dim, selected);
    rows.push(
        mouse_area(content)
            .on_press(tm(TpMsg::Select(node.clone())))
            .on_double_click(tm(TpMsg::Activate(node)))
            .boxed(),
    );
}

/// A row: indent, ▸/▾ (when it opens), icon, name, faint sub-text, then `right`.
#[allow(clippy::too_many_arguments)]
fn line<'a>(
    depth: u16,
    chevron: Option<(bool, Message)>,
    icon: Icon,
    name: String,
    sub: String,
    right: Vec<El<'a>>,
    dim: bool,
    selected: bool,
) -> El<'a> {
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
    let c = container(r)
        .padding([0, 8])
        .height(ROW_H)
        .width(Fill)
        .align_y(Alignment::Center);
    if selected {
        c.style(|_| container::Style {
            background: Some(style::SELECTED.into()),
            border: iced::Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .boxed()
    } else {
        c.boxed()
    }
}

/// A thin line between a repository's 원본 레포 and its branches, a host's containers and its
/// folders.
fn sep_row<'a>(depth: u16) -> El<'a> {
    container(row![
        space().width(f32::from(depth) * 18.0 + 22.0),
        container(space())
            .height(1)
            .width(Fill)
            .style(style::bg(style::BORDER)),
    ])
    .padding([4, 10])
    .width(Fill)
    .boxed()
}

/// A link under a tree row (브랜치 N개 더 보기, ＋ 다른 컨테이너…).
fn link_row<'a>(depth: u16, t: String, msg: Message) -> El<'a> {
    container(
        row![
            space().width(f32::from(depth) * 18.0 + 22.0),
            button(text(t).size(12).color(style::ACCENT_TEXT))
                .padding([0, 4])
                .style(button::text)
                .on_press(msg),
        ]
        .align_y(Alignment::Center),
    )
    .padding([0, 10])
    .height(ROW_H)
    .width(Fill)
    .align_y(Alignment::Center)
    .boxed()
}

/// Under a host that could not be listed: the error and 비밀번호 입력… (the 새 호스트 추가 box
/// for it).
fn failed_row<'a>(depth: u16, e: String, host: String) -> El<'a> {
    let msg = text(e)
        .size(12)
        .color(style::RED)
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End)
        .width(Fill);
    let go = button(text(tr::tp_enter_password()).size(12))
        .padding([2, 10])
        .style(style::secondary)
        .on_press(tm(TpMsg::PassFor(host)));
    container(row![
        space().width(f32::from(depth) * 18.0 + 12.0),
        container(row![msg, go].spacing(10).align_y(Alignment::Center))
            .padding([4, 10])
            .width(Fill)
            .style(style::error_box),
    ])
    .padding([2, 10])
    .width(Fill)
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

/// A checkbox that is partly checked (`part`: something below it is chosen; a click checks
/// it) or else [`check`].
fn mark<'a, F: Fn(bool) -> Message + 'a>(on: bool, part: bool, f: Option<F>) -> El<'a> {
    if on || !part {
        return check(on, f);
    }
    let enabled = f.is_some();
    let boxed = container(icons::icon(
        Icon::Minus,
        11.0,
        if enabled {
            style::ACCENT_TEXT
        } else {
            style::FAINT
        },
    ))
    .center(15)
    .style(move |_| container::Style {
        background: Some(style::ACCENT_DISABLED.into()),
        border: iced::Border {
            radius: 3.0.into(),
            width: 1.5,
            color: if enabled { style::ACCENT } else { style::FAINT },
        },
        ..Default::default()
    });
    button(boxed)
        .padding(0)
        .style(button::text)
        .on_press_maybe(f.map(|f| f(true)))
        .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_paths_and_their_folders() {
        assert_eq!(typed_path("D:\\data").unwrap().host, None);
        assert_eq!(typed_path("box:/srv/app").unwrap(), Place { host: Some("box".into()), path: "/srv/app".into(), via: None });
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
