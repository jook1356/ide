//! The 에이전트 page (was 계정): the agent CLIs in a list beside the rail, the picked one on the
//! right with what the server found (version, path), its default login (the CLI's own config
//! home, which sessions without an account use: login and Meninx integration need no account)
//! and its accounts (`docs/agent-providers.md`, "UI").

use crate::pc::Pc;
use iced::widget::{Column, button, column, container, row, space, text, text_input};
use meninx_views::scroll;
use iced::{Alignment, Color, Element, Fill, Widget as _};
use meninx_client::{
    AccountInfo, AccountState, IntegrationAction as A, IntegrationInfo, IntegrationState as S, ProviderInfo,
};

use crate::app::{ServerApp, LoginKey, Message};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::style;
use crate::ui_state::Page;
use crate::view::{card, error_box, provider_glyph, svg_button, tip};

type El<'a> = Element<'a, Message>;

/// How far an agent is set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Readiness {
    /// Installed; logged in and integrated (as far as known), or it has accounts.
    Ready,
    /// Installed, but its default login is logged out or its integration is missing.
    Setup,
    /// Too old for Meninx.
    Old,
    /// Not found on the server.
    Missing,
}

impl Readiness {
    fn label(self) -> String {
        match self {
            Readiness::Ready => tr::agent_state_ready(),
            Readiness::Setup => tr::agent_state_setup(),
            Readiness::Old => tr::agent_state_old(),
            Readiness::Missing => tr::agent_state_missing(),
        }
    }

    fn color(self) -> Color {
        match self {
            Readiness::Ready => style::GREEN,
            Readiness::Setup => style::AMBER,
            Readiness::Old | Readiness::Missing => style::RED,
        }
    }
}

impl ServerApp {
    /// The agents the page lists: providers with a login, accounts or an integration (not the
    /// plain shell).
    pub(crate) fn agents(&self) -> impl Iterator<Item = &ProviderInfo> {
        self.providers
            .iter()
            .filter(|p| p.caps.accounts || p.caps.login || p.caps.integration)
    }

    /// The picked agent; none picked (or gone): the first that needs setting up, else the first
    /// installed one, else the first.
    pub(crate) fn agent_shown(&self) -> Option<&ProviderInfo> {
        let sel = self.settings.agent_sel.as_deref();
        self.agents()
            .find(|p| Some(p.id.as_str()) == sel)
            .or_else(|| self.agents().find(|p| self.readiness(p) == Readiness::Setup))
            .or_else(|| self.agents().find(|p| p.detection.usable))
            .or_else(|| self.agents().next())
    }

    /// The last status check of a login: `None` not asked, `Some(None)` checking.
    fn login_state(&self, key: &LoginKey) -> Option<Option<AccountState>> {
        self.settings
            .acct_status
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, s)| *s)
    }

    /// The integration of a login: `None` not asked, `Some(None)` checking.
    fn login_integration(&self, key: &LoginKey) -> Option<Option<&IntegrationInfo>> {
        self.settings
            .acct_integration
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, i)| i.as_ref())
    }

    pub(crate) fn readiness(&self, p: &ProviderInfo) -> Readiness {
        if !p.detection.usable {
            return if p.detection.path.is_some() { Readiness::Old } else { Readiness::Missing };
        }
        // With accounts the default login is optional.
        if self.accounts.iter().any(|a| a.provider == p.id) {
            return Readiness::Ready;
        }
        let key = (p.id.clone(), None);
        let logged_out = p.caps.login && self.login_state(&key) == Some(Some(AccountState::LoggedOut));
        let unintegrated = p.caps.integration
            && self
                .login_integration(&key)
                .flatten()
                .is_some_and(|i| matches!(i.state, S::Missing | S::Outdated));
        if logged_out || unintegrated { Readiness::Setup } else { Readiness::Ready }
    }

    /// The 에이전트 page: the list beside the rail (hidden with the rail button) and the picked agent.
    pub(crate) fn agents_page<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let page = self.agent_view(pc);
        if !pc.prefs.sessions_open {
            return page;
        }
        row![self.agent_list(pc), self.list_handle(pc), page].height(Fill).boxed()
    }

    fn agent_list<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let head = row![
            text(tr::nav_agents()).size(13).font(style::bold()),
            space().width(Fill),
            tip(
                button(icons::icon(Icon::Refresh, 16.0, style::DIM))
                    .padding(4)
                    .style(style::icon)
                    .on_press_maybe(
                        (self.connected() && !self.settings.agents_checking).then_some(Message::AgentsRecheck)
                    )
                    .boxed(),
                tr::agents_recheck_tooltip(),
            ),
            tip(
                button(icons::icon(Icon::SidebarCollapse, 16.0, style::DIM))
                    .padding(4)
                    .style(style::icon)
                    .on_press(Message::Page(Page::Agents))
                    .boxed(),
                tr::agents_hide(),
            ),
        ]
        .align_y(Alignment::Center);
        let shown = self.agent_shown().map(|p| p.id.as_str());
        let mut list: Column<El<'_>> = Column::new().spacing(2);
        // Installed agents first, then the ones the server did not find.
        let (installed, missing): (Vec<&ProviderInfo>, Vec<&ProviderInfo>) =
            self.agents().partition(|p| p.detection.path.is_some());
        for p in &installed {
            list = list.push(self.agent_row(p, shown == Some(p.id.as_str())));
        }
        if !missing.is_empty() {
            list = list.push(
                container(text(tr::agents_not_installed()).size(11).color(style::DIM))
                    .padding(iced::Padding {
                        top: 10.0,
                        bottom: 2.0,
                        left: 4.0,
                        right: 4.0,
                    })
                    .boxed(),
            );
            for p in &missing {
                list = list.push(self.agent_row(p, shown == Some(p.id.as_str())));
            }
        }
        if installed.is_empty() && missing.is_empty() {
            list = list.push(text(tr::agents_none()).size(12).color(style::DIM).boxed());
        }
        container(column![head, scroll(list).height(Fill)].spacing(10).padding(10))
            .width(self.list_w(pc))
            .height(Fill)
            .style(style::bg(style::SIDEBAR))
            .boxed()
    }

    /// A list row: glyph, name, version (or state) and a state dot.
    fn agent_row<'a>(&'a self, p: &'a ProviderInfo, selected: bool) -> El<'a> {
        let (g, gc) = provider_glyph(self, &p.id);
        let ready = self.readiness(p);
        let count = self.accounts.iter().filter(|a| a.provider == p.id).count();
        let sub = match (&p.detection.version, ready) {
            (_, Readiness::Missing) => ready.label(),
            (Some(v), Readiness::Ready) if count > 0 => {
                format!("{} · {}", tr::agent_version(v), tr::agent_accounts_count(count as i64))
            }
            (Some(v), _) => format!("{} · {}", tr::agent_version(v), ready.label()),
            (None, _) => ready.label(),
        };
        let faded = ready == Readiness::Missing;
        button(
            row![
                container(text(g).size(15).color(if faded { style::FAINT } else { gc }))
                    .center_x(22),
                column![
                    text(p.name.as_str())
                        .size(13)
                        .color(if faded { style::DIM } else { style::TEXT })
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::End),
                    text(sub)
                        .size(11)
                        .color(style::DIM)
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::End),
                ]
                .spacing(1)
                .width(Fill),
                container(space().width(7).height(7)).style(style::dot(ready.color())),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Fill)
        .padding([6, 8])
        .style(style::row(selected))
        .on_press(Message::AgentSelect(p.id.clone()))
        .boxed()
    }

    /// The picked agent: what the server found, its default login and its accounts.
    fn agent_view<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let online = self.connected();
        let f = &self.settings;
        let mut c = Column::<El<'_>>::new().spacing(20);
        let Some(p) = self.agent_shown() else {
            c = c.push(
                container(text(tr::nav_agents()).size(22).font(style::bold()))
                    .height(40)
                    .align_y(Alignment::Center)
                    .boxed(),
            );
            if let Some(e) = &f.error {
                c = c.push(error_box(e));
            }
            c = c.push(text(tr::agents_none()).size(13).color(style::DIM).boxed());
            return self.page_frame(pc, c);
        };
        let ready = self.readiness(p);
        let (g, gc) = provider_glyph(self, &p.id);
        let d = &p.detection;
        let mut meta: Vec<String> = Vec::new();
        if let Some(v) = &d.version {
            meta.push(tr::agent_version(v));
        }
        if let Some(path) = &d.path {
            meta.push(path.clone());
        }
        if let Some(m) = &d.min_version {
            meta.push(tr::agent_min_version(m));
        }
        let recheck = button(text(tr::agents_recheck()).size(12))
            .padding([5, 12])
            .style(style::secondary)
            .on_press_maybe((online && !f.agents_checking).then_some(Message::AgentsRecheck));
        c = c.push(
            row![
                container(text(g).size(26).color(gc)).center_x(36),
                column![
                    text(p.name.as_str())
                        .size(22)
                        .font(style::bold())
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::End),
                    text(meta.join(" · "))
                        .size(12)
                        .font(style::mono())
                        .color(style::DIM)
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::End),
                ]
                .spacing(2)
                .width(Fill),
                container(text(ready.label()).size(11))
                    .padding([2, 10])
                    .style(style::pill(ready.color())),
                tip(recheck.boxed(), tr::agents_recheck_tooltip()),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .boxed(),
        );
        if let Some(e) = &f.error {
            c = c.push(error_box(e));
        }
        if !d.usable {
            let msg = match (&d.version, &d.min_version) {
                (Some(v), Some(m)) if d.path.is_some() => tr::agent_too_old(v, m),
                _ => tr::agent_not_found(),
            };
            let mut warn = column![text(msg).size(13)].spacing(6);
            if let Some(e) = &d.error {
                warn = warn.push(text(e.as_str()).size(11).font(style::mono()).boxed());
            }
            c = c.push(
                container(warn)
                    .padding(12)
                    .width(Fill)
                    .style(style::warn_box)
                    .boxed(),
            );
        }
        if p.caps.login || p.caps.integration {
            c = c.push(card(self.default_login_section(p, online && d.usable)));
        }
        if p.caps.accounts {
            c = c.push(card(self.agent_accounts_section(p, online)));
        }
        self.page_frame(pc, c)
    }

    /// The default login: the CLI's own config home, as sessions without an account use it.
    /// Its first-time setup: CLI found, logged in, Meninx integration installed.
    fn default_login_section<'a>(&'a self, p: &'a ProviderInfo, can: bool) -> El<'a> {
        let key: LoginKey = (p.id.clone(), None);
        let mut col = column![
            text(tr::account_default()).size(14).font(style::bold()),
            text(tr::agent_default_note()).size(12).color(style::DIM),
        ]
        .spacing(8);
        // 1. The CLI.
        let (cli_icon, cli_text) = match &p.detection.version {
            Some(v) if p.detection.usable => (step_ok(), format!("{} · {}", tr::agent_step_cli(), tr::agent_version(v))),
            _ => (step_bad(), self.readiness(p).label()),
        };
        col = col.push(step_row(cli_icon, text(cli_text).size(13).boxed(), Vec::new()));
        // 2. The login.
        if p.caps.login {
            let state = self.login_state(&key);
            let icon = match state {
                Some(Some(AccountState::LoggedIn)) => step_ok(),
                Some(Some(AccountState::LoggedOut)) => step_todo(),
                _ => step_unknown(),
            };
            let label = row![
                text(tr::agent_step_login()).size(13),
                text(status_text(state)).size(12).color(style::DIM),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed();
            let logged_out = state == Some(Some(AccountState::LoggedOut));
            let buttons = vec![
                small_button(tr::account_check(), false, can.then(|| Message::AcctStatus(p.id.clone(), None))),
                small_button(
                    tr::account_login(),
                    logged_out,
                    (can && !self.settings.busy).then(|| Message::AcctLogin(p.id.clone(), None)),
                ),
            ];
            col = col.push(step_row(icon, label, buttons));
        }
        // 3. The Meninx integration.
        if p.caps.integration {
            let info = self.login_integration(&key);
            let icon = match info {
                Some(Some(i)) if matches!(i.state, S::Installed | S::NotNeeded) => step_ok(),
                Some(Some(_)) => step_todo(),
                _ => step_unknown(),
            };
            let (label, button) = self.integration_controls(&key, can);
            col = col.push(step_row(icon, label, button.into_iter().collect()));
            if let Some(hint) = self.approve_hint(&key, p) {
                col = col.push(hint);
            }
        }
        col.boxed()
    }

    /// The agent's accounts (rename, delete, status, login, integration) and the add row.
    fn agent_accounts_section<'a>(&'a self, p: &'a ProviderInfo, online: bool) -> El<'a> {
        let f = &self.settings;
        let mut list: Column<El<'_>> = Column::new().spacing(4);
        let mut any = false;
        for a in self.accounts.iter().filter(|a| a.provider == p.id) {
            any = true;
            list = list.push(self.account_row(p, a, online));
        }
        if !any {
            list = list.push(text(tr::agent_accounts_none()).size(12).color(style::DIM).boxed());
        }
        column![
            row![
                icons::icon(Icon::Key, 16.0, style::DIM),
                text(tr::agent_accounts_title()).size(14).font(style::bold()),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(tr::accounts_note()).size(12).color(style::DIM),
            list,
            row![
                text_input(tr::account_name_placeholder(), &f.acct_name)
                    .on_input(Message::AcctName)
                    .on_submit(Message::AcctAdd)
                    .size(13)
                    .padding([5, 8])
                    .style(style::input)
                    .width(Fill),
                button(text(tr::account_add()).size(13))
                    .padding([5, 12])
                    .style(style::secondary)
                    .on_press_maybe((online && !f.busy).then_some(Message::AcctAdd)),
            ]
            .spacing(6),
        ]
        .spacing(8)
        .boxed()
    }

    fn account_row<'a>(&'a self, p: &'a ProviderInfo, a: &'a AccountInfo, online: bool) -> El<'a> {
        let f = &self.settings;
        let key: LoginKey = (a.provider.clone(), Some(a.slug.clone()));
        let row_el: El<'_> = match &f.acct_renaming {
            Some((pr, sl, new)) if *pr == a.provider && *sl == a.slug => row![
                text_input(tr::account_name_placeholder(), new)
                    .on_input(Message::AcctRenameInput)
                    .on_submit(Message::AcctRenameCommit)
                    .size(13)
                    .padding([4, 8])
                    .style(style::input)
                    .width(Fill),
                button(text(tr::save()).size(12))
                    .padding([4, 10])
                    .style(style::primary)
                    .on_press_maybe(online.then_some(Message::AcctRenameCommit)),
            ]
            .spacing(6)
            .boxed(),
            _ => {
                let slug = Some(a.slug.clone());
                let (integration, integration_button) = if p.caps.integration {
                    self.integration_controls(&key, online)
                } else {
                    (space().width(0).boxed(), None)
                };
                row![
                    text(a.name.as_str())
                        .size(13)
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::End),
                    text(status_text(self.login_state(&key))).size(11).color(style::DIM),
                    space().width(Fill),
                    integration,
                    integration_button,
                    small_button(
                        tr::account_check(),
                        false,
                        online.then(|| Message::AcctStatus(a.provider.clone(), slug.clone())),
                    ),
                    small_button(
                        tr::account_login(),
                        false,
                        (online && p.caps.login && !f.busy)
                            .then(|| Message::AcctLogin(a.provider.clone(), slug.clone())),
                    ),
                    svg_button(
                        Icon::Pencil,
                        style::DIM,
                        online.then(|| Message::AcctStartRename(a.provider.clone(), a.slug.clone())),
                        tr::rename()
                    ),
                    svg_button(
                        Icon::Trash,
                        style::DIM,
                        online.then(|| Message::AcctDelete(a.provider.clone(), a.slug.clone())),
                        tr::account_delete_tooltip()
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .boxed()
            }
        };
        let row_el: El<'_> = match self.approve_hint(&key, p) {
            Some(hint) => column![row_el, hint].spacing(4).boxed(),
            None => row_el,
        };
        container(row_el)
            .padding([4, 8])
            .style(style::bg(style::HEADER))
            .boxed()
    }

    /// A login's integration state (text) and its install / update / remove button
    /// (`docs/agent-bridge.md`, "Account integration").
    fn integration_controls(&self, key: &LoginKey, can: bool) -> (El<'static>, Option<El<'static>>) {
        let (label, action, button_label) = match self.login_integration(key) {
            None | Some(None) => (tr::integration_checking(), None, None),
            Some(Some(i)) => match i.state {
                S::NotNeeded => (tr::integration_not_needed(), None, None),
                S::Missing => (tr::integration_missing(), Some(A::Install), Some(tr::integration_install())),
                S::Outdated => (tr::integration_outdated(), Some(A::Install), Some(tr::integration_update())),
                S::Installed => (tr::integration_installed(), Some(A::Uninstall), Some(tr::integration_uninstall())),
            },
        };
        let label = text(label).size(12).color(style::DIM).boxed();
        let button = action.zip(button_label).map(|(action, bl)| {
            let (provider, slug) = key.clone();
            tip(
                small_button(
                    bl,
                    action == A::Install,
                    can.then(|| Message::AcctIntegration(provider, slug, action)),
                ),
                tr::integration_tooltip(),
            )
        });
        (label, button)
    }

    /// After an install: how to approve the hooks in the CLI.
    fn approve_hint(&self, key: &LoginKey, p: &ProviderInfo) -> Option<El<'static>> {
        let cmd = self
            .login_integration(key)
            .flatten()
            .filter(|i| i.state == S::Installed)
            .and_then(|i| i.approve_with.clone())?;
        Some(text(tr::integration_approve(&p.name, &cmd)).size(11).color(style::AMBER).boxed())
    }
}

/// A login's status word (empty before it was asked).
fn status_text(state: Option<Option<AccountState>>) -> String {
    match state {
        None => String::new(),
        Some(None) => tr::account_status_checking(),
        Some(Some(AccountState::LoggedIn)) => tr::account_logged_in(),
        Some(Some(AccountState::LoggedOut)) => tr::account_logged_out(),
        Some(Some(AccountState::Unknown)) => tr::account_status_unknown(),
    }
}

fn small_button(label: String, primary: bool, msg: Option<Message>) -> El<'static> {
    button(text(label).size(11))
        .padding([3, 8])
        .style(if primary { style::primary } else { style::secondary })
        .on_press_maybe(msg)
        .boxed()
}

/// A setup step: its state icon, what it is, its buttons.
fn step_row(icon: El<'static>, label: El<'static>, buttons: Vec<El<'static>>) -> El<'static> {
    let mut r = row![icon, container(label).width(Fill)].spacing(10).align_y(Alignment::Center);
    for b in buttons {
        r = r.push(b);
    }
    container(r).padding([6, 8]).style(style::bg(style::HEADER)).boxed()
}

fn step_ok() -> El<'static> {
    icons::icon(Icon::CircleCheck, 16.0, style::GREEN)
}

fn step_todo() -> El<'static> {
    icons::icon(Icon::AlertTriangle, 16.0, style::AMBER)
}

fn step_bad() -> El<'static> {
    icons::icon(Icon::CircleX, 16.0, style::RED)
}

fn step_unknown() -> El<'static> {
    icons::icon(Icon::InfoCircle, 16.0, style::FAINT)
}
