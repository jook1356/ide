//! Windowed browsers (spike, Windows only): CEF draws a page into a native child window of the
//! app window instead of an off-screen texture ([`crate::ViewOptions::parent_window`]). Chromium
//! then does what it does in Chrome itself: drag and drop with the OS, `<select>` pop-ups, context
//! menus, file choosers, JavaScript dialogs, the IME.
//!
//! The price is airspace: the child window covers whatever iced draws over it. The app marks
//! that UI and this module cuts it out of the browser window:
//!
//! - [`WindowedHost`] wraps a window's whole content (the frame of one `draw` pass). Windowed
//!   views drawn in it are placed over their widget's rectangle in the render pass
//!   (`gpu.rs`); views of that window that were not drawn are hidden.
//! - [`over_web`] marks UI drawn above web views (menus, toasts, pop-overs): its rectangle is
//!   removed from the browser windows' region (`SetWindowRgn`), so the app's pixels show
//!   through and its clicks reach the app window.
//! - [`covering_web`] marks a layer that covers every web view (a dialog's dimmed backdrop): the
//!   views freeze, the window's picture is captured and shown as the widget's frame, and the
//!   window hides until the layer goes.
//!
//! Keys: a page with the keyboard focus gets every key from the OS, so the app's own
//! shortcuts ([`set_app_shortcuts`]) are taken in `KeyboardHandler::on_pre_key_event` and
//! posted to the app window (`windowed_win::forward_key`). A click on the app's UI moves the
//! focus back to the app window.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Shell, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector};
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering::*};

use crate::ViewId;
use crate::gpu::PhysRect;
use crate::view::ViewShared;

/// `MENINX_BROWSER_WINDOWED=1`: the app creates its browser tabs as windowed browsers (spike).
pub fn windowed_requested() -> bool {
    cfg!(windows) && std::env::var("MENINX_BROWSER_WINDOWED").is_ok_and(|v| !v.is_empty() && v != "0")
}

// ------------------------------------------------------------------ per view

/// The windowed part of a view (in `ViewShared`).
pub(crate) struct Windowed {
    /// The app window the browser window is a child of (HWND).
    pub parent: isize,
    /// CEF's browser window (HWND), 0 until the browser exists.
    pub hwnd: AtomicIsize,
    /// What was last applied to the window.
    pub applied: Mutex<Applied>,
    /// The browser window exists but was not placed yet: the widget asks for a frame.
    pub unplaced: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Applied {
    pub rect: Option<PhysRect>,
    /// The holes (window-relative px) of the region, `None`: no region.
    pub holes: Option<Vec<PhysRect>>,
    pub shown: Shown,
    /// A frozen snapshot is on the widget's texture.
    pub snapshot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Shown {
    #[default]
    Hidden,
    Visible,
    /// Shown with an empty region: hidden from the user, still painting (an agent captures or
    /// drives a page of a tab that is not shown).
    Ghost,
}

impl Windowed {
    pub fn new(parent: isize) -> Self {
        Self {
            parent,
            hwnd: AtomicIsize::new(0),
            applied: Mutex::new(Applied::default()),
            unplaced: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn hwnd(&self) -> isize {
        self.hwnd.load(SeqCst)
    }

    /// Hides the window (or keeps it painting unseen while `awake`).
    pub fn hide(&self, awake: bool) {
        if self.hwnd() == 0 {
            return;
        }
        let mut a = self.applied.lock().unwrap();
        let want = if awake { Shown::Ghost } else { Shown::Hidden };
        if a.shown == want {
            return;
        }
        #[cfg(windows)]
        {
            let h = self.hwnd();
            if awake {
                let (w, ht) = a.rect.map(|r| (r.width, r.height)).unwrap_or((1, 1));
                crate::windowed_win::set_region(h, w, ht, Some(&[]), true);
                crate::windowed_win::show(h, true);
            } else {
                crate::windowed_win::show(h, false);
            }
        }
        a.holes = if awake { Some(Vec::new()) } else { a.holes.take() };
        a.shown = want;
    }

    /// Places the window over `rect` (parent client px) minus `holes` (window-relative px) and
    /// shows it.
    pub fn show_at(&self, rect: PhysRect, holes: Vec<PhysRect>) {
        // Not created yet: placed by the frame its creation asks for (`unplaced`).
        if self.hwnd() == 0 {
            return;
        }
        self.unplaced.store(false, SeqCst);
        let mut a = self.applied.lock().unwrap();
        let holes = (!holes.is_empty()).then_some(holes);
        let was_shown = a.shown;
        #[cfg(windows)]
        {
            let h = self.hwnd();
            // The region first: a menu over the page must not flash under the window.
            if a.holes != holes || was_shown == Shown::Ghost || a.rect.map(|r| (r.width, r.height)) != Some((rect.width, rect.height)) {
                crate::windowed_win::set_region(h, rect.width, rect.height, holes.as_deref(), false);
            }
            if a.rect != Some(rect) || was_shown != Shown::Visible {
                crate::windowed_win::place(h, rect, was_shown != Shown::Visible);
            }
        }
        a.rect = Some(rect);
        a.holes = holes;
        a.shown = Shown::Visible;
        a.snapshot = false;
    }

    /// Captures the window's picture as the view's frame (before it hides for a freeze).
    pub fn snapshot(&self, sh: &ViewShared) {
        let mut a = self.applied.lock().unwrap();
        if a.snapshot {
            return;
        }
        a.snapshot = true;
        let Some(rect) = a.rect else { return };
        if a.shown != Shown::Visible {
            return;
        }
        drop(a);
        #[cfg(windows)]
        if let Some(bgra) = crate::windowed_win::capture(self.hwnd(), rect.width, rect.height) {
            let seq = sh.frame_seq.load(Acquire) + 1;
            *sh.cpu_frame.lock().unwrap() = Some((
                crate::view::CpuFrame { bgra, width: rect.width, height: rect.height },
                seq,
            ));
            sh.frame_seq.fetch_add(1, Release);
        }
        #[cfg(not(windows))]
        let _ = sh;
    }
}

// ------------------------------------------------------------------ per window frame

/// What one window's current `draw` pass put on screen.
#[derive(Default)]
struct HostFrame {
    parent: isize,
    drawn: Vec<ViewId>,
    /// Rectangles of [`over_web`] content (window logical coordinates).
    holes: Vec<Rectangle>,
    covered: bool,
}

static FRAMES: Mutex<Vec<HostFrame>> = Mutex::new(Vec::new());
/// The window whose `draw` pass runs (0: none known).
static CURRENT: AtomicIsize = AtomicIsize::new(0);

fn with_current(f: impl FnOnce(&mut HostFrame)) {
    let parent = CURRENT.load(SeqCst);
    if parent == 0 {
        return;
    }
    let mut frames = FRAMES.lock().unwrap();
    if let Some(fr) = frames.iter_mut().find(|f| f.parent == parent) {
        f(fr);
    }
}

fn begin_frame(parent: isize) {
    CURRENT.store(parent, SeqCst);
    let mut frames = FRAMES.lock().unwrap();
    match frames.iter_mut().find(|f| f.parent == parent) {
        Some(f) => *f = HostFrame { parent, ..Default::default() },
        None => frames.push(HostFrame { parent, ..Default::default() }),
    }
}

/// After the content of window `parent` was drawn: its windowed views that were not drawn hide.
fn end_content(parent: isize) {
    let drawn = FRAMES
        .lock()
        .unwrap()
        .iter()
        .find(|f| f.parent == parent)
        .map(|f| f.drawn.clone())
        .unwrap_or_default();
    for v in crate::view::windowed_views(parent) {
        if !drawn.contains(&v.id) {
            let awake = v.cdp.awake.load(SeqCst) > 0;
            if let Some(w) = &v.windowed {
                w.hide(awake);
            }
        }
    }
}

/// The web widget of a windowed view draws (in the current window's pass).
pub(crate) fn mark_drawn(sh: &ViewShared) {
    with_current(|f| f.drawn.push(sh.id));
}

/// For the render pass of a windowed view: the holes over it (window-relative px) and whether
/// a covering layer is up.
pub(crate) fn frame_of(parent: isize, rect: PhysRect, scale: f32) -> (Vec<PhysRect>, bool) {
    let frames = FRAMES.lock().unwrap();
    let Some(f) = frames.iter().find(|f| f.parent == parent) else {
        return (Vec::new(), false);
    };
    let holes = f
        .holes
        .iter()
        .filter_map(|h| {
            let p = PhysRect::of(h, scale);
            let x0 = p.x.max(rect.x);
            let y0 = p.y.max(rect.y);
            let x1 = (p.x + p.width as i32).min(rect.x + rect.width as i32);
            let y1 = (p.y + p.height as i32).min(rect.y + rect.height as i32);
            (x1 > x0 && y1 > y0).then(|| PhysRect {
                x: x0 - rect.x,
                y: y0 - rect.y,
                width: (x1 - x0) as u32,
                height: (y1 - y0) as u32,
            })
        })
        .collect();
    (holes, f.covered)
}

// ------------------------------------------------------------------ app shortcuts

/// A key the app handles itself, also while a windowed page has the keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppShortcut {
    /// Windows virtual-key code (`'P' as u16`, `0x7B` = F12).
    pub vk: u16,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

static SHORTCUTS: Mutex<Vec<AppShortcut>> = Mutex::new(Vec::new());

/// The app's own shortcuts: pressed in a windowed page they go to the app window.
pub fn set_app_shortcuts(list: Vec<AppShortcut>) {
    *SHORTCUTS.lock().unwrap() = list;
}

/// `true` when the key (VK + CEF event flags) is one of the app's shortcuts.
pub(crate) fn is_app_shortcut(vk: i32, flags: u32) -> bool {
    const SHIFT: u32 = 1 << 1;
    const CONTROL: u32 = 1 << 2;
    const ALT: u32 = 1 << 3;
    SHORTCUTS.lock().unwrap().iter().any(|s| {
        s.vk as i32 == vk
            && s.ctrl == (flags & CONTROL != 0)
            && s.shift == (flags & SHIFT != 0)
            && s.alt == (flags & ALT != 0)
    })
}

// ------------------------------------------------------------------ widgets

#[derive(Clone, Copy)]
enum Kind {
    Host(isize),
    Over,
    Cover,
}

/// See the module docs: [`WindowedHost::new`], [`over_web`], [`covering_web`].
pub struct WindowedHost<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    kind: Kind,
}

impl<'a, Message, Theme, Renderer> WindowedHost<'a, Message, Theme, Renderer> {
    /// Wraps the whole content of the window `parent` (HWND) its windowed views are children of.
    pub fn new(parent: isize, content: impl Into<Element<'a, Message, Theme, Renderer>>) -> Self {
        Self { content: content.into(), kind: Kind::Host(parent) }
    }
}

/// Marks `content` as drawn over web views: windowed browsers leave its rectangle to the app.
pub fn over_web<'a, Message>(
    content: impl Widget<Message, iced::Theme, iced::Renderer> + 'a,
) -> WindowedHost<'a, Message, iced::Theme, iced::Renderer> {
    WindowedHost { content: content._boxed(), kind: Kind::Over }
}

/// Marks `content` as covering every web view of the window (a dialog's backdrop): windowed
/// browsers freeze into a snapshot under it.
pub fn covering_web<'a, Message>(
    content: impl Widget<Message, iced::Theme, iced::Renderer> + 'a,
) -> WindowedHost<'a, Message, iced::Theme, iced::Renderer> {
    WindowedHost { content: content._boxed(), kind: Kind::Cover }
}

impl<Message, Theme, Renderer> widget::Meta for WindowedHost<'_, Message, Theme, Renderer> {}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for WindowedHost<'_, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer,
{
    fn tag(&self) -> tree::Tag {
        self.content.tag()
    }

    fn state(&self) -> tree::State {
        self.content.state()
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        self.content.layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        match self.kind {
            Kind::Host(parent) => begin_frame(parent),
            Kind::Over => with_current(|f| f.holes.push(layout.bounds())),
            Kind::Cover => with_current(|f| f.covered = true),
        }
        let (child, t) = layout.iter(&tree.children).next().unwrap();
        self.content.draw(t, renderer, theme, style, child, cursor, viewport);
        if let Kind::Host(parent) = self.kind {
            end_content(parent);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let (layout, tree) = layout.iter_mut(&mut tree.children).next().unwrap();
        self.content.operate(tree, layout, viewport, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // A press the app window got is a click on the app's UI (the browser windows take their
        // own): the keyboard focus comes back from a page.
        #[cfg(windows)]
        if let (Kind::Host(parent), Event::Mouse(mouse::Event::ButtonPressed(_))) = (self.kind, event) {
            crate::windowed_win::reclaim_focus(parent);
        }
        let (layout, tree) = layout.iter_mut(&mut tree.children).next().unwrap();
        self.content.update(tree, event, layout, cursor, renderer, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let (layout, tree) = layout.iter(&tree.children).next().unwrap();
        self.content.mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, Theme, Renderer>> {
        let (layout, tree) = layout.iter_mut(&mut tree.children).next().unwrap();
        self.content.overlay(tree, layout, renderer, viewport, translation, window)
    }
}

impl<'a, Message, Theme, Renderer> From<WindowedHost<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: renderer::Renderer + 'a,
{
    fn from(w: WindowedHost<'a, Message, Theme, Renderer>) -> Self {
        Widget::<Message, Theme, Renderer>::_boxed(w)
    }
}
