//! In-app input injection for tests and scripted demos.
//!
//! Wrap the window content in [`Injector`] and push synthetic iced events with [`inject`].
//! The injector feeds them through the *real* widget tree (scrollable offsets, `stack` layering,
//! `opaque` overlays, focus), with the synthetic cursor position given in window coordinates.
//! Nothing touches the OS mouse or keyboard.

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Layout, Shell};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};
use std::collections::VecDeque;
use std::sync::Mutex;

struct Queue {
    events: VecDeque<(Event, Option<Point>)>,
    cursor: Option<Point>,
    waker: Option<iced::advanced::shell::Waker>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    events: VecDeque::new(),
    cursor: None,
    waker: None,
});

/// Queues `event` for the [`Injector`]. `cursor` (window logical coordinates) moves the synthetic
/// cursor before the event is delivered; `None` keeps the previous synthetic position.
pub fn inject(event: Event, cursor: Option<Point>) {
    let mut q = QUEUE.lock().unwrap();
    q.events.push_back((event, cursor));
    if let Some(w) = &q.waker {
        w.wake();
    }
}

/// Convenience: move + press + release the left button at `p` (window coordinates).
pub fn click(p: Point) {
    inject(
        Event::Mouse(mouse::Event::CursorMoved { position: p }),
        Some(p),
    );
    inject(
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Some(p),
    );
    inject(
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        Some(p),
    );
}

/// Number of injected events not yet delivered.
pub fn pending() -> usize {
    QUEUE.lock().unwrap().events.len()
}

/// Root wrapper that delivers injected events to its content.
pub struct Injector<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
}

impl<'a, Message, Theme, Renderer> Injector<'a, Message, Theme, Renderer> {
    pub fn new(content: impl Into<Element<'a, Message, Theme, Renderer>>) -> Self {
        Self {
            content: content.into(),
        }
    }
}

impl<Message, Theme, Renderer> widget::Meta for Injector<'_, Message, Theme, Renderer> {}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Injector<'_, Message, Theme, Renderer>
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
        let (layout, tree) = layout.iter(&tree.children).next().unwrap();
        self.content
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
        self.content
            .operate(tree, layout, viewport, renderer, operation);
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
        let (layout, tree) = layout.iter_mut(&mut tree.children).next().unwrap();
        self.content
            .update(tree, event, layout, cursor, renderer, shell, viewport);

        // Deliver at most one injected event per real event so the app processes the messages
        // (and re-lays out) between injected events; request another pass if more are queued.
        let next = {
            let mut q = QUEUE.lock().unwrap();
            if q.waker.is_none() {
                q.waker = Some(shell.waker().clone());
            }
            let next = q.events.pop_front();
            if let Some((_, Some(p))) = &next {
                q.cursor = Some(*p);
            }
            next.map(|(e, _)| (e, q.cursor, !q.events.is_empty()))
        };
        if let Some((event, cursor, more)) = next {
            let synthetic = cursor
                .map(mouse::Cursor::Available)
                .unwrap_or(mouse::Cursor::Unavailable);
            let mut local = iced::advanced::shell::Bus::new();
            let mut sub = shell.local(&mut local);
            self.content.update(
                tree, &event, layout, synthetic, renderer, &mut sub, viewport,
            );
            shell.merge(sub, std::convert::identity);
            shell.request_redraw();
            if more {
                shell.waker().wake();
            }
        }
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
        self.content
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        self.content
            .overlay(tree, layout, renderer, viewport, translation, window)
    }
}

impl<'a, Message, Theme, Renderer> From<Injector<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: renderer::Renderer + 'a,
{
    fn from(i: Injector<'a, Message, Theme, Renderer>) -> Self {
        Widget::<Message, Theme, Renderer>::_boxed(i)
    }
}

/// Windowed browsers (spike, `windowed.rs`): window `parent`'s client area as it is on screen,
/// the browser windows included (iced's `window::screenshot` has only iced's own pixels).
/// `(width, height, RGBA)`; `None` off Windows. A read-only screen copy: no input.
pub fn capture_window_on_screen(parent: isize) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(windows)]
    return crate::windowed_win::capture_client_on_screen(parent);
    #[cfg(not(windows))]
    {
        let _ = parent;
        None
    }
}

/// Composited UI (plan ②, `MENINX_BROWSER_COMPOSITE=1`): window `parent`'s client area as DWM
/// composes it (Windows.Graphics.Capture of that window: its browser windows and the
/// DirectComposition visual over them, also while other windows cover it, nothing of theirs).
/// `(width, height, RGBA)`. Blocks up to 3 s: call it off the UI thread. No input.
pub fn capture_composed(parent: isize) -> Result<(u32, u32, Vec<u8>), String> {
    #[cfg(windows)]
    return crate::testing_wgc::capture_client(parent);
    #[cfg(not(windows))]
    {
        let _ = parent;
        Err("only on Windows".into())
    }
}

/// Where the OS sends a click at (`x`, `y`) (client pixels of window `parent`) among its shown
/// windowed browsers: `true` when one takes it (the point is in its window and in its window
/// region), `false` when the app window gets it. Reads the windows' state, sends nothing.
pub fn page_takes_click(parent: isize, x: i32, y: i32) -> bool {
    #[cfg(windows)]
    return crate::view::windowed_views(parent)
        .iter()
        .filter_map(|v| v.windowed.as_ref().map(|w| w.hwnd.load(std::sync::atomic::Ordering::SeqCst)))
        .filter_map(|h| crate::testing_win::child_state(parent, h))
        .filter(|s| s.visible)
        .any(|s| {
            let (rx, ry, rw, rh) = s.rect;
            let inside = |(px, py, pw, ph): PxRect, x: i32, y: i32| x >= px && y >= py && x < px + pw as i32 && y < py + ph as i32;
            inside(s.rect, x, y)
                && s.shown.as_ref().is_none_or(|parts| parts.iter().any(|&p| inside(p, x - rx, y - ry)))
                && rw > 0
                && rh > 0
        });
    #[cfg(not(windows))]
    {
        let _ = (parent, x, y);
        false
    }
}

/// Test / diagnostics (Windows): `(active window, focus window)` of the calling thread's input
/// state as HWNDs (0: none); `None` elsewhere.
pub fn focus_state() -> Option<(isize, isize)> {
    #[cfg(windows)]
    return Some(crate::windowed_win::focus_state());
    #[cfg(not(windows))]
    None
}

/// Windowed browsers: posts a key press of virtual key `vk` to the page's own input window, as
/// if the OS delivered it there (the app-shortcut path of `KeyboardHandler::on_pre_key_event`).
/// A message to the app's own window, never OS input. `false` when there is no such window.
pub fn post_key_to_windowed_page(view: &crate::WebView, vk: u16) -> bool {
    #[cfg(windows)]
    if let Some(w) = &view.shared().windowed {
        return crate::windowed_win::post_key_to_page(w.hwnd.load(std::sync::atomic::Ordering::SeqCst), vk);
    }
    let _ = (view, vk);
    false
}

/// The browser window of a windowed view (0: none, not windowed or not created).
#[cfg(windows)]
fn windowed_hwnd(view: &crate::WebView) -> isize {
    view.shared().windowed.as_ref().map_or(0, |w| w.hwnd.load(std::sync::atomic::Ordering::SeqCst))
}

/// Windowed browsers (Windows): the keyboard focus is in the view's browser window (its page
/// has the keys). `false` elsewhere. Sends nothing.
pub fn windowed_page_has_focus(view: &crate::WebView) -> bool {
    #[cfg(windows)]
    return crate::windowed_win::focus_in(windowed_hwnd(view));
    #[cfg(not(windows))]
    {
        let _ = view;
        false
    }
}

/// Windowed browsers (Windows): posts a press of the mouse's back (`true`) or forward button
/// to the page's own input window, as if the OS delivered it there (a message to the app's own
/// window, never OS input). `false` when there is no such window.
pub fn post_xbutton_to_windowed_page(view: &crate::WebView, back: bool) -> bool {
    #[cfg(windows)]
    return crate::windowed_win::post_xbutton_to_page(windowed_hwnd(view), back);
    #[cfg(not(windows))]
    {
        let _ = (view, back);
        false
    }
}

/// Windowed browsers (Windows): posts Ctrl + one wheel notch (`delta` 120: zoom in, -120: out) at
/// the middle of the page to its own input window, as if the OS delivered it there (a message to
/// the app's own window, never OS input). `Err` when another window is over that point (the
/// message would not reach the page) or there is no page window.
pub fn post_ctrl_wheel_to_windowed_page(view: &crate::WebView, delta: i16) -> Result<(), String> {
    #[cfg(windows)]
    return crate::windowed_win::post_ctrl_wheel_to_page(windowed_hwnd(view), delta);
    #[cfg(not(windows))]
    {
        let _ = (view, delta);
        Err("windowed browsers are Windows only".into())
    }
}

/// Windowed browsers (Windows): the page's window is an OLE drop target (files and text dragged
/// from other programs can be dropped on it). Reads window properties only.
pub fn windowed_page_is_drop_target(view: &crate::WebView) -> bool {
    #[cfg(windows)]
    return crate::windowed_win::is_drop_target(windowed_hwnd(view));
    #[cfg(not(windows))]
    {
        let _ = view;
        false
    }
}

/// Windows: sends the app's own window `parent` the `WM_ACTIVATE` the OS sends when its
/// activation changes (`state`: 0 inactive, 1 active from the keyboard, 2 active by a click),
/// for the activation hook (`watch_activation`). The real activation does not change. Call on
/// the window's thread (iced's).
pub fn send_activate(parent: isize, state: u32) {
    #[cfg(windows)]
    crate::windowed_win::send_activate(parent, state);
    #[cfg(not(windows))]
    let _ = (parent, state);
}

/// Windowed browsers: the picture of `view`'s own browser window (`PrintWindow`, never the
/// screen), `(width, height, RGBA)`; `None` for an off-screen view, before its window exists,
/// while it is hidden, or off Windows.
pub fn capture_windowed_view(view: &crate::WebView) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(windows)]
    {
        let w = view.shared().windowed.as_ref()?;
        let h = w.hwnd.load(std::sync::atomic::Ordering::SeqCst);
        let parent = crate::windowed_win::parent_of(h);
        if h == 0 || !crate::testing_win::child_state(parent, h)?.visible {
            return None;
        }
        crate::testing_win::print_window(h).ok()
    }
    #[cfg(not(windows))]
    {
        let _ = view;
        None
    }
}

// ------------------------------------------------------------------ composite captures

/// A rectangle in physical pixels of a window's client area: `(x, y, width, height)`.
pub type PxRect = (i32, i32, u32, u32);

/// One windowed browser in a [`composite_windowed_pages`] result.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposedPage {
    /// The view whose browser window it is.
    pub view: crate::ViewId,
    /// The browser window's rectangle (parent client pixels) as the OS has it.
    pub rect: PxRect,
    /// The browser window is shown (hidden ones are left out of the composite).
    pub visible: bool,
    /// Pixels of the composite taken from the page (its window region and the client area
    /// clip it; the rest of `rect`, the holes, keeps iced's pixels).
    pub page_px: u64,
    /// Rectangles (window-relative pixels) the window region shows; `None`: the whole window.
    pub shown: Option<Vec<PxRect>>,
    /// Why the page's picture is missing (`None`: it was composited).
    pub error: Option<String>,
}

/// Windowed browsers: makes an iced screenshot of window `parent` (`width` x `height` RGBA,
/// physical pixels, iced's `window::screenshot` has no child windows) look like the window does
/// on screen without reading the screen: every shown browser window of `parent` is captured from
/// itself (`PrintWindow`) and copied in where the OS shows it (its real position and window
/// region; the region's holes, the app's UI drawn over the page, keep iced's pixels). Other
/// windows over the app and its position on screen do not change the result. Off Windows (no
/// windowed browsers) the image is left as it is.
pub fn composite_windowed_pages(parent: isize, width: u32, height: u32, rgba: &mut [u8]) -> Vec<ComposedPage> {
    #[cfg(windows)]
    {
        let mut out = Vec::new();
        if rgba.len() < width as usize * height as usize * 4 {
            return out;
        }
        for v in crate::view::windowed_views(parent) {
            let Some(w) = &v.windowed else { continue };
            let h = w.hwnd.load(std::sync::atomic::Ordering::SeqCst);
            let Some(st) = crate::testing_win::child_state(parent, h) else { continue };
            let mut page = ComposedPage { view: v.id, rect: st.rect, visible: st.visible, page_px: 0, shown: st.shown.clone(), error: None };
            if st.visible {
                match crate::testing_win::print_window(h) {
                    Ok((pw, ph, pic)) => {
                        let whole = [(0, 0, pw, ph)];
                        let parts: &[PxRect] = st.shown.as_deref().unwrap_or(&whole);
                        for &(rx, ry, rw, rh) in parts {
                            page.page_px += blit(rgba, width, height, &pic, pw, ph, st.rect.0, st.rect.1, (rx, ry, rw, rh));
                        }
                    }
                    Err(e) => page.error = Some(e),
                }
            }
            out.push(page);
        }
        out
    }
    #[cfg(not(windows))]
    {
        let _ = (parent, width, height, rgba);
        Vec::new()
    }
}

/// Copies `part` (window-relative) of the picture `pic` (`pw` x `ph` RGBA) of a window at
/// (`ox`, `oy`) into `dst` (`dw` x `dh` RGBA), clipped to both; returns the pixels copied.
#[allow(clippy::too_many_arguments)]
fn blit(dst: &mut [u8], dw: u32, dh: u32, pic: &[u8], pw: u32, ph: u32, ox: i32, oy: i32, part: PxRect) -> u64 {
    let (px, py, pwid, phgt) = part;
    // The part inside the picture.
    let x0 = px.max(0);
    let y0 = py.max(0);
    let x1 = (px + pwid as i32).min(pw as i32);
    let y1 = (py + phgt as i32).min(ph as i32);
    // ... and inside the destination.
    let x0 = x0.max(-ox);
    let y0 = y0.max(-oy);
    let x1 = x1.min(dw as i32 - ox);
    let y1 = y1.min(dh as i32 - oy);
    if x1 <= x0 || y1 <= y0 {
        return 0;
    }
    let n = (x1 - x0) as usize * 4;
    for y in y0..y1 {
        let s = (y as usize * pw as usize + x0 as usize) * 4;
        let d = ((y + oy) as usize * dw as usize + (x0 + ox) as usize) * 4;
        dst[d..d + n].copy_from_slice(&pic[s..s + n]);
    }
    (x1 - x0) as u64 * (y1 - y0) as u64
}

/// The rectangles (parent client pixels) of the shown windowed browsers of window `parent`, as
/// the OS has them.
pub fn windowed_page_rects(parent: isize) -> Vec<PxRect> {
    #[cfg(windows)]
    return crate::view::windowed_views(parent)
        .iter()
        .filter_map(|v| v.windowed.as_ref().map(|w| w.hwnd.load(std::sync::atomic::Ordering::SeqCst)))
        .filter_map(|h| crate::testing_win::child_state(parent, h))
        .filter(|s| s.visible)
        .map(|s| s.rect)
        .collect();
    #[cfg(not(windows))]
    {
        let _ = parent;
        Vec::new()
    }
}

/// A plain window of another "program" put over the app by a test ([`cover_window_for_test`]);
/// it closes when dropped.
pub struct TestOccluder {
    #[cfg(windows)]
    _inner: crate::testing_win::Occluder,
}

/// Test only: opens a plain top-level window filled with `rgb` over `rect` (pixels of window
/// `parent`'s client area), topmost and never activated, like another program's window over the
/// app: composite captures must not change, screen copies do. No input. `None` off Windows.
pub fn cover_window_for_test(parent: isize, rect: PxRect, rgb: [u8; 3]) -> Option<TestOccluder> {
    #[cfg(windows)]
    return crate::testing_win::open_occluder(parent, rect, rgb).map(|o| TestOccluder { _inner: o });
    #[cfg(not(windows))]
    {
        let _ = (parent, rect, rgb);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_clips_to_picture_and_destination() {
        // 4x3 destination of zeros; a 3x3 picture of 7s placed at (2, 1).
        let mut dst = vec![0u8; 4 * 3 * 4];
        let pic = vec![7u8; 3 * 3 * 4];
        let n = blit(&mut dst, 4, 3, &pic, 3, 3, 2, 1, (0, 0, 3, 3));
        // Only x 2..4, y 1..3 of the destination exist: 2 x 2 pixels.
        assert_eq!(n, 4);
        let at = |x: usize, y: usize| dst[(y * 4 + x) * 4];
        assert_eq!((at(1, 1), at(2, 1), at(3, 2), at(2, 0)), (0, 7, 7, 0));
        // A part (a hole elsewhere) limits what is copied; negative offsets clip on the left.
        let mut dst = vec![0u8; 4 * 3 * 4];
        let n = blit(&mut dst, 4, 3, &pic, 3, 3, -1, 0, (1, 1, 1, 2));
        assert_eq!(n, 2);
        assert_eq!(dst[(4) * 4], 7);
        assert_eq!(dst[(2 * 4) * 4], 7);
        assert_eq!(dst[0], 0);
    }
}
