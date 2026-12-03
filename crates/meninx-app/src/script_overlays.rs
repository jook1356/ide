//! App script steps: nothing the app draws over a windowed page may end up under it
//! (`MENINX_BROWSER_WINDOWED=1`, `docs/windowed-browser.md`). With a windowed page shown, the
//! steps open every menu layer, pop-over, the drag ghost, toasts and the notification centre, and
//! hover the buttons above the page one by one for their tooltips. After each, iced's screenshot
//! is compared with the holes applied to the browser window (`meninx_web::check_probe`): the
//! page's widget paints a probe colour in iced (`meninx_web::set_probe_color`), so every other
//! pixel over the page is the app's UI and must lie in a hole (else the browser window hides
//! it), and no hole may be much larger than the UI in it.
//!
//! `MENINX_APP_SCRIPT_ONLY=overlays` runs only these (startup, a session with a windowed tab,
//! server stop); `MENINX_APP_SCRIPT_ONLY=windowed` runs them after its own checks. No OS input:
//! the cursor for tooltips is pinned inside the app ([`hover_pin`]).
//!
//! A child module of `script.rs`: it uses the script's helpers.

use super::*;
use super::browser_steps::BStep;
use super::windowed_steps::WStep;
use crate::item_menu::ItemMenu;
use crate::pc::Pc;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{self as advanced_widget, Operation, Tree};
use iced::advanced::{Shell, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, Widget as _};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The probe colour: no UI of the app is pure magenta.
const PROBE: iced::Color = iced::Color::from_rgb(1.0, 0.0, 1.0);

/// UI over the page drawn in iced's pixels: a menu, pop-over or layer of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ov {
    /// The item menu (a layer) at a point over the page.
    ItemMenu,
    /// The session menu (a layer) at a point over the page.
    SessionMenu,
    /// The server menu under the title bar (a layer).
    ServerMenu,
    /// The notification centre (a layer).
    Notices,
    /// A toast (a layer).
    Toast,
    /// The file drag ghost (a layer following the pointer) over the page.
    DragGhost,
    /// The Changes panel's file menu (a layer) at a point over the page.
    SideMenu,
    /// The "open items" pop-over (an iced overlay).
    OpenItems,
    /// The session sort pop-over (an iced overlay).
    SortMenu,
    /// The Changes panel's branch pop-over (an iced overlay).
    Branch,
    /// The DevTools `▾` menu of the item header (an iced overlay).
    DevToolsMenu,
    /// "+ 새로 열기" in the open-items pop-over (a nested iced overlay; open [`Ov::OpenItems`]
    /// first).
    NewMenu,
}

#[derive(Debug, Clone)]
pub(super) enum OStep {
    /// Windowed pages show the probe colour in iced's pixels (`false`: off again).
    Probe(bool),
    Open(Ov),
    Close(Ov),
    /// Pin the cursor at a point relative to the shown page (fraction of its width, logical px
    /// from its top; negative: above it, the header and the address bar).
    HoverPage(f32, f32),
    /// Release the pinned cursor.
    Unhover,
    /// Compare screenshot `name` (just taken) with the applied holes; `true`: the UI must reach
    /// the page (else the step proves nothing).
    Check(&'static str, bool),
    /// At least one tooltip of the hover sweep reached the page.
    ExpectTooltips,
    /// Close the shown tab's docked DevTools (the page gets the pane's whole height).
    CloseDevTools,
    /// `true`: the session list hidden, so the page starts near the window's left edge (with
    /// [`Step::SetSplit`]) and the menus opening there reach it; `false`: shown again.
    Wide(bool),
    /// Composited UI checks (`steps_composite_only`): capture the app window as DWM composes
    /// it (`meninx_web::testing::capture_composed`, on a helper thread) under this name; with
    /// `true` only when UI reaches the page (a tooltip showed: a hole or a passive rectangle)
    /// and fewer than 3 tooltips were captured.
    Capture(&'static str, bool),
    /// Check capture `.0` against the page-only capture `.1` (see [`check_composed`]).
    CheckComposed(&'static str, &'static str),
    /// Where the shown page reaches an edge of the window, a press on the resize grip there
    /// goes to the app window, not to the page (`frame.rs` grips, `meninx_web::grip_over_web`);
    /// `.0`: some edge must be reached; `.1`: in the detail window (else the app window).
    Grips(bool, bool),
    /// [`OStep::Capture`] of the detail window (its holes recorded too, for [`OStep::CheckComposed`]).
    CaptureDetail(&'static str),
    /// [`OStep::Capture`] of the shown tab's DevTools window.
    CaptureDevTools(&'static str),
    /// A dialog is over the page in capture `.0` (base `.1`): the page shows dimmed under its
    /// backdrop, its window shown and disabled, every click goes to the app; `.2`: the page was
    /// painted green meanwhile (over CDP), so the live page, not a snapshot, is what shows.
    CheckDialog(&'static str, &'static str, bool),
    /// The DevTools window's capture `.0` shows its DevTools (their window's own picture).
    CheckDevToolsWindow(&'static str),
    /// Open (or move) the shown tab's DevTools.
    DockDevTools(crate::ui_state::DevToolsDock),
    /// Open `ov` at a point over the docked DevTools (below the page).
    OpenOverDevTools(Ov),
}

fn o(x: OStep) -> Step {
    Step::Overlays(x)
}

/// `MENINX_APP_SCRIPT_ONLY=overlays`.
pub(super) fn steps_only() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab};
    use Step::*;
    let t = 20_000;
    let mut s = vec![
        Log("--- startup (overlays over windowed pages only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew { repo: Repo::Test, provider: "shell", title: "overlays" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        Windowed(WStep::WriteFixture(false)),
        Browser(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        Browser(Expect(1, true, "\"tab\":\"tab-", t)),
        Browser(SaveTab(1)),
        Windowed(WStep::WaitWindowed(t)),
        Wait(800),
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

/// The checks, with a windowed page shown in the phase 2 session.
pub(super) fn steps() -> Vec<Step> {
    use OStep::*;
    use Step::{Log, Shot, Wait};
    let mut s = vec![Log("--- overlays over a windowed page: every one is cut out of the browser window"), o(CloseDevTools), o(Probe(true)), Wait(700)];
    // Nothing open: no UI over the page, no hole.
    s.extend([Shot("ov_00_page"), o(Check("ov_00_page", false))]);
    // `true`: it must reach the page in this layout (else the check proves nothing).
    let each: [(Ov, &'static str, bool); 11] = [
        (Ov::ItemMenu, "ov_01_item_menu", true),
        (Ov::SessionMenu, "ov_02_session_menu", true),
        (Ov::SideMenu, "ov_03_side_menu", true),
        (Ov::DragGhost, "ov_04_drag_ghost", true),
        (Ov::OpenItems, "ov_05_open_items", true),
        (Ov::Toast, "ov_06_toast", true),
        (Ov::Branch, "ov_07_branch", true),
        (Ov::DevToolsMenu, "ov_07b_devtools_menu", true),
        (Ov::SortMenu, "ov_08_sort_menu", false),
        (Ov::Notices, "ov_09_notices", false),
        (Ov::ServerMenu, "ov_10_server_menu", false),
    ];
    for (ov, name, reach) in each {
        s.extend([o(Open(ov)), Wait(400), Shot(name), o(Check(name, reach)), o(Close(ov)), Wait(250)]);
    }
    // The page widened to the left: the menus opening at the window's left edge reach it.
    s.extend([o(Wide(true)), Step::SetSplit(0.0), Wait(600)]);
    for (ov, name) in [(Ov::Notices, "ov_11_notices_wide"), (Ov::ServerMenu, "ov_12_server_menu_wide")] {
        s.extend([o(Open(ov)), Wait(400), Shot(name), o(Check(name, true)), o(Close(ov)), Wait(250)]);
    }
    s.push(o(Grips(false, false)));
    s.extend([o(Wide(false)), Step::SetSplit(0.55), Wait(600)]);
    s.push(o(Grips(false, false)));
    // Tooltips of the buttons above the page (the item header and the address bar): hover them
    // one by one along two rows.
    for (row, dy) in [("a", -14.0), ("b", -44.0)] {
        for i in 0..25 {
            let fx = 0.02 + i as f32 * 0.04;
            let name: &'static str = Box::leak(format!("ov_tip_{row}{i:02}").into_boxed_str());
            s.extend([o(HoverPage(fx, dy)), Wait(250), Shot(name), o(Check(name, false))]);
        }
    }
    s.extend([o(Unhover), o(ExpectTooltips), o(Probe(false)), Wait(300)]);
    s
}

/// Sweep shots whose tooltip (or other UI) reached the page.
static TIPS_REACHED: AtomicU64 = AtomicU64::new(0);

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: OStep, _el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let sid = sc.id(P2).unwrap_or_default();
    // The shown page (logical), for points over it.
    let page = app
        .shown_browser()
        .and_then(|id| app.browser_view_of(id))
        .and_then(|v| v.last_bounds())
        .unwrap_or(Rectangle::new(Point::new(700.0, 200.0), Size::new(500.0, 400.0)));
    let over = Point::new(page.x + page.width * 0.4, page.y + 60.0);
    match st {
        // Composited (plan ②) the page's pixels in iced's screenshot are transparent: the check
        // reads their alpha instead of a probe colour.
        OStep::Probe(on) => meninx_web::set_probe_color((on && !meninx_web::composite()).then_some(PROBE)),
        OStep::Open(ov) => {
            log(&format!("open {ov:?} (page at {page:?})"));
            task = open(pc, app, &sid, ov, over, true);
        }
        OStep::Close(ov) => task = open(pc, app, &sid, ov, over, false),
        OStep::HoverPage(fx, dy) => {
            let p = Point::new(page.x + page.width * fx, page.y + dy);
            *HOVER.lock().unwrap() = Some(p);
            // An event through the app so the tooltips see the cursor.
            meninx_web::testing::inject(Event::Mouse(mouse::Event::CursorMoved { position: p }), Some(p));
        }
        OStep::Unhover => {
            *HOVER.lock().unwrap() = None;
            let p = Point::new(-10.0, -10.0);
            meninx_web::testing::inject(Event::Mouse(mouse::Event::CursorLeft), Some(p));
        }
        OStep::Check(name, reach) => check(pc, sc, name, reach),
        OStep::Wide(on) => {
            pc.prefs.sessions_open = !on;
            log(&format!("session list open: {}", pc.prefs.sessions_open));
        }
        OStep::CloseDevTools => {
            if let Some(id) = app.shown_browser() {
                task = app.update(pc, Message::DevTools(crate::devtools_ui::DevToolsMsg::Close(id)));
            }
        }
        OStep::Capture(name, only_tip) => capture(sc, pc.win.hwnd, pc.win.size.width, name, only_tip),
        OStep::CaptureDetail(name) => capture(sc, pc.detail_win.hwnd, pc.detail_win.size.width, name, false),
        OStep::CaptureDevTools(name) => {
            let hwnd = app.devtools_hwnds.first().map(|(_, h)| *h);
            // The window's logical width: its DevTools' view over the scale of the app window.
            let width = hwnd.and_then(|h| meninx_web::testing::windowed_page_rects(h).first().map(|r| r.2 as f32)).unwrap_or(0.0)
                / ui_scale(pc, app);
            capture(sc, hwnd, width, name, false);
        }
        OStep::CheckComposed(name, base) => check_composed(sc, name, base),
        OStep::CheckDialog(name, base, green) => check_dialog(sc, name, base, green),
        OStep::CheckDevToolsWindow(name) => {
            let view = app.shown_browser().and_then(|id| app.browser_mut(id)).and_then(|b| b.devtools.as_ref()).map(|o| o.view.clone());
            check_devtools_window(sc, name, view);
        }
        OStep::DockDevTools(dock) => {
            if let Some(id) = app.shown_browser() {
                task = app.update(pc, Message::DevTools(crate::devtools_ui::DevToolsMsg::Dock(id, dock)));
            }
        }
        OStep::OpenOverDevTools(ov) => {
            // The docked DevTools: the lower of the two windowed views in the app window.
            let hwnd = pc.win.hwnd.unwrap_or(0);
            let mut rects = meninx_web::testing::windowed_page_rects(hwnd);
            rects.sort_by_key(|r| r.1);
            let scale = ui_scale(pc, app);
            match rects.get(1) {
                Some(&(x, y, w, h)) => {
                    let at = Point::new((x as f32 + w as f32 * 0.4) / scale, (y as f32 + h as f32 * 0.3) / scale);
                    log(&format!("open {ov:?} over the DevTools at {at:?} ({rects:?})"));
                    task = open(pc, app, &sid, ov, at, true);
                }
                None => sc.check(false, &format!("docked DevTools shown under the page ({rects:?})")),
            }
        }
        OStep::Grips(must, detail) => check_grips(pc, sc, must, detail, page),
        OStep::ExpectTooltips => {
            let n = TIPS_REACHED.load(Relaxed);
            sc.check(n > 0, &format!("tooltips of the buttons above the page reached it in {n} sweep shots"));
        }
    }
    (true, task)
}

/// Physical px per logical px of the app window: the shown page's window over its widget.
fn ui_scale(pc: &Pc, app: &ServerApp) -> f32 {
    let bounds = app.shown_browser().and_then(|id| app.browser_view_of(id)).and_then(|v| v.last_bounds());
    let rect = pc.win.hwnd.and_then(|h| {
        let mut r = meninx_web::testing::windowed_page_rects(h);
        r.sort_by_key(|r| r.1);
        r.first().copied()
    });
    match (bounds, rect) {
        (Some(b), Some(r)) if b.width > 0.0 => r.2 as f32 / b.width,
        _ => 1.0,
    }
}

/// Opens (`on`) or closes `ov`; `at`: a point over the page.
fn open(pc: &mut Pc, app: &mut ServerApp, sid: &str, ov: Ov, at: Point, on: bool) -> Task<Message> {
    match ov {
        Ov::ItemMenu => {
            let m = on.then(|| app.shown_browser()).flatten().map(|id| ItemMenu {
                session: sid.to_owned(),
                key: crate::detail::ItemKey::Browser(id),
                at,
            });
            app.update(pc, Message::ItemMenu(m))
        }
        Ov::SessionMenu => {
            let m = on.then(|| crate::session_menu::SessionMenu { session: sid.to_owned(), at });
            app.update(pc, Message::SessionMenu(m))
        }
        Ov::ServerMenu => {
            pc.server_menu = on;
            Task::none()
        }
        Ov::Notices => {
            pc.notice_open = on;
            Task::none()
        }
        Ov::Toast => {
            if on {
                pc.notices.push(crate::notices::Notice::info("a toast over the windowed page".to_string()).toast());
            } else {
                let ids: Vec<u64> = pc.notices.toasts(std::time::Instant::now()).map(|n| n.id).collect();
                for id in ids {
                    pc.notices.hide_toast(id);
                }
            }
            Task::none()
        }
        Ov::DragGhost => {
            if on {
                app.file_drag = Some((sid.to_owned(), vec!["src/overlays-ghost.txt".to_owned()]));
                app.drag_pointer = Some(at);
            } else {
                app.file_drag = None;
                app.drag_pointer = None;
            }
            Task::none()
        }
        Ov::SideMenu => {
            if let Some(l) = app.live_mut(sid) {
                l.detail.acts.menu = on.then(|| (meninx_views::ChangeGroup::Unstaged, "overlays.txt".to_owned()));
            }
            app.side_menu_at = on.then_some(at);
            Task::none()
        }
        Ov::OpenItems => {
            if on != app.open_items {
                app.update(pc, Message::ToggleOpenItems)
            } else {
                Task::none()
            }
        }
        Ov::SortMenu => app.update(pc, if on { Message::ToggleSortMenu } else { Message::CloseSortMenu }),
        Ov::DevToolsMenu => {
            let m = on.then(|| app.shown_browser()).flatten();
            app.update(pc, Message::DevTools(crate::devtools_ui::DevToolsMsg::Menu(m)))
        }
        Ov::NewMenu => app.update(pc, Message::UTerm(crate::uterm::UTermMsg::NewMenu(on))),
        Ov::Branch => {
            let open = app.live_mut(sid).is_some_and(|l| l.detail.acts.branch.open);
            if open != on {
                app.update(pc, Message::Detail(sid.to_owned(), crate::detail::DetailMsg::Acts(crate::changes_actions::ActMsg::BranchToggle)))
            } else {
                Task::none()
            }
        }
    }
}

/// [`OStep::Check`].
fn check(pc: &Pc, sc: &mut Script, name: &str, reach: bool) {
    // iced's own pixels: the probe colour where the page is (a composite has the page there).
    let Some((shot_name, shot)) = sc.last_iced_shot.clone() else {
        sc.check(false, &format!("{name}: no screenshot"));
        return;
    };
    if shot_name != name {
        sc.check(false, &format!("{name}: the last screenshot is {shot_name}"));
        return;
    }
    let views = pc.win.hwnd.map(meninx_web::applied_holes).unwrap_or_default();
    let Some(view) = views.iter().find(|v| v.visible) else {
        sc.check(false, &format!("{name}: no windowed page shown ({views:?})"));
        return;
    };
    let scale = shot.size.width as f32 / pc.win.size.width.max(1.0);
    if meninx_web::composite() {
        check_composited(sc, name, reach, view, &shot.rgba, shot.size.width, scale);
        return;
    }
    // A hole may reach this far past what is drawn in it: the faint end of a card's shadow
    // changes no pixel.
    let loose = (16.0 * scale).round() as u32;
    let r = meninx_web::check_probe(&shot.rgba, shot.size.width, PROBE, view, 1, loose);
    log(&format!(
        "{name}: {} UI px over the page, {} holes {:?}, covered {} {:?}, loose {:?}",
        r.ui,
        view.holes.len(),
        view.holes,
        r.covered,
        r.covered_box,
        r.loose
    ));
    sc.check(
        r.covered == 0,
        &format!("{name}: every UI pixel over the page is in a hole ({} px outside, box {:?})", r.covered, r.covered_box),
    );
    sc.check(r.loose.is_empty(), &format!("{name}: no hole much larger than its UI ({:?})", r.loose));
    if reach {
        sc.check(r.ui > 0, &format!("{name}: the UI reaches the page ({} px)", r.ui));
    }
    if name.starts_with("ov_tip_") && r.ui > 0 {
        TIPS_REACHED.fetch_add(1, Relaxed);
    }
}

/// [`check`] with the composited UI (plan ②): the holes route the mouse only. Every opaque UI
/// pixel over the page is in a hole (or is UI that takes no clicks: a tooltip, the drag ghost,
/// which get none), every hole pixel is opaque UI (else the window's own surface would show
/// through a shadow), and with `reach` some UI is over the page.
fn check_composited(sc: &mut Script, name: &str, reach: bool, view: &meninx_web::AppliedView, rgba: &[u8], width: u32, scale: f32) {
    // The holes are `INPUT_INSET` inside the cards; one more px of rounding.
    let slack = ((meninx_web::composite::INPUT_INSET + 1.0) * scale).ceil() as i32;
    let r = meninx_web::check_composited(rgba, width, view, slack);
    log(&format!(
        "{name}: composited, {} UI px over the page, {} holes {:?}, {} passive {:?}, uncovered {} {:?}, leaks {} {:?}",
        r.ui,
        view.holes.len(),
        view.holes,
        view.passive.len(),
        view.passive,
        r.uncovered,
        r.uncovered_box,
        r.leaks,
        r.leak_box
    ));
    sc.check(
        r.uncovered == 0,
        &format!("{name}: every opaque UI pixel over the page takes its clicks (in a hole) or takes none ({} px outside, box {:?})", r.uncovered, r.uncovered_box),
    );
    sc.check(r.leaks == 0, &format!("{name}: every hole lies inside opaque UI ({} px not, box {:?})", r.leaks, r.leak_box));
    if reach {
        sc.check(r.ui > 0, &format!("{name}: the UI reaches the page ({} px)", r.ui));
    }
    if name.starts_with("ov_tip_") && r.ui > 0 {
        TIPS_REACHED.fetch_add(1, Relaxed);
        // A tooltip takes no clicks: composited, it gets no hole.
        sc.check(view.holes.is_empty() && !view.passive.is_empty(), &format!("{name}: the tooltip has no hole ({} holes, {} passive)", view.holes.len(), view.passive.len()));
    }
    if name == "ov_04_drag_ghost" {
        sc.check(view.holes.is_empty() && !view.passive.is_empty(), &format!("{name}: the drag ghost has no hole ({} holes, {} passive)", view.holes.len(), view.passive.len()));
    }
}

/// [`OStep::Grips`].
fn check_grips(pc: &Pc, sc: &mut Script, must: bool, detail: bool, page: Rectangle) {
    let (hwnd, size) = if detail { (pc.detail_win.hwnd, pc.detail_win.size) } else { (pc.win.hwnd, pc.win.size) };
    let Some(hwnd) = hwnd else {
        sc.check(false, &format!("grips: no window handle (detail window: {detail})"));
        return;
    };
    let Some((px, py, pw, ph)) = meninx_web::testing::windowed_page_rects(hwnd).first().copied() else {
        sc.check(false, "grips: no windowed page shown");
        return;
    };
    // The page's physical width over its logical one.
    let scale = if page.width > 0.0 { pw as f32 / page.width } else { 1.0 };
    let (cw, ch) = ((size.width * scale).round() as i32, (size.height * scale).round() as i32);
    let (x1, y1) = (px + pw as i32, py + ph as i32);
    let (mx, my) = ((px + x1) / 2, (py + y1) / 2);
    // Each edge of the window the page reaches (within 2 px), and a point 2 px inside it.
    let edges = [
        ("left", px <= 2, (1, my)),
        ("top", py <= 2, (mx, 1)),
        ("right", x1 >= cw - 2, (cw - 2, my)),
        ("bottom", y1 >= ch - 2, (mx, ch - 2)),
    ];
    let reached: Vec<_> = edges.iter().filter(|e| e.1).collect();
    let window = if detail { "detail window" } else { "app window" };
    log(&format!("grips ({window}): page ({px},{py},{pw},{ph}) in a {cw}x{ch} client, edges reached {:?}", reached.iter().map(|e| e.0).collect::<Vec<_>>()));
    if must {
        sc.check(!reached.is_empty(), &format!("grips: the page reaches an edge of the {window}"));
    }
    for (edge, _, (x, y)) in reached {
        sc.check(
            !meninx_web::testing::page_takes_click(hwnd, *x, *y),
            &format!("grips: a press on the {edge} resize grip ({x},{y}) of the {window} goes to it, not to the page"),
        );
    }
}

// ------------------------------------------------------------------ composited UI (plan ②)

/// `MENINX_APP_SCRIPT_ONLY=composite`: every kind of UI over a windowed page (tooltips, menus,
/// pop-overs, the drag ghost, a toast, the notification centre, a dialog, docked DevTools, the
/// DevTools window, the detail window), captured as DWM composes the window (`cmp_*.png`). With
/// the composited UI (plan ②, the default) the page must show around each card (its shadow over
/// the page, not the app's background), the card itself must be opaque, clicks on the card go to
/// the app, beside it and on UI without input to the page, and under a dialog the page stays
/// live, dimmed and disabled. With `MENINX_BROWSER_COMPOSITE=0` (plan ①, holes) the same steps
/// record the "before" pictures, and the page checks fail.
pub(super) fn steps_composite_only() -> Vec<Step> {
    use BStep::{Call, Expect};
    use OStep::*;
    use Step::{Log, Wait};
    use crate::ui_state::DevToolsDock;
    let t = 20_000;
    let mut s = steps_only();
    // `steps_only` = startup, a windowed tab, the overlay checks, server stop: keep the startup.
    let start = s.iter().position(|x| matches!(x, Step::Log(l) if l.starts_with("--- overlays over"))).unwrap_or(s.len());
    let tail = s.split_off(start);
    let stop = tail.iter().position(|x| matches!(x, Step::GoPage(Page::Settings))).unwrap_or(tail.len());
    let check = |s: &mut Vec<Step>, name: &'static str, base: &'static str| {
        s.extend([Wait(500), o(Capture(name, false)), Wait(1500), o(CheckComposed(name, base))]);
    };
    s.extend([
        Log("--- composited UI over a windowed page (plan ②): shadows and corners over the live page"),
        o(CloseDevTools),
        Wait(900),
        o(Capture("cmp_00_page", false)),
        Wait(1500),
    ]);
    for (row, dy) in [("a", -14.0), ("b", -44.0)] {
        for i in 0..25 {
            let fx = 0.02 + i as f32 * 0.04;
            let name: &'static str = Box::leak(format!("cmp_tip_{row}{i:02}").into_boxed_str());
            s.extend([o(HoverPage(fx, dy)), Wait(350), o(Capture(name, true)), Wait(2000), o(CheckComposed(name, "cmp_00_page"))]);
        }
    }
    s.extend([o(Unhover), Wait(300)]);
    // The user's report: the open-items pop-over and "+ 새로 열기" in it.
    s.push(o(Open(Ov::OpenItems)));
    check(&mut s, "cmp_01_open_items", "cmp_00_page");
    s.push(o(Open(Ov::NewMenu)));
    check(&mut s, "cmp_02_new_menu", "cmp_00_page");
    s.extend([o(Close(Ov::NewMenu)), o(Close(Ov::OpenItems)), Wait(300)]);
    // Every other menu, pop-over and layer that reaches the page, the drag ghost included.
    for (ov, name) in [
        (Ov::ItemMenu, "cmp_03_item_menu"),
        (Ov::SessionMenu, "cmp_04_session_menu"),
        (Ov::SideMenu, "cmp_05_side_menu"),
        (Ov::DragGhost, "cmp_06_drag_ghost"),
        (Ov::Toast, "cmp_07_toast"),
        (Ov::Branch, "cmp_08_branch"),
        (Ov::DevToolsMenu, "cmp_09_devtools_menu"),
    ] {
        s.push(o(Open(ov)));
        check(&mut s, name, "cmp_00_page");
        s.extend([o(Close(ov)), Wait(300)]);
    }
    // The page widened to the left: the notification centre and the server menu reach it.
    s.extend([o(Wide(true)), Step::SetSplit(0.0), Wait(900), o(Capture("cmp_10_page_wide", false)), Wait(1500)]);
    for (ov, name) in [(Ov::Notices, "cmp_11_notices"), (Ov::ServerMenu, "cmp_12_server_menu")] {
        s.push(o(Open(ov)));
        check(&mut s, name, "cmp_10_page_wide");
        s.extend([o(Close(ov)), Wait(300)]);
    }
    s.extend([o(Wide(false)), Step::SetSplit(0.55), Wait(900)]);
    // A dialog over the live page: dimmed under its backdrop, every click to the app; the page
    // painted green over CDP while it is open shows green under it (live, not a snapshot).
    let green = r#"{"tab":"$TAB","action":"evaluate","expression":"(()=>{const d=document.createElement('div');d.id='cmpgreen';d.style.cssText='position:fixed;inset:0;background:#33dd33;z-index:2147483647';document.body.appendChild(d);return 'green'})()","origin":"file://"}"#;
    let ungreen = r#"{"tab":"$TAB","action":"evaluate","expression":"(()=>{document.getElementById('cmpgreen')?.remove();return 'gone'})()","origin":"file://"}"#;
    s.extend([
        o(Capture("cmp_20_page", false)),
        Wait(1500),
        Step::App(Message::QuickOpen),
        Wait(900),
        o(Capture("cmp_21_dialog", false)),
        Wait(1500),
        o(CheckDialog("cmp_21_dialog", "cmp_20_page", false)),
        Step::Browser(Call(31, "meninx_browser_act", green)),
        Step::Browser(Expect(31, true, "green", t)),
        Wait(700),
        o(Capture("cmp_22_dialog_live", false)),
        Wait(1500),
        o(CheckDialog("cmp_22_dialog_live", "cmp_20_page", true)),
        Step::App(Message::CloseModal),
        Step::Browser(Call(32, "meninx_browser_act", ungreen)),
        Step::Browser(Expect(32, true, "gone", t)),
        Wait(900),
        o(Capture("cmp_23_dialog_closed", false)),
        Wait(1500),
        o(CheckComposed("cmp_23_dialog_closed", "cmp_20_page")),
    ]);
    // Docked DevTools (CEF's own, a child window like the page): a menu over them.
    s.extend([
        Log("--- composited UI over docked DevTools and the DevTools window"),
        o(DockDevTools(DevToolsDock::Bottom)),
        Wait(3500),
        o(Capture("cmp_30_devtools", false)),
        Wait(1500),
        o(OpenOverDevTools(Ov::ItemMenu)),
    ]);
    check(&mut s, "cmp_31_devtools_menu", "cmp_30_devtools");
    s.extend([
        o(Close(Ov::ItemMenu)),
        Wait(300),
        // In their own window: its whole content is the DevTools' widget, composited.
        o(DockDevTools(DevToolsDock::Window)),
        Wait(4000),
        o(CaptureDevTools("cmp_32_devtools_window")),
        Wait(1500),
        o(CheckDevToolsWindow("cmp_32_devtools_window")),
        o(DockDevTools(DevToolsDock::Bottom)),
        Wait(2500),
        o(CloseDevTools),
        Wait(900),
    ]);
    // The detail area in its own window (the user's report): the page reaches the window's
    // edges there, whose resize grips stay the window's; menus and dialogs composited there.
    s.extend([
        Log("--- composited UI in the detail window"),
        o(Grips(false, false)),
        Step::App(Message::DetailWindow(crate::detail_window::WinMsg::Popout)),
        Step::Pop(super::detail_window_steps::PStep::WaitWindow(true, 10_000)),
        Wait(3000),
        o(Grips(true, true)),
        o(CaptureDetail("cmp_40_detail_window")),
        Wait(1500),
        Step::Windowed(WStep::ItemMenuAt(300.0, 220.0)),
        Wait(500),
        o(CaptureDetail("cmp_41_detail_menu")),
        Wait(1500),
        o(CheckComposed("cmp_41_detail_menu", "cmp_40_detail_window")),
        Step::Windowed(WStep::CloseItemMenu),
        Wait(400),
        Step::Windowed(WStep::DetailDialog),
        Wait(900),
        o(CaptureDetail("cmp_42_detail_dialog")),
        Wait(1500),
        o(CheckDialog("cmp_42_detail_dialog", "cmp_40_detail_window", false)),
        Step::Windowed(WStep::CloseModal),
        Wait(500),
        Step::App(Message::DetailWindow(crate::detail_window::WinMsg::Merge)),
        Step::Pop(super::detail_window_steps::PStep::WaitWindow(false, 5000)),
        Wait(1000),
    ]);
    s.extend(tail.into_iter().skip(stop));
    s
}

/// (width, height, RGBA) of a composed capture, or why it failed.
type Composed = Result<(u32, u32, Vec<u8>), String>;
static CAPTURES: Mutex<Vec<(&'static str, Composed)>> = Mutex::new(Vec::new());

/// What was asked when a capture was taken: the window, its logical width, the input holes and
/// the passive rectangles (UI that takes no clicks) of its shown windowed views (window px).
#[derive(Debug, Clone)]
struct Asked {
    hwnd: isize,
    logical_width: f32,
    holes: Vec<meninx_web::PxRect>,
    passive: Vec<meninx_web::PxRect>,
}

static CAPTURE_ASKED: Mutex<Vec<(&'static str, Asked)>> = Mutex::new(Vec::new());
static TIPS_CAPTURED: AtomicU64 = AtomicU64::new(0);

/// [`OStep::Capture`] and its kin: window `hwnd` (`logical_width` wide in logical px).
fn capture(sc: &mut Script, hwnd: Option<isize>, logical_width: f32, name: &'static str, only_tip: bool) {
    let Some(hwnd) = hwnd else {
        sc.check(false, &format!("{name}: no window handle"));
        return;
    };
    let views: Vec<_> = meninx_web::applied_holes(hwnd).into_iter().filter(|v| v.visible).collect();
    let holes: Vec<_> = views.iter().flat_map(|v| v.holes.clone()).collect();
    let passive: Vec<_> = views.iter().flat_map(|v| v.passive.clone()).collect();
    if only_tip && ((holes.is_empty() && passive.is_empty()) || TIPS_CAPTURED.load(Relaxed) >= 3) {
        return;
    }
    if only_tip {
        TIPS_CAPTURED.fetch_add(1, Relaxed);
    }
    CAPTURE_ASKED.lock().unwrap().push((name, Asked { hwnd, logical_width, holes, passive }));
    capture_hwnd(sc, hwnd, name);
}

/// Captures window `hwnd` as DWM composes it under `name` (`cmp_*.png`), on a helper thread.
fn capture_hwnd(sc: &Script, hwnd: isize, name: &'static str) {
    let evidence = sc.evidence.clone();
    // Windows.Graphics.Capture waits for a frame: off the UI thread (AGENTS.md).
    std::thread::spawn(move || {
        let r = meninx_web::testing::capture_composed(hwnd);
        if let Ok((w, h, rgba)) = &r {
            let path = evidence.join(format!("{name}.png"));
            let saved = (|| -> anyhow::Result<()> {
                let file = std::io::BufWriter::new(std::fs::File::create(&path)?);
                let mut enc = png::Encoder::new(file, *w, *h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header()?.write_image_data(rgba)?;
                Ok(())
            })();
            log(&format!("composed capture {} ({w}x{h}) {saved:?}", path.display()));
        }
        CAPTURES.lock().unwrap().push((name, r));
    });
}

fn luma(p: &[u8]) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

/// Width, height, the capture, its base capture (RGBA) and what was asked at the capture.
type Captures = (u32, u32, Vec<u8>, Vec<u8>, Asked);

/// The captures `name` and `base` (same size) and what was asked at `name`; checks a failure.
fn captures(sc: &mut Script, name: &'static str, base: &'static str) -> Option<Captures> {
    let asked = CAPTURE_ASKED.lock().unwrap().iter().find(|(n, _)| *n == name).map(|(_, a)| a.clone())?;
    let caps = CAPTURES.lock().unwrap();
    let get = |n: &str| caps.iter().find(|(m, _)| *m == n).map(|(_, r)| r.clone());
    let (Some(Ok((w, h, shot))), Some(Ok((bw, bh, page)))) = (get(name), get(base)) else {
        let why = format!("{name}: composed captures ready ({:?} / {:?})", get(name).map(|r| r.err()), get(base).map(|r| r.err()));
        drop(caps);
        sc.check(false, &why);
        return None;
    };
    drop(caps);
    if (w, h) != (bw, bh) {
        sc.check(false, &format!("{name}: capture size {w}x{h} differs from {base} {bw}x{bh}"));
        return None;
    }
    Some((w, h, shot, page, asked))
}

/// [`OStep::CheckComposed`]: for each piece of UI over the page in capture `name` (an input
/// hole, so the card is it grown by `meninx_web::composite`'s inset; or a passive rectangle, UI
/// that takes no clicks, as it is), the band 2..8 px outside the card shows the page (where the
/// capture `base` is bright, at least 40 % of its brightness: a shadow darkens, the app's
/// background replaces), the card's middle is opaque UI, a click on the card goes to the app
/// (to the page for passive UI) and one in the band to the page.
fn check_composed(sc: &mut Script, name: &'static str, base: &'static str) {
    if !CAPTURE_ASKED.lock().unwrap().iter().any(|(n, _)| *n == name) {
        return; // not captured (a sweep point without a tooltip)
    }
    let Some((w, h, shot, page, asked)) = captures(sc, name, base) else { return };
    let hwnd = asked.hwnd;
    let scale = w as f32 / asked.logical_width.max(1.0);
    let inset = (meninx_web::composite::INPUT_INSET * scale).round() as i32;
    let composite = meninx_web::composite();
    let px = |img: &[u8], x: i32, y: i32| -> Option<[u8; 4]> {
        (x >= 0 && y >= 0 && x < w as i32 && y < h as i32).then(|| {
            let i = (y as usize * w as usize + x as usize) * 4;
            [img[i], img[i + 1], img[i + 2], img[i + 3]]
        })
    };
    let pages = meninx_web::testing::windowed_page_rects(hwnd);
    if asked.holes.is_empty() && asked.passive.is_empty() {
        // Nothing over the page (a closed dialog, the base itself): the page shows as in the
        // base, and takes the clicks.
        let Some(&(x, y, pw, ph)) = pages.first() else {
            sc.check(false, &format!("{name}: a windowed page is shown"));
            return;
        };
        let (mx, my) = (x + pw as i32 / 2, y + ph as i32 / 2);
        let same = px(&shot, mx, my).zip(px(&page, mx, my)).is_some_and(|(c, b)| (luma(&c) - luma(&b)).abs() < 30.0);
        sc.check(same, &format!("{name}: the page shows as before at ({mx},{my})"));
        sc.check(meninx_web::testing::page_takes_click(hwnd, mx, my), &format!("{name}: a click on the page ({mx},{my}) goes to it"));
        return;
    }
    let page_rect = pages.first().copied();
    // The card of each piece: plan ② insets an input hole by `INPUT_INSET`; plan ①'s holes reach
    // the shadow's extent past it (`main.rs`, `style::modal_card`: 24 px left / top / right, 32
    // px below), except on sides the page's edge clipped. Passive UI is its own rectangle.
    let (sl, st, sr, sb) = [24.0f32, 24.0, 24.0, 32.0].map(|v| (v * scale).round() as i32).into();
    // A resize grip's hole (`grip_over_web`: a thin strip along the window's edge, nothing
    // drawn) is no card.
    let grip = (8.0 * scale).ceil() as u32;
    let mut cards: Vec<((i32, i32, i32, i32), bool)> = asked
        .holes
        .iter()
        .filter(|h| h.width.min(h.height) > grip)
        .map(|h| {
            let (x0, y0, x1, y1) = (h.x, h.y, h.x + h.width as i32, h.y + h.height as i32);
            if composite {
                return ((x0 - inset, y0 - inset, x1 + inset, y1 + inset), false);
            }
            let Some((px, py, pw, ph)) = page_rect else { return ((x0, y0, x1, y1), false) };
            let clipped = |a: i32, b: i32| (a - b).abs() <= 1;
            (
                (
                    if clipped(x0, px) { x0 } else { x0 + sl },
                    if clipped(y0, py) { y0 } else { y0 + st },
                    if clipped(x1, px + pw as i32) { x1 } else { x1 - sr },
                    if clipped(y1, py + ph as i32) { y1 } else { y1 - sb },
                ),
                false,
            )
        })
        .collect();
    cards.extend(asked.passive.iter().map(|r| ((r.x, r.y, r.x + r.width as i32, r.y + r.height as i32), true)));
    for (k, &((cx0, cy0, cx1, cy1), passive)) in cards.iter().enumerate() {
        // A band pixel under another card (a nested pop-over over its parent) shows that card.
        let in_other = |x: i32, y: i32| {
            cards.iter().enumerate().any(|(j, (c, _))| j != k && x >= c.0 - 1 && y >= c.1 - 1 && x < c.2 + 1 && y < c.3 + 1)
        };
        let on_page = |x: i32, y: i32| pages.iter().any(|&(px0, py0, pw, ph)| x >= px0 + 2 && y >= py0 + 2 && x < px0 + pw as i32 - 2 && y < py0 + ph as i32 - 2);
        let (mut bright, mut shows_page, mut worst) = (0u32, 0u32, f32::MAX);
        let mut band_click = None;
        for d in 2..8 {
            let ring: Vec<(i32, i32)> = (cx0 - d..cx1 + d)
                .flat_map(|x| [(x, cy0 - d), (x, cy1 - 1 + d)])
                .chain((cy0 - d..cy1 + d).flat_map(|y| [(cx0 - d, y), (cx1 - 1 + d, y)]))
                .collect();
            for (x, y) in ring {
                if !on_page(x, y) || in_other(x, y) {
                    continue;
                }
                let (Some(c), Some(b)) = (px(&shot, x, y), px(&page, x, y)) else { continue };
                if luma(&b) < 150.0 {
                    continue;
                }
                bright += 1;
                let ratio = luma(&c) / luma(&b);
                worst = worst.min(ratio);
                if ratio >= 0.4 {
                    shows_page += 1;
                }
                if band_click.is_none() && d == 5 {
                    band_click = Some((x, y));
                }
            }
        }
        let (mx, my) = ((cx0 + cx1) / 2, (cy0 + cy1) / 2);
        let middle = px(&shot, mx, my).zip(px(&page, mx, my));
        let kind = if passive { "passive UI" } else { "card" };
        log(&format!(
            "{name}: {kind} ({cx0},{cy0})-({cx1},{cy1}), band: {shows_page}/{bright} bright page px show the page (worst ratio {worst:.2}), middle {middle:?}, composite {composite}"
        ));
        if bright > 20 {
            sc.check(
                shows_page as f32 >= bright as f32 * 0.9,
                &format!("{name}: the page shows right outside the {kind} at ({cx0},{cy0})-({cx1},{cy1}) ({shows_page}/{bright} px, worst {worst:.2})"),
            );
        }
        if let Some((c, b)) = middle
            && luma(&b) >= 150.0
            && !passive
        {
            sc.check(luma(&c) < 0.6 * luma(&b), &format!("{name}: the card's middle is the card, not the page ({c:?} over {b:?})"));
        }
        if passive {
            // A tooltip or the drag ghost takes no clicks: the page under it keeps them.
            sc.check(meninx_web::testing::page_takes_click(hwnd, mx, my) == on_page(mx, my), &format!("{name}: a click on the passive UI ({mx},{my}) goes to what is under it"));
        } else {
            sc.check(!meninx_web::testing::page_takes_click(hwnd, mx, my), &format!("{name}: a click on the card ({mx},{my}) goes to the app"));
        }
        if let Some((x, y)) = band_click {
            sc.check(meninx_web::testing::page_takes_click(hwnd, x, y), &format!("{name}: a click right beside the {kind} ({x},{y}) goes to the page"));
        }
    }
}

/// [`OStep::CheckDialog`].
fn check_dialog(sc: &mut Script, name: &'static str, base: &'static str, green: bool) {
    let Some((w, h, shot, page, asked)) = captures(sc, name, base) else {
        sc.check(false, &format!("{name}: captured"));
        return;
    };
    let hwnd = asked.hwnd;
    let views: Vec<_> = meninx_web::applied_holes(hwnd).into_iter().filter(|v| v.visible).collect();
    let Some(&(x, y, pw, ph)) = meninx_web::testing::windowed_page_rects(hwnd).first() else {
        sc.check(false, &format!("{name}: the page's window is shown under the dialog (composited: {})", meninx_web::composite()));
        return;
    };
    sc.check(!views.is_empty() && views.iter().all(|v| !v.input), &format!("{name}: the page's window is disabled under the dialog ({} shown)", views.len()));
    // Every click on the page goes to the app (the dialog's backdrop or card).
    let points = [(0.5, 0.5), (0.05, 0.05), (0.95, 0.05), (0.05, 0.95), (0.95, 0.95)];
    let to_page: Vec<_> = points
        .iter()
        .map(|(fx, fy)| (x + (pw as f32 * fx) as i32, y + (ph as f32 * fy) as i32))
        .filter(|&(px, py)| meninx_web::testing::page_takes_click(hwnd, px, py))
        .collect();
    sc.check(to_page.is_empty(), &format!("{name}: clicks on the page under the dialog go to the app (to the page: {to_page:?})"));
    // The page's pixels under the backdrop: darkened (0.45 × the backdrop's 0.45 ≈ 0.2 of the
    // page), not the app's background; with `green`, the live page painted green shows.
    let (mut bright, mut dimmed, mut n, mut greenish) = (0u32, 0u32, 0u32, 0u32);
    for py in (y.max(0)..(y + ph as i32).min(h as i32)).step_by(4) {
        for px in (x.max(0)..(x + pw as i32).min(w as i32)).step_by(4) {
            let i = (py as usize * w as usize + px as usize) * 4;
            let (c, b) = (&shot[i..i + 3], &page[i..i + 3]);
            n += 1;
            if c[1] as f32 > 1.4 * c[0] as f32 && c[1] as f32 > 1.4 * c[2] as f32 && c[1] > 15 {
                greenish += 1;
            }
            if luma(b) >= 150.0 {
                bright += 1;
                let r = luma(c) / luma(b);
                if (0.08..=0.45).contains(&r) {
                    dimmed += 1;
                }
            }
        }
    }
    log(&format!("{name}: page ({x},{y},{pw},{ph}) under the dialog: {dimmed}/{bright} bright page px dimmed, {greenish}/{n} green"));
    if green {
        sc.check(greenish as f32 >= n as f32 * 0.4, &format!("{name}: the live page (painted green meanwhile) shows under the dialog ({greenish}/{n} px green)"));
    } else {
        sc.check(bright > 20 && dimmed as f32 >= bright as f32 * 0.5, &format!("{name}: the page shows dimmed under the dialog's backdrop ({dimmed}/{bright} px)"));
    }
}

/// [`OStep::CheckDevToolsWindow`]: the DevTools window as DWM composes it shows the DevTools'
/// own picture where their view is (composited, the widget's pixels transparent).
fn check_devtools_window(sc: &mut Script, name: &'static str, view: Option<meninx_web::WebView>) {
    let Some(asked) = CAPTURE_ASKED.lock().unwrap().iter().find(|(n, _)| *n == name).map(|(_, a)| a.clone()) else {
        sc.check(false, &format!("{name}: captured"));
        return;
    };
    let cap = CAPTURES.lock().unwrap().iter().find(|(n, _)| *n == name).map(|(_, r)| r.clone());
    let (Some(Ok((w, h, shot))), Some(view)) = (cap, view) else {
        sc.check(false, &format!("{name}: a capture of the DevTools window and their view"));
        return;
    };
    let (Some(&(x, y, _, _)), Some((dw, dh, own))) = (meninx_web::testing::windowed_page_rects(asked.hwnd).first(), meninx_web::testing::capture_windowed_view(&view)) else {
        sc.check(false, &format!("{name}: the DevTools' window is shown in their window"));
        return;
    };
    let (mut n, mut same) = (0u32, 0u32);
    for py in (0..dh as i32).step_by(5) {
        for px in (0..dw as i32).step_by(5) {
            let (sx, sy) = (x + px, y + py);
            if sx < 0 || sy < 0 || sx >= w as i32 || sy >= h as i32 {
                continue;
            }
            let i = (sy as usize * w as usize + sx as usize) * 4;
            let j = (py as usize * dw as usize + px as usize) * 4;
            n += 1;
            if (0..3).all(|k| shot[i + k].abs_diff(own[j + k]) <= 24) {
                same += 1;
            }
        }
    }
    log(&format!("{name}: {same}/{n} px of the DevTools window equal their own picture"));
    sc.check(n > 100 && same as f32 >= n as f32 * 0.9, &format!("{name}: the DevTools window shows its DevTools composited ({same}/{n} px)"));
}

// ------------------------------------------------------------------ pinned cursor

/// Where the script pins the cursor (window logical coordinates).
static HOVER: Mutex<Option<Point>> = Mutex::new(None);

/// Script runs: wraps the window's content so the cursor is the pinned one ([`OStep::HoverPage`])
/// for every event and draw. iced's tooltips close on the next redraw unless the cursor (the
/// real one otherwise) stays over their button.
pub(crate) fn hover_pin<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    HoverPin { content }.boxed()
}

struct HoverPin<'a> {
    content: Element<'a, Message>,
}

fn pinned(cursor: mouse::Cursor) -> mouse::Cursor {
    match *HOVER.lock().unwrap() {
        Some(p) => mouse::Cursor::Available(p),
        None => cursor,
    }
}

impl advanced_widget::Meta for HoverPin<'_> {}

impl iced::advanced::Widget<Message, iced::Theme, iced::Renderer> for HoverPin<'_> {
    fn size(&self) -> Size<Length> {
        self.content.size()
    }

    fn tag(&self) -> advanced_widget::tree::Tag {
        self.content.tag()
    }

    fn state(&self) -> advanced_widget::tree::State {
        self.content.state()
    }

    fn diff(&mut self, tree: &mut Tree) {
        self.content.diff(tree);
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        self.content.layout(tree, renderer, limits);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.operate(tree, layout, viewport, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content
            .update(tree, event, layout, pinned(cursor), renderer, shell, viewport);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content
            .draw(tree, renderer, theme, style, layout, pinned(cursor), viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content
            .mouse_interaction(tree, layout, pinned(cursor), viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content
            .overlay(tree, layout, renderer, viewport, translation, window)
    }
}
