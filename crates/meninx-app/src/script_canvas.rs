//! App script steps for canvases (`canvas_ui.rs`, `docs/canvas.md`): canvases the server
//! stored (written here as the daemon writes them: `<data>/sessions/<id>/canvases/`) open as
//! tabs when the agent's `meninx_canvas` arrives as the server hands it over; the HTML page (real
//! CEF, served through `meninx-canvas://`) has no `window.meninx`, loads files of the session folder,
//! is refused files outside it, other origins and writes; the same id reloads the tab; a
//! Markdown file is rendered and its script blocked; a page shown with `events` gets `meninx.canvas.send` and its
//! events reach the server (`docs/canvas-renderers.md`); `close` closes the tab. Screenshots `canvas_*` (Korean
//! `ko_canvas_*`). A child module of `script.rs`: it uses the script's helpers.

use crate::pc::Pc;
use super::*;
use crate::canvas_ui::console_lines;

#[derive(Debug, Clone)]
pub(super) enum PStep {
    /// Write the canvases (records and pages) and the session folder's files.
    WriteFixture,
    /// The agent's `meninx_canvas` (`show` of a fixture canvas / `close`) as the server hands it over.
    Agent(&'static str, &'static str),
    /// This many canvas tabs of the P2 session are open, one of them showing this id (or none).
    WaitTabs(usize, Option<&'static str>, u64),
    /// The HTML page logged `CANVAS DONE`; then its lines are checked.
    WaitPage(u64),
    /// The page with events logged `FORM DONE`; then its lines are checked.
    WaitForm(u64),
    /// The renderer page logged `DRAW DONE`; then its lines are checked.
    WaitDrawn(u64),
    /// The daemon stored new content for the renderer canvas (as `meninx_canvas` does).
    NewContent,
    /// The renderer page got the new content without a reload.
    WaitUpdated(u64),
    /// The Markdown page loaded and its inline script was blocked (rendered Markdown runs none).
    WaitMarkdown(u64),
    /// The approval question for the renderer's tools is shown.
    WaitAsked(u64),
    /// The renderer with tools logged `RUN DONE`; then its lines are checked.
    WaitTooled(u64),
    /// The daemon stored new content for the renderer with tools.
    NewToolContent,
    /// The renderer with tools got it without a reload (its CSP lets Meninx's update through).
    WaitToolUpdated(u64),
    /// The header's events switch of canvas `id`'s tab, and the tab showing that state.
    Switch(&'static str, bool),
    WaitSwitched(&'static str, bool, u64),
    /// The form page sends an event; it logs `FORM switch sent` or `FORM switch refused`.
    ProbeFormSend,
    WaitFormSend(&'static str, u64),
    /// Run `A2UI_PROBE` in the A2UI canvas's page.
    ProbeA2ui,
    /// The probe logged `A2UI DONE`; then its lines are checked.
    WaitA2ui(u64),
    /// New A2UI content (an `updateDataModel` added), and a probe that waits for it.
    NewA2uiContent,
    ProbeA2uiUpdated,
    WaitA2uiUpdated(u64),
    /// Run `REACT_PROBE` in the React canvas's page, then check what it logged.
    ProbeReact,
    WaitReact(u64),
    /// The profile page lists the renderers of `default` (the runner's `sessions` blocked or not).
    WaitRenderers(bool, u64),
    /// 렌더러 설치 from the profile page: kind zip, the file picker at the renderers' folder.
    BrowseZip,
    /// The picker lists this file: highlight it.
    WaitPickFile(&'static str, u64),
    /// The dialog's location ends with this.
    WaitInstallLocation(&'static str, u64),
    /// The dialog shows an error containing this.
    WaitInstallError(&'static str, u64),
    /// The dialog (opened if closed): kind folder, the renderers' folder.
    InstallFolder,
    /// The dialog lists this many renderers to choose from.
    WaitInstallChoose(usize, u64),
    /// The dialog says this renderer was installed.
    WaitInstalled(&'static str, u64),
    /// Settings lists this many installed renderers, this many of them on in a profile.
    WaitSettingsRenderers(usize, usize, u64),
    /// Forget the pages' lines.
    ClearConsole,
}

fn p(x: PStep) -> Step {
    Step::Canvas(x)
}

/// Where the script keeps the renderers it installs (beside the data folder).
fn renderer_src(pc: &Pc) -> PathBuf {
    pc.data_dir.parent().map_or_else(|| pc.data_dir.join("renderer-src"), |p| p.join("renderer-src"))
}

const PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>page</title><link rel="stylesheet" href="canvas-assets/a.css"></head>
<body><h1>Canvas page</h1><ul id="out"></ul>
<script type="module">
const out = (t) => {
  const li = document.createElement('li');
  li.textContent = t;
  document.getElementById('out').append(li);
  console.log('CANVAS ' + t);
};
try {
  out('Meninx ' + typeof window.meninx);
  out('css ' + (await fetch('canvas-assets/a.css').then((r) => r.text())).length);
  out('outside ' + (await fetch('/..%5C..%5Csecret.txt').then((r) => r.status)));
  out('post ' + (await fetch('canvas-assets/a.css', { method: 'POST', body: 'x' }).then((r) => r.status)));
  const session = location.hostname.slice(location.hostname.indexOf('.') + 1);
  out('other ' + (await fetch('meninx-canvas://other.' + session + '/').then((r) => r.status, () => 'blocked')));
  out('DONE');
} catch (e) { out('FAIL ' + e.message); }
</script></body></html>
"#;

/// A page shown with `events: queue`: `window.meninx.canvas` is there before its scripts.
const FORM: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>form</title></head>
<body><h1>Order form</h1><ul id="out"></ul>
<script type="module">
const out = (t) => {
  const li = document.createElement('li');
  li.textContent = t;
  document.getElementById('out').append(li);
  console.log('FORM ' + t);
};
try {
  out('send ' + typeof window.meninx?.canvas?.send);
  out('id ' + meninx.canvas.info().id);
  const r = await meninx.canvas.send('submit', { size: 'L' });
  out('sent ' + r.delivery);
  out('get ' + (await fetch('/__meninx/event').then((r) => r.status)));
  out('bad ' + (await meninx.canvas.send('Bad type!', 1).then(() => 'sent', () => 'refused')));
  out('DONE');
} catch (e) { out('FAIL ' + e.message); }
</script></body></html>
"#;

/// A renderer of the profile (`renderers/cards/`): draws the agent's JSON, loads its own
/// files, never the session's, and sends a pick back.
const CARDS_MANIFEST: &str = r#"{"name": "Cards", "description": "a card per item", "content": "json", "events": "queue"}"#;
const CARDS: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>cards</title><script src="lib/cards.js"></script></head>
<body><h1>Cards</h1><ul id="out"></ul>
<script type="module">
const out = (t) => {
  const li = document.createElement('li');
  li.textContent = t;
  document.getElementById('out').append(li);
  console.log('DRAW ' + t);
};
try {
  const c = await meninx.canvas.content();
  out('content ' + c.items.join(','));
  out('own ' + window.cardsLoaded);
  out('session ' + (await fetch('/canvas-assets/a.css').then((r) => r.status)));
  out('sent ' + (await meninx.canvas.send('pick', c.items[0])).delivery);
  meninx.canvas.onUpdate((n) => out('update ' + n.items.join(',')));
  out('DONE');
} catch (e) { out('FAIL ' + e.message); }
</script></body></html>
"#;

/// A renderer that lists `tools` (`renderers/runner/`): the user is asked once, its inline
/// script and other sites are blocked (`TOOLS_CSP`), its own script calls what it lists.
const RUNNER_MANIFEST: &str = r#"{"name": "Runner", "content": "text", "tools": ["sessions"]}"#;
const RUNNER: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>runner</title></head>
<body><h1>Runner</h1><ul id="out"></ul>
<script>console.log('RUN inline');</script>
<script src="lib/run.js"></script></body></html>
"#;
const RUNNER_JS: &str = r#"const out = (t) => {
  const li = document.createElement('li');
  li.textContent = t;
  document.getElementById('out').append(li);
  console.log('RUN ' + t);
};
(async () => {
  try {
    out('content ' + (await meninx.canvas.content()));
    const s = await meninx.sessions.get();
    out('session ' + (s.id === meninx.canvas.info().session ? 'mine' : 'other'));
    out('exec ' + (await meninx.exec({ command: 'echo hi' }).then(() => 'ran', () => 'refused')));
    out('net ' + (await fetch('https://example.com/').then(() => 'reached', () => 'blocked')));
    meninx.canvas.onUpdate((c) => out('update ' + c));
    out('DONE');
  } catch (e) { out('FAIL ' + e.message); }
})();
"#;

/// The A2UI example renderer of `docs/examples/renderers/a2ui/` as it is in the repository,
/// copied into the profile as `renderers/a2ui/`.
const A2UI_FILES: &[(&str, &str)] = &[
    ("renderer.json", include_str!("../../../docs/examples/renderers/a2ui/renderer.json")),
    ("index.html", include_str!("../../../docs/examples/renderers/a2ui/index.html")),
    ("a2ui.js", include_str!("../../../docs/examples/renderers/a2ui/a2ui.js")),
    ("a2ui.css", include_str!("../../../docs/examples/renderers/a2ui/a2ui.css")),
    ("GUIDE.md", include_str!("../../../docs/examples/renderers/a2ui/GUIDE.md")),
];

/// An A2UI surface (v1.0, basic catalog): a templated list, a bound text field, a button whose
/// label is a formatted string and whose action carries bound values.
const A2UI_CONTENT: &str = r#"[
{"version": "1.0", "createSurface": {"surfaceId": "order",
  "dataModel": {"item": "Coffee beans", "qty": 2, "note": "", "sizes": [{"name": "Small"}, {"name": "Large"}]},
  "components": [
    {"id": "root", "component": "Card", "child": "body"},
    {"id": "body", "component": "Column", "children": ["title", "sizes", "note", "actions"]},
    {"id": "title", "component": "Text", "variant": "h2", "text": {"@path": "/item"}},
    {"id": "sizes", "component": "List", "direction": "horizontal", "children": {"path": "/sizes", "componentId": "size"}},
    {"id": "size", "component": "Text", "variant": "caption", "text": {"@call": "formatString", "args": {"value": "${name} #${/qty}"}}},
    {"id": "note", "component": "TextField", "label": "Note", "value": {"@path": "/note"},
     "@checks": [{"condition": {"@call": "length", "args": {"value": {"@path": "/note"}, "max": 20}}, "message": "At most 20 characters."}]},
    {"id": "actions", "component": "Row", "justify": "end", "children": ["buy"]},
    {"id": "buy_label", "component": "Text", "text": {"@call": "formatString", "args": {"value": "Order ${/qty}"}}},
    {"id": "buy", "component": "Button", "variant": "primary", "child": "buy_label",
     "action": {"event": {"name": "order", "context": {"qty": {"@path": "/qty"}, "note": {"@path": "/note"}}}},
     "@checks": [{"condition": {"@call": "length", "args": {"value": {"@path": "/note"}, "max": 20}}, "message": "Note too long."}]}
  ]}}
]"#;

/// Run in the A2UI page (`WebView::execute_js`): reads what it drew, types a note, clicks the
/// button and logs the event the page posts.
const A2UI_PROBE: &str = r#"(async () => {
  const log = (t) => console.log('A2UI ' + t);
  const q = (s) => document.querySelector(s);
  const until = async (f) => { for (let i = 0; i < 100 && !f(); i++) await new Promise((r) => setTimeout(r, 100)); };
  try {
    const send = window.fetch;
    window.fetch = (u, o) => { if (String(u).includes('/__meninx/event')) log('event ' + o.body); return send(u, o); };
    await until(() => q('[data-id=title]'));
    log('title ' + q('[data-id=title]').textContent);
    log('problems ' + (q('.problem') ? q('.problem').textContent : 'none'));
    log('sizes ' + [...document.querySelectorAll('[data-id=size]')].map((e) => e.textContent).join(','));
    const note = q('[data-id=note] input');
    note.value = 'gift wrap';
    note.dispatchEvent(new Event('input', { bubbles: true }));
    log('label ' + q('[data-id=buy_label]').textContent);
    q('[data-id=buy]').click();
    await until(() => !q('#status').hidden && !/…$/.test(q('#status').textContent));
    log('status ' + (q('#status').classList.contains('error') ? 'error ' : 'ok ') + q('#status').textContent);
    note.value = 'a much too long note for this';
    note.dispatchEvent(new Event('input', { bubbles: true }));
    log('checked ' + q('[data-id=buy]').disabled + ' ' + q('[data-id=note] .errors').textContent);
    note.value = 'gift wrap';
    note.dispatchEvent(new Event('input', { bubbles: true }));
    log('DONE');
  } catch (e) { log('FAIL ' + e.message); }
})();"#;

/// The React example renderer of `docs/examples/renderers/react/`, copied as `renderers/react/`.
const REACT_FILES: &[(&str, &str)] = &[
    ("renderer.json", include_str!("../../../docs/examples/renderers/react/renderer.json")),
    ("index.html", include_str!("../../../docs/examples/renderers/react/index.html")),
    ("react-runner.js", include_str!("../../../docs/examples/renderers/react/react-runner.js")),
    ("react.css", include_str!("../../../docs/examples/renderers/react/react.css")),
    ("GUIDE.md", include_str!("../../../docs/examples/renderers/react/GUIDE.md")),
];

/// A TSX module with state, a typed prop and an event.
const REACT_CONTENT: &str = r#"import { useState } from 'react';
import { canvas } from 'meninx';

type Props = { start?: number };

export default function App({ start = 2 }: Props) {
  const [n, setN] = useState<number>(start);
  return (
    <div style={{ display: 'flex', gap: 12 }}>
      <button id="inc" onClick={() => setN(n + 1)}>Clicked {n} times</button>
      <button id="done" onClick={() => canvas.send('counter.done', { n })}>Done</button>
    </div>
  );
}
"#;

/// Run in the React page: clicks, reads, sends.
const REACT_PROBE: &str = r#"(async () => {
  const log = (t) => console.log('REACT ' + t);
  const q = (s) => document.querySelector(s);
  const until = async (f) => { for (let i = 0; i < 200 && !f(); i++) await new Promise((r) => setTimeout(r, 100)); };
  try {
    const send = window.fetch;
    window.fetch = (u, o) => { if (String(u).includes('/__meninx/event')) log('event ' + o.body); return send(u, o); };
    await until(() => q('#inc') || !q('#error').hidden);
    if (!q('#inc')) { log('FAIL ' + q('#error').textContent); return; }
    log('first ' + q('#inc').textContent);
    q('#inc').click();
    await until(() => q('#inc').textContent.includes('3'));
    log('clicked ' + q('#inc').textContent);
    q('#done').click();
    await new Promise((r) => setTimeout(r, 300));
    log('DONE');
  } catch (e) { log('FAIL ' + e.message); }
})();"#;

const CSS: &str = "body { background: #1e1f22; color: #d4d6db; font: 14px sans-serif; }\n";

const MARKDOWN: &str = "# Release notes\n\n| Item | State |\n|---|---|\n| Canvases | done |\n\n- [x] html\n- [x] markdown\n- [ ] more\n\n```rust\nfn main() {}\n```\n\n<script>console.log('CANVAS MD ' + document.querySelector('h1').textContent)</script>\n";

/// Run the canvas steps after the widget steps (before the server stop).
pub(super) fn splice(steps: &mut Vec<Step>) {
    let at = steps.iter().position(
        |s| matches!(s, Step::Log(t) if t.starts_with("--- stop the server from the settings page")),
    );
    if let Some(at) = at {
        steps.splice(at..at, self::steps());
    }
}

/// `MENINX_APP_SCRIPT_ONLY=canvas`: startup, these steps and the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    let mut s = vec![
        Log("--- startup (canvases only)"),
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
    use Step::{FillNew, GoPage, Log, MarkP2, Pause, SetLang, Shot, SnapTo, Submit, Wait, WaitCreated, WaitText};
    let mut s = vec![
        Log("--- canvases: html page, reload, markdown file, close"),
        FillNew {
            repo: Repo::Test,
            provider: "shell",
            title: "canvases",
        },
        Submit,
        WaitCreated(30_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        p(PStep::WriteFixture),
        // Renderers: installed in settings (the kind picked, one of several found) and turned
        // on in the profile.
        Log("--- renderers: install in settings (zip picker, a bad zip, a folder with four), turn on"),
        GoPage(Page::Settings),
        Step::App(Message::SettingsTab(crate::ui_state::SettingsTab::Server)),
        p(PStep::BrowseZip),
        p(PStep::WaitPickFile("fake.zip", 10_000)),
        Wait(300),
        Shot("canvas_00a_pick_zip"),
        Step::App(Message::PickConfirm),
        p(PStep::WaitInstallLocation("fake.zip", 5_000)),
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Install(String::new(), false))),
        p(PStep::WaitInstallError("not a zip", 15_000)),
        p(PStep::InstallFolder),
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Install(String::new(), false))),
        p(PStep::WaitInstallChoose(4, 15_000)),
        Wait(300),
        Shot("canvas_00b_install_choose"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_canvas_00b_install_choose"),
        SetLang(LanguagePref::Fixed(Lang::En)),
    ];
    for (i, id) in ["a2ui", "cards", "react", "runner"].into_iter().enumerate() {
        if i > 0 {
            s.push(p(PStep::InstallFolder));
        }
        s.extend([
            Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Install(id.into(), false))),
            p(PStep::WaitInstalled(id, 15_000)),
        ]);
        if i == 0 {
            s.extend([Wait(300), Shot("canvas_00c_installed")]);
        }
        s.push(Step::App(Message::CloseModal));
    }
    s.extend([
        // Settings lists them, on in no profile; the profile page turns them on.
        p(PStep::WaitSettingsRenderers(4, 0, 10_000)),
        // 업데이트: the dialog with the recorded source; pointed again at the folder holding
        // all four, the one with its id is taken.
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Update("a2ui".into()))),
        p(PStep::WaitInstallLocation("renderer-src", 5_000)),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(400),
        Shot("ko_canvas_00e_update"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        p(PStep::InstallFolder),
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Install(String::new(), true))),
        p(PStep::WaitInstalled("a2ui", 15_000)),
        Step::App(Message::CloseModal),
        SnapTo(crate::app::PAGE_SCROLL_ID, 1.0),
        Wait(400),
        Shot("canvas_00d_settings_renderers"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(400),
        Shot("ko_canvas_00d_settings_renderers"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        GoPage(Page::Configurations),
        Step::App(Message::CfgEdit("default".into())),
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Toggle("default".into(), "a2ui".into(), true))),
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Toggle("default".into(), "cards".into(), true))),
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Toggle("default".into(), "react".into(), true))),
        Step::App(Message::Renderer(crate::renderers_ui::RendererMsg::Toggle("default".into(), "runner".into(), true))),
        p(PStep::WaitSettingsRenderers(4, 4, 10_000)),
        GoPage(Page::Work),
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "page")),
        p(PStep::WaitTabs(1, Some("page"), 10_000)),
        p(PStep::WaitPage(30_000)),
        Wait(500),
        Shot("canvas_01_page"),
        // The same id: the tab reloads, no second tab.
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "page")),
        p(PStep::WaitPage(30_000)),
        p(PStep::WaitTabs(1, Some("page"), 5_000)),
        // A Markdown file of the session folder, rendered.
        p(PStep::Agent("show", "notes")),
        p(PStep::WaitTabs(2, Some("notes"), 10_000)),
        p(PStep::WaitMarkdown(30_000)),
        Wait(500),
        Shot("canvas_02_markdown"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_canvas_02_markdown"),
        Pause("ko_canvas_02_markdown"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        // A page that sends events to the agent.
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "form")),
        p(PStep::WaitTabs(3, Some("form"), 10_000)),
        p(PStep::WaitForm(30_000)),
        Wait(500),
        Shot("canvas_03_events"),
        // The header's switch turns the page's events off: its sends are refused, then on again.
        p(PStep::Switch("form", false)),
        p(PStep::WaitSwitched("form", false, 5_000)),
        p(PStep::ProbeFormSend),
        p(PStep::WaitFormSend("refused", 10_000)),
        Wait(300),
        Shot("canvas_03b_events_off"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_canvas_03b_events_off"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        p(PStep::Switch("form", true)),
        p(PStep::WaitSwitched("form", true, 5_000)),
        p(PStep::ProbeFormSend),
        p(PStep::WaitFormSend("sent", 10_000)),
        p(PStep::Agent("close", "form")),
        p(PStep::WaitTabs(2, None, 5_000)),
        // A renderer of the profile draws the agent's content.
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "drawn")),
        p(PStep::WaitTabs(3, Some("drawn"), 10_000)),
        p(PStep::WaitDrawn(30_000)),
        Wait(500),
        Shot("canvas_04_renderer"),
        // Shown again: new content, no reload.
        p(PStep::NewContent),
        p(PStep::Agent("show", "drawn")),
        p(PStep::WaitUpdated(15_000)),
        p(PStep::WaitTabs(3, Some("drawn"), 5_000)),
        p(PStep::Agent("close", "drawn")),
        p(PStep::WaitTabs(2, None, 5_000)),
        // A renderer that calls tools: the user allows this version of it once; it runs only
        // its own scripts.
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "tooled")),
        p(PStep::WaitTabs(3, Some("tooled"), 10_000)),
        p(PStep::WaitAsked(30_000)),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_canvas_05_renderer_tools"),
        Pause("ko_canvas_05_renderer_tools"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        Wait(200),
        Shot("canvas_05_renderer_tools"),
        Step::App(Message::Approval(crate::approvals_ui::ApprovalMsg::Answer("session"))),
        p(PStep::WaitTooled(30_000)),
        p(PStep::NewToolContent),
        p(PStep::Agent("show", "tooled")),
        p(PStep::WaitToolUpdated(15_000)),
        p(PStep::Agent("close", "tooled")),
        p(PStep::WaitTabs(2, None, 5_000)),
        // The A2UI example renderer of the repository.
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "ui")),
        p(PStep::WaitTabs(3, Some("ui"), 10_000)),
        Wait(1500),
        p(PStep::ProbeA2ui),
        p(PStep::WaitA2ui(30_000)),
        Shot("canvas_06_a2ui"),
        p(PStep::NewA2uiContent),
        p(PStep::Agent("show", "ui")),
        p(PStep::ProbeA2uiUpdated),
        p(PStep::WaitA2uiUpdated(15_000)),
        p(PStep::Agent("close", "ui")),
        p(PStep::WaitTabs(2, None, 5_000)),
    ]);
    // The React example renderer loads React and Babel from unpkg.com: only with the network.
    if std::env::var_os("MENINX_APP_SCRIPT_NET").is_some() {
        s.extend([
            p(PStep::ClearConsole),
            p(PStep::Agent("show", "rx")),
            p(PStep::WaitTabs(3, Some("rx"), 10_000)),
            Wait(3000),
            p(PStep::ProbeReact),
            p(PStep::WaitReact(30_000)),
            Shot("canvas_08_react"),
            p(PStep::Agent("close", "rx")),
            p(PStep::WaitTabs(2, None, 5_000)),
        ]);
    }
    s.extend([
        p(PStep::Agent("close", "page")),
        p(PStep::WaitTabs(1, None, 5_000)),
        p(PStep::Agent("close", "notes")),
        p(PStep::WaitTabs(0, None, 5_000)),
        // The profile page lists them; a tool blocked there is shown blocked.
        GoPage(Page::Configurations),
        Step::App(Message::CfgEdit("default".into())),
        Step::App(Message::RendererBlock("default".into(), "runner".into(), "sessions".into(), true)),
        p(PStep::WaitRenderers(true, 10_000)),
        SnapTo(crate::app::PROFILE_PAGE_ID, 0.3),
        Wait(400),
        Shot("canvas_07_profile_renderers"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(400),
        Shot("ko_canvas_07_profile_renderers"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        Step::App(Message::RendererBlock("default".into(), "runner".into(), "sessions".into(), false)),
        p(PStep::WaitRenderers(false, 10_000)),
        GoPage(Page::Work),
    ]);
    s
}

/// Run `js` in the page of canvas `id` of the session.
fn run_js(sc: &mut Script, app: &ServerApp, sid: &str, id: &str, js: &str) {
    let view = app
        .sessions
        .iter()
        .flat_map(|l| l.browsers.iter())
        .find(|b| b.canvas.as_ref().is_some_and(|p| p.session == sid && p.id == id))
        .and_then(|b| b.view.as_ref());
    sc.check(view.is_some(), &format!("the canvas {id} has a page"));
    if let Some(v) = view {
        v.execute_js(js);
    }
}

/// Open canvas tabs of the session and whether one shows `id`.
fn tabs(app: &ServerApp, sid: &str, id: Option<&str>) -> (usize, bool) {
    let all: Vec<&crate::canvas_ui::CanvasTab> = app
        .sessions
        .iter()
        .flat_map(|l| l.browsers.iter())
        .filter_map(|b| b.canvas.as_ref())
        .filter(|p| p.session == sid)
        .collect();
    (all.len(), id.is_none_or(|id| all.iter().any(|p| p.id == id)))
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: PStep, el: Duration) -> (bool, Task<Message>) {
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
    let sid = sc.id(P2).unwrap_or_default();
    let next = match st {
        PStep::WriteFixture => {
            let root = app.live(&sid).map(|l| PathBuf::from(&l.info.root)).unwrap_or_default();
            let dir = pc.data_dir.join("sessions").join(&sid).join("canvases");
            let notes = root.join("CANVAS-notes.md");
            let r = (|| -> std::io::Result<()> {
                std::fs::create_dir_all(root.join("canvas-assets"))?;
                std::fs::create_dir_all(&dir)?;
                std::fs::write(root.join("canvas-assets").join("a.css"), CSS)?;
                std::fs::write(&notes, MARKDOWN)?;
                // What the daemon writes for `meninx_canvas` (`meninx_core::canvas`).
                std::fs::write(dir.join("page.html"), PAGE)?;
                std::fs::write(dir.join("form.html"), FORM)?;
                let rec = |v: serde_json::Value| serde_json::to_vec_pretty(&v).expect("json");
                // Renderers to install (`renderer_src`) and a canvas drawn with one; and a file
                // named .zip that is none.
                let cards = renderer_src(pc).join("cards");
                std::fs::create_dir_all(renderer_src(pc))?;
                std::fs::write(renderer_src(pc).join("fake.zip"), "not a zip")?;
                std::fs::create_dir_all(cards.join("lib"))?;
                std::fs::write(cards.join("renderer.json"), CARDS_MANIFEST)?;
                std::fs::write(cards.join("index.html"), CARDS)?;
                std::fs::write(cards.join("lib").join("cards.js"), "window.cardsLoaded = 'yes';")?;
                std::fs::write(dir.join("drawn.content"), r#"{"items": ["alpha", "beta"]}"#)?;
                let runner = cards.with_file_name("runner");
                std::fs::create_dir_all(runner.join("lib"))?;
                std::fs::write(runner.join("renderer.json"), RUNNER_MANIFEST)?;
                std::fs::write(runner.join("index.html"), RUNNER)?;
                std::fs::write(runner.join("lib").join("run.js"), RUNNER_JS)?;
                std::fs::write(dir.join("tooled.content"), "hi")?;
                let a2ui = cards.with_file_name("a2ui");
                std::fs::create_dir_all(&a2ui)?;
                for (name, text) in A2UI_FILES {
                    std::fs::write(a2ui.join(name), text)?;
                }
                std::fs::write(dir.join("ui.content"), A2UI_CONTENT)?;
                let react = cards.with_file_name("react");
                std::fs::create_dir_all(&react)?;
                for (name, text) in REACT_FILES {
                    std::fs::write(react.join(name), text)?;
                }
                std::fs::write(dir.join("rx.content"), REACT_CONTENT)?;
                std::fs::write(
                    dir.join("rx.json"),
                    rec(serde_json::json!({"id": "rx", "title": "Counter", "kind": "renderer", "renderer": "react", "events": "queue", "updated": 1})),
                )?;
                std::fs::write(
                    dir.join("ui.json"),
                    rec(serde_json::json!({"id": "ui", "title": "Order", "kind": "renderer", "renderer": "a2ui", "events": "queue", "updated": 1})),
                )?;
                std::fs::write(
                    dir.join("tooled.json"),
                    rec(serde_json::json!({"id": "tooled", "title": "Runner", "kind": "renderer", "renderer": "runner", "updated": 1})),
                )?;
                std::fs::write(
                    dir.join("drawn.json"),
                    rec(serde_json::json!({"id": "drawn", "title": "Cards", "kind": "renderer", "renderer": "cards", "events": "queue", "updated": 1})),
                )?;
                std::fs::write(
                    dir.join("form.json"),
                    rec(serde_json::json!({"id": "form", "title": "Order form", "kind": "html", "events": "queue", "updated": 1})),
                )?;
                std::fs::write(
                    dir.join("page.json"),
                    rec(serde_json::json!({"id": "page", "title": "Canvas page", "kind": "html", "updated": 1})),
                )?;
                let file = std::fs::canonicalize(&notes)?;
                std::fs::write(
                    dir.join("notes.json"),
                    rec(serde_json::json!({"id": "notes", "title": "Release notes", "kind": "file", "file": file, "updated": 1})),
                )?;
                Ok(())
            })();
            sc.check(r.is_ok(), &format!("canvases written to {} ({r:?})", dir.display()));
            true
        }
        PStep::Agent(action, id) => {
            let (title, kind, events) = match id {
                "page" => ("Canvas page", "html", "off"),
                "form" => ("Order form", "html", "queue"),
                "drawn" => ("Cards", "renderer", "queue"),
                "tooled" => ("Runner", "renderer", "off"),
                "ui" => ("Order", "renderer", "queue"),
                "rx" => ("Counter", "renderer", "queue"),
                _ => ("Release notes", "file", "off"),
            };
            let renderer = match id {
                "drawn" => Some("cards"),
                "tooled" => Some("runner"),
                "ui" => Some("a2ui"),
                "rx" => Some("react"),
                _ => None,
            };
            let args = serde_json::json!({
                "action": action,
                "canvas": id,
                "title": title,
                "kind": kind,
                "url": crate::canvas_ui::canvas_url(&sid, id),
                "events": events,
                "renderer": renderer,
            });
            // As the server hands it over (the reply goes to an unknown request: ignored).
            task = app.on_agent_request(pc, u64::MAX, sid.clone(), "meninx_canvas".into(), args.to_string());
            true
        }
        PStep::WaitTabs(n, id, ms) => {
            let (got, shows) = tabs(app, &sid, id);
            wait!(
                got == n && shows,
                ms,
                format!("canvas tabs: {got} (want {n}), showing {id:?}: {shows}")
            )
        }
        PStep::WaitPage(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "CANVAS DONE" || l.starts_with("CANVAS FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                let css = lines.iter().any(|l| l.starts_with("CANVAS css ") && l != "CANVAS css 0");
                sc.check(has("CANVAS Meninx undefined"), "a canvas page gets no window.meninx");
                sc.check(css, "files of the session folder are served");
                sc.check(has("CANVAS outside 404"), "files outside the session folder are not served");
                sc.check(has("CANVAS post 405"), "a canvas is read only");
                sc.check(
                    lines.iter().any(|l| l == "CANVAS other blocked" || l == "CANVAS other 403"),
                    "another canvas's origin is not reachable",
                );
                sc.check(has("CANVAS DONE"), &format!("the page finished: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the canvas page never finished: {lines:?}"))
            }
        }
        PStep::WaitForm(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "FORM DONE" || l.starts_with("FORM FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                sc.check(has("FORM send function"), "a page shown with events gets meninx.canvas.send");
                sc.check(has("FORM id form"), "meninx.canvas.info() names the canvas");
                sc.check(has("FORM sent queue"), "its event reached the server (queue delivery: the session runs a shell, not an agent)");
                sc.check(has("FORM get 403"), "the event endpoint takes POST only");
                sc.check(has("FORM bad refused"), "a bad event type is refused");
                sc.check(has("FORM DONE"), &format!("the page finished: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the page with events never finished: {lines:?}"))
            }
        }
        PStep::WaitDrawn(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "DRAW DONE" || l.starts_with("DRAW FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                sc.check(has("DRAW content alpha,beta"), "a renderer page gets the agent's JSON content");
                sc.check(has("DRAW own yes"), "a renderer page loads its own files");
                sc.check(has("DRAW session 404"), "a renderer page gets no files of the session");
                sc.check(has("DRAW sent queue"), "a renderer page sends events (the renderer's delivery)");
                sc.check(has("DRAW DONE"), &format!("the renderer page finished: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the renderer page never finished: {lines:?}"))
            }
        }
        PStep::NewContent => {
            let file = pc.data_dir.join("sessions").join(&sid).join("canvases").join("drawn.content");
            let r = std::fs::write(&file, r#"{"items": ["gamma"]}"#);
            sc.check(r.is_ok(), &format!("new content written to {} ({r:?})", file.display()));
            true
        }
        PStep::WaitUpdated(ms) => {
            let lines = console_lines();
            let updated = lines.iter().any(|l| l == "DRAW update gamma");
            if updated {
                let loads = lines.iter().filter(|l| l.starts_with("DRAW content")).count();
                sc.check(loads == 1, &format!("the renderer page was not reloaded: {lines:?}"));
                sc.check(true, "a renderer page gets new content with meninx.canvas.onUpdate");
                true
            } else {
                wait!(false, ms, format!("the renderer page never got the new content: {lines:?}"))
            }
        }
        PStep::WaitMarkdown(ms) => {
            // Rendered Markdown runs no scripts (`meninx_core::canvas::MARKDOWN_CSP`): the page
            // loaded and CEF refused its inline script.
            let lines = console_lines();
            let blocked = lines.iter().any(|l| l.contains("violates the following Content Security Policy"));
            let ran = lines.iter().any(|l| l.starts_with("CANVAS MD"));
            wait!(
                blocked || ran,
                ms,
                format!("the Markdown file is rendered: {lines:?}")
            ) && {
                sc.check(blocked && !ran, &format!("rendered Markdown runs no scripts: {lines:?}"));
                true
            }
        }
        PStep::WaitAsked(ms) => {
            let shown = match &app.modal {
                Some(crate::app::Modal::Approval(f)) => Some((f.capability.clone(), f.detail.clone())),
                _ => None,
            };
            wait!(
                shown.as_ref().is_some_and(|(c, d)| c == "renderer.tools" && d.contains("tools: sessions")),
                ms,
                format!("the user is asked about the renderer's tools: {shown:?}")
            )
        }
        PStep::WaitTooled(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "RUN DONE" || l.starts_with("RUN FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                sc.check(has("RUN content hi"), "a renderer with tools gets its content");
                sc.check(has("RUN session mine"), "once allowed, it calls a feature it lists");
                sc.check(has("RUN exec refused"), "it cannot call what it does not list");
                sc.check(has("RUN net blocked"), "its pages reach no other site (CSP)");
                sc.check(
                    !has("RUN inline") && lines.iter().any(|l| l.contains("violates the following Content Security Policy")),
                    "its inline script is blocked (CSP)",
                );
                sc.check(has("RUN DONE"), &format!("the renderer with tools finished: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the renderer with tools never finished: {lines:?}"))
            }
        }
        PStep::NewToolContent => {
            let file = pc.data_dir.join("sessions").join(&sid).join("canvases").join("tooled.content");
            let r = std::fs::write(&file, "bye");
            sc.check(r.is_ok(), &format!("new content written to {} ({r:?})", file.display()));
            true
        }
        PStep::WaitToolUpdated(ms) => {
            let lines = console_lines();
            if lines.iter().any(|l| l == "RUN update bye") {
                let loads = lines.iter().filter(|l| l.starts_with("RUN content")).count();
                sc.check(loads == 1, &format!("the renderer with tools updated without a reload: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the renderer with tools never got the new content: {lines:?}"))
            }
        }
        PStep::ProbeA2ui | PStep::ProbeA2uiUpdated | PStep::ProbeReact => {
            let id = if matches!(st, PStep::ProbeReact) { "rx" } else { "ui" };
            let js = if matches!(st, PStep::ProbeA2ui) {
                A2UI_PROBE.to_owned()
            } else if matches!(st, PStep::ProbeReact) {
                REACT_PROBE.to_owned()
            } else {
                // The page kept its state (no reload) and drew the new data model.
                r#"(async () => {
  const q = (s) => document.querySelector(s);
  for (let i = 0; i < 100 && q('[data-id=title]')?.textContent !== 'Tea'; i++) await new Promise((r) => setTimeout(r, 100));
  console.log('A2UI updated ' + q('[data-id=title]')?.textContent + ' ' + (window.fetch.toString().includes('/__meninx/event') ? 'same page' : 'reloaded'));
})();"#
                    .to_owned()
            };
            run_js(sc, app, &sid, id, &js);
            true
        }
        PStep::Switch(id, on) => {
            let tab = app.canvas_tab_id(&sid, id);
            sc.check(tab.is_some(), &format!("canvas {id} has a tab"));
            if let Some(tab) = tab {
                task = app.update(pc, Message::Canvas(crate::canvas_ui::CanvasMsg::SetEvents(tab, on)));
            }
            true
        }
        PStep::WaitSwitched(id, on, ms) => {
            let paused = app
                .sessions
                .iter()
                .flat_map(|l| l.browsers.iter())
                .filter_map(|b| b.canvas.as_ref())
                .find(|p| p.session == sid && p.id == id)
                .map(|p| p.paused);
            wait!(paused == Some(!on), ms, format!("the tab of {id} shows its events on: {on} (paused {paused:?})"))
        }
        PStep::ProbeFormSend => {
            crate::canvas_ui::clear_console();
            run_js(
                sc,
                app,
                &sid,
                "form",
                "meninx.canvas.send('switch', 1).then(() => console.log('FORM switch sent'), (e) => console.log('FORM switch refused ' + e.message));",
            );
            true
        }
        PStep::WaitFormSend(what, ms) => {
            let lines = console_lines();
            let line = lines.iter().find(|l| l.starts_with("FORM switch ")).cloned();
            wait!(
                line.as_deref().is_some_and(|l| l.starts_with(&format!("FORM switch {what}"))),
                ms,
                format!("the form page's send was {what}: {line:?}")
            )
        }
        PStep::WaitReact(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "REACT DONE" || l.starts_with("REACT FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                let event = lines.iter().find(|l| l.starts_with("REACT event ")).cloned().unwrap_or_default();
                sc.check(has("REACT first Clicked 2 times"), "the React renderer runs the TSX module (a typed default prop)");
                sc.check(has("REACT clicked Clicked 3 times"), "React state updates on a click");
                sc.check(
                    event.contains(r#""type":"counter.done""#) && event.contains(r#""data":{"n":3}"#),
                    &format!("the component sends an event with `meninx`: {event}"),
                );
                sc.check(has("REACT DONE"), &format!("the React probe finished: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the React probe never finished: {lines:?}"))
            }
        }
        PStep::WaitA2ui(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "A2UI DONE" || l.starts_with("A2UI FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                let event = lines.iter().find(|l| l.starts_with("A2UI event ")).cloned().unwrap_or_default();
                sc.check(has("A2UI title Coffee beans"), "the A2UI renderer draws a bound Text");
                sc.check(has("A2UI problems none"), "the A2UI content has no problems");
                sc.check(has("A2UI sizes Small #2,Large #2"), "a template draws an item each, relative paths and formatString");
                sc.check(has("A2UI label Order 2"), "a Button label from formatString");
                sc.check(
                    event.contains(r#""type":"a2ui.action""#)
                        && event.contains(r#""name":"order""#)
                        && event.contains(r#""context":{"qty":2,"note":"gift wrap"}"#)
                        && event.contains(r#""surfaceId":"order""#),
                    &format!("the Button sends its action with the typed note: {event}"),
                );
                sc.check(
                    lines.iter().any(|l| l.starts_with("A2UI status ok ")),
                    "the server took the A2UI action",
                );
                sc.check(
                    has("A2UI checked true At most 20 characters."),
                    "@checks: a failing check disables the Button and shows its message",
                );
                sc.check(has("A2UI DONE"), &format!("the A2UI probe finished: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the A2UI probe never finished: {lines:?}"))
            }
        }
        PStep::NewA2uiContent => {
            let file = pc.data_dir.join("sessions").join(&sid).join("canvases").join("ui.content");
            let mut v: Vec<serde_json::Value> = serde_json::from_str(A2UI_CONTENT).expect("A2UI content");
            v.push(serde_json::json!({"version": "1.0", "updateDataModel": {"surfaceId": "order", "path": "/item", "value": "Tea"}}));
            let r = std::fs::write(&file, serde_json::to_vec(&v).expect("json"));
            sc.check(r.is_ok(), &format!("new A2UI content written to {} ({r:?})", file.display()));
            true
        }
        PStep::WaitA2uiUpdated(ms) => {
            let lines = console_lines();
            let line = lines.iter().find(|l| l.starts_with("A2UI updated "));
            wait!(
                line.is_some_and(|l| l == "A2UI updated Tea same page"),
                ms,
                format!("the A2UI page drew the new content without a reload: {line:?}")
            )
        }
        PStep::WaitRenderers(blocked, ms) => {
            let list = app.configs.iter().find(|c| c.slug == "default").map(|c| c.renderers.clone()).unwrap_or_default();
            let ids: Vec<&str> = list.iter().map(|r| r.id.as_str()).collect();
            let runner = list.iter().find(|r| r.id == "runner");
            let a2ui = list.iter().find(|r| r.id == "a2ui");
            wait!(
                ids == ["a2ui", "cards", "react", "runner"]
                    && list.iter().all(|r| r.enabled && r.source.as_ref().is_some_and(|s| s.kind == "folder"))
                    && a2ui.is_some_and(|r| r.error.is_none() && r.guide && r.content == "json")
                    && runner.is_some_and(|r| r.tools == ["sessions"] && r.blocked.iter().any(|b| b == "sessions") == blocked),
                ms,
                format!("the profile lists its renderers, the runner's sessions blocked: {blocked} ({list:?})")
            )
        }
        PStep::BrowseZip => {
            use crate::renderers_ui::{RendererMsg as R, SourceKind};
            let src = renderer_src(pc).display().to_string();
            let mut tasks = Vec::new();
            for m in [R::Open, R::Kind(SourceKind::Zip), R::Location(src), R::Browse] {
                tasks.push(app.update(pc, Message::Renderer(m)));
            }
            task = Task::batch(tasks);
            true
        }
        PStep::WaitPickFile(name, ms) => {
            let mut found = None;
            if let Some(crate::app::Modal::PickRoot(f)) = &mut app.modal
                && let Some(i) = f.listing.as_ref().and_then(|l| l.entries.iter().position(|e| e.is_file && e.name == name))
            {
                f.selected = Some(i);
                found = Some(f.listing.as_ref().map(|l| l.entries.iter().map(|e| format!("{}{}", e.name, if e.is_file { "" } else { "/" })).collect::<Vec<_>>()));
            }
            wait!(found.is_some(), ms, format!("the zip picker lists {name} after the folders: {found:?}"))
        }
        PStep::WaitInstallLocation(end, ms) => {
            let loc = match &app.modal {
                Some(crate::app::Modal::RendererInstall(f)) => Some(f.location.clone()),
                _ => None,
            };
            wait!(loc.as_deref().is_some_and(|l| l.ends_with(end)), ms, format!("the install dialog is back with the picked file: {loc:?}"))
        }
        PStep::WaitInstallError(needle, ms) => {
            let e = match &app.modal {
                Some(crate::app::Modal::RendererInstall(f)) => f.error.clone(),
                _ => None,
            };
            wait!(e.as_deref().is_some_and(|e| e.contains(needle)), ms, format!("the install dialog shows the error: {e:?}"))
        }
        PStep::InstallFolder => {
            use crate::renderers_ui::{RendererMsg as R, SourceKind};
            let src = renderer_src(pc).display().to_string();
            let mut tasks = Vec::new();
            if !matches!(app.modal, Some(crate::app::Modal::RendererInstall(_))) {
                tasks.push(app.update(pc, Message::Renderer(R::Open)));
            }
            for m in [R::Kind(SourceKind::Folder), R::Location(src)] {
                tasks.push(app.update(pc, Message::Renderer(m)));
            }
            task = Task::batch(tasks);
            true
        }
        PStep::WaitInstallChoose(n, ms) => {
            let ids: Vec<String> = match &app.modal {
                Some(crate::app::Modal::RendererInstall(f)) => f.choose.iter().map(|c| c.id.clone()).collect(),
                _ => Vec::new(),
            };
            wait!(ids.len() == n, ms, format!("the install dialog offers {n} renderers: {ids:?}"))
        }
        PStep::WaitInstalled(id, ms) => {
            let done = match &app.modal {
                Some(crate::app::Modal::RendererInstall(f)) => f.done.as_ref().map(|i| i.id.clone()),
                _ => None,
            };
            wait!(done.as_deref() == Some(id), ms, format!("{id} installed ({done:?})"))
        }
        PStep::WaitSettingsRenderers(n, on, ms) => {
            let list: Vec<(String, Vec<String>)> =
                app.installed_renderers().into_iter().map(|(r, p)| (r.id.clone(), p)).collect();
            wait!(
                list.len() == n && list.iter().filter(|(_, p)| !p.is_empty()).count() == on,
                ms,
                format!("settings lists {n} renderers, {on} of them on in a profile: {list:?}")
            )
        }
        PStep::ClearConsole => {
            crate::canvas_ui::clear_console();
            true
        }
    };
    (next, task)
}
