//! Window layout: navigation rail | page, where the work page is session list | terminal |
//! divider | detail; other pages (agents, configurations, repos, settings) cover the work page,
//! which stays in the widget tree. Modal dialogs on top.

use crate::pc::Pc;
use iced::widget::{
    Column, Row, button, checkbox, column, container, mouse_area, opaque, pick_list,
    popover, responsive,
    row, scrollable, space, stack, text, text_input, tooltip,
};
use meninx_views::scroll;
use iced::{Alignment, Color, Element, Fill, FillPortion, Length, Widget as _, mouse};
use meninx_client::BrowseEntry;

use meninx_term::TerminalView;

use crate::app::{
    ALL_CONFIGURATIONS, ServerApp, Choice, Conn, DIVIDER_W, Live, Message,
    Modal, NEW_TITLE_ID, NewForm, PICK_LIST_ID, PICK_PATH_ID, PickRootForm, QuickForm, RAIL_W,
    RunState, SessionReposForm, SettingsForm, SortChange,
    TERM_ID,
};
use crate::i18n::{self, tr};
use crate::list_edit::ListKind;
use crate::icons::{self, Icon};
use crate::new_session_repos;
use crate::session_sort::{SortDir, SortItem, SortKey};
use crate::style;
use crate::ui_state::{BOT_GROUP, LOGIN_GROUP, Page, SESSION_GROUP, SettingsTab};

type El<'a> = Element<'a, Message>;

/// Most the new-session dialog's repo list grows to (about eight rows) before it scrolls.
pub(crate) const REPO_LIST_MAX_H: f32 = 232.0;

// Symbols (Segoe UI Symbol / system fallback fonts on Windows).
// U+25B8: U+25B6 would get the emoji presentation from Segoe UI Emoji.
const I_PLAY: &str = "▸";
const I_RESTART: &str = "↻";
const I_DOT: &str = "●";

/// Icon and colour of a provider (from the server's provider list).
pub fn provider_glyph(app: &ServerApp, id: &str) -> (String, Color) {
    match app.provider(id) {
        Some(p) => (
            p.glyph.clone(),
            p.color.map_or(style::DIM, |c| {
                Color::from_rgb8((c >> 16) as u8, (c >> 8) as u8, c as u8)
            }),
        ),
        None => ("●".into(), style::DIM),
    }
}

/// As wide as the content, but never more than the room a row leaves after its fixed-size
/// siblings (iced's `Length::Fluid(Constraint::Max)`; `iced::length` is not re-exported, and
/// stacking `Fit` onto a max-bounded `Fill` yields exactly that length).
pub(crate) fn fit_up_to_room() -> Length {
    Length::Fit.stack(Length::Fill.max(f32::INFINITY))
}

/// The session header's side padding, and the least room it keeps for the folder path when it
/// shows the branch and the folder.
const HEADER_PAD_X: f32 = 10.0;
const HEADER_MIN_ROOT: f32 = 40.0;
/// The session header's side panel toggle: its icon and the button's width.
const SIDE_TOGGLE_ICON: f32 = 14.0;
const SIDE_TOGGLE_W: f32 = SIDE_TOGGLE_ICON + 14.0;

/// About how wide `s` is at `size` (Hangul and other wide characters a full em, the rest a bit
/// over half): enough to tell whether a header line fits.
pub(crate) fn label_width(s: &str, size: f32) -> f32 {
    s.chars()
        .map(|c| if c.is_ascii() { 0.6 } else { 1.0 })
        .sum::<f32>()
        * size
}

/// About how wide a header button (`padding([2, 8])`, 12 px label) is.
pub(crate) fn button_width(label: &str) -> f32 {
    label_width(label, 12.0) + 16.0
}

pub(crate) fn tip<'a>(content: impl Into<El<'a>>, label: String) -> El<'a> {
    tip_el(content, text(label).size(12).boxed())
}

/// [`tip`] with any element as its body (several lines, colours).
pub(crate) fn tip_el<'a>(content: impl Into<El<'a>>, body: El<'a>) -> El<'a> {
    // A tooltip takes no clicks: composited over a page it leaves them to the page.
    tooltip(content.into(), meninx_web::no_input(container(body).padding([3, 7]).style(style::modal_card)))
        .position(tooltip::Position::Bottom)
        .boxed()
}

/// Close (X) button with a tooltip: a vector X, since the ✕ glyph's font metrics sit it above
/// the centre of its row.
pub(crate) fn close_button<'a>(msg: Message, label: String) -> El<'a> {
    tip(
        button(icons::icon(Icon::X, 13.0, style::DIM))
            .padding(4)
            .style(style::icon)
            .on_press(msg)
            .boxed(),
        label,
    )
}

/// The side of [`svg_button`]'s square and of its icon.
pub(crate) const SVG_BUTTON: f32 = 24.0;
pub(crate) const SVG_BUTTON_ICON: f32 = 16.0;

/// An icon button with a tooltip: a Tabler icon in `color` (dimmer while disabled), centred in a
/// square: glyphs sat above or below the header's centre on the font's baseline.
pub(crate) fn svg_button<'a>(icon: Icon, color: Color, msg: Option<Message>, label: String) -> El<'a> {
    let color = if msg.is_some() { color } else { style::FAINT };
    let b = button(container(icons::icon(icon, SVG_BUTTON_ICON, color)).center(SVG_BUTTON))
        .padding(0)
        .style(style::icon)
        .on_press_maybe(msg);
    tip(b.boxed(), label)
}

pub(crate) fn label<'a>(s: String) -> El<'a> {
    text(s).size(11).color(style::DIM).boxed()
}

/// A section of a page in a bordered card (Hermes Desk's `Paper withBorder p="md"`).
pub(crate) fn card(content: El<'_>) -> El<'_> {
    container(content)
        .padding(16)
        .width(Fill)
        .style(style::card)
        .boxed()
}

/// Frame of a server-side folder list (new-session browser, repos page picker).
fn browser_frame(content: El<'_>) -> El<'_> {
    container(content)
        .padding(8)
        .width(Fill)
        .style(|_| container::Style {
            background: Some(style::SIDEBAR.into()),
            border: iced::Border {
                color: style::BORDER,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        })
        .boxed()
}

/// One folder of a server-side folder list: folder icon, name, optional tag (e.g. home) and
/// a `git` badge for repositories.
fn folder_entry_row(e: &BrowseEntry, tag: Option<String>) -> El<'_> {
    let icon: El<'_> = if e.is_file {
        meninx_views::icons::file_icon(e.name.as_str())
    } else {
        meninx_views::icons::folder_icon(e.name.as_str(), false)
    };
    let mut r = row![
        icon,
        text(e.name.as_str())
            .size(12)
            .width(Fill)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some(t) = tag {
        r = r.push(text(t).size(11).color(style::DIM).boxed());
    }
    if e.is_git_repo {
        r = r.push(tip(
            container(text("git").size(10).font(style::bold()).color(style::GREEN))
                .padding([0, 5])
                .style(|_| container::Style {
                    border: iced::Border {
                        color: style::GREEN,
                        width: 1.0,
                        radius: 3.0.into(),
                    },
                    ..Default::default()
                })
                .boxed(),
            tr::browse_git(),
        ));
    }
    r.boxed()
}

/// What a session list row shows besides the session (`ServerApp::row_note`).
#[derive(Debug, Default)]
pub(crate) struct RowNote {
    /// The profile's name, at the end of the second line.
    profile: Option<String>,
    /// Only listed as a parent of a session of the picked profile: dimmed.
    context: bool,
}

/// What the session list sorts a session by; `profile`: the rank of its family root's profile.
fn sort_item(l: &Live, profile: usize) -> SortItem<'_> {
    SortItem {
        profile,
        name: l.info.title.as_str(),
        updated: l.info.last_active,
        created: l.info.created_at,
        // Hermes Desk's 실행·응답 상태: what needs attention first.
        activity: match l.state {
            RunState::Failed => 0,
            RunState::Running => 1,
            RunState::Starting => 2,
            RunState::Exited(_) => 3,
            RunState::Stopped => 4,
        },
    }
}

fn sort_key_label(key: SortKey) -> String {
    match key {
        SortKey::Name => tr::sort_key_name(),
        SortKey::Updated => tr::sort_key_updated(),
        SortKey::Created => tr::sort_key_created(),
        SortKey::Activity => tr::sort_key_activity(),
        SortKey::Profile => tr::sort_key_profile(),
    }
}

/// Hermes Desk's `AgentDivider`: "▾ name ───── 3", folding the group's rows on click.
/// Desk's `session-archive-toggle`: "보관함" with its count, folding the group's archived rows.
fn archive_toggle<'a>(key: String, count: usize, open: bool) -> El<'a> {
    let body = row![
        icons::icon(
            if open { Icon::ChevronDown } else { Icon::ChevronRight },
            12.0,
            style::DIM
        ),
        icons::icon(Icon::Archive, 14.0, style::DIM),
        text(tr::archive_label())
            .size(11)
            .color(style::DIM)
            .width(Fill),
        text(count.to_string()).size(11).color(style::FAINT),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let b = button(body)
        .padding([4, 6])
        .width(Fill)
        .style(style::row(false))
        .on_press(Message::ToggleArchiveOpen(key));
    tip(
        b.boxed(),
        if open {
            tr::archive_fold()
        } else {
            tr::archive_unfold()
        },
    )
}

/// `lead`: edit mode's check box for the block, before the divider.
fn group_divider<'a>(
    key: String,
    name: String,
    count: usize,
    folded: bool,
    lead: Option<El<'a>>,
) -> El<'a> {
    let tooltip = if folded {
        tr::group_unfold(&name)
    } else {
        tr::group_fold(&name)
    };
    let body = row![
        text(if folded { "▸" } else { "▾" })
            .size(11)
            .color(style::DIM)
            .width(10),
        text(name)
            .size(11)
            .font(style::bold())
            .color(style::DIM)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End),
        container(container(space()).width(Fill).height(1).style(style::bg(style::BORDER)))
            .width(Fill)
            .padding(iced::Padding {
                left: 4.0,
                right: 4.0,
                ..iced::Padding::ZERO
            }),
        text(count.to_string()).size(11).color(style::FAINT),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let b = button(body)
        .padding(iced::Padding {
            top: 8.0,
            bottom: 3.0,
            left: 4.0,
            right: 6.0,
        })
        .width(Fill)
        .style(style::divider)
        .on_press(Message::ToggleGroupFold(key));
    let b = tip(b.boxed(), tooltip);
    match lead {
        Some(lead) => row![
            container(lead).padding(iced::Padding {
                top: 5.0,
                left: 4.0,
                ..iced::Padding::ZERO
            }),
            b
        ]
        .align_y(Alignment::Center)
        .boxed(),
        None => b,
    }
}

pub(crate) fn error_box<'a>(e: &'a str) -> El<'a> {
    container(text(e).size(12))
        .padding(8)
        .width(Fill)
        .style(style::error_box)
        .boxed()
}

/// A pick list's divider (`new_session_repos::split_pinned`): a faint label and a line, above
/// the pinned rows (선택됨) and between them and the rest (다른 레포 / 다른 세션).
pub(crate) fn pick_divider<'a>(label: String) -> El<'a> {
    row![
        text(label).size(11).color(style::FAINT),
        iced::widget::rule::horizontal(1),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .boxed()
}

/// A pick list's rows: the pinned ones under a 선택됨 divider, then the rest under `other`
/// (a plain list when nothing is pinned). `none` shows when the search (`filtering`) leaves no
/// other row, or when there is no row at all.
pub(crate) fn pick_rows<'a>(
    top: Vec<El<'a>>,
    rest: Vec<El<'a>>,
    other: String,
    none: String,
    filtering: bool,
) -> Column<El<'a>> {
    let mut list: Column<El<'a>> = Column::new().spacing(3);
    let pinned = !top.is_empty();
    let empty = rest.is_empty() && (filtering || !pinned);
    if pinned {
        list = list.push(pick_divider(tr::pick_picked())).extend(top);
        if !rest.is_empty() || empty {
            list = list.push(pick_divider(other));
        }
    }
    if empty {
        list = list.push(text(none).size(12).color(style::DIM).boxed());
    }
    list.extend(rest)
}

impl ServerApp {
    /// This server's part of the app window: the work page, or the page picked in the rail over
    /// it. The frame around it (title bar, rail, footer, notices) is the app's (`chrome.rs`).
    pub fn content<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        // The session list's slot keeps its place when hidden (same child count), so the
        // terminal and the detail area keep their widget state.
        let (list, list_border): (El<'_>, El<'_>) = if pc.prefs.sessions_open {
            (self.sidebar(pc), self.list_handle(pc))
        } else {
            (space().width(0).boxed(), space().width(0).boxed())
        };
        let work = row![
            list,
            list_border,
            self.centre(pc),
            self.divider(pc),
            self.detail_area(pc),
            self.side_area(pc),
        ]
        .height(Fill);
        // Other pages cover the work page (like Hermes Desk, which keeps it mounted).
        let page: El<'_> = if self.on_work_page(pc) {
            space().boxed()
        } else {
            // Opaque over the whole work page: composited, its browser windows hide.
            meninx_web::hiding_web(opaque(self.page_view(pc))).into()
        };
        // Items or a window dragged here while the pane is folded (`detail_drag.rs`).
        let strip = self.drop_strip(pc).unwrap_or_else(|| space().boxed());
        stack![work, page, strip].width(Fill).height(Fill).boxed()
    }

    /// `msg` if connected (server actions are disabled while disconnected).
    fn when_connected(&self, msg: Message) -> Option<Message> {
        self.connected().then_some(msg)
    }

    /// Text of the footer's server indicator: target, state and (connected) server version.
    pub fn server_tooltip(&self) -> String {
        let target = self.server_label();
        match &self.conn {
            Conn::Connected(w) => {
                tr::rail_server_version(&target, &tr::conn_state_connected(), &w.server_version)
            }
            Conn::Connecting => tr::rail_server(&target, &tr::conn_state_connecting()),
            Conn::Reconnecting => tr::rail_server(&target, &tr::conn_state_reconnecting()),
            Conn::Disconnected(_) => tr::rail_server(&target, &tr::conn_state_disconnected()),
            Conn::Stopped => tr::rail_server(&target, &tr::server_state_stopped()),
        }
    }

    /// Colour of the connection: green connected, amber (re)connecting, red disconnected, faint
    /// stopped.
    pub(crate) fn conn_color(&self) -> Color {
        match &self.conn {
            Conn::Connected(_) => style::GREEN,
            Conn::Connecting | Conn::Reconnecting => style::AMBER,
            Conn::Disconnected(_) => style::RED,
            Conn::Stopped => style::FAINT,
        }
    }

    // ------------------------------------------------------------------ sidebar

    fn sidebar<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        // Hermes Desk's agent select: 전체 (every configuration) or one configuration.
        let mut configs = vec![Choice {
            key: ALL_CONFIGURATIONS.to_owned(),
            label: tr::configurations_all(),
        }];
        configs.extend(self.config_choices());
        let current = if pc.prefs.sessions_all {
            ALL_CONFIGURATIONS.to_owned()
        } else {
            self.current_configuration()
        };
        let selected = configs.iter().find(|c| c.key == current).cloned();
        let profile = row![
            label(tr::configuration_label()),
            space().width(8),
            pick_list(selected, configs, |c: &Choice| c.label.clone())
                .on_select(|c: Choice| Message::ConfigurationPicked(c.key))
                .text_size(13)
                .padding([4, 8])
                .width(Fill),
        ]
        .align_y(Alignment::Center);
        let sessions_header = row![
            // The whole list (bots, sessions, login terminals): the page's name.
            text(tr::nav_work()).size(13).font(style::bold()),
            space().width(Fill),
            // Every session's branch badge checked again now (Desk's 새로고침).
            tip(
                button(icons::icon(
                    Icon::Refresh,
                    16.0,
                    if self.connected() { style::DIM } else { style::FAINT },
                ))
                .padding(3)
                .style(style::icon)
                .on_press_maybe(self.when_connected(Message::BranchRefresh))
                .boxed(),
                tr::branch_refresh_tooltip(),
            ),
            self.sort_control(pc),
            self.edit_toggle(),
            // Sized like the sort and edit buttons beside it.
            tip(
                button(icons::icon(
                    Icon::Plus,
                    16.0,
                    if self.connected() { style::DIM } else { style::FAINT },
                ))
                .padding(3)
                .style(style::icon)
                .on_press_maybe(self.when_connected(Message::OpenNew))
                .boxed(),
                tr::new_session(),
            ),
        ]
        .spacing(2)
        .align_y(Alignment::Center);

        let mut list: Column<El<'_>> = Column::new().spacing(2);
        list = list.push(self.bots_section(pc));
        for (key, name, members) in self.sidebar_groups(pc) {
            let folded = !key.is_empty() && self.ui.folded_groups.contains(&key);
            // The sessions block shows even when empty (as the bots'), saying so.
            let empty = members.is_empty();
            // Desk: each block is its live rows, then its 보관함 (archived rows, folded by default).
            let (archived, members): (Vec<&Live>, Vec<&Live>) =
                members.into_iter().partition(|l| l.info.archived);
            if !key.is_empty() {
                let lead = self.session_edit.on.then(|| {
                    let all: Vec<&Live> = members.iter().chain(archived.iter()).copied().collect();
                    self.edit_group_box(&key, &all)
                });
                list = list.push(group_divider(key.clone(), name, members.len(), folded, lead));
            }
            if !folded && empty && self.loaded {
                list = list.push(
                    container(text(tr::no_sessions()).size(12).color(style::DIM))
                        .padding([4, 4])
                        .boxed(),
                );
            }
            if !folded {
                // Children under their parent (docs/session-family.md).
                for (l, depth) in self.family_order(members) {
                    list = list.push(self.session_row(l, depth, self.row_note(pc, l)));
                }
                if !archived.is_empty() {
                    let open = self.ui.archive_open.contains(&key);
                    list = list.push(archive_toggle(key, archived.len(), open));
                    if open {
                        for (l, depth) in self.family_order(archived) {
                            list = list.push(self.session_row(l, depth, self.row_note(pc, l)));
                        }
                    }
                }
            }
        }

        let mut top = column![sessions_header, profile].spacing(10);
        if self.session_edit.on {
            top = top.push(self.edit_bar(pc));
        }
        // The list runs to the panel's right edge: its scrollbar sits there, in the room the
        // list keeps on its right (no gap beside the bar, no bar over the rows).
        let list = container(list).padding(iced::Padding {
            right: meninx_views::BAR_ROOM,
            ..iced::Padding::ZERO
        });
        let col = column![
            container(top).padding(iced::Padding {
                right: 10.0,
                ..iced::Padding::ZERO
            }),
            scroll(list).height(Fill),
        ]
        .spacing(10)
        .padding(iced::Padding {
            top: 10.0,
            right: 0.0,
            bottom: 10.0,
            left: 10.0,
        });
        container(col)
            .width(self.list_w(pc))
            .height(Fill)
            .style(style::bg(style::SIDEBAR))
            .boxed()
    }

    /// The session / profile list's right edge: a 1 px border that drags the list's width
    /// (like the side panel's left edge).
    pub(crate) fn list_handle<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let color = if pc.drag.list {
            style::ACCENT
        } else {
            style::BORDER
        };
        mouse_area(
            container(
                container(space())
                    .width(1)
                    .height(Fill)
                    .style(style::bg(color)),
            )
            .center_x(DIVIDER_W)
            .height(Fill)
            .style(style::bg(style::SIDEBAR)),
        )
        .on_press(Message::ListResizePressed)
        .interaction(mouse::Interaction::ResizingHorizontally)
        .boxed()
    }

    /// Orca's sidebar Bots (`docs/bots.md`): a foldable 봇 block above the sessions (bots are made
    /// on the profiles page); each bot followed by its workers (and their children), indented.
    fn bots_section<'a>(&'a self, pc: &'a Pc) -> El<'a> {
        let mut bots: Vec<&Live> = self
            .sessions
            .iter()
            .filter(|l| {
                l.info.mode == meninx_client::SessionMode::Bot && !self.deleting.contains(&l.info.id)
            })
            .collect();
        crate::session_sort::sort_by(&mut bots, &pc.prefs.session_sort, |l| {
            sort_item(l, self.family_profile_rank(l))
        });
        bots.sort_by_key(|l| !l.info.pinned);
        let folded = self.ui.folded_groups.contains(BOT_GROUP);
        let mut col: Column<El<'_>> = Column::new()
            .spacing(2)
            .push(group_divider(BOT_GROUP.to_owned(), tr::bots_label(), bots.len(), folded, None));
        if folded {
            return col.boxed();
        }
        if bots.is_empty() {
            col = col.push(
                container(text(tr::no_bots()).size(12).color(style::DIM))
                    .padding([4, 4])
                    .boxed(),
            );
        }
        for b in bots {
            // The bot's face and its row; its profile is in the row's menu (`session_menu.rs`).
            let slug = b.info.configuration.clone();
            col = col.push(
                row![
                    self.bot_face(&slug, 20.0)
                        .unwrap_or_else(|| icons::icon(Icon::Robot, 16.0, style::DIM)),
                    container(self.session_row(b, 0, RowNote::default())).width(Fill),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .boxed(),
            );
            let mut workers: Vec<&Live> = self
                .sessions
                .iter()
                .filter(|l| {
                    l.info.id != b.info.id
                        && !self.deleting.contains(&l.info.id)
                        && self.bot_owner(&l.info).as_deref() == Some(b.info.id.as_str())
                })
                .collect();
            crate::session_sort::sort_by(&mut workers, &pc.prefs.session_sort, |l| {
                sort_item(l, self.family_profile_rank(l))
            });
            for (l, depth) in self.family_order(workers) {
                col = col.push(self.session_row(l, depth + 1, self.worker_note(l)));
            }
        }
        col.boxed()
    }

    /// The session's family root (up the parents the app knows).
    fn family_root<'a>(&'a self, l: &'a Live) -> &'a Live {
        let mut cur = l;
        // Families are at most three levels deep; the bound only guards against a cycle.
        for _ in 0..8 {
            match cur.info.parent.as_deref().and_then(|p| self.live(p)) {
                Some(p) => cur = p,
                None => break,
            }
        }
        cur
    }

    /// Rank of the session's family root's profile on the profiles page (`usize::MAX` when the
    /// profile is gone): the 프로필 sort keeps a family together.
    fn family_profile_rank(&self, l: &Live) -> usize {
        let slug = &self.family_root(l).info.configuration;
        self.configs
            .iter()
            .position(|c| &c.slug == slug)
            .unwrap_or(usize::MAX)
    }

    /// A profile's name (its slug when it is gone; 프로필 없음 for a session without one).
    fn configuration_name(&self, slug: &str) -> String {
        if slug.is_empty() {
            return tr::configuration_none();
        }
        self.configs
            .iter()
            .find(|c| c.slug == slug)
            .map_or_else(|| slug.to_owned(), |c| c.name.clone())
    }

    /// What a list row adds to the session: its profile at the end of the second line when it
    /// tells something (a root under 전체, a root of another profile than the picked one, a
    /// child whose parent uses another profile), and whether the row is only there to show a
    /// picked session's parents (dimmed).
    fn row_note(&self, pc: &Pc, l: &Live) -> RowNote {
        let info = &l.info;
        if info.kind != meninx_client::SessionKind::Agent {
            return RowNote::default();
        }
        let differs = match info.parent.as_deref().and_then(|p| self.live(p)) {
            Some(parent) => parent.info.configuration != info.configuration,
            None => pc.prefs.sessions_all || info.configuration != self.current_configuration(),
        };
        RowNote {
            profile: differs.then(|| self.configuration_name(&info.configuration)),
            context: !self.in_filter(pc, info),
        }
    }

    /// A row under a bot (`docs/bots.md`): a worker shows its profile (never the bot's), its
    /// children theirs when it differs from their parent's.
    fn worker_note(&self, l: &Live) -> RowNote {
        let info = &l.info;
        let same_as_parent = info
            .parent
            .as_deref()
            .and_then(|p| self.live(p))
            .is_some_and(|p| p.info.configuration == info.configuration);
        RowNote {
            profile: (!same_as_parent).then(|| self.configuration_name(&info.configuration)),
            context: false,
        }
    }

    /// The session list's groups in display order: (key, divider label, sessions sorted by
    /// the sort criteria). The 세션 block (`SESSION_GROUP`, folds like the bots', shown when
    /// empty too) of every session family, its members in their
    /// own profiles (parents and children may use different ones; the 프로필 sort orders
    /// families by their root's); one picked profile lists its sessions and, dimmed, their
    /// parents of other profiles (`row_note`), so a family never falls apart. Login terminals
    /// always form their own last block. Bots and their workers are left out (`bots_section`).
    pub(crate) fn sidebar_groups(&self, pc: &Pc) -> Vec<(String, String, Vec<&Live>)> {
        let listed =
            |l: &Live| !self.deleting.contains(&l.info.id) && self.bot_owner(&l.info).is_none();
        let mut ids: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for l in self
            .sessions
            .iter()
            .filter(|l| listed(l) && self.in_filter(pc, &l.info))
        {
            ids.insert(l.info.id.as_str());
            // Its parents, for the tree (dimmed when not in the filter).
            let mut cur = l;
            for _ in 0..8 {
                match cur
                    .info
                    .parent
                    .as_deref()
                    .and_then(|p| self.live(p))
                    .filter(|p| listed(p))
                {
                    Some(p) => {
                        ids.insert(p.info.id.as_str());
                        cur = p;
                    }
                    None => break,
                }
            }
        }
        let mut mine: Vec<&Live> = self
            .sessions
            .iter()
            .filter(|l| ids.contains(l.info.id.as_str()))
            .collect();
        crate::session_sort::sort_by(&mut mine, &pc.prefs.session_sort, |l| {
            sort_item(l, self.family_profile_rank(l))
        });
        // Desk: pinned sessions first in their block (a stable sort keeps the order otherwise).
        mine.sort_by_key(|l| !l.info.pinned);
        let mut groups: Vec<(String, String, Vec<&Live>)> =
            vec![(SESSION_GROUP.to_owned(), tr::sessions_label(), Vec::new())];
        for l in mine {
            let (key, name) = if l.info.kind == meninx_client::SessionKind::Login {
                (LOGIN_GROUP.to_owned(), tr::group_login())
            } else {
                (SESSION_GROUP.to_owned(), tr::sessions_label())
            };
            match groups.iter_mut().find(|(k, _, _)| *k == key) {
                Some((_, _, v)) => v.push(l),
                None => groups.push((key, name, vec![l])),
            }
        }
        groups.retain(|(k, _, v)| k == SESSION_GROUP || !v.is_empty());
        groups.sort_by_key(|(k, _, _)| k == LOGIN_GROUP);
        groups
    }

    /// Hermes Desk's `SessionSortControl`: a header icon (tinted while criteria are set) opening
    /// the criteria list: priority, direction, remove, add, back to the default order.
    fn sort_control<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let crit = &pc.prefs.session_sort;
        let on = !crit.is_empty();
        let arrow = |d: SortDir| if d == SortDir::Asc { "↑" } else { "↓" };
        let summary = if on {
            crit.iter()
                .map(|c| format!("{} {}", sort_key_label(c.key), arrow(c.dir)))
                .collect::<Vec<_>>()
                .join(" → ")
        } else {
            tr::session_sort_default()
        };
        let icon_color = if on {
            style::ACCENT_TEXT
        } else {
            style::DIM
        };
        let trigger = tip(
            button(icons::icon(Icon::ArrowsSort, 16.0, icon_color))
                .padding(3)
                .style(style::icon_toggle(on))
                .on_press(Message::ToggleSortMenu)
                .boxed(),
            tr::session_sort_tooltip(&summary),
        );
        let popup = self.sort_open.then(|| {
            let mut col: Column<El<'_>> = Column::new().spacing(8);
            col = col.push(
                row![
                    text(tr::session_sort()).size(13).font(style::bold()),
                    space().width(Fill),
                    button(text(tr::session_sort_reset()).size(11))
                        .padding([2, 8])
                        .style(style::secondary)
                        .on_press_maybe(on.then_some(Message::Sort(SortChange::Reset))),
                ]
                .align_y(Alignment::Center)
                .boxed(),
            );
            if !on {
                col = col.push(
                    text(tr::session_sort_default_note())
                        .size(11)
                        .color(style::DIM)
                        .boxed(),
                );
            }
            let last = crit.len().saturating_sub(1);
            for (i, c) in crit.iter().enumerate() {
                let key = c.key;
                let dir = if c.dir == SortDir::Asc {
                    tr::sort_asc()
                } else {
                    tr::sort_desc()
                };
                col = col.push(
                    row![
                        svg_button(
                            Icon::ChevronUp,
                            style::DIM,
                            (i > 0).then_some(Message::Sort(SortChange::Move(key, -1))),
                            tr::sort_move_up()
                        ),
                        svg_button(
                            Icon::ChevronDown,
                            style::DIM,
                            (i < last).then_some(Message::Sort(SortChange::Move(key, 1))),
                            tr::sort_move_down()
                        ),
                        text(format!("{}. {}", i + 1, sort_key_label(key)))
                            .size(12)
                            .width(Fill),
                        button(text(format!("{} {}", arrow(c.dir), dir)).size(11))
                            .padding([2, 8])
                            .width(92)
                            .style(style::secondary)
                            .on_press(Message::Sort(SortChange::Flip(key))),
                        svg_button(
                            Icon::X,
                            style::DIM,
                            Some(Message::Sort(SortChange::Remove(key))),
                            tr::sort_remove()
                        ),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .boxed(),
                );
            }
            let available: Vec<SortKey> = SortKey::ALL
                .into_iter()
                .filter(|k| !crit.iter().any(|c| c.key == *k))
                .collect();
            if !available.is_empty() {
                let mut adds = row![].spacing(4);
                for k in available {
                    adds = adds.push(
                        button(text(format!("+ {}", sort_key_label(k))).size(11))
                            .padding([2, 8])
                            .style(style::secondary)
                            .on_press(Message::Sort(SortChange::Add(k))),
                    );
                }
                col = col.push(
                    column![
                        text(tr::session_sort_add()).size(11).color(style::DIM),
                        adds.wrap(),
                    ]
                    .spacing(4)
                    .boxed(),
                );
            }
            col = col.push(
                column![
                    container(space()).width(Fill).height(1).style(style::bg(style::BORDER)),
                    text(tr::session_sort_help())
                        .size(11)
                        .color(style::DIM)
                        .line_height(1.6),
                ]
                .spacing(10)
                .boxed(),
            );
            container(col)
                .padding(12)
                .width(330)
                .style(style::modal_card)
        });
        popover(trigger, popup)
            .position(iced::widget::popover::Position::Bottom)
            .gap(4)
            .on_close(Message::CloseSortMenu)
            .boxed()
    }

    /// Connection status (settings page, server section): connected (target + server
    /// version), reconnecting, disconnected with a retry button.
    fn connection_status(&self) -> El<'_> {
        let (msg, retry) = match &self.conn {
            Conn::Connecting => (tr::conn_connecting(), None),
            Conn::Connected(w) => (tr::conn_connected(&w.server_version), None),
            Conn::Reconnecting => (tr::conn_reconnecting(), Some(tr::conn_retry())),
            Conn::Disconnected(why) => (tr::conn_disconnected(why), Some(tr::conn_retry())),
            Conn::Stopped => (tr::conn_stopped(), Some(tr::server_start())),
        };
        let mut r = row![
            text(I_DOT).size(10).color(self.conn_color()),
            column![
                text(tr::conn_target(&self.server_label()))
                    .size(11)
                    .font(style::bold())
                    .color(style::DIM)
                    .wrapping(text::Wrapping::WordOrGlyph),
                text(msg)
                    .size(11)
                    .color(style::DIM)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .width(Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        // An incompatible server: its row in Settings -> servers offers 서버 재시작 instead.
        if let Some(label) = retry
            && !self.server_outdated
            && self.target.transport.is_ok()
        {
            r = r.push(
                button(text(label).size(12))
                    .padding([4, 10])
                    .style(style::secondary)
                    .on_press(Message::Retry)
                    .boxed(),
            );
        }
        container(r)
            .padding([6, 8])
            .width(Fill)
            .style(style::bg(style::HEADER))
            .boxed()
    }

    /// The server the app talks to: "Local" or "ssh <host>".
    pub fn server_label(&self) -> String {
        if self.target.local {
            tr::conn_local()
        } else {
            self.target.remote.clone()
        }
    }

    fn session_row<'a>(&'a self, live: &'a Live, depth: usize, note: RowNote) -> El<'a> {
        let s = &live.info;
        let selected = self.selected.as_deref() == Some(s.id.as_str());
        let (glyph, gcolor) = provider_glyph(self, &s.provider);

        // The terminal title, unless it only repeats the session title (Claude Code gets the
        // title as its session name and shows it back, after a status mark such as ✳ or a
        // spinner).
        let repeats = |t: &str| {
            let t = t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
            t == s.title.trim()
        };
        let subtitle = if s.term_title.is_empty() {
            i18n::status_label(live.state)
        } else if repeats(&s.term_title) {
            String::new()
        } else {
            s.term_title.clone()
        };
        let title = text(s.title.as_str())
            .color(if s.archived || note.context {
                style::DIM
            } else {
                style::TEXT
            })
            .size(13)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
            .width(Fill);
        // A branch mark when the session has worktrees of its own: a workspace session with
        // repositories that is not a shared child (those work in the parent's worktrees;
        // original-repo sessions have none).
        let own_worktrees =
            s.mode == meninx_client::SessionMode::Workspace && !s.shared && !s.repos.is_empty();
        let title: El<'a> = if own_worktrees || s.unguarded {
            // The title only as wide as its text (cut with … when the row is too narrow), so
            // the marks sit right after it.
            let mut marks = row![title.width(fit_up_to_room())]
                .spacing(4)
                .align_y(Alignment::Center);
            if own_worktrees {
                marks = marks.push(tip(
                    icons::icon(Icon::GitBranch, 11.0, style::DIM),
                    tr::session_own_worktrees(),
                ));
            }
            if s.unguarded {
                // Writes outside the session are not guarded (docs/write-guard.md).
                marks = marks.push(tip(
                    icons::icon(Icon::AlertTriangle, 11.0, style::AMBER),
                    tr::session_unguarded(),
                ));
            }
            marks.boxed()
        } else {
            title.boxed()
        };
        // Desk's phase (답변 중 / 응답 필요 / 새 답변) leads the second line; worktrees still
        // being created in the background (워크트리 생성 중) and a running handoff (인수인계 중)
        // come first.
        let phase = match s.activity {
            _ if s.preparing => Some((tr::activity_preparing(), style::AMBER)),
            _ if s.handoff.is_some() => Some((tr::activity_handoff(), style::AMBER)),
            meninx_client::AgentActivity::Working => Some((tr::activity_working(), style::ACCENT_TEXT)),
            meninx_client::AgentActivity::NeedsInput => {
                Some((tr::activity_needs_input(), style::AMBER))
            }
            _ if self.new_answers.contains(&s.id) => Some((tr::activity_new_answer(), style::GREEN)),
            _ => None,
        };
        let subtitle = match phase {
            Some(_) if !subtitle.is_empty() => format!("· {subtitle}"),
            _ => subtitle,
        };
        // Desk's order: the branch badge (변경 없음, 커밋 있음, ...) first, never wrapped; the
        // phase and the text take what is left (cut with …).
        let mut sub = Row::<El<'a>>::new().spacing(4).align_y(Alignment::Center);
        // A shared child works in its parent's worktrees: its badge would repeat the parent's.
        if let Some(b) = self.branch_badge(
            s.branch.as_ref(),
            // Only worktrees have a branch of the session's.
            !s.shared && s.repos.iter().any(|r| r.kind == meninx_client::TargetKind::Worktree),
        ) {
            sub = sub.push(b);
        }
        let has_phase = phase.is_some();
        if let Some((label, color)) = phase {
            sub = sub.push(
                text(label)
                    .size(11)
                    .color(color)
                    .wrapping(text::Wrapping::None)
                    .boxed(),
            );
        }
        // The profile (`row_note`) right after the text, faint, never cut: the text gives way.
        let profile = note.profile.map(|p| {
            const MAX: usize = 16;
            let p = if p.chars().count() > MAX {
                format!("{}…", p.chars().take(MAX - 1).collect::<String>())
            } else {
                p
            };
            if subtitle.is_empty() && !has_phase {
                p
            } else {
                format!("· {p}")
            }
        });
        let mut sub = sub.push(
            text(subtitle)
                .size(11)
                .color(style::DIM)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
                .width(if profile.is_some() {
                    fit_up_to_room()
                } else {
                    Fill
                })
                .boxed(),
        );
        if let Some(p) = profile {
            sub = sub.push(
                text(p)
                    .size(11)
                    .color(style::FAINT)
                    .wrapping(text::Wrapping::None)
                    .boxed(),
            );
        }
        // Desk: a pinned row shows a filled pin before the rest.
        let editing = self.session_edit.on;
        let mut content = row![].spacing(6).align_y(Alignment::Center);
        if editing {
            content = content.push(self.edit_row_box(&s.id));
        }
        if s.pinned {
            content = content.push(icons::icon(Icon::PinFilled, 12.0, style::ACCENT_TEXT));
        }
        let mut content = content
            .push(text(glyph).size(14).color(gcolor).width(18).boxed())
            .push(column![title, sub].width(Fill).boxed());
        // Add child / pin / delete take room inside the row (pushing the title) only while
        // hovered.
        if !editing && self.session_hover.as_deref() == Some(s.id.as_str()) {
            content = content.push(self.session_actions(live));
        }
        // Desk: a parent's fold toggle with its child count, always at the row's right end.
        let kids = self.family_children(&s.id);
        if kids > 0 {
            let folded = self.ui.folded_families.contains(&s.id);
            content = content.push(tip(
                button(
                    row![
                        icons::icon(
                            if folded { Icon::ChevronRight } else { Icon::ChevronDown },
                            11.0,
                            style::DIM
                        ),
                        text(kids.to_string()).size(11).color(style::DIM),
                    ]
                    .spacing(2)
                    .align_y(Alignment::Center),
                )
                .padding([2, 4])
                .style(style::icon)
                .on_press(Message::Family(crate::family_ui::FamilyMsg::ToggleFold(s.id.clone())))
                .boxed(),
                if folded { tr::family_unfold() } else { tr::family_fold() },
            ));
        }
        // Children are indented per level.
        let content = row![space().width((depth * 14) as f32), content].align_y(Alignment::Center);
        // Edit mode: a click (un)checks the row and its children instead of opening it.
        let checked = editing && self.session_edit.checked.contains(&s.id);
        let main = button(content)
            .padding([4, 6])
            .width(Fill)
            .style(style::row(if editing { checked } else { selected }))
            .on_press(if editing {
                Message::SessionEdit(crate::session_edit::EditMsg::Row(s.id.clone()))
            } else {
                Message::Select(s.id.clone())
            });
        if editing {
            return main.boxed();
        }
        let main = mouse_area(main)
            .on_enter(Message::SessionHover(s.id.clone(), true))
            .on_exit(Message::SessionHover(s.id.clone(), false))
            .boxed();
        crate::session_menu::with_menu(main, &s.id)
    }

    /// The list header's edit mode toggle (Desk's 세션 편집 / 편집 끝내기).
    fn edit_toggle(&self) -> El<'_> {
        let on = self.session_edit.on;
        tip(
            button(icons::icon(
                Icon::ListCheck,
                16.0,
                if on { style::ACCENT_TEXT } else { style::DIM },
            ))
            .padding(3)
            .style(style::icon_toggle(on))
            .on_press(Message::SessionEdit(crate::session_edit::EditMsg::Toggle))
            .boxed(),
            if on { tr::session_edit_end() } else { tr::session_edit_start() },
        )
    }

    /// The hovered session row's pin / delete buttons.
    fn session_actions<'a>(&'a self, live: &'a Live) -> El<'a> {
        let s = &live.info;
        // An archived session cannot be pinned (Desk's `canPin`).
        let pin: El<'a> = if s.archived {
            space().width(0).boxed()
        } else {
            let label = if s.pinned { tr::session_unpin() } else { tr::session_pin() };
            svg_button(
                if s.pinned { Icon::PinFilled } else { Icon::Pin },
                if s.pinned { style::ACCENT_TEXT } else { style::DIM },
                self.when_connected(Message::SetSessionFlags(s.id.clone(), Some(!s.pinned), None)),
                label,
            )
        };
        let add: El<'a> = if self.can_have_child(&s.id) {
            svg_button(
                Icon::Plus,
                style::DIM,
                self.when_connected(Message::Family(crate::family_ui::FamilyMsg::Open(s.id.clone()))),
                tr::child_create_menu(),
            )
        } else {
            space().width(0).boxed()
        };
        // Renaming is in 세션 설정; run / stop is in the terminal's footer.
        row![
            add,
            pin,
            svg_button(
                Icon::Trash,
                style::DIM,
                self.when_connected(Message::AskDelete(s.id.clone())),
                tr::delete()
            ),
        ]
        .spacing(1)
        .align_y(Alignment::Center)
        .boxed()
    }

    // ------------------------------------------------------------------ centre

    fn centre<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let portion = (pc.prefs.split_ratio * 1000.0).round() as u16;
        // The terminal takes the detail pane's room while it is hidden or in its own window.
        let width = if !self.detail_in_app(pc) {
            Fill
        } else {
            FillPortion(portion.max(1))
        };
        // A stopped server: it is off until the user starts it (nothing connects on its own).
        if self.conn == Conn::Stopped {
            let can_start = !self.server_outdated && self.target.transport.is_ok();
            return container(
                column![
                    text(tr::server_off_title(&self.display_name())).size(18),
                    text(tr::server_off_body()).size(13).color(style::DIM),
                    button(text(tr::server_off_start()).size(13))
                        .padding([6, 14])
                        .style(style::primary)
                        .on_press_maybe(can_start.then_some(Message::Retry)),
                ]
                .spacing(12)
                .align_x(Alignment::Center),
            )
            .center(Fill)
            .width(width)
            .style(style::bg(style::BG))
            .boxed();
        }
        let Some(live) = self.selected_live() else {
            return container(
                column![
                    text(tr::no_session_selected()).size(18).color(style::DIM),
                    button(text(tr::new_session()).size(13))
                        .padding([6, 14])
                        .style(style::primary)
                        .on_press_maybe(self.when_connected(Message::OpenNew)),
                ]
                .spacing(12)
                .align_x(Alignment::Center),
            )
            .center(Fill)
            .width(width)
            .style(style::bg(style::BG))
            .boxed();
        };
        let s = &live.info;

        let (glyph, gcolor) = provider_glyph(self, &s.provider);
        let branch = s.repos.first().map(|r| r.branch.clone()).unwrap_or_default();
        // Everything on one line: when the header is too narrow for the title, the branch and
        // the buttons, the branch and the folder are left out and then the title is cut (…);
        // the buttons' labels never wrap.
        let full_w = HEADER_PAD_X * 2.0
            + 13.0
            + label_width(&s.title, 13.0)
            + label_width(&branch, 12.0)
            + self.detail_toggle_width(live)
            + SIDE_TOGGLE_W
            + HEADER_MIN_ROOT
            + 10.0 * 5.0;
        let header = responsive(move |size| {
            let wide = size.width >= full_w;
            let mut r = row![
                text(glyph.clone()).size(13).color(gcolor),
                text(s.title.as_str())
                    .size(13)
                    .font(style::bold())
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End)
                    .width(fit_up_to_room()),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            if wide {
                r = r.push(text(branch.clone()).size(12).color(style::DIM).font(style::mono()).wrapping(text::Wrapping::None).boxed());
                r = r.push(
                    text(s.root.as_str())
                        .size(11)
                        .color(style::FAINT)
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::Start)
                        .width(Fill)
                        .boxed(),
                );
            } else {
                r = r.push(space().width(Fill).boxed());
            }
            r = r.push(self.detail_toggle(pc, live));
            r = r.push(self.side_toggle(pc));
            container(r)
                .padding([6.0, HEADER_PAD_X])
                .width(Fill)
                .style(style::bg(style::HEADER))
                .boxed()
        })
        .height(Length::Shrink);

        // Show the terminal whenever there is (or was) output: stopped sessions keep their
        // scrollback on the server.
        let has_term = live.attached || live.state.is_alive() || s.term_end > 0;
        let body: El<'_> = if has_term {
            let id = s.id.clone();
            let composer = self.composer_shown(live) && live.state.is_alive();
            // With the input box shown, a new terminal widget does not grab the keys from it.
            let mut view = TerminalView::new(&live.term, &pc.term_config)
                .autofocus(!composer)
                .id(TERM_ID)
                .on_event(Message::TermView);
            if self.connected() {
                let (a, b) = (id.clone(), id.clone());
                view = view
                    .on_input(move |bytes| Message::TermInput(a.clone(), bytes))
                    .on_resize(move |c, r| Message::TermResize(b.clone(), c, r));
            }
            let mut col = Column::new();
            if !self.connected() {
                col = col.push(
                    container(text(tr::conn_read_only()).size(12).color(style::AMBER))
                        .padding([4, 10])
                        .width(Fill)
                        .style(style::bg(style::HEADER))
                        .boxed(),
                );
            }
            // Like Hermes Desk's chat column: the terminal is at most as wide as the composer
            // box and centred, so wide panes keep side margins (in the terminal's own ground)
            // and lines stay readable.
            let term_bg = pc.term_config.palette.background;
            let view = container(view)
                .width(Fill.max(crate::composer::MAX_W))
                .height(Fill);
            // A file dragged in the app may drop on the terminal too (`composer.rs`).
            col = col.push(
                mouse_area(
                    container(view)
                        .center_x(Fill)
                        .height(Fill)
                        .style(move |_| container::Style {
                            background: Some(term_bg.into()),
                            ..container::Style::default()
                        }),
                )
                .on_enter(Message::DropHover(crate::composer::Dest::Terminal, true))
                .on_exit(Message::DropHover(crate::composer::Dest::Terminal, false))
                .boxed(),
            );
            if composer {
                col = col.push(self.composer_view(live));
            }
            let exited = match live.state {
                RunState::Exited(code) => Some(match code {
                    Some(c) => tr::process_exited_code(&c.to_string()),
                    None => tr::process_exited(),
                }),
                RunState::Stopped => Some(tr::session_stopped()),
                RunState::Failed => Some(tr::session_start_failed()),
                _ => None,
            };
            if let Some(msg) = exited {
                let mut bar = column![
                    row![
                        text(msg).size(12).color(style::DIM),
                        space().width(Fill),
                        button(text(format!("{I_RESTART}  {}", tr::restart())).size(12))
                            .padding([3, 10])
                            .style(style::secondary)
                            .on_press_maybe(self.when_connected(Message::Start(id))),
                    ]
                    .align_y(Alignment::Center)
                ]
                .spacing(4);
                if let Some(e) = &live.error {
                    bar = bar.push(error_box(e));
                }
                col = col.push(
                    container(bar)
                        .padding([4, 10])
                        .style(style::bg(style::HEADER))
                        .boxed(),
                );
            }
            col.boxed()
        } else {
            let mut c = column![
                text(match live.state {
                    RunState::Failed => tr::session_start_failed(),
                    _ => tr::session_stopped(),
                })
                .size(16)
                .color(style::DIM),
                button(
                    text(format!(
                        "{I_PLAY}  {}",
                        tr::start_agent(&self.provider_name(&s.provider))
                    ))
                    .size(13),
                )
                .padding([6, 14])
                .style(style::primary)
                .on_press_maybe(self.when_connected(Message::Start(s.id.clone()))),
            ]
            .spacing(12)
            .align_x(Alignment::Center)
            .width(520);
            if let Some(e) = &live.error {
                c = c.push(error_box(e));
            }
            container(c).center(Fill).boxed()
        };

        container(column![header, body])
            .width(width)
            .height(Fill)
            .style(style::bg(style::BG))
            .boxed()
    }

    /// Desk's `DetailToggle` at the right end of the session header: shows / hides the detail
    /// area (its window while detached), with the count of open items.
    /// About how wide `detail_toggle` is (label and count).
    fn detail_toggle_width(&self, live: &Live) -> f32 {
        let count = live.detail.items.len();
        let badge = if count > 0 {
            6.0 + label_width(&count.min(99).to_string(), 10.0) + 10.0
        } else {
            0.0
        };
        let menu = if self.wins().is_empty() { 0.0 } else { 26.0 };
        button_width(&tr::detail_toggle()) + badge + menu
    }

    /// Right of the detail toggle: shows / hides the side panel (Changes / History / Explore).
    fn side_toggle<'a>(&'a self, pc: &'a Pc) -> El<'a> {
        let on = !pc.prefs.side_hidden;
        let icon = crate::icons::icon(crate::icons::Icon::LayoutSidebarRight, SIDE_TOGGLE_ICON, style::TEXT);
        let b = button(container(icon).center_y(Fill))
            .padding([0, 7])
            .height(style::BAR_BUTTON_H)
            .style(style::bar_choice(on))
            .on_press(Message::SetSide(!on));
        tip(b.boxed(), if on { tr::hide_side() } else { tr::show_side() })
    }

    fn detail_toggle<'a>(&'a self, pc: &'a Pc, live: &'a Live) -> El<'a> {
        // Something hidden (the app window's pane, a detached window): the toggle shows it all
        // again, else it hides it all.
        let hidden = self.detail_anything_hidden(pc);
        let on = !hidden;
        let label = if hidden { tr::show_detail() } else { tr::hide_detail() };
        let count = live.detail.items.len();
        let mut content = row![text(tr::detail_toggle()).size(12).wrapping(text::Wrapping::None)]
            .spacing(6)
            .align_y(Alignment::Center);
        if count > 0 {
            content = content.push(
                container(text(count.min(99).to_string()).size(10).font(style::bold()))
                    .padding([0, 5])
                    .style(|_| container::Style {
                        background: Some(style::BORDER.into()),
                        text_color: Some(style::TEXT),
                        border: iced::Border {
                            radius: 8.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                    .boxed(),
            );
        }
        let b = button(container(content).center_y(Fill))
            .padding([0, 8])
            .height(style::BAR_BUTTON_H)
            .on_press(Message::ToggleDetail);
        let no_windows = self.wins().is_empty();
        let b = if no_windows {
            b.style(style::bar_choice(on))
        } else {
            b.style(style::split_start(style::bar_choice(on)))
        };
        let b = tip(b.boxed(), label);
        if no_windows {
            return b;
        }
        // With detached windows: a menu to show / hide each of them and the app window's pane.
        let caret = button(container(crate::icons::icon(crate::icons::Icon::ChevronDown, 12.0, style::DIM)).center_y(Fill))
            .padding([0, 6])
            .height(style::BAR_BUTTON_H)
            .style(style::split_end(style::bar_choice(self.detail_menu)))
            .on_press_maybe((!self.detail_menu).then_some(Message::DetailMenu(true)));
        let popup = self.detail_menu.then(|| self.detail_menu_view(pc, live));
        let caret = crate::side_popover::end_popover(tip(caret.boxed(), tr::detail_menu_tip()), popup, 4.0, Message::DetailMenu(false));
        row![b, caret].spacing(1).align_y(Alignment::Center).boxed()
    }

    /// The 상세 영역 menu: the app window's pane and every detached window, each shown or
    /// hidden, then 모두 보이기 and 분리 창 모두 앱으로 합치기.
    fn detail_menu_view<'a>(&'a self, pc: &'a Pc, live: &'a Live) -> El<'a> {
        use crate::detail_window::WinMsg;
        let entry = |label: String, note: String, on: bool, msg: Option<Message>| -> El<'a> {
            let check: El<'a> = if on {
                crate::icons::icon(crate::icons::Icon::Check, 14.0, style::ACCENT_TEXT)
            } else {
                space().width(14).boxed()
            };
            button(
                row![
                    check,
                    text(label).size(13).width(Fill).wrapping(text::Wrapping::None),
                    text(note).size(11).color(style::FAINT).wrapping(text::Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([5, 8])
            .width(Fill)
            .style(style::row(false))
            .on_press_maybe(msg)
            .boxed()
        };
        let main_shown = !pc.prefs.detail_collapsed;
        let main_note = if self.main_pane_empty() { tr::detail_menu_empty() } else { String::new() };
        let mut col = iced::widget::Column::new().spacing(2).push(entry(
            tr::detail_menu_main(),
            main_note,
            main_shown,
            Some(Message::SetMainDetail(!main_shown)),
        ));
        let _ = live;
        for (n, w) in self.frames.iter().filter(|(_, f)| !f.dormant) {
            let count = self.win_entries(*n).len();
            let note = if w.hidden {
                tr::detail_menu_hidden_count(count as i64)
            } else {
                tr::detail_menu_count(count as i64)
            };
            col = col.push(entry(
                tr::detail_menu_window(&n.to_string()),
                note,
                !w.hidden,
                Some(Message::DetailWindow(WinMsg::SetHidden(*n, !w.hidden))),
            ));
        }
        let rule = container(space()).height(1).width(Fill).style(style::bg(style::BORDER)).boxed();
        col = col
            .push(rule)
            .push(entry(
                tr::detail_menu_show_all(),
                String::new(),
                false,
                self.detail_anything_hidden(pc).then_some(Message::ToggleDetail),
            ))
            .push(entry(tr::detail_menu_merge_all(), String::new(), false, Some(Message::DetailWindow(WinMsg::Merge(None)))));
        container(col).padding(6).width(280).style(style::modal_card).boxed()
    }

    fn divider<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        // Hidden or detached detail area: no divider (the side panel's edge is the border).
        if !self.detail_in_app(pc) {
            return space().width(0).boxed();
        }
        let color = if pc.drag.split {
            style::ACCENT
        } else {
            style::BORDER
        };
        mouse_area(
            container(
                container(space())
                    .width(1)
                    .height(Fill)
                    .style(style::bg(color)),
            )
            .center_x(DIVIDER_W)
            .height(Fill),
        )
        .on_press(Message::DividerPressed)
        .interaction(mouse::Interaction::ResizingHorizontally)
        .boxed()
    }

    /// Registered repos, most recently used first (`new_session_repos::recent_order`).
    pub(crate) fn repos_by_recent(&self) -> Vec<&meninx_client::RepoInfo> {
        new_session_repos::recent_order(&self.repos, self.sessions.iter().map(|l| &l.info))
            .into_iter()
            .map(|i| &self.repos[i])
            .collect()
    }

    /// The new-session dialog's "워크스페이스" part (Desk's `NewSessionModal`): the session kind
    /// (워크트리 / 원본 레포 / 지정 경로, picked like the profile dialog's 일반 / 봇; first the
    /// profile's default) and a checkbox per registered repo (pre-checked: the configuration's
    /// default repos). 워크트리: a worktree per checked repo (at least one), with a base per
    /// repo. 원본 레포: the checked repos are worked on in their own checkouts (at least one).
    /// 지정 경로: no repo, a folder or this PC instead (`work_path_ui.rs`). Repos are listed most
    /// recently used first; the list scrolls past `REPO_LIST_MAX_H`, and from
    /// `SEARCH_MIN_REPOS` repos on it gets a search box and the checked repos as chips.
    fn new_workspace_section<'a>(&'a self, f: &'a NewForm) -> El<'a> {
        use crate::work_path_ui::WpTarget;
        let worktrees = f.mode == meninx_client::WorkMode::Worktrees;
        let mut c = column![
            label(tr::workspace_label()),
            self.work_mode_picker(f.mode, WpTarget::New, !f.busy),
            text(match f.mode {
                meninx_client::WorkMode::Worktrees => tr::use_worktrees_note(),
                meninx_client::WorkMode::Original => tr::original_repos_note(),
                meninx_client::WorkMode::Path => tr::work_path_note(),
                meninx_client::WorkMode::Ssh => tr::ssh_mode_note(),
                meninx_client::WorkMode::SessionFolder => tr::session_folder_note(),
            })
            .size(11)
            .color(style::FAINT),
        ]
        .spacing(6);
        // 없음: nothing to pick.
        if f.mode == meninx_client::WorkMode::SessionFolder {
            return container(c).padding(10).width(Fill).style(style::card).boxed();
        }
        // 원격(SSH): the host and the folder there instead of the repos.
        if f.mode == meninx_client::WorkMode::Ssh {
            c = c.push(self.ssh_target_editor(&f.ssh_host, &f.ssh_path, WpTarget::New, !f.busy));
            return container(c).padding(10).width(Fill).style(style::card).boxed();
        }
        // 지정 경로: the folder instead of the repos.
        if f.mode == meninx_client::WorkMode::Path {
            c = c.push(text(tr::work_path_label()).size(12).font(style::bold()).boxed());
            c = c.push(self.work_path_editor(f.work_path.as_deref(), WpTarget::New, !f.busy));
            c = c.push(
                container(
                    text(match f.work_path.as_deref().map(str::trim) {
                        Some(p) if !p.is_empty() => tr::work_path_warning_dir(p),
                        _ => tr::work_path_warning_pc(),
                    })
                    .size(11),
                )
                .padding(8)
                .width(Fill)
                .style(style::warn_box)
                .boxed(),
            );
            return container(c).padding(10).width(Fill).style(style::card).boxed();
        }
        if !worktrees {
            c = c.push(
                container(text(tr::original_repo_warning()).size(11))
                    .padding(8)
                    .width(Fill)
                    .style(style::warn_box)
                    .boxed(),
            );
        }
        let recent = self.repos_by_recent();
        // Many repos: a search box, the checked ones as chips (they may be scrolled or
        // filtered out of the list) and a count beside the label.
        let many = self.repos.len() >= new_session_repos::SEARCH_MIN_REPOS;
        let mut head = row![
            text(if worktrees { tr::worktree_repos_label() } else { tr::original_repo_label() })
                .size(12)
                .font(style::bold())
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if many {
            head = head.push(space().width(Fill).boxed()).push(
                text(tr::new_repos_selected(f.repos.len() as i64))
                    .size(11)
                    .color(style::DIM)
                    .boxed(),
            );
        }
        c = c.push(head.boxed());
        if many && !f.repos.is_empty() {
            let mut chips = row![].spacing(4);
            for r in f.repos.iter().filter_map(|id| self.repos.iter().find(|r| &r.id == id)) {
                let chip = button(
                    row![
                        text(r.name.as_str()).size(12),
                        icons::icon(Icon::X, 12.0, style::DIM),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([2, 8])
                .style(style::choice(true))
                .on_press(Message::NewRepoChecked(r.id.clone(), false));
                chips = chips.push(tip(
                    chip.boxed(),
                    format!("{} · {}", r.path, tr::new_repo_chip_remove()),
                ));
            }
            c = c.push(chips.wrap().vertical_spacing(4).boxed());
        }
        if many {
            c = c.push(
                text_input(tr::new_repos_search(), &f.repo_filter)
                    .on_input(Message::NewRepoFilter)
                    .size(12)
                    .padding([5, 8])
                    .style(style::input)
                    .boxed(),
            );
        }
        let line = |r: &&meninx_client::RepoInfo| -> El<'a> {
            let id = r.id.clone();
            let checked = f.repos.contains(&r.id);
            let mut line = row![
                checkbox(checked)
                    .label(format!("{}  ·  {}", r.name, r.path))
                    .on_toggle(move |v| Message::NewRepoChecked(id.clone(), v))
                    .size(15)
                    .text_size(12)
                    .width(Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if checked && worktrees {
                // Desk's RepoBaseTable: the repo default, any of origin's branches.
                let id = r.id.clone();
                line = line.push(self.base_picker(
                    &r.id,
                    f.bases.get(&r.id).cloned(),
                    r.base.clone(),
                    move |b| Message::NewBase(id.clone(), b),
                ));
            }
            line.boxed()
        };
        // The repos checked when the dialog opened (or the search changed) first.
        let (top, rest) = new_session_repos::split_pinned(
            recent.iter(),
            |r| f.pinned.contains(&r.id),
            |r| new_session_repos::matches(&f.repo_filter, r),
        );
        let list = if self.repos.is_empty() {
            Column::new()
        } else {
            pick_rows(
                top.into_iter().map(&line).collect(),
                rest.into_iter().map(&line).collect(),
                tr::pick_other_repos(),
                tr::new_repos_search_none(),
                !f.repo_filter.trim().is_empty(),
            )
        };
        // At most `REPO_LIST_MAX_H` tall; longer lists scroll inside the dialog.
        c = c.push(
            scroll(list)
                .width(Fill)
                .height(Length::Fit.max(REPO_LIST_MAX_H))
                .spacing(6)
                .boxed(),
        );
        if !worktrees {
            if self.repos.is_empty() {
                c = c.push(
                    text(tr::no_repos_register_first())
                        .size(12)
                        .color(style::DIM)
                        .boxed(),
                );
            }
        } else {
            c = c.push(
                text(if self.repos.is_empty() {
                    tr::no_repos_empty_workspace()
                } else if f.repos.is_empty() {
                    tr::empty_workspace_note()
                } else {
                    tr::new_base_note()
                })
                .size(11)
                .color(style::DIM)
                .boxed(),
            );
            c = c.push(
                column![
                    checkbox(f.refresh_base)
                        .label(tr::new_refresh_base())
                        .on_toggle_maybe((!f.busy && !f.repos.is_empty()).then_some(Message::NewRefreshBase))
                        .size(15)
                        .text_size(12),
                    text(tr::new_refresh_base_note()).size(11).color(style::FAINT),
                ]
                .spacing(3)
                .boxed(),
            );
            c = c.push(text(tr::worktree_repos_note()).size(11).color(style::FAINT).boxed());
        }
        container(c)
            .padding(10)
            .width(Fill)
            .style(style::card)
            .boxed()
    }

    /// Desk's "세션 설정" repo table: the session's worktrees (each can be detached: a Meninx
    /// addition) and registered repos to add, attached on "save".
    fn session_repos_card<'a>(&'a self, f: &'a SessionReposForm) -> El<'a> {
        let Some(live) = self.live(&f.session) else {
            return space().boxed();
        };
        let s = &live.info;
        let mut c = column![
            text(tr::session_settings()).size(18).font(style::bold()),
            column![
                text(tr::session_name_label()).size(12).font(style::bold()),
                text_input(tr::session_title_placeholder(), &f.title)
                    .on_input(Message::SessionReposTitle)
                    .on_submit_maybe((!f.busy && self.connected()).then_some(Message::SessionReposSave))
                    .size(13)
                    .padding([5, 8])
                    .style(style::input),
            ]
            .spacing(4),
            row![
                text(tr::session_repos_label()).size(12).font(style::bold()),
                space().width(Fill),
                text(s.root.as_str())
                    .size(11)
                    .font(style::mono())
                    .color(style::FAINT)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::Start),
            ]
            .spacing(8)
            .boxed(),
        ]
        .spacing(10);
        use meninx_client::TargetKind as K;
        let mut list: Column<El<'_>> = Column::new().spacing(3);
        // The session's own folder (no target) is not one to list.
        for r in s.repos.iter().filter(|r| r.kind != K::SessionFolder) {
            // A worktree has the session's base and can be detached; the other targets are
            // shown as they are (an original repo on its branch, a folder by its path).
            let workspace = s.mode == meninx_client::SessionMode::Workspace && r.kind == K::Worktree;
            let (glyph, label) = match r.kind {
                K::Dir | K::Remote => (Icon::FolderOpen, r.path.as_str()),
                _ => (Icon::GitBranch, r.name.as_str()),
            };
            let mut row_el = row![
                icons::icon(glyph, 14.0, style::DIM),
                text(label).size(13).width(Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if r.kind == K::Original {
                row_el = row_el.push(
                    text(format!("{} · {}", tr::session_kind_original(), r.branch))
                        .size(11)
                        .font(style::mono())
                        .color(style::DIM)
                        .boxed(),
                );
            } else if matches!(r.kind, K::Dir | K::Remote) {
                // The path says it all: no branch.
            } else if workspace {
                // Desk's "레포 · 기준 브랜치": the session's own base per repo.
                let id = r.repo.clone();
                row_el = row_el.push(
                    text(format!("{} ←", r.branch))
                        .size(11)
                        .font(style::mono())
                        .color(style::DIM).boxed(),
                );
                row_el = row_el.push(self.base_picker(
                    &r.repo,
                    f.bases.get(&r.repo).cloned(),
                    r.base.clone(),
                    move |b| Message::SessionRepoBase(id.clone(), b),
                ));
            } else {
                row_el = row_el.push(
                    text(format!("{} ← {}", r.branch, r.base))
                        .size(11)
                        .font(style::mono())
                        .color(style::DIM).boxed(),
                );
            }
            if workspace {
                // The server refuses a detach while worktrees are being created.
                row_el = row_el.push(svg_button(
                    Icon::X,
                    style::DIM,
                    (!f.busy && !s.preparing && self.connected())
                        .then(|| Message::SessionRepoDetach(r.repo.clone())),
                    tr::session_repo_detach(),
                ).boxed());
            }
            list = list.push(
                container(row_el)
                    .padding([3, 8])
                    .style(style::bg(style::HEADER))
                    .boxed(),
            );
        }
        // Repos added in the background whose worktrees are still being created.
        for id in &s.pending_repos {
            let name = self
                .repos
                .iter()
                .find(|r| r.id == *id)
                .map_or(id.as_str(), |r| r.name.as_str());
            list = list.push(
                container(
                    row![
                        icons::icon(Icon::GitBranch, 14.0, style::FAINT),
                        text(name).size(13).color(style::DIM).width(Fill),
                        text(tr::activity_preparing()).size(11).color(style::AMBER),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([6, 8])
                .style(style::bg(style::HEADER))
                .boxed(),
            );
        }
        if s.folder_only && s.pending_repos.is_empty() {
            list = list.push(text(tr::no_repos()).size(12).color(style::DIM).boxed());
        }
        c = c.push(list.boxed());
        if s.mode == meninx_client::SessionMode::Workspace {
            // Like the new-session dialog's list: most recently used first, and from
            // `SEARCH_MIN_REPOS` on a search box, the checked repos as chips and their count.
            let addable: Vec<&meninx_client::RepoInfo> = self
                .repos_by_recent()
                .into_iter()
                .filter(|r| !s.repos.iter().any(|x| x.repo == r.id) && !s.pending_repos.contains(&r.id))
                .collect();
            if !addable.is_empty() {
                let many = addable.len() >= new_session_repos::SEARCH_MIN_REPOS;
                let mut head = row![text(tr::session_repos_add_label()).size(12).font(style::bold())]
                    .spacing(8)
                    .align_y(Alignment::Center);
                if many {
                    head = head.push(space().width(Fill).boxed()).push(
                        text(tr::new_repos_selected(f.add.len() as i64))
                            .size(11)
                            .color(style::DIM)
                            .boxed(),
                    );
                }
                c = c.push(head.boxed());
                if many && !f.add.is_empty() {
                    let mut chips = row![].spacing(4);
                    for r in f.add.iter().filter_map(|id| self.repos.iter().find(|r| &r.id == id)) {
                        let chip = button(
                            row![text(r.name.as_str()).size(12), icons::icon(Icon::X, 12.0, style::DIM)]
                                .spacing(4)
                                .align_y(Alignment::Center),
                        )
                        .padding([2, 8])
                        .style(style::choice(true))
                        .on_press(Message::SessionRepoAdd(r.id.clone(), false));
                        chips = chips.push(tip(
                            chip.boxed(),
                            format!("{} · {}", r.path, tr::new_repo_chip_remove()),
                        ));
                    }
                    c = c.push(chips.wrap().vertical_spacing(4).boxed());
                }
                if many {
                    c = c.push(
                        text_input(tr::new_repos_search(), &f.filter)
                            .on_input(Message::SessionRepoFilter)
                            .size(12)
                            .padding([5, 8])
                            .style(style::input)
                            .boxed(),
                    );
                }
                let line = |r: &&meninx_client::RepoInfo| -> El<'a> {
                    let id = r.id.clone();
                    let on = f.add.contains(&r.id);
                    let mut line = row![
                        checkbox(on)
                            .label(format!("{}  ·  {}", r.name, r.path))
                            .on_toggle(move |v| Message::SessionRepoAdd(id.clone(), v))
                            .size(15)
                            .text_size(12)
                            .width(Fill),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center);
                    if on {
                        let id = r.id.clone();
                        line = line.push(self.base_picker(
                            &r.id,
                            f.bases.get(&r.id).cloned(),
                            r.base.clone(),
                            move |b| Message::SessionRepoBase(id.clone(), b),
                        ));
                    }
                    line.boxed()
                };
                // The filter is the search box's: none is shown, so none applies, with few repos.
                let (top, rest) = new_session_repos::split_pinned(
                    addable.iter(),
                    |r| f.pinned.contains(&r.id),
                    |r| !many || new_session_repos::matches(&f.filter, r),
                );
                let list = pick_rows(
                    top.into_iter().map(&line).collect(),
                    rest.into_iter().map(&line).collect(),
                    tr::pick_other_repos(),
                    tr::new_repos_search_none(),
                    many && !f.filter.trim().is_empty(),
                );
                c = c.push(
                    scroll(list)
                        .width(Fill)
                        .height(Length::Fit.max(REPO_LIST_MAX_H))
                        .spacing(6)
                        .boxed(),
                );
            } else if self.repos.is_empty() {
                c = c.push(
                    text(tr::no_repos_register_first())
                        .size(12)
                        .color(style::DIM)
                        .boxed(),
                );
            }
            c = c.push(text(tr::session_repos_base_note()).size(11).color(style::FAINT).boxed());
            c = c.push(text(tr::session_repos_note()).size(11).color(style::FAINT).boxed());
        } else {
            c = c.push(
                text(tr::session_repos_no_workspace())
                    .size(12)
                    .color(style::DIM)
                    .boxed(),
            );
        }
        if let Some(e) = &f.error {
            c = c.push(error_box(e));
        }
        c = c.push(
            row![
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                button(text(tr::save()).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(
                        (!f.busy && self.connected()).then_some(Message::SessionReposSave)
                    ),
            ]
            .spacing(8)
            .boxed(),
        );
        c.width(620).boxed()
    }

    /// A base-branch pick list (Desk's `RepoBaseTable` select): `picked` (else `fallback`,
    /// the default) plus origin's branches as of the last fetch.
    fn base_picker<'a>(
        &'a self,
        repo: &str,
        picked: Option<String>,
        fallback: String,
        on: impl Fn(String) -> Message + 'a,
    ) -> El<'a> {
        let mut choices: Vec<String> = Vec::new();
        for b in picked
            .iter()
            .chain(std::iter::once(&fallback))
            .chain(self.origin_branches.get(repo).into_iter().flatten())
        {
            if !b.is_empty() && !choices.contains(b) {
                choices.push(b.clone());
            }
        }
        let sel = picked.or((!fallback.is_empty()).then_some(fallback));
        let placeholder = if choices.is_empty() {
            tr::base_no_origin_branches()
        } else {
            tr::base_pick_label()
        };
        tip(
            pick_list(sel, choices, |b: &String| b.clone())
                .on_select(on)
                .placeholder(placeholder)
                .text_size(12)
                .padding([3, 6])
                .width(200)
                .boxed(),
            tr::base_pick_label(),
        )
    }

    /// The repos page's folder picker (`browse.pick_list`: any folder the server's OS user
    /// can read; server-side, so it also works over SSH).
    fn pick_root_card<'a>(&'a self, f: &'a PickRootForm) -> El<'a> {
        let current = f.listing.as_ref();
        // Up: the parent folder, or the start list from a drive / `/`.
        let up = current
            .filter(|l| !l.path.is_empty())
            .map(|l| Message::PickGo(l.parent.clone()));
        let mut path_row = row![
            button(text(tr::pick_start()).size(12))
                .padding([2, 6])
                .style(style::row(current.is_some_and(|l| l.path.is_empty())))
                .on_press(Message::PickGo(None)),
        ]
        .spacing(2)
        .align_y(Alignment::Center);
        if let Some(l) = current {
            let parts = crate::app::crumbs(&l.path);
            let last = parts.len().saturating_sub(1);
            for (i, (label, path)) in parts.into_iter().enumerate() {
                path_row = path_row.push(text("›").size(12).color(style::FAINT).boxed());
                path_row = path_row.push(
                    button(text(label).size(12).wrapping(text::Wrapping::None))
                        .padding([2, 6])
                        .style(style::row(i == last))
                        .on_press(Message::PickGo(Some(path)))
                        .boxed(),
                );
            }
        }
        let head = row![
            svg_button(Icon::CornerLeftUp, style::DIM, up, tr::browse_up()),
            scroll(path_row)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new().width(3).scroller_width(3)
                ))
                .width(Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut list: Column<El<'a>> = Column::new().spacing(1);
        if let Some(l) = current {
            if l.entries.is_empty() {
                list = list.push(
                    text(tr::browse_empty())
                        .size(12)
                        .color(style::FAINT)
                        .boxed(),
                );
            }
            for (i, e) in l.entries.iter().enumerate() {
                let selected = f.selected == Some(i);
                let r = container(folder_entry_row(e, None))
                    .padding([3, 6])
                    .width(Fill)
                    .style(move |_| container::Style {
                        background: selected.then(|| style::SELECTED.into()),
                        border: iced::Border {
                            radius: 3.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    });
                list = list.push(
                    mouse_area(r)
                        .on_press(Message::PickHighlight(i))
                        .on_double_click(if e.is_file { Message::PickConfirm } else { Message::PickGo(Some(e.path.clone())) })
                        .interaction(mouse::Interaction::Pointer)
                        .boxed(),
                );
            }
        } else if f.loading {
            list = list.push(text(tr::tree_loading()).size(12).color(style::DIM).boxed());
        }
        let list = list.padding(iced::Padding {
            right: 12.0,
            ..iced::Padding::ZERO
        });
        let mut body = column![head, scroll(list).id(PICK_LIST_ID).height(320)].spacing(6);
        if current.is_some_and(|l| l.truncated) {
            body = body.push(
                text(tr::pick_truncated())
                    .size(11)
                    .color(style::AMBER)
                    .boxed(),
            );
        }
        let target = f.target();
        let hook = matches!(f.purpose, crate::app::PickPurpose::HookFile(_));
        let mut c = column![
            text(if f.purpose == crate::app::PickPurpose::Terminal {
                tr::pick_term_title()
            } else if matches!(f.purpose, crate::app::PickPurpose::Skill(_)) {
                tr::pick_skill_title()
            } else if f.purpose == crate::app::PickPurpose::Renderer(true) {
                tr::renderer_pick_zip_title()
            } else if f.purpose == crate::app::PickPurpose::Renderer(false) {
                tr::renderer_pick_folder_title()
            } else if hook {
                tr::pick_hook_title()
            } else if let Some(h) = f.purpose.ssh_host() {
                tr::pick_ssh_title(h)
            } else if f.purpose.takes_roots() {
                tr::pick_work_path_title()
            } else {
                tr::pick_root_title()
            })
            .size(18)
            .font(style::bold()),
            text(if hook {
                tr::pick_hook_note()
            } else if f.purpose.ssh_host().is_some() {
                tr::pick_ssh_note()
            } else if f.purpose.files().is_empty() {
                tr::pick_root_note()
            } else {
                tr::pick_file_note()
            })
                .size(12)
                .color(style::DIM),
            text_input(tr::pick_path_placeholder(), &f.path)
                .id(PICK_PATH_ID)
                .on_input(Message::PickPath)
                .on_submit(Message::PickPathGo)
                .size(12)
                .font(style::mono())
                .padding([5, 8])
                .style(style::input)
                .width(Fill),
            browser_frame(body.boxed()),
        ]
        .spacing(10);
        if let Some(e) = &f.error {
            c = c.push(error_box(e));
        }
        c = c.push(
            row![
                text(target.unwrap_or_default())
                    .size(11)
                    .font(style::mono())
                    .color(style::DIM)
                    .width(Fill)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::Start),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press(Message::CloseModal),
                button(
                    text(if hook {
                        tr::pick_hook_select()
                    } else if f.purpose.files().is_empty() {
                        tr::pick_select()
                    } else {
                        tr::pick_select_file()
                    })
                    .size(13),
                )
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(
                        target
                            .is_some()
                            .then_some(Message::PickConfirm)
                            .filter(|_| self.connected() && !self.settings.repos_busy)
                    ),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed(),
        );
        c.width(600).boxed()
    }

    /// Ctrl+P: files of the selected session by name.
    fn quick_open_card<'a>(&'a self, f: &'a QuickForm) -> El<'a> {
        let mut list: Column<El<'a>> = Column::new().spacing(1);
        let multi = self.selected_live().is_some_and(|l| l.info.repos.len() > 1);
        for (i, m) in f.results.iter().enumerate() {
            let name = crate::detail::file_name(&m.path);
            let folder = crate::detail::parent(&m.path);
            // Several repos: the folder starts with the repo name.
            let folder = if multi {
                let r = self.repo_name(&m.repo);
                if folder.is_empty() { r } else { format!("{r}/{folder}") }
            } else {
                folder.to_owned()
            };
            list = list.push(
                button(
                    row![
                        meninx_views::icons::file_icon(name),
                        text(name).size(13).wrapping(text::Wrapping::None),
                        text(folder)
                            .size(11)
                            .color(style::DIM)
                            .wrapping(text::Wrapping::None)
                            .ellipsis(text::Ellipsis::Start)
                            .width(Fill),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([4, 8])
                .width(Fill)
                .style(style::row(i == f.selected))
                .on_press(Message::QuickPick(crate::detail::qualify(&m.repo, &m.path)))
                .boxed(),
            );
        }
        if f.results.is_empty() && !f.query.is_empty() {
            list = list.push(
                container(text(tr::quick_open_none()).size(12).color(style::DIM))
                    .padding(8)
                    .boxed(),
            );
        }
        let mut c = column![
            text_input(tr::quick_open_placeholder(), &f.query)
                .id(crate::detail::QUICK_ID)
                .on_input(Message::QuickInput)
                .on_submit(Message::QuickSubmit)
                .size(14)
                .padding([7, 10])
                .style(style::input),
            scroll(list).height(Length::Shrink),
        ]
        .spacing(8);
        if let Some(e) = &f.error {
            c = c.push(error_box(e));
        }
        container(c).width(560).boxed()
    }

    /// A modal covers the window of `host`: its web views show a dimmed, frozen snapshot (see
    /// [`ServerApp::detail`]). A detached window is covered only by its own dialogs.
    pub fn web_covered(&self, pc: &Pc, host: crate::detail_hosts::Host) -> bool {
        let here = self.modal.is_some() && self.modal_host(pc) == host && !self.modal_web_unsafe;
        match host {
            crate::detail_hosts::Host::Win(_) => here,
            crate::detail_hosts::Host::Main => here || !self.on_work_page(pc),
        }
    }

    /// The window the open dialog is drawn in: a dialog from a detached window's content
    /// (unsaved-file close, definition picker) there, every other one in the app window.
    pub fn modal_host(&self, pc: &Pc) -> crate::detail_hosts::Host {
        match self.ui_host {
            crate::detail_hosts::Host::Win(n)
                if pc.dwin(n).is_some_and(|w| w.id.is_some())
                    && matches!(self.modal, Some(Modal::CloseDirty(_) | Modal::DefPicker(_))) =>
            {
                crate::detail_hosts::Host::Win(n)
            }
            _ => crate::detail_hosts::Host::Main,
        }
    }

    /// The open dialog over the window of `host`, or `space()` when it belongs to another.
    pub(crate) fn modal_layer<'p>(&'p self, pc: &'p Pc, host: crate::detail_hosts::Host) -> El<'p> {
        match &self.modal {
            Some(m) if self.modal_host(pc) == host => self.modal_view(m),
            _ => space().boxed(),
        }
    }

    // ------------------------------------------------------------------ pages

    /// The shown page other than the work page: a centred column (like Hermes Desk's
    /// `PageLayout`: 960 px wide with 32 px margins, a 40 px title row, 20 px between sections).
    fn page_view<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let f = &self.settings;
        let (title, sections): (String, Vec<El<'_>>) = match pc.prefs.page {
            Page::Work => (String::new(), Vec::new()),
            // Its own layout (list beside the rail + the picked agent): `agents_page.rs`.
            Page::Agents => return self.agents_page(pc),
            // Its own layout (list beside the rail + sections): `profiles_view.rs`.
            Page::Configurations => return self.profiles_page(pc),
            // Its own layout (list beside the rail + the picked repository), like profiles.
            Page::Repos => return self.repos_page(pc),
            // Its own layout like repos (`widgets_page.rs`).
            Page::Widgets => return self.widgets_page(pc),
            // Two tabs: the shown server's settings (left) and this PC's (`SettingsTab`).
            Page::Settings => (
                tr::settings(),
                match pc.prefs.settings_tab {
                    SettingsTab::Server => [
                        Some(pc.settings_tabs()),
                        Some(card(self.connection_status())),
                        self.auto_answers_section().map(card),
                        Some(card(self.renderers_settings_section())),
                        Some(card(self.ssh_secrets_section())),
                        Some(card(self.via_settings_section())),
                        Some(card(self.approvals_section())),
                    ]
                    .into_iter()
                    .flatten()
                    .collect(),
                    SettingsTab::Pc => pc.settings_pc_tab(),
                },
            ),
        };
        let mut c = column![
            container(text(title).size(22).font(style::bold()))
                .height(40)
                .align_y(Alignment::Center),
        ]
        .spacing(20);
        let error = match pc.prefs.page {
            Page::Configurations => f.error.as_deref(),
            _ => None,
        };
        if let Some(e) = error {
            c = c.push(error_box(e));
        }
        for s in sections {
            c = c.push(s);
        }
        let avail = pc.win.size.width - RAIL_W;
        let width = (avail - 64.0).clamp(320.0, 896.0);
        container(
            scroll(container(c.width(width)).center_x(Fill).padding([32, 0]))
                .id(crate::app::PAGE_SCROLL_ID),
        )
        .width(Fill)
        .height(Fill)
        .style(style::bg(style::BG))
        .boxed()
    }

    /// Repos page (Hermes Desk's `RepoList` + `ReposPage`): like the profiles page, the
    /// repository list sits beside the rail (the page's rail button shows / hides it) and the
    /// page shows the picked repository.
    fn repos_page<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let page = self.repo_view(pc);
        if !pc.prefs.sessions_open {
            return page;
        }
        row![self.repo_list(pc), self.list_handle(pc), page]
            .height(Fill)
            .boxed()
    }

    /// Desk's `RepoList`: title and hide button, "레포 추가" (folder picker), a path input,
    /// one row per repository.
    fn repo_list<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let f = &self.settings;
        let online = self.connected();
        let head = row![
            text(tr::nav_repos()).size(13).font(style::bold()),
            space().width(Fill),
            self.list_edit_toggle(ListKind::Repos),
            tip(
                button(icons::icon(Icon::SidebarCollapse, 16.0, style::DIM))
                    .padding(4)
                    .style(style::icon)
                    .on_press(Message::Page(Page::Repos))
                    .boxed(),
                tr::repos_hide(),
            ),
        ]
        .align_y(Alignment::Center);
        let add = button(
            row![
                icons::icon(Icon::FolderOpen, 14.0, style::ON_ACCENT),
                text(tr::repo_add()).size(13),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Fill)
        .padding([6, 10])
        .style(style::primary)
        .on_press_maybe((online && !f.repos_busy).then_some(Message::PickOpen));
        let editing = self.list_editing(ListKind::Repos);
        let mut list: Column<El<'_>> = Column::new().spacing(2);
        for r in &self.repos {
            let sel = f.repo_selected.as_deref() == Some(r.id.as_str());
            list = list.push(
                button(
                    row![
                        editing.then(|| self.list_row_box(&r.id)),
                        icons::icon(
                            Icon::GitBranch,
                            16.0,
                            if sel { style::ACCENT_TEXT } else { style::DIM },
                        ),
                        column![
                            text(r.name.as_str())
                                .size(13)
                                .wrapping(text::Wrapping::None)
                                .ellipsis(text::Ellipsis::End),
                            text(r.path.as_str())
                                .size(11)
                                .color(style::DIM)
                                .wrapping(text::Wrapping::None)
                                .ellipsis(text::Ellipsis::End),
                        ]
                        .spacing(1)
                        .width(Fill),
                        text(r.sessions.to_string()).size(10).color(style::FAINT),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .width(Fill)
                .padding([6, 8])
                .style(style::row(self.list_row_lit(ListKind::Repos, &r.id, sel)))
                .on_press(self.list_row_press(
                    ListKind::Repos,
                    &r.id,
                    Message::RepoSelect(r.id.clone()),
                ))
                .boxed(),
            );
        }
        if self.repos.is_empty() {
            list = list.push(text(tr::repos_none()).size(12).color(style::DIM).boxed());
        }
        let bar = editing.then(|| self.list_edit_bar(ListKind::Repos));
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

    /// The picked repository: name, path and "unregister (files kept)" with a confirm step in
    /// the title row, then the base branch and the sessions using it, one card each.
    fn repo_view<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let f = &self.settings;
        let online = self.connected();
        let selected = f
            .repo_selected
            .as_deref()
            .and_then(|id| self.repos.iter().find(|r| r.id == id));
        let mut c = Column::<El<'_>>::new().spacing(20);
        match selected {
            None => {
                c = c.push(
                    container(text(tr::repos_title()).size(22).font(style::bold()))
                        .height(40)
                        .align_y(Alignment::Center)
                        .boxed(),
                );
                c = c.push(text(tr::repos_note()).size(12).color(style::DIM).boxed());
                if let Some(e) = &f.repos_error {
                    c = c.push(error_box(e));
                }
                c = c.push(text(tr::repos_pick_note()).size(13).color(style::DIM).boxed());
            }
            Some(r) => {
                let users: Vec<&Live> = self
                    .sessions
                    .iter()
                    .filter(|l| l.info.repos.iter().any(|x| x.repo == r.id))
                    .collect();
                let mut sessions: Column<El<'_>> = Column::new().spacing(2);
                for l in &users {
                    let branch = l
                        .info
                        .repos
                        .iter()
                        .find(|x| x.repo == r.id)
                        .map(|x| x.branch.clone())
                        .unwrap_or_default();
                    sessions = sessions.push(
                        row![
                            text(l.info.title.as_str()).size(12).width(Fill),
                            text(branch).size(11).font(style::mono()).color(style::DIM),
                        ]
                        .spacing(8)
                        .boxed(),
                    );
                }
                if users.is_empty() {
                    sessions = sessions
                        .push(text(tr::repo_no_sessions()).size(12).color(style::DIM).boxed());
                }
                let actions: El<'_> = if f.repo_confirm {
                    row![
                        button(text(tr::repo_unregister()).size(12))
                            .padding([5, 12])
                            .style(style::danger)
                            .on_press_maybe(
                                (online && !f.repos_busy)
                                    .then(|| Message::RepoUnregister(r.id.clone()))
                            ),
                        button(text(tr::cancel()).size(12))
                            .padding([5, 12])
                            .style(style::secondary)
                            .on_press(Message::RepoConfirm(false)),
                    ]
                    .spacing(6)
                    .boxed()
                } else {
                    button(text(tr::repo_unregister_keep_files()).size(12))
                        .padding([5, 12])
                        .style(style::secondary)
                        .on_press_maybe(online.then_some(Message::RepoConfirm(true)))
                        .boxed()
                };
                c = c.push(
                    row![
                        column![
                            text(r.name.as_str())
                                .size(22)
                                .font(style::bold())
                                .wrapping(text::Wrapping::None)
                                .ellipsis(text::Ellipsis::End),
                            text(r.path.as_str())
                                .size(12)
                                .font(style::mono())
                                .color(style::DIM),
                        ]
                        .spacing(2)
                        .width(Fill),
                        actions,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .boxed(),
                );
                c = c.push(text(tr::repos_note()).size(12).color(style::DIM).boxed());
                if let Some(e) = &f.repos_error {
                    c = c.push(error_box(e));
                }
                c = c.push(card(self.base_card(r, f, online)));
                c = c.push(card(
                    column![
                        label(tr::repo_sessions_label(i18n::count(users.len()))),
                        sessions,
                    ]
                    .spacing(8)
                    .boxed(),
                ));
            }
        }
        let avail = pc.win.size.width - self.left_w(pc);
        let width = (avail - 64.0).clamp(320.0, 896.0);
        container(scroll(
            container(c.width(width)).center_x(Fill).padding([32, 0]),
        ))
        .width(Fill)
        .height(Fill)
        .style(style::bg(style::BG))
        .boxed()
    }

    /// Desk's 레포 page "기준 브랜치" card: 고정 브랜치 (`FixedBaseSettings`) or 규칙으로 자동
    /// 선택 (`BaseBranchRuleSettings`, without the "AI로 만들기" regex draft).
    fn base_card<'a>(&'a self, r: &'a meninx_client::RepoInfo, f: &'a SettingsForm, online: bool) -> El<'a> {
        let Some(b) = f.base.as_ref().filter(|b| b.repo == r.id) else {
            return column![
                label(tr::repo_base_label()),
                text(if r.base.is_empty() { tr::repo_base_unknown() } else { r.base.clone() })
                    .size(13)
                    .font(style::mono()),
            ]
            .spacing(6)
            .boxed();
        };
        let seg = |on: bool, title: String, msg: Message| {
            button(text(title).size(12))
                .padding([4, 12])
                .style(if on { style::primary } else { style::secondary })
                .on_press(msg)
        };
        let mut c = column![
            label(tr::repo_base_label()),
            row![
                seg(!b.rule_mode, tr::base_mode_fixed(), Message::BaseMode(false)),
                seg(b.rule_mode, tr::base_mode_rule(), Message::BaseMode(true)),
            ]
            .spacing(4),
        ]
        .spacing(8);
        if b.saved {
            c = c.push(text(tr::base_saved()).size(12).color(style::GREEN).boxed());
        }
        let small = |s: String| text(s).size(11).color(style::FAINT);
        let can = online && !b.busy && !f.repos_busy;
        if !b.rule_mode {
            if r.base_rule.is_some() {
                c = c.push(
                    container(text(tr::base_rule_active_warning()).size(11))
                        .padding(8)
                        .width(Fill)
                        .style(style::warn_box).boxed(),
                );
            }
            c = c.push(text(tr::base_fixed_note()).size(12).boxed());
            let refs = b.refs.as_deref();
            let missing = b.fixed.as_ref().filter(|x| {
                refs.is_some_and(|refs| {
                    !refs.contains(x)
                        && !(!x.starts_with("refs/")
                            && (refs.contains(&format!("refs/heads/{x}"))
                                || refs.contains(&format!("refs/remotes/{x}"))))
                })
            });
            let auto = Choice {
                key: String::new(),
                label: tr::base_auto(),
            };
            let mut choices = vec![auto.clone()];
            for x in refs.unwrap_or_default() {
                choices.push(Choice {
                    key: x.clone(),
                    label: x.clone(),
                });
            }
            if let Some(x) = &b.fixed
                && !choices.iter().any(|c| &c.key == x)
            {
                choices.push(Choice {
                    key: x.clone(),
                    label: if missing.is_some() { tr::base_missing(x) } else { x.clone() },
                });
            }
            let sel = match &b.fixed {
                None => Some(auto),
                Some(x) => choices.iter().find(|c| &c.key == x).cloned(),
            };
            c = c.push(small(tr::base_fixed_pick_note()).boxed());
            c = c.push(
                pick_list(sel, choices, |c: &Choice| c.label.clone())
                    .on_select(|c: Choice| Message::BaseFixed((!c.key.is_empty()).then_some(c.key)))
                    .placeholder(if refs.is_none() { tr::base_loading() } else { tr::base_auto() })
                    .text_size(12)
                    .padding([5, 8])
                    .width(Fill).boxed(),
            );
            if missing.is_some() {
                c = c.push(text(tr::base_missing_error()).size(11).color(style::RED).boxed());
            }
            c = c.push(small(tr::base_auto_note()).boxed());
            c = c.push(
                row![
                    space().width(Fill),
                    button(text(tr::base_reset_auto()).size(12))
                        .padding([4, 10])
                        .style(style::secondary)
                        .on_press_maybe(can.then_some(Message::BaseFixed(None))),
                    button(text(tr::cancel()).size(12))
                        .padding([4, 10])
                        .style(style::secondary)
                        .on_press_maybe(can.then_some(Message::BaseCancel)),
                    button(text(tr::save()).size(12))
                        .padding([4, 12])
                        .style(style::primary)
                        .on_press_maybe((can && missing.is_none() && refs.is_some()).then_some(Message::BaseFixedSave)),
                ]
                .spacing(6).boxed(),
            );
        } else {
            c = c.push(text(tr::base_rule_note()).size(12).boxed());
            c = c.push(
                row![
                    column![
                        small(tr::base_rule_remote()),
                        text_input("origin", &b.remote)
                            .on_input(Message::BaseRuleRemote)
                            .size(12)
                            .padding([5, 8])
                            .style(style::input),
                    ]
                    .spacing(3)
                    .width(140),
                    column![
                        small(tr::base_rule_pattern()),
                        text_input("release/*", &b.pattern)
                            .on_input(Message::BaseRulePattern)
                            .size(12)
                            .padding([5, 8])
                            .style(style::input),
                        small(tr::base_rule_pattern_note()),
                    ]
                    .spacing(3)
                    .width(Fill),
                ]
                .spacing(8).boxed(),
            );
            c = c.push(small(tr::base_rule_match()).boxed());
            c = c.push(
                text_input(tr::base_rule_match_placeholder(), &b.matches)
                    .on_input(Message::BaseRuleMatch)
                    .size(12)
                    .padding([5, 8])
                    .font(style::mono())
                    .style(style::input).boxed(),
            );
            c = c.push(small(tr::base_rule_version_note()).boxed());
            let pick: El<'_> = if b.preview_loading {
                text(tr::base_rule_loading()).size(12).color(style::DIM).boxed()
            } else if let Some(e) = &b.preview_error {
                text(e.as_str()).size(12).color(style::RED).boxed()
            } else if let Some(p) = &b.preview {
                let mut col: Column<El<'_>> = Column::new().spacing(2);
                col = col.push(
                    text(p.pick.clone().unwrap_or_else(tr::base_rule_no_pick))
                        .size(13)
                        .font(style::mono())
                        .color(if p.pick.is_some() { style::TEXT } else { style::RED })
                        .boxed(),
                );
                let last = r
                    .base_rule
                    .as_ref()
                    .and(r.default_base.as_ref())
                    .filter(|l| p.pick.as_ref().is_some_and(|x| x != *l));
                if let (Some(last), Some(pick)) = (last, &p.pick) {
                    col = col.push(small(tr::base_rule_last_pick(last, pick)).boxed());
                }
                for m in p.matched.iter().take(8) {
                    col = col.push(text(format!("✓ {m}")).size(11).font(style::mono()).color(style::DIM).boxed());
                }
                for x in p.excluded.iter().take(8) {
                    col = col.push(
                        text(format!("✕ {x} — {}", tr::base_rule_excluded()))
                            .size(11)
                            .font(style::mono())
                            .color(style::FAINT)
                            .boxed(),
                    );
                }
                col.boxed()
            } else {
                space().boxed()
            };
            c = c.push(
                row![
                    small(tr::base_rule_current()),
                    space().width(Fill),
                    button(text(tr::base_rule_recheck()).size(11))
                        .padding([3, 8])
                        .style(style::secondary)
                        .on_press_maybe((can && !b.preview_loading).then_some(Message::BaseRuleCheck)),
                ]
                .align_y(Alignment::Center).boxed(),
            );
            c = c.push(container(pick).padding([6, 8]).width(Fill).style(style::bg(style::HEADER)).boxed());
            c = c.push(
                row![
                    space().width(Fill),
                    button(text(tr::base_rule_clear()).size(12))
                        .padding([4, 10])
                        .style(style::secondary)
                        .on_press_maybe((can && r.base_rule.is_some()).then_some(Message::BaseRuleClear)),
                    button(text(tr::cancel()).size(12))
                        .padding([4, 10])
                        .style(style::secondary)
                        .on_press_maybe(can.then_some(Message::BaseCancel)),
                    button(text(tr::save()).size(12))
                        .padding([4, 12])
                        .style(style::primary)
                        .on_press_maybe(can.then_some(Message::BaseRuleSave)),
                ]
                .spacing(6).boxed(),
            );
        }
        container(c)
            .padding(10)
            .width(Fill)
            .style(style::card)
            .boxed()
    }

    // ------------------------------------------------------------------ modals

    /// Configurations as pick-list entries (bot profiles are not for sessions: `docs/bots.md`).
    pub(crate) fn config_choices(&self) -> Vec<Choice> {
        self.configs
            .iter()
            .filter(|c| c.bot.is_none())
            .map(|c| Choice {
                key: c.slug.clone(),
                label: c.name.clone(),
            })
            .collect()
    }

    /// The profiles a session can be started with: 프로필 없음 (an empty slug: nothing of a
    /// profile is layered on the agent), then [`Self::config_choices`].
    pub(crate) fn session_config_choices(&self) -> Vec<Choice> {
        let mut v = vec![Choice {
            key: String::new(),
            label: tr::configuration_none(),
        }];
        v.extend(self.config_choices());
        v
    }

    fn modal_view<'a>(&'a self, modal: &'a Modal) -> El<'a> {
        let card = match modal {
            Modal::NewSession(f) => {
                let providers = self.providers.iter().filter(|p| p.detection.usable).fold(
                    row![].spacing(6),
                    |r, p| {
                        let (g, c) = provider_glyph(self, &p.id);
                        r.push(
                            button(
                                row![text(g).color(c).size(13), text(p.name.as_str()).size(13)]
                                    .spacing(6),
                            )
                            .padding([5, 12])
                            .style(style::choice(f.provider == p.id))
                            .on_press(Message::NewProvider(p.id.clone()))
                            .boxed(),
                        )
                    },
                );
                let configs = self.session_config_choices();
                let config_sel = configs.iter().find(|c| c.key == f.configuration).cloned();
                let config_note: El<'_> = if f.configuration.is_empty() {
                    text(tr::configuration_none_note()).size(11).color(style::DIM).boxed()
                } else {
                    space().height(0).boxed()
                };
                let with_accounts = self.provider(&f.provider).is_some_and(|p| p.caps.accounts);
                let accounts: Vec<Choice> = std::iter::once(Choice {
                    key: String::new(),
                    label: tr::account_default(),
                })
                .chain(
                    self.accounts
                        .iter()
                        .filter(|a| a.provider == f.provider)
                        .map(|a| Choice {
                            key: a.slug.clone(),
                            label: a.name.clone(),
                        }),
                )
                .collect();
                let account_sel = accounts
                    .iter()
                    .find(|c| c.key == f.account.clone().unwrap_or_default())
                    .cloned();
                let account_row: El<'_> = if with_accounts {
                    column![
                        label(tr::account_label()),
                        pick_list(account_sel, accounts, |c: &Choice| c.label.clone())
                            .on_select(|c: Choice| Message::NewAccount(c.key))
                            .text_size(13)
                            .padding([5, 8])
                            .width(Fill),
                    ]
                    .spacing(8)
                    .boxed()
                } else {
                    space().height(0).boxed()
                };
                // 부모 세션으로 묶기: the sessions to group first, then the new parent as a new
                // session.
                let group: El<'_> = match &f.group {
                    Some(g) => self.group_sessions_section(g, f.busy),
                    None => space().height(0).boxed(),
                };
                let body = column![
                    group,
                    label(tr::agent_label()),
                    providers,
                    account_row,
                    label(tr::configuration_label()),
                    pick_list(config_sel, configs, |c: &Choice| c.label.clone())
                        .on_select(|c: Choice| Message::NewConfiguration(c.key))
                        .text_size(13)
                        .padding([5, 8])
                        .width(Fill),
                    config_note,
                    label(tr::title_label()),
                    text_input(
                        if f.group.is_some() { tr::child_title_placeholder() } else { tr::title_placeholder() },
                        &f.title,
                    )
                        .id(NEW_TITLE_ID)
                        .on_input(Message::NewTitle)
                        .on_submit(Message::NewSubmit)
                        .size(13)
                        .padding([6, 8])
                        .style(style::input),
                    self.new_workspace_section(f),
                ]
                .spacing(8);
                // The title and the buttons stay put; the fields between them scroll when the
                // dialog would be taller than the window (`fit_up_to_room`: as tall as the
                // fields, at most the room the title and buttons leave).
                let mut c = match &f.group {
                    Some(_) => column![
                        text(tr::group_dialog_title()).size(18).font(style::bold()),
                        text(tr::group_dialog_body()).size(12).color(style::DIM),
                    ],
                    None => column![text(tr::new_session()).size(18).font(style::bold())],
                }
                .spacing(8)
                .push(scroll(body).height(fit_up_to_room()).spacing(6).boxed());
                if let Some(e) = &f.error {
                    c = c.push(error_box(e));
                }
                c = c.push(
                    row![
                        space().width(Fill),
                        button(text(tr::cancel()).size(13))
                            .padding([6, 14])
                            .style(style::secondary)
                            .on_press(Message::CloseModal),
                        button(
                            text(match &f.group {
                                _ if f.busy => tr::creating(),
                                Some(g) => tr::group_create(i18n::count(g.ids.len())),
                                None => tr::create(),
                            })
                            .size(13)
                        )
                        .padding([6, 14])
                        .style(style::primary)
                        .on_press_maybe(
                            (!f.busy && f.group.as_ref().is_none_or(|g| !g.ids.is_empty()))
                                .then_some(Message::NewSubmit)
                                .filter(|_| self.connected())
                        ),
                    ]
                    .spacing(8)
                    .boxed(),
                );
                c.width(520).boxed()
            }
            Modal::Delete(f) => {
                let s = self.live(&f.id).map(|l| &l.info);
                let title = s.map(|s| s.title.as_str()).unwrap_or("?");
                // Only a worktree session has worktrees and branches of its own: 원본 레포,
                // bot, 지정 경로 and login-terminal sessions get no choice (a 지정 경로 session's
                // folder always goes, its work folder stays; the original checkout is never
                // touched).
                let no_worktrees = s.is_some_and(|s| {
                    s.mode != meninx_client::SessionMode::Workspace
                        || s.kind == meninx_client::SessionKind::Login
                });
                let mut c = column![
                    text(tr::delete_session_title(title))
                        .size(18)
                        .font(style::bold()),
                    text(tr::delete_session_body()).size(13).color(style::DIM),
                ]
                .spacing(10);
                if !no_worktrees {
                    c = c.push(
                        checkbox(f.remove_worktree)
                            .label(tr::delete_remove_worktree())
                            .on_toggle(Message::DeleteWorktree)
                            .size(16)
                            .text_size(13)
                            .boxed(),
                    );
                    c = c.push(
                        checkbox(f.delete_branch)
                            .label(tr::delete_branch())
                            .on_toggle_maybe(f.remove_worktree.then_some(Message::DeleteBranch))
                            .size(16)
                            .text_size(13)
                            .boxed(),
                    );
                }
                if let Some(s) = s {
                    let mut lines = vec![s.root.clone()];
                    if !no_worktrees {
                        lines.extend(
                            s.repos
                                .iter()
                                .map(|r| format!("  {}  ({})", r.path, r.branch)),
                        );
                    }
                    c = c.push(
                        text(lines.join("\n"))
                            .size(11)
                            .font(style::mono())
                            .color(style::FAINT)
                            .boxed(),
                    );
                }
                c = c.push(
                    row![
                        space().width(Fill),
                        button(text(tr::cancel()).size(13))
                            .padding([6, 14])
                            .style(style::secondary)
                            .on_press(Message::CloseModal),
                        button(text(tr::delete()).size(13))
                            .padding([6, 14])
                            .style(style::danger)
                            .on_press_maybe(self.connected().then_some(Message::DeleteConfirm)),
                    ]
                    .spacing(8)
                    .boxed(),
                );
                c.width(480).boxed()
            }
            Modal::QuickOpen(f) => self.quick_open_card(f),
            Modal::Changes(f) => self.changes_modal_card(f),
            Modal::Footer(f) => self.footer_modal_card(f),
            Modal::SkillEdit(f) => self.skill_modal_card(f),
            Modal::AddProfile => self.add_profile_card(),
            Modal::HookHelp => crate::bot_profile_ui::hook_help_card(),
            Modal::ViaEnter(f) => self.via_enter_card(f),
            Modal::NewChild(f) => self.child_card(f),
            Modal::Handoff(f) => self.handoff_card(f),
            Modal::BulkDelete(f) => self.bulk_delete_card(f),
            Modal::ListDelete(f) => self.list_delete_card(f),
            Modal::RestartOldServer(f) => self.old_server_card(f),
            Modal::WidgetRegister(f) => self.widget_register_card(f),
            Modal::Approval(f) => self.approval_card(f),
            Modal::PickRoot(f) => self.pick_root_card(f),
            Modal::RendererInstall(f) => self.renderer_install_card(f),
            Modal::SessionRepos(f) => self.session_repos_card(f),
            Modal::InitRepo(f) => {
                // Desk's `ws:pickRepo` question for a plain folder.
                let mut c = column![
                    text(tr::init_repo_title()).size(18).font(style::bold()),
                    text(f.path.as_str()).size(12).font(style::mono()).color(style::DIM),
                    text(tr::init_repo_message()).size(13),
                    text(tr::init_repo_detail()).size(12).color(style::DIM),
                    text(tr::init_repo_no_remote()).size(12).color(style::DIM),
                ]
                .spacing(10);
                if let Some(e) = &f.error {
                    c = c.push(error_box(e));
                }
                c.push(
                    row![
                        space().width(Fill),
                        button(text(tr::cancel()).size(13))
                            .padding([6, 14])
                            .style(style::secondary)
                            .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                        button(text(tr::init_repo_confirm()).size(13))
                            .padding([6, 14])
                            .style(style::primary)
                            .on_press_maybe(
                                (!f.busy && self.connected()).then_some(Message::RepoInitConfirm)
                            ),
                    ]
                    .spacing(8)
                    .boxed(),
                )
                .width(480)
                .boxed()
            }
            Modal::DefPicker(f) => {
                let mut list = Column::new().spacing(2);
                for (i, t) in f.targets.iter().enumerate() {
                    list = list.push(
                        button(
                            column![
                                row![
                                    meninx_views::icons::file_icon(crate::detail::file_name(&t.path)),
                                    text(format!("{}:{}", t.path, t.line)).size(12),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                                text(t.preview.as_str())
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
                        .style(style::row(false))
                        .on_press(Message::DefPick(i))
                        .boxed(),
                    );
                }
                column![
                    text(tr::def_pick_title(&f.name)).size(16).font(style::bold()),
                    scroll(list).height(Length::Shrink),
                ]
                .spacing(10)
                .width(560)
                .boxed()
            }
            Modal::DeleteEntry(f) => {
                let name = crate::detail::file_name(&f.path);
                let many = !f.more.is_empty();
                let mut c = column![
                    text(if many {
                        tr::delete_many_title(f.more.len() as i64 + 1)
                    } else {
                        tr::delete_entry_title(name)
                    })
                    .size(18)
                    .font(style::bold()),
                    text(if self.live(&f.session).is_some_and(|l| crate::via_ui::root_of(l, &f.repo).is_some()) {
                        // Nor behind a command prefix.
                        tr::delete_via_body()
                    } else if self.live(&f.session).is_some_and(|l| l.info.remote_of(&f.repo).is_some()) {
                        // No recycle bin over SFTP.
                        tr::delete_remote_body()
                    } else if many {
                        tr::delete_many_body()
                    } else if f.is_dir {
                        tr::delete_folder_body()
                    } else {
                        tr::delete_entry_body()
                    })
                    .size(13)
                    .color(style::DIM),
                    text(f.path.as_str())
                        .size(11)
                        .font(style::mono())
                        .color(style::FAINT),
                ]
                .spacing(10);
                if let Some(e) = &f.error {
                    c = c.push(error_box(e));
                }
                c = c.push(
                    row![
                        space().width(Fill),
                        button(text(tr::cancel()).size(13))
                            .padding([6, 14])
                            .style(style::secondary)
                            .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                        button(text(if f.busy { tr::deleting() } else { tr::delete() }).size(13))
                            .padding([6, 14])
                            .style(style::danger)
                            .on_press_maybe(
                                (!f.busy)
                                    .then_some(Message::DeleteEntryConfirm)
                                    .filter(|_| self.connected())
                            ),
                    ]
                    .spacing(8)
                    .boxed(),
                );
                c.width(460).boxed()
            }
            // One file: "save “x”?"; several items: Desk's 저장하지 않은 변경 with the list.
            Modal::CloseDirty(f) if f.keys.len() == 1 && f.dirty.len() == 1 => column![
                text(tr::unsaved_title(crate::detail::file_name(&f.dirty[0])))
                    .size(18)
                    .font(style::bold()),
                text(tr::unsaved_body()).size(13).color(style::DIM),
                row![
                    button(text(tr::cancel()).size(13))
                        .padding([6, 14])
                        .style(style::secondary)
                        .on_press(Message::CloseModal),
                    space().width(Fill),
                    button(text(tr::dont_save()).size(13))
                        .padding([6, 14])
                        .style(style::danger)
                        .on_press(Message::CloseDirtyDiscard),
                    button(text(tr::save()).size(13))
                        .padding([6, 14])
                        .style(style::primary)
                        .on_press_maybe(self.when_connected(Message::CloseDirtySave)),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .width(460)
            .boxed(),
            Modal::CloseDirty(f) => {
                let mut names = Column::new().spacing(2);
                for p in &f.dirty {
                    names = names.push(text(crate::detail::file_name(p)).size(12).font(style::mono()));
                }
                column![
                    text(tr::close_many_title()).size(18).font(style::bold()),
                    text(tr::close_many_body()).size(13).color(style::DIM),
                    names,
                    row![
                        button(text(tr::cancel()).size(13))
                            .padding([6, 14])
                            .style(style::secondary)
                            .on_press(Message::CloseModal),
                        space().width(Fill),
                        button(text(tr::close_many_discard()).size(13))
                            .padding([6, 14])
                            .style(style::danger)
                            .on_press(Message::CloseDirtyDiscard),
                        button(text(tr::close_many_save()).size(13))
                            .padding([6, 14])
                            .style(style::primary)
                            .on_press_maybe(self.when_connected(Message::CloseDirtySave)),
                    ]
                    .spacing(8),
                ]
                .spacing(10)
                .width(460)
                .boxed()
            }
        };
        // Closing an approval or a widget registration refuses it: a stray click beside the
        // dialog must not answer it, only its buttons (or Escape) do.
        let close = (!matches!(modal, Modal::Approval(_) | Modal::WidgetRegister(_))).then_some(Message::CloseModal);
        crate::browser::dialog(card, close)
    }
}


/// The navigation rail: the app's (its page and the notification bell), whichever server is shown.
impl Pc {
    // ------------------------------------------------------------------ rail

    /// Icon and tooltip of a rail page button. On its own page the work button toggles the
    /// session list: hovered it shows the collapse / expand icon, and its tooltip says so.
    pub fn rail_entry(&self, page: Page) -> (Icon, String) {
        let (icon, label) = match page {
            Page::Work => (Icon::Messages, tr::nav_work()),
            Page::Agents => (Icon::Robot, tr::nav_agents()),
            Page::Configurations => (Icon::Stack2, tr::nav_configurations()),
            Page::Repos => (Icon::GitBranch, tr::nav_repos()),
            Page::Widgets => (Icon::Puzzle, tr::nav_widgets()),
            Page::Settings => (Icon::Settings, tr::settings()),
        };
        // On its own page the work / agents / profiles / repos / widgets button shows or hides the
        // list beside the rail.
        if page != self.prefs.page
            || !matches!(page, Page::Work | Page::Agents | Page::Configurations | Page::Repos | Page::Widgets)
        {
            return (icon, label);
        }
        let open = self.prefs.sessions_open;
        let icon = match (self.rail_hover == Some(page), open) {
            (false, _) => icon,
            (true, true) => Icon::SidebarCollapse,
            (true, false) => Icon::SidebarExpand,
        };
        let label = match (page, open) {
            (Page::Work, true) => tr::sessions_hide(),
            (Page::Work, false) => tr::sessions_show(),
            (Page::Repos, true) => tr::repos_hide(),
            (Page::Repos, false) => tr::repos_show(),
            (Page::Widgets, true) => tr::widgets_hide(),
            (Page::Widgets, false) => tr::widgets_show(),
            (Page::Agents, true) => tr::agents_hide(),
            (Page::Agents, false) => tr::agents_show(),
            (_, true) => tr::profiles_hide(),
            (_, false) => tr::profiles_show(),
        };
        (icon, label)
    }

    /// Navigation rail (Hermes Desk's `NavRail`): 64 px, 44 px buttons 6 px apart (the server
    /// indicator is in the app footer).
    pub(crate) fn rail(&self) -> El<'_> {
        let link = |icon: Icon, active: bool, msg: Message| {
            let color = if active {
                style::RAIL_ACTIVE_ICON
            } else {
                style::RAIL_ICON
            };
            button(container(icons::icon(icon, 22.0, color)).center(44))
                .width(44)
                .height(44)
                .padding(0)
                .style(style::rail_link(active))
                .on_press(msg)
        };
        let tip = |content: El<'static>, label: String| -> El<'static> {
            tooltip(
                content,
                meninx_web::no_input(container(text(label).size(14)).padding([5, 10]).style(style::rail_tip)),
            )
            .position(tooltip::Position::Right)
            .gap(8)
            .boxed()
        };
        let mut top: Column<El<'_>> = Column::new().spacing(6).align_x(Alignment::Center);
        for page in [
            Page::Work,
            Page::Configurations,
            Page::Repos,
            Page::Widgets,
            Page::Agents,
            Page::Settings,
        ] {
            let (icon, label) = self.rail_entry(page);
            let mut b: El<'static> = link(icon, self.prefs.page == page, Message::Page(page)).boxed();
            if matches!(page, Page::Work | Page::Agents | Page::Configurations | Page::Repos | Page::Widgets) {
                b = mouse_area(b)
                    .on_enter(Message::RailHover(page, true))
                    .on_exit(Message::RailHover(page, false))
                    .boxed();
            }
            // The active page also gets an accent bar on the rail's left edge, 11 px in from the
            // button's top and bottom.
            let bar: El<'_> = if self.prefs.page == page {
                container(
                    container(space())
                        .width(3)
                        .height(22)
                        .style(style::rail_accent),
                )
                .padding(iced::Padding {
                    top: 11.0,
                    ..iced::Padding::ZERO
                })
                .boxed()
            } else {
                space().boxed()
            };
            top = top.push(
                stack![container(tip(b, label)).center_x(Fill), bar]
                    .width(Fill)
                    .boxed(),
            );
        }
        let col = column![top.height(Fill), self.notice_bell()]
        .spacing(6)
        .width(Fill)
        .align_x(Alignment::Center)
        .padding(iced::Padding {
            top: 12.0,
            bottom: 12.0,
            ..iced::Padding::ZERO
        });
        row![
            container(col)
                .width(RAIL_W - 1.0)
                .height(Fill)
                .style(style::bg(style::RAIL)),
            container(space())
                .width(1)
                .height(Fill)
                .style(style::bg(style::RAIL_BORDER)),
        ]
        .boxed()
    }

}

#[cfg(test)]
mod tests {
    #[test]
    fn fit_up_to_room_is_fluid_max() {
        // The session row's title relies on this exact length (see `fit_up_to_room`).
        assert_eq!(format!("{:?}", super::fit_up_to_room()), "Fluid(Max)");
    }
}
