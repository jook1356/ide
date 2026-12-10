//! Notification centre UI (Hermes Desk's `NoticeCenter.tsx`): the rail's bell with the unread
//! count, the list it opens, and the toasts. The store is `notices.rs`; docs/notifications.md.

use crate::pc::Pc;
use std::time::{Instant, UNIX_EPOCH};

use iced::widget::{Column, button, column, container, mouse_area, opaque, row, space, stack, text, tooltip};
use meninx_views::scroll;
use iced::{Alignment, Border, Color, Element, Fill, Theme, Widget as _};

use crate::app::{ServerApp, Message};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::notices::{ActionStyle, Notice, NoticeKey, Notices, TaskState, Text, Tone};
use crate::style;

type El<'a> = Element<'a, Message>;

/// The app's notice store.
pub type AppNotices = Notices<Message>;
pub type AppNotice = Notice<Message>;

const PANEL_W: f32 = 360.0;
const PANEL_H: f32 = 520.0;
/// Space between the bell's right edge and the list.
const PANEL_GAP: f32 = 12.0;
/// The list never comes closer than this to the top of the window.
const PANEL_TOP: f32 = 8.0;
/// The bell: its size and its distance from the bottom of the rail (the rail's padding).
const BELL: f32 = 44.0;
const BELL_BOTTOM: f32 = 12.0;
const TOAST_W: f32 = 340.0;
/// Most toasts on screen at once (the newest).
const MAX_TOASTS: usize = 3;

#[derive(Debug, Clone)]
pub enum NoticeMsg {
    /// The bell: open / close the list.
    Toggle,
    Close,
    /// A notice (or its toast) was clicked.
    Open(u64),
    /// Button `.1` of notice `.0`.
    Action(u64, usize),
    /// The session chip of notice `.0`: show its server and session.
    GoSession(u64),
    Read(u64),
    ReadAll,
    Dismiss(u64),
    ClearFinished,
    /// × of a toast.
    HideToast(u64),
}

pub fn tone_color(t: Tone) -> Color {
    match t {
        Tone::Info => style::ACCENT_TEXT,
        Tone::Success => style::GREEN,
        Tone::Warning => style::ORANGE,
        Tone::Error => style::RED,
    }
}

fn tone_icon(t: Tone) -> Icon {
    match t {
        Tone::Info => Icon::InfoCircle,
        Tone::Success => Icon::CircleCheck,
        Tone::Warning => Icon::AlertTriangle,
        Tone::Error => Icon::CircleX,
    }
}

fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

/// A page that did not load (CEF `LoadError`), unless it was only cancelled (a redirect or a
/// new navigation: `ERR_ABORTED`). Not a toast: the page shows its own error.
pub fn load_error_notice(url: &str, error: &str) -> Option<AppNotice> {
    if error.contains("ABORTED") || error.trim() == "-3" {
        return None;
    }
    Some(Notice::warning(Text::tr(tr::notice_load_failed)).body(format!("{url}\n{error}")))
}

/// Local `HH:MM` of a notice.
fn clock(n: &AppNotice) -> String {
    let secs = n.at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(secs) else {
        return String::new();
    };
    let t = time::UtcOffset::current_local_offset().map_or(t, |o| t.to_offset(o));
    format!("{:02}:{:02}", t.hour(), t.minute())
}

fn item_style(tone: Tone, unread: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let edge = match tone {
            Tone::Error | Tone::Warning => alpha(tone_color(tone), 0.45),
            _ => style::BORDER,
        };
        // Unread: lighter ground and an accent edge; read: plain and dimmer text (Desk).
        let edge = if unread && edge == style::BORDER { alpha(style::ACCENT, 0.55) } else { edge };
        container::Style {
            background: Some(if unread { style::HEADER } else { style::PANEL }.into()),
            text_color: Some(if unread { style::TEXT } else { style::DIM }),
            border: Border {
                color: edge,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

fn action_btn(st: ActionStyle) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        let fg = match st {
            ActionStyle::Primary | ActionStyle::Normal => style::ACCENT_TEXT,
            ActionStyle::Danger => style::RED,
        };
        let bg = match (st, s) {
            (_, button::Status::Hovered | button::Status::Pressed) => Some(style::HOVER),
            (ActionStyle::Primary, _) => Some(style::accent_alpha(0.16)),
            _ => None,
        };
        button::Style {
            background: bg.map(Into::into),
            text_color: if s == button::Status::Disabled { style::FAINT } else { fg },
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn nm(m: NoticeMsg) -> Message {
    Message::Notice(m)
}

impl ServerApp {
    /// Adds a notice about this server to the app's notification centre (a toast too when it
    /// has `.toast()`). Returns its id.
    pub fn notify(&self, pc: &mut Pc, n: AppNotice) -> u64 {
        crate::script::log(&format!("notice {:?}: {}", n.tone, n.title.get()));
        pc.notices.push(n.server(self.server_id.clone()))
    }

    /// Moves the toasts of the detail panes (`Detail::toast`) into the centre: successes and
    /// plain information are history only (read), warnings and errors count as unread.
    pub(crate) fn take_detail_toasts(&mut self, pc: &mut Pc) {
        let mut out = Vec::new();
        for l in &mut self.sessions {
            for (tone, text) in l.detail.toasts.drain(..) {
                out.push((l.info.id.clone(), tone, text));
            }
        }
        for (sid, tone, text) in out {
            let mut n = Notice::new(tone, text).session(sid).toast();
            if matches!(tone, Tone::Success | Tone::Info) {
                n = n.quiet();
            }
            self.notify(pc, n);
        }
    }

    /// Notices that follow this server's state: each session's PR job and PR status error
    /// (footer.rs). A notice changes only when what it shows changes.
    pub(crate) fn sync_state_notices(&mut self, pc: &mut Pc) {
        use crate::footer::{FooterMsg, JobAction};
        let mut want: Vec<(NoticeKey, String, Option<AppNotice>)> = Vec::new();
        for l in &self.sessions {
            let sid = l.info.id.as_str();
            for (repo, f) in &l.detail.footer.repos {
                let key = NoticeKey::PrJob {
                    session: sid.to_owned(),
                    repo: repo.clone(),
                };
                if let Some(j) = &f.job {
                    let running = j.running();
                    // The file the agent writes the PR text to (the footer has no card of its own).
                    let pr_file = j
                        .pr_file
                        .as_deref()
                        .filter(|_| {
                            matches!(j.stage, crate::footer::JobStage::Writing)
                                && j.commit_text.is_none()
                                && !j.reuse
                        });
                    let body = match pr_file {
                        Some(p) if j.message.is_empty() => tr::foot_job_file(p),
                        Some(p) => format!("{}\n{}", j.message, tr::foot_job_file(p)),
                        None => j.message.clone(),
                    };
                    let sig = format!("{:?}|{}|{}|{:?}|{running}", j.tone, j.title, body, j.actions);
                    let title_changed = self
                        .notice_sigs
                        .get(&key)
                        .is_none_or(|old| !old.starts_with(&format!("{:?}|{}|", j.tone, j.title)));
                    let mut n = Notice::new(j.tone, j.title.clone())
                        .session(sid)
                        .repo(repo.clone())
                        .key(key.clone())
                        .open(Message::GoSession(sid.to_owned()))
                        .task(match (running, j.tone) {
                            (true, _) => TaskState::Running,
                            (false, Tone::Error) => TaskState::Failed,
                            (false, _) => TaskState::Done,
                        });
                    if !body.is_empty() {
                        n = n.body(body);
                    }
                    for a in &j.actions {
                        let (label, st): (fn() -> String, ActionStyle) = match a {
                            JobAction::Retry => (tr::foot_job_retry, ActionStyle::Primary),
                            JobAction::Cancel => (tr::cancel, ActionStyle::Danger),
                            JobAction::CreateNow => (tr::foot_job_create_now, ActionStyle::Primary),
                            JobAction::Recheck => (tr::foot_recheck_strip_action, ActionStyle::Primary),
                            JobAction::Open(_) => (tr::foot_job_open, ActionStyle::Normal),
                        };
                        n = n.action(
                            Text::tr(label),
                            Message::Footer(sid.to_owned(), FooterMsg::JobAction(repo.clone(), a.clone())),
                            st,
                        );
                    }
                    // Progress is quiet; a result or a question for the user is not, and pops up
                    // when its title changes.
                    let needs_user = !running || j.tone != Tone::Info;
                    if !needs_user {
                        n = n.quiet();
                    } else if title_changed {
                        n = n.toast();
                    }
                    want.push((key, sig, Some(n)));
                } else if self.notice_sigs.contains_key(&key) {
                    // The job is gone (e.g. the session's footer was reset): the notice stays in
                    // the list.
                    want.push((key, String::new(), None));
                }
                let key = NoticeKey::PrInfo {
                    session: sid.to_owned(),
                    repo: repo.clone(),
                };
                match &f.pr_error {
                    Some(e) => {
                        let n = Notice::warning(Text::tr(tr::notice_pr_status_failed))
                            .body(e.clone())
                            .session(sid)
                            .repo(repo.clone())
                            .key(key.clone())
                            .quiet();
                        want.push((key, e.clone(), Some(n)));
                    }
                    None if self.notice_sigs.contains_key(&key) => {
                        want.push((key, String::new(), None));
                    }
                    None => {}
                }
            }
        }
        for (key, sig, n) in want {
            match n {
                Some(n) => {
                    if self.notice_sigs.get(&key) == Some(&sig) {
                        continue;
                    }
                    self.notice_sigs.insert(key, sig);
                    self.notify(pc, n);
                }
                None => {
                    self.notice_sigs.remove(&key);
                    if matches!(key, NoticeKey::PrInfo { .. }) {
                        pc.notices.remove_key(Some(&self.server_id), &key);
                    }
                }
            }
        }
    }

    /// The user looks at session `sid` (selected on the work page of the focused window).
    fn seeing(&self, pc: &Pc, sid: &str) -> bool {
        pc.win.active && self.on_work_page(pc) && self.selected.as_deref() == Some(sid)
    }

    /// Flashes the app's taskbar button while the window is not focused (an agent notice).
    fn attention(&self, pc: &Pc) -> iced::Task<Message> {
        match pc.win.id {
            Some(id) if !pc.win.active => iced::window::request_user_attention(
                id,
                Some(iced::window::UserAttention::Informational),
            ),
            _ => iced::Task::none(),
        }
    }

    fn attention_notice(&mut self, pc: &mut Pc, sid: &str, n: AppNotice) -> iced::Task<Message> {
        self.notify(pc, 
            n.session(sid)
                .key(NoticeKey::Attention {
                    session: sid.to_owned(),
                })
                .open(Message::GoSession(sid.to_owned()))
                .toast(),
        );
        self.attention(pc)
    }

    /// The agent of `sid` went from `was` to `now` (Desk `onAttention`): it waits for the user
    /// or finished its answer while the user looks elsewhere.
    pub(crate) fn activity_notice(
        &mut self,
        pc: &mut Pc,
        sid: &str,
        was: meninx_client::AgentActivity,
        now: meninx_client::AgentActivity,
    ) -> iced::Task<Message> {
        use meninx_client::AgentActivity as A;
        if self.seeing(pc, sid) || was == now {
            return iced::Task::none();
        }
        match (was, now) {
            (_, A::NeedsInput) => self.attention_notice(pc, sid, Notice::warning(Text::tr(tr::notice_needs_input))),
            (A::Working, A::Idle) => self.attention_notice(pc, sid, Notice::success(Text::tr(tr::notice_answered))),
            _ => iced::Task::none(),
        }
    }

    /// The process of `sid` exited by itself: a failure (non-zero code) is announced like an
    /// agent notice, a clean exit is history only.
    pub(crate) fn exit_notice(&mut self, pc: &mut Pc, sid: &str, code: Option<u32>) -> iced::Task<Message> {
        match code {
            Some(c) if c != 0 => {
                let c = c.to_string();
                self.attention_notice(pc, sid, Notice::error(Text::tr(move || tr::process_exited_code(&c))))
            }
            _ => {
                self.notify(pc, 
                    Notice::info(Text::tr(tr::process_exited))
                        .session(sid)
                        .open(Message::GoSession(sid.to_owned()))
                        .quiet(),
                );
                iced::Task::none()
            }
        }
    }

    /// The terminal of `sid` rang its bell (BEL) while the user looks elsewhere.
    pub(crate) fn bell_notice(&mut self, pc: &mut Pc, sid: &str) -> iced::Task<Message> {
        if self.live(sid).is_none() || self.seeing(pc, sid) {
            return iced::Task::none();
        }
        self.notify(pc, 
            Notice::info(Text::tr(tr::notice_bell_rang))
                .session(sid)
                .key(NoticeKey::Bell {
                    session: sid.to_owned(),
                })
                .open(Message::GoSession(sid.to_owned())),
        );
        self.attention(pc)
    }

    /// Connection to the server lost / back (keyed: one notice follows it).
    pub(crate) fn conn_notice(&mut self, pc: &mut Pc) {
        use crate::app::Conn;
        let shown = pc.notices.find_key(Some(&self.server_id), &NoticeKey::Conn).map(|n| n.tone);
        let n = match &self.conn {
            Conn::Connected(_) => {
                // Only after a lost connection was reported.
                if !matches!(shown, Some(Tone::Warning | Tone::Error)) {
                    return;
                }
                Notice::success(Text::tr(tr::notice_conn_back)).quiet().toast()
            }
            Conn::Reconnecting => Notice::warning(Text::tr(tr::conn_reconnecting)).toast(),
            Conn::Disconnected(d) => {
                let d = d.clone();
                let n = Notice::error(Text::tr(move || tr::conn_disconnected(&d)));
                if self.server_outdated {
                    n.action(
                        Text::tr(tr::old_server_confirm),
                        Message::OldServer(crate::old_server::OldServerMsg::Ask(self.server_id.clone())),
                        ActionStyle::Primary,
                    )
                } else {
                    n.action(Text::tr(tr::conn_retry), Message::Retry, ActionStyle::Primary)
                }
                .toast()
            }
            // Stopped by the user: the page says so (no toast).
            Conn::Connecting | Conn::Stopped => return,
        };
        self.notify(pc, n.key(NoticeKey::Conn));
    }

    /// Text of the newest toast about `sid` still up (test script).
    pub(crate) fn toast_text(&self, pc: &Pc, sid: &str) -> Option<String> {
        let now = Instant::now();
        pc.notices
            .toasts(now)
            .filter(|n| n.server.as_deref() == Some(self.server_id.as_str()) && n.session.as_deref() == Some(sid))
            .last()
            .map(|n| n.title.get())
    }

    pub(crate) fn session_name(&self, sid: &str) -> Option<String> {
        self.live(sid).map(|l| {
            let t = l.info.title.trim();
            if t.is_empty() { sid.to_owned() } else { t.to_owned() }
        })
    }


    /// Shows the work page with `sid` selected.
    pub(crate) fn go_session(&mut self, pc: &mut Pc, sid: String) -> iced::Task<Message> {
        if self.live(&sid).is_none() {
            return iced::Task::none();
        }
        let page = if pc.prefs.page == crate::ui_state::Page::Work {
            iced::Task::none()
        } else {
            self.update(pc, Message::Page(crate::ui_state::Page::Work))
        };
        page.chain(self.update(pc, Message::Select(sid)))
    }

    /// The user looks at `sid`: its attention notices are read.
    pub(crate) fn notices_seen(&mut self, pc: &mut Pc, sid: &str) {
        pc.notices.mark_key_read(Some(&self.server_id), &NoticeKey::Attention {
            session: sid.to_owned(),
        });
        pc.notices.mark_key_read(Some(&self.server_id), &NoticeKey::Bell {
            session: sid.to_owned(),
        });
    }
}

impl Pc {
    /// The bell at the bottom of the navigation rail.
    pub(crate) fn notice_bell(&self) -> El<'_> {
        let unread = self.notices.unread();
        let running = self.notices.running();
        let open = self.notice_open;
        let color = if open { style::RAIL_ACTIVE_ICON } else { style::RAIL_ICON };
        let mut layers: Vec<El<'_>> = vec![container(icons::icon(Icon::Bell, 22.0, color)).center(44).boxed()];
        if unread > 0 {
            let label = if unread > 9 { "9+".to_owned() } else { unread.to_string() };
            layers.push(
                container(
                    container(text(label).size(10).color(Color::WHITE).font(style::bold()))
                        .padding([0, 4])
                        .style(|_: &Theme| container::Style {
                            background: Some(style::RED.into()),
                            border: Border {
                                radius: 8.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                )
                .width(44)
                .height(44)
                .align_x(Alignment::End)
                .padding(iced::Padding {
                    top: 5.0,
                    right: 4.0,
                    ..iced::Padding::ZERO
                })
                .boxed(),
            );
        }
        if running > 0 {
            // Running work (a session being deleted, a PR job, ...): a turning loader in the
            // bell's lower corner, beside an unread badge.
            layers.push(
                container(icons::spinner(12.0, style::ACCENT))
                    .width(44)
                    .height(44)
                    .align_x(Alignment::End)
                    .align_y(Alignment::End)
                    .padding(iced::Padding {
                        bottom: 4.0,
                        right: 4.0,
                        ..iced::Padding::ZERO
                    })
                    .boxed(),
            );
        }
        let b = button(stack(layers).width(44).height(44))
            .width(44)
            .height(44)
            .padding(0)
            .style(style::rail_link(open))
            .on_press(nm(NoticeMsg::Toggle));
        let label = if running > 0 {
            tr::notice_bell_running(crate::i18n::count(running))
        } else {
            tr::notice_bell()
        };
        if open {
            // The list itself is `notice_layer`, a layer over the window.
            b.boxed()
        } else {
            tooltip(
                b,
                meninx_web::no_input(container(text(label).size(14)).padding([5, 10]).style(style::rail_tip)),
            )
            .position(tooltip::Position::Right)
            .gap(8)
            .boxed()
        }
    }

    /// The open notice list, a layer over the main window (under the title bar): right of the
    /// bell, its bottom level with the bell's bottom, growing upwards (at most `PANEL_H`, and
    /// `PANEL_TOP` below the top). A popover centred on the bell (iced's `Position::Right`)
    /// hung below the window and was pushed up against its bottom edge, over the footer.
    /// A click outside closes it.
    pub(crate) fn notice_layer<'a>(&'a self, names: &dyn Fn(&AppNotice) -> Option<String>) -> El<'a> {
        if !self.notice_open {
            return space().boxed();
        }
        // The bell is centred in the rail (`RAIL_W` less its 1 px border).
        let left = (crate::app::RAIL_W - 1.0 + BELL) / 2.0 + PANEL_GAP;
        let backdrop = mouse_area(space().width(Fill).height(Fill))
            .on_press(nm(NoticeMsg::Close))
            .on_right_press(nm(NoticeMsg::Close));
        let panel = container(opaque(self.notice_panel(names)))
            .width(Fill)
            .height(Fill)
            .align_y(Alignment::End)
            .padding(iced::Padding {
                top: PANEL_TOP,
                left,
                bottom: crate::self_update::FOOTER_H + BELL_BOTTOM,
                right: 0.0,
            });
        // Only the card (`opaque`) takes clicks; around it they reach the backdrop.
        stack![backdrop, panel].width(Fill).height(Fill).boxed()
    }

    fn notice_panel<'a>(&'a self, names: &dyn Fn(&AppNotice) -> Option<String>) -> El<'a> {
        let running = self.notices.running();
        let unread = self.notices.unread();
        let head_btn = |i: Icon, tip: String, msg: Option<Message>| -> El<'a> {
            tooltip(
                button(container(icons::icon(i, 16.0, if msg.is_some() { style::DIM } else { style::FAINT })).center(26))
                    .width(26)
                    .height(26)
                    .padding(0)
                    .style(style::icon)
                    .on_press_maybe(msg),
                meninx_web::no_input(container(text(tip).size(12)).padding([4, 8]).style(style::rail_tip)),
            )
            .position(tooltip::Position::Bottom)
            .boxed()
        };
        let mut head = row![text(tr::notice_title()).size(14).font(style::bold())]
            .spacing(6)
            .align_y(Alignment::Center);
        if running > 0 {
            head = head.push(
                container(text(tr::notice_running(crate::i18n::count(running))).size(11).color(style::ACCENT_TEXT))
                    .padding([1, 6])
                    .style(|_: &Theme| container::Style {
                        background: Some(style::accent_alpha(0.16).into()),
                        border: Border {
                            radius: 8.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                    .boxed(),
            );
        }
        head = head
            .push(space().width(Fill).boxed())
            .push(head_btn(Icon::Checks, tr::notice_read_all(), (unread > 0).then(|| nm(NoticeMsg::ReadAll))))
            .push(head_btn(
                Icon::Trash,
                tr::notice_clear(),
                self.notices.iter().any(|n| !n.running()).then(|| nm(NoticeMsg::ClearFinished)),
            ))
            .push(head_btn(Icon::X, tr::close(), Some(nm(NoticeMsg::Close))));
        let head = container(head).padding([8, 12]).height(42);
        let body: El<'a> = if self.notices.is_empty() {
            container(text(tr::notice_empty()).size(12).color(style::DIM))
                .center(Fill)
                .boxed()
        } else {
            let mut list = Column::new().spacing(6).padding(8);
            for n in self.notices.iter() {
                list = list.push(self.notice_item(n, names));
            }
            scroll(list).height(Fill).boxed()
        };
        container(column![
            head,
            container(space()).height(1).width(Fill).style(style::bg(style::BORDER)),
            body
        ])
        .width(PANEL_W)
        .height(iced::Length::Fill.max(PANEL_H))
        .style(style::modal_card)
        .boxed()
    }

    fn notice_item<'a>(&'a self, n: &'a AppNotice, names: &dyn Fn(&AppNotice) -> Option<String>) -> El<'a> {
        let c = tone_color(n.tone);
        let icon: El<'_> = if n.task == Some(TaskState::Running) {
            icons::spinner(16.0, style::ACCENT_TEXT)
        } else {
            icons::icon(tone_icon(n.tone), 16.0, c)
        };
        let unread = !n.read || n.running();
        let mut top = row![
            text(n.title.get()).size(12).font(style::bold()).width(Fill),
            text(clock(n)).size(10).color(style::FAINT),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if !n.read {
            top = top.push(
                button(icons::icon(Icon::Check, 12.0, style::DIM))
                    .padding(2)
                    .style(style::icon)
                    .on_press(nm(NoticeMsg::Read(n.id)))
                    .boxed(),
            );
        }
        if !n.running() {
            top = top.push(
                button(icons::icon(Icon::X, 12.0, style::DIM))
                    .padding(2)
                    .style(style::icon)
                    .on_press(nm(NoticeMsg::Dismiss(n.id)))
                    .boxed(),
            );
        }
        let mut col = column![top].spacing(4);
        // With several servers: which one it is about.
        if self.servers.len() > 1
            && let Some(id) = &n.server
            && let Some(b) = self.servers.iter().find(|b| &b.id == id)
        {
            col = col.push(text(b.name.clone()).size(10).color(style::FAINT).boxed());
        }
        if n.session.is_some()
            && let Some(name) = names(n)
        {
            let mut chip = row![icons::icon(Icon::Messages, 12.0, style::DIM), text(name).size(11)]
                .spacing(4)
                .align_y(Alignment::Center);
            if let Some(repo) = &n.repo {
                chip = chip.push(text(repo.as_str()).size(11).color(style::FAINT).boxed());
            }
            col = col.push(
                button(chip)
                    .padding([1, 6])
                    .style(style::divider)
                    .on_press(nm(NoticeMsg::GoSession(n.id)))
                    .boxed(),
            );
        }
        if let Some(b) = &n.body {
            let b = b.get();
            if !b.is_empty() {
                col = col.push(text(b).size(11).color(style::DIM).boxed());
            }
        }
        if !n.actions.is_empty() {
            let mut acts = row![].spacing(4);
            for (i, a) in n.actions.iter().enumerate() {
                acts = acts.push(
                    button(text(a.label.get()).size(11))
                        .padding([2, 8])
                        .style(action_btn(a.style))
                        .on_press(nm(NoticeMsg::Action(n.id, i)))
                        .boxed(),
                );
            }
            col = col.push(acts.boxed());
        }
        let content = row![container(icon).padding(iced::Padding { top: 1.0, ..iced::Padding::ZERO }), col.width(Fill)]
            .spacing(8);
        let card = container(content)
            .padding([8, 10])
            .width(Fill)
            .style(item_style(n.tone, unread));
        let card: El<'_> = if n.open.is_some() {
            mouse_area(card)
                .on_press(nm(NoticeMsg::Open(n.id)))
                .interaction(iced::mouse::Interaction::Pointer)
                .boxed()
        } else {
            card.boxed()
        };
        card
    }

    /// Toasts of window `detail` (the detail window: notices of the session it shows; the
    /// app window: the rest), bottom right.
    /// `in_detail`: the (server, session) the detail window shows, if it is open.
    pub(crate) fn toast_layer(&self, in_detail: Option<(&str, &str)>, detail: bool) -> El<'_> {
        let now = Instant::now();
        let mine = |n: &&AppNotice| {
            let here = in_detail
                .is_some_and(|(server, sid)| n.server.as_deref() == Some(server) && n.session.as_deref() == Some(sid));
            here == detail
        };
        let ups: Vec<&AppNotice> = self.notices.toasts(now).filter(mine).collect();
        if ups.is_empty() {
            return space().boxed();
        }
        let mut col = Column::new().spacing(8).align_x(Alignment::End);
        for n in ups.iter().skip(ups.len().saturating_sub(MAX_TOASTS)) {
            col = col.push(self.toast_card(n));
        }
        container(col)
            .width(Fill)
            .height(Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::End)
            .padding(iced::Padding {
                right: 16.0,
                bottom: 40.0,
                ..iced::Padding::ZERO
            })
            .boxed()
    }

    fn toast_card<'a>(&'a self, n: &'a AppNotice) -> El<'a> {
        let c = tone_color(n.tone);
        let mut col = column![text(n.title.get()).size(12).font(style::bold())].spacing(2);
        if let Some(b) = &n.body {
            let b = b.get();
            if !b.is_empty() {
                col = col.push(text(b).size(11).color(style::DIM).boxed());
            }
        }
        if n.toast_actions && !n.actions.is_empty() {
            let mut acts = row![].spacing(4);
            for (i, a) in n.actions.iter().enumerate() {
                acts = acts.push(
                    button(text(a.label.get()).size(11))
                        .padding([2, 8])
                        .style(action_btn(a.style))
                        .on_press(nm(NoticeMsg::Action(n.id, i)))
                        .boxed(),
                );
            }
            col = col.push(container(acts).padding(iced::Padding { top: 3.0, ..iced::Padding::ZERO }).boxed());
        }
        let content = row![
            icons::icon(tone_icon(n.tone), 16.0, c),
            col.width(Fill),
            button(icons::icon(Icon::X, 12.0, style::DIM))
                .padding(2)
                .style(style::icon)
                .on_press(nm(NoticeMsg::HideToast(n.id))),
        ]
        .spacing(8);
        let card = container(content)
            .padding([8, 10])
            .width(TOAST_W)
            .style(move |t: &Theme| {
                let mut s = style::modal_card(t);
                s.border.color = alpha(c, 0.5);
                s
            });
        // Clicking the toast does what clicking the notice does, or just hides it.
        let msg = if n.open.is_some() {
            NoticeMsg::Open(n.id)
        } else {
            NoticeMsg::HideToast(n.id)
        };
        mouse_area(card)
            .on_press(nm(msg))
            .interaction(iced::mouse::Interaction::Pointer)
            .boxed()
    }

    /// The self-update run as a notice (`self_update.rs` `update_notice`): it changes only when
    /// the run's step does, and a run's result is shown once (remembered in `prefs.update_seen`).
    pub(crate) fn sync_update_notice(&mut self) {
        let Some((sig, n, run)) = Pc::update_notice(self) else {
            return;
        };
        if self.update_sig.as_deref() == Some(sig.as_str()) {
            return;
        }
        if let Some(run) = run {
            self.prefs.update_seen = Some(run);
        }
        self.update_sig = Some(sig);
        crate::script::log(&format!("notice {:?}: {}", n.tone, n.title.get()));
        self.notices.push(n.key(NoticeKey::Update));
    }
}
