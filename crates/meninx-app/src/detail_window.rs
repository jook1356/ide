//! Detached detail windows (Hermes Desk's region window for `detail`, one per group of
//! detached items: `docs/detail-window.md`; which items each shows is `detail_hosts.rs`).
//!
//! - A window (`PcPrefs::frames`) is open while it is not hidden, once the app window exists,
//!   whichever server and session is shown; the shown server draws it (`chrome.rs`) with the
//!   selected session's tabs there, or says it has none.
//! - Its close button and "앱으로 합치기" close it: its tabs go back to the app window.
//! - The pin keeps it in front of the app window (owned window, like Electron's
//!   `setParentWindow`): it comes up and minimises with the app.
//! - Its place is kept with it (`app.json`). On Windows that is the restored rectangle in
//!   physical pixels with the monitor's DPI and the maximised flag (`meninx_web::Placement`),
//!   read when the window loses focus, hides or the app quits, and applied (clamped onto a
//!   monitor) while the window is still hidden. A new window opens where its items were dropped.
//! - Frameless like Desk's region window (`frame.rs`): the app draws the title bar, with the pin
//!   and 앱으로 합치기 beside the caption buttons.

use crate::pc::Pc;
use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Fill, Point, Size, Task, Widget as _, window};

use crate::app::{Message, ServerApp};
use crate::detail_hosts::{Host, WinNo};
use crate::frame;
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::style;
use crate::ui_state::WindowGeom;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// Desk's region window: 960 x 640 at first, at least 420 x 240.
const DEFAULT_SIZE: Size = Size::new(960.0, 640.0);
const MIN_SIZE: Size = Size::new(420.0, 240.0);

#[derive(Debug, Clone)]
pub enum WinMsg {
    /// "새 창으로 분리" (the app window's detail header): its items into a new window.
    Popout,
    /// "앱으로 합치기" of window `n` (`None`: every window).
    Merge(Option<WinNo>),
    /// Show / hide window `n` (the 상세 영역 menu).
    SetHidden(WinNo, bool),
    /// The window's pin button.
    TogglePin(WinNo),
    /// The window exists (apply the pin).
    Opened(WinNo, window::Id),
    /// Its HWND (Windows): the parent of windowed browsers drawn in it.
    Hwnd(window::Id, Option<isize>),
    /// Where the window was placed (by the OS or from `ui.json`).
    Placed(window::Id, Option<Point>),
    /// A window's owner after a pin change: (app window, owner) handles.
    Owner(window::Id, Option<isize>, Option<isize>),
    /// A window's placement was read (Windows): remember it.
    Saved(window::Id, Option<meninx_web::Placement>),
}

/// Read window `id`'s placement (Windows; nothing elsewhere, where `Moved` / resize events keep
/// it) and remember it.
pub(crate) fn save_placement(id: window::Id) -> Task<Message> {
    if !cfg!(windows) {
        return Task::none();
    }
    window::run(id, |w| frame::hwnd_of(w).and_then(meninx_web::window_placement))
        .map(move |p| Message::DetailWindow(WinMsg::Saved(id, p)))
}

/// Move the windowed browsers that are children of window `hwnd` back to the app window,
/// hidden (`meninx_web::release_windowed_pages`): the OS would destroy them with it. Completes
/// once CEF's UI thread moved them (at most 2 s); nothing without windowed browsers.
fn release_pages(pc: &Pc, hwnd: Option<isize>) -> Task<Message> {
    let (Some(main), Some(detail)) = (crate::browser::windowed_parent(pc), hwnd) else {
        return Task::none();
    };
    Task::future(meninx_web::release_windowed_pages(detail, main))
        .map(|n| match n {
            Some(n) => crate::script::log(&format!("detail window: {n} page(s) moved to the app window")),
            None => crate::script::log("detail window: moving its pages timed out"),
        })
        .discard()
}

/// Close detail window `i` of `pc.detail_wins` (removed from it): its pages move to the app
/// window first, then its place is saved and it closes. Until it is gone it draws nothing
/// (`pc.detail_closing`), so no page is placed in it again.
pub(crate) fn close_detail(pc: &mut Pc, i: usize) -> Task<Message> {
    let w = pc.detail_wins.remove(i);
    let Some(id) = w.id else {
        return Task::none();
    };
    crate::script::log(&format!("detail window {}: close", w.no));
    pc.detail_closing.push((id, w.no));
    meninx_views::drop_zone::forget_scope(&crate::detail_drag::scope_of(Host::Win(w.no)));
    release_pages(pc, w.hwnd).chain(save_placement(id)).chain(window::close(id))
}

/// Every detail window closes (the script's reopen).
pub(crate) fn close_all(pc: &mut Pc) -> Task<Message> {
    let mut tasks = Vec::new();
    while !pc.detail_wins.is_empty() {
        tasks.push(close_detail(pc, 0));
    }
    Task::batch(tasks)
}

/// A placement saved on Windows (physical pixels).
fn saved_placement(g: Option<WindowGeom>) -> Option<meninx_web::Placement> {
    let g = g?;
    Some(meninx_web::Placement {
        x: g.x.round() as i32,
        y: g.y.round() as i32,
        width: g.width.round() as i32,
        height: g.height.round() as i32,
        dpi: g.dpi?,
        maximized: g.maximized,
    })
}

impl ServerApp {
    /// The detail pane is drawn in the app window (shown, and not folded away because all of
    /// the session's items are in detached windows).
    pub fn detail_in_app(&self, pc: &Pc) -> bool {
        !pc.prefs.detail_collapsed && !self.main_pane_empty()
    }

    /// The window number of iced window `id`.
    pub(crate) fn win_no(&self, pc: &Pc, id: window::Id) -> Option<WinNo> {
        pc.dwin_by_id(id).map(|w| w.no)
    }

    /// Desk's `상세 · <session>` for window `n` (its shown item's session, else the selected
    /// one; `상세 보기` without).
    fn detail_window_label(&self, n: WinNo) -> String {
        let session = self
            .win_active(n)
            .and_then(|(o, _)| self.live(&o))
            .or_else(|| self.shown_live())
            .map(|l| l.info.title.clone());
        match session {
            Some(t) => tr::detail_window_title(&t),
            None => tr::detail_window_title_idle(),
        }
    }

    /// Window `id`'s OS title (taskbar, Alt+Tab): the label plus the app's name.
    pub fn detail_window_title(&self, pc: &Pc, id: window::Id) -> String {
        let label = match self.win_no(pc, id) {
            Some(n) => self.detail_window_label(n),
            None => tr::detail_window_title_idle(),
        };
        format!("{label} — Meninx")
    }

    /// Open or close the detail windows so they match the PC's list: open while not hidden.
    pub(crate) fn sync_detail_window(&mut self, pc: &mut Pc) -> Task<Message> {
        // The windows are the PC's: only the shown server opens or closes them (`shell.rs`).
        if !self.shown {
            return Task::none();
        }
        let mut tasks = Vec::new();
        self.frames = pc.prefs.frames.clone();
        let want: Vec<WinNo> = if pc.win.id.is_some() { self.visible_wins() } else { Vec::new() };
        let mut i = 0;
        while i < pc.detail_wins.len() {
            let w = &pc.detail_wins[i];
            if !want.contains(&w.no) {
                tasks.push(close_detail(pc, i));
            } else {
                i += 1;
            }
        }
        for n in want {
            if pc.dwin(n).is_none() {
                tasks.push(self.open_detail_window(pc, n));
            }
        }
        Task::batch(tasks)
    }

    fn open_detail_window(&mut self, pc: &mut Pc, n: WinNo) -> Task<Message> {
        let Some(f) = self.frames.get(&n) else {
            return Task::none();
        };
        // Windows: opened hidden, placed from the saved physical rectangle (or at the drop
        // point) once it exists, then shown (`show_detail_window`).
        let geom = f.geom.filter(|g| !cfg!(windows) && g.dpi.is_none());
        let size = geom
            .map(|g| Size::new(g.width.max(MIN_SIZE.width), g.height.max(MIN_SIZE.height)))
            .unwrap_or(DEFAULT_SIZE);
        let position = match (geom, pc.spawn_at.get(&n).copied()) {
            (Some(g), _) => window::Position::Specific(Point::new(g.x, g.y)),
            // Off Windows the drop point is taken as logical px (no physical placement there).
            (None, Some((x, y))) if !cfg!(windows) => window::Position::Specific(Point::new(x as f32, y as f32)),
            _ => window::Position::Default,
        };
        let (id, open) = window::open(frame::frameless(window::Settings {
            size,
            position,
            visible: !cfg!(windows),
            min_size: Some(MIN_SIZE),
            // Its close button closes it through the app (its tabs go back first).
            exit_on_close_request: false,
            ..window::Settings::default()
        }));
        crate::script::log(&format!("detail window {n}: open {size:?} at {position:?}"));
        pc.detail_wins.push(crate::pc::DetailWindow {
            id: Some(id),
            size,
            no: n,
            ..Default::default()
        });
        open.map(move |id| Message::DetailWindow(WinMsg::Opened(n, id)))
    }

    pub(crate) fn on_detail_window(&mut self, pc: &mut Pc, m: WinMsg) -> Task<Message> {
        match m {
            WinMsg::Popout => {
                crate::script::log("detail: open in a new window");
                self.open_items = false;
                let entries = self.main_entries();
                self.new_window(pc, entries, None)
            }
            WinMsg::Merge(n) => {
                crate::script::log(&format!("detail: merge {n:?} into the app window"));
                self.open_items = false;
                self.merge_windows(pc, n)
            }
            WinMsg::SetHidden(n, hidden) => {
                if !hidden && let Some(id) = pc.dwin(n).and_then(|w| w.id) {
                    self.set_win_hidden(pc, n, false);
                    return window::gain_focus(id);
                }
                self.set_win_hidden(pc, n, hidden);
                Task::none()
            }
            WinMsg::TogglePin(n) => {
                let Some(pinned) = self.frames.get(&n).map(|f| !f.pinned) else {
                    return Task::none();
                };
                self.edit_frames(pc, |f| {
                    if let Some(f) = f.get_mut(&n) {
                        f.pinned = pinned;
                    }
                });
                pc.prefs.detail_pinned = pinned;
                crate::script::log(&format!("detail window {n} pinned: {pinned}"));
                self.apply_pin(pc, n)
            }
            WinMsg::Opened(n, id) => {
                let Some(dw) = pc.dwin_mut(n).filter(|w| w.id == Some(id)) else {
                    return Task::none();
                };
                crate::script::log(&format!("detail window {n}: opened"));
                dw.ready = true;
                let size = Task::batch([
                    window::run(id, frame::hwnd_of).map(move |h| Message::DetailWindow(WinMsg::Hwnd(id, h))),
                    window::size(id).map(move |s| Message::WindowResized(id, s)),
                    window::position(id).map(move |p| Message::DetailWindow(WinMsg::Placed(id, p))),
                    frame::enable_snap_layout(id),
                    frame::watch_activation(id),
                ]);
                let pinned = self.frames.get(&n).is_some_and(|f| f.pinned);
                let then = if pinned { Task::batch([size, self.apply_pin(pc, n)]) } else { size };
                self.show_detail_window(pc, n, id).chain(then)
            }
            WinMsg::Saved(id, p) => {
                self.remember_placement(pc, id, p);
                Task::none()
            }
            WinMsg::Hwnd(id, h) => {
                if let Some(w) = pc.dwin_by_id_mut(id) {
                    crate::script::log(&format!("detail window {}: hwnd {}", w.no, h.is_some()));
                    w.hwnd = h;
                }
                Task::none()
            }
            WinMsg::Placed(id, p) => {
                if let Some(p) = p {
                    self.on_detail_window_moved(pc, id, p);
                }
                Task::none()
            }
            WinMsg::Owner(id, app, owner) => {
                crate::script::log(&format!("detail window owner: {owner:?} (app window {app:?})"));
                if let Some(w) = pc.dwin_by_id_mut(id) {
                    w.owner = Some((app, owner));
                }
                Task::none()
            }
        }
    }

    /// Windows: place the hidden window from its saved place or at the drop point (clamped onto
    /// a monitor), show it and maximise it if it was. Elsewhere it is already shown where iced
    /// put it.
    fn show_detail_window(&mut self, pc: &mut Pc, n: WinNo, id: window::Id) -> Task<Message> {
        let spawn = pc.spawn_at.remove(&n);
        if !cfg!(windows) {
            return Task::none();
        }
        let Some(f) = self.frames.get(&n) else {
            return Task::none();
        };
        let saved = saved_placement(f.geom).or_else(|| {
            // At the drop point: the pointer near the top-left of its title bar, the default
            // size at the app window's DPI.
            let (x, y) = spawn?;
            let scale = pc.win.hwnd.and_then(meninx_web::client_origin).map_or(1.0, |(_, _, s)| s);
            Some(meninx_web::Placement {
                x: x - (40.0 * scale) as i32,
                y: y - (14.0 * scale) as i32,
                width: (DEFAULT_SIZE.width as f64 * scale) as i32,
                height: (DEFAULT_SIZE.height as f64 * scale) as i32,
                dpi: (96.0 * scale).round() as u32,
                maximized: false,
            })
        });
        let place = match saved {
            Some(p) => window::run(id, move |w| {
                let used = frame::hwnd_of(w).and_then(|h| meninx_web::place_window(h, &p));
                crate::script::log(&format!("detail window: placed {used:?} (saved {p:?})"));
            })
            .discard(),
            None => Task::none(),
        };
        let maximize = if saved.is_some_and(|p| p.maximized) {
            window::maximize(id, true)
        } else {
            Task::none()
        };
        place.chain(window::set_mode(id, window::Mode::Windowed)).chain(maximize)
    }

    /// Keep a placement read from window `id` (Windows) with its window (`app.json`).
    fn remember_placement(&mut self, pc: &mut Pc, id: window::Id, p: Option<meninx_web::Placement>) {
        let closing = pc.detail_closing.iter().find(|(w, _)| *w == id).map(|(_, n)| *n);
        let (Some(p), Some(n)) = (p, pc.dwin_by_id(id).map(|w| w.no).or(closing)) else {
            return;
        };
        let g = WindowGeom {
            x: p.x as f32,
            y: p.y as f32,
            width: p.width as f32,
            height: p.height as f32,
            dpi: Some(p.dpi),
            maximized: p.maximized,
        };
        if self.frames.get(&n).is_some_and(|f| f.geom != Some(g)) {
            crate::script::log(&format!("detail window {n}: saved place {p:?}"));
            self.edit_frames(pc, |f| {
                if let Some(f) = f.get_mut(&n) {
                    f.geom = Some(g);
                }
            });
        }
    }

    /// Quit the app: remember every detail window's place first (Windows), move their pages
    /// back to the app window, then exit.
    pub(crate) fn exit_after_saving_detail(&self, pc: &Pc) -> Task<Message> {
        let mut saves = Vec::new();
        let mut release = Vec::new();
        for w in &pc.detail_wins {
            if let Some(id) = w.id {
                saves.push(save_placement(id));
                release.push(release_pages(pc, w.hwnd));
            }
        }
        release.push(self.release_devtools_windows(pc));
        Task::batch(saves).chain(Task::batch(release)).chain(iced::exit())
    }

    /// A detail window was resized: remember its size, then ask whether it is maximised
    /// (the title bar's maximise / restore glyph and the resize grips follow it).
    pub(crate) fn on_detail_window_resized(&mut self, pc: &mut Pc, id: window::Id, size: Size) -> Task<Message> {
        if let Some(w) = pc.dwin_by_id_mut(id) {
            w.size = size;
        }
        self.remember_detail_geometry(pc, id);
        frame::query_maximized(id)
    }

    /// Make window `n` owned by the app window (pinned) or a top-level window again: an owned
    /// window on Windows, a child window on macOS (`meninx_web::set_window_owner`).
    fn apply_pin(&self, pc: &Pc, n: WinNo) -> Task<Message> {
        let (Some(main), Some(detail)) = (pc.win.id, pc.dwin(n).and_then(|w| w.id)) else {
            return Task::none();
        };
        let pinned = self.frames.get(&n).is_some_and(|f| f.pinned);
        // Linux (X11 / Wayland) has no owner to set on a live window: the pin keeps it on top.
        if !cfg!(any(windows, target_os = "macos")) {
            let _ = main;
            let level = if pinned { window::Level::AlwaysOnTop } else { window::Level::Normal };
            return window::set_level(detail, level);
        }
        window::run(main, frame::owner_handle_of).then(move |app| {
            window::run(detail, move |w| {
                let child = frame::owner_handle_of(w)?;
                meninx_web::set_window_owner(child, if pinned { app } else { None });
                meninx_web::window_owner(child)
            })
            .map(move |owner| Message::DetailWindow(WinMsg::Owner(detail, app, owner)))
        })
    }

    /// Window `id`'s own close button: it closes, its tabs go back to the app window (as
    /// 앱으로 합치기).
    pub(crate) fn on_detail_window_close(&mut self, pc: &mut Pc, id: window::Id) -> Task<Message> {
        let Some(n) = self.win_no(pc, id) else {
            return Task::none();
        };
        crate::script::log(&format!("detail window {n}: close button"));
        self.open_items = false;
        self.merge_windows(pc, Some(n))
    }

    /// A window is gone. A detail window closing by itself (not through the app) counts as
    /// its close button.
    pub(crate) fn on_window_closed(&mut self, pc: &mut Pc, id: window::Id) -> Task<Message> {
        pc.detail_closing.retain(|(w, _)| *w != id);
        let Some(i) = pc.detail_wins.iter().position(|w| w.id == Some(id)) else {
            return Task::none();
        };
        let w = pc.detail_wins.remove(i);
        self.merge_windows(pc, Some(w.no))
    }

    /// Remember the window's place for the next opening, once both its position and size are
    /// known; not while maximised or minimised. Windows reads the placement from the OS instead
    /// (`remember_placement`).
    fn remember_detail_geometry(&mut self, pc: &mut Pc, id: window::Id) {
        if cfg!(windows) {
            return;
        }
        let Some(w) = pc.dwin_by_id(id).filter(|w| !w.maximized) else {
            return;
        };
        let (n, size) = (w.no, w.size);
        if let Some(p) = w.pos
            && p.x > -10_000.0
            && p.y > -10_000.0
        {
            let g = WindowGeom {
                x: p.x,
                y: p.y,
                width: size.width,
                height: size.height,
                dpi: None,
                maximized: false,
            };
            self.edit_frames(pc, |f| {
                if let Some(f) = f.get_mut(&n) {
                    f.geom = Some(g);
                }
            });
        }
    }

    pub(crate) fn on_detail_window_moved(&mut self, pc: &mut Pc, id: window::Id, p: Point) {
        if let Some(w) = pc.dwin_by_id_mut(id) {
            w.pos = Some(p);
        }
        self.remember_detail_geometry(pc, id);
    }

    /// Detail window `id`: a title bar drawn by the app (Desk's region title bar: title, pin,
    /// 앱으로 합치기, then the caption buttons) above its pane, with resize grips along the
    /// edges while not maximised. `toasts`: the app's toasts about the session it shows
    /// (`chrome.rs`).
    pub(crate) fn detail_window_view<'p>(&'p self, pc: &'p Pc, id: window::Id, toasts: El<'p>) -> El<'p> {
        let (Some(n), Some(dw)) = (self.win_no(pc, id), pc.dwin_by_id(id)) else {
            return text("").boxed();
        };
        let pinned = self.frames.get(&n).is_some_and(|f| f.pinned);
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
        .on_press(Message::DetailWindow(WinMsg::TogglePin(n)));
        let pin_tip = if pinned { tr::detail_window_unpin() } else { tr::detail_window_pin() };
        let merge = button(
            row![
                icons::icon(Icon::ArrowBarToLeft, 14.0, style::DIM),
                text(tr::detail_window_merge()).size(12),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .style(style::icon)
        .on_press(Message::DetailWindow(WinMsg::Merge(Some(n))));
        let maximized = dw.maximized;
        let actions = row![
            tip(pin.boxed(), pin_tip),
            tip(merge.boxed(), tr::detail_window_merge_tip()),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let host = Host::Win(n);
        let body: El<'_> = match self.win_active(n).and_then(|(o, _)| self.live(&o).or_else(|| self.shown_live())) {
            Some(live) => self.pane(pc, live, host),
            // The selected session has no tab here (the window is the PC's): a drop target.
            None => container(
                column![
                    text(tr::detail_window_empty()).size(13).color(style::DIM),
                    text(tr::detail_window_empty_hint()).size(12).color(style::DIM),
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .center(Fill)
            .boxed(),
        };
        // Dragging the title bar moves the window; dropped over another window, its items
        // merge there (`frame.rs` starts the drag, `detail_drag.rs`).
        let bar = frame::title_bar(id, self.detail_window_label(n), space().boxed(), actions.boxed(), maximized);
        let content = container(column![bar, body])
            .width(Fill)
            .height(Fill)
            .style(style::bg(style::PANEL));
        // The item menu is placed in window coordinates: a layer over the whole window, which
        // windowed browsers leave to the app (`meninx_web::web_layer`); dialogs cover pages
        // themselves (`browser::dialog`).
        let window = iced::widget::stack![
            content,
            toasts,
            self.drag_overlay(host),
            meninx_web::web_layer(self.item_menu_layer(pc, host)),
            self.modal_layer(pc, host)
        ]
        .width(Fill)
        .height(Fill);
        let window = meninx_views::zone_scope(
            crate::detail_drag::scope_of(host),
            meninx_views::drop_zone(crate::detail_drag::scope_of(host), "window", window.boxed()),
        );
        frame::with_grips(id, window, maximized)
    }
}
