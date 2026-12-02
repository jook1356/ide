//! App script steps for windowed browsers (spike, `MENINX_BROWSER_WINDOWED=1`,
//! `meninx_web::WindowedHost`): `MENINX_APP_SCRIPT_ONLY=windowed`. A browser tab as a native child
//! window, checked on real-window captures (`win_*.png`: the screen where the app window is; iced's
//! `window::screenshot` has only iced's pixels): the page placed over its pane, the item menu and a
//! toast cut out of it, a dialog freezing it into a dimmed snapshot, a second tab hiding it, the
//! hidden tab still captured over CDP, a resize, F12 posted to the page's own input window reaching
//! the app (DevTools open). A child module of `script.rs`: it uses the script's helpers.

use super::*;
use super::browser_steps::BStep;
use crate::detail::DetailMsg;
use crate::item_menu::ItemMenu;
use crate::pc::Pc;

#[derive(Debug, Clone)]
pub(super) enum WStep {
    /// Write the fixture page (`windowed-fixture.html`; `true`: the second tab's,
    /// `windowed-second.html`) into the data dir; `$URL` is its address.
    WriteFixture(bool),
    /// The shown browser tab is windowed and its browser exists.
    WaitWindowed(u64),
    /// A capture of the app window as it is on screen, `win_<name>.png`.
    RealShot(&'static str),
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
    // Every overlay over the windowed page is cut out of it (`script_overlays.rs`).
    s.extend(super::overlay_steps::steps());
    s.extend(shutdown());
    s
}

fn w(x: WStep) -> Step {
    Step::Windowed(x)
}

fn b(x: BStep) -> Step {
    Step::Browser(x)
}

fn steps() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab, WaitDevTools};
    use Step::{FillNew, Log, MarkP2, Submit, Wait, WaitCreated, WaitText};
    use WStep::*;
    let t = 20_000;
    vec![
        Log("--- windowed browser: placement, cut-outs, freeze, hide, CDP, keys"),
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
        Wait(800),
        w(RealShot("01_tab")),
        // CDP on the shown windowed page: input inside the browser, a screenshot.
        b(Call(3, "meninx_browser_act", r##"{"tab":"$TAB","action":"type","selector":"#t","text":"한글 ok","origin":"file://"}"##)),
        b(Expect(3, true, "typed", t)),
        b(Call(4, "meninx_browser_screenshot", r#"{"tab":"$TAB","origin":"file://"}"#)),
        b(Expect(4, true, "\"data\":\"iVBOR", t)),
        // The item menu over the page: its rectangle is cut out of the browser window.
        w(ItemMenuAt(800.0, 200.0)),
        Wait(500),
        w(RealShot("02_item_menu")),
        w(CloseItemMenu),
        Wait(300),
        w(RealShot("03_menu_closed")),
        w(Toast),
        Wait(500),
        w(RealShot("04_toast")),
        w(ToggleOpenItems),
        Wait(500),
        w(RealShot("04b_open_items_popover")),
        w(ToggleOpenItems),
        Wait(300),
        // A dialog's backdrop: the page freezes into a snapshot under it.
        w(QuickOpen),
        Wait(700),
        w(RealShot("05_modal")),
        w(CloseModal),
        Wait(700),
        w(RealShot("06_modal_closed")),
        // A second tab: the first one hides; an agent still captures it over CDP.
        w(WriteFixture(true)),
        b(Call(5, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(5, true, "\"tab\":\"tab-", t)),
        Wait(1_000),
        w(RealShot("07_second_tab")),
        b(Call(6, "meninx_browser_screenshot", r#"{"tab":"$TAB","origin":"file://"}"#)),
        b(Expect(6, true, "\"data\":\"iVBOR", t)),
        b(Call(7, "meninx_browser_act", r#"{"tab":"$TAB","action":"evaluate","expression":"document.visibilityState","origin":"file://"}"#)),
        b(Expect(7, true, "", t)),
        Wait(500),
        w(RealShot("08_after_hidden_capture")),
        w(ShowFirstTab),
        Wait(800),
        w(RealShot("09_first_tab_again")),
        w(Resize(1100.0, 720.0)),
        Wait(1_000),
        w(RealShot("10_resized")),
        w(Resize(1440.0, 880.0)),
        Wait(800),
        // F12 pressed in the page (posted to its input window) opens the tab's DevTools.
        w(PostF12),
        b(WaitDevTools(Some(crate::ui_state::DevToolsDock::Bottom), t)),
        Wait(800),
        w(RealShot("11_devtools_from_page_f12")),
    ]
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
            let saved = pc.win.hwnd.and_then(meninx_web::testing::capture_window_on_screen).map(|(w, h, rgba)| {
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
                task = app.update(pc, Message::ItemMenu(Some(m)));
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
        WStep::PostF12 => {
            let view = app.shown_browser().and_then(|id| app.browser_view_of(id));
            let posted = view.is_some_and(|v| {
                v.set_focus(true);
                meninx_web::testing::post_key_to_windowed_page(&v, 0x7B)
            });
            sc.check(posted, "F12 posted to the page's input window");
            true
        }
    };
    (next, task)
}
