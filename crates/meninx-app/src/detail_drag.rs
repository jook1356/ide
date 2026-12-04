//! Dragging open items between the app window and detached windows, VSCode-like
//! (`docs/detail-window.md`; where items are is `detail_hosts.rs`).
//!
//! - A drag starts from a row of 열린 항목 (the pop-over, a window's tab list), a group heading
//!   (the whole group) or the app window pane's ⠿ grip (the whole pane); also from a detached
//!   window's title bar (the window itself, moved by the OS).
//! - Windows: while it lasts the app reads the OS pointer every [`POLL`] (it never drives it):
//!   the topmost window under it is found (`meninx_web::top_window_at`); in one of the app's
//!   windows the point is matched against the drop zones drawn there
//!   (`meninx_views::drop_zone`: the app window's detail pane, its 열린 항목 button, the strip
//!   shown while the pane is folded; a detached window as a whole). Released over nothing of the
//!   app (the desktop, another program), items go to a new window there. A ghost window
//!   follows the pointer with what is dragged and where it would go.
//! - Elsewhere (no global pointer: `docs/platforms.md`) the source window's own events tell
//!   whether the button came up outside it: a new window; merging is done from the item menu.
//! - Within the list it started from, a row drop reorders (`item_menu.rs`, `Reorder`).

use std::time::{Duration, Instant};

use iced::widget::{column, container, mouse_area, row, space, text};
use iced::{Alignment, Element, Fill, Point, Size, Subscription, Task, Widget as _, event, mouse, window};

use crate::app::{Message, ServerApp};
use crate::detail_hosts::{Entry, Host, WinNo};
use crate::i18n::tr;
use crate::pc::Pc;
use crate::style;

type El<'a> = Element<'a, Message>;

/// How often the OS pointer is read during a drag.
const POLL: Duration = Duration::from_millis(16);
/// Hovering the 열린 항목 button this long opens its pop-over.
const SPRING: Duration = Duration::from_millis(450);
/// A detached window moved less than this (physical px) was clicked, not dragged.
const MOVED_MIN: i32 = 8;
const GHOST_SIZE: Size = Size::new(280.0, 46.0);
/// Width of the band around the folded pane's edge that takes a drop (logical px).
const LINE_BAND: f32 = 48.0;

/// The drop-zone scope of a host's window.
pub fn scope_of(host: Host) -> String {
    match host {
        Host::Main => "main".into(),
        Host::Win(n) => format!("w{n}"),
    }
}

/// Zone ids in the app window.
pub const ZONE_PANE: &str = "pane";
pub const ZONE_OPEN: &str = "open-items";
pub const ZONE_STRIP: &str = "strip";

/// What is dragged.
#[derive(Debug, Clone, PartialEq)]
pub enum DragWhat {
    /// Open items (one row, a group or the whole pane), from `Host`.
    Items(Host, Vec<Entry>),
    /// A detached window by its title bar (the OS moves it).
    Window(WinNo),
}

/// Where a drop would go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DropTarget {
    /// Over nothing of the app: a new window there (physical screen px; `None`: where the OS
    /// puts it).
    NewWindow(Option<(i32, i32)>),
    /// Into the app window's pane or a detached window.
    Host(Host),
    /// Over the app but nowhere items can go (the terminal, the session list).
    Nowhere,
}

#[derive(Debug, Clone)]
pub enum XMsg {
    Start(DragWhat),
    /// Read the OS pointer (Windows).
    Poll,
    /// The pointer moved in window `id` (in-window events; off Windows).
    LocalMove(window::Id, Point),
    /// The button came up (off Windows; the last `LocalMove` says where).
    LocalRelease,
    /// The dragged row saw the button come up (its window has the pointer captured).
    ReleasedInWindow,
    /// A whole drag at once (the test script, no OS pointer): `what` dropped on the target; a
    /// dragged window counts as moved.
    Scripted(DragWhat, DropTarget),
    /// Where it would go now (the poll's answer; scripts send it directly).
    Target(DropTarget),
    /// Dropped there.
    Drop(DropTarget),
    Cancel,
    /// A dragged window's tabs go to `Host` (a moment after the drop: [`MERGE_DELAY`]).
    MergeWindow(WinNo, Host),
    GhostOpened(window::Id),
    GhostHwnd(Option<isize>),
}

/// A drag in progress.
#[derive(Debug, Clone)]
pub struct XDrag {
    pub what: DragWhat,
    /// Shown on the ghost: the item, the group or the pane, and how many.
    pub label: String,
    pub target: Option<DropTarget>,
    /// Since when the pointer is over the 열린 항목 button.
    pub spring: Option<Instant>,
    /// A dragged window's outer top-left when the drag started (physical px).
    pub start_pos: Option<(i32, i32)>,
    /// The last in-window pointer (off Windows): window and point.
    pub local: Option<(window::Id, Point)>,
}

impl XDrag {
    pub fn from(&self) -> Option<Host> {
        match &self.what {
            DragWhat::Items(h, _) => Some(*h),
            DragWhat::Window(n) => Some(Host::Win(*n)),
        }
    }

    fn count(&self) -> usize {
        match &self.what {
            DragWhat::Items(_, e) => e.len(),
            DragWhat::Window(_) => 0,
        }
    }
}

/// What [`watch_window_drag`] watches: windows to look through (the dragged one, the ghost), the
/// app window and its drop zones (logical px in its client area).
#[derive(Debug, Clone, Hash)]
struct WindowWatch {
    skip: Vec<isize>,
    main: Option<isize>,
    zones: Vec<(i32, i32, i32, i32)>,
}

impl WindowWatch {
    /// The top-level window under the pointer, the app window's zone it is in, and the button.
    fn read(&self) -> Option<(Option<isize>, Option<usize>, bool)> {
        let p = meninx_web::pointer_state()?;
        let top = meninx_web::top_window_at(p.x, p.y, &self.skip);
        let zone = match (top, self.main) {
            (Some(t), Some(m)) if t == m => meninx_web::client_origin(m).and_then(|(ox, oy, s)| {
                let x = ((p.x - ox) as f64 / s) as i32;
                let y = ((p.y - oy) as f64 / s) as i32;
                self.zones
                    .iter()
                    .rposition(|&(zx, zy, w, h)| x >= zx && x < zx + w && y >= zy && y < zy + h)
            }),
            _ => None,
        };
        Some((top, zone, p.primary_down))
    }
}

/// Read the OS pointer every [`POLL`] off the UI thread and yield when the window under it, the
/// app window's drop zone under it or the primary button changes; ends when the pointer cannot be
/// read.
fn watch_window_drag(w: &WindowWatch) -> impl futures::Stream<Item = ()> + use<> {
    futures::stream::unfold((w.clone(), None), |(w, mut last)| async move {
        loop {
            tokio::time::sleep(POLL).await;
            let now = w.read()?;
            if last != Some(now) {
                last = Some(now);
                return Some(((), (w, last)));
            }
        }
    })
}

/// How long a window dropped on another waits before its tabs move and it closes: the OS ends its
/// move loop after the button comes up, and closing the window inside that loop took the app down.
const MERGE_DELAY: Duration = Duration::from_millis(250);

/// A message starting a drag of `entries` from `from`.
pub fn start_items(from: Host, entries: Vec<Entry>) -> Message {
    Message::XDrag(XMsg::Start(DragWhat::Items(from, entries)))
}

impl ServerApp {
    pub(crate) fn drag_subscription(&self, pc: &Pc) -> Subscription<Message> {
        let Some(d) = &self.xdrag else {
            return Subscription::none();
        };
        if meninx_web::pointer_state().is_some() {
            if let DragWhat::Window(n) = d.what {
                // The OS moves the window: a message only when the window under the pointer or
                // the button changes. Each message rebuilds every window's view, which made the
                // moving window stutter (most of all across monitors of different DPI).
                let skip: Vec<isize> = pc
                    .dwin(n)
                    .and_then(|w| w.hwnd)
                    .into_iter()
                    .chain(pc.ghost.and_then(|(_, h)| h))
                    .collect();
                // The app window's drop zones (its pane, the folded pane's line): entering or
                // leaving one is a change too.
                let zones: Vec<(i32, i32, i32, i32)> = meninx_views::drop_zone::zones(&scope_of(Host::Main))
                    .into_iter()
                    .map(|(_, r)| (r.x as i32, r.y as i32, r.width as i32, r.height as i32))
                    .collect();
                let watch = WindowWatch { skip, main: pc.win.hwnd, zones };
                return Subscription::run_with(watch, watch_window_drag).map(|()| Message::XDrag(XMsg::Poll));
            }
            return iced::time::every(POLL).map(|_| Message::XDrag(XMsg::Poll));
        }
        event::listen_with(|e, _, id| match e {
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::XDrag(XMsg::LocalMove(id, position))),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                Some(Message::XDrag(XMsg::LocalRelease))
            }
            _ => None,
        })
    }

    pub(crate) fn on_xdrag(&mut self, pc: &mut Pc, m: XMsg) -> Task<Message> {
        match m {
            XMsg::Start(what) => self.start_drag(pc, what),
            XMsg::Poll => {
                let Some(p) = meninx_web::pointer_state() else {
                    return Task::none();
                };
                let target = self.hit(pc, p.x, p.y);
                let ghost = self.move_ghost(pc, p.x, p.y);
                if p.primary_down {
                    Task::batch([ghost, self.on_xdrag(pc, XMsg::Target(target))])
                } else {
                    Task::batch([ghost, self.on_xdrag(pc, XMsg::Drop(target))])
                }
            }
            XMsg::LocalMove(id, p) => {
                if let Some(d) = &mut self.xdrag {
                    d.local = Some((id, p));
                }
                Task::none()
            }
            XMsg::ReleasedInWindow if meninx_web::pointer_state().is_some() => {
                // Where the last poll found the pointer (none yet: a short drag in its list).
                let t = self
                    .xdrag
                    .as_ref()
                    .and_then(|d| d.target.or(d.from().map(DropTarget::Host)))
                    .unwrap_or(DropTarget::Nowhere);
                self.on_xdrag(pc, XMsg::Drop(t))
            }
            XMsg::ReleasedInWindow | XMsg::LocalRelease => {
                // Off Windows: outside the window it started in means a new window; inside it,
                // the row's own list (a reorder).
                let outside = self.xdrag.as_ref().and_then(|d| d.local).is_some_and(|(id, p)| {
                    let s = pc.window_size(Some(id));
                    p.x < 0.0 || p.y < 0.0 || p.x > s.width || p.y > s.height
                });
                let here = self.xdrag.as_ref().and_then(|d| d.from()).map_or(DropTarget::Nowhere, DropTarget::Host);
                let t = if outside { DropTarget::NewWindow(None) } else { here };
                self.on_xdrag(pc, XMsg::Drop(t))
            }
            XMsg::Target(t) => {
                let Some(d) = &mut self.xdrag else {
                    return Task::none();
                };
                if d.target != Some(t) {
                    d.target = Some(t);
                }
                // Hovering the 열린 항목 button opens the pop-over (Desk's spring-loading).
                let over_button = matches!(t, DropTarget::Host(Host::Main))
                    && self.drag_zone == Some(ZONE_OPEN)
                    && d.from() != Some(Host::Main);
                match (over_button, d.spring) {
                    (true, None) => d.spring = Some(Instant::now()),
                    (true, Some(since)) if since.elapsed() >= SPRING && !self.open_items => {
                        self.open_items = true;
                    }
                    (false, _) => d.spring = None,
                    _ => {}
                }
                Task::none()
            }
            XMsg::Drop(t) => {
                let Some(d) = self.xdrag.take() else {
                    return Task::none();
                };
                let close = self.close_ghost(pc);
                let reorder = self.item_drag.take();
                crate::script::log(&format!("detail drag: drop {:?} of {} at {t:?}", d.what, d.count()));
                let act = match (d.what, t) {
                    // Off Windows a drop outside the window gives no screen point (`None`).
                    (DragWhat::Items(_, entries), DropTarget::NewWindow(at)) => self.new_window(pc, entries, at),
                    (DragWhat::Items(from, entries), DropTarget::Host(h)) if h != from => {
                        self.move_entries(pc, entries, h, None)
                    }
                    (DragWhat::Items(..), DropTarget::Host(_)) => {
                        // Within its own list: the row's reorder.
                        match reorder {
                            Some(r) => self.finish_reorder(r),
                            None => Task::none(),
                        }
                    }
                    (DragWhat::Window(n), DropTarget::Host(h)) if h != Host::Win(n) => {
                        if self.window_moved(pc, n, d.start_pos) {
                            Task::perform(tokio::time::sleep(MERGE_DELAY), move |()| {
                                Message::XDrag(XMsg::MergeWindow(n, h))
                            })
                        } else {
                            Task::none()
                        }
                    }
                    _ => Task::none(),
                };
                Task::batch([close, act])
            }
            XMsg::MergeWindow(n, h) => {
                let target_ok = match h {
                    Host::Main => true,
                    Host::Win(m) => self.frames.contains_key(&m),
                };
                if !self.frames.contains_key(&n) || !target_ok {
                    return Task::none();
                }
                let Host::Win(m) = h else {
                    return self.merge_windows(pc, Some(n));
                };
                // The selected session's tabs move (the first shown); every other tab of the
                // window, of any session and server, follows it there (`Shell::tidy_frames`)
                // and the window closes.
                let entries = self.win_entries(n);
                let moved = self.move_entries(pc, entries, h, None);
                pc.frame_merges.push((n, m));
                self.fold_frame(n, m);
                self.edit_frames(pc, |f| {
                    f.remove(&n);
                });
                Task::batch([moved, self.sync_detail_window(pc)])
            }
            XMsg::Scripted(what, t) => {
                crate::script::log(&format!("detail drag (script): {what:?} -> {t:?}"));
                self.xdrag = Some(XDrag {
                    what,
                    label: String::new(),
                    target: None,
                    spring: None,
                    start_pos: None,
                    local: None,
                });
                self.on_xdrag(pc, XMsg::Drop(t))
            }
            XMsg::Cancel => {
                self.xdrag = None;
                self.item_drag = None;
                self.close_ghost(pc)
            }
            XMsg::GhostOpened(id) => {
                if pc.ghost.is_some_and(|(g, _)| g == id) {
                    return iced::window::run(id, crate::frame::hwnd_of)
                        .map(|h| Message::XDrag(XMsg::GhostHwnd(h)));
                }
                Task::none()
            }
            XMsg::GhostHwnd(h) => {
                if let (Some(g), Some(h)) = (&mut pc.ghost, h) {
                    g.1 = Some(h);
                    if self.xdrag.is_some() {
                        meninx_web::make_ghost_window(h);
                    } else {
                        meninx_web::hide_window(h);
                    }
                }
                Task::none()
            }
        }
    }

    fn start_drag(&mut self, pc: &mut Pc, what: DragWhat) -> Task<Message> {
        let label = match &what {
            DragWhat::Items(_, e) if e.is_empty() => return Task::none(),
            DragWhat::Items(_, e) => self.drag_label(e),
            DragWhat::Window(n) => tr::detail_drag_window(&n.to_string()),
        };
        crate::script::log(&format!("detail drag: start {what:?}"));
        self.item_menu = None;
        if !matches!(what, DragWhat::Items(Host::Main, _)) {
            self.open_items = false;
        }
        let start_pos = match &what {
            DragWhat::Window(n) => pc
                .dwin(*n)
                .and_then(|w| w.hwnd)
                .and_then(meninx_web::window_placement)
                .map(|p| (p.x, p.y)),
            DragWhat::Items(..) => None,
        };
        let ghost = matches!(what, DragWhat::Items(..)) && meninx_web::pointer_state().is_some();
        self.xdrag = Some(XDrag {
            what,
            label,
            target: None,
            spring: None,
            start_pos,
            local: None,
        });
        if ghost { self.open_ghost(pc) } else { Task::none() }
    }

    /// What the ghost says is dragged.
    fn drag_label(&self, e: &[Entry]) -> String {
        let name = |(o, k): &Entry| {
            let live = self.live(o).or_else(|| self.shown_live())?;
            Some(match k {
                crate::detail::ItemKey::Browser(id) => self.browser(live, *id).map(|b| b.label()).unwrap_or_default(),
                crate::detail::ItemKey::Terminal(id) => {
                    self.find_uterm(live, id).map(|t| t.info.title.clone()).unwrap_or_default()
                }
                k => crate::detail_view::item_names(k, live).0,
            })
        };
        let first = e.first().and_then(name).unwrap_or_default();
        match e.len() {
            1 => first,
            n => tr::detail_drag_many(n as i64, &first),
        }
    }

    /// The window under screen point (x, y) and the drop target there.
    fn hit(&mut self, pc: &Pc, x: i32, y: i32) -> DropTarget {
        self.drag_zone = None;
        let mut skip: Vec<isize> = pc.ghost.and_then(|(_, h)| h).into_iter().collect();
        let dragged_window = match self.xdrag.as_ref().map(|d| &d.what) {
            Some(DragWhat::Window(n)) => Some(*n),
            _ => None,
        };
        if let Some(n) = dragged_window
            && let Some(h) = pc.dwin(n).and_then(|w| w.hwnd)
        {
            skip.push(h);
        }
        let Some(top) = meninx_web::top_window_at(x, y, &skip) else {
            return DropTarget::NewWindow(Some((x, y)));
        };
        if pc.win.hwnd == Some(top) {
            // Only the pane (or the folded pane's line) and 열린 항목 take tabs or a window.
            let Some((ox, oy, scale)) = meninx_web::client_origin(top) else {
                return DropTarget::Nowhere;
            };
            let p = Point::new(((x - ox) as f64 / scale) as f32, ((y - oy) as f64 / scale) as f32);
            return match meninx_views::zone_at(&scope_of(Host::Main), p).as_deref() {
                Some(ZONE_OPEN) => {
                    self.drag_zone = Some(ZONE_OPEN);
                    DropTarget::Host(Host::Main)
                }
                Some(ZONE_PANE | ZONE_STRIP) => DropTarget::Host(Host::Main),
                _ => DropTarget::Nowhere,
            };
        }
        if let Some(w) = pc.detail_wins.iter().find(|w| w.hwnd == Some(top)) {
            return DropTarget::Host(Host::Win(w.no));
        }
        // The app's other windows (DevTools, a closing window): nothing.
        if pc.detail_wins.iter().any(|w| w.hwnd == Some(top)) || self.devtools_hwnds.iter().any(|(_, h)| *h == top) {
            return DropTarget::Nowhere;
        }
        DropTarget::NewWindow(Some((x, y)))
    }

    /// The dragged window was moved (not just clicked): its top-left changed.
    fn window_moved(&self, pc: &Pc, n: WinNo, start: Option<(i32, i32)>) -> bool {
        let now = pc
            .dwin(n)
            .and_then(|w| w.hwnd)
            .and_then(meninx_web::window_placement)
            .map(|p| (p.x, p.y));
        match (start, now) {
            (Some((x0, y0)), Some((x1, y1))) => (x1 - x0).abs() + (y1 - y0).abs() >= MOVED_MIN,
            // Not known (no placement off Windows): a drop on another window counts.
            _ => true,
        }
    }

    fn open_ghost(&mut self, pc: &mut Pc) -> Task<Message> {
        if let Some((_, Some(h))) = pc.ghost {
            meninx_web::make_ghost_window(h);
            return Task::none();
        }
        if pc.ghost.is_some() {
            return Task::none();
        }
        let (id, open) = window::open(window::Settings {
            size: GHOST_SIZE,
            visible: false,
            decorations: false,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            exit_on_close_request: false,
            ..window::Settings::default()
        });
        pc.ghost = Some((id, None));
        open.map(|id| Message::XDrag(XMsg::GhostOpened(id)))
    }

    /// The ghost window is kept (hidden) for the next drag: opening one takes a moment.
    fn close_ghost(&mut self, pc: &mut Pc) -> Task<Message> {
        if let Some((_, Some(h))) = pc.ghost {
            meninx_web::hide_window(h);
        }
        Task::none()
    }

    fn move_ghost(&self, pc: &Pc, x: i32, y: i32) -> Task<Message> {
        if let Some((_, Some(h))) = pc.ghost {
            let scale = meninx_web::client_origin(h).map_or(1.0, |(_, _, s)| s);
            meninx_web::move_window_to(h, x + (16.0 * scale) as i32, y + (14.0 * scale) as i32);
        }
        Task::none()
    }

    /// The ghost window's content: what is dragged and where it would go.
    pub(crate) fn ghost_view(&self) -> El<'_> {
        let Some(d) = &self.xdrag else {
            return space().boxed();
        };
        let note = match d.target {
            Some(DropTarget::NewWindow(_)) if d.count() > 1 => tr::detail_drag_new_window_many(d.count() as i64),
            Some(DropTarget::NewWindow(_)) => tr::detail_drag_new_window(),
            Some(DropTarget::Host(h)) if Some(h) == d.from() => tr::detail_drag_reorder(),
            Some(DropTarget::Host(Host::Main)) => tr::detail_drag_to_app(),
            Some(DropTarget::Host(Host::Win(n))) => tr::detail_drag_to_window(&n.to_string()),
            Some(DropTarget::Nowhere) => tr::detail_drag_nowhere(),
            None => String::new(),
        };
        container(
            column![
                text(d.label.clone()).size(12).color(style::TEXT).wrapping(text::Wrapping::None),
                text(note).size(11).color(style::ACCENT_TEXT).wrapping(text::Wrapping::None),
            ]
            .spacing(2),
        )
        .padding([5, 10])
        .width(Fill)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(style::HEADER.into()),
            border: iced::Border {
                color: style::ACCENT,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
        .boxed()
    }

    /// Over a host's window while a drop there would put items in it: an accent frame and what
    /// a drop does (a detached window as a whole; in the app window the pane).
    pub(crate) fn drag_overlay(&self, host: Host) -> El<'_> {
        let Some(d) = &self.xdrag else {
            return space().boxed();
        };
        if d.target != Some(DropTarget::Host(host)) || d.from() == Some(host) {
            return space().boxed();
        }
        let label = match (host, &d.what) {
            (Host::Main, _) => tr::detail_drop_here_app(),
            (Host::Win(n), _) => tr::detail_drop_here_window(&n.to_string()),
        };
        container(
            container(text(label).size(13).color(style::TEXT))
                .padding([8, 14])
                .style(style::modal_card),
        )
        .center(Fill)
        .style(|_| container::Style {
            background: Some(style::accent_alpha(0.12).into()),
            border: iced::Border {
                color: style::ACCENT,
                width: 2.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        })
        .boxed()
    }

    /// While items or a window are dragged from elsewhere and the app window's pane is folded or
    /// hidden: the edge where the pane would be (between the terminal and the side panel) takes
    /// them, drawn as a line while the pointer is near it. A layer over the work page, so
    /// nothing is laid out again.
    pub(crate) fn drop_strip<'a>(&'a self, pc: &'a Pc) -> Option<El<'a>> {
        let d = self.xdrag.as_ref()?;
        let from_elsewhere = match d.what {
            DragWhat::Items(from, _) => from != Host::Main,
            DragWhat::Window(_) => true,
        };
        if !from_elsewhere || self.detail_in_app(pc) || !self.on_work_page(pc) {
            return None;
        }
        let side = if self.shown_live().is_some() && !pc.prefs.side_hidden {
            self.side_w(pc) + crate::app::DIVIDER_W
        } else {
            0.0
        };
        // A band around the edge takes the drop; only while the pointer is in it the edge shows
        // as an accent line, with what a drop does beside it.
        let on = d.target == Some(DropTarget::Host(Host::Main));
        let half = LINE_BAND / 2.0;
        let (band_w, right) = if side > 0.0 { (LINE_BAND, side - half) } else { (half, 0.0) };
        let line: El<'a> = if on {
            container(space())
                .width(3)
                .height(Fill)
                .style(style::bg(style::ACCENT))
                .boxed()
        } else {
            space().width(3).boxed()
        };
        let band_inner: El<'a> = if side > 0.0 {
            row![space().width(Fill), line, space().width(Fill)].boxed()
        } else {
            row![space().width(Fill), line].boxed()
        };
        let band = container(band_inner).width(band_w).height(Fill);
        let label: El<'a> = if on {
            container(text(tr::detail_drop_strip()).size(12).color(style::TEXT))
                .padding([6, 10])
                .style(style::modal_card)
                .boxed()
        } else {
            space().boxed()
        };
        Some(
            row![
                space().width(Fill),
                label,
                meninx_views::drop_zone(scope_of(Host::Main), ZONE_STRIP, band.boxed()),
                space().width(right.max(0.0)),
            ]
            .height(Fill)
            .align_y(Alignment::Center)
            .boxed(),
        )
    }
}

/// The app window pane's ⠿ grip: a click puts the pane's items into a new window (the old
/// "새 창으로 분리"), a drag takes them where it is dropped.
pub(crate) fn grip<'a>(content: El<'a>, entries: Vec<Entry>) -> El<'a> {
    let mut r = meninx_views::Reorder::new(content);
    if !entries.is_empty() {
        r = r.on_start(start_items(Host::Main, entries));
    }
    mouse_area(El::from(r)).interaction(mouse::Interaction::Grab).boxed()
}
