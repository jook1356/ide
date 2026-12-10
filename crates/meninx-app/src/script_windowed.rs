//! App script steps for windowed browsers (spike, `MENINX_BROWSER_WINDOWED=1`,
//! `meninx_web::WindowedHost`): `MENINX_APP_SCRIPT_ONLY=windowed`. A browser tab as a native child
//! window, checked on composite captures (`w_*.png`: iced's `window::screenshot` with each shown
//! browser window captured from itself and copied in where the OS shows it,
//! `meninx_web::testing::composite_windowed_pages`; no screen copy): the page placed over its pane,
//! the composite unchanged with another window over the app and with the app partly off screen,
//! the item menu, the open-items pop-over and a toast cut out of it, a dialog freezing it into a
//! dimmed snapshot, a second tab hiding it, the hidden tab still captured over CDP, a resize, F12
//! posted to the page's own input window reaching the app (DevTools open). A child module of
//! `script.rs`: it uses the script's helpers.

use super::*;
use super::browser_steps::BStep;
use crate::detail::DetailMsg;
use crate::item_menu::ItemMenu;
use crate::pc::Pc;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub(super) enum WStep {
    /// Write the fixture page (`windowed-fixture.html`; `true`: the second tab's,
    /// `windowed-second.html`) into the data dir; `$URL` is its address.
    WriteFixture(bool),
    /// The shown browser tab is windowed and its browser exists.
    WaitWindowed(u64),
    /// A capture of the app window as it is on screen, `win_<name>.png` (a screen copy: only to
    /// show what other windows do to it).
    RealShot(&'static str),
    /// The last real capture shows the covering window ([`WStep::Cover`]) at its centre.
    ExpectRealCover,
    /// Keep the last (composite) screenshot under this name.
    Keep(&'static str),
    /// The last screenshot equals the kept one: at most this share (‰) of all pixels differs, and
    /// none inside the windowed page.
    ExpectSameAs(&'static str, u32),
    /// The last screenshot has exactly this many shown windowed pages, each composited.
    ExpectPages(usize),
    /// A dialog is over `n` windowed page(s): with holes (plan ①) they froze (no page in the
    /// composite); composited (plan ②) they stay shown and live with their windows disabled
    /// (every click goes to the app) and composited in.
    ExpectBlocked(usize),
    /// The shown page sits over its widget's rectangle (±1 px).
    ExpectPlaced,
    /// The shown page shows `rgb` (±40) at this offset (logical px) from its top-left corner
    /// (negative: from the right / bottom edge).
    ExpectPageColor(f32, f32, [u8; 3]),
    /// This point (window logical coordinates) lies on the shown page and the page's window
    /// region leaves it to the app (a hole: the app's UI drawn over the page shows there); the
    /// composite pixel there is not one of the fixture page's colours.
    ExpectHoleAt(f32, f32),
    /// The shown page's window region has holes (`true`) or none (`false`).
    ExpectHoles(bool),
    /// Put a plain window of another "program" (magenta) over the page and part of the app, or
    /// close it.
    Cover(bool),
    /// Move the app window to this screen position (logical px; negative: partly off screen).
    MoveWindow(f32, f32),
    /// Wait until the shown page's window really shows `rgb` (±40) at this offset (logical px)
    /// from its top-left corner: the page text can be read over CDP before its first frame
    /// reaches the window.
    WaitPainted(f32, f32, [u8; 3], u64),
    /// Open the item menu of the shown browser tab at this point (window coordinates, over the
    /// page).
    ItemMenuAt(f32, f32),
    CloseItemMenu,
    /// Show a toast.
    Toast,
    /// Open / close the "open items" pop-over (an iced overlay over the page).
    ToggleOpenItems,
    /// Open / close a dialog (빠른 열기).
    QuickOpen,
    CloseModal,
    /// Show the first opened browser tab (`$TAB`) again.
    ShowFirstTab,
    /// Resize the app window.
    Resize(f32, f32),
    /// Post F12 to the shown page's own input window (the app-shortcut path).
    PostF12,
    /// Write the manual check page (`script_windowed_manual.html`); `$URL` is its address.
    WriteManual,
    /// Wait until the shown page's title is this (the manual page's Done button).
    WaitTitle(&'static str, u64),
    /// Log the whole answer of browser call `n` (the manual page's event log).
    LogReply(u64),
    /// Remember the shown browser tab as the second tab (for `Stress`).
    SaveSecond,
    /// `n` quick changes, one per script tick (50 ms) and some in bursts: dialog open / close,
    /// tab switches, the item menu, window resizes; ends on the first tab, no dialog, no menu,
    /// 1440 x 880. Checks that the app thread never stalled (no tick gap over 1.5 s).
    Stress(u32),
    /// The first tab's browser window is shown exactly where the frame asked, unclipped, every
    /// other windowed tab hidden, and the composite of the `Shot` before shows the live fixture (bright red tiles).
    CheckLive(&'static str),
    /// Under a dialog: the first tab's window is hidden and the composite shows its dimmed
    /// snapshot (dark red tiles, not a blank pane).
    CheckFrozen(&'static str),
    /// The first tab's browser window is a child of the detail window (`true`) or of the app
    /// window (`false`) as the OS has it, and shown (`Some(true)`), hidden (`Some(false)`) or
    /// either; its browser is alive.
    WaitParent(bool, Option<bool>, u64),
    /// A dialog the detail window shows (the definition picker, `Modal::DefPicker`).
    DetailDialog,
    /// Log where the first tab's browser window is (no check).
    LogPage(&'static str),
    /// The first tab's DevTools are windowed, their browser window a child of this window as
    /// the OS has it, shown (`Some(true)`: and painted, many colours in their own window's
    /// picture), hidden (`Some(false)`) or either; the page's browser is alive.
    DevToolsIn(DtWin, Option<bool>, u64),
    /// Close the first tab's DevTools window as its close button does.
    CloseDevToolsWindow,
    /// Start (`true`) or stop recording every state change of the browser windows
    /// (`meninx_web::testing::record_windowed_states`).
    Record(bool),
    /// Since `Record(true)`: no browser window was ever shown where the app had not placed it
    /// (a new page, DevTools, a page moved to another window, before its first placement:
    /// CEF shows a new browser window itself, at its creation rectangle).
    ExpectNoFlash(&'static str),
    /// Quit like the app's own quit (`Message::ExitApp`): the detail window's pages move back
    /// to the app window first, then the app exits (the script ends with it).
    QuitApp,
    /// The session's agent shows canvas `id` (`meninx_canvas`, kind `url`: the fixture page),
    /// as the server hands it over, with the settings that put a new canvas in the first detail
    /// window quietly (`kind_places.canvas` = that window, `no_raise`).
    AgentCanvas(&'static str),
    /// Canvas `id`'s tab is the detail window's shown tab and its browser window is a child of
    /// that window, shown, as the OS has it: with nothing else done (no click on the tab).
    WaitCanvasShown(&'static str, u64),
    /// Canvas `id` (fresh) and no tick for `ms`: the app redraws only as it does for a person
    /// (no 50 ms tick redrawing every window); then canvas `id`'s browser window must be a
    /// child of the detail window, shown, checked once.
    QuietCanvas(&'static str, u64),
    /// Move the first detail window to this position (logical px of the window's current
    /// monitor, as `iced::window::move_to` takes it) and maximise it (`true`) or not.
    PlaceDetail(f32, f32, bool),
    /// Log the detail window's position, size and DPI.
    LogDetail(&'static str),
}

/// A windowed view's state as a step asks for it: `shown` true, shown and taking input; false
/// (under a dialog), hidden, or with the composited UI (plan ②) shown under it but disabled.
fn shown_as(s: &meninx_web::WindowedState, shown: bool) -> bool {
    if shown { s.visible && (s.enabled || !meninx_web::composite()) } else { !s.visible || (meninx_web::composite() && !s.enabled) }
}

/// Where windowed DevTools are ([`WStep::DevToolsIn`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DtWin {
    App,
    Detail,
    /// A window of their own.
    Own,
}

const FIXTURE: &str = r#"<!doctype html><meta charset="utf-8"><title>windowed fixture</title>
<style>body{font:14px sans-serif;margin:0;background:#fff}#bar{height:40px;background:#0a7d32;color:#fff;padding:8px}
.g{display:grid;grid-template-columns:repeat(4,1fr);gap:8px;padding:8px}.c{height:90px;background:#e33;color:#fff;padding:6px}
.c:nth-child(2n){background:#33e}</style>
<div id="bar">windowed fixture <select id="sel"><option>one</option><option>two</option></select>
<input id="t" placeholder="한글"></div>
<div class="g">
<div class="c" draggable="true">A</div><div class="c" draggable="true">B</div><div class="c">C</div><div class="c">D</div>
<div class="c">E</div><div class="c">F</div><div class="c">G</div><div class="c">H</div>
<div class="c">I</div><div class="c">J</div><div class="c">K</div><div class="c">L</div>
</div><p id="out">ready</p>"#;

/// `MENINX_APP_SCRIPT_ONLY=windowed-manual`: opens the manual check page in a windowed tab and
/// waits (up to 30 min) until a person ran its checks with the real mouse and keyboard (drag and
/// drop, a file from Explorer, `<select>`, the context menu, the file chooser, alert / confirm /
/// prompt, Korean IME, app shortcuts) and pressed Done; then logs the page's event log. The
/// script itself sends no input.
pub(super) fn steps_manual() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab};
    use Step::*;
    use WStep::*;
    let t = 20_000;
    let mut s = startup();
    s.extend([
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed manual" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        w(WriteManual),
        b(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(1, true, "\"tab\":\"tab-", t)),
        b(SaveTab(1)),
        w(WaitWindowed(t)),
        Log("MANUAL: run the checks on the page, then press Done (30 min at most)"),
        w(WaitTitle("MANUAL DONE", 30 * 60_000)),
        b(Call(2, "meninx_browser_act", r#"{"tab":"$TAB","action":"evaluate","expression":"JSON.stringify(window.__log)","origin":"file://"}"#)),
        b(Expect(2, true, "", t)),
        w(LogReply(2)),
    ]);
    s.extend(shutdown());
    s
}

fn startup() -> Vec<Step> {
    use Step::*;
    vec![
        Log("--- startup (windowed browsers only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
    ]
}

fn shutdown() -> Vec<Step> {
    use Step::*;
    vec![
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]
}

pub(super) fn steps_only() -> Vec<Step> {
    let mut s = startup();
    s.extend(steps());
    s.extend(flash_steps());
    // Focus, activation, mouse buttons, drag and drop (`script_windowed_input.rs`).
    s.extend(super::input_steps::steps());
    s.extend(detail_steps());
    s.extend(devtools_steps());
    // Every overlay over the windowed page is cut out of it (`script_overlays.rs`).
    s.extend(super::overlay_steps::steps());
    s.extend(quit_with_devtools_window());
    s
}

/// `MENINX_APP_SCRIPT_ONLY=windowed-create`: startup, the fixture tab, the creation flash
/// checks ([`flash_steps`]), server stop.
pub(super) fn steps_create_only() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab};
    use Step::{FillNew, MarkP2, Submit, WaitCreated, WaitText};
    use WStep::*;
    let t = 20_000;
    let mut s = startup();
    s.extend([
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed create" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        w(WriteFixture(false)),
        b(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(1, true, "\"tab\":\"tab-", t)),
        b(SaveTab(1)),
        w(WaitWindowed(t)),
        w(WaitPainted(3.0, 3.0, GREEN, t)),
    ]);
    s.extend(flash_steps());
    s.extend(shutdown());
    s
}

/// Creation flash (`docs/windowed-browser.md`, "CEF shows windows itself"): every state of
/// every browser window is recorded from the OS (a hook on CEF's UI thread) while new tabs
/// open (shown, under a dialog), DevTools open docked and in their own window, and a new tab
/// and DevTools open in the detail window; no browser window may ever be on screen where the
/// app had not placed it (the first frame of a new tab at the window's top-left corner). Starts
/// and ends with the first tab shown in the app window, no DevTools.
fn flash_steps() -> Vec<Step> {
    use super::browser_steps::DtAct;
    use super::detail_window_steps::PStep;
    use crate::detail_window::WinMsg;
    use crate::ui_state::DevToolsDock::{Bottom, Window};
    use BStep::{Call, DevTools, Expect, WaitDevTools};
    use DtWin::{App as InApp, Detail, Own};
    use Step::{App as A, Log, Wait};
    use WStep::*;
    let t = 20_000;
    let pop = Step::Pop;
    let open = |n: u64| [b(Call(n, "meninx_browser_open", r#"{"url":"$URL"}"#)), b(Expect(n, true, "\"tab\":\"tab-", t))];
    let mut s = vec![
        Log("--- creation flash: new tabs, DevTools, the detail window (window states from the OS)"),
        w(ShowFirstTab),
        b(DevTools(DtAct::Close)),
        b(WaitDevTools(None, t)),
        w(Record(true)),
        w(WriteFixture(true)),
    ];
    for n in [70, 71] {
        s.extend(open(n));
        s.extend([Wait(1_500), w(ShowFirstTab), Wait(500)]);
    }
    // Opened under a dialog: hidden until the dialog closes.
    s.push(w(QuickOpen));
    s.push(Wait(300));
    s.extend(open(72));
    s.extend([
        Wait(1_500),
        w(CloseModal),
        Wait(800),
        w(ShowFirstTab),
        Wait(500),
        b(DevTools(DtAct::Dock(Bottom))),
        b(WaitDevTools(Some(Bottom), t)),
        w(DevToolsIn(InApp, Some(true), t)),
        Wait(800),
        b(DevTools(DtAct::Close)),
        b(WaitDevTools(None, t)),
        b(DevTools(DtAct::Dock(Window))),
        w(DevToolsIn(Own, Some(true), t)),
        Wait(800),
        b(DevTools(DtAct::Close)),
        b(WaitDevTools(None, t)),
        A(Message::DetailWindow(WinMsg::Popout)),
        pop(PStep::WaitWindows(1, 10_000)),
        w(WaitParent(true, Some(true), t)),
        Wait(800),
    ]);
    s.extend(open(73));
    s.extend([
        Wait(1_500),
        w(ShowFirstTab),
        Wait(500),
        b(DevTools(DtAct::Dock(Bottom))),
        w(DevToolsIn(Detail, Some(true), t)),
        Wait(800),
        b(DevTools(DtAct::Close)),
        b(WaitDevTools(None, t)),
        A(Message::DetailWindow(WinMsg::Merge(None))),
        pop(PStep::WaitWindows(0, 5_000)),
        w(WaitParent(false, Some(true), t)),
        Wait(800),
        w(ExpectNoFlash("creation")),
        w(Record(false)),
    ]);
    s
}

/// `MENINX_APP_SCRIPT_ONLY=windowed-detail`: startup, the fixture tab, the detail window
/// checks and quitting with the detail window open.
pub(super) fn steps_detail_only() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab};
    use Step::{FillNew, MarkP2, Submit, WaitCreated, WaitText};
    use WStep::*;
    let t = 20_000;
    let mut s = startup();
    s.extend([
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        w(WriteFixture(false)),
        b(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(1, true, "\"tab\":\"tab-", t)),
        b(SaveTab(1)),
        w(WaitWindowed(t)),
        w(WaitPainted(3.0, 3.0, GREEN, t)),
        // As the windowed checks leave it: the tab's DevTools docked (F12 in the app window).
        w(LogPage("before F12 in the app window")),
        w(PostF12),
        w(LogPage("after F12 in the app window")),
        b(BStep::WaitDevTools(Some(crate::ui_state::DevToolsDock::Bottom), t)),
    ]);
    s.extend(detail_steps());
    s.extend(quit_with_detail());
    s
}

/// `MENINX_APP_SCRIPT_ONLY=windowed-canvas`: startup, the fixture tab moved into the detail
/// window, then canvases the agent shows there quietly (`no_raise`): each new one must show
/// at once, with no click on its tab; the same id again (a reload) too.
pub(super) fn steps_canvas_only() -> Vec<Step> {
    use super::detail_window_steps::PStep;
    use crate::detail_window::WinMsg;
    use BStep::{Call, Expect, SaveTab};
    use Step::{App as A, FillNew, Log, MarkP2, Submit, Wait, WaitCreated, WaitText};
    use WStep::*;
    let t = 20_000;
    let mut s = startup();
    s.extend([
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        w(WriteFixture(false)),
        b(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(1, true, "\"tab\":\"tab-", t)),
        b(SaveTab(1)),
        w(WaitWindowed(t)),
        w(WaitPainted(3.0, 3.0, GREEN, t)),
        Log("--- canvases the agent shows in the detail window (no_raise)"),
        A(Message::DetailWindow(WinMsg::Popout)),
        Step::Pop(PStep::WaitWindows(1, 10_000)),
        w(WaitParent(true, Some(true), t)),
        // As the person's: the app window's pane shows a page too.
        w(WriteFixture(true)),
        b(Call(2, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(2, true, "\"tab\":\"tab-", t)),
        Wait(1_500),
        w(AgentCanvas("cv-one")),
        w(WaitCanvasShown("cv-one", 8_000)),
        w(AgentCanvas("cv-two")),
        w(WaitCanvasShown("cv-two", 8_000)),
        // The same id again: the open tab navigates.
        w(AgentCanvas("cv-two")),
        Wait(1_000),
        w(WaitCanvasShown("cv-two", 8_000)),
        // As for a person: no script tick redrawing every window meanwhile.
        w(QuietCanvas("cv-quiet", 4_000)),
        w(WaitCanvasShown("cv-quiet", 8_000)),
        // As the person's: the detail window maximised on the monitor to the right, then on
        // the small one below (other DPIs than the app window's, when the PC has them).
        w(LogDetail("before the move")),
        w(PlaceDetail(2700.0, 100.0, true)),
        Wait(2_000),
        w(LogDetail("right monitor, maximised")),
        w(AgentCanvas("cv-three")),
        w(WaitCanvasShown("cv-three", 8_000)),
        w(PlaceDetail(800.0, 1500.0, false)),
        Wait(2_000),
        w(LogDetail("lower monitor")),
        w(AgentCanvas("cv-four")),
        w(WaitCanvasShown("cv-four", 8_000)),
        A(Message::DetailWindow(WinMsg::Merge(None))),
        Step::Pop(PStep::WaitWindows(0, 5_000)),
        Wait(800),
    ]);
    s.extend(quit_with_detail());
    s
}

/// The first tab in the detail window (`docs/detail-window.md`, windowed browsers): its browser
/// window moves under the detail window and back (`SetParent` on CEF's UI thread), the item menu
/// is cut out of it there, the detail window's dialog freezes it, F12 in it reaches the app,
/// closing the detail window moves it back to the app window first (the browser survives),
/// 앱으로 합치기 brings it back. Ends as it started: attached, the first tab shown.
fn detail_steps() -> Vec<Step> {
    use super::detail_window_steps::PStep;
    use crate::detail_window::WinMsg;
    use Step::{App as A, Log, Shot, Wait};
    use WStep::*;
    let t = 20_000;
    let pop = Step::Pop;
    let win = |m: WinMsg| A(Message::DetailWindow(m));
    vec![
        Log("--- windowed browser in the detail window: 새 창으로 분리, holes, freeze, close, merge"),
        w(LogPage("before the pop-out")),
        win(WinMsg::Popout),
        pop(PStep::WaitWindows(1, 10_000)),
        w(WaitParent(true, Some(true), t)),
        Wait(1_500),
        pop(PStep::Shot(1, "w_20_detail_window")),
        Wait(200),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(ExpectHoles(false)),
        w(ExpectPageColor(3.0, 3.0, GREEN)),
        w(ExpectPageColor(40.0, 110.0, RED)),
        w(CheckLive("20_detail_window")),
        // F12 pressed in the page (posted to its input window) reaches the app through the
        // detail window, its parent now: the tab's docked DevTools (opened before) close.
        w(LogPage("before F12 in the detail window")),
        w(PostF12),
        w(LogPage("after F12 in the detail window")),
        b(BStep::WaitDevTools(None, t)),
        // The app window shows no page any more.
        Shot("w_21_app_without_page"),
        w(ExpectPages(0)),
        // The item menu in the detail window: cut out of the page there, not in the app window.
        w(ItemMenuAt(300.0, 220.0)),
        Wait(500),
        pop(PStep::Shot(1, "w_22_detail_item_menu")),
        Wait(200),
        w(ExpectHoles(true)),
        w(ExpectHoleAt(320.0, 235.0)),
        w(CloseItemMenu),
        Wait(400),
        pop(PStep::Shot(1, "w_23_detail_menu_closed")),
        Wait(200),
        w(ExpectHoles(false)),
        // A dialog of the detail window: the page freezes into its dimmed snapshot there.
        w(DetailDialog),
        Wait(800),
        pop(PStep::Shot(1, "w_24_detail_dialog")),
        Wait(200),
        w(ExpectBlocked(1)),
        w(CheckFrozen("24_detail_dialog")),
        w(CloseModal),
        Wait(800),
        pop(PStep::Shot(1, "w_25_detail_dialog_closed")),
        Wait(200),
        w(ExpectPages(1)),
        w(CheckLive("25_detail_dialog_closed")),
        // Closing the detail window (detail toggle): the page goes back to the app window,
        // hidden, its browser alive; showing the window again puts it back there.
        Log("--- close the detail window with the page in it"),
        A(Message::ToggleDetail),
        pop(PStep::WaitWindows(0, 5_000)),
        w(WaitParent(false, Some(false), t)),
        Wait(500),
        Shot("w_26_detail_closed"),
        w(ExpectPages(0)),
        A(Message::ToggleDetail),
        pop(PStep::WaitWindows(1, 10_000)),
        w(WaitParent(true, Some(true), t)),
        Wait(1_500),
        pop(PStep::Shot(1, "w_27_detail_reopened")),
        Wait(200),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(ExpectPageColor(40.0, 110.0, RED)),
        // 앱으로 합치기: back into the app window.
        Log("--- 앱으로 합치기 with the page"),
        win(WinMsg::Merge(None)),
        pop(PStep::WaitWindows(0, 5_000)),
        w(WaitParent(false, Some(true), t)),
        Wait(1_000),
        Shot("w_28_merged"),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(ExpectPageColor(3.0, 3.0, GREEN)),
        w(CheckLive("28_merged")),
    ]
}

/// Windowed DevTools (`docs/browser-devtools.md`): CEF's own DevTools in a child window, opened
/// and closed a few times, opened under a dialog (hidden until it closes), docked below and right, in a window of their own (it stays: CEF's
/// GPU process does not crash), back, closed with their window's close button; then with the
/// page in the detail window: docked there, into a window of their own and back, the detail
/// window closed (they wait hidden in the app window) and reopened, merged back. Ends with the
/// first tab shown in the app window, its DevTools closed.
fn devtools_steps() -> Vec<Step> {
    use super::browser_steps::DtAct;
    use super::detail_window_steps::PStep;
    use crate::detail_window::WinMsg;
    use crate::ui_state::DevToolsDock::{Bottom, Right, Window};
    use BStep::{DevTools, WaitDevTools};
    use DtWin::{App as InApp, Detail, Own};
    use Step::{App as A, Log, Shot, Wait};
    use WStep::*;
    let t = 20_000;
    let pop = Step::Pop;
    let mut s = vec![
        Log("--- windowed DevTools: open / close, below, right, own window, close button"),
        w(ShowFirstTab),
        b(DevTools(DtAct::Close)),
        b(WaitDevTools(None, t)),
    ];
    for _ in 0..3 {
        s.extend([
            b(DevTools(DtAct::Dock(Bottom))),
            b(WaitDevTools(Some(Bottom), t)),
            w(DevToolsIn(InApp, Some(true), t)),
            b(DevTools(DtAct::Close)),
            b(WaitDevTools(None, t)),
        ]);
    }
    s.extend([
        // Opened under a dialog: hidden (CEF shows its DevTools window itself; nothing is
        // left over the dialog), or composited (plan ②) shown under it and disabled; shown and
        // enabled once the dialog closes.
        w(QuickOpen),
        Wait(300),
        b(DevTools(DtAct::Dock(Bottom))),
        Wait(1_500),
        w(DevToolsIn(InApp, Some(false), t)),
        w(CloseModal),
        b(WaitDevTools(Some(Bottom), t)),
        w(DevToolsIn(InApp, Some(true), t)),
        Wait(300),
        Shot("w_30_devtools_bottom"),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(ExpectPageColor(3.0, 3.0, GREEN)),
        b(DevTools(DtAct::Dock(Right))),
        b(WaitDevTools(Some(Right), t)),
        w(DevToolsIn(InApp, Some(true), t)),
        Wait(300),
        Shot("w_31_devtools_right"),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        b(DevTools(DtAct::Dock(Window))),
        b(WaitDevTools(Some(Window), t)),
        w(DevToolsIn(Own, Some(true), t)),
        // The window stays and keeps painting (CEF's DevTools next to off-screen views once
        // crashed CEF's GPU process until CEF ended the app).
        Wait(3_000),
        w(DevToolsIn(Own, Some(true), t)),
        Shot("w_32_devtools_window_app"),
        w(ExpectPages(1)),
        w(CheckLive("32_devtools_window_app")),
        b(DevTools(DtAct::Dock(Bottom))),
        b(WaitDevTools(Some(Bottom), t)),
        w(DevToolsIn(InApp, Some(true), t)),
        b(DevTools(DtAct::Dock(Window))),
        w(DevToolsIn(Own, Some(true), t)),
        w(CloseDevToolsWindow),
        b(WaitDevTools(None, t)),
        w(WaitParent(false, Some(true), t)),
        Log("--- windowed DevTools with the page in the detail window"),
        b(DevTools(DtAct::Dock(Bottom))),
        w(DevToolsIn(InApp, Some(true), t)),
        A(Message::DetailWindow(WinMsg::Popout)),
        pop(PStep::WaitWindows(1, 10_000)),
        w(WaitParent(true, Some(true), t)),
        w(DevToolsIn(Detail, Some(true), t)),
        Wait(800),
        pop(PStep::Shot(1, "w_33_detail_devtools")),
        Wait(200),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(ExpectPageColor(3.0, 3.0, GREEN)),
        b(DevTools(DtAct::Dock(Window))),
        w(DevToolsIn(Own, Some(true), t)),
        b(DevTools(DtAct::Dock(Right))),
        w(DevToolsIn(Detail, Some(true), t)),
        // The detail window closes: page and DevTools wait hidden in the app window.
        A(Message::ToggleDetail),
        pop(PStep::WaitWindows(0, 5_000)),
        w(WaitParent(false, Some(false), t)),
        w(DevToolsIn(InApp, Some(false), t)),
        A(Message::ToggleDetail),
        pop(PStep::WaitWindows(1, 10_000)),
        w(WaitParent(true, Some(true), t)),
        w(DevToolsIn(Detail, Some(true), t)),
        A(Message::DetailWindow(WinMsg::Merge(None))),
        pop(PStep::WaitWindows(0, 5_000)),
        w(WaitParent(false, Some(true), t)),
        w(DevToolsIn(InApp, Some(true), t)),
        Wait(800),
        Shot("w_34_devtools_merged"),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(CheckLive("34_devtools_merged")),
        b(DevTools(DtAct::Key)),
        b(WaitDevTools(None, t)),
    ]);
    s
}

/// Quit the app with the page in the detail window and its DevTools in a window of their own:
/// both browser windows move to the app window before the windows close, and the app exits.
fn quit_with_devtools_window() -> Vec<Step> {
    use super::browser_steps::DtAct;
    use crate::ui_state::DevToolsDock::Window;
    use BStep::{DevTools, WaitDevTools};
    use WStep::*;
    let mut s = vec![
        Step::Log("--- quit with DevTools in a window of their own"),
        b(DevTools(DtAct::Dock(Window))),
        b(WaitDevTools(Some(Window), 20_000)),
        w(DevToolsIn(DtWin::Own, Some(true), 20_000)),
    ];
    s.extend(quit_with_detail());
    s
}

/// `MENINX_APP_SCRIPT_ONLY=windowed-devtools`: startup, the fixture tab, the windowed DevTools
/// checks and quitting with the page in the detail window and the DevTools in their own window.
pub(super) fn steps_devtools_only() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab};
    use Step::{FillNew, MarkP2, Submit, WaitCreated, WaitText};
    use WStep::*;
    let t = 20_000;
    let mut s = startup();
    s.extend([
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed devtools" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        w(WriteFixture(false)),
        b(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(1, true, "\"tab\":\"tab-", t)),
        b(SaveTab(1)),
        w(WaitWindowed(t)),
        w(WaitPainted(3.0, 3.0, GREEN, t)),
    ]);
    s.extend(devtools_steps());
    s.extend(quit_with_devtools_window());
    s
}

/// Quit the app with the page in the detail window (`docs/detail-window.md`, Quitting): its
/// browser window moves back to the app window before the windows close, and the app exits
/// (the run script checks the process ends in time). The server is stopped first, from the
/// settings page; the page stays open in the detail window until then.
fn quit_with_detail() -> Vec<Step> {
    use super::detail_window_steps::PStep;
    use crate::detail_window::WinMsg;
    use Step::{App as A, AskStopServer, ConfirmStopServer, GoPage, Log, WaitDaemonGone, WaitDisconnected};
    use WStep::*;
    vec![
        Log("--- quit with the page in the detail window"),
        A(Message::DetailWindow(WinMsg::Popout)),
        Step::Pop(PStep::WaitWindows(1, 10_000)),
        w(WaitParent(true, Some(true), 20_000)),
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        w(LogPage("after the server stop")),
        w(QuitApp),
    ]
}

fn w(x: WStep) -> Step {
    Step::Windowed(x)
}

fn b(x: BStep) -> Step {
    Step::Browser(x)
}

fn steps() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab, WaitDevTools};
    use Step::{ExpectDarker, FillNew, GoPage, Log, MarkP2, Shot, Submit, Wait, WaitCreated, WaitText};
    use WStep::*;
    let t = 20_000;
    vec![
        Log("--- windowed browser: placement, composite captures, cut-outs, freeze, hide, CDP, keys"),
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        w(WriteFixture(false)),
        b(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(1, true, "\"tab\":\"tab-", t)),
        b(SaveTab(1)),
        w(WaitWindowed(t)),
        b(Call(2, "meninx_browser_read", r#"{"tab":"$TAB","what":"text","max_chars":2000,"origin":"file://"}"#)),
        b(Expect(2, true, "ready", t)),
        w(WaitPainted(3.0, 3.0, GREEN, t)),
        // The new session settles first (worktrees, history, the PR status notice): the
        // covered / off-screen composites are compared with this one.
        Wait(2_500),
        Shot("w_01_tab"),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(ExpectHoles(false)),
        w(ExpectPageColor(3.0, 3.0, GREEN)),
        w(ExpectPageColor(40.0, 110.0, RED)),
        w(Keep("tab")),
        // Another window over the app: the screen shows it, the composite does not.
        w(Cover(true)),
        Wait(700),
        w(RealShot("01b_covered_screen")),
        w(ExpectRealCover),
        Shot("w_01b_covered"),
        w(ExpectSameAs("tab", 5)),
        w(Cover(false)),
        // The app partly off screen (left of the leftmost monitor): the composite is the same.
        w(MoveWindow(-500.0, 60.0)),
        Wait(900),
        Shot("w_01c_off_screen"),
        w(ExpectPages(1)),
        w(ExpectSameAs("tab", 5)),
        w(MoveWindow(60.0, 60.0)),
        Wait(900),
        // CDP on the shown windowed page: input inside the browser, a screenshot.
        b(Call(3, "meninx_browser_act", r##"{"tab":"$TAB","action":"type","selector":"#t","text":"한글 ok","origin":"file://"}"##)),
        b(Expect(3, true, "typed", t)),
        b(Call(4, "meninx_browser_screenshot", r#"{"tab":"$TAB","origin":"file://"}"#)),
        b(Expect(4, true, "\"data\":\"iVBOR", t)),
        // The item menu over the page: its rectangle is cut out of the browser window.
        w(ItemMenuAt(800.0, 200.0)),
        Wait(500),
        Shot("w_02_item_menu"),
        w(ExpectHoles(true)),
        w(ExpectHoleAt(820.0, 215.0)),
        w(CloseItemMenu),
        Wait(300),
        Shot("w_03_menu_closed"),
        w(ExpectHoles(false)),
        w(ExpectPageColor(40.0, 110.0, RED)),
        w(Toast),
        Wait(500),
        Shot("w_04_toast"),
        w(ExpectHoles(true)),
        w(ToggleOpenItems),
        Wait(500),
        Shot("w_04b_open_items_popover"),
        w(ExpectHoles(true)),
        w(ToggleOpenItems),
        Wait(300),
        // A dialog's backdrop: the page freezes into a snapshot under it (the window hides).
        w(QuickOpen),
        Wait(700),
        Shot("w_05_modal"),
        w(ExpectBlocked(1)),
        ExpectDarker("w_05_modal", "w_01_tab", 0.7),
        w(CloseModal),
        Wait(700),
        Shot("w_06_modal_closed"),
        w(ExpectPages(1)),
        w(ExpectPageColor(40.0, 110.0, RED)),
        // Another page over the work page: no browser window shows (composited too: it hides
        // instead of staying live under the opaque page), back on the work page it does.
        GoPage(Page::Settings),
        Wait(700),
        Shot("w_06b_other_page"),
        w(ExpectPages(0)),
        GoPage(Page::Work),
        Wait(700),
        Shot("w_06c_work_again"),
        w(ExpectPages(1)),
        w(ExpectPageColor(40.0, 110.0, RED)),
        // A second tab: the first one hides; an agent still captures it over CDP.
        w(WriteFixture(true)),
        b(Call(5, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(5, true, "\"tab\":\"tab-", t)),
        Wait(1_000),
        w(SaveSecond),
        Shot("w_07_second_tab"),
        w(ExpectPages(1)),
        w(ExpectPageColor(-10.0, 300.0, YELLOW)),
        b(Call(6, "meninx_browser_screenshot", r#"{"tab":"$TAB","origin":"file://"}"#)),
        b(Expect(6, true, "\"data\":\"iVBOR", t)),
        b(Call(7, "meninx_browser_act", r#"{"tab":"$TAB","action":"evaluate","expression":"document.visibilityState","origin":"file://"}"#)),
        b(Expect(7, true, "", t)),
        Wait(500),
        Shot("w_08_after_hidden_capture"),
        w(ExpectPages(1)),
        w(ExpectPageColor(-10.0, 300.0, YELLOW)),
        w(ShowFirstTab),
        Wait(800),
        Shot("w_09_first_tab_again"),
        w(ExpectPages(1)),
        w(ExpectPageColor(3.0, 3.0, GREEN)),
        w(Resize(1100.0, 720.0)),
        Wait(1_000),
        Shot("w_10_resized"),
        w(ExpectPages(1)),
        w(ExpectPlaced),
        w(ExpectPageColor(3.0, 3.0, GREEN)),
        w(Resize(1440.0, 880.0)),
        Wait(800),
        // Threads (`docs/windowed-browser.md`): quick changes never wait for CEF's UI thread;
        // the newest state wins.
        Log("--- windowed browser: stress (dialogs, tab switches, menus, resizes)"),
        w(Stress(160)),
        Wait(1_200),
        // Another program's window over the app (as on a person's PC): the checks read composites.
        Shot("w_12a_stress_uncovered"),
        w(Cover(true)),
        Wait(300),
        Shot("w_12_stress_settled"),
        w(CheckLive("12_stress_settled")),
        w(QuickOpen),
        Wait(800),
        Shot("w_13_stress_modal"),
        w(CheckFrozen("13_stress_modal")),
        w(CloseModal),
        Wait(600),
        Shot("w_14_stress_modal_closed"),
        w(CheckLive("14_stress_modal_closed")),
        w(Cover(false)),
        // F12 pressed in the page (posted to its input window) opens the tab's DevTools.
        w(PostF12),
        b(WaitDevTools(Some(crate::ui_state::DevToolsDock::Bottom), t)),
        Wait(800),
        Shot("w_11_devtools_from_page_f12"),
        w(ExpectPages(1)),
        w(ExpectPlaced),
    ]
}

/// Colours of the fixture pages.
const GREEN: [u8; 3] = [0x0a, 0x7d, 0x32];
/// The canvas page `AgentCanvas` shows: all [`GREEN`].
const CANVAS_PAGE: &str = "<!doctype html><html><body style='margin:0;background:#0a7d32;height:100vh'><h1>canvas</h1></body></html>";
const RED: [u8; 3] = [0xee, 0x33, 0x33];
const BLUE: [u8; 3] = [0x33, 0x33, 0xee];
const WHITE: [u8; 3] = [0xff, 0xff, 0xff];
const YELLOW: [u8; 3] = [0xff, 0xdd, 0x00];
/// The covering test window.
const MAGENTA: [u8; 3] = [0xff, 0x00, 0xff];

/// Kept composite screenshots (`WStep::Keep`).
static KEPT: Mutex<Vec<(&'static str, iced::window::Screenshot)>> = Mutex::new(Vec::new());
/// The test window over the app and its rectangle (client px) (`WStep::Cover`).
static COVER: Mutex<Option<(meninx_web::testing::TestOccluder, meninx_web::testing::PxRect)>> = Mutex::new(None);
/// The last real capture `(width, height, rgba)` (`WStep::RealShot`).
static REAL: Mutex<Option<(u32, u32, Vec<u8>)>> = Mutex::new(None);

/// RGB at physical pixel (`x`, `y`) of an RGBA image `w` wide.
fn rgb_at(rgba: &[u8], w: u32, x: i32, y: i32) -> Option<[u8; 3]> {
    if x < 0 || y < 0 || x as u32 >= w {
        return None;
    }
    let i = (y as usize * w as usize + x as usize) * 4;
    rgba.get(i..i + 3).map(|p| [p[0], p[1], p[2]])
}

fn near(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() <= tol)
}

/// Physical pixels per logical pixel of the last screenshot.
fn shot_scale(_pc: &Pc, sc: &Script) -> f32 {
    // The screenshot's own scale: it may be of the detail window.
    sc.last_shot.as_ref().map_or(1.0, |(_, s)| s.scale_factor)
}

/// The one shown composited page of the last screenshot.
/// The shown pages of the last screenshot, not counting windowed DevTools.
/// Composited pages on screen: visible, not DevTools, and not a ghost (visible with an empty
/// region: kept painting for an agent, nothing of it shows).
fn shown_pages(sc: &Script) -> impl Iterator<Item = &meninx_web::testing::ComposedPage> {
    sc.last_pages
        .iter()
        .filter(|p| p.visible && !sc.last_devtools.contains(&p.view) && p.shown.as_ref().is_none_or(|s| !s.is_empty()))
}

fn shown_page(sc: &Script) -> Option<&meninx_web::testing::ComposedPage> {
    let mut v = shown_pages(sc);
    let first = v.next();
    if v.next().is_some() { None } else { first }
}

/// (`x`, `y`) (window physical px) is on the page's window but outside its shown parts.
fn in_hole(p: &meninx_web::testing::ComposedPage, x: i32, y: i32) -> bool {
    let (px, py, pw, ph) = p.rect;
    let (lx, ly) = (x - px, y - py);
    if lx < 0 || ly < 0 || lx >= pw as i32 || ly >= ph as i32 {
        return false;
    }
    match &p.shown {
        None => false,
        Some(parts) => !parts
            .iter()
            .any(|&(rx, ry, rw, rh)| lx >= rx && ly >= ry && lx < rx + rw as i32 && ly < ry + rh as i32),
    }
}

/// The composite-capture steps of [`run`] (see [`WStep`]).
fn run_check(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: &WStep) -> Task<Message> {
    let mut task = Task::none();
    match *st {
        WStep::ExpectRealCover => {
            let real = REAL.lock().unwrap();
            let cover = COVER.lock().unwrap().as_ref().map(|(_, r)| *r);
            let got = real.as_ref().zip(cover).and_then(|((w, _, rgba), (x, y, cw, ch))| {
                rgb_at(rgba, *w, x + cw as i32 / 2, y + ch as i32 / 2)
            });
            sc.check(
                got.is_some_and(|g| near(g, MAGENTA, 24)),
                &format!("the screen copy shows the covering window at its centre: {got:?}"),
            );
        }
        WStep::Keep(name) => match &sc.last_shot {
            Some((_, shot)) => {
                let mut kept = KEPT.lock().unwrap();
                kept.retain(|(n, _)| *n != name);
                kept.push((name, shot.clone()));
            }
            None => sc.check(false, &format!("keep {name}: no screenshot")),
        },
        WStep::ExpectSameAs(name, permille) => {
            let kept = KEPT.lock().unwrap().iter().find(|(n, _)| *n == name).map(|(_, s)| s.clone());
            let page = shown_page(sc).map(|p| p.rect);
            let msg = match (kept, sc.last_shot.as_ref()) {
                (Some(a), Some((last, b))) if a.size == b.size => {
                    let w = a.size.width as i32;
                    let (mut diff, mut in_page) = (0u64, 0u64);
                    for (i, (pa, pb)) in a.rgba.as_chunks::<4>().0.iter().zip(b.rgba.as_chunks::<4>().0).enumerate() {
                        if pa[..3].iter().zip(&pb[..3]).any(|(x, y)| (*x as i32 - *y as i32).abs() > 24) {
                            diff += 1;
                            let (x, y) = (i as i32 % w, i as i32 / w);
                            if page.is_some_and(|(px, py, pw, ph)| {
                                x >= px && y >= py && x < px + pw as i32 && y < py + ph as i32
                            }) {
                                in_page += 1;
                            }
                        }
                    }
                    let total = (a.size.width as u64 * a.size.height as u64).max(1);
                    Some((
                        diff * 1000 <= total * permille as u64 && in_page == 0,
                        format!("{last} equals {name}: {diff} of {total} px differ, {in_page} on the page {page:?}"),
                    ))
                }
                (Some(a), Some((last, b))) => {
                    Some((false, format!("{last} ({:?}) and {name} ({:?}) differ in size", b.size, a.size)))
                }
                _ => None,
            };
            let (ok, msg) = msg.unwrap_or((false, format!("compare with {name}: a screenshot is missing")));
            sc.check(ok, &msg);
        }
        WStep::ExpectPages(n) => {
            let shown: Vec<_> = shown_pages(sc).collect();
            let ok = shown.iter().all(|p| p.error.is_none() && p.page_px > 0);
            sc.check(
                shown.len() == n && ok,
                &format!("{n} windowed page(s) composited: {} shown, all with pixels: {ok}", shown.len()),
            );
        }
        WStep::ExpectBlocked(n) => {
            let shown: Vec<_> = shown_pages(sc).collect();
            if meninx_web::composite() {
                let views: Vec<_> = [pc.win.hwnd, pc.detail_win().hwnd]
                    .into_iter()
                    .flatten()
                    .flat_map(meninx_web::applied_holes)
                    .filter(|v| v.visible)
                    .collect();
                // Every shown page of the app takes no input (a dialog in one window covers the
                // pages of both); `n` of them are in the captured window.
                let blocked = views.iter().filter(|v| !v.input).count();
                let ok = shown.iter().all(|p| p.error.is_none() && p.page_px > 0);
                sc.check(
                    shown.len() == n && ok && blocked == views.len() && views.len() >= n,
                    &format!("a dialog over {n} live page(s), composited: {} shown (pixels: {ok}), {blocked} of {} disabled", shown.len(), views.len()),
                );
            } else {
                sc.check(shown.is_empty(), &format!("a dialog froze the page(s): {} shown", shown.len()));
            }
        }
        WStep::ExpectPlaced => {
            let bounds = app.shown_browser().and_then(|id| app.browser_view_of(id)).and_then(|v| v.last_bounds());
            let scale = shot_scale(pc, sc);
            // The pixels whose centres lie inside the bounds (`meninx_web`'s `PhysRect::of`).
            let want = bounds.map(|b| {
                let e = |v: f32| (v * scale - 0.5).ceil() as i32;
                let (x0, y0, x1, y1) = (e(b.x), e(b.y), e(b.x + b.width), e(b.y + b.height));
                (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
            });
            let got = shown_page(sc).map(|p| p.rect);
            let ok = match (want, got) {
                (Some(a), Some(b)) => {
                    (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1 && a.2.abs_diff(b.2) <= 1 && a.3.abs_diff(b.3) <= 1
                }
                _ => false,
            };
            sc.check(ok, &format!("the page window {got:?} sits over its widget {want:?}"));
        }
        WStep::ExpectPageColor(dx, dy, want) => {
            let scale = shot_scale(pc, sc);
            let got = shown_page(sc).zip(sc.last_shot.as_ref()).and_then(|(p, (_, shot))| {
                let (px, py, pw, ph) = p.rect;
                let at = |o: f32, origin: i32, len: u32| {
                    if o < 0.0 { origin + len as i32 + (o * scale) as i32 } else { origin + (o * scale) as i32 }
                };
                rgb_at(&shot.rgba, shot.size.width, at(dx, px, pw), at(dy, py, ph))
            });
            sc.check(
                got.is_some_and(|g| near(g, want, 40)),
                &format!("the page shows {want:?} at ({dx}, {dy}) from its corner: {got:?}"),
            );
        }
        WStep::ExpectHoleAt(x, y) => {
            let scale = shot_scale(pc, sc);
            let (px, py) = ((x * scale) as i32, (y * scale) as i32);
            let r = shown_page(sc)
                .zip(sc.last_shot.as_ref())
                .map(|(p, (_, shot))| (in_hole(p, px, py), rgb_at(&shot.rgba, shot.size.width, px, py)));
            let ok = r.is_some_and(|(hole, c)| {
                hole && c.is_some_and(|c| ![GREEN, RED, BLUE, WHITE].iter().any(|f| near(c, *f, 40)))
            });
            sc.check(ok, &format!("({x}, {y}) is a hole in the page showing the app: (hole, pixel) {r:?}"));
        }
        WStep::ExpectHoles(want) => {
            let has = shown_page(sc).map(|p| {
                let (_, _, w, h) = p.rect;
                // A region that is not the whole window, apart from resize grips along the app
                // window's edges (`frame.rs`, `grip_over_web`): a page at an edge loses a strip.
                p.shown.as_ref().is_some_and(|s| {
                    let area: u64 = s.iter().map(|r| r.2 as u64 * r.3 as u64).sum();
                    let bbox = s.iter().fold(None, |b: Option<(i32, i32, i32, i32)>, r| {
                        let (x1, y1) = (r.0 + r.2 as i32, r.1 + r.3 as i32);
                        Some(b.map_or((r.0, r.1, x1, y1), |b| (b.0.min(r.0), b.1.min(r.1), b.2.max(x1), b.3.max(y1))))
                    });
                    let whole = bbox.is_some_and(|b| area == ((b.2 - b.0) as u64 * (b.3 - b.1) as u64));
                    !(whole && bbox.is_some_and(|b| grips_only((b.0, b.1, (b.2 - b.0) as u32, (b.3 - b.1) as u32), w, h)))
                })
            });
            sc.check(has == Some(want), &format!("the page window's region has holes: {has:?}, want {want}"));
        }
        WStep::Cover(on) => {
            *COVER.lock().unwrap() = None;
            if on {
                // Over the page's left half and the app's UI left of it.
                let scale = shot_scale(pc, sc);
                let page = shown_page(sc).map(|p| p.rect);
                let rect = page.map(|(x, y, w, h)| {
                    let left = (x - (200.0 * scale) as i32).max(0);
                    (left, y + 20, (x - left) as u32 + w / 2, h / 2)
                });
                let cover = rect.zip(pc.win.hwnd).and_then(|(r, hw)| {
                    meninx_web::testing::cover_window_for_test(hw, r, MAGENTA).map(|o| (o, r))
                });
                sc.check(cover.is_some(), &format!("a covering test window is open over {rect:?}"));
                *COVER.lock().unwrap() = cover;
            }
        }
        WStep::MoveWindow(x, y) => {
            if let Some(id) = pc.win.id {
                task = iced::window::move_to(id, iced::Point::new(x, y));
            }
        }
        _ => {}
    }
    task
}

/// The session's agent shows canvas `id` ([`WStep::AgentCanvas`]).
fn agent_canvas(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, sid: &str, id: &str) -> Task<Message> {
    if let Some(n) = pc.detail_wins.first().map(|w| w.no) {
        pc.prefs.kind_places.insert("canvas".into(), n);
    }
    pc.prefs.tab_place.no_raise = true;
    // As the person's: they work in the app window meanwhile (its pane is the one used last),
    // so the window the canvas opens in is not `shown_browser`'s.
    app.ui_host = crate::detail_hosts::Host::Main;
    // What the daemon writes for `meninx_canvas` (`meninx_core::canvas`): an HTML page
    // served from `meninx-canvas://`, green like the fixture's corner.
    let dir = pc.data_dir.join("sessions").join(sid).join("canvases");
    let rec = serde_json::json!({"id": id, "title": format!("Canvas {id}"), "kind": "html", "updated": 1});
    let r = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(dir.join(format!("{id}.html")), CANVAS_PAGE))
        .and_then(|()| std::fs::write(dir.join(format!("{id}.json")), rec.to_string()));
    sc.check(r.is_ok(), &format!("canvas {id} written to {} ({r:?})", dir.display()));
    let args = serde_json::json!({
        "action": "show",
        "canvas": id,
        "title": format!("Canvas {id}"),
        "kind": "html",
        "url": crate::canvas_ui::canvas_url(sid, id),
    });
    // As the server hands it over (the reply goes to an unknown request: ignored).
    app.on_agent_request(pc, u64::MAX, sid.to_owned(), "meninx_canvas".into(), args.to_string())
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: WStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let sid = sc.id(P2).unwrap_or_default();
    let next = match st {
        WStep::WriteFixture(second) => {
            let data = std::env::var("MENINX_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
            let (name, page) = if second {
                ("windowed-second.html", "<!doctype html><body style='background:#fd0'><h1>second tab</h1>")
            } else {
                ("windowed-fixture.html", FIXTURE)
            };
            let path = data.join(name);
            let r = std::fs::write(&path, page);
            let url = format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'));
            sc.check(r.is_ok(), &format!("fixture page written to {url} ({r:?})"));
            super::browser_steps::set_url(url);
            true
        }
        WStep::WaitWindowed(ms) => {
            let view = app.shown_browser().and_then(|id| app.browser_view_of(id));
            match view {
                Some(v) if v.is_created() => {
                    sc.check(v.is_windowed(), &format!("the shown tab is windowed ({})", v.is_windowed()));
                    true
                }
                _ if el > Duration::from_millis(ms) => {
                    sc.check(false, "timeout: no windowed browser created");
                    true
                }
                _ => false,
            }
        }
        WStep::RealShot(name) => {
            let real = pc.win.hwnd.and_then(meninx_web::testing::capture_window_on_screen);
            REAL.lock().unwrap().clone_from(&real);
            let saved = real.map(|(w, h, rgba)| {
                let path = sc.evidence.join(format!("win_{name}.png"));
                let r = (|| -> anyhow::Result<()> {
                    let file = std::io::BufWriter::new(std::fs::File::create(&path)?);
                    let mut enc = png::Encoder::new(file, w, h);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    enc.write_header()?.write_image_data(&rgba)?;
                    Ok(())
                })();
                (path, w, h, r)
            });
            match saved {
                Some((path, w, h, Ok(()))) => log(&format!("real capture {} ({w}x{h})", path.display())),
                Some((_, _, _, Err(e))) => sc.check(false, &format!("real capture {name}: {e}")),
                None => sc.check(false, &format!("real capture {name}: no window")),
            }
            true
        }
        WStep::ItemMenuAt(x, y) => {
            let id = app.shown_browser();
            sc.check(id.is_some(), "item menu: a browser tab is shown");
            if let Some(id) = id {
                // Negative x: from the window's right edge.
                let x = if x < 0.0 { pc.win.size.width + x } else { x };
                let m = ItemMenu { session: sid.clone(), key: crate::detail::ItemKey::Browser(id), at: iced::Point::new(x, y) };
                // Asked from the window that shows the tab: the menu opens there.
                let host = app.browser_host(id);
                task = app.update(pc, Message::In(host, Box::new(Message::ItemMenu(Some(m)))));
            }
            true
        }
        WStep::CloseItemMenu => {
            task = app.update(pc, Message::ItemMenu(None));
            true
        }
        WStep::Toast => {
            pc.notices.push(crate::notices::Notice::info("windowed toast over the page".to_string()).toast());
            true
        }
        WStep::ToggleOpenItems => {
            task = app.update(pc, Message::ToggleOpenItems);
            true
        }
        WStep::QuickOpen => {
            task = app.update(pc, Message::QuickOpen);
            true
        }
        WStep::CloseModal => {
            task = app.update(pc, Message::CloseModal);
            true
        }
        WStep::ShowFirstTab => {
            let tab = super::browser_steps::tab();
            let id: Option<u32> = tab.strip_prefix("tab-").and_then(|n| n.parse().ok());
            sc.check(id.is_some(), &format!("first tab {tab}"));
            if let Some(id) = id {
                task = app.update(pc, Message::Detail(sid.clone(), DetailMsg::Activate(crate::detail::ItemKey::Browser(id))));
            }
            true
        }
        WStep::Resize(wd, ht) => {
            if let Some(id) = pc.win.id {
                task = iced::window::resize(id, iced::Size::new(wd, ht));
            }
            true
        }
        WStep::WriteManual => {
            let data = std::env::var("MENINX_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
            let path = data.join("windowed-manual.html");
            let r = std::fs::write(&path, include_str!("script_windowed_manual.html"));
            let url = format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'));
            sc.check(r.is_ok(), &format!("manual page written to {url} ({r:?})"));
            super::browser_steps::set_url(url);
            true
        }
        WStep::WaitTitle(title, ms) => {
            let now = app.shown_browser().and_then(|id| app.browser_view_of(id)).map(|v| v.title());
            if now.as_deref() == Some(title) {
                sc.check(true, &format!("page title {title:?}"));
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(false, &format!("timeout: page title {now:?}, want {title:?}"));
                true
            } else {
                false
            }
        }
        WStep::LogReply(n) => {
            let reply = crate::browser_agent::script_reply(crate::browser_agent::SCRIPT_REQUESTS + n);
            log(&format!("browser call {n} answer: {reply:?}"));
            true
        }
        WStep::ExpectRealCover
        | WStep::Keep(_)
        | WStep::ExpectSameAs(..)
        | WStep::ExpectPages(_)
        | WStep::ExpectBlocked(_)
        | WStep::ExpectPlaced
        | WStep::ExpectPageColor(..)
        | WStep::ExpectHoleAt(..)
        | WStep::ExpectHoles(_)
        | WStep::Cover(_)
        | WStep::MoveWindow(..) => {
            task = run_check(pc, sc, app, &st);
            true
        }
        WStep::WaitPainted(dx, dy, want, ms) => {
            // The page's window alone, composited into an empty image as large as its rectangle.
            let hwnd = pc.win.hwnd.unwrap_or(0);
            let got = meninx_web::testing::windowed_page_rects(hwnd).first().copied().and_then(|(x, y, pw, ph)| {
                let (w, h) = ((x.max(0) as u32 + pw), (y.max(0) as u32 + ph));
                let mut rgba = vec![0u8; w as usize * h as usize * 4];
                meninx_web::testing::composite_windowed_pages(hwnd, w, h, &mut rgba);
                // Physical px per logical px: the window's rectangle over its widget's bounds.
                let bounds = app.shown_browser().and_then(|id| app.browser_view_of(id)).and_then(|v| v.last_bounds());
                let scale = bounds.map_or(1.0, |b| pw as f32 / b.width.max(1.0));
                rgb_at(&rgba, w, x + (dx * scale) as i32, y + (dy * scale) as i32)
            });
            if got.is_some_and(|g| near(g, want, 40)) {
                sc.check(true, &format!("the page window shows {want:?} at ({dx}, {dy}) (painted)"));
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(false, &format!("timeout: the page window shows {got:?} at ({dx}, {dy}), want {want:?}"));
                true
            } else {
                false
            }
        }
        WStep::SaveSecond => {
            let id = app.shown_browser();
            sc.check(id.is_some(), &format!("second tab shown ({id:?})"));
            *STRESS.lock().unwrap() = Stress { second: id, ..Stress::default() };
            true
        }
        WStep::Stress(n) => {
            let mut s = STRESS.lock().unwrap();
            let now = Instant::now();
            if let Some(last) = s.last {
                s.max_gap = s.max_gap.max(now - last);
            }
            s.last = Some(now);
            let (Some(first), Some(second)) = (first_tab(), s.second) else {
                sc.check(false, "stress: first and second tab known");
                return (true, task);
            };
            let i = s.done;
            s.done += 1;
            let activate = |id: u32| Message::Detail(sid.clone(), DetailMsg::Activate(crate::detail::ItemKey::Browser(id)));
            let menu = |open: bool| {
                Message::ItemMenu(open.then(|| ItemMenu {
                    session: sid.clone(),
                    key: crate::detail::ItemKey::Browser(first),
                    at: iced::Point::new(800.0, 200.0),
                }))
            };
            let mut tasks = Vec::new();
            let mut msgs = Vec::new();
            if i >= n {
                // The end state the checks expect.
                msgs.extend([Message::CloseModal, menu(false), activate(first)]);
                if let Some(id) = pc.win.id {
                    tasks.push(iced::window::resize(id, iced::Size::new(1440.0, 880.0)));
                }
            } else {
                match i % 8 {
                    0 => msgs.push(Message::QuickOpen),
                    1 => msgs.push(Message::CloseModal),
                    2 => msgs.push(activate(second)),
                    3 => msgs.push(activate(first)),
                    4 => msgs.push(menu(true)),
                    5 => msgs.push(menu(false)),
                    6 => {
                        let size = if (i / 8).is_multiple_of(2) { (1100.0, 720.0) } else { (1440.0, 880.0) };
                        if let Some(id) = pc.win.id {
                            tasks.push(iced::window::resize(id, iced::Size::new(size.0, size.1)));
                        }
                    }
                    // A burst in one tick: only the last state may stay.
                    _ => msgs.extend([
                        Message::QuickOpen,
                        activate(second),
                        menu(true),
                        Message::CloseModal,
                        menu(false),
                        activate(first),
                    ]),
                }
            }
            let gap = s.max_gap;
            drop(s);
            for m in msgs {
                tasks.push(app.update(pc, m));
            }
            task = Task::batch(tasks);
            if i >= n {
                sc.check(gap < Duration::from_millis(1_500), &format!("stress: {n} changes, longest app tick gap {gap:?}"));
                true
            } else {
                false
            }
        }
        WStep::CheckLive(name) => {
            check_windows(sc, app, name, false);
            true
        }
        WStep::CheckFrozen(name) => {
            check_windows(sc, app, name, true);
            true
        }
        WStep::WaitParent(detail, shown, ms) => {
            let want = if detail { pc.detail_win().hwnd } else { pc.win.hwnd };
            let view = first_tab().and_then(|id| app.browser_view_of(id));
            let st = view.as_ref().and_then(meninx_web::windowed_state);
            let alive = view.as_ref().is_some_and(|v| v.is_created());
            let ok = alive
                && want.is_some()
                && st.as_ref().is_some_and(|s| Some(s.parent) == want && shown.is_none_or(|v| shown_as(s, v)));
            let what = if detail { "detail" } else { "app" };
            if ok {
                sc.check(true, &format!("the first tab's window is in the {what} window (shown {shown:?}): {st:?}"));
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(
                    false,
                    &format!("timeout: the first tab's window in the {what} window {want:?} (shown {shown:?}, alive {alive}): {st:?}"),
                );
                true
            } else {
                false
            }
        }
        WStep::PlaceDetail(x, y, max) => {
            if let Some(id) = pc.detail_win().id {
                task = Task::batch([
                    iced::window::maximize(id, false),
                    iced::window::move_to(id, iced::Point::new(x, y)),
                    iced::window::maximize(id, max),
                ]);
            }
            log(&format!("detail window to ({x}, {y}), maximised {max}"));
            true
        }
        WStep::LogDetail(what) => {
            let d = pc.detail_win();
            log(&format!(
                "{what}: detail window {:?} at {:?}, size {:?}, maximised {}, DPI {:?}; app window {:?} DPI {:?}",
                d.hwnd,
                d.pos,
                d.size,
                d.maximized,
                d.hwnd.map(meninx_web::testing::window_dpi),
                pc.win.hwnd,
                pc.win.hwnd.map(meninx_web::testing::window_dpi),
            ));
            true
        }
        WStep::AgentCanvas(id) => {
            task = agent_canvas(pc, sc, app, &sid, id);
            true
        }
        WStep::QuietCanvas(id, ms) if el < Duration::from_millis(ms) => {
            log(&format!("canvas {id}, then no tick for {ms} ms"));
            task = Task::batch([agent_canvas(pc, sc, app, &sid, id), crate::script::quiet_for(ms)]);
            false
        }
        WStep::QuietCanvas(id, _) => {
            let view = app
                .sessions
                .iter()
                .flat_map(|l| l.browsers.iter())
                .find(|b| b.canvas.as_ref().is_some_and(|c| c.id == id))
                .and_then(|b| app.browser_view_of(b.id));
            let st = view.as_ref().and_then(meninx_web::windowed_state);
            let want = pc.detail_win().hwnd;
            sc.check(
                want.is_some() && st.as_ref().is_some_and(|s| Some(s.parent) == want && shown_as(s, true)),
                &format!("canvas {id} placed in the detail window {want:?} with only the app's own redraws: {st:?} (app window {:?})", pc.win.hwnd),
            );
            true
        }
        WStep::WaitCanvasShown(id, ms) => {
            let tab = app
                .sessions
                .iter()
                .flat_map(|l| l.browsers.iter())
                .find(|b| b.canvas.as_ref().is_some_and(|c| c.id == id))
                .map(|b| b.id);
            let n = pc.detail_wins.first().map(|w| w.no);
            let active = n.and_then(|n| app.win_active(n)).map(|(_, k)| k);
            let in_front = tab.is_some() && active == tab.map(crate::detail::ItemKey::Browser);
            let view = tab.and_then(|t| app.browser_view_of(t));
            let st = view.as_ref().and_then(meninx_web::windowed_state);
            let want = pc.detail_win().hwnd;
            // The page's own picture (`PrintWindow`) where the detail window shows it: the
            // fixture's green corner, not a blank window.
            let painted = match (want, view.as_ref(), st.as_ref()) {
                (Some(parent), Some(v), Some(s)) if s.visible => {
                    let (x, y, pw, ph) = s.rect;
                    let (w, h) = (x.max(0) as u32 + pw, y.max(0) as u32 + ph);
                    let mut rgba = vec![0u8; w as usize * h as usize * 4];
                    let pages = meninx_web::testing::composite_windowed_pages(parent, w, h, &mut rgba);
                    let scale = v.last_bounds().map_or(1.0, |b| pw as f32 / b.width.max(1.0));
                    pages
                        .iter()
                        .find(|p| p.view == v.id())
                        .and_then(|_| rgb_at(&rgba, w, x + (3.0 * scale) as i32, y + (3.0 * scale) as i32))
                }
                _ => None,
            };
            let ok = in_front
                && want.is_some()
                && st.as_ref().is_some_and(|s| Some(s.parent) == want && shown_as(s, true))
                && painted.is_some_and(|g| near(g, GREEN, 40));
            if ok {
                sc.check(true, &format!("canvas {id} shows in the detail window without a click, painted {painted:?}: {st:?}"));
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(
                    false,
                    &format!(
                        "timeout: canvas {id} (tab {tab:?}, the window's tab {active:?}) in the detail window {want:?}, painted {painted:?}, shown: {st:?} (app window {:?})",
                        pc.win.hwnd
                    ),
                );
                true
            } else {
                false
            }
        }
        WStep::DetailDialog => {
            // A dialog asked from the detached window (shown over it).
            if let Some(n) = pc.detail_wins.first().map(|w| w.no) {
                app.ui_host = crate::detail_hosts::Host::Win(n);
            }
            app.modal = Some(crate::app::Modal::DefPicker(crate::app::DefPickerForm {
                session: sid.clone(),
                repo: String::new(),
                name: "windowed".into(),
                targets: Vec::new(),
            }));
            log("definition picker opened (a dialog of the detail window)");
            true
        }
        WStep::Record(on) => {
            meninx_web::testing::record_windowed_states(on);
            log(&format!("recording browser window states: {on}"));
            true
        }
        WStep::ExpectNoFlash(name) => {
            let r = meninx_web::testing::windowed_flash_report();
            for line in &r.misplaced {
                log(&format!("  flash: {line}"));
            }
            if let Some(h) = meninx_web::testing::flashed_windows(&r).first() {
                for line in meninx_web::testing::windowed_state_log(*h).iter().take(40) {
                    log(&format!("  states of {h:#x}: {line}"));
                }
            }
            log(&format!(
                "{name}: {} window states of {} browser windows, {} placements; shows of hidden windows kept hidden so far: {}",
                r.records, r.windows, r.placements, meninx_web::testing::windowed_counters().held_shows
            ));
            sc.check(r.windows > 0 && r.placements > 0, &format!("{name}: window states recorded ({} windows)", r.windows));
            sc.check(r.at_origin.is_empty(), &format!("{name}: shown at (0, 0) before placed: {} time(s)", r.at_origin.len()));
            sc.check(r.misplaced.is_empty(), &format!("{name}: shown where not placed: {} time(s)", r.misplaced.len()));
            true
        }
        WStep::LogPage(what) => {
            let st = first_tab().and_then(|id| app.browser_view_of(id)).and_then(|v| meninx_web::windowed_state(&v));
            log(&format!(
                "{what}: first tab window {st:?} (app window {:?}, detail window {:?})",
                pc.win.hwnd, pc.detail_win().hwnd
            ));
            log(&format!("{what}: (active, focus) window {:?}", meninx_web::testing::focus_state()));
            true
        }
        WStep::QuitApp => {
            log("quit the app with the detail window open");
            // The script ends here (`exit_app` cannot see it: the running step holds it).
            sc.finished = true;
            sc.done = true;
            log(&format!("DONE: {} passed, {} failed", sc.pass, sc.fail));
            task = app.update(pc, Message::ExitApp);
            true
        }
        WStep::DevToolsIn(at, shown, ms) => {
            let id = first_tab();
            let want = match at {
                DtWin::App => pc.win.hwnd,
                DtWin::Detail => pc.detail_win().hwnd,
                DtWin::Own => app
                    .devtools_windows
                    .iter()
                    .find(|(_, t)| Some(*t) == id)
                    .and_then(|(win, _)| app.devtools_window_hwnd(*win)),
            };
            let page_alive = id.and_then(|id| app.browser_view_of(id)).is_some_and(|v| v.is_created());
            let dt = id.and_then(|id| app.browser_mut(id)).and_then(|b| b.devtools.as_ref()).map(|o| o.view.clone());
            let st = dt.as_ref().and_then(meninx_web::windowed_state);
            let placed = want.is_some()
                && st.as_ref().is_some_and(|s| Some(s.parent) == want && shown.is_none_or(|v| shown_as(s, v)));
            // Painted: DevTools' UI has many colours, a blank window one.
            let colours = match (placed && shown == Some(true), &dt) {
                (true, Some(v)) => meninx_web::testing::capture_windowed_view(v).map(|(_, _, rgba)| {
                    let mut seen = std::collections::HashSet::new();
                    for px in rgba.as_chunks::<4>().0.iter().step_by(7) {
                        seen.insert([px[0], px[1], px[2]]);
                    }
                    seen.len()
                }),
                _ => None,
            };
            let painted = shown != Some(true) || colours.is_some_and(|n| n >= 24);
            let ok = page_alive && dt.as_ref().is_some_and(|v| v.is_windowed() && v.is_created()) && placed && painted;
            let what = format!(
                "DevTools in the {at:?} window {want:?} (shown {shown:?}): {st:?}, {colours:?} colours, url {:?}, page alive {page_alive}",
                dt.as_ref().map(|v| v.url())
            );
            if ok {
                sc.check(true, &what);
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(false, &format!("timeout: {what}"));
                true
            } else {
                false
            }
        }
        WStep::CloseDevToolsWindow => {
            let win = first_tab().and_then(|id| app.devtools_windows.iter().find(|(_, t)| *t == id).map(|(w, _)| *w));
            sc.check(win.is_some(), "the first tab's DevTools window is open");
            if let Some(win) = win {
                task = app.update(pc, Message::WindowCloseRequest(win));
            }
            true
        }
        WStep::PostF12 => {
            let view = app.shown_browser().and_then(|id| app.browser_view_of(id));
            let posted = view.is_some_and(|v| {
                // Off first: `set_focus` does nothing when the view counts as focused already, and
                // hiding or moving its window (pop-out) took the OS focus without telling it.
                v.set_focus(false);
                v.set_focus(true);
                meninx_web::testing::post_key_to_windowed_page(&v, 0x7B)
            });
            sc.check(posted, "F12 posted to the page's input window");
            true
        }
    };
    (next, task)
}

#[derive(Default)]
struct Stress {
    second: Option<u32>,
    done: u32,
    last: Option<Instant>,
    max_gap: Duration,
}

static STRESS: std::sync::Mutex<Stress> =
    std::sync::Mutex::new(Stress { second: None, done: 0, last: None, max_gap: Duration::ZERO });

/// The first browser tab opened (`$TAB`).
fn first_tab() -> Option<u32> {
    super::browser_steps::tab().strip_prefix("tab-").and_then(|n| n.parse().ok())
}

/// `CheckLive` / `CheckFrozen`: the browser windows as the OS has them, then the composite of
/// the `Shot` just before (never the screen: another window over the app must not matter) in
/// the first tab's pane. Fixture tiles are `#e33` / `#33e`: bright red pixels mean the live page,
/// dark red ones (red dominant, dimmed) its snapshot under a dialog's backdrop.
fn check_windows(sc: &mut Script, app: &ServerApp, name: &str, frozen: bool) {
    let second = STRESS.lock().unwrap().second;
    let Some(first) = first_tab() else {
        sc.check(false, &format!("{name}: first tab known"));
        return;
    };
    sc.check(app.shown_browser() == Some(first), &format!("{name}: the first tab is shown"));
    let Some(st) = app.browser_view_of(first).and_then(|v| meninx_web::windowed_state(&v)) else {
        sc.check(false, &format!("{name}: first tab's browser window"));
        return;
    };
    log(&format!("{name}: first tab window {st:?}"));
    if frozen && meninx_web::composite() {
        // Plan ②: the page stays live under the dialog, its window shown and disabled.
        sc.check(st.visible && !st.enabled && !st.frozen, &format!("{name}: first tab live under the dialog, its window shown and disabled"));
    } else if frozen {
        sc.check(!st.visible && st.frozen, &format!("{name}: first tab frozen and its window hidden"));
    } else {
        sc.check(st.enabled, &format!("{name}: first tab's window takes input"));
        sc.check(st.visible, &format!("{name}: first tab's window visible"));
        sc.check(st.asked == Some(st.rect), &format!("{name}: window at the frame's rectangle ({:?} vs {:?})", st.rect, st.asked));
        let full = st.region.is_none_or(|r| grips_only(r, st.rect.2, st.rect.3));
        sc.check(full, &format!("{name}: no hole left in the window but resize grips ({:?} of {:?})", st.region, st.rect));
    }
    if let Some(second) = second {
        let s2 = app.browser_view_of(second).and_then(|v| meninx_web::windowed_state(&v));
        log(&format!("{name}: second tab window {s2:?}"));
        sc.check(s2.as_ref().is_none_or(|s| !s.visible), &format!("{name}: second tab's window hidden"));
    }
    // The pixels where the page is (live) or was (its snapshot): the window's rectangle.
    let (x, y, w, h) = st.rect;
    let Some((sw, sh, rgba)) = sc.last_shot.as_ref().map(|(_, s)| (s.size.width, s.size.height, s.rgba.clone())) else {
        sc.check(false, &format!("{name}: composite capture"));
        return;
    };
    let (mut bright, mut dark, mut n) = (0u32, 0u32, 0u32);
    let (x0, y0) = (x.max(0) as u32, y.max(0) as u32);
    for py in (y0..(y0 + h).min(sh)).step_by(3) {
        for px in (x0..(x0 + w).min(sw)).step_by(3) {
            let i = (py as usize * sw as usize + px as usize) * 4;
            let [r, g, b] = [rgba[i] as u32, rgba[i + 1] as u32, rgba[i + 2] as u32];
            n += 1;
            if r > 200 && g < 90 && b < 90 {
                bright += 1;
            } else if r > 30 && r > 2 * g && r > 2 * b {
                dark += 1;
            }
        }
    }
    let pct = |k: u32| k as f32 * 100.0 / n.max(1) as f32;
    log(&format!("{name}: page area red pixels bright {:.1} %, dimmed {:.1} %", pct(bright), pct(dark)));
    if frozen {
        let what = if meninx_web::composite() { "the live page shows dimmed under the dialog" } else { "the dimmed snapshot is shown" };
        sc.check(pct(dark) > 3.0 && pct(bright) < 1.0, &format!("{name}: {what}"));
    } else {
        sc.check(pct(bright) > 3.0, &format!("{name}: the live page is shown"));
    }
}

/// A window region's bounding box `r` (window-relative) is the whole `w` x `h` window but for
/// strips along its edges no wider than a resize grip (`frame.rs`: 5 logical px, here up to
/// 10 px for scales up to 200 %): a page at the app window's edge leaves the grip to the app.
fn grips_only(r: (i32, i32, u32, u32), w: u32, h: u32) -> bool {
    const BAND: i32 = 10;
    let (x0, y0, x1, y1) = (r.0, r.1, r.0 + r.2 as i32, r.1 + r.3 as i32);
    (0..=BAND).contains(&x0)
        && (0..=BAND).contains(&y0)
        && (0..=BAND).contains(&(w as i32 - x1))
        && (0..=BAND).contains(&(h as i32 - y1))
}
