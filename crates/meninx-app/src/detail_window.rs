//! The detail area in a window of its own (Hermes Desk's region window for `detail`:
//! `lib/regionWindows.ts`, `components/RegionPortal.tsx`; see `docs/detail-window.md`).
//!
//! - "새 창으로 분리" (detail header) detaches the area: it is drawn into a second iced window
//!   (same `ServerApp` state, same widgets; it always shows the selected session's detail) and the
//!   terminal takes its room in the app window. The side panel (Changes / History / Explore)
//!   stays in the app window, like Desk's Changes panel.
//! - Detached is remembered (`ui.json`), also while the window is hidden: the detail toggle and
//!   the window's own close button hide it, the toggle (or opening an item) shows it again, and
//!   it comes back after a restart. Only "앱으로 합치기" puts the area back into the app window.
//! - The pin keeps the window in front of the app window (owned window, like Electron's
//!   `setParentWindow`): it comes up and minimises with the app.
//! - Its place is kept in `ui.json`. On Windows that is the restored rectangle in physical
//!   pixels with the monitor's DPI and the maximised flag (`meninx_web::Placement`), read when the
//!   window loses focus, hides or the app quits, and applied (clamped onto a monitor) while the
//!   window is still hidden: logical positions do not survive monitors of different scale, and
//!   a minimised window reports (-32000, -32000).
//! - Frameless like Desk's region window (`frame.rs`): the app draws the title bar, with the pin
//!   and 앱으로 합치기 beside the caption buttons.

use crate::pc::Pc;
use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Fill, Point, Size, Task, Widget as _, window};

use crate::app::{ServerApp, Message};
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
    /// "새 창으로 분리" (detail header).
    Popout,
    /// "앱으로 합치기" (the window's bar).
    Merge,
    /// The window's pin button.
    TogglePin,
    /// The window exists (apply the pin).
    Opened(window::Id),
    /// Its HWND (Windows): the parent of windowed browsers drawn in it.
    Hwnd(window::Id, Option<isize>),
    /// Where the window was placed (by the OS or from `ui.json`).
    Placed(window::Id, Option<Point>),
    /// The detail window's owner after a pin change: (app window, owner) handles.
    Owner(Option<isize>, Option<isize>),
    /// The window's placement was read (Windows): remember it in `ui.json`.
    Saved(Option<meninx_web::Placement>),
    /// Same, then quit the app (`exit_app`).
    SavedThenExit(Option<meninx_web::Placement>),
}

/// Read the detail window's placement (Windows; nothing elsewhere, where `Moved` / resize
/// events keep it) and hand it to `then`.
fn read_placement(id: window::Id, then: fn(Option<meninx_web::Placement>) -> WinMsg) -> Task<Message> {
    if !cfg!(windows) {
        return Task::none();
    }
    window::run(id, |w| {
        frame::hwnd_of(w).and_then(meninx_web::window_placement)
    })
    .map(move |p| Message::DetailWindow(then(p)))
}

/// Remember the detail window's place (Windows), e.g. before it closes.
pub(crate) fn save_placement(id: window::Id) -> Task<Message> {
    read_placement(id, WinMsg::Saved)
}

/// Move the windowed browsers that are children of the detail window back to the app window,
/// hidden (`meninx_web::release_windowed_pages`): the OS would destroy them with it. Completes
/// once CEF's UI thread moved them (at most 2 s); nothing without windowed browsers.
fn release_pages(pc: &Pc) -> Task<Message> {
    let (Some(main), Some(detail)) = (crate::browser::windowed_parent(pc), pc.detail_win.hwnd) else {
        return Task::none();
    };
    Task::future(meninx_web::release_windowed_pages(detail, main))
        .map(|n| match n {
            Some(n) => crate::script::log(&format!("detail window: {n} page(s) moved to the app window")),
            None => crate::script::log("detail window: moving its pages timed out"),
        })
        .discard()
}

/// Close the detail window `id` (`pc.detail_win` is already reset or about to be): its pages
/// move to the app window first, then its place is saved and it closes. Until it is gone it
/// draws nothing (`pc.detail_win.closing`, `chrome.rs`), so no page is placed in it again.
/// Set `closing` after resetting `pc.detail_win`.
pub(crate) fn close_detail(pc: &Pc, id: window::Id) -> Task<Message> {
    release_pages(pc).chain(save_placement(id)).chain(window::close(id))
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
    /// The detail pane is drawn in the app window (shown and not detached).
    pub fn detail_in_app(&self, pc: &Pc) -> bool {
        !pc.prefs.detail_collapsed && !pc.prefs.detail_detached
    }

    /// Desk's `상세 · <session>` (`상세 보기` without a session), shown in the title bar.
    fn detail_window_label(&self) -> String {
        match self.selected_live() {
            Some(l) => tr::detail_window_title(&l.info.title),
            None => tr::detail_window_title_idle(),
        }
    }

    /// The window's OS title (taskbar, Alt+Tab): the label plus the app's name.
    pub fn detail_window_title(&self) -> String {
        format!("{} — Meninx", self.detail_window_label())
    }

    /// Open or close the detail window so it matches the state: open while detached and shown
    /// (once there is a session to show; it then stays open without one), closed otherwise.
    pub(crate) fn sync_detail_window(&mut self, pc: &mut Pc) -> Task<Message> {
        // The window is the PC's: only the shown server opens or closes it (`shell.rs`).
        if !self.shown {
            return Task::none();
        }
        let want = pc.prefs.detail_detached
            && !pc.prefs.detail_collapsed
            && pc.win.id.is_some()
            && (pc.detail_win.id.is_some() || self.selected.is_some());
        match (want, pc.detail_win.id) {
            (true, None) => self.open_detail_window(pc),
            (false, Some(id)) => {
                crate::script::log("detail window: close");
                let close = close_detail(pc, id);
                pc.detail_win.id = None;
                pc.detail_win.ready = false;
                pc.detail_win.hwnd = None;
                pc.detail_win.closing = Some(id);
                close
            }
            _ => Task::none(),
        }
    }

    fn open_detail_window(&mut self, pc: &mut Pc) -> Task<Message> {
        // Windows: opened hidden, placed from the saved physical rectangle once it exists, then
        // shown (`show_detail_window`). A logical place saved by an older version is dropped
        // there (it may be off every monitor).
        let geom = pc
            .prefs
            .detail_window
            .filter(|g| !cfg!(windows) && g.dpi.is_none());
        let size = geom
            .map(|g| Size::new(g.width.max(MIN_SIZE.width), g.height.max(MIN_SIZE.height)))
            .unwrap_or(DEFAULT_SIZE);
        let position = match geom {
            Some(g) => window::Position::Specific(Point::new(g.x, g.y)),
            None => window::Position::Default,
        };
        let (id, open) = window::open(frame::frameless(window::Settings {
            size,
            position,
            visible: !cfg!(windows),
            min_size: Some(MIN_SIZE),
            // Its close button hides the area (it stays detached): handled by the app.
            exit_on_close_request: false,
            ..window::Settings::default()
        }));
        crate::script::log(&format!("detail window: open {size:?} at {position:?}"));
        pc.detail_win.id = Some(id);
        pc.detail_win.maximized = false;
        pc.detail_win.size = size;
        pc.detail_win.pos = None;
        open.map(|id| Message::DetailWindow(WinMsg::Opened(id)))
    }

    pub(crate) fn on_detail_window(&mut self, pc: &mut Pc, m: WinMsg) -> Task<Message> {
        match m {
            WinMsg::Popout => {
                crate::script::log("detail: open in a new window");
                pc.prefs.detail_detached = true;
                pc.prefs.detail_collapsed = false;
                self.open_items = false;
                self.save_ui();
                self.sync_web(pc);
                let focus = match pc.detail_win.id {
                    Some(id) => window::gain_focus(id),
                    None => Task::none(),
                };
                Task::batch([focus, self.sync_detail(pc)])
            }
            WinMsg::Merge => {
                crate::script::log("detail: merge into the app window");
                pc.prefs.detail_detached = false;
                pc.prefs.detail_collapsed = false;
                self.open_items = false;
                self.save_ui();
                self.sync_web(pc);
                self.sync_detail(pc)
            }
            WinMsg::TogglePin => {
                pc.prefs.detail_pinned = !pc.prefs.detail_pinned;
                crate::script::log(&format!("detail window pinned: {}", pc.prefs.detail_pinned));
                self.save_ui();
                self.apply_pin(pc)
            }
            WinMsg::Opened(id) => {
                if Some(id) != pc.detail_win.id {
                    return Task::none();
                }
                crate::script::log("detail window: opened");
                pc.detail_win.ready = true;
                let size = Task::batch([
                    window::run(id, frame::hwnd_of).map(move |h| Message::DetailWindow(WinMsg::Hwnd(id, h))),
                    window::size(id).map(move |s| Message::WindowResized(id, s)),
                    window::position(id).map(move |p| Message::DetailWindow(WinMsg::Placed(id, p))),
                    frame::enable_snap_layout(id),
                    frame::watch_activation(id),
                ]);
                let then = if pc.prefs.detail_pinned {
                    Task::batch([size, self.apply_pin(pc)])
                } else {
                    size
                };
                self.show_detail_window(pc, id).chain(then)
            }
            WinMsg::Saved(p) => {
                self.remember_placement(pc, p);
                Task::none()
            }
            WinMsg::Hwnd(id, h) => {
                if Some(id) == pc.detail_win.id {
                    crate::script::log(&format!("detail window: hwnd {}", h.is_some()));
                    pc.detail_win.hwnd = h;
                }
                Task::none()
            }
            WinMsg::SavedThenExit(p) => {
                self.remember_placement(pc, p);
                // Its pages go back to the app window before the windows close
                // (`docs/detail-window.md`, Quitting).
                Task::batch([release_pages(pc), self.release_devtools_windows(pc)]).chain(iced::exit())
            }
            WinMsg::Placed(id, p) => {
                if Some(id) == pc.detail_win.id
                    && let Some(p) = p
                {
                    self.on_detail_window_moved(pc, p);
                }
                Task::none()
            }
            WinMsg::Owner(app, owner) => {
                crate::script::log(&format!(
                    "detail window owner: {owner:?} (app window {app:?})"
                ));
                pc.detail_win.owner = Some((app, owner));
                Task::none()
            }
        }
    }

    /// Windows: place the hidden window from `ui.json` (clamped onto a monitor), show it and
    /// maximise it if it was. Elsewhere it is already shown where iced put it.
    fn show_detail_window(&self, pc: &Pc, id: window::Id) -> Task<Message> {
        if !cfg!(windows) {
            return Task::none();
        }
        let saved = saved_placement(pc.prefs.detail_window);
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
        place
            .chain(window::set_mode(id, window::Mode::Windowed))
            .chain(maximize)
    }

    /// Keep a placement read from the window (Windows) in `ui.json`.
    fn remember_placement(&mut self, pc: &mut Pc, p: Option<meninx_web::Placement>) {
        let Some(p) = p else { return };
        let g = WindowGeom {
            x: p.x as f32,
            y: p.y as f32,
            width: p.width as f32,
            height: p.height as f32,
            dpi: Some(p.dpi),
            maximized: p.maximized,
        };
        if pc.prefs.detail_window != Some(g) {
            crate::script::log(&format!("detail window: saved place {p:?}"));
            pc.prefs.detail_window = Some(g);
            // Not `save_ui`: this can arrive after `close_for_reopen` reloaded the state, whose
            // `selected` is still unset until the session list loads.
            self.ui.save_to(&self.ui_file);
        }
    }

    /// Quit the app, remembering the detail window's place first (Windows).
    pub(crate) fn exit_after_saving_detail(&self, pc: &Pc) -> Task<Message> {
        match pc.detail_win.id {
            Some(id) if cfg!(windows) => read_placement(id, WinMsg::SavedThenExit),
            _ => self.release_devtools_windows(pc).chain(iced::exit()),
        }
    }

    /// The detail window was resized: remember its size, then ask whether it is maximised
    /// (the title bar's maximise / restore glyph and the resize grips follow it).
    pub(crate) fn on_detail_window_resized(&mut self, pc: &mut Pc, id: window::Id, size: Size) -> Task<Message> {
        pc.detail_win.size = size;
        self.remember_detail_geometry(pc);
        frame::query_maximized(id)
    }

    /// Make the detail window owned by the app window (pinned) or a top-level window again:
    /// an owned window on Windows, a child window on macOS (`meninx_web::set_window_owner`).
    fn apply_pin(&self, pc: &Pc) -> Task<Message> {
        let (Some(main), Some(detail)) = (pc.win.id, pc.detail_win.id) else {
            return Task::none();
        };
        let pinned = pc.prefs.detail_pinned;
        // Linux (X11 / Wayland) has no owner to set on a live window: the pin keeps it on top.
        if !cfg!(any(windows, target_os = "macos")) {
            let _ = main;
            let level = if pinned {
                window::Level::AlwaysOnTop
            } else {
                window::Level::Normal
            };
            return window::set_level(detail, level);
        }
        window::run(main, frame::owner_handle_of).then(move |app| {
            window::run(detail, move |w| {
                let child = frame::owner_handle_of(w)?;
                meninx_web::set_window_owner(child, if pinned { app } else { None });
                meninx_web::window_owner(child)
            })
            .map(move |owner| Message::DetailWindow(WinMsg::Owner(app, owner)))
        })
    }

    /// The window's own close button: the area hides and stays detached (Desk: the window is
    /// the area itself).
    pub(crate) fn on_detail_window_close(&mut self, pc: &mut Pc) -> Task<Message> {
        crate::script::log("detail window: close button (hide, stays detached)");
        pc.prefs.detail_collapsed = true;
        self.open_items = false;
        self.save_ui();
        self.sync_web(pc);
        self.sync_detail(pc)
    }

    /// A window is gone. The detail window closing by itself (not through the app) counts as
    /// hiding it.
    pub(crate) fn on_window_closed(&mut self, pc: &mut Pc, id: window::Id) -> Task<Message> {
        if Some(id) == pc.detail_win.closing {
            pc.detail_win.closing = None;
        }
        if Some(id) != pc.detail_win.id {
            return Task::none();
        }
        pc.detail_win.id = None;
        pc.detail_win.ready = false;
        pc.detail_win.hwnd = None;
        self.on_detail_window_close(pc)
    }

    /// Remember the window's place for the next opening (saved with `ui.json`), once both its
    /// position and size are known; not while maximised or minimised. Windows reads the
    /// placement from the OS instead (`remember_placement`).
    fn remember_detail_geometry(&mut self, pc: &mut Pc) {
        if cfg!(windows) || pc.detail_win.maximized {
            return;
        }
        if let Some(p) = pc.detail_win.pos
            && p.x > -10_000.0
            && p.y > -10_000.0
        {
            let s = pc.detail_win.size;
            pc.prefs.detail_window = Some(WindowGeom {
                x: p.x,
                y: p.y,
                width: s.width,
                height: s.height,
                dpi: None,
                maximized: false,
            });
        }
    }

    pub(crate) fn on_detail_window_moved(&mut self, pc: &mut Pc, p: Point) {
        pc.detail_win.pos = Some(p);
        self.remember_detail_geometry(pc);
    }

    /// The detail window: a title bar drawn by the app (Desk's region title bar: title, pin,
    /// 앱으로 합치기, then the caption buttons) above the detail pane of the selected session,
    /// with resize grips along the edges while not maximised. `toasts`: the app's toasts about
    /// the session it shows (`chrome.rs`).
    pub(crate) fn detail_window_view<'p>(&'p self, pc: &'p Pc, toasts: El<'p>) -> El<'p> {
        let pinned = pc.prefs.detail_pinned;
        let pin = button(
            container(icons::icon(
                if pinned { Icon::PinFilled } else { Icon::Pin },
                15.0,
                if pinned {
                    style::ACCENT_TEXT
                } else {
                    style::DIM
                },
            ))
            .center(28),
        )
        .width(28)
        .height(28)
        .padding(0)
        .style(style::icon_toggle(pinned))
        .on_press(Message::DetailWindow(WinMsg::TogglePin));
        let pin_tip = if pinned {
            tr::detail_window_unpin()
        } else {
            tr::detail_window_pin()
        };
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
        .on_press(Message::DetailWindow(WinMsg::Merge));
        let Some(id) = pc.detail_win.id else {
            return text("").boxed();
        };
        let maximized = pc.detail_win.maximized;
        let actions = row![
            tip(pin.boxed(), pin_tip),
            tip(merge.boxed(), tr::detail_window_merge_tip()),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let body: El<'_> = match self.shown_live() {
            Some(live) => self.pane(pc, live, true),
            None => container(text(tr::no_session()).size(13).color(style::DIM))
                .center(Fill)
                .boxed(),
        };
        let content = container(column![
            frame::title_bar(id, self.detail_window_label(), space().boxed(), actions.boxed(), maximized),
            body,
        ])
        .width(Fill)
        .height(Fill)
        .style(style::bg(style::PANEL));
        // The item menu is placed in window coordinates: a layer over the whole window, which
        // windowed browsers leave to the app (`meninx_web::web_layer`); dialogs cover pages
        // themselves (`browser::dialog`).
        let window = iced::widget::stack![
            content,
            toasts,
            meninx_web::web_layer(self.item_menu_layer(pc, true)),
            self.modal_layer(pc, true)
        ]
            .width(Fill)
            .height(Fill);
        frame::with_grips(id, window.boxed(), maximized)
    }
}
