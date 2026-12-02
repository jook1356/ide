//! Bot profiles (`docs/bots.md`): a profile of the kind 봇 holds one bot's settings. The
//! profile add dialog only picks the kind and the name; the rest is set on the profile page
//! (sections 봇 / 실행 / 권한 / 작업 세션 기본값 / 자동화 before the ordinary ones), where the title
//! row starts the bot ("▶ 봇 시작", then "대화 열기 →"). The sidebar's 봇 block lists the started
//! bots; their ⚙ opens the profile and its ＋ the add dialog with 봇 picked.

use iced::widget::{
    Column, button, checkbox, column, container, pick_list, row, text, text_editor, text_input,
};
use iced::{Alignment, Element, Fill, Task, Widget as _};

use meninx_client::{BotInfo, BotWritePolicy, ConfigurationInfo, ProtoError, SessionInfo};

use crate::app::{ServerApp, Choice, ConfigEdit, Message, RunState};
use crate::i18n::tr;
use crate::pc::Pc;
use crate::style;
use crate::ui_state::Page;
use crate::view::{card, provider_glyph};

type El<'a> = Element<'a, Message>;

/// The faces offered for a bot (the server's `meninx_core::bot::AVATARS`).
const AVATARS: &[&str] = &[
    "🦉", "🐙", "🌱", "🔭", "🦊", "🐝", "🧭", "🐋", "🦔", "🛰️", "🍀", "🔥",
];

#[derive(Debug, Clone)]
pub enum BotMsg {
    /// The add dialog's kind: 봇 (`true`) or 일반.
    Kind(bool),
    /// The sidebar's ＋: the add dialog on the profiles page with 봇 picked.
    New,
    /// The sidebar's ⚙: the bot's profile.
    OpenProfile(String),
    Avatar(String),
    Purpose(text_editor::Action),
    Provider(String),
    /// `""`: the CLI's own login.
    Account(String),
    Autostart(bool),
    Policy(BotWritePolicy),
    WorkerProfile(String),
    /// `""`: the bot's own agent.
    WorkerProvider(String),
    WorkerRepo(String, bool),
    /// Start the profile's bot (or open it when it runs).
    Start(String),
    Started(Box<Result<SessionInfo, ProtoError>>),
}

/// Bot settings equal but for the bot session (which the server fills in).
pub(crate) fn same_bot(a: Option<&BotInfo>, b: Option<&BotInfo>) -> bool {
    let strip = |x: Option<&BotInfo>| {
        x.map(|x| BotInfo {
            session: None,
            ..x.clone()
        })
    };
    strip(a) == strip(b)
}

impl ServerApp {
    pub(crate) fn on_bot(&mut self, pc: &mut Pc, m: BotMsg) -> Task<Message> {
        match m {
            BotMsg::Kind(bot) => {
                self.settings.cfg_bot = bot;
                Task::none()
            }
            BotMsg::New => {
                let go = self.go_profiles(pc);
                let open = self.update(pc, Message::ProfileAdding(true));
                self.settings.cfg_bot = true;
                Task::batch([go, open])
            }
            BotMsg::OpenProfile(slug) => {
                let go = self.go_profiles(pc);
                Task::batch([go, self.update(pc, Message::CfgEdit(slug))])
            }
            BotMsg::Avatar(v) => self.with_bot(|b, _| b.avatar = v),
            BotMsg::Purpose(a) => self.with_bot(|_, e| e.purpose.perform(a)),
            BotMsg::Provider(p) => {
                let account = self.default_account(&p);
                self.with_bot(|b, _| {
                    if b.provider != p {
                        b.account = account;
                    }
                    b.provider = p;
                })
            }
            BotMsg::Account(a) => self.with_bot(|b, _| b.account = (!a.is_empty()).then_some(a)),
            BotMsg::Autostart(v) => self.with_bot(|b, _| b.autostart = v),
            BotMsg::Policy(p) => self.with_bot(|b, _| b.write_policy = p),
            BotMsg::WorkerProfile(v) => {
                self.with_bot(|b, _| b.worker_configuration = (!v.is_empty()).then_some(v))
            }
            BotMsg::WorkerProvider(v) => {
                self.with_bot(|b, _| b.worker_provider = (!v.is_empty()).then_some(v))
            }
            BotMsg::WorkerRepo(id, on) => {
                let order: Vec<String> = self.repos.iter().map(|r| r.id.clone()).collect();
                self.with_bot(|b, _| {
                    b.worker_repos.retain(|r| *r != id);
                    if on {
                        b.worker_repos.push(id);
                    }
                    b.worker_repos
                        .sort_by_key(|r| order.iter().position(|o| o == r).unwrap_or(usize::MAX));
                })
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

    fn with_bot(&mut self, f: impl FnOnce(&mut BotInfo, &mut ConfigEdit)) -> Task<Message> {
        if let Some(e) = self.settings.cfg_edit.as_deref_mut()
            && let Some(mut b) = e.bot.take()
        {
            f(&mut b, e);
            e.bot = Some(b);
        }
        Task::none()
    }

    /// The bot profile `slug`'s face (sidebar rows, profile list).
    pub(crate) fn bot_avatar(&self, slug: &str) -> Option<&str> {
        self.configs
            .iter()
            .find(|c| c.slug == slug)
            .and_then(|c| c.bot.as_ref())
            .map(|b| b.avatar.as_str())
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

    /// The bot profile's own sections: 봇, 실행, 권한, 작업 세션 기본값, 자동화.
    pub(crate) fn bot_sections<'a>(&'a self, e: &'a ConfigEdit, b: &'a BotInfo) -> Vec<El<'a>> {
        let label = |t: String| -> El<'a> { text(t).size(11).color(style::DIM).boxed() };
        let faces = AVATARS.iter().fold(row![].spacing(4), |r, a| {
            r.push(
                button(text(*a).size(16))
                    .padding([3, 6])
                    .style(style::choice(b.avatar == *a))
                    .on_press(Message::Bot(BotMsg::Avatar((*a).to_owned())))
                    .boxed(),
            )
        });
        let bot = section(
            tr::bot_section(),
            None,
            column![
                label(tr::bot_avatar_label()),
                faces,
                label(tr::configuration_name_label()),
                text_input(tr::configuration_name_placeholder(), &e.name)
                    .on_input(Message::CfgEditName)
                    .size(12)
                    .padding([5, 8])
                    .style(style::input),
                label(tr::bot_purpose_label()),
                text(tr::bot_purpose_note()).size(11).color(style::FAINT),
                text_editor(&e.purpose)
                    .on_action(|a| Message::Bot(BotMsg::Purpose(a)))
                    .size(12)
                    .height(120),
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

        let profiles = self.config_choices();
        let profile_sel = profiles
            .iter()
            .find(|c| Some(&c.key) == b.worker_configuration.as_ref())
            .or_else(|| profiles.first())
            .cloned();
        let worker_agents = std::iter::once(Choice {
            key: String::new(),
            label: tr::bot_worker_same(),
        })
        .chain(self.providers.iter().filter(|p| p.detection.usable).map(|p| Choice {
            key: p.id.clone(),
            label: p.name.clone(),
        }))
        .collect::<Vec<_>>();
        let agent_sel = worker_agents
            .iter()
            .find(|c| c.key == b.worker_provider.clone().unwrap_or_default())
            .cloned();
        let mut repos = Column::<El<'a>>::new().spacing(4);
        for r in &self.repos {
            let id = r.id.clone();
            repos = repos.push(
                checkbox(b.worker_repos.contains(&r.id))
                    .label(format!("{}  ·  {}", r.name, r.path))
                    .on_toggle(move |v| Message::Bot(BotMsg::WorkerRepo(id.clone(), v)))
                    .size(14)
                    .text_size(12)
                    .boxed(),
            );
        }
        if self.repos.is_empty() {
            repos = repos.push(text(tr::repos_none()).size(11).color(style::FAINT).boxed());
        }
        let workers = section(
            tr::bot_workers_section(),
            Some(tr::bot_workers_note()),
            column![
                label(tr::configuration_label()),
                pick_list(profile_sel, profiles, |c: &Choice| c.label.clone())
                    .on_select(|c: Choice| Message::Bot(BotMsg::WorkerProfile(c.key)))
                    .text_size(12)
                    .padding([5, 8])
                    .width(Fill),
                label(tr::agent_label()),
                pick_list(agent_sel, worker_agents, |c: &Choice| c.label.clone())
                    .on_select(|c: Choice| Message::Bot(BotMsg::WorkerProvider(c.key)))
                    .text_size(12)
                    .padding([5, 8])
                    .width(Fill),
                label(tr::bot_worker_repos()),
                repos,
            ]
            .spacing(6)
            .boxed(),
        );

        let automation = section(
            tr::bot_automation_section(),
            Some(tr::bot_automation_note()),
            iced::widget::space().height(0).boxed(),
        );
        vec![bot, run, policy, workers, automation]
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
    let pick = |on: bool, t: String| {
        button(text(t).size(13))
            .padding([5, 14])
            .style(style::choice(bot == on))
            .on_press(Message::Bot(BotMsg::Kind(on)))
    };
    column![
        text(tr::profile_kind_label()).size(11).color(style::DIM),
        row![
            pick(false, format!("◈ {}", tr::profile_kind_plain())),
            pick(true, format!("🤖 {}", tr::profile_kind_bot())),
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
