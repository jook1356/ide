//! Canvases in the app (`docs/canvas.md`): an agent's `meninx_canvas` opens or reloads a
//! browser tab of the session's detail area marked as a canvas (`Browser.canvas`). HTML /
//! Markdown / file canvases come from `meninx-canvas://<id>.<session>/...`, a scheme the app
//! answers through the server (`canvas.file`) for the canvas's own tab only; unlike widget
//! pages they get no Meninx API, except `meninx.canvas.send` for HTML pages the agent showed
//! with `events` (`docs/canvas-renderers.md`): what the user does there reaches the agent.
//! URL canvases are ordinary web pages in such a tab (same id = the same tab). No approval: a
//! canvas only shows something in the user's own window.

use crate::tab_place::Opener;
use crate::pc::Pc;
use std::sync::{Arc, Mutex};

use iced::widget::{row, text};
use iced::{Alignment, Element, Fill, Subscription, Task, Widget as _};
use meninx_web::{Responder, SchemeRequest, SchemeResponse};

use crate::app::{ServerApp, Message};
use crate::browser::Browser;
use crate::detail::ItemKey;
use crate::i18n::tr;
use crate::style;
use crate::view::{svg_button, tip};

type El<'a> = Element<'a, Message>;

/// The URL scheme of canvas pages.
pub const SCHEME: &str = crate::url_schemes::CANVAS;

/// What a canvas tab shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasTab {
    /// The session whose agent showed it.
    pub session: String,
    pub id: String,
    pub title: String,
    /// `html`, `markdown`, `file` or `url`.
    pub kind: String,
    /// The page may send events to the agent (`meninx.canvas.send`).
    pub events: bool,
    /// The user turned its events off in the header (`canvas.set_events`).
    pub paused: bool,
    /// A renderer of the session's profile draws the agent's content (`meninx.canvas.content`).
    pub renderer: Option<String>,
}

impl CanvasTab {
    /// The page gets `window.meninx.canvas`.
    fn has_api(&self) -> bool {
        self.events || self.renderer.is_some()
    }
}

/// Tells a renderer page that its content changed (handled by `canvas.js`).
const UPDATE_JS: &str = "window.dispatchEvent(new Event('meninx:update'));";

/// Where a canvas page's Meninx API is (only pages that send events have one).
const API: &str = "/__meninx/";

/// `window.meninx.canvas` (served as `/__meninx/canvas.js`).
const CANVAS_JS: &str = r#"(() => {
  if (window.meninx) return;
  const dot = location.hostname.indexOf('.');
  const info = Object.freeze({ id: location.hostname.slice(0, dot), session: location.hostname.slice(dot + 1) });
  async function post(path, body) {
    const r = await fetch('/__meninx/' + path, {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    let j;
    try { j = await r.json(); } catch { throw new Error('Meninx: HTTP ' + r.status); }
    if (!j.ok) throw new Error(j.error || ('Meninx: HTTP ' + r.status));
    return j;
  }
  async function send(type, data) {
    const j = await post('event', { type: String(type), data: data === undefined ? null : data });
    return { seq: j.seq, delivery: j.delivery };
  }
  // Tools and host features the renderer lists (the user allows each version of it).
  const parse = (t) => { try { return JSON.parse(t); } catch { return t; } };
  const call = async (name, args) => parse((await post('call', { name: String(name), args: args ?? {} })).text);
  const host = call;
  async function content() {
    const r = await fetch('/__meninx/content');
    if (!r.ok) throw new Error('Meninx: ' + (await r.text()));
    return (r.headers.get('Content-Type') || '').startsWith('application/json') ? r.json() : r.text();
  }
  // The agent showed the same renderer canvas again: new content without a reload, for
  // pages that listen; the others reload.
  const listeners = [];
  const onUpdate = (cb) => { listeners.push(cb); };
  window.addEventListener('meninx:update', async () => {
    if (!listeners.length) { location.reload(); return; }
    let c;
    try { c = await content(); } catch { location.reload(); return; }
    for (const cb of listeners) {
      try { await cb(c); } catch (e) { console.error(e); }
    }
  });
  window.meninx = Object.freeze({
    canvas: Object.freeze({ info: () => info, content, onUpdate, send }),
    call,
    host,
    exec: (opts) => host('exec', opts),
    fs: Object.freeze({
      read: (path, opts) => host('fs.read', { ...opts, path }),
      readText: async (path) => (await host('fs.read', { path })).text,
      write: (path, text, opts) => host('fs.write', { ...opts, path, text }),
      list: (path) => host('fs.list', { path }),
      stat: (path) => host('fs.stat', { path }),
      delete: (path, opts) => host('fs.delete', { ...opts, path }),
      mkdir: (path) => host('fs.mkdir', { path }),
    }),
    term: Object.freeze({
      open: (opts) => host('term.open', opts),
      list: (opts) => host('term.list', opts),
      read: (id, lines) => host('term.read', { id, lines }),
      write: (id, text, keys) => host('term.write', { id, text, keys }),
      stop: (id) => host('term.stop', { id }),
      rerun: (id) => host('term.rerun', { id }),
      remove: (id) => host('term.remove', { id }),
    }),
    sessions: Object.freeze({
      list: async () => (await host('sessions.list')).sessions,
      get: (id) => host('sessions.get', { id }),
    }),
  });
})();
"#;

impl CanvasTab {
    /// A page served by Meninx (not a web address): the header shows its title, not an address.
    pub fn is_page(&self) -> bool {
        self.kind != "url"
    }
}

#[derive(Debug, Clone)]
pub enum CanvasMsg {
    /// A request of a canvas page (CEF).
    Request(SchemeRequest, Responder),
    Reload(u32),
    /// The header's events switch of a tab (browser id, on), and the server's answer.
    SetEvents(u32, bool),
    EventsSet(u32, bool, Result<(), meninx_client::ProtoError>),
}

/// The URL of a canvas's page.
pub fn canvas_url(session: &str, id: &str) -> String {
    format!("{SCHEME}://{id}.{session}/")
}

/// Console lines of canvas pages, kept for the app script (`script_canvas.rs`).
static CONSOLE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A canvas page logged a line (script mode only).
pub(crate) fn console(id: &str, line: &str) {
    if crate::script::enabled() {
        crate::script::log(&format!("canvas {id} console: {line}"));
        CONSOLE.lock().unwrap().push(line.to_owned());
    }
}

pub(crate) fn console_lines() -> Vec<String> {
    CONSOLE.lock().unwrap().clone()
}

pub(crate) fn clear_console() {
    CONSOLE.lock().unwrap().clear();
}

// ---------------------------------------------------------------- scheme requests -> iced

type Item = (SchemeRequest, Responder);
static SUBSCRIBERS: Mutex<Vec<iced::futures::channel::mpsc::UnboundedSender<Item>>> = Mutex::new(Vec::new());

/// Route `meninx-canvas://` requests to the app (once, at boot).
pub fn install() {
    meninx_web::set_scheme_handler(
        SCHEME,
        Arc::new(|req, resp: Responder| {
            let mut subs = SUBSCRIBERS.lock().unwrap();
            subs.retain(|tx| !tx.is_closed());
            match subs.first() {
                Some(tx) => {
                    let _ = tx.unbounded_send((req, resp));
                }
                None => resp.respond(SchemeResponse::text(503, "Meninx is starting")),
            }
        }),
    );
}

/// Canvas page requests as messages.
pub fn subscription() -> Subscription<Message> {
    use iced::futures::stream::{self, StreamExt as _};
    Subscription::run(|| {
        stream::once(async {
            let (tx, rx) = iced::futures::channel::mpsc::unbounded();
            SUBSCRIBERS.lock().unwrap().push(tx);
            rx
        })
        .flatten()
    })
    .map(|(req, resp)| Message::Canvas(CanvasMsg::Request(req, resp)))
}

/// `meninx-canvas://<id>.<session>/<path>?q#f` -> (id, session, decoded path with `/`).
fn parse_url(url: &str) -> Option<(String, String, String)> {
    let rest = url.strip_prefix(SCHEME)?.strip_prefix("://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let (id, session) = host.split_once('.')?;
    if id.is_empty() || session.is_empty() {
        return None;
    }
    Some((id.to_owned(), session.to_owned(), percent_decode(path)?))
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

impl ServerApp {
    /// The tab showing a session's canvas.
    pub(crate) fn canvas_tab_id(&self, session: &str, id: &str) -> Option<u32> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find(|b| b.canvas.as_ref().is_some_and(|p| p.session == session && p.id == id))
            .map(|b| b.id)
    }

    /// The canvas tab showing web view `view`.
    fn canvas_tab_of(&self, view: meninx_web::ViewId) -> Option<&CanvasTab> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find(|b| b.view.as_ref().is_some_and(|v| v.id() == view))
            .and_then(|b| b.canvas.as_ref())
    }

    fn reply_canvas(&self, request: u64, result: Result<String, String>) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(
            async move {
                let _ = c.agent_reply(request, result).await;
            },
            |_| (),
        )
        .discard()
    }

    /// The agent's `meninx_canvas` `show` / `close` (the server checked and stored it).
    pub(crate) fn agent_canvas(&mut self, pc: &mut Pc, request: u64, session: String, args: &serde_json::Value) -> Task<Message> {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        crate::script::log(&format!("agent {session}: canvas {args}"));
        if self.live(&session).is_none() {
            return self.reply_canvas(request, Err("this session is not open in the Meninx window".into()));
        }
        let id = s("canvas");
        match s("action").as_str() {
            "show" => {
                let tab = CanvasTab {
                    session: session.clone(),
                    id,
                    title: s("title"),
                    kind: s("kind"),
                    events: !matches!(s("events").as_str(), "" | "off"),
                    renderer: Some(s("renderer")).filter(|r| !r.is_empty()),
                    paused: false,
                };
                let (show, how) = self.show_canvas(pc, tab, s("url"));
                Task::batch([show, self.reply_canvas(request, Ok(how.to_owned()))])
            }
            "close" => {
                let r = match self.canvas_tab_id(&session, &id) {
                    Some(tab) => {
                        self.close_browser(pc, tab);
                        "closed"
                    }
                    None => "it was not open",
                };
                Task::batch([self.sync_detail(pc), self.reply_canvas(request, Ok(r.to_owned()))])
            }
            _ => self.reply_canvas(request, Err(format!("{}: unknown action", meninx_client::AGENT_TOOL_CANVAS))),
        }
    }

    /// Open a canvas's tab, or reload it when open; shows it in the session's pane.
    fn show_canvas(&mut self, pc: &mut Pc, tab: CanvasTab, url: String) -> (Task<Message>, &'static str) {
        let owner = self.workspace_owner(&tab.session);
        let how = if let Some(id) = self.canvas_tab_id(&tab.session, &tab.id) {
            let mut how = "reloaded";
            if let Some(b) = self.browser_mut(id) {
                // The same renderer again: its page gets the new content without a reload
                // (`meninx.canvas.onUpdate`; pages that do not listen reload themselves).
                let update = b
                    .canvas
                    .as_ref()
                    .is_some_and(|old| old.renderer.is_some() && old.renderer == tab.renderer);
                b.canvas = Some(tab);
                b.url_input = url.clone();
                b.error = None;
                if let Some(v) = &b.view {
                    if update {
                        v.execute_js(UPDATE_JS);
                        how = "updated";
                    } else {
                        v.navigate(&url);
                    }
                }
            }
            self.new_menu = false;
            if pc.prefs.tab_place.reveal_hidden {
                pc.prefs.detail_collapsed = false;
            }
            if pc.prefs.page != crate::ui_state::Page::Work {
                pc.prefs.page = crate::ui_state::Page::Work;
            }
            let show = self.show_opened(pc, &Opener::Agent, &owner, ItemKey::Browser(id));
            return (Task::batch([show, self.sync_detail(pc)]), how);
        } else {
            "opened"
        };
        self.next_browser += 1;
        let id = self.next_browser;
        let mut b = Browser::new(id, url);
        b.canvas = Some(tab);
        let Some(l) = self.live_mut(&owner) else {
            return (Task::none(), "this session is not open in the Meninx window");
        };
        l.browsers.push(b);
        pc.prefs.page = crate::ui_state::Page::Work;
        self.new_menu = false;
        self.rail_open = false;
        let e = (owner.clone(), ItemKey::Browser(id));
        self.place_opened(pc, &Opener::Agent, e, crate::ui_state::PlaceKind::Canvas, None);
        let show = self.show_opened(pc, &Opener::Agent, &owner, ItemKey::Browser(id));
        (Task::batch([show, self.sync_detail(pc)]), how)
    }

    pub(crate) fn on_canvas(&mut self, m: CanvasMsg) -> Task<Message> {
        match m {
            CanvasMsg::Request(req, resp) => self.serve_canvas(req, resp),
            CanvasMsg::Reload(id) => {
                if let Some(b) = self.browser_mut(id)
                    && let (Some(v), Some(p)) = (&b.view, &b.canvas)
                {
                    v.navigate(&canvas_url(&p.session, &p.id));
                }
                Task::none()
            }
            CanvasMsg::SetEvents(id, on) => {
                let (Some(c), Some(p)) = (self.online(), self.browser_mut(id).and_then(|b| b.canvas.clone())) else {
                    return Task::none();
                };
                Task::perform(
                    async move { c.canvas_set_events(&p.session, &p.id, on).await },
                    move |r| Message::Canvas(CanvasMsg::EventsSet(id, on, r)),
                )
            }
            CanvasMsg::EventsSet(id, on, r) => {
                crate::script::log(&format!("canvas events of tab {id}: on {on}, {r:?}"));
                match r {
                    Ok(()) => {
                        if let Some(p) = self.browser_mut(id).and_then(|b| b.canvas.as_mut()) {
                            p.paused = !on;
                        }
                    }
                    Err(e) => {
                        let sid = self.browser_mut(id).and_then(|b| b.canvas.as_ref()).map(|p| p.session.clone());
                        if let Some(d) = sid.and_then(|s| self.detail_mut(&s)) {
                            d.toast(crate::notices::Tone::Error, crate::i18n::proto_error(&e));
                        }
                    }
                }
                Task::none()
            }
        }
    }

    /// Answer a canvas page's request: only for the tab showing that canvas.
    fn serve_canvas(&mut self, req: SchemeRequest, resp: Responder) -> Task<Message> {
        let Some((id, session, path)) = parse_url(&req.url) else {
            resp.respond(SchemeResponse::text(400, "bad canvas URL"));
            return Task::none();
        };
        let tab = req.view.and_then(|v| self.canvas_tab_of(v));
        let Some(tab) = tab.filter(|t| t.id == id && t.session == session && t.is_page()) else {
            resp.respond(SchemeResponse::text(403, "not a canvas tab of Meninx"));
            return Task::none();
        };
        let api = tab.has_api();
        if api && let Some(endpoint) = path.strip_prefix(API) {
            return self.serve_canvas_api(req, resp, endpoint, session, id);
        }
        if req.method != "GET" && req.method != "HEAD" {
            resp.respond(SchemeResponse::text(405, "canvases are read only"));
            return Task::none();
        }
        let Some(c) = self.online() else {
            resp.respond(SchemeResponse::text(503, "Meninx is not connected to its server"));
            return Task::none();
        };
        Task::perform(
            async move {
                resp.respond(match c.canvas_page(&session, &id, &path).await {
                    Ok((mime, data, csp)) => {
                        // A page that sends events or draws content gets `window.meninx.canvas` first.
                        let r = if api && mime.starts_with("text/html") {
                            let html = String::from_utf8_lossy(&data);
                            SchemeResponse::new(200, mime, crate::widgets_ui::inject_script(&html, "/__meninx/canvas.js").into_bytes())
                        } else {
                            SchemeResponse::new(200, mime, data)
                        };
                        // A renderer that calls tools runs only its own scripts.
                        match csp {
                            Some(csp) => r.with_header("Content-Security-Policy", csp),
                            None => r,
                        }
                    }
                    Err(e) => SchemeResponse::text(404, e.get("detail").unwrap_or(&e.to_string()).to_owned()),
                });
            },
            |_| (),
        )
        .discard()
    }

    /// `/__meninx/<endpoint>` of a canvas page that sends events: the script, and events
    /// POSTed by the page itself (not by pages it embeds).
    fn serve_canvas_api(&mut self, req: SchemeRequest, resp: Responder, endpoint: &str, session: String, id: String) -> Task<Message> {
        use crate::widgets_ui::{api_error, json};
        if endpoint == "canvas.js" {
            resp.respond(SchemeResponse::new(200, "text/javascript; charset=utf-8", CANVAS_JS));
            return Task::none();
        }
        // GET `content`, POST `event`: from the canvas's own page only (not pages it embeds).
        // The frame's origin: its URL, or the `Origin` header while CEF has not filled in the
        // URL of a reloaded page's new frame yet (`SchemeRequest::requester_origin`).
        let method = match endpoint {
            "content" => "GET",
            "event" | "call" => "POST",
            _ => {
                resp.respond(SchemeResponse::text(404, "unknown Meninx endpoint"));
                return Task::none();
            }
        };
        let from = req.requester_origin();
        if req.method != method || from.is_empty() || from != meninx_web::origin_of(&req.url) {
            crate::script::log(&format!(
                "canvas API refused: {} from frame {:?} / origin {:?} ({})",
                req.method, req.frame_url, req.origin, req.url
            ));
            resp.respond(SchemeResponse::text(403, format!("Meninx API: {method} from the canvas's page only")));
            return Task::none();
        }
        let Some(c) = self.online() else {
            resp.respond(SchemeResponse::text(503, "Meninx is not connected to its server"));
            return Task::none();
        };
        if endpoint == "content" {
            return Task::perform(
                async move {
                    resp.respond(match c.canvas_content(&session, &id).await {
                        Ok((mime, data)) => SchemeResponse::new(200, mime, data),
                        Err(e) => SchemeResponse::text(404, e.get("detail").unwrap_or(&e.to_string()).to_owned()),
                    });
                },
                |_| (),
            )
            .discard();
        }
        let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
        if endpoint == "call" {
            // A tool or host method of a renderer that lists it (waits while the user is asked).
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("").to_owned();
            let args = body.get("args").cloned().unwrap_or(serde_json::json!({})).to_string();
            crate::script::log(&format!("canvas {id}: call {name}"));
            return Task::perform(
                async move {
                    resp.respond(match c.canvas_call(&session, &id, &name, &args).await {
                        Ok(r) if !r.is_error => json(serde_json::json!({ "ok": true, "text": r.text })),
                        Ok(r) => api_error(r.text),
                        Err(e) => api_error(crate::i18n::proto_error(&e)),
                    });
                },
                |_| (),
            )
            .discard();
        }
        let kind = body.get("type").and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let data = body.get("data").cloned().unwrap_or(serde_json::Value::Null).to_string();
        crate::script::log(&format!("canvas {id}: event {kind}"));
        Task::perform(
            async move {
                resp.respond(match c.canvas_event(&session, &id, &kind, &data).await {
                    Ok(r) if !r.is_error => {
                        let mut v: serde_json::Value = serde_json::from_str(&r.text).unwrap_or_default();
                        v["ok"] = serde_json::Value::Bool(true);
                        json(v)
                    }
                    Ok(r) => api_error(r.text),
                    Err(e) => api_error(crate::i18n::proto_error(&e)),
                });
            },
            |_| (),
        )
        .discard()
    }

    /// The pane's header for a canvas page: its title, reload, developer tools.
    /// The header's switch of a page that sends events to the agent: on (accent) or off.
    fn canvas_events_switch(&self, id: u32, p: &CanvasTab) -> El<'static> {
        let on = !p.paused;
        let (icon, color) = if on {
            (crate::icons::Icon::Broadcast, style::ACCENT_TEXT)
        } else {
            (crate::icons::Icon::BroadcastOff, style::DIM)
        };
        svg_button(
            icon,
            color,
            self.online().is_some().then_some(Message::Canvas(CanvasMsg::SetEvents(id, !on))),
            if on { tr::canvas_events_on_tip() } else { tr::canvas_events_off_tip() },
        )
    }

    pub(crate) fn canvas_identity<'a>(&'a self, b: &'a Browser, p: &'a CanvasTab) -> El<'a> {
        row![
            tip(crate::icons::icon(crate::icons::Icon::Eye, 14.0, style::DIM), tr::canvas_tip()),
            text(p.title.clone())
                .size(13)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
                .width(Fill),
            p.events.then(|| self.canvas_events_switch(b.id, p)),
            svg_button(crate::icons::Icon::Refresh, style::DIM, Some(Message::Canvas(CanvasMsg::Reload(b.id))), tr::web_reload()),
            self.devtools_buttons(b),
        ]
        .spacing(6)
        .padding([0, 4])
        .align_y(Alignment::Center)
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(canvas_url("s1", "chart"), "meninx-canvas://chart.s1/");
        assert_eq!(
            parse_url("meninx-canvas://chart.s1/img/a%20b.png?x=1#y"),
            Some(("chart".into(), "s1".into(), "/img/a b.png".into()))
        );
        assert_eq!(parse_url("meninx-canvas://chart.s1"), Some(("chart".into(), "s1".into(), "/".into())));
        assert_eq!(parse_url("meninx-widget://chart.s1/"), None);
        assert_eq!(parse_url("meninx-canvas://chart/"), None);
        assert_eq!(parse_url("meninx-canvas://chart.s1/%zz"), None);
        let page = CanvasTab {
            session: "s1".into(),
            id: "chart".into(),
            title: "Chart".into(),
            kind: "html".into(),
            events: false,
            renderer: None,
            paused: false,
        };
        assert!(page.is_page());
        assert!(!CanvasTab { kind: "url".into(), ..page }.is_page());
    }
}
