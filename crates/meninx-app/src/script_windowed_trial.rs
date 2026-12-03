//! App script steps for the trial use checklist of windowed browsers (`docs/windowed-browser.md`,
//! "Trial use checklist"): `MENINX_APP_SCRIPT_ONLY=windowed-trial` with
//! `MENINX_BROWSER_WINDOWED=1`. The items of that list a script can check without OS input:
//!
//! - the app window maximised, restored, minimised and restored again, resized to several sizes
//!   (the app's own frame messages and iced's window tasks, on its own window): the page stays
//!   exactly over its pane (composites, `ExpectPlaced`) and the browser window is where the
//!   frame asked, as the OS has it;
//! - a dialog opened and closed three times: on every script tick the page's window is shown or
//!   its frozen snapshot is drawn, never neither (a blank pane);
//! - `alert` / `confirm` (the page's JavaScript dialogs: shown, answered over DevTools, the page
//!   carries on with the answer), the page's own context menu (a right click dispatched in the
//!   page), `target=_blank` and `window.open` (a new tab beside it in the app, windowed and
//!   placed), the clipboard both ways between the page and the app (the app's own clipboard API;
//!   the person's clipboard text is put back afterwards), every open page's window an OS drop
//!   target;
//! - many tabs over a longer run: CEF's GPU process exits (`exit_code=` in `cef.log`) counted
//!   after the first page painted.
//!
//! No OS input: clicks and keys in pages go through the DevTools protocol, the app's UI through
//! its own messages.

use super::*;
use super::browser_steps::BStep;
use super::windowed_steps::WStep;
use crate::frame::FrameMsg;
use crate::pc::Pc;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub(super) enum TStep {
    /// Write the trial page (`windowed-trial.html`, `$URL`) and its popup target.
    WriteFixture,
    /// Remember the shown tab as the fixture tab / the trial tab.
    SaveFirst,
    SaveTrial,
    /// Show the fixture tab / the trial tab.
    ShowFirst,
    ShowTrial,
    /// Note how many `exit_code=` lines `cef.log` has.
    MarkGpu,
    /// At most this many `exit_code=` lines more than at `MarkGpu`.
    ExpectGpu(usize),
    /// The app's maximise / restore button.
    ToggleMaximize,
    /// Minimise (`true`) / restore the app window (iced's task, as the app's own robust start).
    Minimize(bool),
    /// The app window is maximised (`true`) / not, as iced reports it.
    ExpectMaximized(bool),
    /// Log the shown page's window state (no check).
    LogState(&'static str),
    /// The shown page's browser window is visible at exactly the rectangle the last frame asked.
    ExpectSettled(u64),
    /// Start / stop sampling the fixture tab's window on every tick; at the stop, every sample
    /// must have the window shown or its snapshot drawn.
    WatchStart,
    WatchEnd(&'static str),
    /// A DevTools request to the trial tab (params as JSON), must not fail (`false`: must fail).
    Cdp(&'static str, String, bool),
    /// Evaluate JavaScript in the trial tab (with a user gesture); its value as text must
    /// contain this.
    Js(&'static str, &'static str),
    /// Start evaluating JavaScript in the trial tab without waiting (it blocks on a dialog).
    Fire(&'static str),
    /// The fired evaluation answered with a value containing this.
    WaitFired(&'static str, u64),
    /// Keep a picture of the trial page's window / the page's window now differs from it in
    /// at least this share (‰) of its pixels (a dialog drawn over the page).
    KeepPicture,
    ExpectPictureChanged(u32),
    /// Note the browser tabs of the session.
    MarkTabs,
    /// A tab that was not there at `MarkTabs` is shown, its address contains this.
    ExpectNewTab(&'static str, u64),
    /// Read the clipboard text (kept to put back), write this text into it, put the kept text
    /// back.
    ClipSave,
    ClipWrite(&'static str),
    ClipRestore,
    /// The clipboard text (the app's API) is this.
    ClipExpect(&'static str, u64),
    /// Every open page's window of the session is an OS drop target.
    DropTargets,
    /// Open `n` more tabs of the fixture page.
    OpenMany(u32),
    /// For this long, one change per second: the next tab shown, every third a dialog opened
    /// and closed.
    Cycle(u64),
}

fn t(x: TStep) -> Step {
    Step::Trial(x)
}

fn w(x: WStep) -> Step {
    Step::Windowed(x)
}

fn b(x: BStep) -> Step {
    Step::Browser(x)
}

const GREEN: [u8; 3] = [0x0a, 0x7d, 0x32];
const RED: [u8; 3] = [0xee, 0x33, 0x33];

/// The trial page: a link and a button opening new windows, a context menu of its own, text to
/// copy, an input to paste into, a dialog log.
const FIXTURE: &str = r#"<!doctype html><meta charset="utf-8"><title>windowed trial</title>
<style>body{margin:0;font:16px sans-serif;background:#fff}
#blank,#ctx,#copy,#paste{position:absolute;left:20px;width:300px;height:40px}
#blank{top:20px;background:#0a7d32;color:#fff;display:block}#ctx{top:80px;background:#33e;color:#fff}
#copy{top:140px;margin:0}#paste{top:200px}</style>
<a id="blank" href="windowed-trial-new.html#blank" target="_blank">target=_blank link</a>
<div id="ctx">right click here</div>
<p id="copy">trial-copy-텍스트</p>
<input id="paste" placeholder="paste here">
<script>
window.__log = [];
const log = (s) => window.__log.push(s);
document.getElementById('ctx').addEventListener('contextmenu', (e) => { e.preventDefault(); log('contextmenu ' + e.button + ' prevented ' + e.defaultPrevented); });
document.addEventListener('contextmenu', (e) => log('doc contextmenu'));
</script>"#;

const NEW: &str = r#"<!doctype html><meta charset="utf-8"><title>windowed trial new</title><p>new window</p>"#;

/// Selects the copy text and copies it (needs a user gesture: `Js` gives one).
const COPY: &str = "(() => { const r = document.createRange(); r.selectNodeContents(document.getElementById('copy')); \
const s = getSelection(); s.removeAllRanges(); s.addRange(r); return 'copy ' + document.execCommand('copy'); })()";

fn mouse(kind: &str, x: f64, y: f64, button: &str) -> String {
    let buttons = match (button, kind) {
        (_, "mouseReleased") => 0,
        ("left", _) => 1,
        ("right", _) => 2,
        _ => 0,
    };
    serde_json::json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": 1}).to_string()
}

fn ctrl_v(kind: &str) -> String {
    let mut v = serde_json::json!({"type": kind, "modifiers": 2, "key": "v", "code": "KeyV", "windowsVirtualKeyCode": 86});
    if kind == "rawKeyDown" {
        v["commands"] = serde_json::json!(["paste"]);
    }
    v.to_string()
}

fn startup() -> Vec<Step> {
    use Step::*;
    vec![
        Log("--- startup (windowed trial checklist)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed trial" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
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

/// The page over its pane: a composite, the page's rectangle and fixture colours.
fn placed(name: &'static str) -> Vec<Step> {
    vec![
        Step::Shot(name),
        w(WStep::ExpectPages(1)),
        w(WStep::ExpectPlaced),
        w(WStep::ExpectPageColor(3.0, 3.0, GREEN)),
        // Inside cell A at every width (the grid reflows in a narrow pane).
        w(WStep::ExpectPageColor(20.0, 110.0, RED)),
        t(TStep::ExpectSettled(3_000)),
    ]
}

/// `MENINX_APP_SCRIPT_ONLY=windowed-trial`.
pub(super) fn steps_only() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab};
    use Step::{Log, Wait};
    use TStep::*;
    let to = 20_000;
    let cdp = |m: &'static str, p: String| t(Cdp(m, p, true));
    let mut s = startup();
    s.extend([
        w(WStep::WriteFixture(false)),
        b(Call(80, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(80, true, "\"tab\":\"tab-", to)),
        b(SaveTab(80)),
        w(WStep::WaitWindowed(to)),
        w(WStep::WaitPainted(3.0, 3.0, GREEN, to)),
        t(SaveFirst),
        // CEF's GPU process exits a few times while the first page starts (`docs/windowed-browser.md`,
        // Open, Threads); counted from here on.
        Wait(3_000),
        t(MarkGpu),
        Log("--- trial: window maximise / restore / minimise / resize"),
    ]);
    s.extend(placed("t_01_base"));
    s.extend([t(ToggleMaximize), Wait(1_500), t(ExpectMaximized(true))]);
    s.extend(placed("t_02_maximized"));
    s.extend([t(ToggleMaximize), Wait(1_500), t(ExpectMaximized(false))]);
    s.extend(placed("t_03_restored"));
    s.extend([t(Minimize(true)), Wait(1_500), t(LogState("minimized")), t(Minimize(false)), Wait(1_500)]);
    s.extend(placed("t_04_unminimized"));
    // Maximised, then minimised and back: Windows restores it maximised.
    s.extend([t(ToggleMaximize), Wait(1_200), t(Minimize(true)), Wait(1_200), t(Minimize(false)), Wait(1_500)]);
    s.extend(placed("t_05_max_unminimized"));
    s.extend([t(ToggleMaximize), Wait(1_200)]);
    for (name, wd, ht) in [("t_06_small", 900.0, 620.0), ("t_07_large", 1600.0, 1000.0), ("t_08_back", 1440.0, 880.0)] {
        s.extend([w(WStep::Resize(wd, ht)), Wait(1_200)]);
        s.extend(placed(name));
    }
    s.extend([
        Log("--- trial: dialogs open / close (no blank pane on any tick)"),
        t(WatchStart),
        w(WStep::QuickOpen),
        Wait(1_200),
        w(WStep::CloseModal),
        Wait(1_200),
        w(WStep::QuickOpen),
        Wait(300),
        w(WStep::CloseModal),
        Wait(300),
        w(WStep::QuickOpen),
        Wait(80),
        w(WStep::CloseModal),
        Wait(1_500),
        t(WatchEnd("quick open x3")),
    ]);
    s.extend(placed("t_09_after_dialogs"));
    s.extend([
        Log("--- trial: alert / confirm, context menu, target=_blank / window.open, clipboard"),
        t(WriteFixture),
        b(Call(81, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        b(Expect(81, true, "\"tab\":\"tab-", to)),
        b(SaveTab(81)),
        w(WStep::WaitWindowed(to)),
        t(SaveTrial),
        Wait(1_500),
        cdp("Page.enable", "{}".into()),
        // alert: shown over the page (its picture changes), answered, the page carries on.
        t(Js("document.title", "windowed trial")),
        t(KeepPicture),
        t(Fire("alert('trial alert'); 'after alert'")),
        Wait(1_000),
        t(ExpectPictureChanged(5)),
        cdp("Page.handleJavaScriptDialog", r#"{"accept":true}"#.into()),
        t(WaitFired("after alert", 5_000)),
        // confirm: cancelled, then accepted.
        t(Fire("confirm('trial confirm?') ? 'confirmed' : 'cancelled'")),
        Wait(800),
        cdp("Page.handleJavaScriptDialog", r#"{"accept":false}"#.into()),
        t(WaitFired("cancelled", 5_000)),
        t(Fire("confirm('trial confirm?') ? 'confirmed' : 'cancelled'")),
        Wait(800),
        cdp("Page.handleJavaScriptDialog", r#"{"accept":true}"#.into()),
        t(WaitFired("confirmed", 5_000)),
        // No dialog left open.
        t(Cdp("Page.handleJavaScriptDialog", r#"{"accept":true}"#.into(), false)),
        // The page's own context menu: a right click in the page reaches its handler.
        cdp("Input.dispatchMouseEvent", mouse("mouseMoved", 100.0, 100.0, "none")),
        cdp("Input.dispatchMouseEvent", mouse("mousePressed", 100.0, 100.0, "right")),
        cdp("Input.dispatchMouseEvent", mouse("mouseReleased", 100.0, 100.0, "right")),
        Wait(400),
        t(Js("__log.join(' | ')", "contextmenu 2 prevented true")),
        // Clipboard: page -> app, app -> page (the person's clipboard text is put back).
        t(ClipSave),
        t(Js(COPY, "copy true")),
        t(ClipExpect("trial-copy-텍스트", 3_000)),
        t(ClipWrite("앱에서-붙여넣기 app")),
        Wait(400),
        t(Js("document.getElementById('paste').focus(); document.activeElement.id", "paste")),
        cdp("Input.dispatchKeyEvent", ctrl_v("rawKeyDown")),
        cdp("Input.dispatchKeyEvent", ctrl_v("keyUp")),
        Wait(300),
        t(Js("'pasted ' + document.getElementById('paste').value", "pasted 앱에서-붙여넣기 app")),
        t(ClipRestore),
        // target=_blank: a click on the link opens a new tab beside it (windowed, placed).
        t(MarkTabs),
        cdp("Input.dispatchMouseEvent", mouse("mouseMoved", 100.0, 40.0, "none")),
        cdp("Input.dispatchMouseEvent", mouse("mousePressed", 100.0, 40.0, "left")),
        cdp("Input.dispatchMouseEvent", mouse("mouseReleased", 100.0, 40.0, "left")),
        t(ExpectNewTab("windowed-trial-new.html#blank", 10_000)),
        w(WStep::WaitWindowed(to)),
        Wait(1_000),
        Step::Shot("t_10_blank_tab"),
        w(WStep::ExpectPages(1)),
        w(WStep::ExpectPlaced),
        t(ShowTrial),
        Wait(800),
        // window.open from a user gesture.
        t(MarkTabs),
        t(Js("window.open('windowed-trial-new.html#open'); 'opened'", "opened")),
        t(ExpectNewTab("windowed-trial-new.html#open", 10_000)),
        w(WStep::WaitWindowed(to)),
        Wait(1_000),
        Step::Shot("t_11_window_open_tab"),
        w(WStep::ExpectPages(1)),
        w(WStep::ExpectPlaced),
        t(ShowTrial),
        Wait(500),
        // Drags between pages arrive through the OS (OLE): every page's window takes them.
        t(DropTargets),
        Log("--- trial: many tabs, a longer run (CEF GPU process exits)"),
        t(OpenMany(10)),
        t(Cycle(60_000)),
        t(ShowFirst),
        Wait(1_500),
    ]);
    s.extend(placed("t_12_after_many_tabs"));
    s.extend([t(DropTargets), t(ExpectGpu(0))]);
    s.extend(shutdown());
    s
}

/// The fixture tab and the trial tab.
static FIRST: Mutex<Option<u32>> = Mutex::new(None);
static TRIAL: Mutex<Option<u32>> = Mutex::new(None);
/// `exit_code=` lines at `MarkGpu`.
static GPU: Mutex<usize> = Mutex::new(0);
/// The answer of the running `Cdp` / `Js` step (`None` until it came) and whether it was asked.
static ANSWER: Mutex<Option<Result<serde_json::Value, String>>> = Mutex::new(None);
static ASKED: Mutex<bool> = Mutex::new(false);
/// The answer of the `Fire`d evaluation.
static FIRED: Mutex<Option<Result<serde_json::Value, String>>> = Mutex::new(None);
/// One sample of `WatchStart`: (ms since the start, visible, frozen, asked).
type Sample = (u128, bool, bool, bool);
/// The samples of `WatchStart` and when it started.
static WATCH: Mutex<Option<(Instant, Vec<Sample>)>> = Mutex::new(None);
/// `KeepPicture`.
static PICTURE: Mutex<Option<(u32, u32, Vec<u8>)>> = Mutex::new(None);
/// The tabs at `MarkTabs`.
static TABS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// The clipboard: the person's text (`ClipSave`), the last read (`ClipExpect`), asked.
static CLIP_KEPT: Mutex<Option<Result<String, String>>> = Mutex::new(None);
static CLIP_READ: Mutex<Option<Result<String, String>>> = Mutex::new(None);
/// `ExpectMaximized`: iced's answer.
static MAXIMIZED: Mutex<Option<bool>> = Mutex::new(None);
/// `Cycle`: the last change.
static CYCLE: Mutex<Option<(Instant, u32)>> = Mutex::new(None);

fn cef_log(sc: &Script) -> PathBuf {
    sc.data.join("web").join("cef").join("cef.log")
}

fn gpu_exits(sc: &Script) -> usize {
    std::fs::read(cef_log(sc))
        .map(|b| String::from_utf8_lossy(&b).matches("exit_code=").count())
        .unwrap_or(0)
}

fn tabs(app: &ServerApp, sid: &str) -> Vec<(u32, Option<meninx_web::WebView>)> {
    app.sessions
        .iter()
        .filter(|l| l.info.id == sid)
        .flat_map(|l| l.browsers.iter())
        .map(|b| (b.id, b.view.clone()))
        .collect()
}

fn view(app: &ServerApp, m: &Mutex<Option<u32>>) -> Option<meninx_web::WebView> {
    m.lock().unwrap().and_then(|id| app.browser_view_of(id))
}

fn show(pc: &mut Pc, app: &mut ServerApp, sid: &str, id: Option<u32>) -> Task<Message> {
    match id {
        Some(id) => app.update(
            pc,
            Message::Detail(sid.to_owned(), crate::detail::DetailMsg::Activate(crate::detail::ItemKey::Browser(id))),
        ),
        None => Task::none(),
    }
}

/// Starts a DevTools request to the trial tab once, then reports its answer when it came.
fn ask(app: &ServerApp, method: &str, params: serde_json::Value, task: &mut Task<Message>) -> Option<Result<serde_json::Value, String>> {
    let mut asked = ASKED.lock().unwrap();
    if !*asked {
        *asked = true;
        *ANSWER.lock().unwrap() = None;
        match view(app, &TRIAL) {
            Some(v) => {
                let call = v.devtools().call(method, params);
                *task = Task::perform(
                    async move {
                        let r = tokio::time::timeout(Duration::from_secs(10), call).await;
                        *ANSWER.lock().unwrap() = Some(r.unwrap_or_else(|_| Err("no answer in 10 s".into())));
                    },
                    |_| Message::Tick,
                );
            }
            None => *ANSWER.lock().unwrap() = Some(Err("no trial tab".into())),
        }
        return None;
    }
    let answer = ANSWER.lock().unwrap().take();
    if answer.is_some() {
        *asked = false;
    }
    answer
}

fn value_text(v: &serde_json::Value) -> String {
    match v.pointer("/result/value") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => v.to_string(),
    }
}

fn eval(expr: &str) -> serde_json::Value {
    serde_json::json!({"expression": expr, "returnByValue": true, "awaitPromise": true, "userGesture": true})
}

/// Samples the fixture tab's window (`WatchStart` .. `WatchEnd`); called on every step run.
pub(super) fn sample(app: &ServerApp) {
    let mut g = WATCH.lock().unwrap();
    let Some((t0, samples)) = g.as_mut() else { return };
    if let Some(st) = view(app, &FIRST).and_then(|v| meninx_web::windowed_state(&v)) {
        samples.push((t0.elapsed().as_millis(), st.visible, st.frozen, st.asked.is_some()));
    }
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: TStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let sid = sc.id(P2).unwrap_or_default();
    let next = match st {
        TStep::WriteFixture => {
            let data = sc.data.clone();
            let path = data.join("windowed-trial.html");
            let r = std::fs::write(&path, FIXTURE).and_then(|()| std::fs::write(data.join("windowed-trial-new.html"), NEW));
            let url = format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'));
            sc.check(r.is_ok(), &format!("trial page written to {url} ({r:?})"));
            super::browser_steps::set_url(url);
            true
        }
        TStep::SaveFirst | TStep::SaveTrial => {
            let id = app.shown_browser();
            let which = if matches!(st, TStep::SaveFirst) { &FIRST } else { &TRIAL };
            sc.check(id.is_some(), &format!("{st:?}: tab {id:?} shown"));
            *which.lock().unwrap() = id;
            true
        }
        TStep::ShowFirst => {
            let id = *FIRST.lock().unwrap();
            task = show(pc, app, &sid, id);
            true
        }
        TStep::ShowTrial => {
            let id = *TRIAL.lock().unwrap();
            task = show(pc, app, &sid, id);
            true
        }
        TStep::MarkGpu => {
            let n = gpu_exits(sc);
            log(&format!("CEF GPU process exits so far: {n} ({})", cef_log(sc).display()));
            *GPU.lock().unwrap() = n;
            true
        }
        TStep::ExpectGpu(most) => {
            let n = gpu_exits(sc);
            let before = *GPU.lock().unwrap();
            let lines: Vec<String> = std::fs::read(cef_log(sc))
                .map(|b| {
                    String::from_utf8_lossy(&b)
                        .lines()
                        .filter(|l| l.contains("exit_code="))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            for l in &lines {
                log(&format!("  cef: {l}"));
            }
            sc.check(
                n.saturating_sub(before) <= most,
                &format!("CEF GPU process exits since the first page: {} (at most {most}; {before} before, {n} in all)", n.saturating_sub(before)),
            );
            true
        }
        TStep::ToggleMaximize => {
            if let Some(id) = pc.win.id {
                task = app.update(pc, Message::Frame(id, FrameMsg::ToggleMaximize));
            }
            true
        }
        TStep::Minimize(on) => {
            if let Some(id) = pc.win.id {
                task = iced::window::minimize(id, on);
            }
            log(&format!("app window minimize({on})"));
            true
        }
        TStep::ExpectMaximized(want) => {
            let got = *MAXIMIZED.lock().unwrap();
            let mut asked = ASKED.lock().unwrap();
            match got {
                None if !*asked => {
                    *asked = true;
                    if let Some(id) = pc.win.id {
                        task = iced::window::is_maximized(id).then(|m| {
                            *MAXIMIZED.lock().unwrap() = Some(m);
                            Task::none()
                        });
                    }
                    false
                }
                None if el < Duration::from_millis(3_000) => false,
                got => {
                    *asked = false;
                    *MAXIMIZED.lock().unwrap() = None;
                    sc.check(got == Some(want), &format!("app window maximized: {got:?}, want {want}"));
                    true
                }
            }
        }
        TStep::LogState(what) => {
            let st = view(app, &FIRST).and_then(|v| meninx_web::windowed_state(&v));
            log(&format!("{what}: page window {st:?}, app size {:?}", pc.win.size));
            true
        }
        TStep::ExpectSettled(ms) => {
            let v = app.shown_browser().and_then(|id| app.browser_view_of(id));
            let st = v.as_ref().and_then(meninx_web::windowed_state);
            let ok = st.as_ref().is_some_and(|s| s.visible && s.asked == Some(s.rect) && s.region.is_none());
            if ok || el > Duration::from_millis(ms) {
                sc.check(ok, &format!("the page window is shown where the frame asked: {st:?}"));
                true
            } else {
                false
            }
        }
        TStep::WatchStart => {
            *WATCH.lock().unwrap() = Some((Instant::now(), Vec::new()));
            sample(app);
            true
        }
        TStep::WatchEnd(what) => {
            sample(app);
            let (_, samples) = WATCH.lock().unwrap().take().unwrap_or((Instant::now(), Vec::new()));
            let blank: Vec<_> = samples.iter().filter(|s| !s.1 && !s.2).collect();
            let mut changes = Vec::new();
            let mut last = None;
            for s in &samples {
                let now = (s.1, s.2, s.3);
                if last != Some(now) {
                    changes.push(format!("{}ms v{} f{} a{}", s.0, s.1 as u8, s.2 as u8, s.3 as u8));
                    last = Some(now);
                }
            }
            log(&format!("{what}: {} samples, state changes: {}", samples.len(), changes.join(", ")));
            sc.check(
                samples.len() > 20 && blank.is_empty(),
                &format!("{what}: every sample shows the page or its snapshot ({} samples, {} blank: {:?})", samples.len(), blank.len(), blank.iter().take(5).collect::<Vec<_>>()),
            );
            true
        }
        TStep::Cdp(method, params, ok) => {
            let params: serde_json::Value = serde_json::from_str(&params).unwrap_or_default();
            match ask(app, method, params.clone(), &mut task) {
                None => false,
                Some(r) => {
                    sc.check(r.is_ok() == ok, &format!("CDP {method} {params} (want ok {ok}): {r:?}"));
                    true
                }
            }
        }
        TStep::Js(expr, needle) => match ask(app, "Runtime.evaluate", eval(expr), &mut task) {
            None => false,
            Some(r) => {
                let value = r.as_ref().map(value_text);
                let shown: String = expr.chars().take(60).collect();
                sc.check(value.as_ref().is_ok_and(|v| v.contains(needle)), &format!("page: {shown:?} gives {value:?}, want {needle:?}"));
                true
            }
        },
        TStep::Fire(expr) => {
            *FIRED.lock().unwrap() = None;
            match view(app, &TRIAL) {
                Some(v) => {
                    let call = v.devtools().call("Runtime.evaluate", eval(expr));
                    task = Task::perform(
                        async move {
                            let r = tokio::time::timeout(Duration::from_secs(20), call).await;
                            *FIRED.lock().unwrap() = Some(r.unwrap_or_else(|_| Err("no answer in 20 s".into())));
                        },
                        |_| Message::Tick,
                    );
                    log(&format!("fired: {expr}"));
                }
                None => sc.check(false, "fire: no trial tab"),
            }
            true
        }
        TStep::WaitFired(needle, ms) => {
            let got = FIRED.lock().unwrap().clone();
            match got {
                Some(r) => {
                    let value = r.as_ref().map(value_text);
                    sc.check(value.as_ref().is_ok_and(|v| v.contains(needle)), &format!("fired evaluation gives {value:?}, want {needle:?}"));
                    true
                }
                None if el > Duration::from_millis(ms) => {
                    sc.check(false, &format!("timeout: the fired evaluation never answered (want {needle:?})"));
                    true
                }
                None => false,
            }
        }
        TStep::KeepPicture => {
            let pic = view(app, &TRIAL).and_then(|v| meninx_web::testing::capture_windowed_view(&v));
            sc.check(pic.is_some(), "a picture of the trial page's window");
            *PICTURE.lock().unwrap() = pic;
            true
        }
        TStep::ExpectPictureChanged(permille) => {
            let now = view(app, &TRIAL).and_then(|v| meninx_web::testing::capture_windowed_view(&v));
            let kept = PICTURE.lock().unwrap().clone();
            let diff = match (&kept, &now) {
                (Some((w0, h0, a)), Some((w1, h1, b))) if w0 == w1 && h0 == h1 => {
                    let n = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(p, q)| p[..3] != q[..3]).count();
                    Some(n as u64 * 1000 / (u64::from(*w0) * u64::from(*h0)).max(1))
                }
                _ => None,
            };
            if let Some((w0, h0, rgba)) = &now {
                let path = sc.evidence.join("t_alert_page.png");
                let _ = (|| -> anyhow::Result<()> {
                    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path)?), *w0, *h0);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    enc.write_header()?.write_image_data(rgba)?;
                    Ok(())
                })();
            }
            sc.check(diff.is_some_and(|d| d >= u64::from(permille)), &format!("the page's window shows the dialog: {diff:?}‰ of its pixels changed (at least {permille}‰)"));
            true
        }
        TStep::MarkTabs => {
            *TABS.lock().unwrap() = tabs(app, &sid).into_iter().map(|(id, _)| id).collect();
            true
        }
        TStep::ExpectNewTab(needle, ms) => {
            let before = TABS.lock().unwrap().clone();
            let shown = app.shown_browser();
            let new: Vec<(u32, String)> = tabs(app, &sid)
                .into_iter()
                .filter(|(id, _)| !before.contains(id))
                .map(|(id, v)| (id, v.map(|v| v.url()).unwrap_or_default()))
                .collect();
            let ok = new.len() == 1 && new[0].1.contains(needle) && shown == Some(new[0].0);
            if ok || el > Duration::from_millis(ms) {
                sc.check(ok, &format!("one new tab with {needle:?}, shown: new {new:?}, shown {shown:?}"));
                true
            } else {
                false
            }
        }
        TStep::ClipSave => {
            let kept = CLIP_KEPT.lock().unwrap().clone();
            let mut asked = ASKED.lock().unwrap();
            match kept {
                None if !*asked => {
                    *asked = true;
                    task = iced::clipboard::read_text().then(|r| {
                        *CLIP_KEPT.lock().unwrap() = Some(r.map(|s| (*s).clone()).map_err(|e| format!("{e:?}")));
                        Task::none()
                    });
                    false
                }
                None if el < Duration::from_millis(3_000) => false,
                kept => {
                    *asked = false;
                    match &kept {
                        Some(Ok(s)) => log(&format!("clipboard kept ({} chars)", s.chars().count())),
                        other => log(&format!("clipboard not read: {other:?}")),
                    }
                    *CLIP_KEPT.lock().unwrap() = kept;
                    true
                }
            }
        }
        TStep::ClipWrite(text) => {
            task = iced::clipboard::write(text.to_owned()).discard();
            true
        }
        TStep::ClipRestore => {
            if let Some(Ok(text)) = CLIP_KEPT.lock().unwrap().take() {
                task = iced::clipboard::write(text).discard();
                log("clipboard text put back");
            }
            true
        }
        TStep::ClipExpect(want, ms) => {
            let got = CLIP_READ.lock().unwrap().clone();
            let mut asked = ASKED.lock().unwrap();
            match got {
                None if !*asked => {
                    *asked = true;
                    task = iced::clipboard::read_text().then(|r| {
                        *CLIP_READ.lock().unwrap() = Some(r.map(|s| (*s).clone()).map_err(|e| format!("{e:?}")));
                        Task::none()
                    });
                    false
                }
                None if el < Duration::from_millis(ms) => false,
                got => {
                    *asked = false;
                    *CLIP_READ.lock().unwrap() = None;
                    let ok = matches!(&got, Some(Ok(s)) if s == want);
                    // Chromium writes the clipboard a moment after `copy`: read again until then.
                    if !ok && el < Duration::from_millis(ms) {
                        return (false, task);
                    }
                    // Never the text itself: it may be the person's own clipboard.
                    let what = match &got {
                        Some(Ok(s)) if s == want => format!("{want:?}"),
                        Some(Ok(s)) => format!("other text ({} chars)", s.chars().count()),
                        Some(Err(e)) => format!("error {e}"),
                        None => "no answer".into(),
                    };
                    sc.check(ok, &format!("the app reads the clipboard: {what}, want {want:?}"));
                    true
                }
            }
        }
        TStep::DropTargets => {
            let views: Vec<_> = tabs(app, &sid).into_iter().filter_map(|(id, v)| v.map(|v| (id, v))).collect();
            let not: Vec<u32> = views
                .iter()
                .filter(|(_, v)| meninx_web::windowed_state(v).is_some() && !meninx_web::testing::windowed_page_is_drop_target(v))
                .map(|(id, _)| *id)
                .collect();
            sc.check(views.len() >= 2 && not.is_empty(), &format!("every page window is an OS drop target: {} pages, not: {not:?}", views.len()));
            true
        }
        TStep::OpenMany(n) => {
            for _ in 0..n {
                task = Task::batch([task, app.open_browser(pc, Some(sid.clone()), false, first_url(app))]);
            }
            log(&format!("opened {n} more tabs: {} in all", tabs(app, &sid).len()));
            true
        }
        TStep::Cycle(ms) => {
            let mut g = CYCLE.lock().unwrap();
            let (last, i) = g.get_or_insert((Instant::now(), 0));
            if el > Duration::from_millis(ms) {
                *g = None;
                log(&format!("cycled for {ms} ms"));
                if app.modal.is_some() {
                    task = app.update(pc, Message::CloseModal);
                }
                return (true, task);
            }
            if last.elapsed() >= Duration::from_secs(1) {
                *last = Instant::now();
                *i += 1;
                let all = tabs(app, &sid);
                if app.modal.is_some() {
                    task = app.update(pc, Message::CloseModal);
                } else if *i % 3 == 0 {
                    task = app.update(pc, Message::QuickOpen);
                } else if !all.is_empty() {
                    let id = all[*i as usize % all.len()].0;
                    task = show(pc, app, &sid, Some(id));
                }
            }
            false
        }
    };
    (next, task)
}

/// The fixture tab's address (the many tabs show it too).
fn first_url(app: &ServerApp) -> String {
    view(app, &FIRST).map(|v| v.url()).unwrap_or_else(|| "about:blank".into())
}
