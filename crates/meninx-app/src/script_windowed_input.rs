//! App script steps for input to windowed browsers (stage 5, `MENINX_BROWSER_WINDOWED=1`,
//! `docs/windowed-browser.md` "Focus" / "Testing"): `MENINX_APP_SCRIPT_ONLY=windowed-input`,
//! also part of `windowed`. No OS input: the page gets the keyboard focus through CEF
//! (`set_focus`), the app's UI is clicked through the in-app injector, activation changes are the
//! `WM_ACTIVATE` messages the OS would send to the app's own window, mouse buttons are messages
//! posted to the page's own window, and everything inside the page (Ctrl+wheel, HTML5 drag and
//! drop, a selection drag, a file dropped on the page) goes through the DevTools protocol
//! (`Input.dispatchMouseEvent`, `Input.setInterceptDrags`, `Input.dispatchDragEvent`), which never
//! starts an OS drag.
//!
//! Checked: a page taking the keyboard focus takes it from the app's widgets (the terminal is no
//! longer focused, as after a click on an off-screen page) while the app window stays active
//! (`pc.win.active` follows the OS, not iced's `Unfocused`); a keyboard activation gives the
//! focus back to the page, a click activation does not; a click on the app's UI takes the focus
//! back from the page; F12 in the page reaches the app (one shortcut table); the mouse's back /
//! forward buttons, Ctrl+wheel zoom; HTML5 drag and drop between elements, a selection drag and a
//! file dropped on the page; the page's window is an OS drop target; a page keeps painting while
//! another window covers the whole app (`RuntimeSettings::paint_when_covered`).

use super::browser_steps::BStep;
use super::*;
use crate::pc::Pc;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub(super) enum IStep {
    /// Write the input page (`windowed-input.html`, `$URL`) and the file the file-drop check
    /// drops (`drop-me.txt`, 11 bytes) into the data dir.
    WriteFixture,
    /// Remember `$TAB` (the windowed checks' first tab) / set it back and show that tab.
    KeepTab,
    RestoreTab,
    /// Remember the shown browser tab as the input tab (the steps below act on it).
    SaveInput,
    /// The terminal has (`true`) / has not the iced keyboard focus.
    ExpectTermFocused(bool),
    /// The input page takes the keyboard focus from the OS (CEF's `set_focus`: `SetFocus` on its
    /// window, as a click into it does).
    FocusPage,
    /// Wait until the keyboard focus is (`true`) / is not in the input page's window.
    WaitPageFocus(bool, u64),
    /// The keyboard focus is in the app window itself (not a page).
    ExpectAppFocus,
    /// `pc.win.active` is what the OS says (`meninx_web::window_active`): a page with the focus
    /// does not make the app inactive.
    ExpectActive,
    /// Send the app window the `WM_ACTIVATE` of an activation change (0 inactive, 1 from the
    /// keyboard, 2 by a click); the real activation does not change.
    Activate(u32),
    /// Click (in-app injector) into the middle of the terminal.
    ClickTerminal,
    /// Post a press of the mouse's back (`true`) / forward button to the input page's window.
    XButton(bool),
    /// A DevTools protocol request to the input page (params as JSON); waits for its answer,
    /// which must not be an error.
    Cdp(&'static str, String),
    /// Post Ctrl + a wheel notch (120: zoom in) to the input page's window (skips the zoom
    /// checks when another window is over the page).
    CtrlWheel(i16),
    /// `Js`, unless the last `CtrlWheel` was skipped.
    ZoomJs(&'static str, &'static str),
    /// Evaluate JavaScript in the input page (promises awaited); its value as text must contain
    /// this.
    Js(&'static str, &'static str),
    /// The input page's window is an OLE drop target.
    ExpectDropTarget,
    /// Put the test window of another "program" over the whole app window / close it.
    CoverApp(bool),
    /// Set a composition (each the whole composition after one key) in the focused page
    /// window's own IME context (`meninx_web::testing::ime_probe`), then complete it; logs what
    /// the IME context did (the page's log tells what reached it).
    ImeProbe(&'static [&'static str]),
}

fn i(x: IStep) -> Step {
    Step::Input(x)
}

const FIXTURE: &str = r#"<!doctype html><meta charset="utf-8"><title>windowed input</title>
<style>body{margin:0;font:16px sans-serif;background:#fff;height:2000px}
#src,#dst,#files{position:absolute;top:20px;width:160px;height:60px;color:#fff}
#src{left:20px;background:#0a7d32}#dst{left:200px;background:#33e}#files{left:20px;top:180px;background:#e33}
#text{position:absolute;left:20px;top:120px;margin:0;font:20px monospace;line-height:24px;white-space:nowrap}</style>
<div id="src" draggable="true">drag source</div><div id="dst">drop target</div><div id="files">file drop</div>
<p id="text">selectable words for a drag selection</p>
<input id="ime" style="position:absolute;left:20px;top:260px;width:160px;font:16px sans-serif">
<script>
window.__log = [];
const log = (s) => window.__log.push(s);
for (const t of ['mousedown', 'mouseup']) document.addEventListener(t, (e) => log(t + ' ' + e.clientX + ',' + e.clientY + ' ' + e.buttons));
let moves = 0;
document.addEventListener('mousemove', (e) => { if (e.buttons && moves++ < 3) log('move ' + e.clientX + ',' + e.clientY + ' ' + e.buttons); });
const byId = (id) => document.getElementById(id);
byId('src').addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', 'from-src'); log('dragstart'); });
byId('src').addEventListener('dragend', (e) => log('dragend ' + e.dataTransfer.dropEffect));
for (const id of ['dst', 'files']) {
  byId(id).addEventListener('dragenter', (e) => { e.preventDefault(); log('dragenter ' + id); });
  byId(id).addEventListener('dragover', (e) => e.preventDefault());
}
byId('dst').addEventListener('drop', (e) => { e.preventDefault(); log('drop ' + e.dataTransfer.getData('text/plain')); });
byId('files').addEventListener('drop', (e) => {
  e.preventDefault();
  log('files ' + [...e.dataTransfer.files].map((f) => f.name + ':' + f.size).join(','));
});
window.addEventListener('popstate', () => log('popstate ' + location.hash));
const ime = byId('ime');
for (const t of ['keydown', 'keyup']) ime.addEventListener(t, (e) => log(t + ' ' + e.key + ' ' + e.keyCode + (e.isComposing ? ' composing' : '')));
for (const t of ['compositionstart', 'compositionupdate', 'compositionend']) ime.addEventListener(t, (e) => log(t + ' ' + e.data));
ime.addEventListener('input', (e) => log('input ' + e.inputType + ' ' + e.data + ' value=' + ime.value));
window.addEventListener('focus', () => log('focus'));
window.addEventListener('blur', () => log('blur'));
</script>"#;

/// Counts animation frames for 600 ms: a page that does not paint gets none.
const RAF: &str = "(async () => { const n = await new Promise((r) => { let n = 0; const t0 = performance.now(); \
const f = () => { n++; if (performance.now() - t0 < 600) requestAnimationFrame(f); else r(n); }; \
requestAnimationFrame(f); setTimeout(() => r(n), 2000); }); \
return document.visibilityState + (n >= 10 ? ' painting' : ' frames ' + n); })()";

/// The file the file-drop check drops on the page.
fn drop_file() -> PathBuf {
    std::env::var("MENINX_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir()).join("drop-me.txt")
}

fn mouse(kind: &str, x: f64, y: f64, button: &str, mods: i64) -> String {
    let buttons = if button == "left" && kind != "mouseReleased" { 1 } else { 0 };
    serde_json::json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": 1, "modifiers": mods})
        .to_string()
}

fn drag(kind: &str, x: f64, y: f64, data: serde_json::Value) -> String {
    serde_json::json!({"type": kind, "x": x, "y": y, "data": data}).to_string()
}

/// The input checks (see the module docs). Starts and ends with the windowed checks' first tab
/// as `$TAB`; leaves the input tab open, the first tab shown again.
pub(super) fn steps() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab, WaitDevTools};
    use Step::{Log, Wait};
    use super::windowed_steps::WStep as W;
    let t = 20_000;
    let w = Step::Windowed;
    let text = serde_json::json!({"items": [{"mimeType": "text/plain", "data": "from-src"}], "dragOperationsMask": 1});
    let file = drop_file().display().to_string().replace('/', "\\");
    let files = serde_json::json!({"items": [], "files": [file], "dragOperationsMask": 1});
    let cdp = |m: &'static str, p: String| i(IStep::Cdp(m, p));
    vec![
        Log("--- windowed input: focus, activation, click back, F12, mouse buttons, Ctrl+wheel, drag and drop, covered"),
        i(IStep::KeepTab),
        i(IStep::WriteFixture),
        Step::Browser(Call(60, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        Step::Browser(Expect(60, true, "\"tab\":\"tab-", t)),
        Step::Browser(SaveTab(60)),
        w(W::WaitWindowed(t)),
        i(IStep::SaveInput),
        Wait(1_500),
        // The page takes the keyboard focus: the app's widgets give theirs up (as a click on an
        // off-screen page does), the app window stays the active one.
        // (A click into the terminal: it also takes the OS focus back from the page.)
        i(IStep::ClickTerminal),
        i(IStep::WaitPageFocus(false, 3_000)),
        Wait(300),
        i(IStep::ExpectTermFocused(true)),
        i(IStep::FocusPage),
        i(IStep::WaitPageFocus(true, 5_000)),
        Wait(500),
        i(IStep::ExpectTermFocused(false)),
        i(IStep::ExpectActive),
        // Back from another program by the keyboard: the page gets the focus back; by a click:
        // the click decides (here: nothing clicked, the app window keeps it).
        i(IStep::Activate(0)),
        i(IStep::Activate(1)),
        i(IStep::WaitPageFocus(true, 3_000)),
        i(IStep::Activate(0)),
        i(IStep::Activate(2)),
        Wait(800),
        i(IStep::WaitPageFocus(false, 1_000)),
        i(IStep::ExpectActive),
        // Korean IME in a page input right after the terminal had the keys (the app window's IME
        // was on): what the page window's own IME context composes reaches the page once, as
        // typed (the IME messages go to the page window, CEF's UI thread, not the app window;
        // `MENINX_IME_TRACE=1` logs them). Without OS input the Korean IME commits the text
        // without showing the steps (it only composes keys typed into the foreground window):
        // the per-key composition is a manual check (`windowed-manual`, step 5).
        i(IStep::ClickTerminal),
        i(IStep::WaitPageFocus(false, 3_000)),
        Wait(300),
        i(IStep::FocusPage),
        i(IStep::WaitPageFocus(true, 5_000)),
        i(IStep::Js("byId('ime').focus({preventScroll: true}); byId('ime').value = ''; __log.length = 0; document.activeElement.id", "ime")),
        Wait(2_000),
        i(IStep::ImeProbe(&["ㅎ", "하", "한"])),
        Wait(500),
        i(IStep::Js("__log.join(' | ') + ' || value=' + byId('ime').value", "input insertText 한 value=한 || value=한")),
        // A click on the app's UI (the terminal) takes the focus back from the page.
        i(IStep::FocusPage),
        i(IStep::WaitPageFocus(true, 5_000)),
        i(IStep::ClickTerminal),
        i(IStep::WaitPageFocus(false, 3_000)),
        Wait(300),
        i(IStep::ExpectAppFocus),
        i(IStep::ExpectTermFocused(true)),
        // F12 in the focused page reaches the app (the shortcut table, `shortcuts.rs`): this tab's
        // DevTools open and close.
        w(W::PostF12),
        Step::Browser(WaitDevTools(Some(crate::ui_state::DevToolsDock::Bottom), t)),
        // The DevTools just opened take the keyboard focus (a key posted to the page then is
        // dropped by Chromium, depending on timing): the page takes it back first, as a person
        // clicks into the page before pressing F12 there.
        i(IStep::FocusPage),
        i(IStep::WaitPageFocus(true, 5_000)),
        w(W::PostF12),
        Step::Browser(WaitDevTools(None, t)),
        // The mouse's back / forward buttons in the page.
        i(IStep::Js("'page ' + innerWidth + 'x' + innerHeight", "page ")),
        i(IStep::Js("location.hash = 'two'; location.hash", "#two")),
        Wait(300),
        i(IStep::XButton(true)),
        Wait(1_000),
        i(IStep::Js("location.hash === '' ? 'went back' : 'still ' + location.hash", "went back")),
        i(IStep::XButton(false)),
        Wait(1_000),
        i(IStep::Js("location.hash === '#two' ? 'went forward' : 'still ' + location.hash", "went forward")),
        // Ctrl+wheel zooms the page (and back): Chromium's own handling of the wheel message
        // (a DevTools wheel event does not zoom). Skipped when another program's window is over
        // the page's middle (the message would go nowhere).
        i(IStep::Js("window.__dpr = devicePixelRatio; 'kept ' + __dpr", "kept")),
        i(IStep::CtrlWheel(120)),
        Wait(800),
        i(IStep::ZoomJs("devicePixelRatio > __dpr ? 'zoomed in' : 'not zoomed ' + devicePixelRatio + ' ' + __dpr", "zoomed in")),
        i(IStep::CtrlWheel(-120)),
        Wait(800),
        i(IStep::ZoomJs("Math.abs(devicePixelRatio - __dpr) < 0.01 ? 'zoom back' : 'zoom ' + devicePixelRatio + ' ' + __dpr", "zoom back")),
        // Drags go through DevTools, never an OS drag (`Input.setInterceptDrags`).
        cdp("Input.setInterceptDrags", r#"{"enabled":true}"#.into()),
        // A file dropped on the page (as from Explorer): `drop` gets its name and size.
        cdp("Input.dispatchDragEvent", drag("dragEnter", 100.0, 210.0, files.clone())),
        cdp("Input.dispatchDragEvent", drag("dragOver", 100.0, 210.0, files.clone())),
        cdp("Input.dispatchDragEvent", drag("drop", 100.0, 210.0, files)),
        Wait(500),
        i(IStep::Js("__log.join(' | ')", "files drop-me.txt:11")),
        // HTML5 drag and drop between two elements: the drag starts in the page (`dragstart`),
        // DevTools intercepts it instead of the OS drag, the drop is dispatched on the target.
        cdp("Input.dispatchMouseEvent", mouse("mouseMoved", 100.0, 50.0, "none", 0)),
        cdp("Input.dispatchMouseEvent", mouse("mousePressed", 100.0, 50.0, "left", 0)),
        cdp("Input.dispatchMouseEvent", mouse("mouseMoved", 130.0, 55.0, "left", 0)),
        cdp("Input.dispatchMouseEvent", mouse("mouseMoved", 280.0, 50.0, "left", 0)),
        Wait(300),
        cdp("Input.dispatchDragEvent", drag("dragEnter", 280.0, 50.0, text.clone())),
        cdp("Input.dispatchDragEvent", drag("dragOver", 280.0, 50.0, text.clone())),
        cdp("Input.dispatchDragEvent", drag("drop", 280.0, 50.0, text)),
        cdp("Input.dispatchMouseEvent", mouse("mouseReleased", 280.0, 50.0, "left", 0)),
        Wait(500),
        i(IStep::Js("__log.join(' | ')", "dragstart")),
        i(IStep::Js("__log.join(' | ')", "dragenter dst")),
        i(IStep::Js("__log.join(' | ')", "drop from-src")),
        // A selection drag over the text (no drag and drop: nothing was selected before).
        cdp("Input.dispatchMouseEvent", mouse("mousePressed", 22.0, 132.0, "left", 0)),
        cdp("Input.dispatchMouseEvent", mouse("mouseMoved", 120.0, 132.0, "left", 0)),
        cdp("Input.dispatchMouseEvent", mouse("mouseMoved", 230.0, 132.0, "left", 0)),
        cdp("Input.dispatchMouseEvent", mouse("mouseReleased", 230.0, 132.0, "left", 0)),
        i(IStep::Js("'selected: ' + getSelection().toString()", "selected: selectable")),
        cdp("Input.setInterceptDrags", r#"{"enabled":false}"#.into()),
        // Drags from other programs: the page's window is a drop target of the OS.
        i(IStep::ExpectDropTarget),
        // Another program over the whole app: the page keeps painting (agents read and capture
        // pages while the person works elsewhere).
        i(IStep::CoverApp(true)),
        Wait(1_500),
        i(IStep::Js(RAF, "visible painting")),
        Step::Browser(Call(61, "meninx_browser_screenshot", r#"{"tab":"$TAB","origin":"file://"}"#)),
        Step::Browser(Expect(61, true, "\"data\":\"iVBOR", t)),
        i(IStep::CoverApp(false)),
        // Back to the windowed checks' first tab (when there is one).
        i(IStep::RestoreTab),
        Wait(800),
    ]
}

/// `MENINX_APP_SCRIPT_ONLY=windowed-input`: startup, a session, these steps, the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    let mut s = vec![
        Log("--- startup (windowed input only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew { repo: Repo::Test, provider: "shell", title: "windowed input" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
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

/// The windowed checks' `$TAB` while these steps use their own (`KeepTab`).
static KEPT_TAB: Mutex<Option<String>> = Mutex::new(None);
/// The input tab (`SaveInput`).
static INPUT: Mutex<Option<u32>> = Mutex::new(None);
/// The answer of the running `Cdp` / `Js` step, `None` until it came.
static ANSWER: Mutex<Option<Result<serde_json::Value, String>>> = Mutex::new(None);
/// The running step started its request / operation (one at a time; cleared when it ends).
static ASKED: Mutex<bool> = Mutex::new(false);
/// The terminal's focus as the last `ExpectTermFocused` operation found it.
static TERM_FOCUSED: Mutex<Option<bool>> = Mutex::new(None);
/// The terminal's bounds as the last `ClickTerminal` operation found them.
static TERM_BOUNDS: Mutex<Option<iced::Rectangle>> = Mutex::new(None);
/// The last `CtrlWheel` could not be posted (another window over the page).
static ZOOM_SKIPPED: Mutex<bool> = Mutex::new(false);
/// The covering test window (`CoverApp`).
static COVER: Mutex<Option<meninx_web::testing::TestOccluder>> = Mutex::new(None);
/// The answer of the running `ImeProbe` step, `None` until it came.
static IME: Mutex<Option<Result<String, String>>> = Mutex::new(None);

fn input_view(app: &ServerApp) -> Option<meninx_web::WebView> {
    INPUT.lock().unwrap().and_then(|id| app.browser_view_of(id))
}

/// Finds a focusable widget's bounds by id (the terminal's).
struct FindBounds {
    id: iced::widget::Id,
    found: Option<iced::Rectangle>,
}

impl iced::advanced::widget::Operation<Option<iced::Rectangle>> for FindBounds {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<Option<iced::Rectangle>>)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: iced::Rectangle,
        _state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if id == Some(&self.id) {
            self.found = Some(bounds);
        }
    }

    fn finish(&self) -> iced::advanced::widget::operation::Outcome<Option<iced::Rectangle>> {
        iced::advanced::widget::operation::Outcome::Some(self.found)
    }
}

/// Starts the DevTools request of a `Cdp` / `Js` step once, then reports its answer when it came
/// (`None`: still waiting, the step runs again next tick).
fn ask(app: &ServerApp, method: &str, params: serde_json::Value, task: &mut Task<Message>) -> Option<Result<serde_json::Value, String>> {
    let mut asked = ASKED.lock().unwrap();
    if !*asked {
        *asked = true;
        *ANSWER.lock().unwrap() = None;
        match input_view(app) {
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
            None => *ANSWER.lock().unwrap() = Some(Err("no input tab".into())),
        }
        return None;
    }
    let answer = ANSWER.lock().unwrap().take();
    if answer.is_some() {
        *asked = false;
    }
    answer
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: IStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let next = match st {
        IStep::WriteFixture => {
            let data = std::env::var("MENINX_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
            let path = data.join("windowed-input.html");
            let r = std::fs::write(&path, FIXTURE).and_then(|()| std::fs::write(drop_file(), "dropped ok\n"));
            let url = format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'));
            sc.check(r.is_ok(), &format!("input page written to {url} ({r:?})"));
            super::browser_steps::set_url(url);
            true
        }
        IStep::KeepTab => {
            *KEPT_TAB.lock().unwrap() = Some(super::browser_steps::tab());
            true
        }
        IStep::RestoreTab => {
            let kept = KEPT_TAB.lock().unwrap().take().unwrap_or_default();
            let first: Option<u32> = kept.strip_prefix("tab-").and_then(|n| n.parse().ok());
            super::browser_steps::set_tab(kept);
            if let (Some(id), Some(sid)) = (first, sc.id(P2)) {
                task = app.update(
                    pc,
                    Message::Detail(sid, crate::detail::DetailMsg::Activate(crate::detail::ItemKey::Browser(id))),
                );
            }
            true
        }
        IStep::SaveInput => {
            let id = app.shown_browser();
            sc.check(id.is_some(), &format!("input tab shown ({id:?})"));
            *INPUT.lock().unwrap() = id;
            true
        }
        IStep::ExpectTermFocused(want) => {
            let got = *TERM_FOCUSED.lock().unwrap();
            let mut asked = ASKED.lock().unwrap();
            match got {
                None if !*asked => {
                    *asked = true;
                    task = iced::widget::operation::is_focused(crate::app::TERM_ID).then(|f| {
                        *TERM_FOCUSED.lock().unwrap() = Some(f);
                        Task::none()
                    });
                    false
                }
                None if el < Duration::from_millis(3_000) => false,
                got => {
                    *asked = false;
                    *TERM_FOCUSED.lock().unwrap() = None;
                    sc.check(got == Some(want), &format!("the terminal has the keyboard focus: {got:?}, want {want}"));
                    true
                }
            }
        }
        IStep::FocusPage => {
            let ok = input_view(app).is_some_and(|v| {
                // Off first: `set_focus` does nothing when the view counts as focused already.
                v.set_focus(false);
                v.set_focus(true);
                true
            });
            sc.check(ok, "the input page is asked to take the keyboard focus");
            true
        }
        IStep::WaitPageFocus(want, ms) => {
            let has = input_view(app).is_some_and(|v| meninx_web::testing::windowed_page_has_focus(&v));
            if has == want {
                sc.check(true, &format!("the input page has the keyboard focus: {has}"));
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(
                    false,
                    &format!(
                        "timeout: the input page has the keyboard focus: {has}, want {want} ((active, focus) {:?}, app {:?})",
                        meninx_web::testing::focus_state(),
                        pc.win.hwnd
                    ),
                );
                true
            } else {
                false
            }
        }
        IStep::ExpectAppFocus => {
            let st = meninx_web::testing::focus_state();
            sc.check(
                st.is_some_and(|(_, f)| Some(f) == pc.win.hwnd),
                &format!("the app window has the keyboard focus: (active, focus) {st:?}, app {:?}", pc.win.hwnd),
            );
            true
        }
        IStep::ExpectActive => {
            let os = pc.win.hwnd.and_then(meninx_web::window_active);
            log(&format!("app window active: app {} / OS {os:?} (foreground app: the page's focus must not change it)", pc.win.active));
            sc.check(os == Some(pc.win.active), &format!("pc.win.active {} is the OS's {os:?}", pc.win.active));
            true
        }
        IStep::Activate(state) => {
            if let Some(h) = pc.win.hwnd {
                meninx_web::testing::send_activate(h, state);
            }
            log(&format!("WM_ACTIVATE {state} sent: (active, focus) {:?}", meninx_web::testing::focus_state()));
            true
        }
        IStep::ClickTerminal => {
            let found = *TERM_BOUNDS.lock().unwrap();
            let mut asked = ASKED.lock().unwrap();
            match found {
                Some(b) => {
                    *asked = false;
                    *TERM_BOUNDS.lock().unwrap() = None;
                    let p = iced::Point::new(b.x + b.width / 2.0, b.y + b.height / 2.0);
                    log(&format!("click into the terminal at {p:?} ({b:?})"));
                    meninx_web::testing::click(p);
                    true
                }
                None if !*asked => {
                    *asked = true;
                    let op = FindBounds { id: iced::widget::Id::new(crate::app::TERM_ID), found: None };
                    task = iced::advanced::widget::operate(op).then(|b| {
                        *TERM_BOUNDS.lock().unwrap() = b;
                        Task::none()
                    });
                    false
                }
                None if el < Duration::from_millis(3_000) => false,
                None => {
                    *asked = false;
                    sc.check(false, "the terminal's bounds were not found");
                    true
                }
            }
        }
        IStep::XButton(back) => {
            let ok = input_view(app).is_some_and(|v| meninx_web::testing::post_xbutton_to_windowed_page(&v, back));
            sc.check(ok, &format!("mouse {} button posted to the page's window", if back { "back" } else { "forward" }));
            true
        }
        IStep::Cdp(method, params) => {
            let params: serde_json::Value = serde_json::from_str(&params).unwrap_or_default();
            match ask(app, method, params.clone(), &mut task) {
                None => false,
                Some(r) => {
                    sc.check(r.is_ok(), &format!("CDP {method} {params}: {r:?}"));
                    true
                }
            }
        }
        IStep::CtrlWheel(delta) => {
            let r = input_view(app).map(|v| meninx_web::testing::post_ctrl_wheel_to_windowed_page(&v, delta));
            match &r {
                Some(Ok(())) => log(&format!("Ctrl+wheel {delta} posted to the page's window")),
                Some(Err(e)) => log(&format!("Ctrl+wheel {delta} skipped: {e}")),
                None => sc.check(false, "Ctrl+wheel: no input tab"),
            }
            *ZOOM_SKIPPED.lock().unwrap() = !matches!(r, Some(Ok(())));
            true
        }
        IStep::ZoomJs(expr, needle) if *ZOOM_SKIPPED.lock().unwrap() => {
            log(&format!("skipped (the page's middle is covered): {expr}, want {needle:?}"));
            true
        }
        IStep::Js(expr, needle) | IStep::ZoomJs(expr, needle) => {
            let params = serde_json::json!({"expression": expr, "returnByValue": true, "awaitPromise": true});
            match ask(app, "Runtime.evaluate", params, &mut task) {
                None => false,
                Some(r) => {
                    let value = r.as_ref().map(|v| match v.pointer("/result/value") {
                        Some(serde_json::Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => v.to_string(),
                    });
                    let shown: String = expr.chars().take(60).collect();
                    sc.check(
                        value.as_ref().is_ok_and(|v| v.contains(needle)),
                        &format!("page: {shown:?} gives {value:?}, want {needle:?}"),
                    );
                    true
                }
            }
        }
        IStep::ExpectDropTarget => {
            let ok = input_view(app).is_some_and(|v| meninx_web::testing::windowed_page_is_drop_target(&v));
            sc.check(ok, "the page's window is an OS drop target (drags from other programs)");
            true
        }
        IStep::ImeProbe(keys) => {
            let mut asked = ASKED.lock().unwrap();
            if !*asked {
                *asked = true;
                *IME.lock().unwrap() = None;
                meninx_web::testing::ime_probe(keys.iter().map(|k| k.to_string()).collect(), |r| *IME.lock().unwrap() = Some(r));
                false
            } else if let Some(r) = IME.lock().unwrap().take() {
                *asked = false;
                match r {
                    Ok(s) => log(&format!("IME probe {keys:?}: {s}")),
                    Err(e) => log(&format!("IME probe {keys:?} skipped: {e}")),
                }
                true
            } else if el > Duration::from_millis(5_000) {
                *asked = false;
                sc.check(false, "IME probe: no answer from CEF's UI thread in 5 s");
                true
            } else {
                false
            }
        }
        IStep::CoverApp(on) => {
            *COVER.lock().unwrap() = None;
            if on {
                // The app window's whole client area (and a margin), physical px of its client.
                let scale = input_view(app)
                    .and_then(|v| v.last_bounds().zip(meninx_web::windowed_state(&v)))
                    .map_or(1.0, |(b, st)| st.rect.2 as f32 / b.width.max(1.0));
                let (w, h) = ((pc.win.size.width * scale) as u32, (pc.win.size.height * scale) as u32);
                let rect = (-20, -60, w + 40, h + 80);
                let cover = pc.win.hwnd.and_then(|hw| meninx_web::testing::cover_window_for_test(hw, rect, [0xff, 0x00, 0xff]));
                sc.check(cover.is_some(), &format!("a test window covers the whole app ({rect:?})"));
                *COVER.lock().unwrap() = cover;
            }
            true
        }
    };
    (next, task)
}
