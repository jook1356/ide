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
    /// Where the shown page reaches an edge of the window, a press on the resize grip there
    /// goes to the app window, not to the page (`frame.rs` grips, `meninx_web::grip_over_web`);
    /// `.0`: some edge must be reached; `.1`: in the detail window (else the app window).
    Grips(bool, bool),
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
        OStep::Probe(on) => meninx_web::set_probe_color(on.then_some(PROBE)),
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
        OStep::Grips(must, detail) => check_grips(pc, sc, must, detail, page),
        OStep::ExpectTooltips => {
            let n = TIPS_REACHED.load(Relaxed);
            sc.check(n > 0, &format!("tooltips of the buttons above the page reached it in {n} sweep shots"));
        }
    }
    (true, task)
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
