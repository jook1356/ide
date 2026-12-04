//! App script steps for browser control (`browser_agent.rs`, `docs/browser-control.md`): the
//! `meninx_browser_*` tools as the server hands them over (after its approval), on real CEF
//! pages: open a local fixture page, list, the site question, read text / DOM / console, type,
//! click, key, scroll, wait, evaluate (value, promise, error), a screenshot of the shown tab and
//! of the hidden session page, a page that moved to another site, navigate. Then the tab's
//! 개발자 도구 (`devtools_ui.rs`): F12 docks them below, moved right, into a window, back
//! below and closed; docked ones must paint. Screenshots `browser_01_tab`,
//! `browser_02_devtools_bottom`, `browser_03_devtools_right`. A child module of `script.rs`: it uses the script's helpers.

use crate::pc::Pc;
use super::*;
use crate::browser_agent::{SCRIPT_REQUESTS, script_reply};
use crate::devtools_ui::DevToolsMsg;
use crate::ui_state::DevToolsDock;

#[derive(Debug, Clone)]
pub(super) enum BStep {
    /// Write the fixture page into the data dir.
    WriteFixture,
    /// Serve a page on this PC's `127.0.0.1:<port>` (`$HTTP`): a Local tab must reach it
    /// directly, also when `web/cef/Local State` names a remote server's profile last used
    /// (`docs/remote-browser.md`, "Start-up profile").
    ServeLoopback,
    /// Call a tool as the server would (`$URL`: the fixture's address, `$TAB`: the opened tab).
    Call(u64, &'static str, &'static str),
    /// The answer of call `n`: ok or not, containing this text.
    Expect(u64, bool, &'static str, u64),
    /// Keep the tab id of call `n`'s answer as `$TAB`.
    SaveTab(u64),
    /// 개발자 도구 of the shown browser tab.
    DevTools(DtAct),
    /// Wait until the shown tab's DevTools are at this place (`None`: closed); docked ones must
    /// sit below / right of the page and have painted their UI.
    WaitDevTools(Option<DevToolsDock>, u64),
    /// Open and close the shown tab's DevTools this many times in one step, then open them
    /// again: each closed one is gone before CEF created its browser, which CEF then reports
    /// to a closed view (`docs/browser-devtools.md`, "Closed before created").
    DevToolsChurn(u32),
    /// Note how many CEF browsers exist (`meninx_web::live_browsers`) once that count stayed
    /// the same for half a second (closing ones are gone), waiting at most this long.
    MarkBrowsers(u64),
    /// Wait until as many CEF browsers exist as noted: none is left of closed views.
    WaitBrowsers(u64),
}

#[derive(Debug, Clone, Copy)]
pub(super) enum DtAct {
    /// F12.
    Key,
    Dock(DevToolsDock),
    Close,
}

fn b(x: BStep) -> Step {
    Step::Browser(x)
}

/// CEF browsers noted by [`BStep::MarkBrowsers`]; while marking, the count and since when.
static BROWSERS: Mutex<usize> = Mutex::new(0);
static BROWSERS_SEEN: Mutex<Option<(usize, Duration)>> = Mutex::new(None);

/// The fixture's address and the opened tab.
static STATE: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
/// `$HTTP`: the loopback page's origin (`ServeLoopback`).
static HTTP: Mutex<String> = Mutex::new(String::new());

/// Sets `$URL` (the windowed steps' own fixture, `script_windowed.rs`).
pub(super) fn set_url(url: String) {
    STATE.lock().unwrap().0 = url;
}

/// Sets `$TAB` (the windowed input steps put the windowed checks' tab back, `script_windowed_input.rs`).
pub(super) fn set_tab(tab: String) {
    STATE.lock().unwrap().1 = tab;
}

/// `$TAB`: the tab id kept by `SaveTab`.
pub(super) fn tab() -> String {
    STATE.lock().unwrap().1.clone()
}

const FIXTURE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Browser fixture</title></head>
<body style="font: 16px sans-serif">
<h1>Browser fixture</h1>
<input id="q" placeholder="type here"> <button id="go">Go</button>
<p id="out">ready</p>
<div style="height: 3000px"></div>
<p id="end">end</p>
<script>
const out = document.getElementById('out');
const q = document.getElementById('q');
document.getElementById('go').addEventListener('click', () => {
  out.textContent = 'clicked ' + q.value;
  console.log('FIXTURE clicked');
});
q.addEventListener('keydown', (e) => { if (e.key === 'Enter') out.textContent = 'enter ' + q.value; });
console.warn('FIXTURE loaded');
</script></body></html>
"#;

/// Run the browser steps before the server stop.
pub(super) fn splice(steps: &mut Vec<Step>) {
    let at = steps.iter().position(
        |s| matches!(s, Step::Log(t) if t.starts_with("--- stop the server from the settings page")),
    );
    if let Some(at) = at {
        steps.splice(at..at, self::steps());
    }
}

/// `MENINX_APP_SCRIPT_ONLY=browser`: startup, these steps and the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    let mut s = vec![
        Log("--- startup (browser only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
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
    use BStep::*;
    use Step::{FillNew, Log, MarkP2, Shot, Submit, Wait, WaitCreated, WaitText};
    let t = 20_000;
    vec![
        Log("--- browser control: tools on real pages"),
        FillNew {
            repo: Repo::Test,
            provider: "shell",
            title: "browser",
        },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        // This PC's loopback in a Local tab (not through a server's browser proxy).
        b(ServeLoopback),
        b(Call(40, "meninx_browser_open", r#"{"url":"$HTTP/"}"#)),
        b(Expect(40, true, "\"tab\":\"tab-", t)),
        b(SaveTab(40)),
        b(Call(41, "meninx_browser_read", r#"{"tab":"$TAB","what":"text","max_chars":200,"origin":"$HTTP"}"#)),
        b(Expect(41, true, "loopback page of this PC", t)),
        b(WriteFixture),
        b(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(1, true, "\"tab\":\"tab-", t)),
        b(SaveTab(1)),
        b(Call(2, "meninx_browser_list", "{}")),
        b(Expect(2, true, "browser-fixture.html", t)),
        b(Call(3, "meninx.browser.site", r#"{"tab":"$TAB"}"#)),
        b(Expect(3, true, "\"origin\":\"file://\"", t)),
        b(Call(4, "meninx_browser_read", r#"{"tab":"$TAB","what":"text","max_chars":20000,"origin":"file://"}"#)),
        b(Expect(4, true, "ready", t)),
        b(Call(5, "meninx_browser_act", r##"{"tab":"$TAB","action":"type","selector":"#q","text":"hello 한글","origin":"file://"}"##)),
        b(Expect(5, true, "typed 8 characters", t)),
        b(Call(6, "meninx_browser_act", r##"{"tab":"$TAB","action":"click","selector":"#go","origin":"file://"}"##)),
        b(Expect(6, true, "clicked #go", t)),
        b(Call(7, "meninx_browser_read", r##"{"tab":"$TAB","what":"text","selector":"#out","max_chars":100,"origin":"file://"}"##)),
        b(Expect(7, true, "clicked hello 한글", t)),
        b(Call(8, "meninx_browser_act", r##"{"tab":"$TAB","action":"type","selector":"#q","text":"!","origin":"file://"}"##)),
        b(Expect(8, true, "typed", t)),
        b(Call(9, "meninx_browser_act", r#"{"tab":"$TAB","action":"key","key":"Enter","origin":"file://"}"#)),
        b(Expect(9, true, "pressed Enter", t)),
        b(Call(10, "meninx_browser_act", r#"{"tab":"$TAB","action":"wait","text":"enter hello","timeout_ms":5000,"origin":"file://"}"#)),
        b(Expect(10, true, "found after", t)),
        b(Call(11, "meninx_browser_read", r#"{"tab":"$TAB","what":"console","limit":50,"origin":"file://"}"#)),
        b(Expect(11, true, "[info] FIXTURE clicked", t)),
        b(Call(12, "meninx_browser_read", r##"{"tab":"$TAB","what":"dom","selector":"#go","max_chars":500,"origin":"file://"}"##)),
        b(Expect(12, true, "<button id=\"go\">Go</button>", t)),
        b(Call(13, "meninx_browser_act", r#"{"tab":"$TAB","action":"evaluate","expression":"1 + 2","origin":"file://"}"#)),
        b(Expect(13, true, "3", t)),
        b(Call(14, "meninx_browser_act", r#"{"tab":"$TAB","action":"evaluate","expression":"new Promise(r => setTimeout(() => r({late: true}), 100))","origin":"file://"}"#)),
        b(Expect(14, true, "\"late\": true", t)),
        b(Call(15, "meninx_browser_act", r#"{"tab":"$TAB","action":"evaluate","expression":"nope()","origin":"file://"}"#)),
        b(Expect(15, false, "JavaScript error: ReferenceError", t)),
        b(Call(16, "meninx_browser_act", r##"{"tab":"$TAB","action":"scroll","selector":"#end","origin":"file://"}"##)),
        b(Expect(16, true, "\"scroll\"", t)),
        b(Call(17, "meninx_browser_act", r#"{"tab":"$TAB","action":"scroll","dx":0,"dy":-100000,"origin":"file://"}"#)),
        b(Expect(17, true, "\"y\":0", t)),
        b(Call(18, "meninx_browser_act", r##"{"tab":"$TAB","action":"wait","selector":"#missing","timeout_ms":500,"origin":"file://"}"##)),
        b(Expect(18, false, "not found within 500 ms", t)),
        b(Call(19, "meninx_browser_screenshot", r#"{"tab":"$TAB","origin":"file://"}"#)),
        b(Expect(19, true, "\"data\":\"iVBOR", t)),
        Wait(300),
        Shot("browser_01_tab"),
        // There is no session page beside the browser tabs.
        b(Call(20, "meninx_browser_act", r#"{"tab":"page","action":"evaluate","expression":"document.readyState","origin":"about:"}"#)),
        b(Expect(20, false, "no tab `page`", t)),
        // The tab shows another site than the approved one.
        b(Call(22, "meninx_browser_read", r#"{"tab":"$TAB","what":"text","max_chars":100,"origin":"https://example.com"}"#)),
        b(Expect(22, false, "another site", t)),
        b(Call(23, "meninx_browser_act", r#"{"tab":"$TAB","action":"navigate","url":"data:text/html,<p>moved here</p>"}"#)),
        b(Expect(23, true, "\"url\":\"data:", t)),
        b(Call(24, "meninx_browser_read", r#"{"tab":"$TAB","what":"text","max_chars":100,"origin":"data:"}"#)),
        b(Expect(24, true, "moved here", t)),
        b(Call(25, "meninx_browser_read", r#"{"tab":"tab-999999","what":"text","origin":"data:"}"#)),
        b(Expect(25, false, "no tab", t)),
        Log("--- browser developer tools: below, right, window, closed"),
        b(DevTools(DtAct::Dock(DevToolsDock::Bottom))),
        b(DevTools(DtAct::Close)),
        b(WaitDevTools(None, t)),
        b(DevTools(DtAct::Key)),
        b(WaitDevTools(Some(DevToolsDock::Bottom), t)),
        Wait(300),
        Shot("browser_02_devtools_bottom"),
        b(DevTools(DtAct::Dock(DevToolsDock::Right))),
        b(WaitDevTools(Some(DevToolsDock::Right), t)),
        Wait(300),
        Shot("browser_03_devtools_right"),
        b(DevTools(DtAct::Dock(DevToolsDock::Window))),
        b(WaitDevTools(Some(DevToolsDock::Window), t)),
        // The window stays (no CEF DevTools window: those crashed CEF's GPU process).
        Wait(2_000),
        b(WaitDevTools(Some(DevToolsDock::Window), t)),
        Shot("browser_04_devtools_window"),
        b(DevTools(DtAct::Dock(DevToolsDock::Bottom))),
        b(WaitDevTools(Some(DevToolsDock::Bottom), t)),
        b(DevTools(DtAct::Key)),
        b(WaitDevTools(None, t)),
        Log("--- browser developer tools: closed before created, opened again at once"),
        b(MarkBrowsers(t)),
        b(DevToolsChurn(8)),
        b(WaitDevTools(Some(DevToolsDock::Bottom), t)),
        // The closed ones' browsers are created (and closed) meanwhile.
        Wait(2_000),
        b(WaitDevTools(Some(DevToolsDock::Bottom), t)),
        b(DevToolsChurn(8)),
        b(DevTools(DtAct::Close)),
        b(WaitDevTools(None, t)),
        b(WaitBrowsers(t)),
    ]
}

/// Answers every request with a small page (the script's `ServeLoopback`).
fn serve_loopback(l: std::net::TcpListener) {
    use std::io::{BufRead, Write};
    for s in l.incoming().flatten() {
        std::thread::spawn(move || {
            let mut r = std::io::BufReader::new(&s);
            let mut first = String::new();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                if first.is_empty() {
                    first = h.trim().to_owned();
                }
            }
            crate::script::log(&format!("loopback page server: {first:?}"));
            let body = "<!doctype html><title>loopback</title><p>loopback page of this PC</p>";
            let _ = write!(
                &s,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
    }
}

fn fill(args: &str) -> String {
    let (url, tab) = STATE.lock().unwrap().clone();
    let http = HTTP.lock().unwrap().clone();
    args.replace("$URL", &url).replace("$TAB", &tab).replace("$HTTP", &http)
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: BStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let sid = sc.id(P2).unwrap_or_default();
    let next = match st {
        BStep::WriteFixture => {
            let data = std::env::var("MENINX_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
            let path = data.join("browser-fixture.html");
            let r = std::fs::write(&path, FIXTURE);
            let url = format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'));
            sc.check(r.is_ok(), &format!("fixture page written to {url} ({r:?})"));
            STATE.lock().unwrap().0 = url;
            true
        }
        BStep::ServeLoopback => {
            let r = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0));
            sc.check(r.is_ok(), &format!("loopback page server ({:?})", r.as_ref().map(|l| l.local_addr())));
            if let Ok(l) = r {
                let origin = format!("http://127.0.0.1:{}", l.local_addr().map(|a| a.port()).unwrap_or(0));
                *HTTP.lock().unwrap() = origin;
                std::thread::spawn(move || serve_loopback(l));
            }
            true
        }
        BStep::Call(n, tool, args) => {
            let args = fill(args);
            task = app.on_agent_request(pc, SCRIPT_REQUESTS + n, sid.clone(), tool.into(), args);
            true
        }
        BStep::Expect(n, ok, needle, ms) => match script_reply(SCRIPT_REQUESTS + n) {
            Some(r) => {
                let (got_ok, text) = match &r {
                    Ok(t) => (true, t.as_str()),
                    Err(t) => (false, t.as_str()),
                };
                let shown: String = text.chars().take(300).collect();
                sc.check(
                    got_ok == ok && text.contains(needle),
                    &format!("browser call {n}: ok {got_ok} (want {ok}), has {needle:?}: {shown}"),
                );
                true
            }
            None if el > Duration::from_millis(ms) => {
                sc.check(false, &format!("timeout: browser call {n} never answered"));
                true
            }
            None => false,
        },
        BStep::SaveTab(n) => {
            let tab = script_reply(SCRIPT_REQUESTS + n)
                .and_then(Result::ok)
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v["tab"].as_str().map(str::to_owned))
                .unwrap_or_default();
            sc.check(!tab.is_empty(), &format!("opened tab {tab}"));
            STATE.lock().unwrap().1 = tab;
            true
        }
        BStep::DevTools(act) => {
            let id = app.shown_browser();
            sc.check(id.is_some(), &format!("devtools {act:?}: a browser tab is shown"));
            if let Some(id) = id {
                let m = match act {
                    DtAct::Key => DevToolsMsg::ToggleShown,
                    DtAct::Dock(d) => DevToolsMsg::Dock(id, d),
                    DtAct::Close => DevToolsMsg::Close(id),
                };
                task = app.on_devtools(pc, m);
            }
            true
        }
        BStep::DevToolsChurn(n) => {
            let id = app.shown_browser();
            sc.check(id.is_some(), &format!("devtools churn {n}: a browser tab is shown"));
            if let Some(id) = id {
                for _ in 0..n {
                    let _ = app.on_devtools(pc, DevToolsMsg::Dock(id, DevToolsDock::Bottom));
                    let _ = app.on_devtools(pc, DevToolsMsg::Close(id));
                }
                task = app.on_devtools(pc, DevToolsMsg::Dock(id, DevToolsDock::Bottom));
            }
            true
        }
        BStep::MarkBrowsers(ms) => {
            let n = meninx_web::live_browsers();
            let mut seen = BROWSERS_SEEN.lock().unwrap();
            let since = match *seen {
                Some((m, since)) if m == n => since,
                _ => el,
            };
            *seen = Some((n, since));
            let steady = el.saturating_sub(since) >= Duration::from_millis(500);
            if steady || el > Duration::from_millis(ms) {
                *seen = None;
                *BROWSERS.lock().unwrap() = n;
                sc.check(steady, &format!("CEF browsers steady: {n}"));
                true
            } else {
                false
            }
        }
        BStep::WaitBrowsers(ms) => {
            let (want, now) = (*BROWSERS.lock().unwrap(), meninx_web::live_browsers());
            if now == want || el > Duration::from_millis(ms) {
                sc.check(now == want, &format!("CEF browsers back to {want}: {now}"));
                true
            } else {
                false
            }
        }
        BStep::WaitDevTools(want, ms) => match devtools_state(app, want) {
            Ok(what) => {
                sc.check(true, &format!("devtools {want:?}: {what}"));
                true
            }
            Err(why) if el > Duration::from_millis(ms) => {
                sc.check(false, &format!("timeout: devtools {want:?}: {why}"));
                true
            }
            Err(_) => false,
        },
    };
    (next, task)
}

/// Whether the shown tab's DevTools are at `want` (and docked ones painted), or why not.
fn devtools_state(app: &mut ServerApp, want: Option<DevToolsDock>) -> Result<String, String> {
    let id = app.shown_browser().ok_or("no browser tab shown")?;
    let has_window = app.devtools_windows.iter().any(|(_, t)| *t == id);
    let b = app.browser_mut(id).ok_or("no tab")?;
    let at = b.devtools.as_ref().map(|d| d.dock);
    if at != want {
        return Err(format!("at {at:?}"));
    }
    let (Some(page), Some(open)) = (&b.view, &b.devtools) else {
        return Ok("closed".into());
    };
    let dt = &open.view;
    if !dt.is_created() {
        return Err("front end not created yet".into());
    }
    let (Some(p), Some(d)) = (page.last_bounds(), dt.last_bounds()) else {
        return Err("not drawn yet".into());
    };
    let placed = match open.dock {
        DevToolsDock::Right => d.x >= p.x + p.width - 1.0 && (d.y - p.y).abs() < 40.0,
        DevToolsDock::Bottom => d.y >= p.y + p.height - 1.0 && (d.x - p.x).abs() < 1.0,
        // Drawn in its own window: its layout starts at that window's corner.
        DevToolsDock::Window => {
            has_window && d.x < 1.0 && d.y < 1.0
        }
    };
    if !placed {
        return Err(format!("page {p:?}, devtools {d:?}"));
    }
    // DevTools' UI has many colours; a blank or still loading front end has a few. Windowed
    // ones are read from their own browser window (they have no off-screen frames).
    let count = |px: &[[u8; 4]]| {
        let mut seen = std::collections::HashSet::new();
        for px in px.iter().step_by(7) {
            seen.insert([px[0], px[1], px[2]]);
        }
        seen.len()
    };
    let colours = if dt.is_windowed() {
        meninx_web::testing::capture_windowed_view(dt).map(|(_, _, rgba)| count(rgba.as_chunks::<4>().0))
    } else {
        let n = dt.take_frame_dump().map(|f| count(f.bgra.as_chunks::<4>().0));
        dt.request_frame_dump();
        n
    };
    match colours {
        Some(n) if n >= 24 => Ok(format!("page {p:?}, devtools {d:?}, {n} colours")),
        Some(n) => Err(format!("only {n} colours painted")),
        None if dt.is_windowed() => Err(format!("not shown: {:?}", meninx_web::windowed_state(dt))),
        None => Err("no frame yet".into()),
    }
}
