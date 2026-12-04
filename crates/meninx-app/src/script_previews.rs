//! App script steps for previews (`previews_ui.rs`, `docs/previews.md`): previews the server
//! stored (written here as the daemon writes them: `<data>/sessions/<id>/previews/`) open as
//! tabs when the agent's `meninx_preview` arrives as the server hands it over; the HTML page (real
//! CEF, served through `meninx-preview://`) has no `window.meninx`, loads files of the session folder,
//! is refused files outside it, other origins and writes; the same id reloads the tab; a
//! Markdown file is rendered and its script blocked; a page shown with `events` gets `meninx.preview.send` and its
//! events reach the server (`docs/preview-renderers.md`); `close` closes the tab. Screenshots `preview_*` (Korean
//! `ko_preview_*`). A child module of `script.rs`: it uses the script's helpers.

use crate::pc::Pc;
use super::*;
use crate::previews_ui::console_lines;

#[derive(Debug, Clone)]
pub(super) enum PStep {
    /// Write the previews (records and pages) and the session folder's files.
    WriteFixture,
    /// The agent's `meninx_preview` (`show` of a fixture preview / `close`) as the server hands it over.
    Agent(&'static str, &'static str),
    /// This many preview tabs of the P2 session are open, one of them showing this id (or none).
    WaitTabs(usize, Option<&'static str>, u64),
    /// The HTML page logged `PREVIEW DONE`; then its lines are checked.
    WaitPage(u64),
    /// The page with events logged `FORM DONE`; then its lines are checked.
    WaitForm(u64),
    /// The renderer page logged `DRAW DONE`; then its lines are checked.
    WaitDrawn(u64),
    /// The daemon stored new content for the renderer preview (as `meninx_preview` does).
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
    /// Forget the pages' lines.
    ClearConsole,
}

fn p(x: PStep) -> Step {
    Step::Preview(x)
}

const PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>page</title><link rel="stylesheet" href="preview-assets/a.css"></head>
<body><h1>Preview page</h1><ul id="out"></ul>
<script type="module">
const out = (t) => {
  const li = document.createElement('li');
  li.textContent = t;
  document.getElementById('out').append(li);
  console.log('PREVIEW ' + t);
};
try {
  out('Meninx ' + typeof window.meninx);
  out('css ' + (await fetch('preview-assets/a.css').then((r) => r.text())).length);
  out('outside ' + (await fetch('/..%5C..%5Csecret.txt').then((r) => r.status)));
  out('post ' + (await fetch('preview-assets/a.css', { method: 'POST', body: 'x' }).then((r) => r.status)));
  const session = location.hostname.slice(location.hostname.indexOf('.') + 1);
  out('other ' + (await fetch('meninx-preview://other.' + session + '/').then((r) => r.status, () => 'blocked')));
  out('DONE');
} catch (e) { out('FAIL ' + e.message); }
</script></body></html>
"#;

/// A page shown with `events: queue`: `window.meninx.preview` is there before its scripts.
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
  out('send ' + typeof window.meninx?.preview?.send);
  out('id ' + meninx.preview.info().id);
  const r = await meninx.preview.send('submit', { size: 'L' });
  out('sent ' + r.delivery);
  out('get ' + (await fetch('/__meninx/event').then((r) => r.status)));
  out('bad ' + (await meninx.preview.send('Bad type!', 1).then(() => 'sent', () => 'refused')));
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
  const c = await meninx.preview.content();
  out('content ' + c.items.join(','));
  out('own ' + window.cardsLoaded);
  out('session ' + (await fetch('/preview-assets/a.css').then((r) => r.status)));
  out('sent ' + (await meninx.preview.send('pick', c.items[0])).delivery);
  meninx.preview.onUpdate((n) => out('update ' + n.items.join(',')));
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
    out('content ' + (await meninx.preview.content()));
    const s = await meninx.sessions.get();
    out('session ' + (s.id === meninx.preview.info().session ? 'mine' : 'other'));
    out('exec ' + (await meninx.exec({ command: 'echo hi' }).then(() => 'ran', () => 'refused')));
    out('net ' + (await fetch('https://example.com/').then(() => 'reached', () => 'blocked')));
    meninx.preview.onUpdate((c) => out('update ' + c));
    out('DONE');
  } catch (e) { out('FAIL ' + e.message); }
})();
"#;

const CSS: &str = "body { background: #1e1f22; color: #d4d6db; font: 14px sans-serif; }\n";

const MARKDOWN: &str = "# Release notes\n\n| Item | State |\n|---|---|\n| Previews | done |\n\n- [x] html\n- [x] markdown\n- [ ] more\n\n```rust\nfn main() {}\n```\n\n<script>console.log('PREVIEW MD ' + document.querySelector('h1').textContent)</script>\n";

/// Run the preview steps after the widget steps (before the server stop).
pub(super) fn splice(steps: &mut Vec<Step>) {
    let at = steps.iter().position(
        |s| matches!(s, Step::Log(t) if t.starts_with("--- stop the server from the settings page")),
    );
    if let Some(at) = at {
        steps.splice(at..at, self::steps());
    }
}

/// `MENINX_APP_SCRIPT_ONLY=preview`: startup, these steps and the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    let mut s = vec![
        Log("--- startup (previews only)"),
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
    use Step::{FillNew, Log, MarkP2, Pause, SetLang, Shot, Submit, Wait, WaitCreated, WaitText};
    vec![
        Log("--- previews: html page, reload, markdown file, close"),
        FillNew {
            repo: Repo::Test,
            provider: "shell",
            title: "previews",
        },
        Submit,
        WaitCreated(30_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        p(PStep::WriteFixture),
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "page")),
        p(PStep::WaitTabs(1, Some("page"), 10_000)),
        p(PStep::WaitPage(30_000)),
        Wait(500),
        Shot("preview_01_page"),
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
        Shot("preview_02_markdown"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        Shot("ko_preview_02_markdown"),
        Pause("ko_preview_02_markdown"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        // A page that sends events to the agent.
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "form")),
        p(PStep::WaitTabs(3, Some("form"), 10_000)),
        p(PStep::WaitForm(30_000)),
        Wait(500),
        Shot("preview_03_events"),
        p(PStep::Agent("close", "form")),
        p(PStep::WaitTabs(2, None, 5_000)),
        // A renderer of the profile draws the agent's content.
        p(PStep::ClearConsole),
        p(PStep::Agent("show", "drawn")),
        p(PStep::WaitTabs(3, Some("drawn"), 10_000)),
        p(PStep::WaitDrawn(30_000)),
        Wait(500),
        Shot("preview_04_renderer"),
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
        Shot("ko_preview_05_renderer_tools"),
        Pause("ko_preview_05_renderer_tools"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        Wait(200),
        Shot("preview_05_renderer_tools"),
        Step::App(Message::Approval(crate::approvals_ui::ApprovalMsg::Answer("session"))),
        p(PStep::WaitTooled(30_000)),
        p(PStep::NewToolContent),
        p(PStep::Agent("show", "tooled")),
        p(PStep::WaitToolUpdated(15_000)),
        p(PStep::Agent("close", "tooled")),
        p(PStep::WaitTabs(2, None, 5_000)),
        p(PStep::Agent("close", "page")),
        p(PStep::WaitTabs(1, None, 5_000)),
        p(PStep::Agent("close", "notes")),
        p(PStep::WaitTabs(0, None, 5_000)),
    ]
}

/// Open preview tabs of the session and whether one shows `id`.
fn tabs(app: &ServerApp, sid: &str, id: Option<&str>) -> (usize, bool) {
    let all: Vec<&crate::previews_ui::PreviewTab> = app
        .sessions
        .iter()
        .flat_map(|l| l.browsers.iter())
        .filter_map(|b| b.preview.as_ref())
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
            let dir = pc.data_dir.join("sessions").join(&sid).join("previews");
            let notes = root.join("PREVIEW-notes.md");
            let r = (|| -> std::io::Result<()> {
                std::fs::create_dir_all(root.join("preview-assets"))?;
                std::fs::create_dir_all(&dir)?;
                std::fs::write(root.join("preview-assets").join("a.css"), CSS)?;
                std::fs::write(&notes, MARKDOWN)?;
                // What the daemon writes for `meninx_preview` (`meninx_core::preview`).
                std::fs::write(dir.join("page.html"), PAGE)?;
                std::fs::write(dir.join("form.html"), FORM)?;
                let rec = |v: serde_json::Value| serde_json::to_vec_pretty(&v).expect("json");
                // A renderer of the session's profile and a preview drawn with it.
                let cards = pc.data_dir.join("configurations").join("default").join("renderers").join("cards");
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
                    rec(serde_json::json!({"id": "page", "title": "Preview page", "kind": "html", "updated": 1})),
                )?;
                let file = std::fs::canonicalize(&notes)?;
                std::fs::write(
                    dir.join("notes.json"),
                    rec(serde_json::json!({"id": "notes", "title": "Release notes", "kind": "file", "file": file, "updated": 1})),
                )?;
                Ok(())
            })();
            sc.check(r.is_ok(), &format!("previews written to {} ({r:?})", dir.display()));
            true
        }
        PStep::Agent(action, id) => {
            let (title, kind, events) = match id {
                "page" => ("Preview page", "html", "off"),
                "form" => ("Order form", "html", "queue"),
                "drawn" => ("Cards", "renderer", "queue"),
                "tooled" => ("Runner", "renderer", "off"),
                _ => ("Release notes", "file", "off"),
            };
            let renderer = match id {
                "drawn" => Some("cards"),
                "tooled" => Some("runner"),
                _ => None,
            };
            let args = serde_json::json!({
                "action": action,
                "preview": id,
                "title": title,
                "kind": kind,
                "url": crate::previews_ui::preview_url(&sid, id),
                "events": events,
                "renderer": renderer,
            });
            // As the server hands it over (the reply goes to an unknown request: ignored).
            task = app.on_agent_request(pc, u64::MAX, sid.clone(), "meninx_preview".into(), args.to_string());
            true
        }
        PStep::WaitTabs(n, id, ms) => {
            let (got, shows) = tabs(app, &sid, id);
            wait!(
                got == n && shows,
                ms,
                format!("preview tabs: {got} (want {n}), showing {id:?}: {shows}")
            )
        }
        PStep::WaitPage(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "PREVIEW DONE" || l.starts_with("PREVIEW FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                let css = lines.iter().any(|l| l.starts_with("PREVIEW css ") && l != "PREVIEW css 0");
                sc.check(has("PREVIEW Meninx undefined"), "a preview page gets no window.meninx");
                sc.check(css, "files of the session folder are served");
                sc.check(has("PREVIEW outside 404"), "files outside the session folder are not served");
                sc.check(has("PREVIEW post 405"), "a preview is read only");
                sc.check(
                    lines.iter().any(|l| l == "PREVIEW other blocked" || l == "PREVIEW other 403"),
                    "another preview's origin is not reachable",
                );
                sc.check(has("PREVIEW DONE"), &format!("the page finished: {lines:?}"));
                true
            } else {
                wait!(false, ms, format!("the preview page never finished: {lines:?}"))
            }
        }
        PStep::WaitForm(ms) => {
            let lines = console_lines();
            let done = lines.iter().any(|l| l == "FORM DONE" || l.starts_with("FORM FAIL"));
            if done {
                let has = |t: &str| lines.iter().any(|l| l == t);
                sc.check(has("FORM send function"), "a page shown with events gets meninx.preview.send");
                sc.check(has("FORM id form"), "meninx.preview.info() names the preview");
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
            let file = pc.data_dir.join("sessions").join(&sid).join("previews").join("drawn.content");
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
                sc.check(true, "a renderer page gets new content with meninx.preview.onUpdate");
                true
            } else {
                wait!(false, ms, format!("the renderer page never got the new content: {lines:?}"))
            }
        }
        PStep::WaitMarkdown(ms) => {
            // Rendered Markdown runs no scripts (`meninx_core::preview::MARKDOWN_CSP`): the page
            // loaded and CEF refused its inline script.
            let lines = console_lines();
            let blocked = lines.iter().any(|l| l.contains("violates the following Content Security Policy"));
            let ran = lines.iter().any(|l| l.starts_with("PREVIEW MD"));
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
            let file = pc.data_dir.join("sessions").join(&sid).join("previews").join("tooled.content");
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
        PStep::ClearConsole => {
            crate::previews_ui::clear_console();
            true
        }
    };
    (next, task)
}
