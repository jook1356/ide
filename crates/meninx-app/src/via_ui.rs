//! 들어가기: folders opened through a command prefix (`docs/via.md` "Explorer").
//!
//! - The explorer's entered roots: a bar of roots under the repo / folder header (the session's
//!   own folder, then each entered folder with its user and ✕), the 들어가기… button and the
//!   dialog it opens (detected containers, saved entries, a typed prefix, 저장).
//! - A folder the login account may not read (the padlock row, `fs-permission-owner`): when a
//!   container mounts it, a button under the error opens the same dialog on that folder.
//! - 설정 → 서버's 들어가기 list (the shown server's saved entries).
//! - The 새 세션 dialog's 들어가기 chips under 원격(SSH).
//!
//! Everything runs on the server (`via.*`, and the `fs.*` requests with a root's key as the
//! repo); these are the user's own actions, so nothing is asked (`docs/approvals.md`).

use std::collections::HashMap;

use iced::widget::{Column, Row, button, checkbox, column, container, row, space, text, text_input};
use iced::{Alignment, Border, Element, Fill, Task, Widget as _};
use meninx_client::{ProtoError, ViaDetection, ViaEntry, ViaRootInfo, ViaRunner, ViaTarget};
use meninx_views::scroll;

use crate::app::{Live, Message, Modal, ServerApp};
use crate::detail::{DetailMsg, ItemKey, qualify};
use crate::i18n::{self, tr};
use crate::icons::{self, Icon};
use crate::notices::Tone;
use crate::pc::Pc;
use crate::style;
use crate::view::{error_box, label, svg_button, tip};

type El<'a> = Element<'a, Message>;

/// Id of the dialog's prefix input.
pub const VIA_PREFIX_ID: &str = "via-prefix";

#[derive(Debug, Clone)]
pub enum ViaMsg {
    /// Open the dialog for a session.
    Enter(String),
    /// 자세히 of a folder of the shown root that could not be listed (session, root-relative
    /// folder): what went wrong, and a way in when a container holds the folder.
    Details(String, String),
    /// 컨테이너 안에서 열기 in that popup: the same popup becomes the choice of where to open.
    Pick,
    /// 세션에 맡기기 in that popup: it closes and the session's agent is asked to find a way in
    /// (`ask_prompt`; the agent opens the folder with `meninx_explorer_open_via`).
    AskAgent,
    /// The request was handed to the session (or why not).
    Asked(String, Result<(), ProtoError>),
    /// The dialog's detection answered.
    Detected(Result<ViaDetection, ProtoError>),
    /// A detected target / a saved entry picked in the dialog.
    Target(usize),
    Entry(usize),
    Prefix(String),
    Path(String),
    Save(bool),
    Submit,
    /// `via.root_add` answered (session).
    Added(String, Result<ViaRootInfo, ProtoError>),
    /// The explorer's roots dropdown opened / closed.
    RootsMenu(bool),
    /// A root picked in it (session, repo or root key): shown, the dropdown closed.
    ShowRoot(String, String),
    /// ✕ on an entered root (session, key), and its answer.
    Remove(String, String),
    Removed(String, String, Result<(), ProtoError>),
    /// Detection for a folder that could not be listed (session, repo, folder).
    Blocked(String, String, String, Result<ViaDetection, ProtoError>),
    /// The server's saved entries (loaded, or as kept after a change).
    Entries(Result<Vec<ViaEntry>, ProtoError>),
    // 설정 → 서버: the add row, delete with an inline confirm, detection.
    SetName(String),
    SetHost(String),
    SetPrefix(String),
    SetPath(String),
    SetAdd,
    SetDeleteArm(Option<usize>),
    SetDelete(usize),
    SetDetect,
    SetDetected(Result<ViaDetection, ProtoError>),
    SetAddTarget(usize),
    /// 새 세션 → 원격(SSH): 없음 (`None`), a typed prefix (`Some`), a saved entry.
    NewVia(Option<String>),
    NewEntry(usize),
}

/// What the 들어가기 popup shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The dialog of the explorer's 들어가기 button.
    Enter,
    /// Why a folder could not be listed.
    Details,
    /// Where to open that folder: the containers holding it.
    Pick,
}

/// The 들어가기 dialog.
pub struct ViaEnterForm {
    pub session: String,
    pub stage: Stage,
    /// The folder that could not be listed (repo, root-relative folder) and why.
    pub at: Option<(String, String)>,
    pub fs_error: Option<ProtoError>,
    /// The prefix of the entered root the folder is in (its path is then the one behind it).
    pub inside: Option<String>,
    /// The target picked in [`Stage::Pick`].
    pub target: Option<usize>,
    pub runner: ViaRunner,
    /// The folder that could not be opened (absolute on the host), when the dialog came from
    /// its padlock row.
    pub blocked: Option<String>,
    /// What can be entered there (`None`: asking).
    pub detection: Option<Result<ViaDetection, String>>,
    pub prefix: String,
    pub path: String,
    pub save: bool,
    pub busy: bool,
    pub error: Option<String>,
}

/// The server's saved entries and 설정 → 서버's section.
#[derive(Default)]
pub struct ViaState {
    pub entries: Option<Result<Vec<ViaEntry>, String>>,
    pub name: String,
    /// The add row's SSH host (empty: this PC).
    pub host: String,
    pub prefix: String,
    pub path: String,
    pub busy: bool,
    pub error: Option<String>,
    pub delete_armed: Option<usize>,
    /// Detection for the add row's host.
    pub detect: Option<Result<ViaDetection, String>>,
    pub detecting: bool,
}

impl ViaState {
    pub fn list(&self) -> &[ViaEntry] {
        match &self.entries {
            Some(Ok(l)) => l,
            _ => &[],
        }
    }
}

/// `이 PC` or the host.
pub(crate) fn runner_label(r: &ViaRunner) -> String {
    match r {
        ViaRunner::Local => tr::work_path_pc(),
        ViaRunner::Ssh { host } => host.clone(),
    }
}

/// What a root is called in a line: `name:/path`.
pub(crate) fn root_title(r: &ViaRootInfo) -> String {
    format!("{}:{}", r.name, r.path)
}

/// The entered root with this key in a session.
pub(crate) fn root_of<'a>(live: &'a Live, key: &str) -> Option<&'a ViaRootInfo> {
    live.info.via_roots.iter().find(|r| r.key == key)
}

fn join_abs(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        root.to_owned()
    } else {
        format!("{}/{rel}", root.trim_end_matches('/'))
    }
}

/// Does a session of this provider run an agent (not a plain shell)?
pub(crate) fn has_agent(provider: &str) -> bool {
    !provider.is_empty() && provider != "shell"
}

/// What 세션에 맡기기 asks the session's agent: the folder, where it is, what is known of the
/// refusal and of the containers holding it, and what to do. One line (a prompt).
pub(crate) fn ask_prompt(f: &ViaEnterForm) -> String {
    let e = f.fs_error.as_ref();
    let arg = |name: &str| e.and_then(|e| e.args.iter().find(|(k, _)| k == name)).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty());
    let path = f.blocked.as_deref().or(arg("path")).unwrap_or("/");
    let mut out = vec![match &f.runner {
        ViaRunner::Ssh { host } => tr::via_ask_blocked_ssh(path, host),
        ViaRunner::Local => tr::via_ask_blocked_local(path),
    }];
    if let Some(p) = &f.inside {
        out.push(tr::via_ask_inside(p));
    }
    if let Some(v) = arg("owner") {
        out.push(tr::via_ask_owner(v));
    }
    if let Some(v) = arg("mode") {
        out.push(tr::via_ask_mode(v));
    }
    if let Some(v) = arg("me") {
        out.push(tr::via_ask_account(v));
    }
    if let Some(e) = e.filter(|e| !e.id.starts_with("fs-permission")) {
        out.push(tr::via_ask_error(&i18n::proto_error(e)));
    }
    if let Some(Ok(d)) = &f.detection {
        let names: Vec<&str> = d.matches().map(|t| t.name.as_str()).collect();
        if !names.is_empty() {
            out.push(tr::via_ask_found(&names.join(", ")));
        }
    }
    out.push(tr::via_ask_do());
    out.join(" ")
}

/// A folder's listing error in a few words (the tree's row, the popup's title).
pub(crate) fn short_error(e: Option<&ProtoError>) -> String {
    if e.is_some_and(|e| e.id.starts_with("fs-permission")) {
        tr::fs_error_short_denied()
    } else {
        tr::fs_error_short()
    }
}

/// A small outlined badge (a root's user, a mount's 읽기 전용).
fn badge<'a>(label: String, color: iced::Color) -> El<'a> {
    container(text(label).size(10).font(style::mono()).color(color).wrapping(text::Wrapping::None))
        .padding([0, 5])
        .style(move |_| container::Style {
            border: Border {
                color,
                width: 1.0,
                radius: 7.0.into(),
            },
            ..Default::default()
        })
        .boxed()
}

impl ServerApp {
    /// Where a session's prefixes run: its SSH host, else the server's own machine.
    fn via_runner(&self, sid: &str) -> ViaRunner {
        match self.live(sid).and_then(|l| l.info.remote.as_ref()) {
            Some(r) => ViaRunner::Ssh { host: r.host.clone() },
            None => ViaRunner::Local,
        }
    }

    /// Load the shown server's saved entries (at connect, with the lists).
    pub(crate) fn load_via_entries(&self) -> Task<Message> {
        let Some(c) = self.client() else {
            return Task::none();
        };
        Task::perform(async move { c.via_entries().await }, |r| Message::Via(ViaMsg::Entries(r)))
    }

    /// A folder of a 원격(SSH) session could not be listed for lack of permission: ask the host
    /// which containers mount it (자세히's popup offers a way in only then).
    pub(crate) fn via_probe_blocked(&self, sid: &str, repo: &str, dir: &str, e: &ProtoError) -> Task<Message> {
        if e.id != "fs-permission-owner" {
            return Task::none();
        }
        let (Some(c), Some(live)) = (self.online(), self.live(sid)) else {
            return Task::none();
        };
        // Only the session's own folder over SFTP: behind a prefix there is no host path.
        let Some(remote) = live.info.remote.as_ref().filter(|r| r.via.is_none()) else {
            return Task::none();
        };
        if !live.info.repos.iter().any(|r| r.repo == repo) {
            return Task::none();
        }
        let runner = ViaRunner::Ssh { host: remote.host.clone() };
        let abs = join_abs(&remote.path, dir);
        let (sid, repo, dir) = (sid.to_owned(), repo.to_owned(), dir.to_owned());
        Task::perform(async move { c.via_detect(runner, Some(&abs)).await }, move |r| {
            Message::Via(ViaMsg::Blocked(sid.clone(), repo.clone(), dir.clone(), r))
        })
    }

    fn via_form(&mut self) -> Option<&mut ViaEnterForm> {
        match &mut self.modal {
            Some(Modal::ViaEnter(f)) => Some(f),
            _ => None,
        }
    }

    fn with_via_form(&mut self, f: impl FnOnce(&mut ViaEnterForm)) -> Task<Message> {
        if let Some(form) = self.via_form() {
            f(form);
            form.error = None;
        }
        Task::none()
    }

    /// Save the settings list as `list`.
    fn via_set_entries(&mut self, list: Vec<ViaEntry>) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        self.via.busy = true;
        self.via.error = None;
        Task::perform(async move { c.via_entries_set(list).await }, |r| Message::Via(ViaMsg::Entries(r)))
    }

    pub(crate) fn on_via(&mut self, pc: &mut Pc, m: ViaMsg) -> Task<Message> {
        match m {
            ViaMsg::Enter(sid) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let runner = self.via_runner(&sid);
                let form = ViaEnterForm {
                    session: sid,
                    stage: Stage::Enter,
                    at: None,
                    fs_error: None,
                    inside: None,
                    target: None,
                    runner: runner.clone(),
                    blocked: None,
                    detection: None,
                    prefix: String::new(),
                    path: String::new(),
                    save: false,
                    busy: false,
                    error: None,
                };
                self.modal = Some(Modal::ViaEnter(form));
                Task::batch([
                    Task::perform(async move { c.via_detect(runner, None).await }, |r| Message::Via(ViaMsg::Detected(r))),
                    iced::widget::operation::focus(VIA_PREFIX_ID),
                ])
            }
            ViaMsg::Details(sid, dir) => {
                let (Some(live), Some(d)) = (self.live(&sid), self.detail(&sid)) else {
                    return Task::none();
                };
                let repo = d.repo.clone();
                let q = qualify(&repo, &dir);
                let Some(e) = d.tree_errors.get(&q).cloned() else {
                    return Task::none();
                };
                let known = d.via_blocked.get(&q).cloned();
                // The folder as the host names it: the session's own SFTP folder, else behind
                // the prefix of the entered root.
                let sftp = live.info.remote.as_ref().filter(|r| r.via.is_none() && live.info.repos.iter().any(|x| x.repo == repo));
                let abs = match (sftp, root_of(live, &repo)) {
                    (Some(r), _) => Some(join_abs(&r.path, &dir)),
                    (None, Some(root)) => Some(join_abs(&root.path, &dir)),
                    (None, None) => known.as_ref().and_then(|k| k.path.clone()),
                };
                // Still asked (the host answers once): the popup waits for it.
                let asking = known.is_none() && sftp.is_some() && e.id == "fs-permission-owner";
                let ask = match (asking, self.online(), sftp, &abs) {
                    (true, Some(c), Some(r), Some(abs)) => {
                        let (runner, abs) = (ViaRunner::Ssh { host: r.host.clone() }, abs.clone());
                        let (s, rp, dr) = (sid.clone(), repo.clone(), dir.clone());
                        Task::perform(async move { c.via_detect(runner, Some(&abs)).await }, move |r| {
                            Message::Via(ViaMsg::Blocked(s.clone(), rp.clone(), dr.clone(), r))
                        })
                    }
                    _ => Task::none(),
                };
                let runner = self.via_runner(&sid);
                let inside = match sftp {
                    Some(_) => None,
                    None => root_of(live, &repo).map(|r| r.prefix.clone()).or_else(|| live.info.remote.as_ref().and_then(|r| r.via.clone())),
                };
                self.modal = Some(Modal::ViaEnter(ViaEnterForm {
                    session: sid,
                    stage: Stage::Details,
                    at: Some((repo, dir)),
                    fs_error: Some(e),
                    inside,
                    target: None,
                    runner,
                    blocked: abs,
                    detection: match known {
                        Some(d) => Some(Ok(d)),
                        None if asking => None,
                        None => Some(Ok(ViaDetection::default())),
                    },
                    prefix: String::new(),
                    path: String::new(),
                    save: false,
                    busy: false,
                    error: None,
                }));
                ask
            }
            ViaMsg::Pick => {
                if let Some(f) = self.via_form()
                    && let Some(Ok(d)) = &f.detection
                    && let Some(i) = d.targets.iter().position(|t| t.path.is_some())
                {
                    let t = &d.targets[i];
                    f.prefix = t.via.clone();
                    f.path = t.path.clone().unwrap_or_else(|| "/".into());
                    f.target = Some(i);
                    f.stage = Stage::Pick;
                    f.error = None;
                    return iced::widget::operation::focus(VIA_PREFIX_ID);
                }
                Task::none()
            }
            ViaMsg::AskAgent => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(Modal::ViaEnter(f)) = self.modal.take() else {
                    return Task::none();
                };
                let text = ask_prompt(&f);
                crate::script::log(&format!("via {}: 세션에 맡기기 ({} chars)", f.session, text.chars().count()));
                let (s, s2) = (f.session.clone(), f.session);
                Task::perform(async move { c.send_prompt(&s, &text).await }, move |r| Message::Via(ViaMsg::Asked(s2.clone(), r)))
            }
            ViaMsg::Asked(sid, r) => {
                let (tone, msg) = match r {
                    Ok(()) => (crate::notices::Tone::Success, tr::via_ask_sent()),
                    Err(e) => (crate::notices::Tone::Error, tr::foot_prompt_failed(&i18n::proto_error(&e))),
                };
                crate::script::log(&format!("via {sid}: {msg}"));
                if let Some(d) = self.detail_mut(&sid) {
                    d.toast(tone, msg);
                }
                Task::none()
            }
            ViaMsg::Detected(r) => {
                if let Some(f) = self.via_form() {
                    if let Ok(d) = &r
                        && f.prefix.trim().is_empty()
                    {
                        prefill(f, d);
                    }
                    f.detection = Some(r.map_err(|e| i18n::proto_error(&e)));
                }
                Task::none()
            }
            ViaMsg::Target(i) => self.with_via_form(|f| {
                if let Some(Ok(d)) = &f.detection
                    && let Some(t) = d.targets.get(i)
                {
                    f.target = Some(i);
                    f.prefix = t.via.clone();
                    if let Some(p) = &t.path {
                        f.path = p.clone();
                    } else if f.path.trim().is_empty() || d.targets.iter().any(|x| x.path.as_deref() == Some(f.path.as_str())) {
                        f.path = "/".into();
                    }
                }
            }),
            ViaMsg::Entry(i) => {
                let e = self.via.list().get(i).cloned();
                self.with_via_form(|f| {
                    if let Some(e) = e {
                        f.prefix = e.prefix;
                        f.path = if e.path.is_empty() { "/".into() } else { e.path };
                    }
                })
            }
            ViaMsg::Prefix(v) => self.with_via_form(|f| f.prefix = v),
            ViaMsg::Path(v) => self.with_via_form(|f| f.path = v),
            ViaMsg::Save(on) => self.with_via_form(|f| f.save = on),
            ViaMsg::Submit => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(f) = self.via_form() else {
                    return Task::none();
                };
                if f.busy || f.prefix.trim().is_empty() {
                    return Task::none();
                }
                f.busy = true;
                f.error = None;
                let (sid, runner, prefix, path, save) =
                    (f.session.clone(), f.runner.clone(), f.prefix.trim().to_owned(), f.path.trim().to_owned(), f.save);
                // A detected container gives the root its name.
                let name = match &f.detection {
                    Some(Ok(d)) => d.targets.iter().find(|t| t.via == prefix).map(|t| t.name.clone()),
                    _ => None,
                };
                let s = sid.clone();
                Task::perform(
                    async move { c.via_root_add(&s, runner, &prefix, &path, name.as_deref(), save).await },
                    move |r| Message::Via(ViaMsg::Added(sid.clone(), r)),
                )
            }
            ViaMsg::Added(sid, r) => match r {
                Ok(root) => {
                    let saved = matches!(&self.modal, Some(Modal::ViaEnter(f)) if f.save);
                    if matches!(&self.modal, Some(Modal::ViaEnter(f)) if f.session == sid) {
                        self.modal = None;
                    }
                    crate::script::log(&format!("via {sid}: entered {} ({})", root_title(&root), root.key));
                    // Shown at once (the session list follows with `SessionsChanged`): by the
                    // session and by the owner of its folder, whose detail area this is.
                    let owner = self.workspace_owner(&sid);
                    for id in [sid.as_str(), owner.as_str()] {
                        if let Some(l) = self.live_mut(id)
                            && !l.info.via_roots.iter().any(|r| r.key == root.key)
                        {
                            l.info.via_roots.push(root.clone());
                        }
                    }
                    let show = self.on_detail(pc, sid, DetailMsg::PickRepo(root.key));
                    if saved {
                        Task::batch([show, self.load_via_entries()])
                    } else {
                        show
                    }
                }
                Err(e) => {
                    crate::script::log(&format!("via {sid}: not entered: {e}"));
                    if let Some(f) = self.via_form() {
                        f.busy = false;
                        f.error = Some(i18n::proto_error(&e));
                    }
                    Task::none()
                }
            },
            ViaMsg::RootsMenu(open) => {
                self.via_roots_open = open;
                Task::none()
            }
            ViaMsg::ShowRoot(sid, key) => {
                self.via_roots_open = false;
                Task::done(Message::Detail(sid, DetailMsg::PickRepo(key)))
            }
            ViaMsg::Remove(sid, key) => {
                self.via_roots_open = false;
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let (s, k) = (sid.clone(), key.clone());
                Task::perform(async move { c.via_root_remove(&s, &k).await }, move |r| {
                    Message::Via(ViaMsg::Removed(sid.clone(), key.clone(), r))
                })
            }
            ViaMsg::Removed(sid, key, r) => {
                if let Err(e) = r {
                    if let Some(d) = self.detail_mut(&sid) {
                        d.toast(Tone::Error, i18n::proto_error(&e));
                    }
                    return Task::none();
                }
                crate::script::log(&format!("via {sid}: closed {key}"));
                let owner = self.workspace_owner(&sid);
                for id in [sid.as_str(), owner.as_str()] {
                    if let Some(l) = self.live_mut(id) {
                        l.info.via_roots.retain(|r| r.key != key);
                    }
                }
                // Its open files go with it (unsaved ones ask first).
                let keys: Vec<ItemKey> = self
                    .detail(&sid)
                    .map(|d| d.items.iter().filter(|(k, _)| k.repo() == Some(key.as_str())).map(|(k, _)| k.clone()).collect())
                    .unwrap_or_default();
                let closed = self.close_keys(pc, &sid, keys);
                Task::batch([closed, self.sync_detail(pc)])
            }
            ViaMsg::Blocked(sid, repo, dir, r) => {
                // Not found out: the popup stops waiting, without a way in.
                let d = r.unwrap_or_default();
                let n = d.matches().count();
                if n > 0 {
                    crate::script::log(&format!("via {sid}: {dir} is inside {n} container(s)"));
                    if let Some(detail) = self.detail_mut(&sid) {
                        detail.via_blocked.insert(qualify(&repo, &dir), d.clone());
                    }
                }
                // The popup of that folder, when it is open.
                if let Some(f) = self.via_form()
                    && f.session == sid
                    && f.stage == Stage::Details
                    && f.at.as_ref().is_some_and(|(r, x)| *r == repo && *x == dir)
                {
                    f.detection = Some(Ok(d));
                }
                Task::none()
            }
            ViaMsg::Entries(r) => {
                let st = &mut self.via;
                st.busy = false;
                st.delete_armed = None;
                match r {
                    Ok(l) => {
                        st.entries = Some(Ok(l));
                        st.error = None;
                    }
                    // A refused change keeps the list shown.
                    Err(e) if st.entries.as_ref().is_some_and(Result::is_ok) => st.error = Some(i18n::proto_error(&e)),
                    Err(e) => st.entries = Some(Err(i18n::proto_error(&e))),
                }
                Task::none()
            }
            ViaMsg::SetName(v) => {
                self.via.name = v;
                Task::none()
            }
            ViaMsg::SetHost(v) => {
                self.via.host = v;
                self.via.detect = None;
                Task::none()
            }
            ViaMsg::SetPrefix(v) => {
                self.via.prefix = v;
                Task::none()
            }
            ViaMsg::SetPath(v) => {
                self.via.path = v;
                Task::none()
            }
            ViaMsg::SetAdd => {
                let st = &mut self.via;
                let prefix = st.prefix.trim().to_owned();
                if prefix.is_empty() {
                    return Task::none();
                }
                let runner = settings_runner(&st.host);
                let name = match st.name.trim() {
                    "" => prefix.split_whitespace().rev().find(|w| !w.starts_with('-')).unwrap_or(&prefix).to_owned(),
                    n => n.to_owned(),
                };
                let mut list = st.list().to_vec();
                list.push(ViaEntry {
                    name,
                    runner,
                    prefix,
                    path: st.path.trim().to_owned(),
                });
                st.name.clear();
                st.prefix.clear();
                st.path.clear();
                self.via_set_entries(list)
            }
            ViaMsg::SetDeleteArm(i) => {
                self.via.delete_armed = i;
                Task::none()
            }
            ViaMsg::SetDelete(i) => {
                let mut list = self.via.list().to_vec();
                if i >= list.len() {
                    return Task::none();
                }
                list.remove(i);
                self.via_set_entries(list)
            }
            ViaMsg::SetDetect => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let runner = settings_runner(&self.via.host);
                self.via.detecting = true;
                self.via.detect = None;
                Task::perform(async move { c.via_detect(runner, None).await }, |r| Message::Via(ViaMsg::SetDetected(r)))
            }
            ViaMsg::SetDetected(r) => {
                self.via.detecting = false;
                self.via.detect = Some(r.map_err(|e| i18n::proto_error(&e)));
                Task::none()
            }
            ViaMsg::SetAddTarget(i) => {
                let Some(Ok(d)) = &self.via.detect else {
                    return Task::none();
                };
                let Some(t) = d.targets.get(i) else {
                    return Task::none();
                };
                let mut list = self.via.list().to_vec();
                list.push(ViaEntry {
                    name: t.name.clone(),
                    runner: settings_runner(&self.via.host),
                    prefix: t.via.clone(),
                    path: String::new(),
                });
                self.via_set_entries(list)
            }
            ViaMsg::NewVia(v) => {
                let typing = v.as_deref() == Some("");
                let t = self.with_new(|f| {
                    f.ssh_via = v;
                    f.error = None;
                });
                if typing {
                    return Task::batch([t, iced::widget::operation::focus(NEW_VIA_ID)]);
                }
                t
            }
            ViaMsg::NewEntry(i) => {
                let e = self.via.list().get(i).cloned();
                self.with_new(|f| {
                    if let Some(e) = e {
                        f.ssh_via = Some(e.prefix);
                        if !e.path.is_empty() {
                            f.ssh_path = e.path;
                        }
                        f.error = None;
                    }
                })
            }
        }
    }
}

/// Id of the 새 세션 dialog's prefix input.
pub const NEW_VIA_ID: &str = "new-ssh-via";

/// The settings add row's runner: its host, or this PC when empty.
fn settings_runner(host: &str) -> ViaRunner {
    match host.trim() {
        "" => ViaRunner::Local,
        h => ViaRunner::Ssh { host: h.to_owned() },
    }
}

/// Fill the dialog from a detection: the first container holding the folder.
fn prefill(f: &mut ViaEnterForm, d: &ViaDetection) {
    if let Some(t) = d.matches().next() {
        f.prefix = t.via.clone();
        f.path = t.path.clone().unwrap_or_else(|| "/".into());
    }
}

/// The saved entries that run where `runner` does, with their index in the list.
fn entries_for<'a>(list: &'a [ViaEntry], runner: &ViaRunner) -> Vec<(usize, &'a ViaEntry)> {
    list.iter()
        .enumerate()
        .filter(|(_, e)| match (&e.runner, runner) {
            (ViaRunner::Local, ViaRunner::Local) => true,
            (ViaRunner::Ssh { host: a }, ViaRunner::Ssh { host: b }) => a.eq_ignore_ascii_case(b),
            _ => false,
        })
        .collect()
}

/// One detected target: its name and image, where the folder is inside it, the prefix under it.
fn target_row<'a>(t: &'a ViaTarget, on: bool, msg: Option<Message>) -> El<'a> {
    let mut head = row![
        icons::icon(Icon::Package, 14.0, if on { style::ACCENT_TEXT } else { style::DIM }),
        text(t.name.as_str()).size(12).font(style::bold()).wrapping(text::Wrapping::None),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if !t.image.is_empty() {
        head = head.push(
            text(t.image.as_str())
                .size(11)
                .color(style::FAINT)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
                .width(Fill)
                .boxed(),
        );
    } else {
        head = head.push(space().width(Fill).boxed());
    }
    if let Some(p) = &t.path {
        head = head.push(icons::icon(Icon::ArrowRight, 12.0, style::DIM));
        head = head.push(text(p.as_str()).size(11).font(style::mono()).color(style::TEXT).wrapping(text::Wrapping::None).boxed());
        if !t.user.is_empty() {
            head = head.push(badge(t.user.clone(), if on { style::ACCENT_TEXT } else { style::DIM }));
        }
        if !t.rw {
            head = head.push(badge(tr::via_mount_ro(), style::AMBER));
        }
    }
    button(
        column![
            head,
            text(t.via.as_str())
                .size(11)
                .font(style::mono())
                .color(style::DIM)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End),
        ]
        .spacing(2),
    )
    .padding([5, 8])
    .width(Fill)
    .style(style::choice(on))
    .on_press_maybe(msg)
    .boxed()
}

/// Why a detection found nothing: the runtimes that could not be used, else that nothing runs.
fn nothing_found<'a>(d: &ViaDetection, asked: bool) -> El<'a> {
    let mut c: Column<El<'a>> = Column::new().spacing(3);
    let mut any_ok = false;
    for r in &d.runtimes {
        match r.state.as_str() {
            "ok" => any_ok = true,
            "error" => {
                c = c.push(
                    text(tr::via_runtime_error(&r.name, &r.message))
                        .size(11)
                        .color(style::AMBER)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .boxed(),
                );
            }
            _ => {}
        }
    }
    let none = if asked && any_ok && !d.targets.is_empty() {
        tr::via_detected_none_path()
    } else {
        tr::via_detected_none()
    };
    c.push(text(none).size(11).color(style::FAINT).boxed()).boxed()
}

impl ServerApp {
    // ------------------------------------------------------------------ explorer

    /// 들어가기…: the button of the explorer's header.
    pub(crate) fn via_enter_button<'a>(&'a self, live: &'a Live) -> El<'a> {
        svg_button(
            Icon::Package,
            style::DIM,
            self.connected().then(|| Message::Via(ViaMsg::Enter(live.info.id.clone()))),
            tr::via_enter_tip(),
        )
    }

    /// The dropdown rows of a session's entered roots (`name:/path`, the prefix's user, ✕),
    /// picked with `pick(key)`: in the roots dropdown and in the `repo / branch` one's repos.
    pub(crate) fn via_root_rows<'a>(&'a self, live: &'a Live, pick: impl Fn(String) -> Message) -> Vec<El<'a>> {
        let sid = &live.info.id;
        live.info
            .via_roots
            .iter()
            .map(|r| {
                let mut extra = row![].spacing(4).align_y(Alignment::Center);
                if let Some(u) = &r.user {
                    extra = extra.push(badge(u.clone(), style::DIM));
                }
                extra = extra.push(tip(
                    button(icons::icon(Icon::X, 11.0, style::DIM))
                        .padding(3)
                        .style(style::icon)
                        .on_press_maybe(self.connected().then(|| Message::Via(ViaMsg::Remove(sid.clone(), r.key.clone()))))
                        .boxed(),
                    tr::via_root_close(),
                ));
                tip(
                    crate::changes_view::picker_row(
                        root_title(r),
                        r.key == live.detail.repo,
                        false,
                        Some(extra.boxed()),
                        Some(pick(r.key.clone())),
                    ),
                    tr::via_root_tip(&runner_label(&r.runner), &r.prefix, &r.path),
                )
            })
            .collect()
    }

    /// The explorer's header once folders were entered: a dropdown of its roots styled like the
    /// `repo / branch` one (`changes_view.rs`), showing the root shown (the session's folder,
    /// or `name:/path` with the prefix's user), then 들어가기…. Its list: the session's
    /// folders, then each entered root with ✕.
    pub(crate) fn via_roots_header<'a>(&'a self, pc: &'a Pc, live: &'a Live) -> El<'a> {
        use crate::changes_view::{capped, picker_row};
        let d = &live.detail;
        let sid = live.info.id.clone();
        let shown = root_of(live, &d.repo);
        let open = self.via_roots_open;
        let path_mode = live.info.plain_path();
        let own_label = |r: &meninx_client::SessionRepo| if path_mode { r.path.clone() } else { r.name.clone() };
        let (glyph, label, user, tip_text) = match shown {
            Some(r) => (
                Icon::Package,
                root_title(r),
                r.user.clone(),
                Some(tr::via_root_tip(&runner_label(&r.runner), &r.prefix, &r.path)),
            ),
            None => (
                if path_mode { Icon::FolderOpen } else { Icon::GitBranch },
                live.info.repos.iter().find(|r| r.repo == d.repo).map(own_label).unwrap_or_default(),
                None,
                None,
            ),
        };
        let mut inner = row![
            icons::icon(glyph, 14.0, style::DIM),
            text(label)
                .size(12)
                .font(style::mono())
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::Start)
                .width(Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(u) = user {
            inner = inner.push(badge(u, style::DIM));
        }
        inner = inner.push(icons::icon(Icon::ChevronDown, 14.0, style::DIM));
        let btn = button(inner)
            .padding(iced::Padding {
                top: 2.0,
                right: 8.0,
                bottom: 2.0,
                left: 10.0,
            })
            .height(30)
            .width(Fill)
            .style(move |_, status| button::Style {
                background: Some(
                    match status {
                        button::Status::Hovered | button::Status::Pressed => style::HOVER,
                        _ => style::PANEL,
                    }
                    .into(),
                ),
                text_color: style::TEXT,
                border: Border {
                    color: if open { style::ACCENT } else { iced::Color::from_rgb8(0x37, 0x3a, 0x40) },
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            })
            .on_press(Message::Via(ViaMsg::RootsMenu(!open)));
        let btn: El<'a> = match tip_text {
            Some(t) => tip(btn.boxed(), t),
            None => btn.boxed(),
        };
        let popup = open.then(|| {
            let mut list: Column<El<'a>> = Column::new();
            for r in &live.info.repos {
                let on = shown.is_none() && r.repo == d.repo;
                list = list.push(picker_row(
                    own_label(r),
                    on,
                    false,
                    None,
                    Some(Message::Via(ViaMsg::ShowRoot(sid.clone(), r.repo.clone()))),
                ));
            }
            for row in self.via_root_rows(live, |key| Message::Via(ViaMsg::ShowRoot(sid.clone(), key))) {
                list = list.push(row);
            }
            let rows = live.info.repos.len() + live.info.via_roots.len();
            container(capped(container(list).padding(4), rows as f32 * 28.0 + 8.0, 300.0))
                .width(self.side_w(pc) - 16.0)
                .style(style::modal_card)
                .boxed()
        });
        let dropdown = iced::widget::popover(btn, popup)
            .position(iced::widget::popover::Position::Bottom)
            .gap(4)
            .on_close(Message::Via(ViaMsg::RootsMenu(false)));
        container(row![dropdown, self.via_enter_button(live)].spacing(6).align_y(Alignment::Center))
            .padding([5, 8])
            .width(Fill)
            .style(style::bg(style::SIDEBAR))
            .boxed()
    }

    /// The badge of a file opened through a prefix (the detail header, beside its title).
    pub(crate) fn via_file_badge<'a>(&self, live: &'a Live, key: &ItemKey) -> Option<El<'a>> {
        let root = key.repo().and_then(|r| root_of(live, r))?;
        let b = container(
            row![
                icons::icon(Icon::Package, 11.0, style::ACCENT_TEXT),
                text(root.name.as_str()).size(10).font(style::mono()).color(style::ACCENT_TEXT).wrapping(text::Wrapping::None),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([1, 6])
        .style(|_| container::Style {
            background: Some(style::SELECTED.into()),
            border: Border {
                color: style::ACCENT,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        });
        Some(tip(b.boxed(), tr::via_root_tip(&runner_label(&root.runner), &root.prefix, &root.path)))
    }

    // ------------------------------------------------------------------ dialog

    pub(crate) fn via_enter_card<'a>(&'a self, f: &'a ViaEnterForm) -> El<'a> {
        match f.stage {
            Stage::Enter => {}
            Stage::Details => return self.via_details_card(f),
            Stage::Pick => return self.via_pick_card(f),
        }
        let can = !f.busy;
        let note = match &f.runner {
            ViaRunner::Local => tr::via_dialog_note_local(),
            ViaRunner::Ssh { host } => tr::via_dialog_note_ssh(host),
        };
        let mut body: Column<El<'a>> = column![text(note).size(12).color(style::DIM).wrapping(text::Wrapping::WordOrGlyph).boxed()].spacing(8);
        if let Some(b) = &f.blocked {
            let owner = match &f.detection {
                Some(Ok(d)) => d.owner.clone(),
                _ => None,
            };
            let mut line = row![
                text(tr::via_dialog_blocked()).size(11).color(style::DIM),
                text(b.as_str())
                    .size(11)
                    .font(style::mono())
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::Start)
                    .width(Fill),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            if let Some(o) = owner {
                line = line.push(badge(o, style::DIM));
            }
            body = body.push(container(line).padding([6, 8]).width(Fill).style(style::warn_box).boxed());
        }
        // Detected containers (and locally WSL distributions).
        body = body.push(label(tr::via_detected_label()));
        match &f.detection {
            None => body = body.push(text(tr::via_detecting()).size(11).color(style::FAINT).boxed()),
            Some(Err(e)) => body = body.push(text(e.clone()).size(11).color(style::RED).wrapping(text::Wrapping::WordOrGlyph).boxed()),
            Some(Ok(d)) => {
                // From a refused folder: only what holds it. Otherwise everything running.
                let shown: Vec<(usize, &ViaTarget)> =
                    d.targets.iter().enumerate().filter(|(_, t)| f.blocked.is_none() || t.path.is_some()).collect();
                if shown.is_empty() {
                    body = body.push(nothing_found(d, f.blocked.is_some()));
                } else {
                    let mut list: Column<El<'a>> = Column::new().spacing(4);
                    for (i, t) in shown {
                        let on = t.via == f.prefix.trim();
                        list = list.push(target_row(t, on, can.then_some(Message::Via(ViaMsg::Target(i)))));
                    }
                    body = body.push(scroll(list).height(iced::Length::Shrink).boxed());
                }
            }
        }
        // Saved entries for this host / this PC.
        let saved: Vec<(usize, &ViaEntry)> = entries_for(self.via.list(), &f.runner);
        if !saved.is_empty() {
            body = body.push(label(tr::via_saved_label()));
            let mut chips = row![].spacing(6);
            for (i, e) in saved {
                let on = e.prefix == f.prefix.trim();
                chips = chips.push(tip(
                    button(text(e.name.as_str()).size(11))
                        .padding([2, 9])
                        .style(style::choice(on))
                        .on_press_maybe(can.then_some(Message::Via(ViaMsg::Entry(i))))
                        .boxed(),
                    e.prefix.clone(),
                ));
            }
            body = body.push(chips.wrap().vertical_spacing(4).boxed());
        }
        let mut prefix = text_input(tr::via_prefix_placeholder(), &f.prefix)
            .id(VIA_PREFIX_ID)
            .size(12)
            .font(style::mono())
            .padding([6, 8])
            .style(style::input)
            .width(Fill);
        let mut path = text_input("/", &f.path).size(12).font(style::mono()).padding([6, 8]).style(style::input).width(Fill);
        let mut save = checkbox(f.save).label(tr::via_save_check()).size(14).text_size(12);
        if can {
            prefix = prefix.on_input(|v| Message::Via(ViaMsg::Prefix(v))).on_submit(Message::Via(ViaMsg::Submit));
            path = path.on_input(|v| Message::Via(ViaMsg::Path(v))).on_submit(Message::Via(ViaMsg::Submit));
            save = save.on_toggle(|on| Message::Via(ViaMsg::Save(on)));
        }
        body = body
            .push(label(tr::via_prefix_label()))
            .push(prefix.boxed())
            .push(label(tr::via_path_label()))
            .push(path.boxed())
            .push(save.boxed());
        let mut c = column![
            text(tr::via_dialog_title()).size(18).font(style::bold()),
            scroll(body).height(crate::view::fit_up_to_room()).spacing(6),
        ]
        .spacing(10);
        if let Some(e) = &f.error {
            c = c.push(error_box(e));
        }
        let ok = can && self.connected() && !f.prefix.trim().is_empty();
        c = c.push(
            row![
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press_maybe(can.then_some(Message::CloseModal)),
                button(text(if f.busy { tr::via_entering() } else { tr::via_enter() }).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(ok.then_some(Message::Via(ViaMsg::Submit))),
            ]
            .spacing(8)
            .boxed(),
        );
        c.width(560).boxed()
    }

    /// 자세히 of a folder that could not be listed: where it is, why, and (when a container
    /// holds it) the way in.
    fn via_details_card<'a>(&'a self, f: &'a ViaEnterForm) -> El<'a> {
        let e = f.fs_error.as_ref();
        let denied = e.is_some_and(|e| e.id.starts_with("fs-permission"));
        let arg = |name: &str| e.and_then(|e| e.args.iter().find(|(k, _)| k == name)).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty());
        let fact = |label: String, value: &'a str| -> El<'a> {
            row![
                text(label).size(12).color(style::DIM).width(96),
                text(value).size(12).font(style::mono()).wrapping(text::Wrapping::WordOrGlyph).width(Fill),
            ]
            .spacing(8)
            .boxed()
        };
        let mut facts: Column<El<'a>> = Column::new().spacing(6);
        if let Some(p) = f.blocked.as_deref().or(arg("path")) {
            facts = facts.push(fact(tr::via_detail_path(), p));
        }
        if let Some(v) = arg("owner") {
            facts = facts.push(fact(tr::via_detail_owner(), v));
        }
        if let Some(v) = arg("mode") {
            facts = facts.push(fact(tr::via_detail_mode(), v));
        }
        if let Some(v) = arg("me") {
            facts = facts.push(fact(tr::via_detail_account(), v));
        }
        let mut c: Column<El<'a>> = column![
            row![
                icons::icon(if denied { Icon::Lock } else { Icon::AlertTriangle }, 18.0, style::RED),
                text(short_error(e)).size(18).font(style::bold()),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed(),
            container(facts).padding(10).width(Fill).style(style::card).boxed(),
        ]
        .spacing(12);
        // The whole message when it says more than the facts above.
        if let Some(e) = e.filter(|e| e.id != "fs-permission-owner" && e.id != "fs-permission") {
            c = c.push(text(i18n::proto_error(e)).size(12).color(style::DIM).wrapping(text::Wrapping::WordOrGlyph).boxed());
        }
        let matches = match &f.detection {
            Some(Ok(d)) => d.matches().count(),
            _ => 0,
        };
        if f.detection.is_none() {
            c = c.push(text(tr::via_detecting()).size(11).color(style::FAINT).boxed());
        } else if matches > 0 {
            c = c.push(text(tr::via_detail_mounted(matches as i64)).size(12).color(style::DIM).wrapping(text::Wrapping::WordOrGlyph).boxed());
        }
        let mut buttons = Row::new().spacing(8);
        // A refusal the session's agent may find a way around, containers found or not.
        if denied && let Some(b) = self.via_ask_button(f) {
            buttons = buttons.push(b);
        }
        buttons = buttons
            .push(space().width(Fill).boxed())
            .push(button(text(tr::close()).size(13)).padding([6, 14]).style(style::secondary).on_press(Message::CloseModal).boxed());
        if matches > 0 {
            buttons = buttons.push(
                button(
                    row![icons::icon(Icon::Package, 14.0, style::ON_ACCENT), text(tr::via_open_inside()).size(13)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([6, 14])
                .style(style::primary)
                .on_press_maybe(self.connected().then_some(Message::Via(ViaMsg::Pick)))
                .boxed(),
            );
        }
        c.push(buttons.boxed()).width(520).boxed()
    }

    /// The same popup after 컨테이너 안에서 열기: which container to open the folder in.
    fn via_pick_card<'a>(&'a self, f: &'a ViaEnterForm) -> El<'a> {
        let can = !f.busy;
        let name = f
            .blocked
            .as_deref()
            .map(|p| p.trim_end_matches('/').rsplit('/').next().unwrap_or(p))
            .filter(|n| !n.is_empty())
            .unwrap_or("/");
        let mut list: Column<El<'a>> = Column::new().spacing(4);
        if let Some(Ok(d)) = &f.detection {
            for (i, t) in d.targets.iter().enumerate().filter(|(_, t)| t.path.is_some()) {
                let on = f.target == Some(i);
                let mut line = row![
                    icons::icon(Icon::Package, 15.0, if on { style::ACCENT_TEXT } else { style::DIM }),
                    text(t.name.as_str())
                        .size(13)
                        .font(style::bold())
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::End)
                        .width(Fill),
                    icons::icon(Icon::ArrowRight, 12.0, style::DIM),
                    text(t.path.as_deref().unwrap_or("/")).size(12).font(style::mono()).wrapping(text::Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if !t.user.is_empty() {
                    line = line.push(badge(t.user.clone(), if on { style::ACCENT_TEXT } else { style::DIM }));
                }
                if !t.rw {
                    line = line.push(badge(tr::via_mount_ro(), style::AMBER));
                }
                list = list.push(
                    button(line)
                        .padding([7, 10])
                        .width(Fill)
                        .style(style::choice(on))
                        .on_press_maybe(can.then_some(Message::Via(ViaMsg::Target(i))))
                        .boxed(),
                );
            }
        }
        let mut prefix = text_input(tr::via_prefix_placeholder(), &f.prefix)
            .id(VIA_PREFIX_ID)
            .size(12)
            .font(style::mono())
            .padding([6, 8])
            .style(style::input)
            .width(Fill);
        let mut save = checkbox(f.save).label(tr::via_save_check()).size(14).text_size(12);
        if can {
            prefix = prefix.on_input(|v| Message::Via(ViaMsg::Prefix(v))).on_submit(Message::Via(ViaMsg::Submit));
            save = save.on_toggle(|on| Message::Via(ViaMsg::Save(on)));
        }
        let mut c: Column<El<'a>> = column![
            text(tr::via_pick_title(name)).size(18).font(style::bold()).wrapping(text::Wrapping::WordOrGlyph).boxed(),
            label(tr::via_pick_mounted()),
            scroll(list).height(crate::view::fit_up_to_room()).boxed(),
            label(tr::via_pick_prefix()),
            prefix.boxed(),
            save.boxed(),
        ]
        .spacing(8);
        if let Some(e) = &f.error {
            c = c.push(error_box(e));
        }
        let ok = can && self.connected() && !f.prefix.trim().is_empty();
        let mut buttons = Row::new().spacing(8);
        if let Some(b) = self.via_ask_button(f) {
            buttons = buttons.push(b);
        }
        c = c.push(
            buttons
                .push(space().width(Fill).boxed())
                .push(
                    button(text(tr::cancel()).size(13))
                        .padding([6, 14])
                        .style(style::secondary)
                        .on_press_maybe(can.then_some(Message::CloseModal))
                        .boxed(),
                )
                .push(
                    button(text(if f.busy { tr::via_opening() } else { tr::via_open() }).size(13))
                        .padding([6, 14])
                        .style(style::primary)
                        .on_press_maybe(ok.then_some(Message::Via(ViaMsg::Submit)))
                        .boxed(),
                )
                .boxed(),
        );
        c.width(560).boxed()
    }

    /// 세션에 맡기기: only where an agent runs (a Shell session has nobody to ask).
    fn via_ask_button<'a>(&'a self, f: &'a ViaEnterForm) -> Option<El<'a>> {
        let agent = self.live(&f.session).is_some_and(|l| has_agent(&l.info.provider));
        agent.then(|| {
            button(
                row![icons::icon(Icon::Robot, 14.0, style::TEXT), text(tr::via_ask_agent()).size(13)]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([6, 14])
            .style(style::secondary)
            .on_press_maybe((!f.busy && self.connected()).then_some(Message::Via(ViaMsg::AskAgent)))
            .boxed()
        })
    }

    // ------------------------------------------------------------------ 설정 → 서버

    /// 설정 → 서버's "들어가기" card: the shown server's saved entries, a row to add one, and
    /// the containers detected where the row's host says.
    pub(crate) fn via_settings_section(&self) -> El<'_> {
        let st = &self.via;
        let can = self.connected() && !st.busy;
        let mut c: Column<El<'_>> = column![
            text(tr::via_settings_title()).size(11).color(style::DIM).boxed(),
            text(tr::via_settings_note()).size(12).color(style::DIM).wrapping(text::Wrapping::WordOrGlyph).boxed(),
        ]
        .spacing(8);
        match &st.entries {
            None => c = c.push(text("…").size(11).color(style::FAINT).boxed()),
            Some(Err(e)) => c = c.push(text(e.clone()).size(11).color(style::RED).boxed()),
            Some(Ok(list)) if list.is_empty() => {
                c = c.push(text(tr::via_settings_none()).size(11).color(style::FAINT).boxed());
            }
            Some(Ok(list)) => {
                for (i, e) in list.iter().enumerate() {
                    let action: El<'_> = if st.delete_armed == Some(i) {
                        row![
                            text(tr::secret_delete_question()).size(11).color(style::DIM),
                            button(text(tr::delete()).size(11))
                                .padding([3, 10])
                                .style(style::danger)
                                .on_press_maybe(can.then_some(Message::Via(ViaMsg::SetDelete(i)))),
                            button(text(tr::cancel()).size(11))
                                .padding([3, 10])
                                .style(style::secondary)
                                .on_press(Message::Via(ViaMsg::SetDeleteArm(None))),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .boxed()
                    } else {
                        button(text(tr::delete()).size(11))
                            .padding([3, 10])
                            .style(style::secondary)
                            .on_press_maybe(can.then_some(Message::Via(ViaMsg::SetDeleteArm(Some(i)))))
                            .boxed()
                    };
                    let local = e.runner == ViaRunner::Local;
                    c = c.push(
                        row![
                            icons::icon(Icon::Package, 14.0, style::DIM),
                            text(e.name.as_str()).size(12).font(style::bold()).wrapping(text::Wrapping::None),
                            row![
                                icons::icon(if local { Icon::DeviceLaptop } else { Icon::Server }, 12.0, style::DIM),
                                text(runner_label(&e.runner)).size(11).color(style::DIM).wrapping(text::Wrapping::None),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                            text(e.prefix.as_str())
                                .size(11)
                                .font(style::mono())
                                .wrapping(text::Wrapping::None)
                                .ellipsis(text::Ellipsis::End)
                                .width(Fill),
                            text(if e.path.is_empty() { "/" } else { e.path.as_str() })
                                .size(11)
                                .font(style::mono())
                                .color(style::DIM)
                                .wrapping(text::Wrapping::None),
                            action,
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .boxed(),
                    );
                }
            }
        }
        if let Some(e) = &st.error {
            c = c.push(text(e.clone()).size(11).color(style::RED).wrapping(text::Wrapping::WordOrGlyph).boxed());
        }
        // The add row: name, where (an SSH host, or this PC when empty), prefix, default folder.
        fn input<'b>(ph: String, v: &'b str) -> iced::widget::TextInput<'b, Message> {
            text_input(ph, v).size(12).padding([5, 8]).style(style::input)
        }
        let add = (can && !st.prefix.trim().is_empty()).then_some(Message::Via(ViaMsg::SetAdd));
        c = c.push(
            row![
                input(tr::via_name_placeholder(), &st.name).on_input(|v| Message::Via(ViaMsg::SetName(v))).width(120),
                input(tr::via_host_placeholder(), &st.host)
                    .font(style::mono())
                    .on_input(|v| Message::Via(ViaMsg::SetHost(v)))
                    .width(190),
                input(tr::via_prefix_placeholder(), &st.prefix)
                    .font(style::mono())
                    .on_input(|v| Message::Via(ViaMsg::SetPrefix(v)))
                    .on_submit_maybe(add.clone())
                    .width(Fill),
                input(tr::via_default_path_placeholder(), &st.path)
                    .font(style::mono())
                    .on_input(|v| Message::Via(ViaMsg::SetPath(v)))
                    .on_submit_maybe(add.clone())
                    .width(130),
                button(text(tr::via_add()).size(11)).padding([4, 12]).style(style::primary).on_press_maybe(add),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .boxed(),
        );
        // Detection where the add row's host says.
        let where_ = runner_label(&settings_runner(&st.host));
        c = c.push(
            row![
                button(text(if st.detecting { tr::via_detecting() } else { tr::via_detect() }).size(11))
                    .padding([4, 12])
                    .style(style::secondary)
                    .on_press_maybe((can && !st.detecting).then_some(Message::Via(ViaMsg::SetDetect))),
                text(tr::via_detect_where(&where_)).size(11).color(style::FAINT),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed(),
        );
        match &st.detect {
            None => {}
            Some(Err(e)) => c = c.push(text(e.clone()).size(11).color(style::RED).wrapping(text::Wrapping::WordOrGlyph).boxed()),
            Some(Ok(d)) if d.targets.is_empty() => c = c.push(nothing_found(d, false)),
            Some(Ok(d)) => {
                let runner = settings_runner(&st.host);
                for (i, t) in d.targets.iter().enumerate() {
                    let have = st.list().iter().any(|e| e.runner == runner && e.prefix == t.via);
                    c = c.push(
                        row![
                            container(target_row(t, false, None)).width(Fill),
                            button(text(if have { tr::via_detected_added() } else { tr::via_add() }).size(11))
                                .padding([4, 12])
                                .style(style::secondary)
                                .on_press_maybe((can && !have).then_some(Message::Via(ViaMsg::SetAddTarget(i)))),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .boxed(),
                    );
                }
            }
        }
        c.boxed()
    }

    // ------------------------------------------------------------------ 새 세션

    /// 새 세션 → 원격(SSH)'s "들어가기 (선택)": 없음 (SFTP), the saved entries of the typed host,
    /// a typed prefix.
    pub(crate) fn via_new_chips<'a>(&'a self, host: &'a str, via: Option<&'a str>, enabled: bool) -> El<'a> {
        let chip = |label: El<'a>, on: bool, msg: Message| {
            button(label).padding([2, 9]).style(style::choice(on)).on_press_maybe(enabled.then_some(msg)).boxed()
        };
        let runner = ViaRunner::Ssh { host: host.trim().to_owned() };
        let saved: Vec<(usize, &ViaEntry)> = entries_for(self.via.list(), &runner);
        let picked = via.map(str::trim).and_then(|v| saved.iter().find(|(_, e)| e.prefix == v).map(|(i, _)| *i));
        let mut chips = row![chip(
            text(tr::via_new_none()).size(11).boxed(),
            via.is_none(),
            Message::Via(ViaMsg::NewVia(None))
        )]
        .spacing(6);
        for (i, e) in &saved {
            let l = row![
                icons::icon(Icon::Package, 12.0, if picked == Some(*i) { style::ACCENT_TEXT } else { style::DIM }),
                text(e.name.as_str()).size(11),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .boxed();
            chips = chips.push(tip(chip(l, picked == Some(*i), Message::Via(ViaMsg::NewEntry(*i))), e.prefix.clone()));
        }
        let typing = via.is_some() && picked.is_none();
        chips = chips.push(chip(
            text(tr::via_new_type()).size(11).boxed(),
            typing,
            Message::Via(ViaMsg::NewVia(Some(if typing { via.unwrap_or_default().to_owned() } else { String::new() }))),
        ));
        let mut c: Column<El<'a>> = column![
            text(tr::via_new_label()).size(12).font(style::bold()).boxed(),
            chips.wrap().vertical_spacing(4).boxed(),
        ]
        .spacing(6);
        if let Some(v) = via {
            let mut input = text_input(tr::via_prefix_placeholder(), v)
                .id(NEW_VIA_ID)
                .size(12)
                .font(style::mono())
                .padding([6, 8])
                .style(style::input)
                .width(Fill);
            if enabled {
                input = input.on_input(|v| Message::Via(ViaMsg::NewVia(Some(v))));
            }
            c = c.push(input.boxed());
            c = c.push(text(tr::via_new_note()).size(11).color(style::FAINT).wrapping(text::Wrapping::WordOrGlyph).boxed());
        }
        c.boxed()
    }
}

/// Folders that could not be listed and the containers holding them, by [`qualify`]d folder
/// ([`crate::detail::Detail::via_blocked`]).
pub type Blocked = HashMap<String, ViaDetection>;

#[cfg(test)]
mod ask_tests {
    use super::*;

    fn form(runner: ViaRunner, e: ProtoError, found: &[&str]) -> ViaEnterForm {
        ViaEnterForm {
            session: "s".into(),
            stage: Stage::Details,
            at: Some(("r".into(), "state".into())),
            fs_error: Some(e),
            inside: None,
            target: None,
            runner,
            blocked: Some("/home/mzcadm/hermes/state".into()),
            detection: Some(Ok(ViaDetection {
                targets: found
                    .iter()
                    .map(|n| ViaTarget {
                        runtime: "docker".into(),
                        name: (*n).into(),
                        image: String::new(),
                        via: format!("docker exec -i {n}"),
                        path: Some("/opt/data".into()),
                        rw: true,
                        user: String::new(),
                    })
                    .collect(),
                ..Default::default()
            })),
            prefix: String::new(),
            path: String::new(),
            save: false,
            busy: false,
            error: None,
        }
    }

    /// What 세션에 맡기기 sends: the folder, the host, what the refusal said, the containers
    /// found, the tool to open it with; one line.
    #[test]
    fn the_request_to_the_agent_names_the_folder_and_what_is_known() {
        meninx_i18n::set_language(meninx_i18n::Lang::Ko);
        let e = ProtoError::new("fs-permission-owner")
            .arg("path", "/home/mzcadm/hermes/state")
            .arg("owner", "10000:10000")
            .arg("mode", "0700")
            .arg("me", "mzcadm (1000)");
        let ssh = ViaRunner::Ssh { host: "mzcadm@192.168.1.248".into() };
        let t = ask_prompt(&form(ssh.clone(), e.clone(), &["sw-hermes-gateway", "sw-hermes-dashboard"]));
        for want in [
            "`/home/mzcadm/hermes/state`",
            "mzcadm@192.168.1.248",
            "10000:10000",
            "0700",
            "mzcadm (1000)",
            "sw-hermes-gateway, sw-hermes-dashboard",
            "meninx_explorer_open_via",
        ] {
            assert!(t.contains(want), "{want} missing: {t}");
        }
        assert!(!t.contains('\n') && !t.contains('\u{2068}'), "{t:?}");
        // Nothing found, on this PC, behind a root's prefix: said as such, without a host.
        let mut f = form(ViaRunner::Local, ProtoError::new("fs-permission").arg("path", "/x"), &[]);
        f.inside = Some("wsl -u nobody -e".into());
        let t = ask_prompt(&f);
        assert!(t.contains("`wsl -u nobody -e`") && !t.contains("192.168") && !t.contains("sw-hermes"), "{t}");
        assert!(t.contains("meninx_explorer_open_via"), "{t}");
        // Another error: its message goes along.
        let t = ask_prompt(&form(ssh, ProtoError::new("fs-io").arg("path", "/x").arg("detail", "stale handle"), &[]));
        assert!(t.contains("stale handle"), "{t}");
        // A shell has nobody to ask.
        assert!(has_agent("claude") && has_agent("codex") && !has_agent("shell") && !has_agent(""));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, runner: ViaRunner) -> ViaEntry {
        ViaEntry {
            name: name.into(),
            runner,
            prefix: format!("docker exec -i {name}"),
            path: String::new(),
        }
    }

    #[test]
    fn saved_entries_follow_the_runner() {
        let ssh = |h: &str| ViaRunner::Ssh { host: h.into() };
        let list = vec![entry("a", ViaRunner::Local), entry("b", ssh("box")), entry("c", ssh("other")), entry("d", ssh("BOX"))];
        let names = |r: &ViaRunner| entries_for(&list, r).into_iter().map(|(i, e)| (i, e.name.clone())).collect::<Vec<_>>();
        assert_eq!(names(&ViaRunner::Local), [(0, "a".to_owned())]);
        assert_eq!(names(&ssh("box")), [(1, "b".to_owned()), (3, "d".to_owned())]);
        assert!(names(&ssh("none")).is_empty());
        assert_eq!(settings_runner("  "), ViaRunner::Local);
        assert_eq!(settings_runner(" me@box "), ssh("me@box"));
    }

    #[test]
    fn a_detection_prefills_the_container_holding_the_folder() {
        let t = |name: &str, path: Option<&str>| ViaTarget {
            runtime: "docker".into(),
            name: name.into(),
            image: String::new(),
            via: format!("docker exec -i {name}"),
            path: path.map(str::to_owned),
            rw: true,
            user: String::new(),
        };
        let d = ViaDetection {
            targets: vec![t("gw", Some("/opt/data")), t("web", None)],
            ..Default::default()
        };
        let mut f = ViaEnterForm {
            session: "s".into(),
            stage: Stage::Enter,
            at: None,
            fs_error: None,
            inside: None,
            target: None,
            runner: ViaRunner::Local,
            blocked: None,
            detection: None,
            prefix: String::new(),
            path: String::new(),
            save: false,
            busy: false,
            error: None,
        };
        prefill(&mut f, &d);
        assert_eq!((f.prefix.as_str(), f.path.as_str()), ("docker exec -i gw", "/opt/data"));
        assert_eq!(join_abs("/home/me", "state/x"), "/home/me/state/x");
        assert_eq!(join_abs("/", "etc"), "/etc");
        assert_eq!(join_abs("/home/me", ""), "/home/me");
    }
}
