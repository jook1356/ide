//! The server list in one app (`docs/multi-server.md`): the title bar's server menu, the
//! settings page's server list, and what an `App` does when the shell shows or hides it.

use crate::pc::Pc;
use iced::widget::{Column, button, column, container, mouse_area, pin, row, space, stack, text, text_input};
use iced::{Alignment, Color, Element, Fill, Task, Widget as _};
use meninx_client::AgentActivity;

use crate::app::{App, Conn, Message, Modal, SSH_HOST_ID};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::old_server::OldServerMsg;
use crate::shell::{LinkState, ServerBrief};
use crate::style;
use crate::ui_state::{LOCAL_SERVER, ServerEntry, ServerPref, new_server_id};

type El<'a> = Element<'a, Message>;

const DOT: &str = "●";
const MENU_W: f32 = 300.0;
/// Where the server button or tabs start in the app window's title bar.
fn lead_x() -> f32 {
    crate::frame::lead_x(crate::frame::APP_TITLE)
}
/// Title bar room the server tabs leave free on the right: a place to drag the window by.
const TABS_DRAG_ROOM: f32 = 160.0;
/// The server tabs' spacing, and the width of the menu button after them.
const TAB_GAP: f32 = 2.0;
const TABS_MENU_W: f32 = 28.0;

/// The question badge's blink: one step (bright or faded) this long, faded to this alpha.
pub(crate) const BLINK_STEP: std::time::Duration = std::time::Duration::from_millis(600);
const BLINK_DIM_ALPHA: f32 = 0.3;

/// Gap between the window's edge and a popover kept inside it.
const EDGE_GAP: f32 = 8.0;

/// The count pill's label: "9+" over nine.
fn pill_label(n: usize) -> String {
    if n > 9 { "9+".to_owned() } else { n.to_string() }
}

/// The count badge of server `b`'s tab (not the shown one's): red with the agent questions
/// waiting there (approvals), else amber with the sessions waiting for the user, else green
/// with the new answers.
fn tab_badge(b: &ServerBrief, shown: bool) -> Option<(usize, Color)> {
    if shown || b.state != LinkState::Connected {
        None
    } else if b.asking > 0 {
        Some((b.asking, style::RED))
    } else if b.waiting > 0 {
        Some((b.waiting, style::AMBER))
    } else if b.fresh > 0 {
        Some((b.fresh, style::GREEN))
    } else {
        None
    }
}

/// A server tab's width as [`App::server_tabs`] lays it out: padding, dot, name and badge.
/// The name is measured in bold for every tab (the shown one is bold): picking another tab
/// does not change the tabs' widths, so the ones after it and the chevron stay where they are.
fn tab_w(b: &ServerBrief, shown: bool) -> f32 {
    let font = style::bold();
    let badge = tab_badge(b, shown).map_or(0.0, |(n, _)| {
        6.0 + 2.0 * 5.0 + style::text_width(&pill_label(n), 10.0, style::bold())
    });
    2.0 * 8.0 + style::text_width(DOT, 9.0, style::ui()) + 6.0 + style::text_width(&b.name, 12.0, font) + badge
}

fn state_color(s: LinkState) -> Color {
    match s {
        LinkState::Connected => style::GREEN,
        LinkState::Connecting => style::AMBER,
        LinkState::Lost => style::RED,
        LinkState::Off => style::FAINT,
    }
}

/// The title bar's count badge: a filled pill, "9+" over nine (like the bell's).
fn count_pill<'a>(n: usize, color: Color) -> El<'a> {
    container(text(pill_label(n)).size(10).color(style::BG).font(style::bold()))
        .padding([0, 5])
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: iced::Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .boxed()
}

/// A server menu row's count chip: tinted ground and border in `color`.
fn chip<'a>(label: String, color: Color) -> El<'a> {
    container(
        text(label)
            .size(10)
            .color(color)
            .font(style::bold())
            .wrapping(text::Wrapping::None),
    )
    .padding([1, 7])
    .style(move |_| container::Style {
        background: Some(Color { a: 0.14, ..color }.into()),
        border: iced::Border {
            color: Color { a: 0.4, ..color },
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    })
    .boxed()
}

impl App {
    /// The server's name: Local's in the UI language (it follows a change), else the list's.
    pub fn display_name(&self) -> String {
        if self.server_id == LOCAL_SERVER && self.target.local {
            tr::conn_local()
        } else {
            self.server_name.clone()
        }
    }

    /// This server's line in the server menu.
    pub fn brief(&self) -> ServerBrief {
        let state = match &self.conn {
            Conn::Connected(_) => LinkState::Connected,
            Conn::Connecting | Conn::Reconnecting => LinkState::Connecting,
            Conn::Disconnected(_) if self.link.is_some() => LinkState::Lost,
            Conn::Disconnected(_) => LinkState::Off,
        };
        let count = |a: AgentActivity| {
            self.sessions
                .iter()
                .filter(|l| l.state.is_alive() && l.info.activity == a)
                .count()
        };
        ServerBrief {
            id: self.server_id.clone(),
            name: self.display_name(),
            detail: self.server_label(),
            state,
            working: count(AgentActivity::Working),
            waiting: count(AgentActivity::NeedsInput),
            outdated: self.server_outdated,
            fresh: self.new_answers.len(),
            asking: self.approvals_asking(),
        }
    }

    /// Web view `view` is one of this server's tabs (its events and requests come here).
    pub fn owns_view(&self, view: meninx_web::ViewId) -> bool {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .any(|b| b.view.as_ref().is_some_and(|v| v.id() == view))
    }

    /// Another server is shown: close menus, hide the web views, close the detail window
    /// (it stays detached in the UI state and reopens when this server is shown again).
    pub fn suspend(&mut self, pc: &mut Pc) -> Task<Message> {
        self.shown = false;
        pc.server_menu = false;
        self.session_menu = None;
        self.item_menu = None;
        self.focused = false;
        self.sync_browsers(pc, None);
        match self.detail_window.take() {
            Some(id) => {
                self.detail_window_ready = false;
                crate::detail_window::save_placement(id).chain(iced::window::close(id))
            }
            None => Task::none(),
        }
    }

    /// This server is shown again (after [`App::suspend`]): its web view, detail area and
    /// detail window.
    pub fn resume(&mut self, pc: &mut Pc) -> Task<Message> {
        self.shown = true;
        let shown = self.shown_browser();
        self.sync_browsers(pc, shown);
        for l in &mut self.sessions {
            l.detail.stale = true;
        }
        Task::batch([self.sync_detail(pc), self.sync_detail_window(pc), self.after_select(pc)])
    }

    /// Server menu and settings -> servers messages (the shell takes `PickServer` and
    /// `ServerRetry` for other servers first).
    pub(crate) fn on_server_msg(&mut self, pc: &mut Pc, m: Message) -> Task<Message> {
        match m {
            Message::ServerMenu(open) => pc.server_menu = open,
            Message::PickServer(_) => pc.server_menu = false,
            Message::GoServer(id) => return Task::done(Message::PickServer(id)),
            // A late step after the questions ended stays bright.
            Message::Blink => pc.blink_dim = !pc.blink_dim && self.others_asking(pc),
            Message::ServerRetry(id) => {
                pc.server_menu = false;
                if id == self.server_id {
                    return self.update(pc, Message::Retry);
                }
            }
            Message::ServerManage => {
                pc.server_menu = false;
                return self.update(pc, Message::SettingsTab(crate::ui_state::SettingsTab::Pc));
            }
            Message::ServerEdit(None) => {
                if matches!(self.modal, Some(Modal::Server(_))) {
                    self.modal = None;
                }
            }
            Message::ServerEdit(Some(id)) => {
                // Connection files may have changed since the start.
                crate::connections::reload();
                let entry = pc.prefs.servers.iter().find(|e| e.id == id);
                let mut f = ServerForm::new(id.clone(), entry);
                // Its browser routes live in its own `App` / UI state file.
                f.routes = if id == self.server_id {
                    self.ui.browser_routes.clone()
                } else if id.is_empty() {
                    Default::default()
                } else {
                    crate::ui_state::ServerUi::load(&pc.data_dir, &id)
                        .browser_routes
                };
                f.browser = f.routes.all || !f.routes.hosts.is_empty();
                self.modal = Some(Modal::Server(f));
                return iced::widget::operation::focus(SSH_HOST_ID);
            }
            Message::ServerRemove(id) => {
                crate::script::log(&format!("server list: remove {id}"));
                pc.prefs.servers.retain(|e| e.id != id);
                if pc.prefs.current_server == id {
                    pc.prefs.current_server = LOCAL_SERVER.to_owned();
                }
                self.save_ui();
            }
            Message::ServerAutoConnect(id, on) => {
                if let Some(e) = pc.prefs.servers.iter_mut().find(|e| e.id == id) {
                    e.auto_connect = on;
                }
                self.save_ui();
            }
            Message::ServerTested(n, t, windows) => {
                if let Some(Modal::Server(f)) = &mut self.modal
                    && f.test.run() == Some(n)
                {
                    f.test = t;
                    // The host's OS, saved with the entry: an empty server command follows it.
                    if let Some(w) = windows {
                        f.windows = w;
                    }
                }
            }
            m => return self.on_server_form(pc, m),
        }
        Task::none()
    }

    /// The server dialog's own messages (it is open).
    fn on_server_form(&mut self, pc: &mut Pc, m: Message) -> Task<Message> {
        let Some(Modal::Server(f)) = &mut self.modal else {
            return Task::none();
        };
        match m {
            Message::SettingsSshName(v) => f.name = v,
            Message::SettingsSshHost(v) => {
                f.host = v;
                f.error = None;
                f.test = ServerTest::Idle;
                // Another host: its OS is found again by the check.
                f.windows = false;
            }
            Message::SettingsSshCommand(v) => {
                f.command = v;
                f.test = ServerTest::Idle;
            }
            Message::ServerFormVia(v) => {
                f.via = v;
                f.error = None;
                f.test = ServerTest::Idle;
                f.windows = false;
            }
            Message::ServerFormAdvanced => f.advanced = !f.advanced,
            Message::ServerFormAuto(on) => f.auto_connect = on,
            Message::ServerFormBrowser => f.browser = !f.browser,
            Message::ServerFormRouteInput(v) => {
                f.route_input = v;
                f.route_error = None;
            }
            Message::ServerFormRouteAdd => match crate::remote_browser::add_route(&mut f.routes, &f.route_input) {
                Ok(()) => {
                    f.route_input.clear();
                    f.route_error = None;
                }
                Err(e) => f.route_error = Some(e),
            },
            Message::ServerFormRouteRemove(i) => {
                if i < f.routes.hosts.len() {
                    f.routes.hosts.remove(i);
                }
            }
            Message::ServerFormRouteAll(on) => f.routes.all = on,
            Message::ServerTest | Message::ServerInstall => {
                let pref = match f.pref() {
                    Ok(p) => p,
                    Err(e) => {
                        f.error = Some(e);
                        return Task::none();
                    }
                };
                let n = next_test();
                let install = match (&m, &f.test) {
                    (Message::ServerInstall, ServerTest::Missing { platform, .. }) => {
                        Some((platform.clone(), Fix::Install))
                    }
                    (Message::ServerInstall, ServerTest::Differs { platform, incompatible, .. }) => {
                        Some((platform.clone(), if *incompatible { Fix::Restart } else { Fix::Install }))
                    }
                    // The installed build is kept; the restart lets the next connection start it.
                    (Message::ServerInstall, ServerTest::Stale { platform, .. }) => {
                        Some((platform.clone(), Fix::Restart))
                    }
                    (Message::ServerInstall, ServerTest::Respawned { platform, .. }) => {
                        Some((platform.clone(), Fix::StopApp))
                    }
                    (Message::ServerInstall, _) => return Task::none(),
                    _ => None,
                };
                f.test = if install.is_some() { ServerTest::Installing(n) } else { ServerTest::Running(n) };
                return Task::perform(check_server(pref, install), move |(t, c)| Message::ServerTested(n, t, c));
            }
            Message::SettingsApplyServer => {
                let pref = match f.pref() {
                    Ok(p) => p,
                    Err(e) => {
                        f.error = Some(e);
                        return Task::none();
                    }
                };
                let name = match f.name.trim() {
                    "" => f.host.trim().to_owned(),
                    n => n.to_owned(),
                };
                let (id, auto_connect) = (f.id.clone(), f.auto_connect);
                crate::script::log(&format!("server list: {id:?} = {name} {pref:?}"));
                if id.is_empty() {
                    let id = new_server_id(&name, &pc.prefs.servers);
                    pc.prefs.servers.push(ServerEntry {
                        id,
                        name,
                        pref,
                        auto_connect,
                    });
                } else if let Some(e) = pc.prefs.servers.iter_mut().find(|e| e.id == id) {
                    e.name = name;
                    e.pref = pref;
                    e.auto_connect = auto_connect;
                }
                // A text still in the add field counts when it is valid.
                let mut routes = f.routes.clone();
                let _ = crate::remote_browser::add_route(&mut routes, &f.route_input);
                self.modal = None;
                self.save_ui();
                if !id.is_empty() {
                    return Task::done(Message::SetBrowserRoutes(id, routes));
                }
            }
            _ => {}
        }
        Task::none()
    }

    // ------------------------------------------------------------------ title bar

    /// The server tabs' width, when there are two servers or more and they fit the title bar
    /// beside the brand, the window's buttons and some room to drag it by; else `None` (the
    /// drop-down button).
    fn tabs_w(&self, pc: &Pc) -> Option<f32> {
        if pc.servers.len() < 2 {
            return None;
        }
        let tabs: f32 = pc
            .servers
            .iter()
            .map(|b| tab_w(b, b.id == self.server_id).ceil() + TAB_GAP)
            .sum();
        let w = tabs + TABS_MENU_W;
        let room = self.window_size.width - lead_x() - crate::frame::WINDOW_BUTTONS_W - TABS_DRAG_ROOM;
        (w <= room).then_some(w)
    }

    /// The title bar's server control: tabs when the window is wide enough
    /// ([`App::server_tabs`]), else the drop-down button.
    pub(crate) fn server_button<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        if self.tabs_w(pc).is_some() {
            self.server_tabs(pc)
        } else {
            self.server_dropdown(pc)
        }
    }

    /// One tab per server (its connection dot, its name, and for the others a count badge),
    /// then a button that opens the server menu (counts, retry, 서버 관리).
    fn server_tabs<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let mut r = row![].spacing(TAB_GAP).align_y(Alignment::Center);
        for b in &pc.servers {
            let shown = b.id == self.server_id;
            let mut line = row![
                text(DOT).size(9).color(state_color(b.state)),
                text(b.name.as_str())
                    .size(12)
                    .color(if shown { style::TEXT } else { style::DIM })
                    .font(if shown { style::bold() } else { iced::Font::default() })
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            let badge = tab_badge(b, shown);
            if let Some((n, color)) = badge {
                line = line.push(count_pill(n, self.blinked(pc, color)));
            }
            // A fixed width ([`tab_w`], the name in bold), the content centred in it.
            let tab = button(container(line).center_x(Fill))
                .width(tab_w(b, shown).ceil())
                .padding([3, 8])
                .style(style::row(shown))
                .on_press_maybe((!shown).then(|| Message::PickServer(b.id.clone())))
                .boxed();
            r = r.push(if badge.is_some() {
                let tip = if b.asking > 0 {
                    tr::server_tab_asking_tip(b.asking as i64)
                } else {
                    tr::server_tab_badge_tip(b.waiting as i64, b.fresh as i64)
                };
                crate::view::tip(tab, tip)
            } else {
                tab
            });
        }
        let menu = button(icons::icon(Icon::ChevronDown, 12.0, style::DIM))
            .width(TABS_MENU_W)
            .padding([5, 8])
            .style(style::row(pc.server_menu))
            .on_press(Message::ServerMenu(!pc.server_menu))
            .boxed();
        r.push(if pc.server_menu {
            menu
        } else {
            crate::view::tip(menu, tr::server_menu_tip())
        })
        .boxed()
    }

    /// Another connected server has agent questions: its red badge blinks (`Message::Blink`).
    pub(crate) fn others_asking(&self, pc: &Pc) -> bool {
        pc.servers
            .iter()
            .any(|b| b.id != self.server_id && b.state == LinkState::Connected && b.asking > 0)
    }

    /// A badge colour as drawn now: the questions' red fades every other blink step.
    fn blinked(&self, pc: &Pc, color: Color) -> Color {
        if color == style::RED && pc.blink_dim {
            Color { a: BLINK_DIM_ALPHA, ..color }
        } else {
            color
        }
    }

    /// The drop-down button: the shown server's name and connection, and a count badge for
    /// the other servers: red with their agent questions (blinking), else amber with the
    /// sessions waiting for the user, else green with the new answers.
    fn server_dropdown<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        let (asking, waiting, fresh) = pc
            .servers
            .iter()
            .filter(|b| b.id != self.server_id && b.state == LinkState::Connected)
            .fold((0, 0, 0), |(a, w, f), b| (a + b.asking, w + b.waiting, f + b.fresh));
        let mut r = row![
            text(DOT).size(9).color(self.conn_color()),
            text(self.display_name())
                .size(12)
                .color(style::TEXT)
                .wrapping(text::Wrapping::None),
            icons::icon(Icon::ChevronDown, 12.0, style::DIM),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let badge = if asking > 0 {
            Some((asking, style::RED))
        } else if waiting > 0 {
            Some((waiting, style::AMBER))
        } else if fresh > 0 {
            Some((fresh, style::GREEN))
        } else {
            None
        };
        if let Some((n, color)) = badge {
            r = r.push(count_pill(n, self.blinked(pc, color)));
        }
        let b = button(r)
            .padding([3, 8])
            .style(style::row(pc.server_menu))
            .on_press(Message::ServerMenu(!pc.server_menu))
            .boxed();
        if badge.is_some() && !pc.server_menu {
            let tip = if asking > 0 {
                tr::server_badge_asking_tip(asking as i64)
            } else {
                tr::server_badge_tip(waiting as i64, fresh as i64)
            };
            crate::view::tip(b, tip)
        } else {
            b
        }
    }

    /// The open server menu, in window coordinates.
    pub(crate) fn server_menu_layer<'p>(&'p self, pc: &'p Pc) -> El<'p> {
        if !pc.server_menu {
            return space().boxed();
        }
        let mut items: Vec<El<'_>> = Vec::new();
        for b in &pc.servers {
            let shown = b.id == self.server_id;
            let connected = b.state == LinkState::Connected;
            let status: El<'_> = match b.state {
                LinkState::Connected if b.working + b.waiting + b.fresh > 0 => {
                    // Only the non-zero counts; waiting in amber, new answers in green.
                    let parts = [
                        (b.working, tr::server_count_working(b.working as i64), style::DIM),
                        (b.waiting, tr::server_count_waiting(b.waiting as i64), style::AMBER),
                        (b.fresh, tr::server_count_fresh(b.fresh as i64), style::GREEN),
                    ];
                    let mut s = row![].spacing(4);
                    for (i, (_, label, color)) in parts.into_iter().filter(|p| p.0 > 0).enumerate() {
                        if i > 0 {
                            s = s.push(text("·").size(11).color(style::FAINT));
                        }
                        s = s.push(text(label).size(11).color(color).wrapping(text::Wrapping::None));
                    }
                    s.boxed()
                }
                s => text(match s {
                    LinkState::Connected => tr::conn_state_connected(),
                    LinkState::Connecting => tr::conn_state_connecting(),
                    LinkState::Lost => tr::conn_state_disconnected(),
                    LinkState::Off => tr::server_state_off(),
                })
                .size(11)
                .color(style::DIM)
                .boxed(),
            };
            let mut line = row![
                text(DOT).size(10).color(state_color(b.state)),
                column![
                    text(b.name.as_str())
                        .size(13)
                        .font(if shown { style::bold() } else { iced::Font::default() })
                        .wrapping(text::Wrapping::None),
                    status,
                ]
                .spacing(1)
                .width(Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            // Chips on the right: agent questions (another server's: the shown one's dialog is
            // open), waiting, then new answers (only the number beside a waiting chip).
            if connected && !shown && b.asking > 0 {
                line = line.push(chip(tr::server_count_asking(b.asking as i64), style::RED));
            }
            if connected && b.waiting > 0 {
                line = line.push(chip(tr::server_count_waiting(b.waiting as i64), style::AMBER));
            }
            if connected && b.fresh > 0 {
                let label = if b.waiting > 0 {
                    b.fresh.to_string()
                } else {
                    tr::server_count_fresh(b.fresh as i64)
                };
                line = line.push(chip(label, style::GREEN));
            }
            if b.state == LinkState::Lost {
                line = line.push(
                    button(text(tr::conn_retry()).size(11))
                        .padding([2, 8])
                        .style(style::secondary)
                        .on_press(Message::ServerRetry(b.id.clone()))
                        .boxed(),
                );
            }
            items.push(
                button(line)
                    .padding([5, 10])
                    .width(Fill)
                    .style(style::row(shown))
                    .on_press(Message::PickServer(b.id.clone()))
                    .boxed(),
            );
        }
        items.push(
            container(space())
                .height(1)
                .width(Fill)
                .style(style::bg(style::BORDER))
                .boxed(),
        );
        items.push(
            button(text(tr::server_manage()).size(13))
                .padding([6, 10])
                .width(Fill)
                .style(style::row(false))
                .on_press(Message::ServerManage)
                .boxed(),
        );
        let card = container(Column::with_children(items).spacing(1))
            .padding(4)
            .width(MENU_W)
            .style(style::modal_card);
        let backdrop = mouse_area(space().width(Fill).height(Fill))
            .on_press(Message::ServerMenu(false))
            .on_right_press(Message::ServerMenu(false));
        // Under the drop-down button, or under the tabs' menu button: its left edge on the
        // button's left edge, or (no room for that before the window's right edge) its right
        // edge on the button's right edge.
        let lead = lead_x();
        let x = match self.tabs_w(pc) {
            Some(w) => {
                let (left, right) = (lead + w - TABS_MENU_W, lead + w);
                if left + MENU_W <= self.window_size.width - EDGE_GAP {
                    left
                } else {
                    (right - MENU_W).max(EDGE_GAP)
                }
            }
            None => lead,
        };
        stack![
            backdrop,
            pin(card).x(x).y(crate::frame::BAR_H).width(Fill).height(Fill)
        ]
        .width(Fill)
        .height(Fill)
        .boxed()
    }

    // ------------------------------------------------------------------ settings page

    /// Settings -> server: Local, then the SSH servers (auto-connect, edit, remove), and the
    /// add / edit form.
    pub(crate) fn server_list<'a>(&'a self, pc: &'a Pc) -> El<'a> {
        let state_of = |id: &str| {
            pc.servers
                .iter()
                .find(|b| b.id == id)
                .map_or(LinkState::Off, |b| b.state)
        };
        let outdated = |id: &str| pc.servers.iter().any(|b| b.id == id && b.outdated);
        let entry_row = |id: &str, name: String, detail: String, actions: El<'static>| -> El<'_> {
            // Another build's server: the row says so (and offers 서버 재시작, `stop`).
            let (detail, color) = if outdated(id) {
                (tr::old_server_note(), style::RED)
            } else {
                (detail, style::DIM)
            };
            row![
                text(DOT).size(10).color(state_color(state_of(id))),
                column![
                    text(name).size(13).wrapping(text::Wrapping::WordOrGlyph),
                    text(detail)
                        .size(11)
                        .color(color)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(1)
                .width(Fill),
                actions,
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed()
        };
        let small = |label: String, style: fn(&iced::Theme, button::Status) -> button::Style, msg: Message| {
            button(text(label).size(12)).padding([4, 10]).style(style).on_press(msg)
        };
        // 중지 (last in every row, Local's and the SSH servers' alike): only a connected server can be asked to stop. Another build's server cannot be
        // asked at all: 서버 재시작 ends it by its pid file instead (`old_server.rs`).
        let stop = |id: &str| {
            if outdated(id) {
                return button(text(tr::old_server_confirm()).size(12))
                    .padding([4, 10])
                    .style(style::danger)
                    .on_press(Message::OldServer(OldServerMsg::Ask(id.to_owned())));
            }
            let on = state_of(id) == LinkState::Connected;
            button(text(tr::stop_server()).size(12))
                .padding([4, 10])
                .style(style::danger)
                .on_press_maybe(on.then(|| Message::AskStopServer(id.to_owned())))
        };
        let mut c = column![
            text(tr::server_list_note())
                .size(12)
                .color(style::DIM)
                .wrapping(text::Wrapping::WordOrGlyph),
            entry_row(LOCAL_SERVER, tr::conn_local(), tr::server_local_detail(), stop(LOCAL_SERVER).boxed()),
        ]
        .spacing(8);
        // `MENINX_REMOTE` replaces the list (its one `App` is not Local): nothing to edit.
        if self.server_id == LOCAL_SERVER && !self.target.local {
            return c
                .push(
                    text(tr::server_env_override(&self.target.remote))
                        .size(12)
                        .color(style::AMBER)
                        .boxed(),
                )
                .boxed();
        }
        for e in &pc.prefs.servers {
            let detail = crate::connections::describe(&e.pref);
            let actions = row![
                button(text(tr::server_auto_connect()).size(12))
                    .padding([4, 10])
                    .style(style::choice(e.auto_connect))
                    .on_press(Message::ServerAutoConnect(e.id.clone(), !e.auto_connect)),
                small(tr::server_edit(), style::secondary, Message::ServerEdit(Some(e.id.clone()))),
                small(tr::remove(), style::danger, Message::ServerRemove(e.id.clone())),
                stop(&e.id),
            ]
            .spacing(6)
            .boxed();
            c = c.push(entry_row(&e.id, e.name.clone(), detail, actions));
        }
        c = c.push(
            row![
                space().width(Fill),
                small(tr::server_add(), style::secondary, Message::ServerEdit(Some(String::new()))),
            ]
            .boxed(),
        );
        c.boxed()
    }

    /// The server dialog (A안): host and name with labels and hints, the server command under
    /// 고급, auto-connect, a connection test, then 추가 / 저장.
    /// The server dialog's 브라우저 경로 (`docs/remote-browser.md` D): folded by default (open
    /// when the server has routes), localhost fixed on top, the route hosts with ✕, an add
    /// field checked by `check_route_host`, and 모든 주소를 서버로.
    fn server_browser_section<'a>(&'a self, f: &'a ServerForm) -> El<'a> {
        let count = f.routes.hosts.len() + usize::from(f.routes.all);
        let mut title = row![
            icons::icon(
                if f.browser { Icon::ChevronDown } else { Icon::ChevronRight },
                12.0,
                style::DIM
            ),
            text(tr::server_browser()).size(12).color(style::DIM),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        if count > 0 && !f.browser {
            title = title.push(text(format!("({count})")).size(12).color(style::FAINT).boxed());
        }
        let toggle = button(title)
            .padding([2, 0])
            .style(style::ghost_choice(false))
            .on_press(Message::ServerFormBrowser);
        if !f.browser {
            return toggle.boxed();
        }
        let line = |content: El<'a>| -> El<'a> {
            container(content)
                .padding([4, 8])
                .width(Fill)
                .style(style::bg(style::PANEL))
                .boxed()
        };
        let mut list = column![line(
            row![
                text("localhost, 127.0.0.1, [::1]").size(12).width(Fill),
                text(tr::server_browser_always()).size(11).color(style::FAINT),
            ]
            .align_y(Alignment::Center)
            .boxed()
        )]
        .spacing(1);
        for (i, h) in f.routes.hosts.iter().enumerate() {
            list = list.push(line(
                row![
                    text(h.clone()).size(12).width(Fill),
                    button(icons::icon(Icon::X, 13.0, style::DIM))
                        .padding([0, 6])
                        .style(style::icon)
                        .on_press(Message::ServerFormRouteRemove(i)),
                ]
                .align_y(Alignment::Center)
                .boxed(),
            ));
        }
        let add = row![
            text_input(tr::server_browser_placeholder(), &f.route_input)
                .on_input(Message::ServerFormRouteInput)
                .on_submit(Message::ServerFormRouteAdd)
                .size(12)
                .padding([5, 8])
                .style(style::input)
                .width(Fill),
            button(text(tr::add()).size(12))
                .padding([5, 10])
                .style(style::secondary)
                .on_press_maybe((!f.route_input.trim().is_empty()).then_some(Message::ServerFormRouteAdd)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut col = column![
            toggle,
            text(tr::server_browser_hint())
                .size(11)
                .color(style::FAINT)
                .wrapping(text::Wrapping::WordOrGlyph),
            list,
            add,
        ]
        .spacing(6);
        if let Some(e) = &f.route_error {
            col = col.push(text(e.clone()).size(11).color(style::AMBER).boxed());
        }
        col = col.push(
            column![
                iced::widget::checkbox(f.routes.all)
                    .label(tr::server_browser_all())
                    .on_toggle(Message::ServerFormRouteAll)
                    .size(15)
                    .text_size(13),
                text(tr::server_browser_all_hint())
                    .size(11)
                    .color(style::FAINT)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(3)
            .boxed(),
        );
        col.boxed()
    }

    pub(crate) fn server_dialog<'a>(&'a self, f: &'a ServerForm) -> El<'a> {
        let field = |label: String, input: El<'a>, hint: Option<String>| -> El<'a> {
            let mut c = column![text(label).size(12).color(style::DIM), input].spacing(4);
            if let Some(h) = hint {
                c = c.push(
                    text(h)
                        .size(11)
                        .color(style::FAINT)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .boxed(),
                );
            }
            c.boxed()
        };
        let input = |placeholder: String, value: &'a str, on: fn(String) -> Message| {
            text_input(placeholder, value)
                .on_input(on)
                .on_submit(Message::SettingsApplyServer)
                .size(13)
                .padding([6, 9])
                .style(style::input)
        };
        let new = f.id.is_empty();
        let conns = crate::connections::all();
        let conn = conns.iter().find(|c| c.id == f.via).cloned().unwrap_or_else(|| conns[0].clone());
        let host_placeholder = if conn.id == crate::connections::SSH {
            tr::ssh_host_placeholder()
        } else {
            String::new()
        };
        // 연결 방식: SSH, Tailscale SSH, WSL, Docker and the files' (`connections.rs`).
        let vias = conns.iter().fold(row![].spacing(6), |r, c| {
            r.push(
                button(text(c.name.clone()).size(12))
                    .padding([4, 10])
                    .style(style::choice(c.id == conn.id))
                    .on_press(Message::ServerFormVia(c.id.clone()))
                    .boxed(),
            )
        });
        let mut via_col = column![text(tr::server_via_label()).size(12).color(style::DIM), vias.wrap()].spacing(4);
        for (file, why) in crate::connections::errors() {
            via_col = via_col.push(
                text(tr::conn_file_error(&file, &why))
                    .size(11)
                    .color(style::AMBER)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .boxed(),
            );
        }
        let name_placeholder = match f.host.trim() {
            "" => tr::server_name_placeholder(),
            h => h.to_owned(),
        };
        let mut c = column![
            column![
                text(if new { tr::server_add() } else { tr::server_edit_title() })
                    .size(18)
                    .font(style::bold()),
                text(tr::server_dialog_sub()).size(12).color(style::DIM),
            ]
            .spacing(2),
            via_col.boxed(),
            field(
                conn.host_label(),
                input(host_placeholder, &f.host, Message::SettingsSshHost)
                    .id(SSH_HOST_ID)
                    .boxed(),
                Some(conn.host_hint()).filter(|h| !h.is_empty()),
            ),
            field(
                tr::server_name_label(),
                input(name_placeholder, &f.name, Message::SettingsSshName).boxed(),
                Some(tr::server_name_hint()),
            ),
            button(
                row![
                    icons::icon(
                        if f.advanced { Icon::ChevronDown } else { Icon::ChevronRight },
                        12.0,
                        style::DIM
                    ),
                    text(tr::server_advanced()).size(12).color(style::DIM),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([2, 0])
            .style(style::ghost_choice(false))
            .on_press(Message::ServerFormAdvanced),
        ]
        .spacing(12);
        if f.advanced {
            c = c.push(field(
                tr::server_command_label(),
                input(tr::ssh_command_placeholder(), &f.command, Message::SettingsSshCommand).boxed(),
                None,
            ));
        }
        c = c.push(
            iced::widget::checkbox(f.auto_connect)
                .label(tr::server_auto_connect_hint())
                .on_toggle(Message::ServerFormAuto)
                .size(15)
                .text_size(13)
                .boxed(),
        );
        if !new {
            c = c.push(self.server_browser_section(f));
        }
        if let Some(e) = &f.error {
            c = c.push(crate::view::error_box(e));
        }
        // The check's result, and 설치 / 업데이트 when it offers one.
        let (color, status, action) = match &f.test {
            ServerTest::Idle => (style::FAINT, String::new(), None),
            ServerTest::Running(_) => (style::AMBER, tr::server_testing(), None),
            ServerTest::Installing(_) => (style::AMBER, tr::server_installing(), None),
            ServerTest::Ok(v) => (style::GREEN, tr::conn_connected(v), None),
            ServerTest::Missing { platform, bundled: true } => {
                (style::AMBER, tr::server_missing(platform), Some(tr::server_install()))
            }
            ServerTest::Missing { platform, bundled: false } => {
                (style::RED, tr::server_no_build(platform), None)
            }
            ServerTest::Differs { version, incompatible: false, .. } => {
                (style::AMBER, tr::server_differs(version), Some(tr::server_update()))
            }
            ServerTest::Differs { version, incompatible: true, .. } => {
                (style::RED, tr::server_incompatible(version), Some(tr::server_update()))
            }
            ServerTest::Stale { version, proto, .. } => {
                (style::RED, tr::server_stale(version, proto), Some(tr::restart()))
            }
            ServerTest::Respawned { proto, .. } => {
                (style::RED, tr::server_respawned(proto), Some(tr::server_stop_app()))
            }
            ServerTest::Failed(e) => (style::RED, tr::server_test_failed(e), None),
        };
        let testing = f.test.run().is_some();
        let mut test_row = row![].spacing(8).align_y(Alignment::Center);
        if !status.is_empty() {
            test_row = test_row.push(text(DOT).size(10).color(color).boxed());
        }
        c = c.push(
            container(space()).height(1).width(Fill).style(style::bg(style::BORDER)).boxed(),
        );
        c = c.push(
            test_row
                .push(
                    text(status)
                        .size(12)
                        .color(style::DIM)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .width(Fill)
                        .boxed(),
                )
                .push(
                    button(text(tr::server_test()).size(12))
                        .padding([4, 10])
                        .style(style::secondary)
                        .on_press_maybe((!testing).then_some(Message::ServerTest))
                        .boxed(),
                )
                .push(match action {
                    Some(label) => button(text(label).size(12))
                        .padding([4, 10])
                        .style(style::primary)
                        .on_press(Message::ServerInstall)
                        .boxed(),
                    None => space().boxed(),
                })
                .boxed(),
        );
        c = c.push(
            row![
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press(Message::ServerEdit(None)),
                button(text(if new { tr::add() } else { tr::save() }).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press(Message::SettingsApplyServer),
            ]
            .spacing(8)
            .boxed(),
        );
        c.width(440).boxed()
    }
}

/// The server dialog's state (`Modal::Server`).
#[derive(Debug, Default)]
pub struct ServerForm {
    /// The entry edited (`""` = a new one).
    pub id: String,
    /// The connection (`connections.rs`; `ssh` = `ServerPref::Ssh`).
    pub via: String,
    pub name: String,
    pub host: String,
    pub command: String,
    /// The host is Windows (the check found it, or the entry says so): an empty command runs
    /// the server through `cmd.exe`.
    pub windows: bool,
    pub auto_connect: bool,
    /// 고급 (the server command) is unfolded.
    pub advanced: bool,
    pub error: Option<String>,
    pub test: ServerTest,
    /// 브라우저 경로 (an existing server only): unfolded, the routes as edited, the add field
    /// and why its text was refused.
    pub browser: bool,
    pub routes: crate::ui_state::BrowserRoutes,
    pub route_input: String,
    pub route_error: Option<String>,
}

/// The dialog's connection check (`docs/remote-install.md`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ServerTest {
    #[default]
    Idle,
    /// Check `n` runs (an older check's result is ignored).
    Running(u64),
    /// Install / update `n` runs, then the check.
    Installing(u64),
    /// Connected to this app's build (or a server not installed by Meninx): its version.
    Ok(String),
    /// No server in `~/.meninx/bin` and none answered; `bundled`: the app has a build for
    /// `platform`.
    Missing { platform: String, bundled: bool },
    /// Another build is installed: `incompatible` when it does not speak this app's protocol
    /// (updating restarts the daemon: its sessions stop).
    Differs {
        platform: String,
        version: String,
        incompatible: bool,
    },
    /// The installed build is not older than the app's, but the running daemon (started
    /// before it was installed / named) speaks an older protocol `proto`: restarting it lets
    /// the next connection start the installed one (its sessions stop).
    Stale {
        platform: String,
        version: String,
        proto: String,
    },
    /// Still [`ServerTest::Stale`] right after the restart on a Windows host: a Meninx app there
    /// (a build before `server-path`) started its older server again. Closing that app lets
    /// the next connection start the installed one.
    Respawned { platform: String, proto: String },
    Failed(String),
}

impl ServerTest {
    /// The check or install that runs.
    pub fn run(&self) -> Option<u64> {
        match self {
            ServerTest::Running(n) | ServerTest::Installing(n) => Some(*n),
            _ => None,
        }
    }
}

/// The app's build of the server for `platform`: `<app folder>/remote/<platform>/meninx-server`
/// (Linux, `cargo app`), the app's own `meninx-server.exe` for a Windows host of its
/// architecture; `MENINX_REMOTE_SERVERS=<dir>` replaces `<app folder>/remote` (its
/// `windows-<arch>/meninx-server.exe` first for Windows).
pub fn bundled_server(platform: &str) -> Option<std::path::PathBuf> {
    let override_dir = std::env::var_os("MENINX_REMOTE_SERVERS").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let app_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let p = if meninx_client::remote_install::is_windows(platform) {
        let mine = format!("windows-{}", std::env::consts::ARCH);
        match override_dir {
            Some(d) => d.join(platform).join("meninx-server.exe"),
            None if cfg!(windows) && platform == mine => app_dir.join("meninx-server.exe"),
            None => return None,
        }
    } else {
        override_dir.unwrap_or_else(|| app_dir.join("remote")).join(platform).join("meninx-server")
    };
    p.is_file().then_some(p)
}

/// What the dialog's button does before the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fix {
    /// Install the app's build (named unless a newer one is; the daemon keeps running).
    Install,
    /// Install, then end the daemon: the next connection starts the named build.
    Restart,
    /// Close the host's Meninx app that starts its older server again, and end the daemon.
    StopApp,
}

/// Check server `pref` (first doing `install`'s [`Fix`] for its platform): what is installed,
/// whether this app can talk to it, and whether the host is Windows (`None`: not probed, a
/// custom command).
async fn check_server(pref: ServerPref, install: Option<(String, Fix)>) -> (ServerTest, Option<bool>) {
    use meninx_client::remote_install as ri;
    let failed = |e: String| (ServerTest::Failed(e), None);
    let command = match &pref {
        ServerPref::Ssh { command, .. } | ServerPref::Exec { command, .. } => command.clone(),
        ServerPref::Local => String::new(),
    };
    let remote = match crate::connections::remote_for(&pref) {
        Ok(r) => r,
        Err(e) => return failed(e),
    };
    // The user asked: ssh may ask again after a cancelled question.
    meninx_client::askpass::unmute(&meninx_client::Transport::describe(&remote));
    let restarted = install.as_ref().is_some_and(|(_, f)| *f == Fix::Restart);
    if let Some((platform, Fix::StopApp)) = &install {
        match ri::stop_app(&remote, platform).await {
            Ok(n) => crate::script::log(&format!("server dialog: closed {n} Meninx app(s) on the host")),
            Err(e) => return failed(e.to_string()),
        }
    } else if let Some((platform, fix)) = install {
        let restart = fix == Fix::Restart;
        let Some(path) = bundled_server(&platform) else {
            return failed(tr::server_no_build(&platform));
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => return failed(format!("{}: {e}", path.display())),
        };
        if let Err(e) = ri::install(&remote, &platform, bytes).await {
            return failed(e.to_string());
        }
        if restart && let Err(e) = ri::restart(&remote, &platform).await {
            return failed(e.to_string());
        }
    }
    // A custom server command is the user's: only the connection is checked.
    let probe = if command.is_empty() || ri::is_windows_command(&command) {
        match ri::probe(&remote).await {
            Ok(p) => Some(p),
            Err(e) => return failed(e.to_string()),
        }
    } else {
        None
    };
    // The default command follows the host found (`connections::server_command`).
    let windows = probe.as_ref().map(ri::Probe::windows);
    let remote = match windows {
        Some(w) => match crate::connections::remote_for(&with_windows(&pref, w)) {
            Ok(r) => r,
            Err(e) => return failed(e),
        },
        None => remote,
    };
    // Older than the app's build: offer 업데이트. A newer or the same build stays (the newest wins,
    // `docs/remote-install.md`).
    let older = |p: &ri::Probe| {
        let Some(i) = &p.installed else { return false };
        let Some(path) = bundled_server(&p.platform) else { return false };
        let Ok(bytes) = std::fs::read(&path) else { return false };
        if i.fingerprint.matches(&bytes) {
            return false;
        }
        match (bundled_build(&p.platform, &path), meninx_proto::BuildId::parse(&i.version)) {
            (Some(ours), Some(theirs)) => ours.newer_than(&theirs),
            // Unknown builds (`MENINX_REMOTE_SERVERS`): another file is another build.
            _ => true,
        }
    };
    let opts = meninx_client::ClientOptions {
        client_version: env!("CARGO_PKG_VERSION").to_owned(),
        ..meninx_client::ClientOptions::default()
    };
    // Dropped right after: the check keeps no connection.
    let connected = meninx_client::Client::connect(meninx_client::Switchable::new(remote), opts)
        .await
        .map(|c| c.welcome().map(|w| w.server_version).unwrap_or_default());
    let test = match (probe, connected) {
        (Some(p), Ok(v)) if older(&p) => ServerTest::Differs {
            platform: p.platform,
            version: v,
            incompatible: false,
        },
        // Ours, or a server the user installed (`meninx-server` on `PATH`).
        (_, Ok(v)) => ServerTest::Ok(v),
        (Some(p), Err(_)) if p.installed.is_none() => {
            let bundled = bundled_server(&p.platform).is_some();
            ServerTest::Missing {
                platform: p.platform,
                bundled,
            }
        }
        // The installed build is current but the running daemon is an older one (a running
        // daemon is never replaced): the installed file says nothing about it, the protocol
        // the daemon answered with does.
        (Some(p), Err(e))
            if e.id == "proto-version"
                && !older(&p)
                && p.installed.is_some()
                && daemon_older(&e) =>
        {
            ServerTest::Stale {
                version: p.installed.map(|i| short_version(&i.version)).unwrap_or_default(),
                platform: p.platform,
                proto: e.get("server").unwrap_or_default().to_owned(),
            }
        }
        // A newer server this app cannot talk to: this app is the one to update.
        (Some(p), Err(e)) if e.id == "proto-version" && !older(&p) && p.installed.is_some() => {
            ServerTest::Failed(tr::server_newer(&p.installed.map(|i| short_version(&i.version)).unwrap_or_default()))
        }
        (Some(p), Err(e)) if e.id == "proto-version" => ServerTest::Differs {
            version: p.installed.map(|i| short_version(&i.version)).unwrap_or_default(),
            platform: p.platform,
            incompatible: true,
        },
        (_, Err(e)) => ServerTest::Failed(crate::i18n::proto_error(&e)),
    };
    // Still an older daemon right after its restart: something on the host started it again
    // (seen 2026-11-30: the host's own Meninx app of a build before `server-path`, whose
    // relay starts its own server). Restarting again cannot help; that app needs the update.
    let test = match test {
        ServerTest::Stale { platform, proto, .. } if restarted && ri::is_windows(&platform) => {
            ServerTest::Respawned { platform, proto }
        }
        ServerTest::Stale { proto, .. } if restarted => ServerTest::Failed(tr::server_stale_again(&proto)),
        t => t,
    };
    (test, windows)
}

/// A `proto-version` refusal came from a daemon speaking an older protocol than this app.
fn daemon_older(e: &meninx_proto::ProtoError) -> bool {
    e.get("server")
        .and_then(|v| v.parse::<u32>().ok())
        .is_some_and(|v| v < meninx_proto::PROTO_VERSION)
}

/// The build of the app's server for `platform` at `path`: a Windows build of this PC asks
/// itself (`--version`), the Linux builds `cargo app` made with this app carry its stamp; with
/// `MENINX_REMOTE_SERVERS` unknown.
fn bundled_build(platform: &str, path: &std::path::Path) -> Option<meninx_proto::BuildId> {
    if cfg!(windows) && meninx_client::remote_install::is_windows(platform) {
        let mut cmd = std::process::Command::new(path);
        cmd.arg("--version");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let out = cmd.output().ok()?;
        return String::from_utf8_lossy(&out.stdout).lines().find_map(meninx_proto::BuildId::parse);
    }
    if std::env::var_os("MENINX_REMOTE_SERVERS").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    Some(app_build())
}

/// This app's build (`build/stamp.rs`).
pub fn app_build() -> meninx_proto::BuildId {
    meninx_proto::BuildId::new(env!("CARGO_PKG_VERSION"), env!("MENINX_BUILD"))
}

/// `meninx-server 0.1.0 (b71466e 1764400000)` -> `0.1.0 (b71466e)`.
fn short_version(line: &str) -> String {
    meninx_proto::BuildId::parse(line).map(|b| b.short()).unwrap_or_else(|| line.to_owned())
}

/// `pref` on a Windows host (`windows`) or not.
fn with_windows(pref: &ServerPref, windows: bool) -> ServerPref {
    let mut p = pref.clone();
    if let ServerPref::Ssh { windows: w, .. } | ServerPref::Exec { windows: w, .. } = &mut p {
        *w = windows;
    }
    p
}

impl ServerForm {
    fn new(id: String, entry: Option<&ServerEntry>) -> Self {
        let mut f = ServerForm {
            id,
            via: crate::connections::SSH.to_owned(),
            auto_connect: true,
            ..Default::default()
        };
        if let Some(e) = entry {
            f.name = e.name.clone();
            f.auto_connect = e.auto_connect;
            let (via, host, command, windows) = match &e.pref {
                ServerPref::Ssh { host, command, windows } => (crate::connections::SSH, host, command, *windows),
                ServerPref::Exec { via, host, command, windows } => (via.as_str(), host, command, *windows),
                ServerPref::Local => (crate::connections::SSH, &f.host, &f.command, false),
            };
            (f.via, f.host, f.command, f.windows) = (via.to_owned(), host.clone(), command.clone(), windows);
            f.advanced = !f.command.is_empty();
        }
        f
    }

    /// The edited server (`Err` = localized validation message).
    fn pref(&self) -> Result<ServerPref, String> {
        let host = self.host.trim();
        let ssh = self.via == crate::connections::SSH;
        if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
            return Err(match (ssh, crate::connections::find(&self.via)) {
                (false, Some(c)) => tr::err_server_host(&c.host_label()),
                _ => tr::err_ssh_host(),
            });
        }
        let (host, command, windows) = (host.to_owned(), self.command.trim().to_owned(), self.windows);
        Ok(if ssh {
            ServerPref::Ssh { host, command, windows }
        } else {
            ServerPref::Exec {
                via: self.via.clone(),
                host,
                command,
                windows,
            }
        })
    }
}

fn next_test() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief(state: LinkState, asking: usize, waiting: usize, fresh: usize) -> ServerBrief {
        ServerBrief {
            id: "s".into(),
            name: "s".into(),
            detail: String::new(),
            state,
            working: 0,
            waiting,
            fresh,
            asking,
            outdated: false,
        }
    }

    #[test]
    fn tab_badge_puts_questions_first() {
        // Questions (red) before sessions waiting (amber) before new answers (green).
        assert_eq!(tab_badge(&brief(LinkState::Connected, 2, 3, 4), false), Some((2, style::RED)));
        assert_eq!(tab_badge(&brief(LinkState::Connected, 0, 3, 4), false), Some((3, style::AMBER)));
        assert_eq!(tab_badge(&brief(LinkState::Connected, 0, 0, 4), false), Some((4, style::GREEN)));
        assert_eq!(tab_badge(&brief(LinkState::Connected, 0, 0, 0), false), None);
        // The shown server's dialog is on screen; a disconnected one counts nothing.
        assert_eq!(tab_badge(&brief(LinkState::Connected, 2, 0, 0), true), None);
        assert_eq!(tab_badge(&brief(LinkState::Lost, 2, 0, 0), false), None);
    }
}
