//! User terminals of a session in the detail area (Hermes Desk's `UserTerminalPane`,
//! `NewTerminalMenu`, `lib/terminals.ts`): shells or commands the server runs in the session's
//! folder (`uterm.*`). Their output, input and size go through the same `term.*` stream as
//! the agent's terminal, keyed by the terminal's id (`<session>:t<n>`). They show in 열린
//! 항목's Terminal group and in the detail pane; the server keeps them while it runs.

use crate::pc::Pc;
use iced::widget::{Column, button, column, container, hover, row, space, text, text_input};
use iced::{Alignment, Color, Element, Fill, Task, Widget as _};
use meninx_client::{Elevation, PortInfo, ProtoError, SessionState, ShellInfo, TermChunk, UserTerm};
use meninx_term::{TermModel, TerminalView};

use crate::app::{ServerApp, Live, Message};
use crate::detail::ItemKey;
use crate::i18n::{self, tr};
use crate::icons::Icon;
use crate::style;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// A user terminal as the app keeps it.
pub struct UTermView {
    pub info: UserTerm,
    pub term: TermModel,
    /// `term.attach` was requested on the current client.
    pub attached: bool,
}

#[derive(Debug, Clone)]
pub enum UTermMsg {
    Loaded(String, Result<Vec<UserTerm>, ProtoError>),
    /// "+ 새로 열기" → a terminal of `shell` (`None` = the default) in the picked folder, for
    /// session `.0` or 공용 (the switch, or Alt held); `.2`: as administrator (the row's 🛡).
    Open(String, Option<String>, bool),
    /// The shells of the server, and the default one (☆, `ui.json`).
    Shells(Result<Vec<ShellInfo>, ProtoError>),
    SetDefaultShell(String),
    /// The folder a new terminal starts in.
    Dir(DirChoice),
    /// A 공용 start folder picked with 폴더 선택….
    PickedDir(String),
    /// 실행 중인 서버: ask again (while the menu is open), and the answer for a scope.
    PortsTick,
    Ports(String, Result<Vec<PortInfo>, ProtoError>),
    /// A terminal asked for; `true`: from the side panel (스크립트), placed by the rule.
    Opened(String, Result<UserTerm, ProtoError>, bool),
    Stop(String),
    Rerun(String),
    /// Stop (if running) and forget (Desk's 종료하고 목록에서 지우기 / 목록에서 지우기).
    Remove(String),
    Done(String, Result<(), ProtoError>),
    Attached(String, Result<(), ProtoError>),
    /// "+ 새로 열기"'s 이 세션 (false) | 공용 (true).
    Scope(bool),
    /// The "+ 새로 열기" menu opened / closed.
    NewMenu(bool),
}

/// The session of a user terminal id (`""` for a 공용 one, `g:t<n>`).
pub fn session_of(id: &str) -> Option<&str> {
    if id.starts_with("g:t") {
        return Some("");
    }
    id.rsplit_once(":t").map(|(s, _)| s)
}

fn alive(s: SessionState) -> bool {
    matches!(s, SessionState::Running)
}

/// The status dot of a terminal (Desk's `process-dot`: running / failed / done).
pub fn dot<'a>(state: SessionState) -> El<'a> {
    let c = match state {
        SessionState::Running => style::GREEN,
        SessionState::Exited(Some(0)) | SessionState::Stopped => style::FAINT,
        _ => style::RED,
    };
    container(space().width(8).height(8))
        .style(style::dot(c))
        .boxed()
}

impl Live {
    pub fn uterm(&self, id: &str) -> Option<&UTermView> {
        self.uterms.iter().find(|t| t.info.id == id)
    }
}

impl ServerApp {
    /// A terminal by id: `live`'s, the session its id names (`<session>:t<n>`, the detail
    /// area of a folder shows its sessions' terminals) or a 공용 one.
    pub fn find_uterm<'a>(&'a self, live: &'a Live, id: &str) -> Option<&'a UTermView> {
        live.uterm(id)
            .or_else(|| {
                let (sid, _) = id.rsplit_once(":t")?;
                self.live(sid)?.uterm(id)
            })
            .or_else(|| self.global_uterms.iter().find(|t| t.info.id == id))
    }

    /// The terminals of session `sid` (`""`: the 공용 ones).
    fn uterm_list(&self, sid: &str) -> Option<&Vec<UTermView>> {
        if sid.is_empty() {
            Some(&self.global_uterms)
        } else {
            self.live(sid).map(|l| &l.uterms)
        }
    }

    fn uterm_list_mut(&mut self, sid: &str) -> Option<&mut Vec<UTermView>> {
        if sid.is_empty() {
            Some(&mut self.global_uterms)
        } else {
            self.live_mut(sid).map(|l| &mut l.uterms)
        }
    }

    fn uterm_mut(&mut self, id: &str) -> Option<&mut UTermView> {
        let sid = session_of(id)?.to_owned();
        self.uterm_list_mut(&sid)?
            .iter_mut()
            .find(|t| t.info.id == id)
    }

    /// Ask the server for a session's terminals (`""`: the 공용 ones).
    pub(crate) fn load_uterms(&self, sid: &str) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let sid = sid.to_owned();
        Task::perform(
            {
                let sid = sid.clone();
                async move { c.uterm_list(&sid).await }
            },
            move |r| Message::UTerm(UTermMsg::Loaded(sid.clone(), r)),
        )
    }

    /// Attach the terminals of `sid` that are not attached on this client yet.
    fn attach_uterms(&mut self, sid: &str) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let Some(list) = self.uterm_list_mut(sid) else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        for t in list {
            if t.attached {
                continue;
            }
            t.attached = true;
            let off = t.term.last_offset();
            let from = (off > 0).then_some(off);
            let (c, id) = (c.clone(), t.info.id.clone());
            tasks.push(Task::perform(
                {
                    let id = id.clone();
                    async move { c.attach(&id, from).await.map(drop) }
                },
                move |r| Message::UTerm(UTermMsg::Attached(id.clone(), r)),
            ));
        }
        Task::batch(tasks)
    }

    /// The server's list replaces the one of `sid` (output kept per id); a pane showing a
    /// terminal that is gone shows nothing. Returns the ids new in a list already known.
    fn set_uterms(&mut self, pc: &mut Pc, sid: &str, list: Vec<UserTerm>) -> Vec<String> {
        let known = !self.uterms_listed.insert(sid.to_owned());
        let config = pc.term_config.clone();
        let Some(cur) = self.uterm_list_mut(sid) else {
            return Vec::new();
        };
        let mut old = std::mem::take(cur);
        let fresh: Vec<String> = list
            .iter()
            .filter(|i| known && !old.iter().any(|t| t.info.id == i.id))
            .map(|i| i.id.clone())
            .collect();
        for info in list {
            match old.iter().position(|t| t.info.id == info.id) {
                Some(i) => {
                    let mut t = old.remove(i);
                    t.info = info;
                    cur.push(t);
                }
                None => cur.push(UTermView {
                    info,
                    term: TermModel::new(120, 30, &config),
                    attached: false,
                }),
            }
        }
        // Every terminal: a folder's detail area also shows those of the sessions sharing it
        // (a shared child's terminal is the active item of its owner's area).
        let known: Vec<String> = self
            .sessions
            .iter()
            .flat_map(|l| l.uterms.iter())
            .chain(self.global_uterms.iter())
            .map(|t| t.info.id.clone())
            .collect();
        for l in &mut self.sessions {
            if let ItemKey::Terminal(id) = &l.detail.active
                && !known.contains(id)
            {
                l.detail.active = ItemKey::Nothing;
            }
        }
        fresh
    }

    fn uterm_infos(&self, sid: &str) -> Vec<UserTerm> {
        self.uterm_list(sid)
            .map(|l| l.iter().map(|x| x.info.clone()).collect())
            .unwrap_or_default()
    }

    pub(crate) fn on_uterm(&mut self, pc: &mut Pc, m: UTermMsg) -> Task<Message> {
        match m {
            UTermMsg::Loaded(sid, Ok(list)) => {
                let fresh = self.set_uterms(pc, &sid, list);
                let mut tasks = Vec::new();
                // Opened by someone else (a widget's term.open): where the terminal rule says.
                if self.uterms_opening == 0 {
                    let show_in = if sid.is_empty() { self.selected.clone() } else { Some(sid.clone()) };
                    for id in fresh.into_iter().filter(|_| show_in.is_some()) {
                        let show_in = show_in.clone().unwrap_or_default();
                        let key = ItemKey::Terminal(id);
                        let owner = self.entry_owner(&show_in, &key);
                        let opener = crate::tab_place::Opener::Agent;
                        self.place_opened(pc, &opener, (owner, key.clone()), crate::ui_state::PlaceKind::Terminal, None);
                        tasks.push(self.show_opened(pc, &opener, &show_in, key));
                    }
                }
                self.sync_web(pc);
                tasks.push(self.attach_uterms(&sid));
                Task::batch(tasks)
            }
            UTermMsg::Loaded(_, Err(e)) => {
                tracing::debug!("uterm.list: {e}");
                Task::none()
            }
            UTermMsg::Open(sid, shell, admin) => {
                // The detail area is the folder's; the terminal is the shown session's.
                let sid = if sid.is_empty() { sid } else { self.term_session(&sid) };
                self.new_menu = false;
                self.rail_open = false;
                let Some(c) = self.online() else {
                    return Task::none();
                };
                self.uterms_opening += 1;
                let global = self.new_global || pc.win.modifiers.alt();
                let shell = shell.or_else(|| self.ui.default_shell.clone());
                let mut o = meninx_client::UTermOpen {
                    shell,
                    admin,
                    ..Default::default()
                };
                if global {
                    o.cwd = self.new_dir_global.clone();
                    if let Some(d) = &o.cwd {
                        let r = &mut self.ui.recent_term_dirs;
                        r.retain(|x| x != d);
                        r.insert(0, d.clone());
                        r.truncate(RECENT_DIRS);
                        self.save_ui();
                    }
                } else {
                    o.session = sid.clone();
                    o.repo = match &self.new_dir_repo {
                        Some(r) => r.clone(),
                        None => self
                            .detail(&sid)
                            .map(|d| d.repo.clone())
                            .filter(|r| !r.is_empty()),
                    };
                }
                let target = o.session.clone();
                Task::perform(async move { c.uterm_open(o).await }, move |r| {
                    Message::UTerm(UTermMsg::Opened(target.clone(), r, false))
                })
            }
            UTermMsg::Shells(r) => {
                match r {
                    Ok(s) => self.shells = Some(s),
                    Err(e) => tracing::debug!("uterm.shells: {e}"),
                }
                Task::none()
            }
            UTermMsg::SetDefaultShell(id) => {
                self.ui.default_shell = Some(id);
                self.save_ui();
                Task::none()
            }
            UTermMsg::Dir(choice) => {
                match choice {
                    DirChoice::Repo(id, _) => self.new_dir_repo = Some(Some(id)),
                    DirChoice::SessionFolder => self.new_dir_repo = Some(None),
                    DirChoice::Home => self.new_dir_global = None,
                    DirChoice::Path(p) => self.new_dir_global = Some(p),
                    DirChoice::Pick => {
                        self.new_menu = false;
                        return self.update(pc, Message::PickTermFolder);
                    }
                }
                Task::none()
            }
            UTermMsg::PickedDir(p) => {
                self.new_dir_global = Some(p);
                self.new_global = true;
                self.new_menu = true;
                Task::none()
            }
            UTermMsg::PortsTick => self.load_ports(),
            UTermMsg::Ports(scope, r) => {
                if scope == self.ports_scope() {
                    self.ports = r.unwrap_or_default();
                }
                Task::none()
            }
            UTermMsg::Opened(sid, Ok(t), panel) => {
                self.uterms_opening = self.uterms_opening.saturating_sub(1);
                let id = t.id.clone();
                let mut list = self.uterm_infos(&sid);
                if !list.iter().any(|x| x.id == id) {
                    list.push(t);
                }
                self.set_uterms(pc, &sid, list);
                // Shown in the selected session's detail area, opened if hidden.
                let Some(show_in) = (if sid.is_empty() {
                    self.selected.clone()
                } else {
                    Some(sid.clone())
                }) else {
                    return self.attach_uterms(&sid);
                };
                pc.prefs.detail_collapsed = false;
                // In the detached window used last, if that is where it was asked for.
                let owner = self.entry_owner(&show_in, &ItemKey::Terminal(id.clone()));
                if panel {
                    // From the side panel (스크립트): where the terminal rule says.
                    let e = (owner, ItemKey::Terminal(id.clone()));
                    let kind = crate::ui_state::PlaceKind::Terminal;
                    self.place_opened(pc, &crate::tab_place::Opener::Panel, e, kind, None);
                } else {
                    self.place_new(&owner, &ItemKey::Terminal(id.clone()));
                }
                let show = self.activate(pc, &show_in, ItemKey::Terminal(id));
                Task::batch([show, self.attach_uterms(&sid), self.sync_detail(pc)])
            }
            UTermMsg::Opened(sid, Err(e), _) => {
                self.uterms_opening = self.uterms_opening.saturating_sub(1);
                self.on_uterm(pc, UTermMsg::Done(sid, Err(e)))
            }
            UTermMsg::Done(sid, Err(e)) => {
                let target = if sid.is_empty() {
                    self.selected.clone().unwrap_or_default()
                } else {
                    sid
                };
                if let Some(d) = self.detail_mut(&target) {
                    d.toast(crate::notices::Tone::Error, i18n::proto_error(&e));
                }
                Task::none()
            }
            UTermMsg::Done(_, Ok(())) => Task::none(),
            UTermMsg::Stop(id) => self.uterm_act(pc, 0, id),
            UTermMsg::Rerun(id) => self.uterm_act(pc, 1, id),
            UTermMsg::Remove(id) => self.uterm_act(pc, 2, id),
            UTermMsg::Attached(id, r) => {
                if r.is_err()
                    && let Some(t) = self.uterm_mut(&id)
                {
                    t.attached = false;
                }
                Task::none()
            }
            UTermMsg::Scope(global) => {
                self.new_global = global;
                self.ports.clear();
                self.load_ports()
            }
            UTermMsg::NewMenu(open) => {
                self.new_menu = open;
                if open {
                    // One menu of the detail header at a time.
                    self.open_items = false;
                }
                self.bookmark_edit = None;
                if open {
                    Task::batch([self.load_shells(), self.load_ports(), self.load_widgets()])
                } else {
                    Task::none()
                }
            }
        }
    }

    /// 중지 (0), 다시 실행 (1) or 목록에서 지우기 (2) of a user terminal.
    fn uterm_act(&mut self, pc: &mut Pc, what: u8, id: String) -> Task<Message> {
        let Some(sid) = session_of(&id).map(str::to_owned) else {
            return Task::none();
        };
        let Some(c) = self.online() else {
            return Task::none();
        };
        if what == 2 {
            // Gone at once; the server's list follows.
            let mut list = self.uterm_infos(&sid);
            list.retain(|t| t.id != id);
            self.set_uterms(pc, &sid, list);
            self.sync_web(pc);
        }
        Task::perform(
            async move {
                match what {
                    0 => c.uterm_stop(&id).await,
                    1 => c.uterm_rerun(&id).await,
                    _ => c.uterm_remove(&id).await,
                }
            },
            move |r| Message::UTerm(UTermMsg::Done(sid.clone(), r)),
        )
    }

    /// Output of a user terminal (`None`: not one), with the text it copied with OSC 52.
    pub(crate) fn uterm_chunk(&mut self, chunk: &TermChunk) -> Option<Option<String>> {
        let t = self.uterm_mut(&chunk.session)?;
        if chunk.reset {
            t.term.reset();
        }
        if !chunk.bytes.is_empty() {
            t.term.feed(chunk.offset, &chunk.bytes);
        }
        Some(t.term.take_clipboard())
    }

    /// A user terminal's state or title changed (`false`: not one).
    pub(crate) fn uterm_notify(&mut self, id: &str, state: Option<SessionState>, title: Option<String>) -> bool {
        let Some(t) = self.uterm_mut(id) else {
            return false;
        };
        if let Some(s) = state {
            t.info.state = s;
        }
        if let Some(x) = title.filter(|x| !x.is_empty()) {
            t.info.title = x;
        }
        true
    }

    /// The pane's header for a terminal: status, title, folder; 다시 실행 / 중지.
    pub(crate) fn uterm_identity<'a>(&'a self, live: &'a Live, id: &str) -> El<'a> {
        let Some(t) = self.find_uterm(live, id) else {
            return space().boxed();
        };
        let running = alive(t.info.state);
        let status = match t.info.state {
            SessionState::Running => tr::uterm_running(),
            SessionState::Exited(Some(0)) | SessionState::Stopped => tr::uterm_done(),
            SessionState::Exited(Some(c)) => tr::uterm_failed(&c.to_string()),
            _ => tr::uterm_done(),
        };
        let action = if running {
            button(text(tr::uterm_stop()).size(12).color(style::RED))
                .padding([3, 10])
                .style(style::secondary)
                .on_press(Message::UTerm(UTermMsg::Stop(t.info.id.clone())))
        } else {
            button(text(tr::uterm_rerun()).size(12))
                .padding([3, 10])
                .style(style::secondary)
                .on_press(Message::UTerm(UTermMsg::Rerun(t.info.id.clone())))
        };
        let mut head = row![
            text(t.info.title.clone())
                .size(13)
                .font(style::bold())
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End),
        ];
        if t.info.admin {
            head = head.push(
                row![
                    crate::icons::icon(Icon::Shield, 12.0, style::AMBER),
                    text(tr::uterm_admin()).size(11).color(style::AMBER),
                ]
                .spacing(3)
                .align_y(Alignment::Center)
                .boxed(),
            );
        }
        // The dot already says it runs; an ended terminal's word adds its exit code.
        if !running {
            head = head.push(text(status.clone()).size(11).color(style::DIM).boxed());
        }
        row![
            tip(dot(t.info.state), status),
            column![
                head.spacing(8)
                    .align_y(Alignment::Center),
                text(t.info.cwd.clone())
                    .size(11)
                    .color(style::DIM)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::Start),
            ]
            .spacing(1)
            .width(Fill),
            action,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .boxed()
    }

    /// The pane's body for a terminal.
    pub(crate) fn uterm_body<'a>(&'a self, pc: &'a Pc, live: &'a Live, id: &str) -> El<'a> {
        let Some(t) = self.find_uterm(live, id) else {
            return space().boxed();
        };
        let (a, b) = (t.info.id.clone(), t.info.id.clone());
        let mut view = TerminalView::new(&t.term, &pc.term_config).on_event(Message::TermView);
        if self.connected() {
            view = view
                .on_input(move |bytes| Message::TermInput(a.clone(), bytes))
                .on_resize(move |c, r| Message::TermResize(b.clone(), c, r));
        }
        container(view)
            .width(Fill)
            .height(Fill)
            .style(style::bg(style::BG))
            .boxed()
    }

    /// Desk's "+ 새로 열기" (`NewTerminalMenu`): 이 세션 | 공용 on top, a terminal (in one of
    /// the session's repos or its folder; 공용: the home folder), then the web: 즐겨찾기 (open,
    /// rename, delete) and an address field. `wide`: with its label. `menu`: this copy shows
    /// the menu (the unpinned rail draws its list twice while it is opened: only one may).
    /// `header`: the "+" joined to 열린 항목 in the detail header (`detail_view.rs`), its menu
    /// below it and right-aligned, opening towards the body (the rail's opens to its right).
    pub(crate) fn new_item_button<'a>(
        &'a self,
        pc: &'a Pc,
        live: &'a Live,
        wide: bool,
        menu: bool,
        header: bool,
    ) -> El<'a> {
        use crate::browser::{BOOKMARK_EDIT_ID, BrowserMsg};
        let sid = live.info.id.as_str();
        let global = self.new_global;
        let label: El<'a> = if wide {
            row![text("+").size(14), text(tr::new_item()).size(12)]
                .spacing(6)
                .align_y(Alignment::Center)
                .boxed()
        } else {
            container(text("+").size(15)).center_x(Fill).boxed()
        };
        let trigger = if header {
            // `end_popover`: while open, a press on the button closes the menu through its
            // `on_close`, so the button itself only opens it.
            button(container(text("+").size(14)).center_y(Fill).boxed())
                .padding([0, 8])
                .height(style::BAR_BUTTON_H)
                .style(style::split_end(style::bar_choice(self.new_menu)))
                .on_press_maybe((!self.new_menu).then_some(Message::UTerm(UTermMsg::NewMenu(true))))
        } else {
            button(label)
                .padding([5, 8])
                .width(Fill)
                .style(style::ghost_choice(self.new_menu))
                .on_press(Message::UTerm(UTermMsg::NewMenu(!self.new_menu)))
        };
        let popup = (self.new_menu && menu).then(|| {
            let row_btn = |content: El<'a>, msg: Message| -> El<'a> {
                button(content)
                    .padding([5, 10])
                    .width(Fill)
                    .style(style::row(false))
                    .on_press(msg)
                    .boxed()
            };
            let label = |s: String| -> El<'a> {
                container(text(s).size(11).color(style::DIM))
                    .padding([6, 10])
                    .boxed()
            };
            let scope = |on: bool, s: String| {
                button(container(text(s).size(12)).center_x(Fill))
                    .padding([4, 8])
                    .width(Fill)
                    .style(style::choice(global == on))
                    .on_press(Message::UTerm(UTermMsg::Scope(on)))
            };
            let mut col = Column::<El<'a>>::new().spacing(1);
            col = col.push(
                row![
                    scope(false, tr::new_scope_session()),
                    scope(true, tr::new_scope_global())
                ]
                .spacing(4)
                .boxed(),
            );
            col = col.push(
                container(
                    text(if global {
                        tr::new_scope_global_hint()
                    } else {
                        tr::new_scope_session_hint()
                    })
                    .size(11)
                    .color(style::FAINT),
                )
                .padding([4, 4])
                .boxed(),
            );
            // Terminal: the shells (click opens one, ☆ makes it the default), then the
            // folder it starts in.
            col = col.push(label(tr::uterm_new_title()));
            let default = self
                .ui
                .default_shell
                .clone()
                .or_else(|| self.shells.as_ref().and_then(|s| s.first()).map(|s| s.id.clone()));
            match &self.shells {
                Some(list) => {
                    for s in list {
                        let is_default = default.as_deref() == Some(s.id.as_str());
                        // The path tooltip sits on the name only, so it never stacks on the
                        // shield's or the star's own tooltip.
                        let open = row_btn(
                            tip(
                                row![
                                    crate::icons::icon(Icon::Terminal2, 14.0, style::DIM),
                                    text(s.name.clone()).size(13),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center)
                                .boxed(),
                                s.path.clone(),
                            ),
                            Message::UTerm(UTermMsg::Open(sid.to_owned(), Some(s.id.clone()), false)),
                        );
                        // 관리자: a shield over the row's right end while it is hovered (ready:
                        // opens it elevated; needs setup: greyed, the tooltip says how).
                        let open = match s.admin {
                            Elevation::Unsupported => open,
                            e => {
                                let ready = e == Elevation::Available;
                                let shield = tip(
                                    button(crate::icons::icon(
                                        Icon::Shield,
                                        14.0,
                                        if ready { style::AMBER } else { style::FAINT },
                                    ))
                                    .padding([3, 6])
                                    .style(style::icon)
                                    .on_press_maybe(ready.then(|| {
                                        Message::UTerm(UTermMsg::Open(sid.to_owned(), Some(s.id.clone()), true))
                                    }))
                                    .boxed(),
                                    if ready { tr::uterm_open_admin() } else { tr::uterm_admin_setup() },
                                );
                                hover(
                                    open,
                                    container(shield)
                                        .width(Fill)
                                        .height(Fill)
                                        .align_x(Alignment::End)
                                        .align_y(Alignment::Center),
                                )
                                .boxed()
                            }
                        };
                        let star = tip(
                            button(crate::icons::icon(
                                if is_default { Icon::StarFilled } else { Icon::Star },
                                14.0,
                                if is_default { style::YELLOW } else { style::FAINT },
                            ))
                            .padding([3, 6])
                            .style(style::icon)
                            .on_press(Message::UTerm(UTermMsg::SetDefaultShell(s.id.clone())))
                            .boxed(),
                            if is_default {
                                tr::uterm_default_shell()
                            } else {
                                tr::uterm_make_default()
                            },
                        );
                        col = col.push(row![open, star].align_y(Alignment::Center).boxed());
                    }
                }
                None => {
                    col = col.push(row_btn(
                        text(tr::uterm_new_title()).size(13).boxed(),
                        Message::UTerm(UTermMsg::Open(sid.to_owned(), None, false)),
                    ));
                }
            }
            let (options, picked): (Vec<DirChoice>, DirChoice) = if global {
                let mut o = vec![DirChoice::Home];
                o.extend(self.ui.recent_term_dirs.iter().cloned().map(DirChoice::Path));
                if let Some(p) = &self.new_dir_global
                    && !self.ui.recent_term_dirs.contains(p)
                {
                    o.push(DirChoice::Path(p.clone()));
                }
                o.push(DirChoice::Pick);
                let picked = match &self.new_dir_global {
                    Some(p) => DirChoice::Path(p.clone()),
                    None => DirChoice::Home,
                };
                (o, picked)
            } else {
                let mut o: Vec<DirChoice> = live
                    .info
                    .repos
                    .iter()
                    .map(|r| DirChoice::Repo(r.repo.clone(), r.name.clone()))
                    .collect();
                o.push(DirChoice::SessionFolder);
                let chosen = match &self.new_dir_repo {
                    Some(r) => r.clone(),
                    None => Some(live.detail.repo.clone()).filter(|r| !r.is_empty()),
                };
                let picked = chosen
                    .and_then(|id| o.iter().find(|c| matches!(c, DirChoice::Repo(x, _) if *x == id)).cloned())
                    .unwrap_or(DirChoice::SessionFolder);
                (o, picked)
            };
            col = col.push(
                container(
                    row![
                        text(tr::uterm_start_in()).size(11).color(style::DIM),
                        iced::widget::pick_list(Some(picked), options, |c: &DirChoice| c.to_string())
                            .on_select(|c| Message::UTerm(UTermMsg::Dir(c)))
                            .text_size(12)
                            .padding([3, 8])
                            .width(Fill),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([2, 10])
                .boxed(),
            );
            // 실행 중인 서버 (ports listening in this session's / the 공용 terminals).
            if !self.ports.is_empty() {
                col = col.push(label(tr::new_running_servers(i18n::count(self.ports.len()))));
                // The ports listen on the server's machine: `localhost` is this PC's only with a
                // local server, or the server's in a remote server's tabs once its browser
                // proxy runs (`remote_browser.rs`); else they are listed (not opened) with a hint.
                let local = self.target.local || self.remote_ready();
                if !local {
                    col = col.push(
                        container(text(tr::new_running_servers_remote(&self.server_name)).size(11).color(style::FAINT))
                            .padding([0, 10])
                            .boxed(),
                    );
                }
                for p in &self.ports {
                    let content = row![
                        text("●").size(9).color(if local { style::GREEN } else { style::FAINT }),
                        text(format!("localhost:{}", p.port)).size(13).width(Fill),
                        text(p.process.clone()).size(11).color(style::FAINT),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .boxed();
                    col = col.push(if local {
                        let url = format!("http://localhost:{}", p.port);
                        row_btn(content, Message::Browser(BrowserMsg::Open { global, url }))
                    } else {
                        container(content).padding([5, 10]).width(Fill).boxed()
                    });
                }
            }
            // Web: 즐겨찾기, then the address.
            col = col.push(label(tr::new_web()));
            for b in &pc.prefs.bookmarks {
                let editing = self
                    .bookmark_edit
                    .as_ref()
                    .filter(|(u, _)| *u == b.url)
                    .map(|(_, t)| t.as_str());
                let r: El<'a> = match editing {
                    Some(t) => container(
                        text_input(&b.title, t)
                            .id(BOOKMARK_EDIT_ID)
                            .on_input(|v| Message::Browser(BrowserMsg::BookmarkEditInput(v)))
                            .on_submit(Message::Browser(BrowserMsg::BookmarkEditDone))
                            .size(12)
                            .padding([4, 8])
                            .style(style::input),
                    )
                    .padding([2, 6])
                    .boxed(),
                    None => {
                        let open = row_btn(
                            row![
                                crate::icons::icon(Icon::StarFilled, 14.0, style::YELLOW),
                                text(b.title.clone())
                                    .size(13)
                                    .wrapping(text::Wrapping::None)
                                    .ellipsis(text::Ellipsis::End),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .boxed(),
                            Message::Browser(BrowserMsg::Open {
                                global,
                                url: b.url.clone(),
                            }),
                        );
                        let small = |glyph: Icon, tip_text: String, msg: Message| {
                            tip(
                                button(crate::icons::icon(glyph, 13.0, style::DIM))
                                    .padding([3, 6])
                                    .style(style::icon)
                                    .on_press(msg)
                                    .boxed(),
                                tip_text,
                            )
                        };
                        tip(
                            row![
                                open,
                                small(
                                    Icon::Pencil,
                                    tr::bookmark_rename(),
                                    Message::Browser(BrowserMsg::BookmarkEdit(b.url.clone()))
                                ),
                                small(
                                    Icon::X,
                                    tr::bookmark_remove(),
                                    Message::Browser(BrowserMsg::BookmarkRemove(b.url.clone()))
                                ),
                            ]
                            .align_y(Alignment::Center)
                            .boxed(),
                            b.url.clone(),
                        )
                    }
                };
                col = col.push(r);
            }
            let go = tip(
                button(container(crate::icons::icon(Icon::ArrowRight, 14.0, style::TEXT)).center_y(16))
                    .padding([4, 8])
                    .style(style::secondary)
                    .on_press(Message::Browser(BrowserMsg::AddressSubmit))
                    .boxed(),
                tr::new_web_open(),
            );
            col = col.push(
                container(
                    row![
                        text_input(tr::new_web_placeholder(), &self.new_address)
                            .on_input(|v| Message::Browser(BrowserMsg::Address(v)))
                            .on_submit(Message::Browser(BrowserMsg::AddressSubmit))
                            .size(12)
                            .padding([5, 8])
                            .style(style::input)
                            .width(Fill),
                        go,
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([4, 6])
                .boxed(),
            );
            // Widgets (`widgets_ui.rs`): 공용 lists the global ones (their one 공용 tab),
            // 이 세션 the session / family ones.
            for r in self.widget_menu_rows(sid, global) {
                col = col.push(r);
            }
            container(col)
                .padding(6)
                .width(290)
                .style(style::modal_card)
        });
        let close = Message::UTerm(UTermMsg::NewMenu(false));
        let anchored = if header {
            crate::side_popover::end_popover(trigger, popup, 4.0, close)
        } else {
            crate::side_popover::side_popover(trigger, popup, 4.0, close)
        };
        tip(anchored, tr::new_item_tip())
    }
}

/// The Terminal group's colour on the icon rail.
pub const GROUP_COLOR: Color = style::CYAN;

/// 공용 start folders remembered (Desk's recent folders).
const RECENT_DIRS: usize = 5;

/// A choice of the folder picker of "+ 새로 열기".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirChoice {
    /// A repo of the session (id, name).
    Repo(String, String),
    SessionFolder,
    Home,
    Path(String),
    /// 폴더 선택…
    Pick,
}

impl std::fmt::Display for DirChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DirChoice::Repo(_, name) => f.write_str(name),
            DirChoice::SessionFolder => f.write_str(&tr::uterm_in_session()),
            DirChoice::Home => f.write_str(&tr::uterm_in_home()),
            DirChoice::Path(p) => f.write_str(p),
            DirChoice::Pick => f.write_str(&tr::uterm_pick_folder()),
        }
    }
}

impl ServerApp {
    fn load_shells(&self) -> Task<Message> {
        if self.shells.is_some() {
            return Task::none();
        }
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(async move { c.uterm_shells().await }, |r| {
            Message::UTerm(UTermMsg::Shells(r))
        })
    }

    /// Whose servers the menu lists: the selected session's, or `""` for 공용.
    fn ports_scope(&self) -> String {
        if self.new_global {
            String::new()
        } else {
            self.selected.clone().unwrap_or_default()
        }
    }

    pub(crate) fn load_ports(&self) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let scope = self.ports_scope();
        Task::perform(
            {
                let scope = scope.clone();
                async move { c.uterm_ports(&scope).await }
            },
            move |r| Message::UTerm(UTermMsg::Ports(scope.clone(), r)),
        )
    }
}
