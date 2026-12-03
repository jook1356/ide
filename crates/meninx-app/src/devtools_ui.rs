//! 개발자 도구 of a browser tab (also a widget's or a preview's): `{ }` / F12 open and close
//! them where they were last used, the `▾` menu and the strip above docked ones move them:
//! below the page, right of it, or a window of the app of their own. In every place they are
//! one view (`meninx_web::WebView::open_dev_tools_view`: with windowed pages CEF's own DevTools
//! in a child window, else Chrome's DevTools front end talking to the page through
//! `meninx-web`'s `inspector.rs`), so moving them keeps what they show. The split between a
//! page and docked DevTools is dragged like the app's dividers; their windows follow the tabs'
//! state after each update (`sync_devtools_windows`). A DevTools window has its own
//! `WindowedHost`; windowed DevTools in it move to the app window before it closes. See
//! `docs/browser-devtools.md`.

use crate::pc::Pc;
use iced::widget::{button, column, container, mouse_area, row, space, text};
use iced::{
    Alignment, Element, Fill, FillPortion, Rectangle, Size, Task, Widget as _, mouse,
    window,
};
use meninx_web::{ViewOptions, WebView, WebViewWidget};

use crate::app::{ServerApp, Message};
use crate::browser::Browser;
use crate::i18n::tr;
use crate::icons::Icon;
use crate::style;
use crate::ui_state::DevToolsDock;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// Thickness of the split between a page and its docked DevTools.
const SPLIT_W: f32 = 5.0;
/// A DevTools window when it opens, and the smallest it gets.
const WINDOW_SIZE: Size = Size::new(960.0, 640.0);
const WINDOW_MIN: Size = Size::new(360.0, 240.0);

/// A browser tab's open DevTools.
pub struct DevToolsOpen {
    pub dock: DevToolsDock,
    /// The front end, wherever it is drawn.
    pub view: WebView,
}

impl DevToolsOpen {
    /// Hidden from CEF while not on screen: docked under a tab that is not shown (a window of
    /// their own stays on screen).
    pub fn hidden(&self, tab_shown: bool) -> bool {
        self.dock != DevToolsDock::Window && !tab_shown
    }
}

#[derive(Debug, Clone)]
pub enum DevToolsMsg {
    /// `{ }` / F12 of a browser tab: open (where last used) or close.
    Toggle(u32),
    /// F12: toggle the shown browser tab's, if one is shown.
    ToggleShown,
    /// Open (or move) a tab's DevTools at a place.
    Dock(u32, DevToolsDock),
    Close(u32),
    /// The `▾` menu of a tab's header: open / close.
    Menu(Option<u32>),
    /// The split between a page and its docked DevTools is pressed.
    SplitPressed(u32),
    /// A DevTools window's HWND (Windows): the parent of windowed DevTools drawn in it.
    Hwnd(window::Id, Option<isize>),
}

impl ServerApp {
    pub(crate) fn on_devtools(&mut self, pc: &mut Pc, m: DevToolsMsg) -> Task<Message> {
        match m {
            DevToolsMsg::Toggle(id) => self.toggle_devtools(pc, id),
            DevToolsMsg::ToggleShown => {
                if let Some(id) = self.shown_browser() {
                    self.toggle_devtools(pc, id);
                }
            }
            DevToolsMsg::Dock(id, dock) => self.open_devtools(pc, id, dock),
            DevToolsMsg::Close(id) => self.close_devtools(id),
            DevToolsMsg::Menu(open) => self.devtools_menu = open,
            DevToolsMsg::SplitPressed(id) => self.devtools_drag = Some(id),
            DevToolsMsg::Hwnd(win, hwnd) => {
                if let Some(h) = hwnd.filter(|_| self.devtools_window_tab(win).is_some()) {
                    crate::script::log(&format!("devtools window: hwnd {h}"));
                    self.devtools_hwnds.retain(|(w, _)| *w != win);
                    self.devtools_hwnds.push((win, h));
                }
            }
        }
        Task::none()
    }

    fn toggle_devtools(&mut self, pc: &mut Pc, id: u32) {
        let open = self.browser_mut(id).is_some_and(|b| b.devtools.is_some());
        if open {
            self.close_devtools(id);
        } else {
            self.open_devtools(pc, id, pc.prefs.devtools.dock);
        }
    }

    /// Open a tab's DevTools at `dock` (moving them there when open elsewhere); remembered as
    /// the place to open them next time.
    fn open_devtools(&mut self, pc: &mut Pc, id: u32, dock: DevToolsDock) {
        self.devtools_menu = None;
        let runtime = pc.runtime.clone();
        let shown = self.shown_browser() == Some(id);
        let Some(b) = self.browser_mut(id) else { return };
        let Some(page) = b.view.clone() else { return };
        match &mut b.devtools {
            Some(open) => open.dock = dock,
            None => {
                let options = ViewOptions {
                    size: Size::new(640.0, 300.0),
                    background: style::BG,
                    // Windowed like the page (`docs/browser-devtools.md`): CEF's own DevTools
                    // in a child window of the app window, moved into the window they are
                    // drawn in (docked in the detail window, a window of their own).
                    parent_window: crate::browser::windowed_parent(pc),
                    ..Default::default()
                };
                match WebView::open_dev_tools_view(&runtime, &page, options) {
                    Ok(view) => b.devtools = Some(DevToolsOpen { dock, view }),
                    Err(e) => {
                        tracing::warn!("could not open developer tools: {e:#}");
                        b.error = Some(tr::err_web_view(&format!("{e:#}")));
                        return;
                    }
                }
            }
        }
        if let Some(open) = &b.devtools {
            open.view.set_hidden(open.hidden(shown));
            open.view.set_focus(true);
        }
        pc.prefs.devtools.dock = dock;
        self.save_ui();
    }

    pub(crate) fn close_devtools(&mut self, id: u32) {
        self.devtools_menu = None;
        if self.devtools_drag == Some(id) {
            self.devtools_drag = None;
        }
        if let Some(open) = self.browser_mut(id).and_then(|b| b.devtools.take()) {
            open.view.close();
        }
    }

    /// The pointer moved while the split of `id` is dragged (window `win`'s coordinates).
    pub(crate) fn devtools_drag_to(&mut self, pc: &mut Pc, win: window::Id, p: iced::Point) {
        let Some(id) = self.devtools_drag else { return };
        let pane_window = match self.browser_host(id) {
            crate::detail_hosts::Host::Main => pc.win.id,
            crate::detail_hosts::Host::Win(n) => pc.dwin(&self.server_id, n).and_then(|w| w.id),
        };
        if pane_window != Some(win) {
            return;
        }
        let Some(b) = self.browser_mut(id) else { return };
        let (Some(page), Some(open)) = (&b.view, &b.devtools) else { return };
        let (Some(a), Some(d)) = (page.last_bounds(), open.view.last_bounds()) else { return };
        let all = Rectangle {
            x: a.x,
            y: a.y,
            width: (d.x + d.width - a.x).max(1.0),
            height: (d.y + d.height - a.y).max(1.0),
        };
        let range = crate::ui_state::DEVTOOLS_RANGE;
        match open.dock {
            DevToolsDock::Bottom => {
                pc.prefs.devtools.bottom =
                    ((all.y + all.height - p.y) / all.height).clamp(range.0, range.1);
            }
            DevToolsDock::Right => {
                pc.prefs.devtools.right =
                    ((all.x + all.width - p.x) / all.width).clamp(range.0, range.1);
            }
            DevToolsDock::Window => {}
        }
    }

    /// An event of a tab's DevTools view (`true`: it was one).
    pub(crate) fn devtools_web_event(&mut self, pc: &mut Pc, ev: &meninx_web::WebViewEvent) -> bool {
        use meninx_web::WebEvent;
        let shown = self.shown_browser();
        let found = self
            .sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find_map(|b| {
                let open = b.devtools.as_ref().filter(|o| o.view.id() == ev.view)?;
                Some((b.id, open.view.clone(), open.hidden(shown == Some(b.id))))
            });
        let Some((id, view, hidden)) = found else { return false };
        match &ev.event {
            WebEvent::Created => view.set_hidden(hidden),
            // A link in DevTools (docs, a source's address): a new tab beside the page.
            WebEvent::NewWindowRequested(url) => {
                let global = self.global_browsers.iter().any(|b| b.id == id);
                let sid = self
                    .sessions
                    .iter()
                    .find(|l| l.browsers.iter().any(|b| b.id == id))
                    .map(|l| l.info.id.clone());
                let _ = self.open_browser(pc, sid, global, url.clone());
            }
            _ => {}
        }
        true
    }

    // ------------------------------------------------------------ DevTools windows

    /// Open a window for each tab whose DevTools want one, close the others' (after every
    /// update, like the detail window).
    pub(crate) fn sync_devtools_windows(&mut self, pc: &Pc) -> Task<Message> {
        let wanted: Vec<u32> = self
            .sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .filter(|b| b.devtools.as_ref().is_some_and(|o| o.dock == DevToolsDock::Window))
            .map(|b| b.id)
            .collect();
        let mut tasks = Vec::new();
        let main = crate::browser::windowed_parent(pc);
        let hwnds = &mut self.devtools_hwnds;
        let closing = &mut self.devtools_closing;
        self.devtools_windows.retain(|(win, id)| {
            let keep = wanted.contains(id);
            if !keep {
                // Windowed DevTools in it move to the app window first (moved docked, or
                // closing): the OS would destroy them with it.
                let hwnd = hwnds.iter().find(|(w, _)| w == win).map(|(_, h)| *h);
                hwnds.retain(|(w, _)| w != win);
                closing.push(*win);
                tasks.push(release_then_close(*win, hwnd, main));
            }
            keep
        });
        for id in wanted {
            if self.devtools_windows.iter().any(|(_, b)| *b == id) {
                continue;
            }
            let (win, open) = window::open(crate::frame::with_icon(window::Settings {
                size: WINDOW_SIZE,
                min_size: Some(WINDOW_MIN),
                // Its close button closes the DevTools (handled by the app).
                exit_on_close_request: false,
                ..window::Settings::default()
            }));
            self.devtools_windows.push((win, id));
            tasks.push(open.then(|win| {
                window::run(win, crate::frame::hwnd_of)
                    .map(move |h| Message::DevTools(DevToolsMsg::Hwnd(win, h)))
            }));
        }
        Task::batch(tasks)
    }

    /// Before quitting: windowed DevTools in windows of their own move to the app window (the
    /// OS would destroy them with those windows while CEF closes them). Completes once moved.
    pub(crate) fn release_devtools_windows(&self, pc: &Pc) -> Task<Message> {
        let Some(main) = crate::browser::windowed_parent(pc) else { return Task::none() };
        Task::batch(self.devtools_hwnds.iter().map(|(_, h)| {
            Task::future(meninx_web::release_windowed_pages(*h, main)).discard()
        }))
    }

    /// The parent of windowed DevTools drawn in DevTools window `win`, once its HWND is known.
    pub(crate) fn devtools_window_hwnd(&self, win: window::Id) -> Option<isize> {
        if !meninx_web::windowed_requested() {
            return None;
        }
        self.devtools_hwnds.iter().find(|(w, _)| *w == win).map(|(_, h)| *h)
    }

    /// The views of every open DevTools (tests: telling them from pages).
    pub(crate) fn devtools_view_ids(&self) -> Vec<meninx_web::ViewId> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .filter_map(|b| b.devtools.as_ref().map(|o| o.view.id()))
            .collect()
    }

    /// The browser tab whose DevTools window `win` is.
    pub(crate) fn devtools_window_tab(&self, win: window::Id) -> Option<u32> {
        self.devtools_windows.iter().find(|(w, _)| *w == win).map(|(_, id)| *id)
    }

    /// The user closed a DevTools window (or it went): the DevTools close.
    pub(crate) fn on_devtools_window_closed(&mut self, win: window::Id) -> Task<Message> {
        self.devtools_hwnds.retain(|(w, _)| *w != win);
        self.devtools_closing.retain(|w| *w != win);
        if let Some(id) = self.devtools_window_tab(win) {
            self.devtools_windows.retain(|(w, _)| *w != win);
            let in_window = self
                .browser_mut(id)
                .and_then(|b| b.devtools.as_ref())
                .is_some_and(|o| o.dock == DevToolsDock::Window);
            if in_window {
                self.close_devtools(id);
            }
        }
        Task::none()
    }

    fn tab(&self, id: u32) -> Option<&Browser> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find(|b| b.id == id)
    }

    /// A DevTools window's title: theirs and the page's.
    pub(crate) fn devtools_window_title(&self, win: window::Id) -> String {
        let page = self.devtools_window_tab(win).and_then(|id| self.tab(id)).map(Browser::label);
        match page {
            Some(p) => format!("{} - {p}", tr::devtools_title()),
            None => tr::devtools_title(),
        }
    }

    /// A DevTools window: the front end filling it.
    pub(crate) fn devtools_window_view(&self, win: window::Id) -> El<'_> {
        let open = self.devtools_window_tab(win).and_then(|id| self.tab(id)?.devtools.as_ref());
        match open {
            Some(o) => WebViewWidget::new(&o.view).width(Fill).height(Fill).boxed(),
            None => container(space()).width(Fill).height(Fill).style(style::bg(style::BG)).boxed(),
        }
    }

    /// `{ }` and `▾` of a tab's header.
    pub(crate) fn devtools_buttons<'a>(&'a self, b: &'a Browser) -> El<'a> {
        let open = b.devtools.as_ref().map(|o| o.dock);
        // Icons centred in their boxes like the header's other buttons (`view::svg_button`).
        let on = b.view.is_some();
        let toggle_color = match (on, open.is_some()) {
            (false, _) => style::FAINT,
            (true, true) => style::ACCENT_TEXT,
            (true, false) => style::DIM,
        };
        let size = crate::view::SVG_BUTTON;
        let toggle = button(
            container(crate::icons::icon(crate::icons::Icon::Code, crate::view::SVG_BUTTON_ICON, toggle_color))
                .center(size),
        )
        .padding(0)
        .style(style::icon_toggle(open.is_some()))
        .on_press_maybe(on.then_some(Message::DevTools(DevToolsMsg::Toggle(b.id))));
        let menu_open = self.devtools_menu == Some(b.id);
        let caret_color = if on { style::DIM } else { style::FAINT };
        let caret = button(
            container(crate::icons::icon(crate::icons::Icon::ChevronDown, 12.0, caret_color))
                .center_x(14)
                .center_y(size),
        )
        .padding(0)
        .style(style::icon)
            // Open: the popover's outside press closes it (see `side_popover`).
            .on_press_maybe(
                (b.view.is_some() && !menu_open)
                    .then_some(Message::DevTools(DevToolsMsg::Menu(Some(b.id)))),
            );
        let id = b.id;
        let popup = menu_open.then(|| {
            let current = open;
            let item = |glyph: Icon, label: String, msg: DevToolsMsg, on: bool| -> El<'a> {
                let color = if on { style::ACCENT_TEXT } else { style::DIM };
                button(
                    row![
                        container(crate::icons::icon(glyph, 14.0, color)).center_x(16),
                        text(label).size(12),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .width(Fill)
                .style(style::row(false))
                .on_press(Message::DevTools(msg))
                .boxed()
            };
            let place = |glyph, label, to| item(glyph, label, DevToolsMsg::Dock(id, to), current == Some(to));
            let mut list = column![
                place(Icon::LayoutBottombar, tr::devtools_dock_bottom(), DevToolsDock::Bottom),
                place(Icon::LayoutSidebarRight, tr::devtools_dock_right(), DevToolsDock::Right),
                place(Icon::AppWindow, tr::devtools_dock_window(), DevToolsDock::Window),
            ];
            if current.is_some() {
                list = list
                    .push(container(space()).width(Fill).height(1).style(style::bg(style::BORDER)).boxed())
                    .push(item(Icon::X, tr::devtools_close(), DevToolsMsg::Close(id), false));
            }
            container(list.spacing(2))
            .padding(4)
            .width(200)
            .style(style::modal_card)
        });
        let caret = crate::side_popover::end_popover(
            caret,
            popup,
            4.0,
            Message::DevTools(DevToolsMsg::Menu(None)),
        );
        row![tip(toggle.boxed(), tr::devtools_toggle()), tip(caret, tr::devtools_place())]
            .spacing(0)
            .align_y(Alignment::Center)
            .boxed()
    }

    /// A tab's page with its docked DevTools, if any (`page`: the page's widget).
    pub(crate) fn with_devtools<'a>(&'a self, pc: &'a Pc, b: &'a Browser, page: El<'a>) -> El<'a> {
        let Some(DevToolsOpen { dock, view: v }) = &b.devtools else { return page };
        let dock = *dock;
        if dock == DevToolsDock::Window {
            return page;
        }
        let share = pc.prefs.devtools.share(dock);
        let (dt_part, page_part) = (
            (share * 1000.0).round() as u16,
            ((1.0 - share) * 1000.0).round() as u16,
        );
        let strip = self.devtools_strip(b.id, dock);
        let front = WebViewWidget::new(v)
            .width(Fill)
            .height(Fill)
            .dimmed(self.web_covered(pc, self.browser_host(b.id)))
            .boxed();
        let tools = column![strip, front];
        let dragging = self.devtools_drag == Some(b.id);
        let line = container(space())
            .style(style::bg(if dragging { style::ACCENT } else { style::BORDER }));
        match dock {
            DevToolsDock::Right => row![
                container(page).width(FillPortion(page_part)).height(Fill),
                mouse_area(container(line.width(1).height(Fill)).center_x(SPLIT_W).height(Fill))
                    .on_press(Message::DevTools(DevToolsMsg::SplitPressed(b.id)))
                    .interaction(mouse::Interaction::ResizingHorizontally),
                container(tools).width(FillPortion(dt_part)).height(Fill),
            ]
            .boxed(),
            _ => column![
                container(page).height(FillPortion(page_part)).width(Fill),
                mouse_area(container(line.height(1).width(Fill)).center_y(SPLIT_W).width(Fill))
                    .on_press(Message::DevTools(DevToolsMsg::SplitPressed(b.id)))
                    .interaction(mouse::Interaction::ResizingVertically),
                container(tools).height(FillPortion(dt_part)).width(Fill),
            ]
            .boxed(),
        }
    }

    /// The strip above docked DevTools: their name and where they go.
    fn devtools_strip<'a>(&'a self, id: u32, dock: DevToolsDock) -> El<'a> {
        let place = |glyph: Icon, to: DevToolsDock, label: String| -> El<'a> {
            let b = button(container(crate::icons::icon(glyph, 13.0, if dock == to { style::ACCENT_TEXT } else { style::DIM })).center(14))
                .padding([1, 4])
                .style(style::icon_toggle(dock == to))
                .on_press_maybe((dock != to).then_some(Message::DevTools(DevToolsMsg::Dock(id, to))));
            tip(b.boxed(), label)
        };
        let close = button(container(crate::icons::icon(Icon::X, 12.0, style::DIM)).center(14))
            .padding([1, 4])
            .style(style::icon)
            .on_press(Message::DevTools(DevToolsMsg::Close(id)));
        container(
            row![
                text(tr::devtools_title()).size(11).color(style::DIM).width(Fill),
                place(Icon::LayoutBottombar, DevToolsDock::Bottom, tr::devtools_dock_bottom()),
                place(Icon::LayoutSidebarRight, DevToolsDock::Right, tr::devtools_dock_right()),
                place(Icon::AppWindow, DevToolsDock::Window, tr::devtools_dock_window()),
                tip(close.boxed(), tr::devtools_close()),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        )
        .padding([2, 6])
        .width(Fill)
        .style(style::bg(style::PANEL))
        .boxed()
    }
}

/// Close DevTools window `win`; windowed DevTools in it (`hwnd`) first move to the app window
/// (`main`), hidden, as the detail window's pages do (`meninx_web::release_windowed_pages`).
fn release_then_close(win: window::Id, hwnd: Option<isize>, main: Option<isize>) -> Task<Message> {
    match (hwnd, main) {
        (Some(h), Some(main)) => Task::future(meninx_web::release_windowed_pages(h, main))
            .then(move |n| {
                crate::script::log(&format!("devtools window: {} moved to the app window", n.unwrap_or(0)));
                window::close(win)
            }),
        _ => window::close(win),
    }
}
