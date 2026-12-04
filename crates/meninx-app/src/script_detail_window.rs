//! App script steps for the detached detail windows (`detail_window.rs`, `detail_hosts.rs`,
//! `detail_drag.rs`): 새 창으로 분리 puts the app pane's tabs into window 1 (the pane folds, the
//! terminal takes the room), a window shows only the selected session's tabs and stays open
//! (empty) for a session with none there and while another server is shown, a tab dragged onto
//! it joins it, a tab dragged out makes window 2, window 2 dragged onto window 1 merges them,
//! the 상세 영역 toggle hides / shows everything, a window's close button closes it (every
//! session's tabs back in the app window), the pin makes it an owned window of the app window,
//! the windows (tabs, pin, size) come back after a restart, 분리 창 모두 앱으로 합치기 puts
//! every tab back. Drags are whole drags at once
//! (`XMsg::Scripted`): no OS input. English `pop_*` and Korean `ko_pop_*` screenshots.
//! A child module of `script.rs`: it uses the script's helpers.

use crate::pc::Pc;
use std::sync::Mutex;

use super::*;
use crate::detail_drag::{DragWhat, DropTarget, XMsg};
use crate::detail_hosts::{Host, WinNo};
use crate::detail_window::WinMsg;
use crate::ui_state::{PcPrefs, ServerUi};

/// Terminal columns of the selected session at [`PStep::MarkCols`].
static COLS: Mutex<u16> = Mutex::new(0);

#[derive(Debug, Clone)]
pub(super) enum PStep {
    /// Open a file of the phase 2 session.
    Open(&'static str),
    /// The phase 2 session's repo is known (its worktree is ready).
    WaitRepo(u64),
    /// This many detached windows are open (and created).
    WaitWindows(usize, u64),
    /// Saved: the app pane folded, and per window (`app.json`) its number, this server's tab
    /// count (`ui.json`: browser tabs are not kept), hidden and pinned.
    ExpectSaved(bool, &'static [(WinNo, usize, bool, bool)]),
    /// The detail pane is drawn in the app window (`true`) or not.
    ExpectInApp(bool),
    /// Window `n` holds this many tabs.
    ExpectWin(WinNo, usize),
    /// Drag the phase 2 session's file from `Host` to the target.
    DragFile(&'static str, Host, DropTarget),
    /// Drag window `n` by its title bar onto the target.
    DragWindow(WinNo, DropTarget),
    /// Drag session 0's web tab from the app pane to the target.
    DragWeb(DropTarget),
    /// Remember the selected session's terminal width (columns).
    MarkCols,
    /// The selected session's terminal is at least `n` columns wider than at `MarkCols`.
    WaitWider(u16, u64),
    /// Screenshot of window `n` (follow it with a `Wait`).
    Shot(WinNo, &'static str),
    /// The last screenshot (of window `n`) shows the script's web page below the bars.
    ExpectWebDrawn(WinNo),
    /// Window `n`'s title contains the text.
    ExpectTitle(WinNo, &'static str),
    /// Window `n`'s own close button (it closes).
    CloseButton(WinNo),
    /// Window `n`'s owner is the app window (`true`) or none.
    WaitOwner(WinNo, bool, u64),
    /// Move and resize window `n` (iced window tasks, no OS input).
    Place(WinNo, f32, f32, f32, f32),
    /// Window `n` has this position and size (logical px, ±2).
    WaitPlace(WinNo, f32, f32, f32, f32, u64),
    /// Like closing the app / starting it again (state from `ui.json` + the server).
    CloseApp,
    ReopenApp,
    /// Session 0's agent opens a browser tab (`meninx_browser_open`, request `n`).
    AgentBrowser(u64),
    /// The newest browser tab is in this area (`tab_place.rs`).
    ExpectNewTab(Host),
    /// The person opens a 공용 browser tab from session `n` (`Step` session index).
    GlobalBrowser(usize),
    /// Close the newest browser tab (of session 0).
    CloseNewest,
    /// 열린 항목's pop-over is open (`true`) or not.
    ExpectOpenItems(bool),
    /// Window `n` is asleep (`Frame::dormant`) or not.
    ExpectDormant(WinNo, bool),
    /// Session 0's 히스토리 lists commit `i` (waits up to the ms).
    WaitCommit(usize, u64),
    /// Click commit `i` in session 0's 히스토리 (`DetailMsg::OpenCommit`).
    PanelCommit(usize),
    /// Commit `i`'s tab is in that area.
    ExpectCommitIn(usize, Host),
    /// Close commit `i`'s tab.
    CloseCommit(usize),
    /// The app window becomes the window used last.
    UseApp,
    /// Window `n` hidden (`true`) or shown, as the 상세 영역 menu does.
    SetHidden(WinNo, bool),
    /// The last focused area of the 변경 사항/히스토리 kind is window `n` (0: the app window).
    SetChangesPlace(WinNo),
    /// The area shows browser tab `next_browser - back`.
    ExpectShownBrowser(Host, u32),
}

fn p(x: PStep) -> Step {
    Step::Pop(x)
}

/// Run the detail-window steps after the phase 2 / footer passes (before the server stop).
pub(super) fn splice(steps: &mut Vec<Step>) {
    let at = steps.iter().position(
        |s| matches!(s, Step::Log(t) if t.starts_with("--- stop the server from the settings page")),
    );
    if let Some(at) = at {
        steps.splice(at..at, self::steps());
    }
}

/// `MENINX_APP_SCRIPT_ONLY=pop`: startup, a session with the script's web page, these steps and
/// the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    let mut s = vec![
        Log("--- startup (detail window only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew {
            repo: Repo::Test,
            provider: "shell",
            title: "shell A",
        },
        Submit,
        WaitCreated(30_000),
        WaitText(0, ">", 15_000),
        Navigate(data_url(PAGE)),
        WaitWebTitle(PAGE_TITLE, 15_000),
    ];
    s.extend(steps());
    s.extend([
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]);
    s
}

fn steps() -> Vec<Step> {
    use PStep::*;
    use Step::{
        App as A, AskDelete, ConfirmDelete, ExpectLang, FillNew, Log, MarkP2, Pause,
        Select, SetLang, Submit, Wait, WaitChange, WaitCreated, WaitDeleted, WaitFile,
        WaitReady, WaitText, WaitWebTitle, WriteP2,
    };
    let main = "src/main.ts";
    let toggle = || A(Message::ToggleDetail);
    let win = |m: WinMsg| A(Message::DetailWindow(m));
    let to = |h: Host| DropTarget::Host(h);
    vec![
        Log("--- detail windows: 새 창으로 분리 / drag tabs and windows / 앱으로 합치기 / pin"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        FillNew {
            repo: Repo::Test,
            provider: "shell",
            title: "detail window",
        },
        Submit,
        WaitCreated(30_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        p(WaitRepo(15_000)),
        Step::CdRepoP2,
        Wait(300),
        WriteP2("echo // detail window>> src\\main.ts\r"),
        WaitChange(main, 15_000),
        // Once the repo is known (its path qualifies the file).
        p(Open(main)),
        WaitFile(main, 10_000),
        Select(0),
        Step::EnsureWebPage,
        WaitWebTitle(PAGE_TITLE, 15_000),
        Wait(800),
        p(ExpectInApp(true)),
        Step::Shot("pop_01_attached"),
        Log("--- 새 창으로 분리: the pane's tabs go into window 1, the pane folds, the terminal widens"),
        p(MarkCols),
        win(WinMsg::Popout),
        p(WaitWindows(1, 10_000)),
        p(ExpectWin(1, 1)),
        p(ExpectSaved(false, &[(1, 0, false, false)])),
        p(ExpectInApp(false)),
        p(WaitWider(20, 5000)),
        p(ExpectTitle(1, "Detail · shell A")),
        WaitWebTitle(PAGE_TITLE, 15_000),
        // CEF draws the page at the window's size (a few frames).
        Wait(1500),
        Step::Shot("pop_02_main_detached"),
        p(Shot(1, "pop_03_window_web")),
        Wait(200),
        p(ExpectWebDrawn(1)),
        Pause("pop_window_web"),
        Log("--- another session: window 1 stays, empty; that session's file shows in the app"),
        Select(P2),
        Step::D(DetailMsg::Activate(ItemKey::File(main.into()))),
        WaitFile(main, 10_000),
        Wait(600),
        p(WaitWindows(1, 5000)),
        p(ExpectWin(1, 0)),
        p(ExpectTitle(1, "Detail · detail window")),
        p(ExpectInApp(true)),
        Step::Shot("pop_04_main_other_session"),
        p(Shot(1, "pop_04b_window_empty")),
        Wait(200),
        Log("--- the file dragged onto window 1: it shows only this session's tab"),
        p(DragFile(main, Host::Main, to(Host::Win(1)))),
        p(WaitWindows(1, 10_000)),
        p(ExpectWin(1, 1)),
        p(ExpectInApp(false)),
        p(ExpectTitle(1, "Detail · detail window")),
        Wait(800),
        p(Shot(1, "pop_05_window_other_session")),
        Wait(200),
        Pause("pop_window_other_session"),
        Log("--- session 0 again: the same window shows its web tab only"),
        Select(0),
        Wait(600),
        p(WaitWindows(1, 5000)),
        p(ExpectWin(1, 1)),
        p(ExpectTitle(1, "Detail · shell A")),
        Select(P2),
        Wait(600),
        p(ExpectTitle(1, "Detail · detail window")),
        Log("--- the file dragged out of window 1: window 2; window 1 stays (session 0's tab)"),
        p(DragFile(main, Host::Win(1), DropTarget::NewWindow(None))),
        p(WaitWindows(2, 10_000)),
        p(ExpectWin(1, 0)),
        p(ExpectWin(2, 1)),
        p(ExpectSaved(false, &[(1, 0, false, false), (2, 1, false, false)])),
        Wait(800),
        p(Shot(2, "pop_06_window2_file")),
        Wait(200),
        Log("--- window 2 dragged onto window 1: they merge"),
        p(DragWindow(2, to(Host::Win(1)))),
        // The merge waits for the OS move loop to end (`MERGE_DELAY`), then window 1 opens.
        Wait(600),
        p(WaitWindows(1, 10_000)),
        p(ExpectWin(1, 1)),
        p(ExpectSaved(false, &[(1, 1, false, false)])),
        Log("--- the 상세 영역 toggle hides every window and the pane; again shows them"),
        toggle(),
        p(WaitWindows(0, 5000)),
        p(ExpectSaved(true, &[(1, 1, true, false)])),
        Wait(300),
        Step::Shot("pop_07_hidden"),
        toggle(),
        p(WaitWindows(1, 10_000)),
        p(ExpectSaved(false, &[(1, 1, false, false)])),
        Log("--- another server shown: window 1 stays (empty there); Local again: its tabs"),
        A(Message::SettingsTab(SettingsTab::Pc)),
        Step::SettingsServer("ssh", UNREACHABLE),
        Step::ApplyServer,
        Step::ExpectSavedServers(1),
        Step::ShowServer(UNREACHABLE_ID),
        Wait(1500),
        Step::ExpectShown(UNREACHABLE_ID),
        p(WaitWindows(1, 5000)),
        p(Shot(1, "pop_06b_window_other_server")),
        Wait(200),
        Step::ShowServer(LOCAL_SERVER),
        Wait(500),
        Step::ExpectShown(LOCAL_SERVER),
        WaitReady(30_000),
        p(WaitWindows(1, 5000)),
        p(ExpectWin(1, 1)),
        A(Message::ServerRemove(UNREACHABLE_ID.into())),
        Step::ExpectSavedServers(0),
        Step::GoPage(Page::Work),
        p(ExpectSaved(false, &[(1, 1, false, false)])),
        Log("--- a window's own close button closes it: every session's tabs back in the app window"),
        p(CloseButton(1)),
        p(WaitWindows(0, 5000)),
        p(ExpectSaved(false, &[])),
        p(ExpectInApp(true)),
        Log("--- the 상세 영역 menu hides and shows a window"),
        p(DragFile(main, Host::Main, DropTarget::NewWindow(None))),
        p(WaitWindows(1, 10_000)),
        p(ExpectWin(1, 1)),
        win(WinMsg::SetHidden(1, true)),
        p(WaitWindows(0, 5000)),
        p(ExpectSaved(false, &[(1, 1, true, false)])),
        win(WinMsg::SetHidden(1, false)),
        p(WaitWindows(1, 10_000)),
        Log("--- pin: the window becomes owned by the app window (Electron's setParentWindow)"),
        win(WinMsg::TogglePin(1)),
        p(WaitOwner(1, true, 5000)),
        p(ExpectSaved(false, &[(1, 1, false, true)])),
        Wait(400),
        p(Shot(1, "pop_08_window_pinned")),
        Wait(200),
        win(WinMsg::TogglePin(1)),
        p(WaitOwner(1, false, 5000)),
        p(ExpectSaved(false, &[(1, 1, false, false)])),
        win(WinMsg::TogglePin(1)),
        p(WaitOwner(1, true, 5000)),
        Log("--- session 0's web tab in window 2: the browser kind's last focused area"),
        Select(0),
        Wait(300),
        p(DragWeb(DropTarget::NewWindow(None))),
        p(WaitWindows(2, 10_000)),
        Wait(300),
        Select(P2),
        Wait(300),
        Log("--- restart: the window, its file tab, pin and size come back (browser tabs are not kept)"),
        p(Place(1, 160.0, 120.0, 820.0, 600.0)),
        p(WaitPlace(1, 160.0, 120.0, 820.0, 600.0, 5000)),
        p(CloseApp),
        p(WaitWindows(0, 5000)),
        Wait(1500),
        p(ReopenApp),
        WaitReady(30_000),
        p(WaitWindows(1, 15_000)),
        p(WaitPlace(1, 160.0, 120.0, 820.0, 600.0, 5000)),
        p(WaitOwner(1, true, 5000)),
        p(ExpectWin(1, 1)),
        Log("--- window 2 had only a browser tab (not kept): asleep, not shown"),
        p(ExpectSaved(false, &[(1, 1, false, true), (2, 0, false, true)])),
        p(ExpectDormant(2, true)),
        Log("--- an agent's browser tab, no browser tab left: where one was focused last (window 2 wakes)"),
        p(AgentBrowser(3)),
        Wait(300),
        p(WaitWindows(2, 10_000)),
        p(ExpectNewTab(Host::Win(2))),
        p(ExpectDormant(2, false)),
        // Its only tab closed: the window closes (it had a tab in this run).
        p(CloseNewest),
        p(WaitWindows(1, 5000)),
        p(ExpectSaved(false, &[(1, 1, false, true)])),
        Log("--- 히스토리 opens a commit where the 변경 사항/히스토리 rule says"),
        Select(0),
        p(WaitCommit(1, 15_000)),
        Log("--- no such tab open: the kind's remembered area (window 1)"),
        p(SetChangesPlace(1)),
        p(PanelCommit(0)),
        Wait(300),
        p(ExpectCommitIn(0, Host::Win(1))),
        Log("--- one open in window 1: the next goes there too, whatever is remembered"),
        p(SetChangesPlace(0)),
        p(PanelCommit(1)),
        Wait(300),
        p(ExpectCommitIn(1, Host::Win(1))),
        Log("--- closed again"),
        p(CloseCommit(1)),
        p(CloseCommit(0)),
        Wait(300),
        p(ExpectWin(1, 0)),
        p(UseApp),
        Log("--- Korean pass"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        ExpectLang(Lang::Ko, "새 세션"),
        Select(0),
        Step::EnsureWebPage,
        WaitWebTitle(PAGE_TITLE, 15_000),
        // Window 1 holds the other session's file only: open, empty for this one.
        p(WaitWindows(1, 5000)),
        p(ExpectWin(1, 0)),
        p(DragWeb(to(Host::Win(1)))),
        p(WaitWindows(1, 10_000)),
        p(ExpectWin(1, 1)),
        p(ExpectTitle(1, "상세 · shell A")),
        Wait(1500),
        Step::Shot("ko_pop_01_main_detached"),
        p(Shot(1, "ko_pop_02_window_web")),
        Wait(200),
        p(ExpectWebDrawn(1)),
        Pause("ko_pop_window_web"),
        A(Message::DetailMenu(true)),
        Wait(300),
        Step::Shot("ko_pop_03_detail_menu"),
        A(Message::DetailMenu(false)),
        toggle(),
        p(WaitWindows(0, 5000)),
        Wait(300),
        Step::Shot("ko_pop_04_main_hidden"),
        toggle(),
        p(WaitWindows(1, 10_000)),
        Log("--- window 1 dragged by its title bar onto the app window: it closes, every tab comes back"),
        p(DragWindow(1, to(Host::Main))),
        p(WaitWindows(0, 5000)),
        p(ExpectSaved(false, &[])),
        p(ExpectInApp(true)),
        Wait(800),
        Log("--- 분리 창 모두 앱으로 합치기: every tab comes back into the app window"),
        p(DragWeb(DropTarget::NewWindow(None))),
        p(WaitWindows(1, 10_000)),
        win(WinMsg::Merge(None)),
        p(WaitWindows(0, 5000)),
        p(ExpectSaved(false, &[])),
        p(ExpectInApp(true)),
        Wait(800),
        Step::Shot("ko_pop_05_merged"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        Wait(300),
        Step::Shot("pop_09_merged"),
        Log("--- an agent's browser tab: the area where a browser tab was focused last (window 1)"),
        p(DragWeb(DropTarget::NewWindow(None))),
        p(WaitWindows(1, 10_000)),
        Wait(300),
        p(AgentBrowser(1)),
        Wait(300),
        p(ExpectNewTab(Host::Win(1))),
        p(ExpectWin(1, 2)),
        Log("--- window 1 hidden: the next agent tab goes to the shown app pane instead"),
        p(SetHidden(1, true)),
        Wait(300),
        p(AgentBrowser(4)),
        Wait(300),
        p(ExpectNewTab(Host::Main)),
        p(CloseNewest),
        p(SetHidden(1, false)),
        Wait(300),
        Log("--- every tab back in the app pane: the next agent tab goes there"),
        win(WinMsg::Merge(None)),
        p(WaitWindows(0, 5000)),
        Wait(300),
        p(AgentBrowser(2)),
        Wait(300),
        p(ExpectNewTab(Host::Main)),
        Log("--- the shown tab closed: the tab just above it shows (not nothing)"),
        p(ExpectShownBrowser(Host::Main, 0)),
        A(Message::ToggleOpenItems),
        Wait(200),
        p(ExpectOpenItems(true)),
        p(CloseNewest),
        Wait(300),
        // The tab above: the one before the hidden-window check's (closed) tab.
        p(ExpectShownBrowser(Host::Main, 2)),
        Log("--- closing a tab keeps 열린 항목's pop-over open"),
        p(ExpectOpenItems(true)),
        Step::Shot("pop_10_open_items_after_close"),
        A(Message::CloseOpenItems),
        Log("--- a 공용 tab alone in the app pane keeps it (the session's own tabs are all in a window)"),
        Select(P2),
        Wait(300),
        p(GlobalBrowser(P2)),
        Wait(300),
        p(DragFile(main, Host::Main, DropTarget::NewWindow(None))),
        p(WaitWindows(1, 10_000)),
        Wait(300),
        p(ExpectInApp(true)),
        win(WinMsg::Merge(None)),
        p(WaitWindows(0, 5000)),
        AskDelete(P2),
        ConfirmDelete,
        WaitDeleted(P2, 20_000),
        Select(0),
    ]
}

/// The tabs of the commits session 0's 히스토리 lists: each whole, then its README.md.
fn commits(app: &ServerApp, sc: &Script) -> Vec<ItemKey> {
    let sid = sc.id(0).unwrap_or_default();
    let Some(d) = app.detail(&sid) else {
        return Vec::new();
    };
    d.history
        .commits
        .iter()
        .flat_map(|c| {
            [None, Some("README.md".to_owned())].map(|path| ItemKey::Commit {
                repo: d.repo.clone(),
                sha: c.sha.clone(),
                path,
            })
        })
        .collect()
}

/// The open detached windows.
fn open_windows(pc: &Pc) -> usize {
    pc.detail_wins.iter().filter(|w| w.id.is_some() && w.ready).count()
}

/// Mean (r, g, b) of the web area of a screenshot of window `n` (below the window's bar and
/// the detail header).
fn web_rgb(pc: &Pc, n: WinNo, shot: &window::Screenshot) -> (f32, f32, f32) {
    let (w, h) = (shot.size.width as usize, shot.size.height as usize);
    let logical = pc.dwin(n).map_or(1.0, |d| d.size.width);
    let scale = shot.size.width as f32 / logical.max(1.0);
    let top = ((36.0 + 1.0 + 40.0 + 1.0 + 20.0) * scale) as usize;
    let bottom = h.saturating_sub((20.0 * scale) as usize);
    // Right of the tab list (an icon rail of ~44 px, or the open list when it is pinned).
    let left = (260.0 * scale) as usize;
    let (mut r, mut g, mut b, mut k) = (0f64, 0f64, 0f64, 0f64);
    for y in (top..bottom).step_by(4) {
        for x in (left.min(w)..w).step_by(4) {
            let i = (y * w + x) * 4;
            if let Some(px) = shot.rgba.get(i..i + 3) {
                r += px[0] as f64;
                g += px[1] as f64;
                b += px[2] as f64;
                k += 1.0;
            }
        }
    }
    if k == 0.0 {
        return (0.0, 0.0, 0.0);
    }
    ((r / k) as f32, (g / k) as f32, (b / k) as f32)
}

pub(super) fn run(pc: &mut Pc,
    sc: &mut Script,
    app: &mut ServerApp,
    st: PStep,
    el: Duration,
) -> (bool, Task<Message>) {
    let timeout = |ms: u64| el > Duration::from_millis(ms);
    let mut task = Task::none();
    macro_rules! wait {
        ($ok:expr, $ms:expr, $what:expr) => {{
            if $ok {
                sc.check(true, &$what);
                true
            } else if timeout($ms) {
                sc.check(false, &format!("timeout: {}", $what));
                true
            } else {
                false
            }
        }};
    }
    let dwin = |pc: &Pc, n: WinNo| {
        pc.dwin(n).map(|w| (w.id, w.hwnd, w.size, w.pos, w.ready, w.owner))
    };
    let next = match st {
        PStep::Open(path) => {
            let sid = sc.id(P2).unwrap_or_default();
            let q = qp(sc, app, path);
            task = app.update(pc, Message::Detail(sid, DetailMsg::OpenAt(q, 1, 1)));
            true
        }
        PStep::WaitRepo(ms) => {
            let repo = p2_detail(sc, app).map(|d| d.repo.clone()).unwrap_or_default();
            wait!(!repo.is_empty(), ms, format!("phase 2 repo known: {repo:?}"))
        }
        PStep::WaitWindows(n, ms) => {
            let open = open_windows(pc);
            wait!(open == n, ms, format!("{open} detail windows open (want {n})"))
        }
        PStep::ExpectSaved(collapsed, wins) => {
            pc.save_if_changed();
            let prefs = PcPrefs::load(&sc.data);
            let ui = ServerUi::load(&sc.data, &app.server_id);
            let got: Vec<(WinNo, usize, bool, bool)> = prefs
                .frames
                .iter()
                .map(|(n, f)| (*n, ui.detail_windows.get(n).map_or(0, |w| w.items.len()), f.hidden, f.pinned))
                .collect();
            sc.check(
                prefs.detail_collapsed == collapsed && got == wins,
                &format!(
                    "saved: pane folded {} (want {collapsed}), windows (no, tabs, hidden, pinned) {got:?} (want {wins:?})",
                    prefs.detail_collapsed
                ),
            );
            true
        }
        PStep::ExpectInApp(v) => {
            sc.check(
                app.detail_in_app(pc) == v,
                &format!("detail pane in the app window: {}", app.detail_in_app(pc)),
            );
            true
        }
        PStep::ExpectWin(n, count) => {
            let got = app.win_entries(n).len();
            sc.check(got == count, &format!("window {n} holds {got} tabs (want {count})"));
            true
        }
        PStep::DragFile(path, from, t) => {
            let sid = sc.id(P2).unwrap_or_default();
            let q = qp(sc, app, path);
            let what = DragWhat::Items(from, vec![(sid, ItemKey::File(q))]);
            task = app.update(pc, Message::XDrag(XMsg::Scripted(what, t)));
            true
        }
        PStep::DragWindow(n, t) => {
            task = app.update(pc, Message::XDrag(XMsg::Scripted(DragWhat::Window(n), t)));
            true
        }
        PStep::AgentBrowser(n) => {
            let sid = sc.id(0).unwrap_or_default();
            let req = crate::browser_agent::SCRIPT_REQUESTS + n;
            let args = r#"{"url":"about:blank"}"#.to_owned();
            task = app.on_agent_request(pc, req, sid, "meninx_browser_open".into(), args);
            true
        }
        PStep::WaitCommit(i, ms) => {
            let n = commits(app, sc).len();
            wait!(n > i, ms, format!("{n} commit tabs listed (want {})", i + 1))
        }
        PStep::PanelCommit(i) => {
            let sid = sc.id(0).unwrap_or_default();
            if let Some(k) = commits(app, sc).get(i).cloned() {
                let ItemKey::Commit { sha, path, .. } = k else { unreachable!() };
                task = app.update(pc, Message::Detail(sid, DetailMsg::OpenCommit(sha, path)));
            }
            true
        }
        PStep::ExpectCommitIn(i, want) => {
            let sid = sc.id(0).unwrap_or_default();
            let got = commits(app, sc).get(i).cloned().map(|k| app.host_of(&app.entry_owner(&sid, &k), &k));
            sc.check(got == Some(want), &format!("commit {i}'s tab is in {got:?} (want {want:?})"));
            true
        }
        PStep::CloseCommit(i) => {
            let sid = sc.id(0).unwrap_or_default();
            if let Some(k) = commits(app, sc).get(i).cloned() {
                task = app.update(pc, Message::Detail(sid, DetailMsg::Close(k)));
            }
            true
        }
        PStep::SetHidden(n, on) => {
            app.edit_frames(pc, |f| {
                if let Some(f) = f.get_mut(&n) {
                    f.hidden = on;
                }
            });
            true
        }
        PStep::UseApp => {
            app.ui_host = Host::Main;
            true
        }
        PStep::SetChangesPlace(n) => {
            pc.prefs.kind_places.insert("changes".into(), n);
            true
        }
        PStep::ExpectDormant(n, want) => {
            let got = pc.prefs.frames.get(&n).map(|f| f.dormant);
            sc.check(got == Some(want), &format!("window {n} asleep: {got:?} (want {want})"));
            true
        }
        PStep::ExpectOpenItems(on) => {
            sc.check(app.open_items == on, &format!("열린 항목 pop-over open: {} (want {on})", app.open_items));
            true
        }
        PStep::CloseNewest => {
            let sid = sc.id(0).unwrap_or_default();
            let k = ItemKey::Browser(app.next_browser);
            task = app.update(pc, Message::Detail(sid, DetailMsg::Close(k)));
            true
        }
        PStep::ExpectShownBrowser(host, back) => {
            let want = ItemKey::Browser(app.next_browser - back);
            let got = match host {
                Host::Main => app.shown_live().map(|l| l.detail.active.clone()),
                Host::Win(n) => app.win_active(n).map(|(_, k)| k),
            };
            sc.check(got.as_ref() == Some(&want), &format!("{host:?} shows {got:?} (want {want:?})"));
            true
        }
        PStep::GlobalBrowser(n) => {
            let sid = sc.id(n).unwrap_or_default();
            task = app.open_browser(pc, Some(sid), true, "about:blank".into());
            true
        }
        PStep::ExpectNewTab(want) => {
            let sid = sc.id(0).unwrap_or_default();
            let k = ItemKey::Browser(app.next_browser);
            let owner = app.entry_owner(&sid, &k);
            let got = app.host_of(&owner, &k);
            sc.check(got == want, &format!("the agent's new tab is in {got:?} (want {want:?})"));
            true
        }
        PStep::DragWeb(t) => {
            let sid = sc.id(0).unwrap_or_default();
            match app.live(&sid).and_then(|l| l.browsers.first()).map(|b| b.id) {
                Some(id) => {
                    let what = DragWhat::Items(Host::Main, vec![(sid, ItemKey::Browser(id))]);
                    task = app.update(pc, Message::XDrag(XMsg::Scripted(what, t)));
                }
                None => sc.check(false, "session 0 has no web tab"),
            }
            true
        }
        PStep::MarkCols => {
            let cols = app.selected_live().and_then(|l| l.size).map_or(0, |s| s.0);
            *COLS.lock().unwrap() = cols;
            log(&format!("terminal columns before detaching: {cols}"));
            true
        }
        PStep::WaitWider(n, ms) => {
            let before = *COLS.lock().unwrap();
            let cols = app.selected_live().and_then(|l| l.size).map_or(0, |s| s.0);
            wait!(
                cols >= before + n,
                ms,
                format!("terminal widened from {before} to {cols} columns")
            )
        }
        PStep::Shot(n, name) => {
            match dwin(pc, n) {
                Some((Some(id), hwnd, ..)) => {
                    sc.waiting_shot = true;
                    // Windowed browsers in the detail window are its children: composited in.
                    sc.shot_hwnd = hwnd;
                    task = window::screenshot(id).map(move |s| Message::Shot(name.into(), s));
                }
                _ => sc.check(false, &format!("no detail window {n} for {name}")),
            }
            true
        }
        PStep::ExpectWebDrawn(n) => {
            match sc.last_shot.as_ref() {
                Some((name, shot)) => {
                    let (r, g, b) = web_rgb(pc, n, shot);
                    // The page is a blue-violet gradient; the empty pane is near-black grey.
                    sc.check(
                        b > 110.0 && b > g + 20.0 && b > r,
                        &format!("{name}: web page drawn in window {n} (mean rgb {r:.0},{g:.0},{b:.0})"),
                    );
                }
                None => sc.check(false, "no detail window screenshot"),
            }
            true
        }
        PStep::ExpectTitle(n, needle) => {
            let title = dwin(pc, n)
                .and_then(|w| w.0)
                .map(|id| app.title(pc, id))
                .unwrap_or_default();
            sc.check(
                title.contains(needle),
                &format!("window {n} title {title:?} contains {needle:?}"),
            );
            true
        }
        PStep::CloseButton(n) => {
            if let Some((Some(id), ..)) = dwin(pc, n) {
                task = app.update(pc, Message::WindowCloseRequest(id));
            }
            true
        }
        PStep::WaitOwner(n, pinned, ms) => {
            let owner = dwin(pc, n).and_then(|w| w.5);
            let ok = match owner {
                Some((Some(main), owner)) => {
                    if pinned {
                        owner == Some(main)
                    } else {
                        owner.is_none()
                    }
                }
                _ => false,
            };
            wait!(ok, ms, format!("window {n} owner {owner:?} (pinned {pinned})"))
        }
        PStep::Place(n, x, y, w, h) => {
            if let Some((Some(id), ..)) = dwin(pc, n) {
                log(&format!("place window {n} at {x},{y} size {w}x{h}"));
                // Then ask where it is (Windows sends the app no `Moved` messages).
                task = Task::batch([
                    window::move_to(id, iced::Point::new(x, y)),
                    window::resize(id, iced::Size::new(w, h)),
                ])
                .chain(window::position(id).map(move |p| Message::DetailWindow(WinMsg::Placed(id, p))));
            }
            true
        }
        PStep::WaitPlace(n, x, y, w, h, ms) => {
            let near = |a: f32, b: f32| (a - b).abs() <= 2.0;
            let got = dwin(pc, n);
            let ok = got.is_some_and(|(_, _, s, pos, ready, _)| {
                ready
                    && pos.is_some_and(|p| near(p.x, x) && near(p.y, y))
                    && near(s.width, w)
                    && near(s.height, h)
            });
            wait!(
                ok,
                ms,
                format!(
                    "window {n} at {:?} size {:?} (saved {:?})",
                    got.and_then(|g| g.3),
                    got.map(|g| g.2),
                    pc.prefs.frames.get(&n).and_then(|f| f.geom)
                )
            )
        }
        PStep::CloseApp => {
            log("close the app (drop client + state; the detail windows close with it)");
            // The run ends here: the windows are as they were, for the next one.
            pc.frames_live.clear();
            task = app.close_for_reopen(pc);
            true
        }
        PStep::ReopenApp => {
            log("reopen the app (new client, state from ui.json + server)");
            // Like a new run: no window had a tab yet.
            pc.frames_live.clear();
            app.connect();
            true
        }
    };
    (next, task)
}
