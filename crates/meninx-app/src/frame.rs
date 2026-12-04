//! Frameless windows (Hermes Desk's `frame: false` windows): the app draws each window's title
//! bar (drag, double-click to maximise, Windows 11-style caption buttons) and thin resize grips
//! along its edges. Used by the app window and the detail window.

use crate::pc::Pc;
use std::sync::LazyLock;

use iced::widget::{button, column, container, image, mouse_area, row, space, stack, svg, text};
use iced::{
    Alignment, Border, Element, Fill, Length, Shadow, Task, Theme, Widget as _, color, mouse,
    window,
};

use crate::app::{ServerApp, Message};
use crate::i18n::tr;
use crate::style;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// Height of a title bar.
pub const BAR_H: f32 = 36.0;
/// Width of a caption button (minimise / maximise / close), as in Windows 11's title bar.
const CAPTION_W: f32 = 46.0;
/// Thickness of the resize grips along a window's edges.
const GRIP: f32 = 5.0;

/// Windows 11 caption glyphs (10 x 10, 1 px strokes); the colour comes from the style.
const GLYPHS: [&str; 4] = [
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M0 5.5h10" fill="none" stroke="#fff"/></svg>"##,
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x=".5" y=".5" width="9" height="9" fill="none" stroke="#fff"/></svg>"##,
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x=".5" y="2.5" width="7" height="7" fill="none" stroke="#fff"/><path d="M2.5 2.5v-2h7v7h-2" fill="none" stroke="#fff"/></svg>"##,
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M.5.5l9 9m0-9l-9 9" fill="none" stroke="#fff"/></svg>"##,
];

#[derive(Clone, Copy)]
enum Glyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

static GLYPH_HANDLES: LazyLock<Vec<svg::Handle>> = LazyLock::new(|| {
    GLYPHS
        .iter()
        .map(|s| svg::Handle::from_memory(s.as_bytes()))
        .collect()
});

/// A title bar or resize grip action on one window.
#[derive(Debug, Clone, Copy)]
pub enum FrameMsg {
    /// Press on the title bar: move the window (the OS move loop, so Aero snap works).
    Drag,
    /// Press on a resize grip.
    Resize(window::Direction),
    Minimize,
    /// Maximise / restore button or a double click on the title bar.
    ToggleMaximize,
    /// The window's maximised state, asked after each resize.
    Maximized(bool),
    /// The app window's minimised state, asked after each of its resizes.
    Minimized(Option<bool>),
}

/// Windows restores owned windows un-maximised: the pinned detail window is maximised again
/// this long after the app window comes back (Desk waits the same).
const REMAXIMIZE_AFTER: std::time::Duration = std::time::Duration::from_millis(50);

/// macOS keeps its own window buttons (the traffic lights, over the app's title bar); elsewhere
/// the app draws minimise / maximise / close.
const NATIVE_BUTTONS: bool = cfg!(target_os = "macos");
/// Room left of the title for macOS' traffic lights.
const TRAFFIC_LIGHTS_W: f32 = 78.0;
/// Width the window's own buttons take in a title bar (the caption buttons on the right, or
/// macOS' traffic lights on the left): room the server tabs cannot use.
pub const WINDOW_BUTTONS_W: f32 = if NATIVE_BUTTONS { TRAFFIC_LIGHTS_W } else { 3.0 * CAPTION_W };
/// The app window's title bar label.
pub const APP_TITLE: &str = "Meninx";
/// The title bar row's spacing and its title's horizontal padding ([`title_bar`]).
const BAR_SPACING: f32 = 4.0;
const TITLE_PAD: f32 = 12.0;
/// The app icon left of the title (`assets/meninx-32.png`, drawn at 16 px so it stays sharp at
/// 200 %), its left padding, and the title's left padding after it.
const TITLE_ICON: f32 = 16.0;
const TITLE_ICON_PAD: f32 = 10.0;
const TITLE_PAD_AFTER_ICON: f32 = 4.0;
static TITLE_ICON_PNG: LazyLock<image::Handle> =
    LazyLock::new(|| image::Handle::from_bytes(&include_bytes!("../assets/meninx-32.png")[..]));

/// Where [`title_bar`] puts its `lead` (the server menu button or tabs) for title `label`.
pub fn lead_x(label: &str) -> f32 {
    let lights = if NATIVE_BUTTONS { TRAFFIC_LIGHTS_W } else { 0.0 };
    lights
        + BAR_SPACING
        + TITLE_ICON_PAD
        + TITLE_ICON
        + BAR_SPACING
        + TITLE_PAD_AFTER_ICON
        + style::text_width(label, 12.0, style::ui())
        + TITLE_PAD
        + BAR_SPACING
}

/// `settings` without the OS title bar: Windows and Linux lose the frame (DWM's shadow and
/// rounded corners are kept on Windows so the window still reads as a window); macOS keeps its
/// frame and traffic lights with the title bar transparent and the content drawn under it.
pub fn frameless(settings: window::Settings) -> window::Settings {
    let settings = with_icon(settings);
    #[cfg(target_os = "macos")]
    return window::Settings {
        platform_specific: window::settings::PlatformSpecific {
            title_hidden: true,
            titlebar_transparent: true,
            fullsize_content_view: true,
        },
        ..settings
    };
    #[cfg(not(target_os = "macos"))]
    window::Settings {
        decorations: false,
        #[cfg(windows)]
        platform_specific: window::settings::PlatformSpecific {
            undecorated_shadow: true,
            corner_preference: window::settings::platform::CornerPreference::Round,
            ..settings.platform_specific
        },
        ..settings
    }
}

/// The app's icon (`assets/meninx.png`, 256 px) on a window's title bar, taskbar button and
/// Alt+Tab entry; the executable's own icon (Explorer, shortcuts) is `assets/meninx.ico`, embedded
/// by `build.rs`. Keeps an icon `settings` already has.
pub fn with_icon(settings: window::Settings) -> window::Settings {
    static PNG: &[u8] = include_bytes!("../assets/meninx.png");
    let icon = settings.icon.or_else(|| {
        window::icon::from_file_data(PNG, None)
            .inspect_err(|e| tracing::warn!("app icon: {e}"))
            .ok()
    });
    window::Settings { icon, ..settings }
}

impl ServerApp {
    pub(crate) fn on_frame(&mut self, pc: &mut Pc, id: window::Id, m: FrameMsg) -> Task<Message> {
        match m {
            FrameMsg::Drag => {
                // A detached window's title bar: dropped over another window, its items merge
                // there (`detail_drag.rs`).
                match self.win_no(pc, id) {
                    Some(n) => {
                        let start = self.on_xdrag(pc, crate::detail_drag::XMsg::Start(crate::detail_drag::DragWhat::Window(n)));
                        start.chain(window::drag(id))
                    }
                    None => window::drag(id),
                }
            }
            FrameMsg::Resize(d) => window::drag_resize(id, d),
            FrameMsg::Minimize => window::minimize(id, true),
            FrameMsg::ToggleMaximize => window::toggle_maximize(id),
            FrameMsg::Maximized(m) => {
                if let Some(w) = pc.dwin_by_id_mut(id) {
                    w.maximized = m;
                } else if Some(id) == pc.win.id {
                    pc.win.maximized = m;
                }
                Task::none()
            }
            FrameMsg::Minimized(m) => {
                let now = m.unwrap_or(false);
                if Some(id) != pc.win.id || now == pc.win.minimized {
                    return Task::none();
                }
                pc.win.minimized = now;
                if now {
                    // Remembered as the app goes away (the owned windows' own state changes next).
                    let frames = &pc.prefs.frames;
                    for w in &mut pc.detail_wins {
                        let pinned = frames.get(&w.no).is_some_and(|f| f.pinned);
                        w.remaximize = pinned && w.maximized;
                    }
                    return Task::none();
                }
                let again: Vec<window::Id> = pc
                    .detail_wins
                    .iter_mut()
                    .filter_map(|w| std::mem::take(&mut w.remaximize).then_some(&*w))
                    .filter_map(|w| w.id)
                    .collect();
                Task::batch(again.into_iter().map(|detail| {
                    Task::perform(tokio::time::sleep(REMAXIMIZE_AFTER), |()| ())
                        .then(move |()| window::maximize(detail, true))
                }))
            }
        }
    }

    /// Ask whether the app window is minimised (after its resizes).
    pub(crate) fn query_minimized(id: window::Id) -> Task<Message> {
        window::is_minimized(id).map(move |m| Message::Frame(id, FrameMsg::Minimized(m)))
    }
}

/// The HWND of a window (`None` off Windows).
pub fn hwnd_of(w: &dyn window::Window) -> Option<isize> {
    use window::raw_window_handle::RawWindowHandle;
    match w.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// The handle `meninx_web::set_window_owner` takes: the HWND on Windows, the `NSView` on macOS
/// (`None` elsewhere).
pub fn owner_handle_of(w: &dyn window::Window) -> Option<isize> {
    use window::raw_window_handle::RawWindowHandle;
    match w.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr() as isize),
        _ => None,
    }
}

/// Windows 11 snap layouts when the pointer rests on window `id`'s maximise button (see
/// `meninx_web::enable_snap_layout`; the button's click is then handled by that hook).
pub fn enable_snap_layout(id: window::Id) -> Task<Message> {
    window::run(id, |w| {
        if let Some(h) = hwnd_of(w) {
            meninx_web::enable_snap_layout(h, BAR_H, CAPTION_W);
        }
    })
    .discard()
}

/// Watch window `id`'s activation (`meninx_web::watch_activation`): whether it is the window the
/// person works in, also while one of its windowed pages has the keyboard focus.
pub fn watch_activation(id: window::Id) -> Task<Message> {
    // Then read once: the window may have opened behind another one (no change reported yet).
    window::run(id, |w| {
        let h = hwnd_of(w);
        if let Some(h) = h {
            meninx_web::watch_activation(h);
        }
        h
    })
    .and_then(|h| Task::done(Message::WindowActivation(h)))
}

/// Ask whether window `id` is maximised (after a resize): the title bar's maximise / restore
/// glyph and the resize grips follow it.
pub fn query_maximized(id: window::Id) -> Task<Message> {
    window::is_maximized(id).map(move |m| Message::Frame(id, FrameMsg::Maximized(m)))
}

/// The title bar of window `id`: `label` on the left, then `lead` (the app window's server menu
/// button), the window's own `actions`, then the
/// caption buttons; a 1 px border below. The bar drags the window (its buttons take their own
/// presses first). The close button sends the same close request as the OS one did.
pub fn title_bar<'a>(
    id: window::Id,
    label: String,
    lead: El<'a>,
    actions: El<'a>,
    maximized: bool,
) -> El<'a> {
    let title = text(label)
        .size(12)
        .color(style::DIM)
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End);
    let frame = move |m| Message::Frame(id, m);
    let captions = row![
        caption(
            Glyph::Minimize,
            false,
            frame(FrameMsg::Minimize),
            tr::window_minimize()
        ),
        if maximized {
            caption(
                Glyph::Restore,
                false,
                frame(FrameMsg::ToggleMaximize),
                tr::window_restore(),
            )
        } else {
            caption(
                Glyph::Maximize,
                false,
                frame(FrameMsg::ToggleMaximize),
                tr::window_maximize(),
            )
        },
        caption(
            Glyph::Close,
            true,
            Message::WindowCloseRequest(id),
            tr::close()
        ),
    ];
    let bar = mouse_area(
        container(
            row![
                space().width(if NATIVE_BUTTONS { TRAFFIC_LIGHTS_W } else { 0.0 }),
                container(image(TITLE_ICON_PNG.clone()).width(TITLE_ICON).height(TITLE_ICON))
                    .padding(iced::Padding::ZERO.left(TITLE_ICON_PAD)),
                container(title).padding(iced::Padding::ZERO.left(TITLE_PAD_AFTER_ICON).right(TITLE_PAD)),
                lead,
                space().width(Fill),
                actions,
                space().width(8),
                if NATIVE_BUTTONS { space().boxed() } else { captions.boxed() },
            ]
            .spacing(BAR_SPACING)
            .height(Fill)
            .align_y(Alignment::Center),
        )
        .height(BAR_H)
        .width(Fill)
        .style(style::bg(style::RAIL)),
    )
    .on_press(frame(FrameMsg::Drag))
    .on_double_click(frame(FrameMsg::ToggleMaximize));
    column![
        bar,
        container(space())
            .height(1)
            .width(Fill)
            .style(style::bg(style::BORDER)),
    ]
    .boxed()
}

/// `content` with invisible resize grips along the edges of window `id` (none while maximised).
/// Always a stack, so maximising keeps the content's widget tree (terminal, web views).
pub fn with_grips<'a>(id: window::Id, content: El<'a>, maximized: bool) -> El<'a> {
    // macOS resizes from its own frame.
    if maximized || NATIVE_BUTTONS {
        return stack![content, space()].width(Fill).height(Fill).boxed();
    }
    use window::Direction as D;
    let g = |d, w: Length, h: Length| grip(id, d, w, h);
    let grips = column![
        row![
            g(D::NorthWest, GRIP.into(), GRIP.into()),
            g(D::North, Fill, GRIP.into()),
            g(D::NorthEast, GRIP.into(), GRIP.into()),
        ],
        row![
            g(D::West, GRIP.into(), Fill),
            space().width(Fill).height(Fill),
            g(D::East, GRIP.into(), Fill),
        ]
        .height(Fill),
        row![
            g(D::SouthWest, GRIP.into(), GRIP.into()),
            g(D::South, Fill, GRIP.into()),
            g(D::SouthEast, GRIP.into(), GRIP.into()),
        ],
    ];
    stack![content, grips].width(Fill).height(Fill).boxed()
}

/// A caption button (Windows 11 look: flat, red behind the close glyph).
fn caption<'a>(glyph: Glyph, close: bool, msg: Message, label: String) -> El<'a> {
    let b = button(
        container(
            svg(GLYPH_HANDLES[glyph as usize].clone())
                .width(10)
                .height(10)
                .style(|_, _| svg::Style {
                    color: Some(style::TEXT),
                }),
        )
        .center(Fill),
    )
    .width(CAPTION_W)
    .height(Fill)
    .padding(0)
    .style(move |_: &Theme, status| {
        let bg = match (status, close) {
            (button::Status::Hovered, true) => Some(color!(0xc42b1c)),
            (button::Status::Pressed, true) => Some(color!(0xa9271a)),
            (button::Status::Hovered, false) => Some(style::HOVER),
            (button::Status::Pressed, false) => Some(style::SELECTED),
            _ => None,
        };
        button::Style {
            background: bg.map(Into::into),
            text_color: style::TEXT,
            border: Border::default(),
            shadow: Shadow::default(),
            snap: true,
        }
    })
    .on_press(msg);
    tip(b.boxed(), label)
}

/// An invisible strip along an edge (or a corner) that resizes the window when pressed.
fn grip<'a>(id: window::Id, d: window::Direction, width: Length, height: Length) -> El<'a> {
    use window::Direction as D;
    let cursor = match d {
        D::North | D::South => mouse::Interaction::ResizingVertically,
        D::East | D::West => mouse::Interaction::ResizingHorizontally,
        D::NorthWest | D::SouthEast => mouse::Interaction::ResizingDiagonallyDown,
        D::NorthEast | D::SouthWest => mouse::Interaction::ResizingDiagonallyUp,
    };
    // A windowed page reaching the window's edge would take the press otherwise (its browser
    // window covers the grip): the grip is cut out of it (`docs/windowed-browser.md`).
    meninx_web::grip_over_web(
        mouse_area(space().width(width).height(height))
            .interaction(cursor)
            .on_press(Message::Frame(id, FrameMsg::Resize(d))),
    )
    .into()
}
