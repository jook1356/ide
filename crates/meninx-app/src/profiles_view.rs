//! The profiles page (Hermes Desk's agents page: `AgentList.tsx` + `AgentsPage.tsx`): the
//! profile list sits beside the rail where the work page has its session list (picked there,
//! added with "프로필 추가"; the page's rail button shows / hides it), and the page shows the
//! picked profile in separate sections (기본, 지침, 스킬, MCP 서버, 비밀값, 기본 레포) with 저장 /
//! 되돌리기 in its title row. Skills and secrets apply at once (`skills_ui.rs`,
//! `profile_secrets_ui.rs`); the rest waits for 저장.

use crate::pc::Pc;
use iced::widget::{
    Column, button, checkbox, column, container, row, space, text, text_editor,
    text_input,
};
use meninx_views::scroll;
use iced::{Alignment, Element, Fill, Widget as _};

use meninx_client::{ConfigurationInfo, Support};

use crate::app::{ServerApp, CONFIG_NAME_ID, ConfigEdit, McpField, Message};
use crate::i18n::{self, tr};
use crate::list_edit::ListKind;
use crate::icons::{self, Icon};
use crate::style;
use crate::view::{card, error_box, svg_button, tip};

type El<'a> = Element<'a, Message>;

impl ServerApp {
    /// The page layer of the profiles page: the list (when shown), then the profile.
    pub(crate) fn profiles_page<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let page = self.profile_view(pc);
        if !pc.prefs.sessions_open {
            return page;
        }
        row![self.profile_list(pc), self.list_handle(pc), page,]
        .height(Fill)
        .boxed()
    }

    /// Desk's `AgentList`: title and hide button, "프로필 추가", one row per profile.
    fn profile_list<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let online = self.connected();
        let shown = self.profile_shown().map(|c| c.slug.as_str());
        let head = row![
            text(tr::nav_configurations()).size(13).font(style::bold()),
            space().width(Fill),
            self.list_edit_toggle(ListKind::Profiles),
            tip(
                button(icons::icon(Icon::SidebarCollapse, 16.0, style::DIM))
                    .padding(4)
                    .style(style::icon)
                    .on_press(Message::Page(crate::ui_state::Page::Configurations))
                    .boxed(),
                tr::profiles_hide(),
            ),
        ]
        .align_y(Alignment::Center);
        let add = button(
            row![
                icons::icon(Icon::Plus, 14.0, style::ON_ACCENT),
                text(tr::profile_add()).size(13),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Fill)
        .padding([6, 10])
        .style(style::primary)
        .on_press_maybe(online.then_some(Message::ProfileAdding(true)));
        let editing = self.list_editing(ListKind::Profiles);
        let mut list: Column<El<'_>> = Column::new().spacing(2);
        // Ordinary profiles, then the bot profiles under 봇 (`docs/bots.md`).
        let has_bots = self.configs.iter().any(|c| c.bot.is_some());
        let ordered = self
            .configs
            .iter()
            .filter(|c| c.bot.is_none())
            .chain(self.configs.iter().filter(|c| c.bot.is_some()));
        let mut group: Option<bool> = None;
        for c in ordered {
            let in_bots = c.bot.is_some();
            if has_bots && group != Some(in_bots) {
                group = Some(in_bots);
                list = list.push(
                    container(
                        text(if in_bots { tr::bots_label() } else { tr::profiles_group_plain() })
                            .size(11)
                            .color(style::FAINT),
                    )
                    .padding([6, 8])
                    .boxed(),
                );
            }
            let (total, _) = self.sessions_in_configuration(&c.slug);
            let selected = shown == Some(c.slug.as_str());
            let face: El<'_> = match &c.bot {
                Some(b) => crate::bot_profile_ui::face(&b.avatar, &b.color, 20.0),
                None => icons::icon(
                    Icon::Stack2,
                    16.0,
                    if selected { style::ACCENT_TEXT } else { style::DIM },
                ),
            };
            list = list.push(
                button(
                    row![
                        editing.then(|| self.list_row_box(&c.slug)),
                        face,
                        column![
                            text(c.name.as_str())
                                .size(13)
                                .wrapping(text::Wrapping::None)
                                .ellipsis(text::Ellipsis::End),
                            text(tr::profile_row_detail(
                                i18n::count(total),
                                i18n::count(c.skills.len())
                            ))
                            .size(11)
                            .color(style::DIM)
                            .wrapping(text::Wrapping::None)
                            .ellipsis(text::Ellipsis::End),
                        ]
                        .spacing(1)
                        .width(Fill),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .width(Fill)
                .padding([6, 8])
                .style(style::row(self.list_row_lit(ListKind::Profiles, &c.slug, selected)))
                .on_press(self.list_row_press(
                    ListKind::Profiles,
                    &c.slug,
                    Message::CfgEdit(c.slug.clone()),
                ))
                .boxed(),
            );
        }
        let bar = editing.then(|| self.list_edit_bar(ListKind::Profiles));
        container(
            column![head, add, bar, scroll(list).height(Fill)]
                .spacing(10)
                .padding(10),
        )
        .width(self.list_w(pc))
        .height(Fill)
        .style(style::bg(style::SIDEBAR))
        .boxed()
    }

    /// The picked profile: title row (name, 저장 안 됨, 삭제 / 되돌리기 / 저장), then one card per
    /// section.
    fn profile_view<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let f = &self.settings;
        let online = self.connected();
        let avail = pc.win.size.width - self.left_w(pc);
        let width = (avail - 64.0).clamp(320.0, 896.0);
        let mut c = Column::<El<'_>>::new().spacing(16);
        match (self.profile_shown(), &f.cfg_edit) {
            (Some(p), Some(e)) => {
                c = c.push(self.profile_title(p, e, online));
                if let Some(b) = self.bot_banner(p) {
                    c = c.push(b);
                }
                let (total, running) = self.sessions_in_configuration(&p.slug);
                if p.bot.is_none() {
                c = c.push(
                    column![
                        text(tr::configuration_sessions(
                            i18n::count(total),
                            i18n::count(running)
                        ))
                        .size(12)
                        .color(style::TEXT),
                        text(tr::configurations_note()).size(12).color(style::DIM),
                    ]
                    .spacing(4)
                    .boxed(),
                );
                }
                if let Some(err) = &f.error {
                    c = c.push(error_box(err));
                }
                for s in self.profile_sections(e, online) {
                    c = c.push(s);
                }
                c = c.push(text(self.provider_support()).size(10).color(style::FAINT).boxed());
            }
            _ => {
                c = c.push(
                    container(text(tr::nav_configurations()).size(22).font(style::bold()))
                        .height(40)
                        .align_y(Alignment::Center)
                        .boxed(),
                );
                c = c.push(text(tr::profiles_none()).size(13).color(style::DIM).boxed());
            }
        }
        container(
            scroll(container(c.width(width)).center_x(Fill).padding([32, 0]))
                .id(crate::app::PROFILE_PAGE_ID),
        )
        .width(Fill)
        .height(Fill)
        .style(style::bg(style::BG))
        .boxed()
    }

    fn profile_title<'a>(&'a self, p: &'a ConfigurationInfo, e: &'a ConfigEdit, online: bool) -> El<'a> {
        let slug = p.slug.as_str();
        let f = &self.settings;
        let bot = self.bot_title_parts(p, online);
        let dirty = e.dirty();
        let can = online && !f.busy;
        let mut title = row![
            p.bot.as_ref().map(|b| crate::bot_profile_ui::face(&b.avatar, &b.color, 32.0)),
            text(e.base.name.as_str())
                .size(22)
                .font(style::bold())
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let (bot_badges, bot_start) = bot.unzip();
        if let Some(b) = bot_badges {
            title = title.push(b);
        }
        if dirty {
            title = title.push(
                container(text(tr::profile_unsaved()).size(11).color(style::AMBER))
                    .padding([2, 8])
                    .style(style::card)
                    .boxed(),
            );
        }
        if dirty && e.outdated {
            title = title.push(tip(
                container(text(tr::profile_outdated()).size(11).color(style::RED))
                    .padding([2, 8])
                    .style(style::card)
                    .boxed(),
                tr::profile_outdated_tooltip(),
            ));
        }
        let actions: El<'_> = if f.profile_delete_armed {
            row![
                text(tr::profile_delete_question()).size(12).color(style::DIM),
                button(text(tr::delete()).size(12))
                    .padding([5, 12])
                    .style(style::danger)
                    .on_press_maybe(can.then(|| Message::CfgDelete(slug.to_owned()))),
                button(text(tr::cancel()).size(12))
                    .padding([5, 12])
                    .style(style::secondary)
                    .on_press(Message::ProfileDeleteArm(false)),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .boxed()
        } else {
            row![
                bot_start,
                tip(
                    button(icons::icon(Icon::Trash, 15.0, style::DIM))
                        .padding([6, 8])
                        .style(style::icon)
                        .on_press_maybe(can.then_some(Message::ProfileDeleteArm(true)))
                        .boxed(),
                    tr::configuration_delete_tooltip(),
                ),
                button(text(tr::profile_revert()).size(12))
                    .padding([5, 12])
                    .style(style::secondary)
                    .on_press_maybe(dirty.then_some(Message::CfgCancel)),
                button(text(tr::save()).size(12))
                    .padding([5, 12])
                    .style(style::primary)
                    .on_press_maybe((can && dirty).then_some(Message::CfgSave)),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .boxed()
        };
        container(
            row![container(title).width(Fill), actions]
                .spacing(12)
                .align_y(Alignment::Center),
        )
        .height(40)
        .align_y(Alignment::Center)
        .boxed()
    }

    /// The sections of the editor, each a card with a title and a note.
    fn profile_sections<'a>(&'a self, e: &'a ConfigEdit, online: bool) -> Vec<El<'a>> {
        let input = |ph: String, v: &'a str| {
            text_input(ph, v)
                .size(12)
                .padding([5, 8])
                .style(style::input)
        };
        let add_button = |msg: Message| {
            button(text(tr::add()).size(11))
                .padding([3, 10])
                .style(style::secondary)
                .on_press(msg)
                .boxed()
        };

        let basic = section(
            tr::profile_section_basic(),
            None,
            None,
            column![
                text(tr::configuration_name_label()).size(11).color(style::DIM),
                input(tr::configuration_name_placeholder(), &e.name)
                    .on_input(Message::CfgEditName),
            ]
            .spacing(4)
            .boxed(),
        );

        // A bot's instructions are what it does (`docs/bots.md`).
        let instructions = section(
            if e.bot.is_some() { tr::bot_job_section() } else { tr::configuration_instructions() },
            Some(if e.bot.is_some() { tr::bot_job_note() } else { tr::profile_instructions_note() }),
            None,
            text_editor(&e.instructions)
                .on_action(Message::CfgInstructions)
                .size(12)
                .height(160)
                .boxed(),
        );

        let skills = section(
            tr::configuration_skills(),
            Some(tr::skills_note()),
            None,
            self.skills_editor(e, online),
        );

        let renderers = section(
            tr::profile_renderers(),
            Some(tr::profile_renderers_note()),
            None,
            self.renderers_view(&e.base.slug, online),
        );

        let mut mcp: Column<El<'_>> = Column::new().spacing(6);
        for (i, m) in e.mcp.iter().enumerate() {
            mcp = mcp.push(
                row![
                    input(tr::mcp_name_placeholder(), &m.name)
                        .on_input(move |v| Message::CfgMcp(i, McpField::Name, v))
                        .width(110),
                    input(tr::mcp_command_placeholder(), &m.command)
                        .on_input(move |v| Message::CfgMcp(i, McpField::Command, v))
                        .width(110),
                    input(tr::mcp_args_placeholder(), &m.args)
                        .on_input(move |v| Message::CfgMcp(i, McpField::Args, v))
                        .width(Fill),
                    input(tr::mcp_env_placeholder(), &m.env)
                        .on_input(move |v| Message::CfgMcp(i, McpField::Env, v))
                        .width(140),
                    svg_button(Icon::X, style::DIM, Some(Message::CfgMcpRemove(i)), tr::remove()),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .boxed(),
            );
        }
        if e.mcp.is_empty() {
            mcp = mcp.push(text(tr::mcp_none()).size(11).color(style::FAINT).boxed());
        }
        let mcp = section(
            tr::configuration_mcp(),
            Some(tr::profile_mcp_note()),
            Some(add_button(Message::CfgMcpAdd)),
            mcp.boxed(),
        );

        // 기본 작업 방식: the new-session dialog's first 작업 방식, then Desk's "기본 레포"
        // (pre-checked there) or the 지정 경로 folder.
        let mut repos: Column<El<'_>> = Column::new().spacing(4);
        repos = repos.push(self.work_mode_picker(
            e.default_mode,
            crate::work_path_ui::WpTarget::Profile,
            true,
        ));
        if e.default_mode == meninx_client::WorkMode::Path {
            repos = repos.push(space().height(6).boxed());
            repos = repos.push(text(tr::configuration_default_path()).size(12).color(style::DIM).boxed());
            repos = repos.push(self.work_path_editor(
                e.default_path.as_deref(),
                crate::work_path_ui::WpTarget::Profile,
                true,
            ));
            repos = repos.push(
                text(tr::configuration_default_path_note()).size(11).color(style::FAINT).boxed(),
            );
        } else {
            let registered: Vec<String> = self.repos.iter().map(|r| r.id.clone()).collect();
            let defaults = crate::app::default_repos_for(e.default_repos.as_ref(), &registered);
            repos = repos.push(space().height(6).boxed());
            repos = repos.push(text(tr::configuration_default_repos()).size(12).color(style::DIM).boxed());
            for r in &self.repos {
                let id = r.id.clone();
                repos = repos.push(
                    checkbox(defaults.contains(&r.id))
                        .label(format!("{}  ·  {}", r.name, r.path))
                        .on_toggle(move |v| Message::CfgDefaultRepo(id.clone(), v))
                        .size(14)
                        .text_size(12)
                        .boxed(),
                );
            }
            if self.repos.is_empty() {
                repos = repos.push(text(tr::repos_none()).size(11).color(style::FAINT).boxed());
            }
        }
        let repos = section(
            tr::configuration_default_work(),
            Some(tr::configuration_default_work_note()),
            None,
            repos.boxed(),
        );

        let secrets = section(
            tr::profile_secrets(),
            Some(tr::profile_secrets_note()),
            None,
            self.profile_secrets_view(&e.base.slug, online),
        );

        let history = section(
            tr::profile_history(),
            Some(tr::profile_history_note()),
            None,
            self.profile_history_view(&e.base.slug, online),
        );

        // A bot profile: 봇, 하는 일 (its instructions), its own sections, then the ordinary ones
        // but 기본 and 기본 레포.
        if let Some(b) = &e.bot {
            let (head, rest) = self.bot_sections(e, b);
            let mut v = vec![head, instructions];
            v.extend(rest);
            v.extend([skills, renderers, mcp, secrets, history]);
            return v;
        }
        vec![basic, instructions, skills, renderers, mcp, secrets, repos, history]
    }

    /// 미리보기 렌더러: each renderer of the profile (`renderers/<id>/`), what it takes, and the
    /// tools it lists with 차단 / 허용 (`docs/previews.md` "Renderer tools").
    fn renderers_view(&self, slug: &str, online: bool) -> El<'static> {
        let list = self
            .configs
            .iter()
            .find(|c| c.slug == slug)
            .map(|c| c.renderers.as_slice())
            .unwrap_or_default();
        if list.is_empty() {
            return text(tr::profile_renderers_none()).size(11).color(style::FAINT).boxed();
        }
        let mut col: Column<El<'static>> = Column::new().spacing(8);
        for r in list {
            let mut head: iced::widget::Row<El<'static>> = row![
                text(if r.name.is_empty() { r.id.clone() } else { r.name.clone() })
                    .size(13)
                    .font(style::bold())
                    .boxed(),
                text(tr::renderer_kind(&r.id)).size(11).font(style::mono()).color(style::DIM).boxed(),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            let mut c: Column<El<'static>> = Column::new().spacing(4);
            if let Some(why) = &r.error {
                c = c.push(head.boxed());
                c = c.push(text(tr::renderer_broken(why)).size(11).color(style::RED).boxed());
                col = col.push(container(c).padding([8, 10]).width(Fill).style(style::card).boxed());
                continue;
            }
            head = head.push(space().width(Fill).boxed());
            let facts = [
                tr::renderer_content(&r.content),
                tr::renderer_events(&r.events),
            ]
            .into_iter()
            .chain(r.guide.then(tr::renderer_guide))
            .collect::<Vec<_>>()
            .join("  ·  ");
            head = head.push(text(facts).size(11).color(style::FAINT).boxed());
            c = c.push(head.boxed());
            if !r.description.is_empty() {
                c = c.push(text(r.description.clone()).size(12).color(style::TEXT).boxed());
            }
            if r.tools.is_empty() {
                c = c.push(text(tr::renderer_tools_none()).size(11).color(style::DIM).boxed());
            } else {
                for t in &r.tools {
                    let blocked = r.blocked.iter().any(|b| b == t);
                    let what = match t.as_str() {
                        "exec" => Some(tr::widget_feature_exec()),
                        "fs" => Some(tr::widget_feature_fs()),
                        "terminal" => Some(tr::widget_feature_terminal()),
                        "sessions" => Some(tr::widget_feature_sessions()),
                        _ => None,
                    };
                    let mut line: iced::widget::Row<El<'static>> =
                        row![text(t.clone()).size(12).font(style::mono()).boxed()]
                            .spacing(8)
                            .align_y(Alignment::Center);
                    if let Some(what) = what {
                        line = line.push(text(what).size(12).color(style::DIM).boxed());
                    }
                    line = line.push(space().width(Fill).boxed());
                    if blocked {
                        line = line.push(text(tr::widget_feature_blocked()).size(11).color(style::RED).boxed());
                    }
                    line = line.push(
                        button(text(if blocked { tr::widget_unblock() } else { tr::widget_block() }).size(11))
                            .padding([2, 8])
                            .style(style::secondary)
                            .on_press_maybe(online.then(|| {
                                Message::RendererBlock(slug.to_owned(), r.id.clone(), t.clone(), !blocked)
                            }))
                            .boxed(),
                    );
                    c = c.push(line.boxed());
                }
                c = c.push(text(tr::renderer_tools_note()).size(11).color(style::FAINT).boxed());
            }
            col = col.push(container(c).padding([8, 10]).width(Fill).style(style::card).boxed());
        }
        col.boxed()
    }

    /// Which features the providers pass on, per session mode (✓ native, ~ fallback, ✕ not).
    fn provider_support(&self) -> String {
        self.providers
            .iter()
            .filter(|p| p.caps.accounts)
            .map(|p| {
                let s = |x: Support| match x {
                    Support::Native => "✓",
                    Support::Fallback => "~",
                    Support::Unsupported => "✕",
                };
                tr::provider_support_modes(
                    &p.name,
                    &format!(
                        "{}{}{}",
                        s(p.caps.skills),
                        s(p.caps.mcp),
                        s(p.caps.instructions)
                    ),
                    &format!(
                        "{}{}{}",
                        s(p.caps.original_repo.skills),
                        s(p.caps.original_repo.mcp),
                        s(p.caps.original_repo.instructions)
                    ),
                )
            })
            .collect::<Vec<_>>()
            .join("   ")
    }

    /// Desk's "에이전트 추가" dialog: the new profile's kind (일반 / 봇) and name; the rest is set
    /// on the profile page.
    pub(crate) fn add_profile_card(&self) -> El<'_> {
        let f = &self.settings;
        let can = self.connected() && !f.busy && !f.cfg_name.trim().is_empty();
        let mut c = column![
            text(tr::profile_add()).size(18).font(style::bold()),
            crate::bot_profile_ui::kind_picker(f.cfg_bot),
            text_input(tr::configuration_name_placeholder(), &f.cfg_name)
                .id(CONFIG_NAME_ID)
                .on_input(Message::CfgName)
                .on_submit_maybe(can.then_some(Message::CfgAdd))
                .size(13)
                .padding([6, 8])
                .style(style::input),
        ]
        .spacing(12);
        if let Some(e) = &f.error {
            c = c.push(error_box(e));
        }
        c.push(
            row![
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press(Message::ProfileAdding(false)),
                button(text(tr::profile_add()).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(can.then_some(Message::CfgAdd)),
            ]
            .spacing(8)
            .boxed(),
        )
        .width(440)
        .boxed()
    }
}

/// A section of the profile: a card with its title (and an action on the right), a note, then
/// the content.
fn section<'a>(title: String, note: Option<String>, action: Option<El<'a>>, body: El<'a>) -> El<'a> {
    let mut head = iced::widget::Row::<El<'a>>::new()
        .push(text(title).size(15).font(style::bold()).boxed())
        .push(space().width(Fill).boxed())
        .align_y(Alignment::Center);
    if let Some(a) = action {
        head = head.push(a);
    }
    let mut c = Column::<El<'a>>::new().push(head.boxed()).spacing(10);
    if let Some(n) = note {
        c = c.push(text(n).size(11).color(style::DIM).boxed());
    }
    card(c.push(body).boxed())
}
