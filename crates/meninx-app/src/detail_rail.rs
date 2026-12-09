//! 열린 항목 as a vertical tab list in the detail window (Hermes Desk's `DetailRail.tsx`,
//! `lib/detailRail.ts`; settings in `ui.json` `detail_rail`).
//!
//! Pinned, the full list (240 px) sits beside the content under the pane's header. Unpinned it
//! is a 44 px icon rail that, hovered for a moment, widens in place over the content. The list's
//! top has its settings (세로 탭 / 팝오버, left / right, closing idle items) and the pin; in
//! popover mode the header's 열린 항목 popover has a button back to the tab list.

use crate::pc::Pc;
use std::time::Duration;

use iced::widget::{
    Column, button, column, container, mouse_area, popover, row, scrollable, space, stack, text,
};
use meninx_views::scroll;
use iced::{Alignment, Border, Color, Element, Fill, Shadow, Task, Vector, Widget as _};

use crate::app::{ServerApp, Live, Message};
use crate::detail_hosts::{Entry, Host, WinNo};
use crate::detail::{DetailMsg, Item, ItemKey, file_name};
use crate::detail_view::{item_icon, item_names};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::style;
use crate::ui_state::RailSide;
use crate::view::{close_button, tip};

type El<'a> = Element<'a, Message>;

/// Icon rail width, and the open list's (Desk's `RAIL` / `WIDE`).
const NARROW: f32 = 44.0;
const WIDE: f32 = 240.0;
/// Hovering this long opens the list (passing over the rail does not).
const OPEN_DELAY: Duration = Duration::from_millis(120);
const ROW_H: f32 = 32.0;
const GROUP_H: f32 = 22.0;
/// An item's icon box, and its inset in a row: (rail inner width 32 - 18) / 2, so the icon does
/// not move when the rail widens.
const ICON_BOX: f32 = 18.0;
const ICON_X: f32 = 7.0;

#[derive(Debug, Clone)]
pub enum RailMsg {
    SetSide(RailSide),
    TogglePinned,
    /// The pointer entered the icon rail: open after [`OPEN_DELAY`] if it stays.
    Enter,
    /// The pointer left the icon rail before it opened.
    LeaveRail,
    /// The delay of the `n`th [`RailMsg::Enter`] is over.
    Arm(u64),
    /// The pointer left the opened list.
    Leave,
    /// The settings menu opened / closed (the opened list stays meanwhile).
    Menu(bool),
}

/// A group of 열린 항목 (the popover's groups) with its colour on the icon rail.
struct Group {
    label: String,
    color: Color,
    is: fn(&ItemKey) -> bool,
}

fn groups() -> [Group; 4] {
    [
        Group {
            label: tr::group_browser(),
            color: style::ORANGE,
            is: |k| matches!(k, ItemKey::Browser(_)),
        },
        Group {
            label: tr::side_changes(),
            color: style::YELLOW,
            is: |k| matches!(k, ItemKey::Diff { .. } | ItemKey::Compare(_)),
        },
        Group {
            label: tr::side_history(),
            color: style::TEAL,
            is: |k| matches!(k, ItemKey::Commit { .. }),
        },
        Group {
            label: tr::side_explore(),
            color: style::ACCENT_TEXT,
            is: |k| matches!(k, ItemKey::File(_)),
        },
    ]
}

impl ServerApp {
    pub(crate) fn on_rail(&mut self, pc: &mut Pc, m: RailMsg) -> Task<Message> {
        match m {
            RailMsg::SetSide(side) => {
                pc.prefs.detail_rail.side = side;
                self.rail_menu = false;
                self.save_ui();
            }
            RailMsg::TogglePinned => {
                pc.prefs.detail_rail.pinned = !pc.prefs.detail_rail.pinned;
                self.rail_open = false;
                self.save_ui();
            }
            RailMsg::Enter => {
                if pc.prefs.detail_rail.pinned || self.rail_open {
                    return Task::none();
                }
                self.rail_arm += 1;
                let n = self.rail_arm;
                return Task::perform(tokio::time::sleep(OPEN_DELAY), move |()| {
                    Message::Rail(RailMsg::Arm(n))
                });
            }
            RailMsg::LeaveRail => {
                if !self.rail_open {
                    self.rail_arm += 1;
                }
            }
            RailMsg::Arm(n) => {
                if n == self.rail_arm && !pc.prefs.detail_rail.pinned {
                    self.rail_open = true;
                }
            }
            RailMsg::Leave => {
                // A menu of the list (settings, + 새로 열기) is up: it hangs beside the list,
                // so the pointer leaves the list to reach it.
                if !self.rail_menu && !self.new_menu {
                    self.rail_open = false;
                }
            }
            RailMsg::Menu(on) => self.rail_menu = on,
        }
        Task::none()
    }

    /// `body` (window `n`'s pane under its header) with the tab list on its side.
    pub(crate) fn with_rail<'a>(&'a self, pc: &'a Pc, n: WinNo, body: El<'a>) -> El<'a> {
        let prefs = pc.prefs.detail_rail;
        // The hover-opened list belongs to the window used last.
        let open = !prefs.pinned && self.rail_open && self.ui_host == Host::Win(n);
        // The settings menu belongs to the list on show: the opened one while it is up.
        let beside = self.rail_list(pc, n, prefs.pinned, !open);
        let mut slot = mouse_area(
            container(beside)
                .width(if prefs.pinned { WIDE } else { NARROW })
                .height(Fill)
                .style(style::bg(style::SIDEBAR)),
        );
        if !prefs.pinned {
            slot = slot
                .on_enter(Message::Rail(RailMsg::Enter))
                .on_exit(Message::Rail(RailMsg::LeaveRail));
        }
        let line = || {
            container(space())
                .width(1)
                .height(Fill)
                .style(style::bg(style::BORDER))
        };
        let base: El<'a> = match prefs.side {
            RailSide::Left => row![slot, line(), body].boxed(),
            RailSide::Right => row![body, line(), slot].boxed(),
        };
        let overlay: El<'a> = if open {
            let list = mouse_area(
                container(self.rail_list(pc, n, true, true))
                    .width(WIDE)
                    .height(Fill)
                    .style(|_| container::Style {
                        background: Some(style::SIDEBAR.into()),
                        shadow: Shadow {
                            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
                            offset: Vector::new(0.0, 4.0),
                            blur_radius: 18.0,
                        },
                        ..Default::default()
                    }),
            )
            .on_exit(Message::Rail(RailMsg::Leave));
            match prefs.side {
                RailSide::Left => row![list, line(), space().width(Fill)].boxed(),
                RailSide::Right => row![space().width(Fill), line(), list].boxed(),
            }
        } else {
            space().boxed()
        };
        // Always a stack, so opening the list keeps the content's widget tree.
        // Windowed browsers leave the list over the page to the app (`meninx_web::web_layer`).
        stack![base, meninx_web::web_layer(overlay)].width(Fill).height(Fill).boxed()
    }

    /// Window `n`'s list: settings and pin on top, then as Desk's 열린 항목: the 공용 items in
    /// one group, other sessions' 공통 tabs under their session's name, then the selected
    /// session's own by kind (no heading: the window shows that session). `wide`: names, labels and close buttons
    /// (else icons and coloured group lines). `menu`: this one shows the settings menu.
    fn rail_list<'a>(&'a self, pc: &'a Pc, n: WinNo, wide: bool, menu: bool) -> El<'a> {
        let host = Host::Win(n);
        let prefs = pc.prefs.detail_rail;
        let used = self.ui_host == host;
        let entries = self.win_entries(n);
        let active = self.win_active(n);
        let settings = button(
            container(icons::icon(Icon::ChevronDown, 16.0, style::DIM)).center(28),
        )
        .width(28)
        .height(28)
        .padding(0)
        .style(style::icon_toggle(self.rail_menu && menu && used))
        .on_press(Message::Rail(RailMsg::Menu(!(self.rail_menu && used))));
        let popup = (self.rail_menu && menu && used).then(|| self.rail_menu_view(pc, n));
        let settings = popover(tip(settings.boxed(), tr::rail_settings()), popup)
            .position(iced::widget::popover::Position::Bottom)
            .gap(4)
            .on_close(Message::Rail(RailMsg::Menu(false)));
        let mut top = row![settings].align_y(Alignment::Center).height(ROW_H);
        if wide {
            let pinned = prefs.pinned;
            let pin = button(
                container(icons::icon(
                    if pinned { Icon::PinFilled } else { Icon::Pin },
                    15.0,
                    if pinned { style::ACCENT_TEXT } else { style::DIM },
                ))
                .center(28),
            )
            .width(28)
            .height(28)
            .padding(0)
            .style(style::icon_toggle(pinned))
            .on_press(Message::Rail(RailMsg::TogglePinned));
            let label = if pinned { tr::rail_unpin() } else { tr::rail_pin() };
            top = top.push(space().width(Fill).boxed()).push(tip(pin.boxed(), label));
        }

        let mut list = Column::new();
        // 공용 first, then other sessions' 공통 tabs, then the selected session's.
        let shown = self.shown_live().map(|l| l.id().to_owned()).unwrap_or_default();
        let mut owners: Vec<&str> = Vec::new();
        if entries.iter().any(|(o, _)| o.is_empty()) {
            owners.push("");
        }
        for (o, _) in &entries {
            if !o.is_empty() && *o != shown && !owners.contains(&o.as_str()) {
                owners.push(o);
            }
        }
        if entries.iter().any(|(o, _)| !o.is_empty() && *o == shown) {
            owners.push(&shown);
        }
        for owner in owners {
            // 공용 items (no session) are drawn with the shown session's data.
            let Some(live) = self.live(owner).or_else(|| self.shown_live()) else {
                continue;
            };
            let sid = live.info.id.as_str();
            let mine: Vec<&ItemKey> = entries.iter().filter(|(o, _)| o == owner).map(|(_, k)| k).collect();
            if owner != shown {
                // 공용, or another session's 공통 tabs: one group, whatever their kind.
                let (label, color) = if owner.is_empty() {
                    (tr::new_scope_global(), style::FAINT)
                } else {
                    (live.info.title.clone(), style::ACCENT_TEXT)
                };
                let all = mine.iter().map(|k| (owner.to_owned(), (*k).clone())).collect();
                list = list.push(group_drag(group_heading(label, mine.len(), color, wide), host, all));
                for k in mine {
                    let on = active.as_ref().is_some_and(|(o, a)| o == owner && a == k);
                    let row = rail_row(self, sid, live, k, on, false, wide);
                    let row = if owner.is_empty() { tip(row, tr::global_item_tip()) } else { row };
                    list = list.push(self.item_row(live, row, k, host));
                }
                list = list.push(space().height(4).boxed());
                continue;
            }
            let mut kinds: Vec<Group> = groups().into_iter().collect();
            kinds.push(Group {
                label: tr::group_terminal(),
                color: crate::uterm::GROUP_COLOR,
                is: |k| matches!(k, ItemKey::Terminal(_)),
            });
            for g in kinds {
                let rows: Vec<&ItemKey> = mine.iter().copied().filter(|k| (g.is)(k)).collect();
                if rows.is_empty() {
                    continue;
                }
                let all = rows.iter().map(|k| (owner.to_owned(), (*k).clone())).collect();
                list = list.push(group_drag(group_heading(g.label, rows.len(), g.color, wide), host, all));
                for k in rows {
                    let dirty = matches!(live.detail.item(k), Some(Item::File(f)) if f.dirty());
                    let on = active.as_ref().is_some_and(|(o, a)| o == owner && a == k);
                    list = list.push(self.item_row(live, rail_row(self, sid, live, k, on, dirty, wide), k, host));
                }
                list = list.push(space().height(4).boxed());
            }
        }
        if entries.is_empty() && wide {
            list = list.push(
                container(text(tr::rail_empty()).size(12).color(style::DIM))
                    .padding(8)
                    .boxed(),
            );
        }
        // Desk's "+ 새로 열기" row: new items open in this window, for the selected session.
        // Not for the session of the tab shown here: that may be another session's 공통 tab,
        // whose new terminal this window would not list (it showed its first tab instead).
        if let Some(live) = self
            .shown_live()
            .or_else(|| active.as_ref().and_then(|(o, _)| self.live(o)))
        {
            list = list.push(self.new_item_button(pc, live, wide, menu && used, false));
        }
        column![
            container(top).padding([0, 2]),
            // Folded to icons the bar would crowd the rail: the wheel still scrolls it.
            scroll(list)
                .direction(scrollable::Direction::Vertical(if wide {
                    meninx_views::scroll_bar()
                } else {
                    scrollable::Scrollbar::hidden()
                }))
                .height(Fill),
        ]
        .spacing(4)
        .padding(6)
        .width(Fill)
        .height(Fill)
        .boxed()
    }

    /// The list's settings menu (Desk's 열린 항목 설정).
    fn rail_menu_view<'a>(&'a self, pc: &'a Pc, n: WinNo) -> El<'a> {
        let prefs = pc.prefs.detail_rail;
        let label = |s: String| {
            container(text(s).size(11).color(style::DIM))
                .padding([4, 8])
                .boxed()
        };
        let item = |s: String, on: bool, msg: Message| {
            let check: El<'a> = if on {
                icons::icon(Icon::Check, 14.0, style::ACCENT_TEXT)
            } else {
                space().width(14).boxed()
            };
            button(
                row![text(s).size(13).width(Fill), check]
                    .spacing(8)
                    .align_y(Alignment::Center),
            )
            .padding([5, 8])
            .width(Fill)
            .style(style::row(false))
            .on_press(msg)
            .boxed()
        };
        let rule = || {
            container(space())
                .height(1)
                .width(Fill)
                .style(style::bg(style::BORDER))
                .boxed()
        };
        let rail = |m| Message::Rail(m);
        container(
            column![
                label(tr::rail_side()),
                item(
                    tr::rail_left(),
                    prefs.side == RailSide::Left,
                    rail(RailMsg::SetSide(RailSide::Left))
                ),
                item(
                    tr::rail_right(),
                    prefs.side == RailSide::Right,
                    rail(RailMsg::SetSide(RailSide::Right))
                ),
                rule(),
                item(
                    tr::close_all(),
                    false,
                    Message::CloseWindowItems(n, false)
                ),
                item(
                    tr::close_idle(),
                    false,
                    Message::CloseWindowItems(n, true)
                ),
            ]
            .spacing(2),
        )
        .padding(6)
        .width(220)
        .style(style::modal_card)
        .boxed()
    }
}

/// An item's icon in a fixed box at the same place on the icon rail and in the open list (the
/// popover's badges for diffs and commit files are left out: the group says what it is).
fn rail_icon<'a>(app: &ServerApp, live: &Live, k: &ItemKey) -> El<'a> {
    let icon = match k {
        ItemKey::Terminal(id) => match app.find_uterm(live, id) {
            Some(t) => crate::uterm::dot(t.info.state),
            None => item_icon(app, live, k),
        },
        ItemKey::File(p)
        | ItemKey::Diff { path: p, .. }
        | ItemKey::Compare(p)
        | ItemKey::Commit { path: Some(p), .. } => meninx_views::icons::file_icon(file_name(p)),
        _ => item_icon(app, live, k),
    };
    container(icon).center(ICON_BOX).boxed()
}

/// One item of the list: its icon (with an unsaved dot on the icon rail), and wide its name
/// and close button.
/// Width kept free at a wide row's right end for its close button.
const CLOSE_W: f32 = 24.0;

fn rail_row<'a>(
    app: &'a ServerApp,
    sid: &str,
    live: &'a Live,
    k: &ItemKey,
    active: bool,
    dirty: bool,
    wide: bool,
) -> El<'a> {
    let (title, folder) = match k {
        ItemKey::Terminal(id) => app
            .find_uterm(live, id)
            .map(|t| (t.info.title.clone(), t.info.cwd.clone()))
            .unwrap_or_else(|| item_names(k, live)),
        ItemKey::Browser(id) => app
            .browser(live, *id)
            .map(|b| (b.label(), b.url_input.clone()))
            .unwrap_or_else(|| item_names(k, live)),
        _ => item_names(k, live),
    };
    let activate = Message::Detail(sid.to_owned(), DetailMsg::Activate(k.clone()));
    if !wide {
        let mut icon = stack![rail_icon(app, live, k)];
        if dirty {
            icon = icon.push(
                container(
                    container(space().width(6).height(6)).style(style::dot(style::ACCENT_TEXT)),
                )
                .width(ICON_BOX)
                .height(ICON_BOX)
                .align_x(Alignment::End)
                .align_y(Alignment::End)
                .boxed(),
            );
        }
        let b = button(container(icon).center_y(ROW_H))
            .padding([0.0, ICON_X])
            .width(Fill)
            .height(ROW_H)
            .style(style::row(active))
            .on_press(activate);
        let label = if folder.is_empty() || folder == title {
            title
        } else {
            format!("{title}\n{folder}")
        };
        return tip(b.boxed(), label);
    }
    let mut name = row![
        text(title)
            .size(12)
            .wrapping(text::Wrapping::None)
            .ellipsis(text::Ellipsis::End)
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .width(Fill);
    if dirty {
        name = name.push(text("●").size(9).color(style::ACCENT_TEXT).boxed());
    }
    let main = button(
        row![rail_icon(app, live, k), name]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    // Room on the right for the close button drawn over the row while it is hovered.
    .padding(iced::Padding {
        left: ICON_X,
        right: ICON_X + CLOSE_W,
        ..iced::Padding::ZERO
    })
    .width(Fill)
    .height(ROW_H)
    .style(style::row(active))
    .on_press(activate);
    // A terminal is stopped and removed (Desk's 종료하고 목록에서 지우기 / 목록에서 지우기).
    let close_tip = match k {
        ItemKey::Terminal(id)
            if app
                .find_uterm(live, id)
                .is_some_and(|t| t.info.state == meninx_client::SessionState::Running) =>
        {
            tr::uterm_stop_remove()
        }
        ItemKey::Terminal(_) => tr::uterm_remove(),
        _ => tr::close(),
    };
    let close: El<'a> = close_button(
        Message::Detail(sid.to_owned(), DetailMsg::Close(k.clone())),
        close_tip,
    );
    // The close button sits inside the row (one hover background) and shows while it is hovered.
    crate::changes_view::row_actions(main.boxed(), vec![close], 3.0)
}

/// A group heading that drags its whole group (`entries`, from `host`) to another window.
pub(crate) fn group_drag<'a>(heading: El<'a>, host: Host, entries: Vec<Entry>) -> El<'a> {
    meninx_views::Reorder::new(heading)
        .on_start(crate::detail_drag::start_items(host, entries))
        .into()
}

/// A group's heading: its name and count on the open list, a short line in its colour on the
/// icon rail (one height, so rows stay put when the rail widens).
fn group_heading<'a>(label: String, count: usize, color: Color, wide: bool) -> El<'a> {
    let inner: El<'a> = if wide {
        row![
            text(label).size(11).font(style::bold()).color(style::DIM),
            text(count.to_string()).size(11).color(style::FAINT),
        ]
        .spacing(6)
        .boxed()
    } else {
        let c = Color { a: 0.6, ..color };
        container(space())
            .height(2)
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(c.into()),
                border: Border {
                    radius: 2.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .boxed()
    };
    container(inner)
        .height(GROUP_H)
        .padding([0, 8])
        .center_y(GROUP_H)
        .boxed()
}

impl ServerApp {
    /// The item is a 공통 tab of its session.
    pub(crate) fn is_common(&self, sid: &str, k: &ItemKey) -> bool {
        self.common.iter().any(|(s, x)| s == sid && x == k)
    }

    /// Another session's 공통 tab the app window's pane shows in place of the shown session's
    /// own tab (clicked in 열린 항목: the main screen stays on its session). Gone when another
    /// session is shown, one of its own tabs is shown, or the tab is unpinned, closed or moved
    /// to a window.
    pub(crate) fn main_common(&self) -> Option<(&Live, ItemKey)> {
        let (shown, (s, k)) = self.main_common.as_ref()?;
        if self.shown_live()?.id() != shown {
            return None;
        }
        let ol = self.live(s)?;
        (self.is_common(s, k) && self.common_alive(ol, k) && self.host_of(s, k) == Host::Main)
            .then(|| (ol, k.clone()))
    }

    /// A 공통 tab still exists in its session.
    pub(crate) fn common_alive(&self, owner: &Live, k: &ItemKey) -> bool {
        match k {
            ItemKey::Terminal(id) => owner.uterm(id).is_some(),
            ItemKey::Browser(id) => owner.browsers.iter().any(|b| b.id == *id),
            _ => owner.detail.item(k).is_some(),
        }
    }

    /// The top of 열린 항목 (Desk): 공용 items (no session), then the 공통 tabs grouped by
    /// the session they come from ("현재" for this one). Rows as on the tab list.
    pub(crate) fn shared_sections<'a>(&'a self, live: &'a Live, wide: bool, host: Host) -> Vec<El<'a>> {
        let mut out: Vec<El<'a>> = Vec::new();
        let cur = live.info.id.as_str();
        let active = &live.detail.active;
        // In the app window another session's 공통 tab can be the shown one (`main_common`).
        let main_common = if host == Host::Main {
            self.main_common().map(|(l, k)| (l.id().to_owned(), k))
        } else {
            None
        };
        let global: Vec<ItemKey> = self
            .global_browsers
            .iter()
            .map(|b| ItemKey::Browser(b.id))
            .chain(self.global_uterms.iter().map(|t| ItemKey::Terminal(t.info.id.clone())))
            .filter(|k| self.host_of("", k) == host)
            .collect();
        if !global.is_empty() {
            let all = global.iter().map(|k| (String::new(), k.clone())).collect();
            out.push(group_drag(group_heading(tr::new_scope_global(), global.len(), style::FAINT, wide), host, all));
            for k in &global {
                let row = rail_row(self, cur, live, k, k == active && main_common.is_none(), false, wide);
                out.push(self.item_row(live, tip(row, tr::global_item_tip()), k, host));
            }
            out.push(space().height(4).boxed());
        }
        let mut owners: Vec<&str> = Vec::new();
        for (s, _) in &self.common {
            if !owners.contains(&s.as_str()) {
                owners.push(s);
            }
        }
        for owner in owners {
            let Some(ol) = self.live(owner) else {
                continue;
            };
            let keys: Vec<&ItemKey> = self
                .common
                .iter()
                .filter(|(s, k)| s == owner && self.common_alive(ol, k) && self.host_of(owner, k) == host)
                .map(|(_, k)| k)
                .collect();
            if keys.is_empty() {
                continue;
            }
            let label = if owner == cur {
                format!("{} · {}", ol.info.title, tr::common_current())
            } else {
                ol.info.title.clone()
            };
            let all = keys.iter().map(|k| (self.entry_owner(owner, k), (*k).clone())).collect();
            out.push(group_drag(group_heading(label, keys.len(), style::ACCENT_TEXT, wide), host, all));
            for k in keys {
                let on = match &main_common {
                    Some((o, mk)) => o == owner && mk == k,
                    None => owner == cur && k == active,
                };
                out.push(self.item_row(ol, rail_row(self, owner, ol, k, on, false, wide), k, host));
            }
            out.push(space().height(4).boxed());
        }
        out
    }

    /// 공통 탭으로 고정 / 공통 해제.
    pub(crate) fn toggle_common(&mut self, sid: String, k: ItemKey) {
        match self.common.iter().position(|(s, x)| *s == sid && *x == k) {
            Some(i) => {
                self.common.remove(i);
            }
            None => self.common.push((sid, k)),
        }
    }
}
