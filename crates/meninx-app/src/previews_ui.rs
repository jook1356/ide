//! Previews in the app (`docs/previews.md`): an agent's `meninx_preview` opens or reloads a
//! browser tab of the session's detail area marked as a preview (`Browser.preview`). HTML /
//! Markdown / file previews come from `meninx-preview://<id>.<session>/...`, a scheme the app
//! answers through the server (`preview.file`) for the preview's own tab only; unlike widget
//! pages they get no Meninx API, except `meninx.preview.send` for HTML pages the agent showed
//! with `events` (`docs/preview-renderers.md`): what the user does there reaches the agent.
//! URL previews are ordinary web pages in such a tab (same id = the same tab). No approval: a
//! preview only shows something in the user's own window.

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

/// The URL scheme of preview pages.
pub const SCHEME: &str = crate::url_schemes::PREVIEW;

/// What a preview tab shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTab {
    /// The session whose agent showed it.
    pub session: String,
    pub id: String,
    pub title: String,
    /// `html`, `markdown`, `file` or `url`.
    pub kind: String,
    /// The page may send events to the agent (`meninx.preview.send`).
    pub events: bool,
    /// The user turned its events off in the header (`preview.set_events`).
    pub paused: bool,
    /// A renderer of the session's profile draws the agent's content (`meninx.preview.content`).
    pub renderer: Option<String>,
}

impl PreviewTab {
    /// The page gets `window.meninx.preview`.
    fn has_api(&self) -> bool {
        self.events || self.renderer.is_some()
    }
}

/// Tells a renderer page that its content changed (handled by `preview.js`).
const UPDATE_JS: &str = "window.dispatchEvent(new Event('meninx:update'));";

/// Where a preview page's Meninx API is (only pages that send events have one).
const API: &str = "/__meninx/";

/// `window.meninx.preview` (served as `/__meninx/preview.js`).
const PREVIEW_JS: &str = r#"(() => {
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
  // The agent showed the same renderer preview again: new content without a reload, for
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
    preview: Object.freeze({ info: () => info, content, onUpdate, send }),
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

impl PreviewTab {
    /// A page served by Meninx (not a web address): the header shows its title, not an address.
    pub fn is_page(&self) -> bool {
        self.kind != "url"
    }
}

#[derive(Debug, Clone)]
pub enum PreviewMsg {
    /// A request of a preview page (CEF).
    Request(SchemeRequest, Responder),
    Reload(u32),
    /// The header's events switch of a tab (browser id, on), and the server's answer.
    SetEvents(u32, bool),
    EventsSet(u32, bool, Result<(), meninx_client::ProtoError>),
}

/// The URL of a preview's page.
pub fn preview_url(session: &str, id: &str) -> String {
    format!("{SCHEME}://{id}.{session}/")
}

/// Console lines of preview pages, kept for the app script (`script_previews.rs`).
static CONSOLE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A preview page logged a line (script mode only).
pub(crate) fn console(id: &str, line: &str) {
    if crate::script::enabled() {
        crate::script::log(&format!("preview {id} console: {line}"));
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

/// Route `meninx-preview://` requests to the app (once, at boot).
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

/// Preview page requests as messages.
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
    .map(|(req, resp)| Message::Preview(PreviewMsg::Request(req, resp)))
}

/// `meninx-preview://<id>.<session>/<path>?q#f` -> (id, session, decoded path with `/`).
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
    /// The tab showing a session's preview.
    pub(crate) fn preview_tab_id(&self, session: &str, id: &str) -> Option<u32> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find(|b| b.preview.as_ref().is_some_and(|p| p.session == session && p.id == id))
            .map(|b| b.id)
    }

    /// The preview tab showing web view `view`.
    fn preview_tab_of(&self, view: meninx_web::ViewId) -> Option<&PreviewTab> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find(|b| b.view.as_ref().is_some_and(|v| v.id() == view))
            .and_then(|b| b.preview.as_ref())
    }

    fn reply_preview(&self, request: u64, result: Result<String, String>) -> Task<Message> {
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

    /// The agent's `meninx_preview` `show` / `close` (the server checked and stored it).
    pub(crate) fn agent_preview(&mut self, pc: &mut Pc, request: u64, session: String, args: &serde_json::Value) -> Task<Message> {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        crate::script::log(&format!("agent {session}: preview {args}"));
        if self.live(&session).is_none() {
            return self.reply_preview(request, Err("this session is not open in the Meninx window".into()));
        }
        let id = s("preview");
        match s("action").as_str() {
            "show" => {
                let tab = PreviewTab {
                    session: session.clone(),
                    id,
                    title: s("title"),
                    kind: s("kind"),
                    events: !matches!(s("events").as_str(), "" | "off"),
                    renderer: Some(s("renderer")).filter(|r| !r.is_empty()),
                    paused: false,
                };
                let (show, how) = self.show_preview(pc, tab, s("url"));
                Task::batch([show, self.reply_preview(request, Ok(how.to_owned()))])
            }
            "close" => {
                let r = match self.preview_tab_id(&session, &id) {
                    Some(tab) => {
                        self.close_browser(pc, tab);
                        "closed"
                    }
                    None => "it was not open",
                };
                Task::batch([self.sync_detail(pc), self.reply_preview(request, Ok(r.to_owned()))])
            }
            _ => self.reply_preview(request, Err(format!("{}: unknown action", meninx_client::AGENT_TOOL_PREVIEW))),
        }
    }

    /// Open a preview's tab, or reload it when open; shows it in the session's pane.
    fn show_preview(&mut self, pc: &mut Pc, tab: PreviewTab, url: String) -> (Task<Message>, &'static str) {
        let owner = self.workspace_owner(&tab.session);
        let how = if let Some(id) = self.preview_tab_id(&tab.session, &tab.id) {
            let mut how = "reloaded";
            if let Some(b) = self.browser_mut(id) {
                // The same renderer again: its page gets the new content without a reload
                // (`meninx.preview.onUpdate`; pages that do not listen reload themselves).
                let update = b
                    .preview
                    .as_ref()
                    .is_some_and(|old| old.renderer.is_some() && old.renderer == tab.renderer);
                b.preview = Some(tab);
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
        b.preview = Some(tab);
        let Some(l) = self.live_mut(&owner) else {
            return (Task::none(), "this session is not open in the Meninx window");
        };
        l.browsers.push(b);
        pc.prefs.page = crate::ui_state::Page::Work;
        self.new_menu = false;
        self.rail_open = false;
        let e = (owner.clone(), ItemKey::Browser(id));
        self.place_opened(pc, &Opener::Agent, e, crate::ui_state::PlaceKind::Preview, None);
        let show = self.show_opened(pc, &Opener::Agent, &owner, ItemKey::Browser(id));
        (Task::batch([show, self.sync_detail(pc)]), how)
    }

    pub(crate) fn on_preview(&mut self, m: PreviewMsg) -> Task<Message> {
        match m {
            PreviewMsg::Request(req, resp) => self.serve_preview(req, resp),
            PreviewMsg::Reload(id) => {
                if let Some(b) = self.browser_mut(id)
                    && let (Some(v), Some(p)) = (&b.view, &b.preview)
                {
                    v.navigate(&preview_url(&p.session, &p.id));
                }
                Task::none()
            }
            PreviewMsg::SetEvents(id, on) => {
                let (Some(c), Some(p)) = (self.online(), self.browser_mut(id).and_then(|b| b.preview.clone())) else {
                    return Task::none();
                };
                Task::perform(
                    async move { c.preview_set_events(&p.session, &p.id, on).await },
                    move |r| Message::Preview(PreviewMsg::EventsSet(id, on, r)),
                )
            }
            PreviewMsg::EventsSet(id, on, r) => {
                crate::script::log(&format!("preview events of tab {id}: on {on}, {r:?}"));
                match r {
                    Ok(()) => {
                        if let Some(p) = self.browser_mut(id).and_then(|b| b.preview.as_mut()) {
                            p.paused = !on;
                        }
                    }
                    Err(e) => {
                        let sid = self.browser_mut(id).and_then(|b| b.preview.as_ref()).map(|p| p.session.clone());
                        if let Some(d) = sid.and_then(|s| self.detail_mut(&s)) {
                            d.toast(crate::notices::Tone::Error, crate::i18n::proto_error(&e));
                        }
                    }
                }
                Task::none()
            }
        }
    }

    /// Answer a preview page's request: only for the tab showing that preview.
    fn serve_preview(&mut self, req: SchemeRequest, resp: Responder) -> Task<Message> {
        let Some((id, session, path)) = parse_url(&req.url) else {
            resp.respond(SchemeResponse::text(400, "bad preview URL"));
            return Task::none();
        };
        let tab = req.view.and_then(|v| self.preview_tab_of(v));
        let Some(tab) = tab.filter(|t| t.id == id && t.session == session && t.is_page()) else {
            resp.respond(SchemeResponse::text(403, "not a preview tab of Meninx"));
            return Task::none();
        };
        let api = tab.has_api();
        if api && let Some(endpoint) = path.strip_prefix(API) {
            return self.serve_preview_api(req, resp, endpoint, session, id);
        }
        if req.method != "GET" && req.method != "HEAD" {
            resp.respond(SchemeResponse::text(405, "previews are read only"));
            return Task::none();
        }
        let Some(c) = self.online() else {
            resp.respond(SchemeResponse::text(503, "Meninx is not connected to its server"));
            return Task::none();
        };
        Task::perform(
            async move {
                resp.respond(match c.preview_page(&session, &id, &path).await {
                    Ok((mime, data, csp)) => {
                        // A page that sends events or draws content gets `window.meninx.preview` first.
                        let r = if api && mime.starts_with("text/html") {
                            let html = String::from_utf8_lossy(&data);
                            SchemeResponse::new(200, mime, crate::widgets_ui::inject_script(&html, "/__meninx/preview.js").into_bytes())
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

    /// `/__meninx/<endpoint>` of a preview page that sends events: the script, and events
    /// POSTed by the page itself (not by pages it embeds).
    fn serve_preview_api(&mut self, req: SchemeRequest, resp: Responder, endpoint: &str, session: String, id: String) -> Task<Message> {
        use crate::widgets_ui::{api_error, json};
        if endpoint == "preview.js" {
            resp.respond(SchemeResponse::new(200, "text/javascript; charset=utf-8", PREVIEW_JS));
            return Task::none();
        }
        // GET `content`, POST `event`: from the preview's own page only (not pages it embeds).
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
                "preview API refused: {} from frame {:?} / origin {:?} ({})",
                req.method, req.frame_url, req.origin, req.url
            ));
            resp.respond(SchemeResponse::text(403, format!("Meninx API: {method} from the preview's page only")));
            return Task::none();
        }
        let Some(c) = self.online() else {
            resp.respond(SchemeResponse::text(503, "Meninx is not connected to its server"));
            return Task::none();
        };
        if endpoint == "content" {
            return Task::perform(
                async move {
                    resp.respond(match c.preview_content(&session, &id).await {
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
            crate::script::log(&format!("preview {id}: call {name}"));
            return Task::perform(
                async move {
                    resp.respond(match c.preview_call(&session, &id, &name, &args).await {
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
        crate::script::log(&format!("preview {id}: event {kind}"));
        Task::perform(
            async move {
                resp.respond(match c.preview_event(&session, &id, &kind, &data).await {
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

    /// The pane's header for a preview page: its title, reload, developer tools.
    /// The header's switch of a page that sends events to the agent: on (accent) or off.
    fn preview_events_switch(&self, id: u32, p: &PreviewTab) -> El<'static> {
        let on = !p.paused;
        let (icon, color) = if on {
            (crate::icons::Icon::Broadcast, style::ACCENT_TEXT)
        } else {
            (crate::icons::Icon::BroadcastOff, style::DIM)
        };
        svg_button(
            icon,
            color,
            self.online().is_some().then_some(Message::Preview(PreviewMsg::SetEvents(id, !on))),
            if on { tr::preview_events_on_tip() } else { tr::preview_events_off_tip() },
        )
    }

    pub(crate) fn preview_identity<'a>(&'a self, b: &'a Browser, p: &'a PreviewTab) -> El<'a> {
        row![
            tip(crate::icons::icon(crate::icons::Icon::Eye, 14.0, style::DIM), tr::preview_tip()),
            text(p.title.clone())
                .size(13)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
                .width(Fill),
            p.events.then(|| self.preview_events_switch(b.id, p)),
            svg_button(crate::icons::Icon::Refresh, style::DIM, Some(Message::Preview(PreviewMsg::Reload(b.id))), tr::web_reload()),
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
        assert_eq!(preview_url("s1", "chart"), "meninx-preview://chart.s1/");
        assert_eq!(
            parse_url("meninx-preview://chart.s1/img/a%20b.png?x=1#y"),
            Some(("chart".into(), "s1".into(), "/img/a b.png".into()))
        );
        assert_eq!(parse_url("meninx-preview://chart.s1"), Some(("chart".into(), "s1".into(), "/".into())));
        assert_eq!(parse_url("meninx-widget://chart.s1/"), None);
        assert_eq!(parse_url("meninx-preview://chart/"), None);
        assert_eq!(parse_url("meninx-preview://chart.s1/%zz"), None);
        let page = PreviewTab {
            session: "s1".into(),
            id: "chart".into(),
            title: "Chart".into(),
            kind: "html".into(),
            events: false,
            renderer: None,
            paused: false,
        };
        assert!(page.is_page());
        assert!(!PreviewTab { kind: "url".into(), ..page }.is_page());
    }
}
