//! Session families in the app (`docs/session-family.md`): the 하위 세션 만들기 dialog, merging
//! a child into its parent / syncing a child from it (row menu, result toast), and the session
//! list's tree order with folding.

use crate::pc::Pc;
use std::collections::HashMap;

use iced::widget::{
    Column, button, checkbox, column, pick_list, row, space, text, text_input,
};
use meninx_views::scroll;
use iced::{Alignment, Element, Fill, Task, Widget as _};
use meninx_client::{MergeResult, ProtoError, RepoMerge};

use crate::app::{ServerApp, Choice, Live, Message, Modal};
use crate::group_pick;
use crate::i18n::{self, tr};
use crate::style;

type El<'a> = Element<'a, Message>;

/// Height of the 분리 / 공유 choices in the dialog.
const CHOICE_H: f32 = 72.0;

/// Levels below a root session (the server's `meninx_core::family::MAX_DEPTH`).
pub const MAX_DEPTH: usize = 2;

/// The 하위 세션 만들기 dialog.
pub struct ChildForm {
    pub parent: String,
    pub title: String,
    /// The child's agent: provider, account, configuration (the parent's at first).
    pub provider: String,
    pub account: Option<String>,
    pub configuration: String,
    pub shared: bool,
    /// The parent's repos picked for a separate child.
    pub repos: Vec<String>,
    pub error: Option<String>,
    pub busy: bool,
}

/// The 부모 세션으로 묶기 dialog: top-level sessions go under a new parent session. The
/// server also inserts a parent between a parent and some of its children; the app offers only
/// top-level sessions for now.
pub struct GroupForm {
    /// Checked sessions, in the order they were checked (the first one's agent is the default).
    pub ids: Vec<String>,
    pub title: String,
    /// The new parent's agent (the first checked session's at first).
    pub provider: String,
    pub account: Option<String>,
    pub configuration: String,
    /// The search box's text (shown with many sessions).
    pub filter: String,
    /// Sessions listed first, above a divider: the ones checked when the dialog opened or the
    /// search text last changed (`new_session_repos::split_pinned`).
    pub pinned: Vec<String>,
    pub error: Option<String>,
    pub busy: bool,
}

#[derive(Debug, Clone)]
pub enum FamilyMsg {
    /// Open the dialog for a child of this session.
    Open(String),
    /// Open the 부모 세션으로 묶기 dialog with these sessions checked.
    GroupOpen(Vec<String>),
    /// Check / uncheck a session in it.
    GroupPick(String, bool),
    GroupTitle(String),
    /// The search box of its session list.
    GroupFilter(String),
    GroupSubmit,
    Grouped(Box<Result<meninx_client::SessionInfo, ProtoError>>),
    Title(String),
    Provider(String),
    /// Account slug; empty = the CLI's default login.
    Account(String),
    Configuration(String),
    Shared(bool),
    Repo(String, bool),
    Submit,
    #[allow(clippy::type_complexity)]
    Created(Box<Result<(meninx_client::SessionInfo, Vec<meninx_client::RepoFailureInfo>), ProtoError>>),
    /// Merge this child into its parent / sync it from its parent.
    Merge(String),
    Sync(String),
    /// A merge / sync finished: shown in this session's panel.
    Merged(String, Result<Vec<RepoMerge>, ProtoError>),
    /// Fold / unfold a parent's children in the list.
    ToggleFold(String),
}

fn fm(m: FamilyMsg) -> Message {
    Message::Family(m)
}

impl ServerApp {
    /// The bot whose sidebar section lists `info` (`docs/bots.md`): a bot itself, a session a
    /// bot started (its worker) and that worker's children. `None` for the other sessions.
    pub(crate) fn bot_owner(&self, info: &meninx_client::SessionInfo) -> Option<String> {
        let is_bot = |id: &str| {
            self.live(id)
                .is_some_and(|l| l.info.mode == meninx_client::SessionMode::Bot)
        };
        if info.mode == meninx_client::SessionMode::Bot {
            return Some(info.id.clone());
        }
        let mut cur = info;
        for _ in 0..=MAX_DEPTH {
            if let Some(b) = cur.bot.as_deref().filter(|b| is_bot(b)) {
                return Some(b.to_owned());
            }
            cur = &self.live(cur.parent.as_deref()?)?.info;
        }
        None
    }

    /// Levels above `id` (0 = a root).
    pub(crate) fn family_depth(&self, id: &str) -> usize {
        let mut n = 0;
        let mut cur = self.live(id).and_then(|l| l.info.parent.clone());
        while let Some(p) = cur {
            n += 1;
            if n > MAX_DEPTH + 1 {
                break;
            }
            cur = self.live(&p).and_then(|l| l.info.parent.clone());
        }
        n
    }

    /// Children of `id`.
    pub(crate) fn family_children(&self, id: &str) -> usize {
        self.sessions
            .iter()
            .filter(|l| l.info.parent.as_deref() == Some(id))
            .count()
    }

    /// Can `id` get a child (a workspace session above the depth limit)?
    pub(crate) fn can_have_child(&self, id: &str) -> bool {
        self.live(id).is_some_and(|l| {
            l.info.mode == meninx_client::SessionMode::Workspace
                && l.info.kind == meninx_client::SessionKind::Agent
        }) && self.family_depth(id) < MAX_DEPTH
    }

    /// Can `id` go under a new parent from the app (a top-level workspace agent session)?
    pub(crate) fn can_group(&self, id: &str) -> bool {
        self.live(id).is_some_and(|l| {
            l.info.parent.is_none()
                && l.info.mode == meninx_client::SessionMode::Workspace
                && l.info.kind == meninx_client::SessionKind::Agent
        })
    }

    /// What the 부모 세션으로 묶기 dialog offers: groupable sessions that are not archived, and
    /// any already checked.
    pub(crate) fn group_choices(&self, f: &GroupForm) -> Vec<&Live> {
        self.sessions
            .iter()
            .filter(|l| self.can_group(&l.info.id) && (!l.info.archived || f.ids.contains(&l.info.id)))
            .collect()
    }

    /// `members` (one list group, in its order) as a tree: each session followed by its
    /// children (in the group's order), with its depth; folded parents hide their descendants.
    /// A child whose parent is not in the group shows as a root.
    pub(crate) fn family_order<'a>(&self, members: Vec<&'a Live>) -> Vec<(&'a Live, usize)> {
        let ids: Vec<&str> = members.iter().map(|l| l.info.id.as_str()).collect();
        let mut kids: HashMap<&str, Vec<&'a Live>> = HashMap::new();
        let mut roots = Vec::new();
        for l in &members {
            match l.info.parent.as_deref().filter(|p| ids.contains(p)) {
                Some(p) => kids.entry(p).or_default().push(l),
                None => roots.push(*l),
            }
        }
        let mut out = Vec::new();
        fn walk<'a>(
            l: &'a Live,
            depth: usize,
            kids: &HashMap<&str, Vec<&'a Live>>,
            folded: &std::collections::BTreeSet<String>,
            out: &mut Vec<(&'a Live, usize)>,
        ) {
            out.push((l, depth));
            if depth > MAX_DEPTH || folded.contains(&l.info.id) {
                return;
            }
            for c in kids.get(l.info.id.as_str()).into_iter().flatten() {
                walk(c, depth + 1, kids, folded, out);
            }
        }
        for r in roots {
            walk(r, 0, &kids, &self.ui.folded_families, &mut out);
        }
        out
    }

    pub(crate) fn on_family(&mut self, pc: &mut Pc, m: FamilyMsg) -> Task<Message> {
        match m {
            FamilyMsg::Open(parent) => {
                if !self.connected() || !self.can_have_child(&parent) {
                    return Task::none();
                }
                let Some(info) = self.live(&parent).map(|l| &l.info) else {
                    return Task::none();
                };
                let repos = info.repos.iter().map(|r| r.repo.clone()).collect();
                let (provider, account, configuration) =
                    (info.provider.clone(), info.account.clone(), info.configuration.clone());
                self.modal = Some(Modal::NewChild(ChildForm {
                    parent,
                    title: String::new(),
                    provider,
                    account,
                    configuration,
                    shared: false,
                    repos,
                    error: None,
                    busy: false,
                }));
                Task::none()
            }
            FamilyMsg::Title(t) => {
                if let Some(Modal::NewChild(f)) = &mut self.modal {
                    f.title = t;
                }
                Task::none()
            }
            FamilyMsg::Provider(p) => {
                // The parent's (the first grouped session's) account for its provider, else
                // the provider's default.
                let source = match &self.modal {
                    Some(Modal::NewChild(f)) => Some(f.parent.clone()),
                    Some(Modal::Group(f)) => f.ids.first().cloned(),
                    _ => None,
                };
                let same = source
                    .and_then(|id| self.live(&id))
                    .filter(|l| l.info.provider == p)
                    .map(|l| l.info.account.clone());
                let account = same.unwrap_or_else(|| self.default_account(&p));
                match &mut self.modal {
                    Some(Modal::NewChild(f)) => (f.provider, f.account) = (p, account),
                    Some(Modal::Group(f)) => (f.provider, f.account) = (p, account),
                    _ => {}
                }
                Task::none()
            }
            FamilyMsg::Account(a) => {
                let a = (!a.is_empty()).then_some(a);
                match &mut self.modal {
                    Some(Modal::NewChild(f)) => f.account = a,
                    Some(Modal::Group(f)) => f.account = a,
                    _ => {}
                }
                Task::none()
            }
            FamilyMsg::Configuration(v) => {
                match &mut self.modal {
                    Some(Modal::NewChild(f)) => f.configuration = v,
                    Some(Modal::Group(f)) => f.configuration = v,
                    _ => {}
                }
                Task::none()
            }
            FamilyMsg::GroupOpen(ids) => {
                let ids: Vec<String> = ids.into_iter().filter(|id| self.can_group(id)).collect();
                let first = ids.first().and_then(|id| self.live(id)).map(|l| &l.info);
                let (Some(i), true) = (first, self.connected()) else {
                    return Task::none();
                };
                let (provider, account, configuration) =
                    (i.provider.clone(), i.account.clone(), i.configuration.clone());
                self.modal = Some(Modal::Group(GroupForm {
                    pinned: ids.clone(),
                    ids,
                    title: String::new(),
                    provider,
                    account,
                    configuration,
                    filter: String::new(),
                    error: None,
                    busy: false,
                }));
                Task::none()
            }
            FamilyMsg::GroupFilter(q) => {
                if let Some(Modal::Group(f)) = &mut self.modal {
                    f.filter = q;
                    f.pinned = f.ids.clone();
                }
                Task::none()
            }
            FamilyMsg::GroupPick(id, on) => {
                if let Some(Modal::Group(f)) = &mut self.modal {
                    f.ids.retain(|x| *x != id);
                    if on {
                        f.ids.push(id);
                    }
                }
                Task::none()
            }
            FamilyMsg::GroupTitle(t) => {
                if let Some(Modal::Group(f)) = &mut self.modal {
                    f.title = t;
                }
                Task::none()
            }
            FamilyMsg::GroupSubmit => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(Modal::Group(f)) = &self.modal else {
                    return Task::none();
                };
                if f.busy || f.ids.is_empty() {
                    return Task::none();
                }
                let (ids, title) = (f.ids.clone(), f.title.trim().to_owned());
                let agent = meninx_client::ChildAgent {
                    provider: f.provider.clone(),
                    account: f.account.clone(),
                    configuration: f.configuration.clone(),
                };
                // The first session's agent goes as `None` (the server's default).
                let same = self.live(&ids[0]).is_some_and(|l| {
                    l.info.provider == agent.provider
                        && l.info.account == agent.account
                        && l.info.configuration == agent.configuration
                });
                let agent = (!same).then_some(agent);
                if let Some(Modal::Group(f)) = &mut self.modal {
                    f.busy = true;
                    f.error = None;
                }
                crate::script::log(&format!("group sessions {ids:?} agent={agent:?}"));
                Task::perform(
                    async move { c.group_sessions(ids, &title, agent, true).await },
                    |r| fm(FamilyMsg::Grouped(Box::new(r))),
                )
            }
            FamilyMsg::Grouped(r) => match *r {
                Ok(info) => {
                    // The grouped sessions are its children now: leave the edit mode.
                    self.session_edit = Default::default();
                    self.on_created(pc, Ok((info, Vec::new(), Vec::new())))
                }
                Err(e) => {
                    if let Some(Modal::Group(f)) = &mut self.modal {
                        f.busy = false;
                        f.error = Some(i18n::proto_error(&e));
                    }
                    Task::none()
                }
            },
            FamilyMsg::Shared(v) => {
                if let Some(Modal::NewChild(f)) = &mut self.modal {
                    f.shared = v;
                }
                Task::none()
            }
            FamilyMsg::Repo(id, on) => {
                if let Some(Modal::NewChild(f)) = &mut self.modal {
                    f.repos.retain(|r| *r != id);
                    if on {
                        f.repos.push(id);
                    }
                }
                Task::none()
            }
            FamilyMsg::Submit => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(Modal::NewChild(f)) = &mut self.modal else {
                    return Task::none();
                };
                if f.busy || (!f.shared && f.repos.is_empty()) {
                    return Task::none();
                }
                f.busy = true;
                f.error = None;
                let (parent, shared, repos, title) =
                    (f.parent.clone(), f.shared, f.repos.clone(), f.title.trim().to_owned());
                let agent = meninx_client::ChildAgent {
                    provider: f.provider.clone(),
                    account: f.account.clone(),
                    configuration: f.configuration.clone(),
                };
                // The parent's agent goes as `None` (the server's default).
                let same = self.live(&parent).is_some_and(|l| {
                    l.info.provider == agent.provider
                        && l.info.account == agent.account
                        && l.info.configuration == agent.configuration
                });
                let agent = (!same).then_some(agent);
                crate::script::log(&format!(
                    "new child of {parent}: shared={shared} repos={repos:?} agent={agent:?}"
                ));
                Task::perform(
                    async move {
                        c.create_child_session(&parent, shared, repos, &title, agent, true, 0, 0)
                            .await
                    },
                    |r| fm(FamilyMsg::Created(Box::new(r))),
                )
            }
            FamilyMsg::Created(r) => match *r {
                Ok((info, failures)) => self.on_created(pc, Ok((info, failures, Vec::new()))),
                Err(e) => {
                    if let Some(Modal::NewChild(f)) = &mut self.modal {
                        f.busy = false;
                        f.error = Some(i18n::proto_error(&e));
                    }
                    Task::none()
                }
            },
            FamilyMsg::Merge(child) | FamilyMsg::Sync(child) if self.online().is_none() => {
                let _ = child;
                Task::none()
            }
            FamilyMsg::Merge(child) => {
                let c = self.online().expect("online");
                // The result shows where the merge landed: the parent.
                let shown = self
                    .live(&child)
                    .and_then(|l| l.info.parent.clone())
                    .unwrap_or_else(|| child.clone());
                Task::perform(async move { c.merge_child(&child, false).await }, move |r| {
                    fm(FamilyMsg::Merged(shown.clone(), r))
                })
            }
            FamilyMsg::Sync(child) => {
                let c = self.online().expect("online");
                let shown = child.clone();
                Task::perform(async move { c.sync_parent(&child).await }, move |r| {
                    fm(FamilyMsg::Merged(shown.clone(), r))
                })
            }
            FamilyMsg::Merged(session, r) => {
                use crate::notices::{Notice, Text, Tone};
                let tone = match &r {
                    Err(_) => Tone::Error,
                    Ok(m) if m.iter().any(|x| matches!(x.result, MergeResult::Failed { .. })) => {
                        Tone::Error
                    }
                    Ok(m) if m.iter().any(|x| matches!(x.result, MergeResult::Conflicts { .. })) => {
                        Tone::Warning
                    }
                    Ok(_) => Tone::Success,
                };
                let msg = match r {
                    Ok(m) => merge_summary(&m),
                    Err(e) => i18n::proto_error(&e),
                };
                crate::script::log(&format!("merge result for {session}: {msg}"));
                let owner = self.workspace_owner(&session);
                self.notify(pc, 
                    Notice::new(tone, Text::tr(tr::merge_notice_title))
                        .body(msg)
                        .session(owner)
                        .toast(),
                );
                Task::none()
            }
            FamilyMsg::ToggleFold(id) => {
                if !self.ui.folded_families.remove(&id) {
                    self.ui.folded_families.insert(id);
                }
                self.save_ui();
                Task::none()
            }
        }
    }

    pub(crate) fn child_card<'a>(&'a self, f: &'a ChildForm) -> El<'a> {
        let parent = self.live(&f.parent);
        let ptitle = parent.map(|l| l.info.title.as_str()).unwrap_or("?");
        let mut c = Column::<El<'a>>::new()
            .spacing(10)
            .push(
                column![
                    text(tr::session_name_label()).size(12).font(style::bold()),
                    text_input(tr::child_title_placeholder(), &f.title)
                        .on_input(|v| fm(FamilyMsg::Title(v)))
                        .on_submit(fm(FamilyMsg::Submit))
                        .size(13)
                        .padding([5, 8])
                        .style(style::input),
                ]
                .spacing(4)
                .boxed(),
            )
            .push(self.child_agent_fields(f));
        let choice = |shared: bool, label: String, hint: String| -> El<'a> {
            let on = f.shared == shared;
            button(
                column![
                    text(label).size(13).font(style::bold()),
                    text(hint).size(11).color(style::DIM),
                ]
                .spacing(2),
            )
            .padding([6, 10])
            .width(Fill)
            // Same height for both, whatever their hints wrap to.
            .height(CHOICE_H)
            .style(style::choice(on))
            .on_press(fm(FamilyMsg::Shared(shared)))
            .boxed()
        };
        c = c.push(
            row![
                choice(false, tr::child_separate(), tr::child_separate_hint()),
                choice(true, tr::child_shared(), tr::child_shared_hint()),
            ]
            .spacing(8)
            .boxed(),
        );
        if !f.shared {
            c = c.push(text(tr::child_repos_label()).size(12).font(style::bold()).boxed());
            for r in parent.map(|l| l.info.repos.as_slice()).unwrap_or(&[]) {
                let id = r.repo.clone();
                c = c.push(
                    checkbox(f.repos.contains(&r.repo))
                        .label(format!("{}  ·  {}", r.name, r.branch))
                        .on_toggle(move |v| fm(FamilyMsg::Repo(id.clone(), v)))
                        .size(15)
                        .text_size(12)
                        .boxed(),
                );
            }
        }
        // The title and the buttons stay put; the fields between them scroll when the dialog
        // would be taller than the window.
        let mut c = column![
            text(tr::child_dialog_title(ptitle)).size(18).font(style::bold()),
            scroll(c).height(crate::view::fit_up_to_room()).spacing(6),
        ]
        .spacing(10);
        if let Some(e) = &f.error {
            c = c.push(crate::view::error_box(e));
        }
        let ready = !f.busy && self.connected() && (f.shared || !f.repos.is_empty());
        c = c.push(
            row![
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                button(text(tr::child_create()).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(ready.then(|| fm(FamilyMsg::Submit))),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed(),
        );
        c.width(520).boxed()
    }

    /// The 부모 세션으로 묶기 dialog.
    pub(crate) fn group_card<'a>(&'a self, f: &'a GroupForm) -> El<'a> {
        let c = Column::<El<'a>>::new()
            .spacing(10)
            .push(
                column![
                    text(tr::session_name_label()).size(12).font(style::bold()),
                    text_input(tr::child_title_placeholder(), &f.title)
                        .on_input(|v| fm(FamilyMsg::GroupTitle(v)))
                        .on_submit(fm(FamilyMsg::GroupSubmit))
                        .size(13)
                        .padding([5, 8])
                        .style(style::input),
                ]
                .spacing(4)
                .boxed(),
            )
            .push(
                self.agent_fields(
                    &f.provider,
                    f.account.as_deref(),
                    &f.configuration,
                    AgentFieldMsgs {
                        provider: |v| fm(FamilyMsg::Provider(v)),
                        account: |v| fm(FamilyMsg::Account(v)),
                        configuration: |v| fm(FamilyMsg::Configuration(v)),
                    },
                )
                .push(text(tr::group_agent_hint()).size(11).color(style::DIM).boxed())
                .boxed(),
            )
            .push(self.group_sessions_section(f));
        let mut c = column![
            text(tr::group_dialog_title()).size(18).font(style::bold()),
            text(tr::group_dialog_body()).size(12).color(style::DIM),
            scroll(c).height(crate::view::fit_up_to_room()).spacing(6),
        ]
        .spacing(10);
        if let Some(e) = &f.error {
            c = c.push(crate::view::error_box(e));
        }
        let ready = !f.busy && self.connected() && !f.ids.is_empty();
        c = c.push(
            row![
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                button(text(tr::group_create(i18n::count(f.ids.len()))).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(ready.then(|| fm(FamilyMsg::GroupSubmit))),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed(),
        );
        c.width(520).boxed()
    }

    /// The dialog's sessions, in a card like the new-session dialog's repositories: a checkbox
    /// per offered session with its repositories' base branches; the list scrolls past
    /// `REPO_LIST_MAX_H`, and from `SEARCH_MIN_SESSIONS` sessions on there is a search box, the
    /// checked sessions as chips and their count. A session that has a repository on another
    /// base branch than a checked one cannot be checked (the server would refuse the group).
    fn group_sessions_section<'a>(&'a self, f: &'a GroupForm) -> El<'a> {
        use crate::icons::{self, Icon};
        use crate::view::tip;
        let choices = self.group_choices(f);
        let picked = || f.ids.iter().filter_map(|id| self.live(id)).map(|l| &l.info);
        let many = choices.len() >= group_pick::SEARCH_MIN_SESSIONS;
        let mut head = row![text(tr::group_sessions_label()).size(12).font(style::bold())]
            .spacing(8)
            .align_y(Alignment::Center);
        if many {
            head = head.push(space().width(Fill).boxed()).push(
                text(tr::new_repos_selected(f.ids.len() as i64))
                    .size(11)
                    .color(style::DIM)
                    .boxed(),
            );
        }
        let mut c = Column::<El<'a>>::new().spacing(6).push(head.boxed());
        if many && !f.ids.is_empty() {
            let mut chips = row![].spacing(4);
            for s in picked() {
                let chip = button(
                    row![text(s.title.as_str()).size(12), icons::icon(Icon::X, 12.0, style::DIM)]
                        .spacing(4)
                        .align_y(Alignment::Center),
                )
                .padding([2, 8])
                .style(style::choice(true))
                .on_press_maybe((!f.busy).then(|| fm(FamilyMsg::GroupPick(s.id.clone(), false))));
                chips = chips.push(tip(chip.boxed(), tr::new_repo_chip_remove()));
            }
            c = c.push(chips.wrap().vertical_spacing(4).boxed());
        }
        if many {
            c = c.push(
                text_input(tr::group_sessions_search(), &f.filter)
                    .on_input(|v| fm(FamilyMsg::GroupFilter(v)))
                    .size(12)
                    .padding([5, 8])
                    .style(style::input)
                    .boxed(),
            );
        }
        let line = |l: &'a Live| -> El<'a> {
            let s = &l.info;
            let id = s.id.clone();
            let checked = f.ids.contains(&s.id);
            let clash = (!checked).then(|| group_pick::base_clash(picked(), s)).flatten();
            let repos = s.repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
            let label = if repos.is_empty() {
                s.title.clone()
            } else {
                format!("{}  ·  {repos}", s.title)
            };
            let mut bases: Vec<&str> = Vec::new();
            for r in &s.repos {
                if !r.base.is_empty() && !bases.contains(&r.base.as_str()) {
                    bases.push(&r.base);
                }
            }
            let mut line = row![
                checkbox(checked)
                    .label(label)
                    .on_toggle_maybe(
                        (!f.busy && clash.is_none())
                            .then_some(move |v| fm(FamilyMsg::GroupPick(id.clone(), v)))
                    )
                    .size(15)
                    .text_size(12)
                    .width(Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if !bases.is_empty() {
                // The session settings dialog's "← base".
                line = line.push(
                    text(format!("← {}", bases.join(", ")))
                        .size(11)
                        .font(style::mono())
                        .color(if clash.is_some() { style::AMBER } else { style::DIM })
                        .boxed(),
                );
            }
            match clash {
                Some(x) => tip(line.boxed(), tr::group_base_clash(x.name, x.base, x.picked)),
                None => line.boxed(),
            }
        };
        // The sessions checked when the dialog opened (or the search changed) first. The
        // filter is the search box's: none is shown, so none applies, with few sessions.
        let (top, rest) = crate::new_session_repos::split_pinned(
            choices.iter().copied(),
            |l| f.pinned.contains(&l.info.id),
            |l| !many || group_pick::matches(&f.filter, &l.info),
        );
        let list = crate::view::pick_rows(
            top.into_iter().map(&line).collect(),
            rest.into_iter().map(&line).collect(),
            tr::pick_other_sessions(),
            tr::group_sessions_search_none(),
            many && !f.filter.trim().is_empty(),
        );
        c = c
            .push(
                scroll(list)
                    .width(Fill)
                    .height(iced::Length::Fit.max(crate::view::REPO_LIST_MAX_H))
                    .spacing(6)
                    .boxed(),
            )
            .push(text(tr::group_sessions_note()).size(11).color(style::DIM).boxed());
        iced::widget::container(c).padding(10).width(Fill).style(style::card).boxed()
    }

    /// The child's agent, account and configuration.
    fn child_agent_fields<'a>(&'a self, f: &'a ChildForm) -> El<'a> {
        self.agent_fields(
            &f.provider,
            f.account.as_deref(),
            &f.configuration,
            AgentFieldMsgs {
                provider: |v| fm(FamilyMsg::Provider(v)),
                account: |v| fm(FamilyMsg::Account(v)),
                configuration: |v| fm(FamilyMsg::Configuration(v)),
            },
        )
        .push(text(tr::child_agent_hint()).size(11).color(style::DIM).boxed())
        .boxed()
    }

    /// Agent, account (providers with accounts) and configuration fields, as in the new session
    /// dialog (the 하위 세션 만들기 and 세션 인수인계 dialogs). `provider` stays listed even when
    /// it is no longer detected.
    pub(crate) fn agent_fields<'a>(
        &'a self,
        provider: &str,
        account: Option<&str>,
        configuration: &str,
        on: AgentFieldMsgs,
    ) -> Column<El<'a>> {
        use crate::view::label;
        let providers = self
            .providers
            .iter()
            .filter(|p| p.detection.usable || p.id == provider)
            .fold(row![].spacing(6), |r, p| {
                let (g, col) = crate::view::provider_glyph(self, &p.id);
                r.push(
                    button(
                        row![text(g).color(col).size(13), text(p.name.as_str()).size(13)]
                            .spacing(6),
                    )
                    .padding([5, 12])
                    .style(style::choice(provider == p.id))
                    .on_press((on.provider)(p.id.clone()))
                    .boxed(),
                )
            });
        let mut c = column![label(tr::agent_label()), providers].spacing(8);
        if self.provider(provider).is_some_and(|p| p.caps.accounts) {
            let accounts: Vec<Choice> = std::iter::once(Choice {
                key: String::new(),
                label: tr::account_default(),
            })
            .chain(
                self.accounts
                    .iter()
                    .filter(|a| a.provider == provider)
                    .map(|a| Choice {
                        key: a.slug.clone(),
                        label: a.name.clone(),
                    }),
            )
            .collect();
            let key = account.unwrap_or_default();
            let sel = accounts.iter().find(|c| c.key == key).cloned();
            c = c.push(label(tr::account_label())).push(
                pick_list(sel, accounts, |c: &Choice| c.label.clone())
                    .on_select(move |c: Choice| (on.account)(c.key))
                    .text_size(13)
                    .padding([5, 8])
                    .width(Fill)
                    .boxed(),
            );
        }
        let configs = self.session_config_choices();
        let sel = configs.iter().find(|c| c.key == configuration).cloned();
        c.push(label(tr::configuration_label())).push(
            pick_list(sel, configs, |c: &Choice| c.label.clone())
                .on_select(move |c: Choice| (on.configuration)(c.key))
                .text_size(13)
                .padding([5, 8])
                .width(Fill)
                .boxed(),
        )
    }
}

/// What [`ServerApp::agent_fields`] sends: the picked provider id, account slug (empty = the CLI's
/// default login) and configuration slug.
#[derive(Clone, Copy)]
pub(crate) struct AgentFieldMsgs {
    pub provider: fn(String) -> Message,
    pub account: fn(String) -> Message,
    pub configuration: fn(String) -> Message,
}

/// One line per repo of a merge / sync (user-facing, translated).
fn merge_summary(m: &[RepoMerge]) -> String {
    if m.is_empty() {
        return tr::merge_nothing();
    }
    m.iter()
        .map(|r| match &r.result {
            MergeResult::Merged => tr::merge_merged(&r.name),
            MergeResult::UpToDate => tr::merge_up_to_date(&r.name),
            MergeResult::Conflicts { files } => {
                tr::merge_conflicts(i18n::count(files.len()), &r.name)
            }
            MergeResult::Failed { error } => tr::merge_failed(&r.name, error),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
