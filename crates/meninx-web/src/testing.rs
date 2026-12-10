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

/// Composited UI (plan ②, the default with windowed browsers): window `parent`'s client area as DWM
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
/// region, and the window is enabled: the OS's hit test skips a disabled child window, plan ②'s
/// dialogs), `false` when the app window gets it. Reads the windows' state, sends nothing.
pub fn page_takes_click(parent: isize, x: i32, y: i32) -> bool {
    #[cfg(windows)]
    return crate::view::windowed_views(parent)
        .iter()
        .filter_map(|v| v.windowed.as_ref().map(|w| w.hwnd.load(std::sync::atomic::Ordering::SeqCst)))
        .filter(|&h| crate::windowed_win::enabled(h))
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
/// region; the region's holes, the app's UI drawn over the page, keep iced's pixels). With the
/// composited UI (plan ②, `composite.rs`) iced's pixels are blended over the page instead, as
/// DWM does with iced's visual on top. The page's picture (`PrintWindow`) already is DWM's
/// composition, iced's visual over it included, so where the region shows the page it is taken
/// as it is; under a hole iced's pixels are blended over the window's own surface, taken as
/// black (what a translucent pixel there would show). Other windows over the app and its
/// position on screen do not change the result. Off Windows (no windowed browsers) the image is
/// left as it is.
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
                        if crate::composite::composite() {
                            page.page_px += blend_under(rgba, width, height, &pic, pw, ph, st.rect.0, st.rect.1, parts);
                        } else {
                            for &(rx, ry, rw, rh) in parts {
                                page.page_px += blit(rgba, width, height, &pic, pw, ph, st.rect.0, st.rect.1, (rx, ry, rw, rh));
                            }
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

/// sRGB byte -> linear.
fn srgb_to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Linear -> sRGB byte.
fn linear_to_srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0).round() as u8
}

/// One pixel of iced's screenshot `ui` (RGBA) of a composited window over the pixel `under`
/// (RGB) of what lies beneath iced's visual, as DWM blends them. iced's screenshot pass blends
/// its premultiplied frame once more by alpha (`iced_wgpu::color::convert`: colour × alpha, in
/// linear light), so the premultiplied colour is the screenshot's over its alpha; DWM adds the
/// stored (sRGB) premultiplied colour to what is under it times `1 - alpha`.
pub(crate) fn blend_px(ui: [u8; 4], under: [u8; 3]) -> [u8; 4] {
    let a = ui[3] as f32 / 255.0;
    if ui[3] == 255 {
        return [ui[0], ui[1], ui[2], 255];
    }
    let mut out = [0u8; 4];
    for k in 0..3 {
        let premul = if a > 0.0 { linear_to_srgb(srgb_to_linear(ui[k]) / a) as f32 } else { 0.0 };
        out[k] = (premul + under[k] as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
    }
    out[3] = 255;
    out
}

/// [`composite_windowed_pages`] with the composited UI: the window's picture `pic` (`pw` x `ph`
/// RGBA) at (`ox`, `oy`) in `dst` where its region (`parts`, window-relative) shows it (already composed with
/// iced's visual), iced's pixels over black elsewhere. Returns the page pixels under translucent UI.
#[allow(clippy::too_many_arguments)]
fn blend_under(dst: &mut [u8], dw: u32, dh: u32, pic: &[u8], pw: u32, ph: u32, ox: i32, oy: i32, parts: &[PxRect]) -> u64 {
    let mut n = 0;
    for y in 0..ph as i32 {
        let dy = y + oy;
        if dy < 0 || dy >= dh as i32 {
            continue;
        }
        for x in 0..pw as i32 {
            let dx = x + ox;
            if dx < 0 || dx >= dw as i32 {
                continue;
            }
            let shown = parts.iter().any(|&(rx, ry, rw, rh)| x >= rx && y >= ry && x < rx + rw as i32 && y < ry + rh as i32);
            let s = (y as usize * pw as usize + x as usize) * 4;
            let d = (dy as usize * dw as usize + dx as usize) * 4;
            let ui = [dst[d], dst[d + 1], dst[d + 2], dst[d + 3]];
            if shown {
                // `PrintWindow(PW_RENDERFULLCONTENT)` gives the window as DWM composes it, iced's
                // topmost visual over it included: the picture already is the result.
                if ui[3] < 255 {
                    n += 1;
                }
                dst[d..d + 4].copy_from_slice(&[pic[s], pic[s + 1], pic[s + 2], 255]);
            } else {
                dst[d..d + 4].copy_from_slice(&blend_px(ui, [0, 0, 0]));
            }
        }
    }
    n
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

// ------------------------------------------------------------------ diagnostics

/// Counters of the windowed browsers' work since start (`windowed.rs`, `windowed_win.rs`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowedCounters {
    /// Draw passes of a window host (`WindowedHost`, one per window per iced draw).
    pub host_frames: u64,
    /// Placement tasks posted to CEF's UI thread.
    pub posted: u64,
    /// `SetWindowPos`, `SetWindowRgn`, `ShowWindow` on browser windows.
    pub place: u64,
    pub region: u64,
    pub show: u64,
    /// Draws of web view widgets (windowed or not): iced draw passes with a page in them.
    pub widget_draws: u64,
    /// Shows of browser windows the app wanted hidden, turned into nothing
    /// (`windowed_win::expect_browser_window`).
    pub held_shows: u64,
}

pub fn windowed_counters() -> WindowedCounters {
    use std::sync::atomic::Ordering::Relaxed;
    #[cfg(windows)]
    let [place, region, show] = [0, 1, 2].map(|i| crate::windowed_win::CALLS[i].load(Relaxed));
    #[cfg(not(windows))]
    let [place, region, show] = [0u64; 3];
    #[cfg(windows)]
    let held_shows = crate::windowed_win::HELD_SHOWS.load(Relaxed);
    #[cfg(not(windows))]
    let held_shows = 0;
    WindowedCounters {
        host_frames: crate::windowed::HOST_FRAMES.load(Relaxed),
        posted: crate::windowed::POSTED.load(Relaxed),
        place,
        region,
        show,
        held_shows,
        widget_draws: crate::windowed::WIDGET_DRAWS.load(Relaxed),
    }
}

/// Tests: while `on`, iced redraws the window of `view` about every 16 ms (a wake from a helper
/// thread; a windowed widget asks for a redraw at every wake while this is set; an off-screen
/// one at every new frame anyway): the app drawing every frame beside a page.
pub fn force_redraws(view: &crate::WebView, on: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    crate::windowed::FORCE_REDRAWS.store(on, SeqCst);
    if on {
        let sh = view.shared().clone();
        std::thread::spawn(move || {
            while crate::windowed::FORCE_REDRAWS.load(SeqCst) {
                sh.wake();
                std::thread::sleep(std::time::Duration::from_millis(16));
            }
        });
    }
}

/// Tests: keep the CDP events of every page whose method starts with `prefix` (e.g.
/// `"Tracing."`) from now on; `None` stops and drops them. Read with [`take_cdp_events`].
pub fn collect_cdp_events(prefix: Option<&str>) {
    *crate::devtools::EVENTS.lock().unwrap() = prefix.map(|p| (p.to_string(), Vec::new()));
}

/// The CDP events kept so far (`(method, params JSON)`), emptied.
pub fn take_cdp_events() -> Vec<(String, String)> {
    crate::devtools::EVENTS.lock().unwrap().as_mut().map(|(_, e)| std::mem::take(e)).unwrap_or_default()
}

// ------------------------------------------------------------------ creation flashes

/// Windowed browsers (Windows): starts (`true`) or stops recording every state change of the
/// browser windows (shown, position, region; read by a hook on CEF's UI thread right after each
/// message that changes them, and at each placement the app asks for). The windows that exist
/// when it starts count as placed where they are. No input; posted to CEF's UI thread.
pub fn record_windowed_states(on: bool) {
    #[cfg(windows)]
    crate::devtools::on_ui(move || {
        crate::testing_win::record_states(on);
        if on {
            for v in crate::view::windowed_views_any() {
                let Some(w) = &v.windowed else { continue };
                let h = w.hwnd.load(std::sync::atomic::Ordering::SeqCst);
                let parent = crate::windowed_win::parent_of(h);
                if let Some(st) = crate::testing_win::child_state(parent, h)
                    && st.visible
                {
                    crate::testing_win::record_placed(h, st.rect);
                }
            }
        }
    });
    #[cfg(not(windows))]
    let _ = on;
}

/// What [`windowed_flash_report`] found in the recorded states.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlashReport {
    /// States recorded, browser windows seen.
    pub records: usize,
    pub windows: usize,
    /// Placements the app asked for.
    pub placements: usize,
    /// Shown on screen (visible, a non-empty region, inside the parent's client area) at
    /// (0, 0) where the app had not placed it: the creation flash.
    pub at_origin: Vec<String>,
    /// Shown on screen anywhere the app had not placed it (includes `at_origin`).
    pub misplaced: Vec<String>,
}

/// Windowed browsers: checks the states recorded since [`record_windowed_states`]`(true)`: a
/// browser window may be seen on screen only where the app placed it last (in its current
/// parent). Empty off Windows.
pub fn windowed_flash_report() -> FlashReport {
    #[cfg(windows)]
    return flash_report(
        &crate::testing_win::recorded_states()
            .into_iter()
            .map(|r| FlashRec { at_ms: r.at.as_secs_f64() * 1000.0, hwnd: r.hwnd, parent: r.parent, message: r.message, placed: r.placed, visible: r.visible, rect: r.rect, client: r.client, region: r.region })
            .collect::<Vec<_>>(),
    );
    #[cfg(not(windows))]
    FlashReport::default()
}

/// Every recorded state of window `hwnd` (diagnostics), one line each.
pub fn windowed_state_log(hwnd: isize) -> Vec<String> {
    #[cfg(windows)]
    return crate::testing_win::recorded_states()
        .into_iter()
        .filter(|r| r.hwnd == hwnd)
        .map(|r| format!("{:.1} ms msg {:#x} placed {:?} visible {} rect {:?} region {:?}", r.at.as_secs_f64() * 1000.0, r.message, r.placed, r.visible, r.rect, r.region))
        .collect();
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        Vec::new()
    }
}

/// The windows [`windowed_flash_report`] found misplaced, first one first.
pub fn flashed_windows(r: &FlashReport) -> Vec<isize> {
    let mut out: Vec<isize> = Vec::new();
    for l in &r.misplaced {
        if let Some(h) = l.split("window 0x").nth(1).and_then(|t| t.split(' ').next()).and_then(|t| isize::from_str_radix(t, 16).ok())
            && !out.contains(&h)
        {
            out.push(h);
        }
    }
    out
}

/// One recorded state (`testing_win::WinRec`, without the OS types).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
struct FlashRec {
    at_ms: f64,
    hwnd: isize,
    parent: isize,
    message: u32,
    placed: Option<PxRect>,
    visible: bool,
    rect: PxRect,
    client: (u32, u32),
    region: Option<PxRect>,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn flash_report(recs: &[FlashRec]) -> FlashReport {
    use std::collections::HashMap;
    let mut out = FlashReport { records: recs.len(), ..Default::default() };
    // Per window: (its parent, the rectangle the app placed it at in that parent).
    let mut placed: HashMap<isize, (isize, PxRect)> = HashMap::new();
    for r in recs {
        if let Some(p) = r.placed {
            out.placements += 1;
            placed.insert(r.hwnd, (r.parent, p));
            continue;
        }
        placed.entry(r.hwnd).or_insert((0, (i32::MIN, i32::MIN, 0, 0)));
        // What of the window the OS shows: its region's box (or the whole window), inside the
        // parent's client area.
        let (x, y, w, h) = r.rect;
        let (bx, by, bw, bh) = r.region.map(|(rx, ry, rw, rh)| (x + rx, y + ry, rw, rh)).unwrap_or((x, y, w, h));
        let on_client = bw > 0
            && bh > 0
            && bx < r.client.0 as i32
            && by < r.client.1 as i32
            && bx + bw as i32 > 0
            && by + bh as i32 > 0;
        if !r.visible || !on_client {
            continue;
        }
        if placed.get(&r.hwnd) == Some(&(r.parent, r.rect)) {
            continue;
        }
        let line = format!(
            "{:.1} ms: window {:#x} (parent {:#x}) shown at {:?} region {:?} after message {:#x}, placed {:?}",
            r.at_ms, r.hwnd, r.parent, r.rect, r.region, r.message, placed.get(&r.hwnd).filter(|p| p.0 != 0).map(|p| p.1)
        );
        if x == 0 && y == 0 {
            out.at_origin.push(line.clone());
        }
        out.misplaced.push(line);
    }
    out.windows = placed.len();
    out
}

/// Windowed browsers (Windows): on CEF's UI thread, sets a composition in the IME context of the
/// window that has the keyboard focus (a page's): each of `steps` is the whole composition after
/// one key ("ㅎ", "하", "한"), then it is completed (the Korean IME commits it then). `done` gets
/// the IME state and what each call did (`Err`: no focus, no IME context, or not Windows). Never
/// OS input.
pub fn ime_probe(steps: Vec<String>, done: impl FnOnce(Result<String, String>) + Send + 'static) {
    #[cfg(windows)]
    crate::devtools::on_ui(move || done(crate::ime_win::probe(&steps)));
    #[cfg(not(windows))]
    {
        let _ = steps;
        done(Err("windowed browsers are Windows only".into()));
    }
}

/// Tests: the DPI Windows gives window `hwnd` (its monitor's; 0 off Windows or for no window).
pub fn window_dpi(hwnd: isize) -> u32 {
    #[cfg(windows)]
    // SAFETY: GetDpiForWindow only reads; it returns 0 for an invalid window.
    return unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd as _) };
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composited_pixels_blend_like_dwm() {
        // Transparent: the page; opaque: iced.
        assert_eq!(blend_px([0, 0, 0, 0], [200, 100, 50]), [200, 100, 50, 255]);
        assert_eq!(blend_px([30, 40, 50, 255], [200, 100, 50]), [30, 40, 50, 255]);
        // A half-transparent black shadow halves the page.
        assert_eq!(blend_px([0, 0, 0, 128], [200, 100, 50]), [100, 50, 25, 255]);
        // A dimmed page (alpha 1 - 0.45 of black) keeps 45 %.
        let d = blend_px([0, 0, 0, 140], [200, 200, 200]);
        assert!((88..=92).contains(&d[0]), "{d:?}");
        // A translucent white (premultiplied, then × alpha by iced's screenshot) over black.
        let a = 0.5f32;
        let shot = linear_to_srgb(srgb_to_linear(linear_to_srgb(a)) * a);
        let w = blend_px([shot, shot, shot, 128], [0, 0, 0]);
        assert!(w[0].abs_diff(linear_to_srgb(a)) <= 2, "{w:?}");
    }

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

    fn rec(hwnd: isize, placed: Option<PxRect>, visible: bool, rect: PxRect, region: Option<PxRect>) -> FlashRec {
        FlashRec { at_ms: 0.0, hwnd, parent: 1, message: 0x47, placed, visible, rect, client: (1000, 800), region }
    }

    #[test]
    fn flash_report_finds_windows_shown_before_placement() {
        let page = (200, 100, 600, 500);
        // Created hidden at (0, 0), shown there by CEF, hidden, then placed: one flash.
        let flash = [
            rec(5, None, false, (0, 0, 600, 500), None),
            rec(5, None, true, (0, 0, 600, 500), None),
            rec(5, None, false, (0, 0, 600, 500), None),
            rec(5, Some(page), false, (0, 0, 600, 500), None),
            rec(5, None, true, page, None),
        ];
        let r = flash_report(&flash);
        assert_eq!((r.at_origin.len(), r.misplaced.len(), r.placements, r.windows), (1, 1, 1, 1));
        // Shown outside the client area, or with an empty region, or only where placed: none.
        let fine = [
            rec(6, None, true, (-600, -500, 600, 500), None),
            rec(6, None, true, (0, 0, 600, 500), Some((0, 0, 0, 0))),
            rec(6, Some(page), true, (-600, -500, 600, 500), None),
            rec(6, None, true, page, None),
            rec(6, None, true, page, Some((10, 10, 100, 100))),
        ];
        let r = flash_report(&fine);
        assert!(r.misplaced.is_empty(), "{:?}", r.misplaced);
        // Somewhere else on the client area: misplaced, not at the origin.
        let r = flash_report(&[rec(7, None, true, (30, 40, 600, 500), None)]);
        assert_eq!((r.at_origin.len(), r.misplaced.len()), (0, 1));
    }
}
