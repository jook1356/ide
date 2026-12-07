//! Bot profiles (`docs/bots.md`): a profile of the kind 봇 holds one bot's settings. The
//! profile add dialog only picks the kind and the name; the rest is set on the profile page
//! (봇, then 하는 일 = the profile's instructions, 실행, 권한, 자동화, then the ordinary sections),
//! where the title row starts the bot ("▶ 봇 시작", then "대화 열기 →"). A bot's face is a Tabler
//! icon in one of eight colours, picked in a popup under "변경". The sidebar's 봇 block lists the
//! started bots; their row menu's 봇 설정 opens the profile.

use iced::widget::{Column, Row, button, checkbox, column, container, pick_list, row, space, text, text_input};
use iced::{Alignment, Border, Color, Element, Fill, Task, Widget as _};

use meninx_client::{
    BotHookChangeKind, BotHookInfo, BotHookState, BotInfo, BotSignalsInfo, BotWritePolicy, ConfigurationInfo,
    ProtoError, SessionInfo,
};

use crate::app::{Choice, ConfigEdit, Message, RunState, ServerApp};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::pc::Pc;
use crate::style;
use crate::ui_state::Page;
use crate::view::{card, provider_glyph};

type El<'a> = Element<'a, Message>;

/// The face colours (`meninx_core::bot::AVATAR_COLORS`) and how they are drawn.
const COLORS: [(&str, Color); 8] = [
    ("blue", style::ACCENT_TEXT),
    ("green", style::GREEN),
    ("amber", color(0xe3b341)),
    ("red", style::RED),
    ("purple", color(0xbc8cff)),
    ("pink", color(0xf778ba)),
    ("teal", color(0x39c5cf)),
    ("gray", style::DIM),
];

const fn color(rgb: u32) -> Color {
    Color::from_rgb(
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
    )
}

/// Icons per row of the face popup.
const FACE_COLUMNS: usize = 8;

#[derive(Debug, Clone)]
pub enum BotMsg {
    /// The add dialog's kind: 봇 (`true`) or 일반.
    Kind(bool),
    /// A bot row menu's 봇 설정: the bot's profile.
    OpenProfile(String),
    /// The face popup open / closed (closing clears its search).
    FaceOpen(bool),
    FaceQuery(String),
    /// A face picked (closes the popup).
    Avatar(String),
    Color(String),
    Provider(String),
    /// `""`: the CLI's own login.
    Account(String),
    Autostart(bool),
    Policy(BotWritePolicy),
    /// What wakes the bot (the 자동화 section).
    Signals(BotSignalsInfo),
    /// The signal hook's command and its every-minute run.
    HookCommand(String),
    HookTick(bool),
    /// Pick a file (on the server) to copy into the hooks folder; the picked file of profile
    /// `.0`; the server's answer.
    HookAdd,
    HookPicked(String, String),
    HookImported(Box<Result<ConfigurationInfo, ProtoError>>),
    /// Allow the saved hook as the page shows it.
    HookTrust,
    HookTrusted(Result<(), ProtoError>),
    /// Start the profile's bot (or open it when it runs).
    Start(String),
    Started(Box<Result<SessionInfo, ProtoError>>),
}

/// The face popup of the profile page.
#[derive(Debug, Default)]
pub struct FacePicker {
    pub open: bool,
    pub query: String,
}

/// Bot settings equal but for what the server fills in: the bot session and how the hook
/// does.
pub(crate) fn same_bot(a: Option<&BotInfo>, b: Option<&BotInfo>) -> bool {
    let strip = |x: Option<&BotInfo>| {
        x.map(|x| BotInfo {
            session: None,
            hook: Box::new(BotHookInfo {
                command: x.hook.command.trim().to_owned(),
                tick: x.hook.tick,
                ..Default::default()
            }),
            ..x.clone()
        })
    };
    strip(a) == strip(b)
}

/// What the server says of the bot (`shown`) into a copy being edited: its session and how
/// its hook does. Never an edit.
pub(crate) fn follow_server(b: &mut BotInfo, shown: &BotInfo) {
    b.session = shown.session.clone();
    *b.hook = BotHookInfo {
        command: std::mem::take(&mut b.hook.command),
        tick: b.hook.tick,
        ..(*shown.hook).clone()
    };
}

/// The colour of a face colour name (an unknown one is blue).
fn face_color(name: &str) -> Color {
    COLORS.iter().find(|(n, _)| *n == name).map_or(COLORS[0].1, |(_, c)| *c)
}

/// A bot's face: its icon in its colour on a tint of it, `size` square.
pub(crate) fn face<'a>(avatar: &str, color: &str, size: f32) -> El<'a> {
    let c = face_color(color);
    container(icons::avatar(avatar, (size * 0.6).round(), c))
        .center(size)
        .style(move |_| container::Style {
            background: Some(Color { a: 0.16, ..c }.into()),
            border: Border {
                color: Color { a: 0.45, ..c },
                width: 1.0,
                radius: (size * 0.27).into(),
            },
            ..Default::default()
        })
        .boxed()
}

impl ServerApp {
    pub(crate) fn on_bot(&mut self, pc: &mut Pc, m: BotMsg) -> Task<Message> {
        match m {
            BotMsg::Kind(bot) => {
                self.settings.cfg_bot = bot;
                Task::none()
            }
            BotMsg::OpenProfile(slug) => {
                let go = self.go_profiles(pc);
                Task::batch([go, self.update(pc, Message::CfgEdit(slug))])
            }
            BotMsg::FaceOpen(open) => {
                self.settings.face = FacePicker { open, query: String::new() };
                Task::none()
            }
            BotMsg::FaceQuery(q) => {
                self.settings.face.query = q;
                Task::none()
            }
            BotMsg::Avatar(v) => {
                self.settings.face = FacePicker::default();
                self.with_bot(|b| b.avatar = v)
            }
            BotMsg::Color(v) => self.with_bot(|b| b.color = v),
            BotMsg::Provider(p) => {
                let account = self.default_account(&p);
                self.with_bot(|b| {
                    if b.provider != p {
                        b.account = account;
                    }
                    b.provider = p;
                })
            }
            BotMsg::Account(a) => self.with_bot(|b| b.account = (!a.is_empty()).then_some(a)),
            BotMsg::Autostart(v) => self.with_bot(|b| b.autostart = v),
            BotMsg::Policy(p) => self.with_bot(|b| b.write_policy = p),
            BotMsg::Signals(g) => self.with_bot(|b| b.signals = g),
            BotMsg::HookCommand(v) => self.with_bot(|b| b.hook.command = v),
            BotMsg::HookTick(v) => self.with_bot(|b| b.hook.tick = v),
            BotMsg::HookAdd => {
                let Some(slug) = self.settings.cfg_edit.as_deref().map(|e| e.base.slug.clone()) else {
                    return Task::none();
                };
                if self.online().is_none() {
                    return Task::none();
                }
                self.modal = Some(crate::app::Modal::PickRoot(crate::app::PickRootForm {
                    purpose: crate::app::PickPurpose::HookFile(slug),
                    ..Default::default()
                }));
                self.pick_go(None)
            }
            BotMsg::HookPicked(slug, path) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                crate::script::log(&format!("bot hook: add {path:?}"));
                Task::perform(async move { c.import_bot_hook(&slug, &path).await }, |r| {
                    Message::Bot(BotMsg::HookImported(Box::new(r)))
                })
            }
            BotMsg::HookImported(r) => {
                match *r {
                    Ok(c) => {
                        self.settings.error = None;
                        // A command the server made for the first file, when none was typed.
                        let made = c.bot.as_ref().map(|b| b.hook.command.clone()).unwrap_or_default();
                        if let Some(e) = self.settings.cfg_edit.as_deref_mut().filter(|e| e.base.slug == c.slug) {
                            for b in [e.base.bot.as_mut(), e.bot.as_mut()].into_iter().flatten() {
                                if b.hook.command.trim().is_empty() {
                                    b.hook.command = made.clone();
                                }
                            }
                        }
                    }
                    Err(e) => self.settings.error = Some(crate::i18n::proto_error(&e)),
                }
                self.refresh()
            }
            BotMsg::HookTrust => {
                let saved = self.settings.cfg_edit.as_deref().and_then(|e| Some((e.base.slug.clone(), e.base.bot.as_ref()?.hook.token.clone())));
                let (Some(c), Some((slug, token))) = (self.online(), saved) else {
                    return Task::none();
                };
                Task::perform(async move { c.trust_bot_hook(&slug, &token).await }, |r| {
                    Message::Bot(BotMsg::HookTrusted(r))
                })
            }
            BotMsg::HookTrusted(r) => {
                // Allowed, or it is something else by now: either way the page shows it anew.
                self.settings.error = r.err().map(|e| crate::i18n::proto_error(&e));
                self.refresh()
            }
            BotMsg::Start(slug) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                self.settings.busy = true;
                Task::perform(
                    async move { c.start_bot(&slug, (0, 0)).await },
                    |r| Message::Bot(BotMsg::Started(Box::new(r))),
                )
            }
            BotMsg::Started(r) => {
                let r = *r;
                crate::script::log(&format!("bot started: {:?}", r.as_ref().map(|s| &s.id)));
                self.settings.busy = false;
                match r {
                    Ok(info) => {
                        self.settings.error = None;
                        Task::batch([self.on_created(pc, Ok((info, Vec::new(), Vec::new()))), self.refresh()])
                    }
                    Err(e) => {
                        self.settings.error = Some(crate::i18n::proto_error(&e));
                        Task::none()
                    }
                }
            }
        }
    }

    /// The profiles page, shown (its list too).
    fn go_profiles(&mut self, pc: &mut Pc) -> Task<Message> {
        if pc.prefs.page == Page::Configurations {
            Task::none()
        } else {
            self.update(pc, Message::Page(Page::Configurations))
        }
    }

    fn with_bot(&mut self, f: impl FnOnce(&mut BotInfo)) -> Task<Message> {
        if let Some(b) = self.settings.cfg_edit.as_deref_mut().and_then(|e| e.bot.as_mut()) {
            f(b);
        }
        Task::none()
    }

    /// The bot profile `slug`'s face at `size` (sidebar rows); `None`: not a bot profile.
    pub(crate) fn bot_face(&self, slug: &str, size: f32) -> Option<El<'_>> {
        self.configs
            .iter()
            .find(|c| c.slug == slug)
            .and_then(|c| c.bot.as_ref())
            .map(|b| face(&b.avatar, &b.color, size))
    }

    /// The run state of a bot profile's bot (`None`: not started yet).
    fn bot_state(&self, p: &ConfigurationInfo) -> Option<RunState> {
        let id = p.bot.as_ref()?.session.as_deref()?;
        Some(self.live(id).map(|l| l.state).unwrap_or(RunState::Stopped))
    }

    /// The title row's bot parts: the 봇 and state badges, and the start / open button.
    pub(crate) fn bot_title_parts(&self, p: &ConfigurationInfo, online: bool) -> Option<(El<'_>, El<'_>)> {
        p.bot.as_ref()?;
        let state = self.bot_state(p);
        let (label, color) = match state {
            None => (tr::bot_state_idle(), style::DIM),
            Some(s) if s.is_alive() => (tr::bot_state_running(), style::GREEN),
            Some(_) => (tr::bot_state_stopped(), style::AMBER),
        };
        let badge = |t: String, c| {
            container(text(t).size(11).color(c))
                .padding([2, 8])
                .style(style::pill(c))
        };
        let badges = row![badge(tr::bot_badge(), style::ACCENT_TEXT), badge(label, color)]
            .spacing(6)
            .boxed();
        let can = online && !self.settings.busy;
        let start = button(
            text(if state.is_some_and(|s| s.is_alive()) { tr::bot_open() } else { tr::bot_start() })
                .size(12),
        )
        .padding([5, 12])
        .style(style::primary)
        .on_press_maybe(can.then(|| Message::Bot(BotMsg::Start(p.slug.clone()))))
        .boxed();
        Some((badges, start))
    }

    /// Before the first start: what to do.
    pub(crate) fn bot_banner(&self, p: &ConfigurationInfo) -> Option<El<'_>> {
        (p.bot.is_some() && self.bot_state(p).is_none()).then(|| {
            container(text(tr::bot_banner()).size(12).color(style::ACCENT_TEXT))
                .padding([8, 12])
                .width(Fill)
                .style(style::pill(style::ACCENT_TEXT))
                .boxed()
        })
    }

    /// The face row of the 봇 section: the face and "변경", which opens the icon popup.
    fn face_row<'a>(&'a self, b: &'a BotInfo) -> El<'a> {
        let picker = &self.settings.face;
        let change = button(
            row![
                text(tr::bot_avatar_change()).size(12),
                icons::icon(Icon::ChevronDown, 12.0, style::DIM),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([5, 10])
        .style(style::secondary)
        // Open: a press on the button counts as outside and closes it (`side_popover.rs`).
        .on_press_maybe((!picker.open).then_some(Message::Bot(BotMsg::FaceOpen(true))));
        let trigger = row![face(&b.avatar, &b.color, 44.0), change]
            .spacing(12)
            .align_y(Alignment::Center);
        let popup = picker.open.then(|| self.face_popup(b));
        crate::side_popover::start_popover(trigger, popup, 6.0, Message::Bot(BotMsg::FaceOpen(false)))
    }

    /// The face popup: search, the icons (those matching the search), the colours.
    fn face_popup<'a>(&'a self, b: &'a BotInfo) -> impl iced::advanced::Widget<Message, iced::Theme, iced::Renderer> + 'a {
        let q = self.settings.face.query.trim().to_lowercase();
        let c = face_color(&b.color);
        let shown: Vec<&str> = icons::AVATARS
            .iter()
            .filter(|(n, _, words)| q.is_empty() || n.contains(&q) || words.contains(&q))
            .map(|(n, _, _)| *n)
            .collect();
        let mut grid = Column::<El<'a>>::new().spacing(4);
        for chunk in shown.chunks(FACE_COLUMNS) {
            let mut r = Row::<El<'a>>::new().spacing(4);
            for n in chunk {
                let on = b.avatar == *n;
                r = r.push(
                    button(container(icons::avatar(n, 18.0, if on { c } else { style::DIM })).center(30))
                        .padding(0)
                        .style(style::choice(on))
                        .on_press(Message::Bot(BotMsg::Avatar((*n).to_owned())))
                        .boxed(),
                );
            }
            grid = grid.push(r.boxed());
        }
        if shown.is_empty() {
            grid = grid.push(text(tr::bot_avatar_none()).size(12).color(style::FAINT).boxed());
        }
        let colors = COLORS.iter().fold(row![].spacing(8), |r, (n, c)| {
            let on = b.color == *n;
            r.push(
                button(container(space()).width(18).height(18).style(style::dot(*c)))
                    .padding(2)
                    .style(style::icon_toggle(on))
                    .on_press(Message::Bot(BotMsg::Color((*n).to_owned())))
                    .boxed(),
            )
        });
        container(
            column![
                text_input(tr::bot_avatar_search(), &self.settings.face.query)
                    .on_input(|v| Message::Bot(BotMsg::FaceQuery(v)))
                    .size(12)
                    .padding([5, 8])
                    .style(style::input),
                grid,
                colors,
            ]
            .spacing(10),
        )
        .padding(12)
        .width(320)
        .style(style::modal_card)
    }

    /// The bot profile's own sections: 봇 (face, name), then (after the caller's 하는 일) 실행,
    /// 권한 and 자동화.
    pub(crate) fn bot_sections<'a>(&'a self, e: &'a ConfigEdit, b: &'a BotInfo) -> (El<'a>, Vec<El<'a>>) {
        let label = |t: String| -> El<'a> { text(t).size(11).color(style::DIM).boxed() };
        let bot = section(
            tr::bot_section(),
            None,
            column![
                label(tr::bot_avatar_label()),
                self.face_row(b),
                label(tr::configuration_name_label()),
                text_input(tr::configuration_name_placeholder(), &e.name)
                    .on_input(Message::CfgEditName)
                    .size(12)
                    .padding([5, 8])
                    .style(style::input),
            ]
            .spacing(6)
            .boxed(),
        );

        let providers = |sel: &str, on: fn(String) -> BotMsg| {
            self.providers
                .iter()
                .filter(|p| p.detection.usable || p.id == sel)
                .fold(row![].spacing(6), move |r, p| {
                    let (g, c) = provider_glyph(self, &p.id);
                    r.push(
                        button(row![text(g).color(c).size(12), text(p.name.as_str()).size(12)].spacing(6))
                            .padding([4, 10])
                            .style(style::choice(sel == p.id))
                            .on_press(Message::Bot(on(p.id.clone())))
                            .boxed(),
                    )
                })
        };
        let mut run = Column::<El<'a>>::new()
            .spacing(6)
            .push(label(tr::agent_label()))
            .push(providers(&b.provider, BotMsg::Provider).boxed());
        if self.provider(&b.provider).is_some_and(|p| p.caps.accounts) {
            let accounts: Vec<Choice> = std::iter::once(Choice {
                key: String::new(),
                label: tr::account_default(),
            })
            .chain(self.accounts.iter().filter(|a| a.provider == b.provider).map(|a| Choice {
                key: a.slug.clone(),
                label: a.name.clone(),
            }))
            .collect();
            let sel = accounts
                .iter()
                .find(|c| c.key == b.account.clone().unwrap_or_default())
                .cloned();
            run = run.push(label(tr::account_label())).push(
                pick_list(sel, accounts, |c: &Choice| c.label.clone())
                    .on_select(|c: Choice| Message::Bot(BotMsg::Account(c.key)))
                    .text_size(12)
                    .padding([5, 8])
                    .width(Fill)
                    .boxed(),
            );
        }
        run = run.push(
            checkbox(b.autostart)
                .label(tr::bot_autostart())
                .on_toggle(|v| Message::Bot(BotMsg::Autostart(v)))
                .size(14)
                .text_size(12)
                .boxed(),
        );
        let run = section(tr::bot_run_section(), Some(tr::bot_run_note()), run.boxed());

        let policies = [
            (BotWritePolicy::ReadOnly, tr::bot_policy_read_only()),
            (BotWritePolicy::Ask, tr::bot_policy_ask()),
            (BotWritePolicy::Allow, tr::bot_policy_allow()),
        ]
        .into_iter()
        .fold(row![].spacing(6), |r, (p, t)| {
            r.push(
                button(text(t).size(12))
                    .padding([4, 10])
                    .style(style::choice(b.write_policy == p))
                    .on_press(Message::Bot(BotMsg::Policy(p)))
                    .boxed(),
            )
        });
        let policy = section(tr::bot_policy_section(), Some(tr::bot_policy_note()), policies.boxed());

        let g = b.signals;
        let signal = |on: bool, t: String, set: fn(&mut BotSignalsInfo, bool)| -> El<'a> {
            checkbox(on)
                .label(t)
                .on_toggle(move |v| {
                    let mut n = g;
                    set(&mut n, v);
                    Message::Bot(BotMsg::Signals(n))
                })
                .size(14)
                .text_size(12)
                .boxed()
        };
        let scope = [(false, tr::bot_signal_scope_workers()), (true, tr::bot_signal_scope_all())]
            .into_iter()
            .fold(row![].spacing(6), |r, (all, t)| {
                r.push(
                    button(text(t).size(12))
                        .padding([4, 10])
                        .style(style::choice(g.all_sessions == all))
                        .on_press(Message::Bot(BotMsg::Signals(BotSignalsInfo { all_sessions: all, ..g })))
                        .boxed(),
                )
            });
        // The offered times, plus the profile's own when it is another one.
        let minutes = |offered: &[u32], own: u32, label: fn(u32) -> String| {
            let mut all = offered.to_vec();
            if !all.contains(&own) {
                all.push(own);
                all.sort_unstable();
            }
            let all: Vec<Choice> = all.into_iter().map(|m| Choice { key: m.to_string(), label: label(m) }).collect();
            let sel = all.iter().find(|c| c.key == own.to_string()).cloned();
            (sel, all)
        };
        let (sel, every) = minutes(&SCHEDULES, g.every_minutes, schedule_label);
        let (stuck_sel, stuck) = minutes(&STUCK, g.stuck_minutes, stuck_label);
        // The daily time: kept in UTC, shown and picked in this PC's time, on the hour (plus
        // the profile's own when it is not).
        let offset = time::UtcOffset::current_local_offset().map_or(0, |o| o.whole_minutes() as i32);
        let local = |utc: u16| (i32::from(utc) + offset).rem_euclid(1440);
        let own = g.daily_at.map(local);
        let mut times: Vec<i32> = (0..24).map(|h| h * 60).collect();
        if let Some(m) = own.filter(|m| !times.contains(m)) {
            times.push(m);
            times.sort_unstable();
        }
        let daily: Vec<Choice> = std::iter::once(Choice { key: String::new(), label: tr::bot_schedule_off() })
            .chain(times.into_iter().map(|m| Choice {
                // The key is the time in UTC, as it is kept.
                key: (m - offset).rem_euclid(1440).to_string(),
                label: format!("{:02}:{:02}", m / 60, m % 60),
            }))
            .collect();
        let daily_key = g.daily_at.map(|m| (m % 1440).to_string()).unwrap_or_default();
        let daily_sel = daily.iter().find(|c| c.key == daily_key).cloned();
        // The hook: how it does is the saved one's (the server knows no other).
        let saved = e.base.bot.as_ref().map(|b| &*b.hook);
        let mut hook = column![
            row![
                label(tr::bot_hook_label()),
                space().width(Fill),
                button(text(tr::bot_hook_add()).size(11))
                    .padding([2, 8])
                    .style(style::secondary)
                    .on_press_maybe(self.connected().then_some(Message::Bot(BotMsg::HookAdd))),
            ]
            .align_y(Alignment::Center),
            text(tr::bot_hook_note()).size(11).color(style::DIM),
            text_input(tr::bot_hook_placeholder(), &b.hook.command)
                .on_input(|v| Message::Bot(BotMsg::HookCommand(v)))
                .size(12)
                .padding([5, 8])
                .style(style::input),
        ]
        .spacing(6);
        if let Some(s) = saved.filter(|s| !s.files.is_empty()) {
            hook = hook.push(text(tr::bot_hook_files(&s.files.join(", "))).size(11).color(style::DIM).boxed());
        }
        let command = b.hook.command.trim();
        if !command.is_empty() {
            let line = |t: String, c: Color| -> El<'a> { text(t).size(11).color(c).boxed() };
            hook = hook.push(
                checkbox(b.hook.tick)
                    .label(tr::bot_hook_tick())
                    .on_toggle(|v| Message::Bot(BotMsg::HookTick(v)))
                    .size(14)
                    .text_size(12)
                    .boxed(),
            );
            match saved.filter(|s| s.command.trim() == command) {
                None => hook = hook.push(line(tr::bot_hook_save_first(), style::DIM)),
                Some(s) => {
                    if !s.dir.is_empty() {
                        hook = hook.push(line(tr::bot_hook_dir(&s.dir), style::DIM));
                    }
                    match s.state {
                        BotHookState::None => {}
                        BotHookState::Trusted => hook = hook.push(line(tr::bot_hook_trusted(), style::GREEN)),
                        BotHookState::Unreadable => {
                            hook = hook.push(line(tr::bot_hook_unreadable(&s.error), style::RED));
                        }
                        BotHookState::Untrusted => {
                            hook = hook.push(line(tr::bot_hook_untrusted(), style::AMBER));
                            if s.command_changed {
                                hook = hook.push(line(tr::bot_hook_command_changed(&s.command), style::TEXT));
                            }
                            for c in &s.changes {
                                hook = hook.push(line(
                                    match c.kind {
                                        BotHookChangeKind::Changed => tr::bot_hook_file_changed(&c.path),
                                        BotHookChangeKind::Added => tr::bot_hook_file_added(&c.path),
                                        BotHookChangeKind::Removed => tr::bot_hook_file_removed(&c.path),
                                    },
                                    style::TEXT,
                                ));
                            }
                            hook = hook.push(
                                button(text(tr::bot_hook_trust()).size(12))
                                    .padding([4, 12])
                                    .style(style::primary)
                                    .on_press(Message::Bot(BotMsg::HookTrust))
                                    .boxed(),
                            );
                        }
                    }
                    if s.state == BotHookState::Trusted && !s.error.is_empty() {
                        hook = hook.push(line(tr::bot_hook_error(&s.error), style::RED));
                    }
                }
            }
        }
        let automation = section(
            tr::bot_automation_section(),
            Some(tr::bot_automation_note()),
            column![
                label(tr::bot_signals_label()),
                signal(g.answer_done, tr::bot_signal_answer_done(), |s, v| s.answer_done = v),
                signal(g.needs_input, tr::bot_signal_needs_input(), |s, v| s.needs_input = v),
                signal(g.exited, tr::bot_signal_exited(), |s, v| s.exited = v),
                signal(g.pr, tr::bot_signal_pr(), |s, v| s.pr = v),
                signal(g.git, tr::bot_signal_git(), |s, v| s.git = v),
                signal(g.lifecycle, tr::bot_signal_lifecycle(), |s, v| s.lifecycle = v),
                signal(g.terminals, tr::bot_signal_terminals(), |s, v| s.terminals = v),
                label(tr::bot_stuck_label()),
                pick_list(stuck_sel, stuck, |c: &Choice| c.label.clone())
                    .on_select(move |c: Choice| {
                        Message::Bot(BotMsg::Signals(BotSignalsInfo {
                            stuck_minutes: c.key.parse().unwrap_or(0),
                            ..g
                        }))
                    })
                    .text_size(12)
                    .padding([5, 8])
                    .width(Fill),
                label(tr::bot_signal_scope_label()),
                scope,
                label(tr::bot_schedule_label()),
                pick_list(sel, every, |c: &Choice| c.label.clone())
                    .on_select(move |c: Choice| {
                        Message::Bot(BotMsg::Signals(BotSignalsInfo {
                            every_minutes: c.key.parse().unwrap_or(0),
                            ..g
                        }))
                    })
                    .text_size(12)
                    .padding([5, 8])
                    .width(Fill),
                label(tr::bot_daily_label()),
                pick_list(daily_sel, daily, |c: &Choice| c.label.clone())
                    .on_select(move |c: Choice| {
                        Message::Bot(BotMsg::Signals(BotSignalsInfo { daily_at: c.key.parse().ok(), ..g }))
                    })
                    .text_size(12)
                    .padding([5, 8])
                    .width(Fill),
                hook,
            ]
            .spacing(6)
            .boxed(),
        );
        (bot, vec![run, policy, automation])
    }
}

/// The schedule intervals offered (minutes; 0: off).
const SCHEDULES: [u32; 8] = [0, 15, 30, 60, 180, 360, 720, 1440];

/// The "long in one turn" limits offered (minutes; 0: off).
const STUCK: [u32; 5] = [0, 10, 30, 60, 120];

fn stuck_label(minutes: u32) -> String {
    match minutes {
        0 => tr::bot_schedule_off(),
        m if m % 60 == 0 => tr::bot_stuck_hours(i64::from(m / 60)),
        m => tr::bot_stuck_minutes(i64::from(m)),
    }
}

fn schedule_label(minutes: u32) -> String {
    match minutes {
        0 => tr::bot_schedule_off(),
        m if m % 60 == 0 => tr::bot_schedule_hours(i64::from(m / 60)),
        m => tr::bot_schedule_minutes(i64::from(m)),
    }
}

fn section<'a>(title: String, note: Option<String>, body: El<'a>) -> El<'a> {
    let mut c = Column::<El<'a>>::new()
        .spacing(10)
        .push(text(title).size(15).font(style::bold()).boxed());
    if let Some(n) = note {
        c = c.push(text(n).size(11).color(style::DIM).boxed());
    }
    card(c.push(body).boxed())
}

/// The add dialog's kind row: 일반 / 봇, with what the picked kind is.
pub(crate) fn kind_picker<'a>(bot: bool) -> El<'a> {
    let pick = |on: bool, icon: Icon, t: String| {
        let c = if bot == on { style::ACCENT_TEXT } else { style::DIM };
        button(
            row![icons::icon(icon, 15.0, c), text(t).size(13)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([5, 14])
        .style(style::choice(bot == on))
        .on_press(Message::Bot(BotMsg::Kind(on)))
    };
    column![
        text(tr::profile_kind_label()).size(11).color(style::DIM),
        row![
            pick(false, Icon::Stack2, tr::profile_kind_plain()),
            pick(true, Icon::Robot, tr::profile_kind_bot()),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        text(if bot { tr::bot_scope_note() } else { tr::profile_kind_plain_note() })
            .size(12)
            .color(style::DIM),
    ]
    .spacing(6)
    .boxed()
}
