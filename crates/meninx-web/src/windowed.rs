//! Windowed browsers (spike, Windows only): CEF draws a page into a native child window of the
//! app window instead of an off-screen texture ([`crate::ViewOptions::parent_window`]). Chromium
//! then does what it does in Chrome itself: drag and drop with the OS, `<select>` pop-ups, context
//! menus, file choosers, JavaScript dialogs, the IME.
//!
//! The price is airspace: the child window covers whatever iced draws over it. That UI is cut
//! out of the browser window (holes, `SetWindowRgn`): iced's pixels show through and the OS
//! sends their clicks to the app window. The holes are found where the UI is put together, so
//! a single menu or tooltip cannot forget them:
//!
//! - [`WindowedHost`] wraps a window's whole content (the frame of one `draw` pass), one host
//!   per window (the app window, the detail window). Windowed views drawn in it are placed over
//!   their widget's rectangle in the render pass (`gpu.rs`); views of that window that were not
//!   drawn are hidden. A view drawn in another host's window moves there: its browser window
//!   becomes a child of that window (`SetParent` on CEF's UI thread). Before a window with
//!   pages closes, [`release_windowed_pages`] moves them out (else the OS destroys them with
//!   it).
//! - **Every iced overlay** (pop-overs, tooltips, `pick_list` menus, nested overlays) passes
//!   through the host's `overlay`: the host wraps it and its rectangle becomes a hole when it
//!   draws (found with an [`Operation`] over the overlay's widgets, [`overlay_bounds`]).
//! - [`web_layer`] marks a layer stacked over the whole window (menus placed at a point,
//!   toasts, the notification centre, a drag ghost): the visible parts of its layout are
//!   holes ([`layer_holes`]), not its transparent backdrop.
//! - [`set_overlay_shadow`]: every hole grows by the shadow of the app's floating cards, so
//!   the shadow is not cut off at the card's edge.
//! - [`covering_web`] marks a layer that covers every web view (a dialog's dimmed backdrop): the
//!   views freeze, the window's picture is captured and shown as the widget's frame, and the
//!   window hides until the layer goes.
//! - [`over_web`] marks one widget explicitly (UI over a page that is neither an overlay nor
//!   in a [`web_layer`]).
//!
//! Tests: [`set_probe_color`] paints windowed views' widgets in a colour of their own, so in
//! iced's screenshot every other pixel over a page is the app's UI; [`check_probe`] finds the
//! ones outside the holes applied to the browser window ([`applied_holes`]).
//!
//! Keys: a page with the keyboard focus gets every key from the OS, so the app's own
//! shortcuts ([`set_app_shortcuts`]) are taken in `KeyboardHandler::on_pre_key_event` and
//! posted to the window the page is in (the app or the detail window, `windowed_win::forward_key`).
//! A click on the app's UI moves the focus back to that window.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Shell, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::*};
use std::sync::{Mutex, Weak};

use crate::ViewId;
use crate::gpu::PhysRect;
use crate::view::ViewShared;

/// This run's browser mode (`true`: windowed), fixed once at start ([`set_windowed`]).
static WINDOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// `MENINX_BROWSER_WINDOWED`: `Some(true)` for a value other than `0`, `Some(false)` for `0`,
/// `None` when unset or blank (the app's setting decides). The test scripts set it.
pub fn windowed_env() -> Option<bool> {
    parse_windowed_env(std::env::var("MENINX_BROWSER_WINDOWED").ok().as_deref())
}

fn parse_windowed_env(v: Option<&str>) -> Option<bool> {
    match v.map(str::trim) {
        None | Some("") => None,
        Some("0") => Some(false),
        Some(_) => Some(true),
    }
}

/// Fix this run's browser mode: the app's setting `setting` (Settings -> 이 PC -> 브라우저
/// 방식), unless `MENINX_BROWSER_WINDOWED` says otherwise; never windowed off Windows. Call
/// once at start, before [`crate::initialize`] (CEF's command line depends on it); the mode
/// never changes during a run: windowed browsers and off-screen ones are not mixed
/// (`docs/windowed-browser.md`, "Browser mode setting"). Returns the mode in effect.
pub fn set_windowed(setting: bool) -> bool {
    *WINDOWED.get_or_init(|| resolve_windowed(cfg!(windows), windowed_env(), setting))
}

fn resolve_windowed(supported: bool, env: Option<bool>, setting: bool) -> bool {
    supported && env.unwrap_or(setting)
}

/// The app creates its browser tabs (and their DevTools) as windowed browsers this run (see
/// [`set_windowed`]; without that call `MENINX_BROWSER_WINDOWED` alone decides).
pub fn windowed_requested() -> bool {
    *WINDOWED.get_or_init(|| resolve_windowed(cfg!(windows), windowed_env(), false))
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    #[test]
    fn env_overrides_the_setting() {
        assert_eq!(parse_windowed_env(None), None);
        assert_eq!(parse_windowed_env(Some("")), None);
        assert_eq!(parse_windowed_env(Some(" ")), None);
        assert_eq!(parse_windowed_env(Some("0")), Some(false));
        assert_eq!(parse_windowed_env(Some("1")), Some(true));
        assert_eq!(parse_windowed_env(Some("yes")), Some(true));
        // The setting decides without the variable; the variable wins either way.
        assert!(resolve_windowed(true, None, true));
        assert!(!resolve_windowed(true, None, false));
        assert!(!resolve_windowed(true, Some(false), true));
        assert!(resolve_windowed(true, Some(true), false));
        // Never windowed where it is not supported.
        assert!(!resolve_windowed(false, Some(true), true));
    }
}

// ------------------------------------------------------------------ per view

/// The windowed part of a view (in `ViewShared`).
///
/// Threads (`docs/windowed-browser.md`, Threads): the browser window belongs to CEF's UI
/// thread. The app side ([`Windowed::show_at`], [`Windowed::hide`], [`Windowed::freeze`]: the
/// render pass, `WebView::set_hidden`, an agent's `awake`) only records the state it wants and
/// posts one task to CEF's UI thread; that task applies the newest state there (`apply`). No
/// app thread waits for CEF's thread, and a newer state replaces an older one not yet applied,
/// so an old region can never land after a new one.
pub(crate) struct Windowed {
    /// App side: the window (HWND) whose host last drew the view: its browser window is, or is
    /// about to be, a child of it.
    parent: AtomicIsize,
    /// App side: the host window of the current draw pass (0: drawn outside any usable host,
    /// e.g. a window that is closing: the browser window hides). Set by `mark_drawn`, read by
    /// the render pass right after.
    drawn_in: AtomicIsize,
    /// The window the browser window is a child of now (`SetParent` done on CEF's UI thread).
    /// Read by the key forwarding (CEF's UI thread) and by tests.
    os_parent: AtomicIsize,
    /// CEF's browser window (HWND), 0 until the browser exists.
    pub hwnd: AtomicIsize,
    /// The browser window exists but was not placed yet: the widget asks for a frame.
    pub unplaced: AtomicBool,
    /// A freeze step waits for one more frame of the widget (`freeze`).
    want_frame: AtomicBool,
    /// App side: the state last asked for, so a frame that changes nothing posts nothing.
    asked: Mutex<Option<Target>>,
    /// The newest state not yet applied; taken by the task on CEF's UI thread.
    pending: Mutex<Option<Target>>,
    /// A task for `pending` is posted and has not started yet.
    posted: AtomicBool,
    /// CEF's UI thread only: what is on the window.
    applied: Mutex<Applied>,
    /// Progress of the current freeze (render pass + capture task).
    freeze: Mutex<Freeze>,
    /// Tests: UI over the page that takes no clicks in the last frame (window-relative px; the
    /// composited UI gives it no hole: tooltips, the drag ghost).
    passive: Mutex<Vec<PhysRect>>,
    /// The view this is part of (the posted task's way back to it).
    view: Weak<ViewShared>,
}

/// A state of the browser window, asked for by the app and applied on CEF's UI thread.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Hidden,
    /// Shown with an empty region: hidden from the user, still painting (an agent captures or
    /// drives a page of a tab that is not shown).
    Ghost,
    /// A child of window `parent` (moved there first if it is not), over `rect` (that window's
    /// client px) minus `holes` (window-relative px; `None`: no region). `input: false`: shown
    /// but disabled (a dialog over the live page, composited UI): its clicks go to `parent`.
    Visible { parent: isize, rect: PhysRect, holes: Option<Vec<PhysRect>>, input: bool },
    /// Capture the shown window's picture into the view's frame (freeze `epoch`); the window
    /// stays as it is.
    Capture { epoch: u64 },
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Applied {
    /// The window the browser window is a child of.
    parent: isize,
    rect: Option<PhysRect>,
    /// The holes of the region, `None`: no region.
    holes: Option<Vec<PhysRect>>,
    shown: Shown,
    /// Disabled by the app (`Target::Visible { input: false }`).
    blocked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Shown {
    #[default]
    Hidden,
    Visible,
    Ghost,
}

/// A freeze (dialog backdrop, dimmed page): the window stays shown until the widget has drawn
/// its snapshot once, then hides. The page never flashes blank in between.
#[derive(Debug, Clone, Copy, Default)]
struct Freeze {
    /// Bumped by every freeze; a capture of an older one is ignored.
    epoch: u64,
    step: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Step {
    /// Not frozen.
    #[default]
    Off,
    /// The capture task is posted.
    Capturing,
    /// The snapshot is the view's newest frame: the widget draws it in this frame.
    Ready,
    /// The widget drew the snapshot: the window may hide.
    Drawn,
    /// The capture failed (window not shown, nothing captured): hide without a snapshot.
    Failed,
    /// Frozen and hidden.
    Done,
}

impl Windowed {
    pub fn new(parent: isize, view: Weak<ViewShared>) -> Self {
        Self {
            parent: AtomicIsize::new(parent),
            drawn_in: AtomicIsize::new(0),
            os_parent: AtomicIsize::new(parent),
            hwnd: AtomicIsize::new(0),
            unplaced: AtomicBool::new(false),
            want_frame: AtomicBool::new(false),
            asked: Mutex::new(None),
            pending: Mutex::new(None),
            posted: AtomicBool::new(false),
            applied: Mutex::new(Applied { parent, ..Applied::default() }),
            freeze: Mutex::new(Freeze::default()),
            passive: Mutex::new(Vec::new()),
            view,
        }
    }

    fn hwnd(&self) -> isize {
        self.hwnd.load(SeqCst)
    }

    /// App side: the window the browser window belongs to (see [`Windowed::parent`]).
    pub fn parent(&self) -> isize {
        self.parent.load(SeqCst)
    }

    /// The window the browser window is a child of now (see [`Windowed::os_parent`]).
    pub fn os_parent(&self) -> isize {
        self.os_parent.load(SeqCst)
    }

    /// The host window of this draw pass (0: none usable), see [`Windowed::drawn_in`].
    pub fn drawn_in(&self) -> isize {
        self.drawn_in.load(SeqCst)
    }

    /// CEF's UI thread: CEF created the browser window as a child of `parent`.
    pub fn created_in(&self, parent: isize) {
        self.applied.lock().unwrap().parent = parent;
        self.os_parent.store(parent, SeqCst);
    }

    /// CEF's UI thread, right after the browser window was created: CEF shows some of its
    /// windows itself (its own DevTools), the app wants them hidden until placed. Checked in a
    /// task posted after the creation's own work, so a show CEF does after `on_after_created`
    /// is undone too.
    pub fn settle_created(&self) {
        let view = self.view.clone();
        crate::devtools::on_ui_later(0, move || {
            let Some(sh) = view.upgrade() else { return };
            let Some(w) = &sh.windowed else { return };
            #[cfg(windows)]
            {
                let h = w.hwnd();
                let a = w.applied.lock().unwrap();
                if a.shown == Shown::Hidden && crate::windowed_win::visible(h) {
                    tracing::info!(view = sh.id.0, "windowed browser shown by CEF: hidden until placed");
                    crate::windowed_win::show(h, false);
                }
            }
            #[cfg(not(windows))]
            let _ = w;
        });
    }

    /// The browser window is shown as the OS has it (reads a style bit; sends nothing).
    fn shown_by_os(&self) -> bool {
        #[cfg(windows)]
        return crate::windowed_win::visible(self.hwnd());
        #[cfg(not(windows))]
        false
    }

    /// The widget should draw another frame (placement or a freeze step is due).
    pub fn wants_frame(&self) -> bool {
        self.unplaced.load(Acquire) || self.want_frame.load(Acquire)
    }

    /// Hides the window (or keeps it painting unseen while `awake`). Any thread.
    pub fn hide(&self, awake: bool) {
        if self.hwnd() == 0 {
            return;
        }
        self.request(if awake { Target::Ghost } else { Target::Hidden });
    }

    /// Places the window over `rect` (client px of window `parent`, the host that drew it; the
    /// browser window moves there if it is a child of another window) minus `holes`
    /// (window-relative px) and shows it; `input: false` keeps it from the mouse and keys (a
    /// dialog over the live page, composited UI). Render pass (app thread).
    pub fn show_at(&self, parent: isize, rect: PhysRect, holes: Vec<PhysRect>, input: bool) {
        // Not created yet: placed by the frame its creation asks for (`unplaced`).
        if self.hwnd() == 0 {
            return;
        }
        self.unplaced.store(false, SeqCst);
        self.want_frame.store(false, SeqCst);
        {
            let mut f = self.freeze.lock().unwrap();
            if f.step != Step::Off {
                // A capture still under way belongs to the freeze that just ended.
                f.epoch += 1;
                f.step = Step::Off;
            }
        }
        let holes = (!holes.is_empty() && input).then_some(holes);
        self.request(Target::Visible { parent, rect, holes, input });
    }

    /// Render pass: the UI that takes no clicks over the page this frame (tests, [`applied_holes`]).
    pub fn set_passive(&self, rects: Vec<PhysRect>) {
        *self.passive.lock().unwrap() = rects;
    }

    /// The view is frozen (under a dialog's backdrop, dimmed): one step per frame of the render
    /// pass. A shown window is captured on CEF's UI thread; the widget draws the snapshot once;
    /// only then the window hides (`awake`: keeps painting unseen).
    pub fn freeze(&self, sh: &ViewShared, awake: bool) {
        self.want_frame.store(false, SeqCst);
        if self.hwnd() == 0 {
            return;
        }
        let hide = if awake { Target::Ghost } else { Target::Hidden };
        let mut f = self.freeze.lock().unwrap();
        let asked = self.asked.lock().unwrap().clone();
        match f.step {
            Step::Off => {
                f.epoch += 1;
                if matches!(asked, Some(Target::Visible { .. })) {
                    f.step = Step::Capturing;
                    let epoch = f.epoch;
                    drop(f);
                    self.request(Target::Capture { epoch });
                } else {
                    // Not on screen: nothing to capture, the widget keeps its last frame.
                    f.step = Step::Done;
                    drop(f);
                    self.request(hide);
                }
            }
            Step::Capturing => {
                // Replaced before it ran (the tab was hidden meanwhile): no snapshot.
                if asked != Some(Target::Capture { epoch: f.epoch }) {
                    f.step = Step::Done;
                    drop(f);
                    self.request(hide);
                }
            }
            Step::Ready => {
                // This frame uploads and draws the snapshot (`gpu.rs` after this call); the
                // next one hides the window over it.
                f.step = Step::Drawn;
                drop(f);
                self.want_frame.store(true, SeqCst);
                sh.wake();
            }
            Step::Drawn | Step::Failed | Step::Done => {
                f.step = Step::Done;
                drop(f);
                self.request(hide);
            }
        }
    }

    /// Records `t` as the state to reach and posts the task that applies it on CEF's UI thread
    /// (one task at a time; it applies the newest state). Never waits for CEF's thread.
    fn request(&self, t: Target) {
        let mut asked = self.asked.lock().unwrap();
        // Hidden again although asked before: only when CEF showed the window itself meanwhile
        // (it does for its own DevTools, after creating them and later), else nothing to do.
        if asked.as_ref() == Some(&t) && !(t == Target::Hidden && self.shown_by_os()) {
            return;
        }
        *asked = Some(t.clone());
        // Under `asked`: two threads asking at once leave `pending` at the last one asked.
        *self.pending.lock().unwrap() = Some(t);
        drop(asked);
        if !self.posted.swap(true, SeqCst) {
            POSTED.fetch_add(1, Relaxed);
            let view = self.view.clone();
            crate::devtools::on_ui(move || {
                if let Some(sh) = view.upgrade()
                    && let Some(w) = &sh.windowed
                {
                    w.run(&sh);
                }
            });
        }
    }

    /// CEF's UI thread: applies the newest asked state.
    fn run(&self, sh: &ViewShared) {
        // Cleared first: a state asked from now on posts a new task (that may find nothing).
        self.posted.store(false, SeqCst);
        let Some(t) = self.pending.lock().unwrap().take() else { return };
        self.apply(sh, t);
    }

    #[cfg(windows)]
    fn apply(&self, sh: &ViewShared, t: Target) {
        use crate::windowed_win as win;
        debug_assert!(cef::currently_on(cef::ThreadId::UI) == 1, "windowed: applied off CEF's UI thread");
        let h = self.hwnd();
        if !win::alive(h) {
            return;
        }
        let mut a = self.applied.lock().unwrap();
        match t {
            Target::Hidden => {
                if a.shown != Shown::Hidden || win::visible(h) {
                    win::show(h, false);
                }
                a.shown = Shown::Hidden;
            }
            Target::Ghost => {
                if a.shown != Shown::Ghost {
                    let (w, ht) = a.rect.map(|r| (r.width, r.height)).unwrap_or((1, 1));
                    win::set_region(h, w, ht, Some(&[]), true);
                    win::show(h, true);
                }
                a.holes = Some(Vec::new());
                a.shown = Shown::Ghost;
            }
            Target::Visible { parent, rect, holes, input } => {
                if a.parent != parent {
                    // Another window drew the view (the pane moved into or out of the detail
                    // window): the browser window becomes its child, hidden until placed below.
                    // Never into a window that is closing: it would be destroyed with it.
                    if a.shown != Shown::Hidden {
                        win::show(h, false);
                    }
                    a.shown = Shown::Hidden;
                    let moved = !closing(parent) && win::set_parent(h, parent);
                    tracing::info!(view = sh.id.0, from = a.parent, to = parent, moved, "windowed browser moved to another window");
                    if !moved {
                        return;
                    }
                    a.parent = parent;
                    self.os_parent.store(parent, SeqCst);
                    a.rect = None;
                    a.holes = None;
                }
                let was = a.shown;
                // The region first: a menu over the page must not flash under the window.
                if a.holes != holes || was == Shown::Ghost || a.rect.map(|r| (r.width, r.height)) != Some((rect.width, rect.height)) {
                    win::set_region(h, rect.width, rect.height, holes.as_deref(), false);
                }
                if a.rect != Some(rect) || was != Shown::Visible {
                    win::place(h, rect, was != Shown::Visible);
                }
                a.rect = Some(rect);
                a.holes = holes;
                a.shown = Shown::Visible;
                // A dialog over the live page (composited UI): disabled, so the OS sends every
                // click to the app window; enabled again when it goes (compared with the OS's
                // state: nothing else changes it).
                if input != win::enabled(h) {
                    win::set_enabled(h, parent, input);
                    tracing::debug!(view = sh.id.0, input, "windowed browser input");
                }
                a.blocked = !input;
            }
            Target::Capture { epoch } => {
                let picture = match (a.shown, a.rect) {
                    (Shown::Visible, Some(r)) => win::capture(h, r.width, r.height).map(|bgra| (bgra, r)),
                    _ => None,
                };
                drop(a);
                let captured = picture.is_some();
                if let Some((bgra, r)) = picture {
                    let seq = sh.frame_seq.load(Acquire) + 1;
                    *sh.cpu_frame.lock().unwrap() =
                        Some((crate::view::CpuFrame { bgra, width: r.width, height: r.height }, seq));
                    sh.frame_seq.fetch_add(1, Release);
                }
                {
                    let mut f = self.freeze.lock().unwrap();
                    if f.epoch == epoch && f.step == Step::Capturing {
                        f.step = if captured { Step::Ready } else { Step::Failed };
                    }
                }
                self.want_frame.store(true, SeqCst);
                sh.wake();
            }
        }
    }

    #[cfg(not(windows))]
    fn apply(&self, _sh: &ViewShared, _t: Target) {}

    /// CEF's UI thread: if the browser window is a child of `from`, it hides and becomes a
    /// child of `to` ([`release_windowed_pages`]). `true` when it was moved.
    #[cfg(windows)]
    fn move_out(&self, sh: &ViewShared, from: isize, to: isize) -> bool {
        use crate::windowed_win as win;
        let h = self.hwnd();
        let mut a = self.applied.lock().unwrap();
        if a.parent != from || !win::alive(h) {
            return false;
        }
        if a.shown != Shown::Hidden {
            win::show(h, false);
        }
        let moved = win::set_parent(h, to);
        tracing::info!(view = sh.id.0, from, to, moved, "windowed browser moved out of a closing window");
        if moved {
            a.parent = to;
            self.os_parent.store(to, SeqCst);
        }
        a.shown = Shown::Hidden;
        a.rect = None;
        a.holes = None;
        moved
    }

    #[cfg(not(windows))]
    fn move_out(&self, _sh: &ViewShared, _from: isize, _to: isize) -> bool {
        false
    }
}

// ------------------------------------------------------------------ closing windows

/// Windows about to close ([`release_windowed_pages`]): no browser window moves into them. A
/// destroyed one leaves the list at the next frame of any host.
static CLOSING: Mutex<Vec<isize>> = Mutex::new(Vec::new());

fn closing(parent: isize) -> bool {
    CLOSING.lock().unwrap().contains(&parent)
}

/// Before window `from` (a host's window: the detail window) closes, the windowed browsers that
/// are children of it move to window `to` (the app window), hidden, and nothing moves into
/// `from` any more. Without this the OS destroys them with `from` and their tabs break.
///
/// Threads (`docs/windowed-browser.md`): the move runs on CEF's UI thread (posted); the caller
/// does not wait. The returned future completes once they were moved, with how many moved, or
/// with `None` when CEF did not run the task within 2 s (CEF shut down or hanging: close the
/// window anyway). Close `from` only after it completed.
pub fn release_windowed_pages(from: isize, to: isize) -> impl std::future::Future<Output = Option<usize>> + Send + 'static {
    use iced::futures::channel::oneshot;
    let (tx, rx) = oneshot::channel::<usize>();
    if from != 0 && from != to {
        CLOSING.lock().unwrap().push(from);
        // App side: they belong to `to` from now on; a state not yet applied is replaced.
        for v in crate::view::windowed_views(from) {
            if let Some(w) = &v.windowed {
                w.parent.store(to, SeqCst);
                w.request(Target::Hidden);
            }
        }
        let tx = std::sync::Arc::new(Mutex::new(Some(tx)));
        let timer = tx.clone();
        let _ = std::thread::Builder::new().name("windowed-release-timeout".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            // Dropping the sender ends the wait with `None`.
            drop(timer.lock().unwrap().take());
        });
        crate::devtools::on_ui(move || {
            // Every windowed view: a browser window still a child of `from` may belong to
            // another window on the app side already (drawn there, not placed yet).
            let mut moved = 0;
            for v in crate::view::windowed_views_any() {
                if let Some(w) = &v.windowed
                    && w.move_out(&v, from, to)
                {
                    moved += 1;
                }
            }
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(moved);
            }
        });
    } else {
        let _ = tx.send(0);
    }
    async move { rx.await.ok() }
}

/// Test / diagnostics: a windowed view's browser window as the OS has it, read on the calling
/// thread without waiting for CEF's (`windowed_state`). Rectangles are `(x, y, width, height)`
/// physical pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowedState {
    pub visible: bool,
    /// In the app window's client area.
    pub rect: (i32, i32, u32, u32),
    /// Bounding box of the window's region (window-relative), `None`: no region.
    pub region: Option<(i32, i32, u32, u32)>,
    /// Where the last frame asked the window to be (`None`: hidden or not placed).
    pub asked: Option<(i32, i32, u32, u32)>,
    /// The window (HWND) the browser window is a child of, as the OS has it; `rect` is in its
    /// client area.
    pub parent: isize,
    /// The last frame froze the view and its snapshot was drawn (plan ①).
    pub frozen: bool,
    /// The window takes input as the OS has it (`IsWindowEnabled`); `false` under a dialog with
    /// the composited UI (plan ②: the page stays live, the clicks go to the app).
    pub enabled: bool,
}

/// Test / diagnostics: see [`WindowedState`]. `None` for an off-screen view or before its
/// browser window exists.
pub fn windowed_state(view: &crate::WebView) -> Option<WindowedState> {
    let sh = view.shared();
    let w = sh.windowed.as_ref()?;
    let t = |r: PhysRect| (r.x, r.y, r.width, r.height);
    let asked = match &*w.asked.lock().unwrap() {
        Some(Target::Visible { rect, .. }) => Some(t(*rect)),
        _ => None,
    };
    let frozen = w.freeze.lock().unwrap().step == Step::Done;
    #[cfg(windows)]
    {
        let parent = crate::windowed_win::parent_of(w.hwnd());
        let (visible, rect, region) = crate::windowed_win::window_state(parent, w.hwnd())?;
        let enabled = crate::windowed_win::enabled(w.hwnd());
        Some(WindowedState { visible, rect: t(rect), region: region.map(t), asked, frozen, parent, enabled })
    }
    #[cfg(not(windows))]
    {
        let _ = (asked, frozen);
        None
    }
}

// ------------------------------------------------------------------ per window frame

/// What one window's current `draw` pass put on screen.
#[derive(Default)]
struct HostFrame {
    parent: isize,
    drawn: Vec<ViewId>,
    /// Rectangles of UI over web views (window logical coordinates, shadows included).
    holes: Vec<Rectangle>,
    /// UI over web views that takes no clicks and got no hole (composited UI; tests).
    passive: Vec<Rectangle>,
    covered: bool,
    /// Opaque UI covering web views whole ([`hiding_web`]: another page over the work page).
    hiding: Vec<Rectangle>,
}

/// How far a floating card's shadow reaches past its bounds (logical px).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Reach {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

static SHADOW: Mutex<Reach> = Mutex::new(Reach { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 });

/// The shadow of the app's floating cards (menus, pop-overs, tooltips, toasts): every hole
/// grows by the area it can cover (iced draws a shadow over `bounds + offset`, blurred by
/// `blur_radius` on every side).
pub fn set_overlay_shadow(shadow: iced::Shadow) {
    *SHADOW.lock().unwrap() = reach(shadow);
}

fn reach(shadow: iced::Shadow) -> Reach {
    let (b, o) = (shadow.blur_radius.max(0.0), shadow.offset);
    Reach {
        left: b + (-o.x).max(0.0),
        top: b + (-o.y).max(0.0),
        right: b + o.x.max(0.0),
        bottom: b + o.y.max(0.0),
    }
}

fn grown(r: Rectangle, s: Reach) -> Rectangle {
    Rectangle {
        x: r.x - s.left,
        y: r.y - s.top,
        width: r.width + s.left + s.right,
        height: r.height + s.top + s.bottom,
    }
}

/// Adds holes (logical, the shadow is added here) to the frame of window `parent` (0: the
/// window whose `draw` pass runs).
fn add_holes(parent: isize, rects: impl IntoIterator<Item = Rectangle>) {
    add_holes_as(parent, rects, false);
}

/// [`add_holes`]; `exact`: the rectangles as they are (input areas such as a window's resize
/// grips: no shadow, no inset).
fn add_holes_as(parent: isize, rects: impl IntoIterator<Item = Rectangle>, exact: bool) {
    let parent = if parent == 0 { CURRENT.load(SeqCst) } else { parent };
    if parent == 0 {
        return;
    }
    let s = *SHADOW.lock().unwrap();
    let mut frames = FRAMES.lock().unwrap();
    if let Some(f) = frames.iter_mut().find(|f| f.parent == parent) {
        f.holes.extend(
            rects
                .into_iter()
                .filter(|r| r.width > 0.0 && r.height > 0.0)
                // Composited UI (plan ②): the hole only routes the mouse, alpha shows the rest.
                .map(|r| match (exact, crate::composite::composite()) {
                    (true, _) => r,
                    (false, true) => crate::composite::input_hole(r),
                    (false, false) => grown(r, s),
                }),
        );
    }
}

/// Records UI that takes no clicks (no hole, composited UI) in the frame of window `parent` (0:
/// the window whose `draw` pass runs), for tests.
fn add_passive(parent: isize, rects: impl IntoIterator<Item = Rectangle>) {
    let parent = if parent == 0 { CURRENT.load(SeqCst) } else { parent };
    let mut frames = FRAMES.lock().unwrap();
    if let Some(f) = frames.iter_mut().find(|f| f.parent == parent) {
        f.passive.extend(rects.into_iter().filter(|r| r.width > 0.0 && r.height > 0.0));
    }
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

/// Diagnostics (`testing::windowed_counters`): draw passes of any host, placement tasks posted.
pub(crate) static HOST_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(crate) static POSTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Diagnostics: draws of web view widgets (windowed or not).
pub(crate) static WIDGET_DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Tests (`testing::force_redraws`): windowed widgets redraw at every wake.
pub(crate) static FORCE_REDRAWS: AtomicBool = AtomicBool::new(false);

fn begin_frame(parent: isize) {
    HOST_FRAMES.fetch_add(1, Relaxed);
    CURRENT.store(parent, SeqCst);
    #[cfg(windows)]
    CLOSING.lock().unwrap().retain(|&h| crate::windowed_win::alive(h));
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
    // What draws from now on (another window's content without a host) is not this window's:
    // iced overlays name their host themselves (`HoleOverlay`).
    CURRENT.store(0, SeqCst);
    for v in crate::view::windowed_views(parent) {
        if !drawn.contains(&v.id) {
            let awake = v.cdp.awake.load(SeqCst) > 0;
            if let Some(w) = &v.windowed {
                w.hide(awake);
            }
        }
    }
}

/// The web widget of a windowed view draws (in the current window's pass): the view belongs to
/// that window from now on (its browser window moves there when the render pass places it).
/// Outside any host, or in a window that is closing, it has nowhere to go and hides.
pub(crate) fn mark_drawn(sh: &ViewShared) {
    let host = CURRENT.load(SeqCst);
    let usable = host != 0 && !closing(host);
    if let Some(w) = &sh.windowed {
        w.drawn_in.store(if usable { host } else { 0 }, SeqCst);
        if usable && w.parent.swap(host, SeqCst) != host {
            tracing::info!(view = sh.id.0, window = host, "windowed view drawn in another window");
        }
    }
    if usable {
        with_current(|f| f.drawn.push(sh.id));
    }
}

/// What the render pass of a windowed view needs from its window's frame.
pub(crate) struct ViewFrame {
    /// Holes over it (window-relative px).
    pub holes: Vec<PhysRect>,
    /// A covering layer (a dialog's backdrop) is up.
    pub covered: bool,
    /// Opaque UI ([`hiding_web`]) covers it whole: nothing of it can show.
    pub hidden: bool,
    /// UI over it that takes no clicks (tests).
    pub passive: Vec<PhysRect>,
}

/// See [`ViewFrame`]; `rect` is the view's (window px).
pub(crate) fn frame_of(parent: isize, rect: PhysRect, scale: f32) -> ViewFrame {
    let frames = FRAMES.lock().unwrap();
    let Some(f) = frames.iter().find(|f| f.parent == parent) else {
        return ViewFrame { holes: Vec::new(), covered: false, hidden: false, passive: Vec::new() };
    };
    let hidden = f.hiding.iter().any(|h| {
        let p = PhysRect::of(h, scale);
        // A pixel of slack for the rounding of logical bounds.
        p.x <= rect.x + 1
            && p.y <= rect.y + 1
            && p.x + p.width as i32 >= rect.x + rect.width as i32 - 1
            && p.y + p.height as i32 >= rect.y + rect.height as i32 - 1
    });
    ViewFrame {
        holes: clip_to(&f.holes, rect, scale),
        covered: f.covered,
        hidden,
        passive: clip_to(&f.passive, rect, scale),
    }
}

/// `rects` (window logical) as physical rectangles relative to `rect`, clipped to it.
fn clip_to(rects: &[Rectangle], rect: PhysRect, scale: f32) -> Vec<PhysRect> {
    rects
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
        .collect()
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
    Grip,
    Layer,
    /// A layer that takes no clicks (the drag ghost): holes only with plan ①.
    LayerNoInput,
    /// UI that takes no clicks (a tooltip's body): marks its overlay ([`no_input`]).
    NoInput,
    Cover,
    /// Opaque UI covering the web views under it whole ([`hiding_web`]).
    Hide,
}

/// Reported by a [`no_input`] wrapper to an [`Operation`] (`custom`): the overlay it is in takes
/// no clicks.
struct NoInputMarker;

/// See the module docs: [`WindowedHost::new`], [`over_web`], [`web_layer`], [`covering_web`].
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

/// Marks an invisible input area over web views, such as a frameless window's resize grip along
/// its edge: windowed browsers leave exactly its rectangle (no shadow) to the app, so a press
/// there reaches the app window and not the page under it.
pub fn grip_over_web<'a, Message>(
    content: impl Widget<Message, iced::Theme, iced::Renderer> + 'a,
) -> WindowedHost<'a, Message, iced::Theme, iced::Renderer> {
    WindowedHost { content: content._boxed(), kind: Kind::Grip }
}

/// Marks UI that takes no clicks, such as a tooltip's body: with the composited UI (plan ②)
/// the overlay it is in gets no hole, so the page under it keeps its clicks; with holes (plan
/// ①) it still gets one, so it shows. Wrap the tooltip's content, not the widget it explains.
pub fn no_input<'a, Message>(
    content: impl Widget<Message, iced::Theme, iced::Renderer> + 'a,
) -> WindowedHost<'a, Message, iced::Theme, iced::Renderer> {
    WindowedHost { content: content._boxed(), kind: Kind::NoInput }
}

/// [`web_layer`] for a layer that takes no clicks (the drag ghost, which follows the pointer):
/// with the composited UI (plan ②) it gets no hole, with holes (plan ①) the same as a layer.
pub fn web_layer_no_input<'a, Message: 'a>(
    content: impl Into<Element<'a, Message, iced::Theme, iced::Renderer>>,
) -> WindowedHost<'a, Message, iced::Theme, iced::Renderer> {
    WindowedHost { content: content.into(), kind: Kind::LayerNoInput }
}

/// Marks a layer stacked over the whole window (menus placed at a point, toasts, the
/// notification centre): windowed browsers leave the visible parts of its layout to the app
/// ([`layer_holes`]), not the layer's transparent rest.
pub fn web_layer<'a, Message: 'a>(
    content: impl Into<Element<'a, Message, iced::Theme, iced::Renderer>>,
) -> WindowedHost<'a, Message, iced::Theme, iced::Renderer> {
    WindowedHost { content: content.into(), kind: Kind::Layer }
}

/// Marks `content`, opaque, as covering the web views under it whole (another page drawn over
/// the work page): with the composited UI (plan ②) their browser windows hide instead of
/// staying live and disabled as under a dialog; with plan ① nothing changes (the dimmed widget
/// freezes them, which hides them too). Draw the views under it dimmed as before.
pub fn hiding_web<'a, Message>(
    content: impl Widget<Message, iced::Theme, iced::Renderer> + 'a,
) -> WindowedHost<'a, Message, iced::Theme, iced::Renderer> {
    WindowedHost { content: content._boxed(), kind: Kind::Hide }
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
            Kind::Over => add_holes(0, [layout.bounds()]),
            Kind::Grip => add_holes_as(0, [layout.bounds()], true),
            Kind::Layer => {
                let mut out = Vec::new();
                layer_holes(layout, tree, &mut out);
                add_holes(0, out);
            }
            // Composited, UI that takes no clicks needs no hole: alpha shows it.
            Kind::LayerNoInput => {
                let mut out = Vec::new();
                layer_holes(layout, tree, &mut out);
                if crate::composite::composite() {
                    add_passive(0, out);
                } else {
                    add_holes(0, out);
                }
            }
            Kind::NoInput => {}
            Kind::Cover => with_current(|f| f.covered = true),
            Kind::Hide => {
                let b = layout.bounds();
                with_current(|f| f.hiding.push(b));
            }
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
        if let Kind::NoInput = self.kind {
            operation.custom(None, layout.bounds(), &mut NoInputMarker);
        }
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
        // own): the keyboard focus comes back from a page. Moving it away from a browser window
        // waits for that window's thread, so it runs on CEF's UI thread (`docs/windowed-browser.md`).
        #[cfg(windows)]
        if let (Kind::Host(parent), Event::Mouse(mouse::Event::ButtonPressed(_))) = (self.kind, event)
            && crate::windowed_win::page_has_focus(parent)
        {
            crate::devtools::on_ui(move || crate::windowed_win::reclaim_focus(parent));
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
        let overlays = self.content.overlay(tree, layout, renderer, viewport, translation, window);
        match self.kind {
            // Every overlay of the window: its rectangle becomes a hole when it draws.
            Kind::Host(parent) => overlays.into_iter().map(|o| HoleOverlay::wrap(parent, o, renderer)).collect(),
            _ => overlays,
        }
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

// ------------------------------------------------------------------ overlays

/// An iced overlay of a [`WindowedHost`]'s content: drawing it makes its rectangles holes
/// (none when it takes no clicks and the UI is composited: [`no_input`]).
struct HoleOverlay<'a, Message, Theme, Renderer> {
    parent: isize,
    rects: Vec<Rectangle>,
    /// Takes no clicks and the UI is composited: `rects` are no holes.
    passive: bool,
    inner: overlay::Element<'a, Message, Theme, Renderer>,
}

impl<'a, Message: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a> HoleOverlay<'a, Message, Theme, Renderer> {
    fn wrap(
        parent: isize,
        mut inner: overlay::Element<'a, Message, Theme, Renderer>,
        renderer: &Renderer,
    ) -> overlay::Element<'a, Message, Theme, Renderer> {
        let (rects, no_input) = overlay_shape(inner.as_overlay_mut(), renderer);
        let passive = no_input && crate::composite::composite();
        overlay::Element::new(Box::new(Self { parent, rects, passive, inner }))
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a> overlay::Overlay<Message, Theme, Renderer>
    for HoleOverlay<'a, Message, Theme, Renderer>
{
    fn draw(&self, renderer: &mut Renderer, theme: &Theme, style: &renderer::Style, cursor: mouse::Cursor) {
        if self.passive {
            add_passive(self.parent, self.rects.iter().copied());
        } else {
            add_holes(self.parent, self.rects.iter().copied());
        }
        self.inner.as_overlay().draw(renderer, theme, style, cursor);
    }

    fn operate(&mut self, renderer: &Renderer, operation: &mut dyn Operation) {
        self.inner.as_overlay_mut().operate(renderer, operation);
    }

    fn update(&mut self, event: &Event, cursor: mouse::Cursor, renderer: &Renderer, shell: &mut Shell<'_, Message>) {
        self.inner.as_overlay_mut().update(event, cursor, renderer, shell);
    }

    fn mouse_interaction(&self, cursor: mouse::Cursor, renderer: &Renderer) -> mouse::Interaction {
        self.inner.as_overlay().mouse_interaction(cursor, renderer)
    }

    fn overlay<'c>(&'c mut self, renderer: &Renderer) -> Vec<overlay::Element<'c, Message, Theme, Renderer>> {
        let parent = self.parent;
        self.inner
            .as_overlay_mut()
            .overlay(renderer)
            .into_iter()
            .map(|o| HoleOverlay::wrap(parent, o, renderer))
            .collect()
    }

    fn index(&self) -> f32 {
        self.inner.as_overlay().index()
    }
}

/// The rectangles an overlay draws in (window logical coordinates). iced's `Overlay` has no
/// layout, but its widgets report their bounds to an [`Operation`]: the outermost ones are
/// taken (a pop-over's card, a tooltip's box, a `pick_list` menu's rows). Inner ones are left
/// out: a scrollable's content reports its whole height, past what is drawn.
pub fn overlay_bounds<Message, Theme, Renderer>(
    overlay: &mut dyn overlay::Overlay<Message, Theme, Renderer>,
    renderer: &Renderer,
) -> Vec<Rectangle> {
    overlay_shape(overlay, renderer).0
}

/// [`overlay_bounds`] and whether the overlay takes no clicks (it holds a [`no_input`]).
fn overlay_shape<Message, Theme, Renderer>(
    overlay: &mut dyn overlay::Overlay<Message, Theme, Renderer>,
    renderer: &Renderer,
) -> (Vec<Rectangle>, bool) {
    let mut op = Outermost::default();
    overlay.operate(renderer, &mut op);
    let top = op.top;
    (op.rects.into_iter().filter(|(d, _)| Some(*d) == top).map(|(_, r)| r).collect(), op.no_input)
}

#[derive(Default)]
struct Outermost {
    depth: usize,
    /// The least depth a rectangle was reported at.
    top: Option<usize>,
    rects: Vec<(usize, Rectangle)>,
    /// A [`no_input`] was found.
    no_input: bool,
}

impl Outermost {
    fn push(&mut self, r: Rectangle) {
        match self.top {
            Some(t) if self.depth > t => return,
            _ => self.top = Some(self.depth),
        }
        self.rects.push((self.depth, r));
    }
}

impl Operation for Outermost {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        self.depth += 1;
        operate(self);
        self.depth -= 1;
    }

    fn container(&mut self, _: Option<&widget::Id>, bounds: Rectangle, _: &Rectangle) {
        self.push(bounds);
    }

    fn scrollable(
        &mut self,
        _: Option<&widget::Id>,
        bounds: Rectangle,
        _: Size,
        _: Vector,
        _: &mut dyn widget::operation::Scrollable,
    ) {
        self.push(bounds);
    }

    fn focusable(&mut self, _: Option<&widget::Id>, bounds: Rectangle, _: &mut dyn widget::operation::Focusable) {
        self.push(bounds);
    }

    fn text_input(&mut self, _: Option<&widget::Id>, bounds: Rectangle, _: &mut dyn widget::operation::TextInput) {
        self.push(bounds);
    }

    fn text(&mut self, _: Option<&widget::Id>, bounds: Rectangle, _: &mut dyn widget::operation::Text) {
        self.push(bounds);
    }

    fn custom(&mut self, _: Option<&widget::Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        if state.is::<NoInputMarker>() {
            self.no_input = true;
            return;
        }
        self.push(bounds);
    }
}

// ------------------------------------------------------------------ layers

/// A box this much larger than its only child on some side (logical px) only places the child
/// (`center`, `align_*`, a `pin`'s area): the child is what draws. A card's own padding is less.
const PLACER_SLACK: f32 = 32.0;

/// The visible parts of a [`web_layer`]'s layout (window logical coordinates). Without the
/// widgets' styles the layout's shape tells them apart: boxes covering half the layer or more
/// (the layer, its transparent backdrop, a `pin`'s area) and boxes with several children (rows,
/// columns, stacks) draw nothing themselves, so their children are looked at; a box much larger
/// than its only child places it and is looked through too; the rest (a card, a toast, a chip)
/// is a hole as a whole.
pub fn layer_holes(layout: Layout, tree: &Tree, out: &mut Vec<Rectangle>) {
    let b = layout.bounds();
    visit(layout, tree, b.width * b.height / 2.0, out);
}

fn visit(l: Layout, tree: &Tree, big: f32, out: &mut Vec<Rectangle>) {
    let b = l.bounds();
    if b.width <= 0.0 || b.height <= 0.0 {
        return;
    }
    if b.width * b.height >= big || tree.children.len() > 1 {
        for (k, t) in l.iter(&tree.children) {
            visit(k, t, big, out);
        }
        return;
    }
    match l.iter(&tree.children).next() {
        Some((k, t)) if places(b, k.bounds()) => visit(k, t, big, out),
        _ => out.push(b),
    }
}

/// `outer` only places `inner` (much larger on some side).
fn places(outer: Rectangle, inner: Rectangle) -> bool {
    inner.x - outer.x > PLACER_SLACK
        || inner.y - outer.y > PLACER_SLACK
        || (outer.x + outer.width) - (inner.x + inner.width) > PLACER_SLACK
        || (outer.y + outer.height) - (inner.y + inner.height) > PLACER_SLACK
}

// ------------------------------------------------------------------ test probe

static PROBE: Mutex<Option<iced::Color>> = Mutex::new(None);

/// Tests: windowed views' widgets fill their rectangle with `color` in iced (under the browser
/// window: only iced's screenshot shows it, and the holes); `None` turns it off. Pick a colour
/// the app's UI never draws.
pub fn set_probe_color(color: Option<iced::Color>) {
    *PROBE.lock().unwrap() = color;
}

pub(crate) fn probe_color() -> Option<iced::Color> {
    *PROBE.lock().unwrap()
}

/// A rectangle in window pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PxRect {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width as i32 && y < self.y + self.height as i32
    }
}

impl From<PhysRect> for PxRect {
    fn from(r: PhysRect) -> Self {
        Self { x: r.x, y: r.y, width: r.width, height: r.height }
    }
}

/// What was last applied to a windowed browser of a window (tests).
#[derive(Debug, Clone)]
pub struct AppliedView {
    /// Where the browser window is (window px).
    pub page: PxRect,
    /// The holes of its region (window px).
    pub holes: Vec<PxRect>,
    /// Shown live to the user (not hidden, not frozen).
    pub visible: bool,
    /// Takes the mouse (not disabled under a dialog, plan ②).
    pub input: bool,
    /// UI over the page in the last frame that takes no clicks and has no hole (window px;
    /// composited UI: tooltips, the drag ghost).
    pub passive: Vec<PxRect>,
}

/// The windowed browsers of window `parent` as last applied to their windows (tests).
pub fn applied_holes(parent: isize) -> Vec<AppliedView> {
    crate::view::windowed_views(parent)
        .iter()
        .filter_map(|v| {
            let a = v.windowed.as_ref()?.applied.lock().unwrap().clone();
            let page = a.rect?;
            Some(AppliedView {
                page: page.into(),
                holes: a
                    .holes
                    .unwrap_or_default()
                    .iter()
                    .map(|h| PxRect { x: h.x + page.x, y: h.y + page.y, width: h.width, height: h.height })
                    .collect(),
                // A frozen view's window is hidden once its snapshot is drawn (`Windowed::freeze`).
                visible: a.shown == Shown::Visible,
                input: !a.blocked,
                passive: v
                    .windowed
                    .as_ref()?
                    .passive
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|h| PxRect { x: h.x + page.x, y: h.y + page.y, width: h.width, height: h.height })
                    .collect(),
            })
        })
        .collect()
}

/// [`check_probe`]'s findings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeCheck {
    /// App UI pixels over the page (not the probe colour).
    pub ui: u64,
    /// UI pixels outside every hole: drawn by iced, hidden under the browser window.
    pub covered: u64,
    /// Their bounding box.
    pub covered_box: Option<PxRect>,
    /// Holes much larger than the UI in them, with the widest empty margin (px): there the
    /// page is cut out where the app draws nothing.
    pub loose: Vec<(PxRect, u32)>,
}

/// Compares iced's screenshot (`rgba`, `width` px wide) of a window whose windowed view showed
/// the probe colour ([`set_probe_color`]) with the holes applied to that view's browser window.
/// Every pixel of the page that is not the probe colour is the app's UI and must be in a hole
/// (`slack` px of rounding allowed, also on the page's own edges); a hole whose UI stays more
/// than `loose` px away from one of its edges inside the page is loose.
pub fn check_probe(rgba: &[u8], width: u32, color: iced::Color, view: &AppliedView, slack: i32, loose: u32) -> ProbeCheck {
    let [r, g, b, _] = color.into_rgba8();
    let height = (rgba.len() / 4 / width.max(1) as usize) as i32;
    // `Some(true)`: UI (not the probe colour); `None`: outside the picture.
    let ui = |x: i32, y: i32| -> Option<bool> {
        if x < 0 || y < 0 || x >= width as i32 || y >= height {
            return None;
        }
        let i = (y as usize * width as usize + x as usize) * 4;
        let p = rgba.get(i..i + 3)?;
        Some(!(p[0].abs_diff(r) <= 2 && p[1].abs_diff(g) <= 2 && p[2].abs_diff(b) <= 2))
    };
    let mut out = ProbeCheck::default();
    let page = view.page;
    let grown: Vec<PxRect> = view
        .holes
        .iter()
        .map(|h| PxRect {
            x: h.x - slack,
            y: h.y - slack,
            width: h.width + 2 * slack.max(0) as u32,
            height: h.height + 2 * slack.max(0) as u32,
        })
        .collect();
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    // The page's edge pixels are only partly the widget's (a fractional logical edge): its own
    // probe quad blends there.
    let s = slack.max(0);
    for y in page.y + s..page.y + page.height as i32 - s {
        for x in page.x + s..page.x + page.width as i32 - s {
            if ui(x, y) != Some(true) {
                continue;
            }
            out.ui += 1;
            if !grown.iter().any(|h| h.contains(x, y)) {
                out.covered += 1;
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    if out.covered > 0 {
        out.covered_box = Some(PxRect { x: x0, y: y0, width: (x1 - x0 + 1) as u32, height: (y1 - y0 + 1) as u32 });
    }
    // Loose holes: the UI's box in each hole against the hole's edges inside the page (an edge
    // on the page's edge is where the hole was clipped).
    let (px1, py1) = (page.x + page.width as i32, page.y + page.height as i32);
    for h in &view.holes {
        let (hx1, hy1) = (h.x + h.width as i32, h.y + h.height as i32);
        let (mut a0, mut b0, mut a1, mut b1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for y in h.y..hy1 {
            for x in h.x..hx1 {
                if ui(x, y) == Some(true) {
                    (a0, b0, a1, b1) = (a0.min(x), b0.min(y), a1.max(x + 1), b1.max(y + 1));
                }
            }
        }
        let margin = if a0 > a1 {
            h.width.min(h.height) as i32
        } else {
            let mut m = 0;
            if h.x > page.x {
                m = m.max(a0 - h.x);
            }
            if h.y > page.y {
                m = m.max(b0 - h.y);
            }
            if hx1 < px1 {
                m = m.max(hx1 - a1);
            }
            if hy1 < py1 {
                m = m.max(hy1 - b1);
            }
            m
        };
        if margin > loose as i32 {
            out.loose.push((*h, margin as u32));
        }
    }
    out
}

/// [`check_composited`]'s findings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompositedCheck {
    /// Pixels of iced's UI over the page (alpha above 0).
    pub ui: u64,
    /// Opaque UI pixels over the page outside every hole and every passive rectangle (UI that
    /// takes no clicks): a click there would reach the page under a menu or a card.
    pub uncovered: u64,
    /// Their bounding box.
    pub uncovered_box: Option<PxRect>,
    /// Hole pixels that are not opaque UI: there the window's own surface, not the page,
    /// shows through iced's translucent pixels (a hole must lie inside opaque UI).
    pub leaks: u64,
    /// Their bounding box.
    pub leak_box: Option<PxRect>,
}

/// The overlay check with the composited UI (plan ②, `composite.rs`): `rgba` is iced's
/// screenshot (`width` px wide, no probe colour) whose alpha is 0 where the page shows, 255
/// where the UI is opaque. Every opaque UI pixel over the page must be in a hole or a passive
/// rectangle (`slack` px of rounding allowed: holes are inset from the cards' edges, see
/// `composite::INPUT_INSET`, so the slack covers that inset), and every hole pixel must be opaque
/// UI (`slack` px in from its edges).
pub fn check_composited(rgba: &[u8], width: u32, view: &AppliedView, slack: i32) -> CompositedCheck {
    let height = (rgba.len() / 4 / width.max(1) as usize) as i32;
    let alpha = |x: i32, y: i32| -> Option<u8> {
        if x < 0 || y < 0 || x >= width as i32 || y >= height {
            return None;
        }
        rgba.get((y as usize * width as usize + x as usize) * 4 + 3).copied()
    };
    let grow = |h: &PxRect, d: i32| PxRect {
        x: h.x - d,
        y: h.y - d,
        width: (h.width as i32 + 2 * d).max(0) as u32,
        height: (h.height as i32 + 2 * d).max(0) as u32,
    };
    let s = slack.max(0);
    let allowed: Vec<PxRect> = view.holes.iter().map(|h| grow(h, s)).chain(view.passive.iter().map(|h| grow(h, 1))).collect();
    let mut out = CompositedCheck::default();
    let page = view.page;
    let bbox = |b: &mut Option<PxRect>, x: i32, y: i32| {
        *b = Some(match *b {
            None => PxRect { x, y, width: 1, height: 1 },
            Some(r) => {
                let (x0, y0) = (r.x.min(x), r.y.min(y));
                let (x1, y1) = ((r.x + r.width as i32).max(x + 1), (r.y + r.height as i32).max(y + 1));
                PxRect { x: x0, y: y0, width: (x1 - x0) as u32, height: (y1 - y0) as u32 }
            }
        })
    };
    for y in page.y + s..page.y + page.height as i32 - s {
        for x in page.x + s..page.x + page.width as i32 - s {
            let Some(a) = alpha(x, y) else { continue };
            if a == 0 {
                continue;
            }
            out.ui += 1;
            if a == 255 && !allowed.iter().any(|h| h.contains(x, y)) {
                out.uncovered += 1;
                bbox(&mut out.uncovered_box, x, y);
            }
        }
    }
    for h in &view.holes {
        let inner = grow(h, -s);
        for y in inner.y..inner.y + inner.height as i32 {
            for x in inner.x..inner.x + inner.width as i32 {
                if alpha(x, y).is_some_and(|a| a < 255) {
                    out.leaks += 1;
                    bbox(&mut out.leak_box, x, y);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE: iced::Color = iced::Color::from_rgb(1.0, 0.0, 1.0);

    /// A `w` x `h` picture of the probe colour with `ui` rectangles painted grey.
    fn picture(w: u32, h: u32, ui: &[PxRect]) -> Vec<u8> {
        let mut p = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                if ui.iter().any(|r| r.contains(x, y)) {
                    p.extend([80, 80, 80, 255]);
                } else {
                    p.extend([255, 0, 255, 255]);
                }
            }
        }
        p
    }

    fn r(x: i32, y: i32, width: u32, height: u32) -> PxRect {
        PxRect { x, y, width, height }
    }

    #[test]
    fn probe_finds_ui_outside_holes() {
        let page = r(10, 10, 80, 60);
        let menu = r(30, 20, 20, 20);
        let pic = picture(100, 80, &[menu]);
        let ok = check_probe(&pic, 100, PROBE, &AppliedView { page, holes: vec![menu], visible: true, input: true, passive: vec![] }, 1, 4);
        assert_eq!((ok.ui, ok.covered, ok.loose.len()), (400, 0, 0));
        let none = check_probe(&pic, 100, PROBE, &AppliedView { page, holes: vec![], visible: true, input: true, passive: vec![] }, 1, 4);
        assert_eq!(none.covered, 400);
        assert_eq!(none.covered_box, Some(menu));
        // A blended column on the page's own edge is not UI.
        let edge = picture(100, 80, &[r(10, 10, 1, 60)]);
        assert_eq!(check_probe(&edge, 100, PROBE, &AppliedView { page, holes: vec![], visible: true, input: true, passive: vec![] }, 1, 4).covered, 0);
        // A hole cut short: the card's last rows are under the page.
        let short = check_probe(&pic, 100, PROBE, &AppliedView { page, holes: vec![r(30, 20, 20, 15)], visible: true, input: true, passive: vec![] }, 1, 4);
        assert_eq!(short.covered, 4 * 20);
        // A hole far larger than the card: loose.
        let big = check_probe(&pic, 100, PROBE, &AppliedView { page, holes: vec![r(20, 15, 50, 40)], visible: true, input: true, passive: vec![] }, 1, 4);
        assert_eq!(big.covered, 0);
        assert_eq!(big.loose, vec![(r(20, 15, 50, 40), 20)]);
        // An edge on the page's edge is a clipped one, not loose.
        let clipped = check_probe(&pic, 100, PROBE, &AppliedView { page, holes: vec![r(10, 10, 40, 30)], visible: true, input: true, passive: vec![] }, 1, 4);
        assert!(clipped.loose.is_empty(), "{clipped:?}");
    }

    #[test]
    fn composited_check_finds_uncovered_ui_and_leaky_holes() {
        // 100 x 80 transparent picture with an opaque card (30, 20, 20 x 20) and a 50 % shadow
        // band of 4 px around it.
        let (w, h) = (100u32, 80u32);
        let mut pic = vec![0u8; (w * h * 4) as usize];
        for y in 16..44 {
            for x in 26..54 {
                let a = if (30..50).contains(&x) && (20..40).contains(&y) { 255 } else { 128 };
                pic[((y * w + x) * 4 + 3) as usize] = a;
            }
        }
        let page = r(10, 10, 80, 60);
        let view = |holes: Vec<PxRect>, passive: Vec<PxRect>| AppliedView { page, holes, visible: true, input: true, passive };
        // An input hole 3 px inside the card: nothing uncovered (slack 4), no leak.
        let ok = check_composited(&pic, w, &view(vec![r(33, 23, 14, 14)], vec![]), 4);
        assert_eq!((ok.uncovered, ok.leaks), (0, 0), "{ok:?}");
        assert_eq!(ok.ui, 28 * 28);
        // No hole: the card is uncovered, unless it takes no clicks (passive).
        assert_eq!(check_composited(&pic, w, &view(vec![], vec![]), 1).uncovered, 20 * 20);
        assert_eq!(check_composited(&pic, w, &view(vec![], vec![r(30, 20, 20, 20)]), 1).uncovered, 0);
        // A hole over the shadow (plan ①'s grown hole): it leaks.
        let leak = check_composited(&pic, w, &view(vec![r(26, 16, 28, 28)], vec![]), 1);
        assert!(leak.leaks > 0, "{leak:?}");
    }

    #[test]
    fn shadow_reach() {
        let s = iced::Shadow { color: iced::Color::BLACK, offset: Vector::new(0.0, 8.0), blur_radius: 24.0 };
        let g = grown(Rectangle::new(iced::Point::new(100.0, 100.0), Size::new(50.0, 20.0)), reach(s));
        assert_eq!(g, Rectangle::new(iced::Point::new(76.0, 76.0), Size::new(98.0, 76.0)));
    }

    /// A laid out widget tree node at `(x, y)` (relative to its parent).
    fn node(x: f32, y: f32, w: f32, h: f32, children: Vec<Tree>) -> Tree {
        let mut t = Tree::empty();
        t.translation = Vector::new(x, y);
        t.size = Size::new(w, h);
        t.children = children;
        t
    }

    fn holes_of(t: &Tree) -> Vec<Rectangle> {
        let mut out = Vec::new();
        layer_holes(Layout::new(t.size).move_to(iced::Point::new(t.translation.x, t.translation.y)), t, &mut out);
        out
    }

    #[test]
    fn layer_holes_find_cards_not_backdrops() {
        // stack![backdrop, pin(card).x(..).y(..)] over a 1000 x 800 window.
        let card = node(600.0, 200.0, 180.0, 120.0, vec![node(4.0, 4.0, 172.0, 112.0, vec![])]);
        let menu = node(0.0, 0.0, 1000.0, 800.0, vec![
            node(0.0, 0.0, 1000.0, 800.0, vec![node(0.0, 0.0, 1000.0, 800.0, vec![])]),
            node(0.0, 0.0, 1000.0, 800.0, vec![card]),
        ]);
        assert_eq!(holes_of(&menu), vec![Rectangle::new(iced::Point::new(600.0, 200.0), Size::new(180.0, 120.0))]);
        // A pin below the title bar (not the whole layer) only places its card.
        let pinned = node(0.0, 0.0, 1000.0, 800.0, vec![node(0.0, 40.0, 1000.0, 760.0, vec![
            node(20.0, 0.0, 200.0, 100.0, vec![node(4.0, 4.0, 192.0, 92.0, vec![])]),
        ])]);
        assert_eq!(holes_of(&pinned), vec![Rectangle::new(iced::Point::new(20.0, 40.0), Size::new(200.0, 100.0))]);
        // Toasts: an aligned column of cards, each its own hole (not the gap between them).
        let toasts = node(0.0, 0.0, 1000.0, 800.0, vec![node(600.0, 500.0, 300.0, 108.0, vec![
            node(0.0, 0.0, 300.0, 50.0, vec![node(0.0, 0.0, 300.0, 50.0, vec![])]),
            node(0.0, 58.0, 300.0, 50.0, vec![node(0.0, 0.0, 300.0, 50.0, vec![])]),
        ])]);
        assert_eq!(holes_of(&toasts).len(), 2);
        // Nothing shown (`space()`): no hole.
        assert!(holes_of(&node(0.0, 0.0, 1000.0, 800.0, vec![])).is_empty());
    }
}
