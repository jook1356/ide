//! Widgets in the app (`docs/widgets.md`, Hermes Desk's mods): a registered widget is a
//! browser tab of the detail area whose page comes from `meninx-widget://<widget>.<session>/...`
//! (`session`: the session showing it; a `global` widget is one 공용 tab). The app answers that
//! scheme (CEF asks through `meninx_web::set_scheme_handler`): files through the server
//! (`widget.file`), the page's `window.meninx` API (`/__meninx/meninx.js`, injected into every HTML
//! page) through `widget.call` / `widget.data`. Only the tab the app opened for a widget gets
//! its files and API; API calls must come from the widget's own origin. An agent's request to
//! register a widget is asked here (the 위젯 등록 dialog, then `widget.register`); open tabs are
//! remembered by the server (`widget.set_open`) and restored at start. The 위젯 page is in
//! `widgets_page.rs`.

use crate::pc::Pc;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Fill, Subscription, Task, Widget as _};
use meninx_client::{AGENT_TOOL_WIDGET, ProtoError, WidgetDataOp, WidgetInfo};
use meninx_web::{Responder, SchemeRequest, SchemeResponse};

use crate::tab_place::Opener;
use crate::app::{ServerApp, Message, Modal};
use crate::browser::Browser;
use crate::detail::ItemKey;
use crate::i18n::tr;
use crate::style;
use crate::view::{svg_button, tip};

type El<'a> = Element<'a, Message>;

/// The URL scheme of widget pages.
pub const SCHEME: &str = crate::url_schemes::WIDGET;
/// Path prefix of Meninx's own endpoints on a widget's origin.
const API: &str = "/__meninx/";

/// What a widget tab shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetTab {
    /// The session showing it (the one it was opened from, for a 공용 tab).
    pub session: String,
    pub id: String,
    pub name: String,
}

/// The registered widgets and the app's widget UI state.
#[derive(Default)]
pub struct WidgetsState {
    /// As last listed (`widget.list`).
    pub list: Vec<WidgetInfo>,
    /// Open tabs (widget, session) already restored or opened in this run: a listing that
    /// still has a tab the user just closed does not bring it back.
    seen: HashSet<(String, String)>,
    /// The 위젯 page: the picked widget, its delete armed, the last error.
    pub selected: Option<String>,
    pub delete_armed: bool,
    pub error: Option<String>,
}

impl WidgetsState {
    pub fn get(&self, id: &str) -> Option<&WidgetInfo> {
        self.list.iter().find(|w| w.id == id)
    }
}

/// A `global` widget: one 공용 tab, its data shared by every session.
pub fn is_global(w: &WidgetInfo) -> bool {
    w.scope == "global"
}

/// An agent asks to register a widget (the 위젯 등록 dialog).
pub struct RegisterForm {
    /// The agent request to answer.
    pub request: u64,
    pub session: String,
    pub widget: String,
    pub name: String,
    pub description: String,
    pub tools: Vec<String>,
    pub scope: String,
    /// Why it asks: `new`, `other` (another session registered it), `tools` (they changed).
    pub ask: String,
    /// The registering session's title (`other`).
    pub by: String,
    pub busy: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum WidgetMsg {
    /// The registered widgets.
    Listed(Result<Vec<WidgetInfo>, ProtoError>),
    /// Open (or reload) a widget in a session (menus, page).
    Open { session: String, widget: String },
    /// Close its tab in a session.
    Close { session: String, widget: String },
    /// The list arrived for opening; `request`: the agent request to answer.
    Fetched {
        session: String,
        widget: String,
        request: Option<u64>,
        result: Result<Vec<WidgetInfo>, ProtoError>,
    },
    /// The registration dialog's 허용.
    Allow,
    Registered(Result<(), ProtoError>),
    /// A request of a widget page (CEF).
    Request(SchemeRequest, Responder),
    Reload(u32),
    /// The 위젯 page: pick a widget, arm / disarm its delete, delete it.
    Select(String),
    DeleteArm(bool),
    Delete(String),
    /// The 위젯 page: block / unblock a tool or feature of a widget.
    SetBlocked { widget: String, name: String, blocked: bool },
    /// A delete or block change answered.
    Changed(Result<(), ProtoError>),
}

/// Console lines of widget pages, kept for the app script (`script_widgets.rs`).
static CONSOLE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A widget page logged a line (script mode: the log and [`console_lines`]).
pub(crate) fn console(widget: &str, line: &str) {
    if crate::script::enabled() {
        crate::script::log(&format!("widget {widget} console: {line}"));
        CONSOLE.lock().unwrap().push(line.to_owned());
    }
}

pub(crate) fn console_lines() -> Vec<String> {
    CONSOLE.lock().unwrap().clone()
}

pub(crate) fn clear_console() {
    CONSOLE.lock().unwrap().clear();
}

/// The URL of a widget's page.
pub fn widget_url(session: &str, widget: &str) -> String {
    format!("{SCHEME}://{widget}.{session}/")
}

// ---------------------------------------------------------------- scheme requests -> iced

type Item = (SchemeRequest, Responder);
static SUBSCRIBERS: Mutex<Vec<iced::futures::channel::mpsc::UnboundedSender<Item>>> =
    Mutex::new(Vec::new());

/// Route `meninx-widget://` requests to the app (once, at boot).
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

/// Widget page requests as messages.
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
    .map(|(req, resp)| Message::Widget(WidgetMsg::Request(req, resp)))
}

/// `meninx-widget://<widget>.<session>/<path>?q#f` -> (widget, session, decoded path with `/`).
fn parse_url(url: &str) -> Option<(String, String, String)> {
    let rest = url.strip_prefix(SCHEME)?.strip_prefix("://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let (widget, session) = host.split_once('.')?;
    if widget.is_empty() || session.is_empty() {
        return None;
    }
    Some((widget.to_owned(), session.to_owned(), percent_decode(path)?))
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

// The origin (`scheme://host`) of a URL.
use meninx_web::origin_of as origin;

/// The script tag of `window.meninx`, put at the start of the page's `<head>` (or of the page)
/// so it runs before the page's own scripts.
fn inject_bridge(html: &str) -> String {
    inject_script(html, "/__meninx/meninx.js")
}

/// `<script src="{src}">` at the start of the page's `<head>` (or of the page), so it runs
/// before the page's own scripts (widget pages, preview pages that send events).
pub(crate) fn inject_script(html: &str, src: &str) -> String {
    let tag = format!("<script src=\"{src}\"></script>");
    let lower = html.to_ascii_lowercase();
    let after_tag = |name: &str| -> Option<usize> {
        let mut from = 0;
        while let Some(i) = lower[from..].find(name) {
            let at = from + i;
            let next = lower.as_bytes().get(at + name.len()).copied();
            if matches!(next, Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n')) {
                return lower[at..].find('>').map(|j| at + j + 1);
            }
            from = at + name.len();
        }
        None
    };
    let at = after_tag("<head")
        .or_else(|| after_tag("<html"))
        .or_else(|| after_tag("<!doctype"))
        .unwrap_or(0);
    let mut out = String::with_capacity(html.len() + tag.len());
    out.push_str(&html[..at]);
    out.push_str(&tag);
    out.push_str(&html[at..]);
    out
}

/// `window.meninx` (served as `/__meninx/meninx.js`).
const MENINX_JS: &str = r#"(() => {
  if (window.meninx) return;
  const dot = location.hostname.indexOf('.');
  const id = location.hostname.slice(0, dot), session = location.hostname.slice(dot + 1);
  async function post(path, body) {
    const r = await fetch('/__meninx/' + path, {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    let j;
    try { j = await r.json(); } catch { throw new Error('Meninx: HTTP ' + r.status); }
    if (!j.ok) throw new Error(j.error || ('Meninx: HTTP ' + r.status));
    return j;
  }
  const parse = (t) => { try { return JSON.parse(t); } catch { return t; } };
  const host = async (method, args) => parse((await post('host', { method, args: args ?? {} })).text);
  window.meninx = Object.freeze({
    widget: Object.freeze({ id, session }),
    async call(tool, args) { return parse((await post('call', { tool, args: args ?? {} })).text); },
    async context() { const r = await post('context', {}); return { selected: r.selected ?? null, session: r.session }; },
    async openBrowser(url, opts) { await post('browser', { url, session: opts?.session ?? '' }); },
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
    data: Object.freeze({
      async get(key) { const v = (await post('data', { op: 'get', key })).value; return v == null ? undefined : JSON.parse(v); },
      async set(key, value) { await post('data', { op: 'set', key, value: JSON.stringify(value === undefined ? null : value) }); },
      async delete(key) { await post('data', { op: 'delete', key }); },
      async keys() { return JSON.parse((await post('data', { op: 'keys' })).value); },
    }),
  });
})();
"#;

pub(crate) fn json(v: serde_json::Value) -> SchemeResponse {
    SchemeResponse::new(200, "application/json; charset=utf-8", v.to_string().into_bytes())
}

pub(crate) fn api_error(e: impl Into<String>) -> SchemeResponse {
    json(serde_json::json!({ "ok": false, "error": e.into() }))
}

impl ServerApp {
    /// Every browser tab (sessions' and 공용).
    fn all_browsers(&self) -> impl Iterator<Item = &Browser> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
    }

    /// The widget tab showing web view `view`.
    fn widget_tab_of(&self, view: meninx_web::ViewId) -> Option<&Browser> {
        self.all_browsers()
            .find(|b| b.widget.is_some() && b.view.as_ref().is_some_and(|v| v.id() == view))
    }

    /// The tab of a widget in a session: the 공용 one of a global widget.
    pub(crate) fn widget_tab_id(&self, session: &str, widget: &str) -> Option<u32> {
        if let Some(b) = self
            .global_browsers
            .iter()
            .find(|b| b.widget.as_ref().is_some_and(|w| w.id == widget))
        {
            return Some(b.id);
        }
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .find(|b| b.widget.as_ref().is_some_and(|w| w.session == session && w.id == widget))
            .map(|b| b.id)
    }

    /// Load the registered widgets.
    pub(crate) fn load_widgets(&self) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(async move { c.widget_list().await }, |r| Message::Widget(WidgetMsg::Listed(r)))
    }

    /// Fetch the list, then open `widget` (`request`: the agent request to answer).
    fn fetch_and_open(&self, session: String, widget: String, request: Option<u64>) -> Task<Message> {
        let Some(c) = self.online() else {
            return self.reply_agent(request, Err("Meninx is not connected to its server".into()));
        };
        Task::perform(async move { c.widget_list().await }, move |result| {
            Message::Widget(WidgetMsg::Fetched {
                session,
                widget,
                request,
                result,
            })
        })
    }

    /// Answer an agent request (none: nothing to do).
    fn reply_agent(&self, request: Option<u64>, result: Result<String, String>) -> Task<Message> {
        let (Some(request), Some(c)) = (request, self.online()) else {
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

    /// Tell the server a widget tab was opened / closed (remembered across restarts).
    fn persist_open(&self, session: &str, widget: &str, open: bool) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let (s, w) = (session.to_owned(), widget.to_owned());
        Task::perform(
            async move {
                let _ = c.widget_set_open(&s, &w, open).await;
            },
            |_| (),
        )
        .discard()
    }

    /// The user (or the agent) closed a widget tab.
    pub(crate) fn widget_closed(&self, w: &WidgetTab) -> Task<Message> {
        self.persist_open(&w.session, &w.id, false)
    }

    /// Show a widget in a session: reload its tab when open, else open a new one (a global
    /// widget's is 공용).
    fn show_widget(&mut self, pc: &mut Pc, session: &str, w: &WidgetInfo, opener: Opener) -> Task<Message> {
        self.widgets.seen.insert((w.id.clone(), session.to_owned()));
        let persist = self.persist_open(session, &w.id, true);
        if let Some(id) = self.widget_tab_id(session, &w.id) {
            if let Some(b) = self.browser_mut(id) {
                // A 공용 tab is shown from the session that opened it last: the one it was
                // opened from may be gone (its pages would answer `session-not-found`).
                let url = b
                    .widget
                    .as_mut()
                    .map(|t| {
                        t.name = w.name.clone();
                        t.session = session.to_owned();
                        widget_url(&t.session, &t.id)
                    })
                    .unwrap_or_default();
                if let Some(v) = &b.view {
                    v.navigate(&url);
                }
            }
            let owner = self.workspace_owner(session);
            self.new_menu = false;
            if opener == Opener::Person || pc.prefs.tab_place.reveal_hidden {
                pc.prefs.detail_collapsed = false;
            }
            if pc.prefs.page != crate::ui_state::Page::Work {
                pc.prefs.page = crate::ui_state::Page::Work;
            }
            let show = self.show_opened(pc, &opener, &owner, ItemKey::Browser(id));
            return Task::batch([show, self.sync_detail(pc), persist]);
        }
        let tab = WidgetTab {
            session: session.to_owned(),
            id: w.id.clone(),
            name: w.name.clone(),
        };
        pc.prefs.page = crate::ui_state::Page::Work;
        let open = self.open_browser_tab(pc, 
            Some(session.to_owned()),
            is_global(w),
            widget_url(session, &w.id),
            Some(tab),
            opener,
        );
        Task::batch([open, persist])
    }

    /// Close a widget's tab in a session (its 공용 tab for a global widget).
    fn close_widget(&mut self, pc: &mut Pc, session: &str, widget: &str) -> Option<Task<Message>> {
        let id = self.widget_tab_id(session, widget)?;
        let w = self.close_browser(pc, id)?;
        Some(self.widget_closed(&w))
    }

    /// A session went: 공용 widget tabs it was showing move to the selected (or first) session,
    /// so their pages keep working, and the server remembers them there.
    pub(crate) fn rehome_global_widgets(&mut self) -> Task<Message> {
        let Some(to) = self
            .selected
            .clone()
            .or_else(|| self.sessions.first().map(|l| l.info.id.clone()))
        else {
            return Task::none();
        };
        let stale: Vec<u32> = self
            .global_browsers
            .iter()
            .filter(|b| b.widget.as_ref().is_some_and(|w| self.live(&w.session).is_none()))
            .map(|b| b.id)
            .collect();
        let mut tasks = Vec::new();
        for id in stale {
            let Some(b) = self.browser_mut(id) else { continue };
            let Some(t) = b.widget.as_mut() else { continue };
            t.session = to.clone();
            let (url, widget) = (widget_url(&t.session, &t.id), t.id.clone());
            if let Some(v) = &b.view {
                v.navigate(&url);
            }
            self.widgets.seen.insert((widget.clone(), to.clone()));
            crate::script::log(&format!("widget {widget} moved to {to}"));
            tasks.push(self.persist_open(&to, &widget, true));
        }
        Task::batch(tasks)
    }

    /// Bring back the tabs open when Meninx last ran (once per tab and run), quietly, each in
    /// its widget's last window if that window is still the PC's (an asleep one wakes,
    /// `Frame::dormant`).
    fn restore_widget_tabs(&mut self, pc: &mut Pc) {
        if !self.loaded {
            return;
        }
        let mut todo = Vec::new();
        for w in &self.widgets.list {
            for s in &w.open {
                let key = (w.id.clone(), s.clone());
                if self.widgets.seen.contains(&key) {
                    continue;
                }
                // A 공용 tab opened from a session that went: shown from another one.
                let session = if self.live(s).is_some() {
                    s.clone()
                } else if is_global(w) {
                    match self.selected.clone().or_else(|| self.sessions.first().map(|l| l.info.id.clone())) {
                        Some(x) => x,
                        None => continue,
                    }
                } else {
                    continue;
                };
                todo.push((key, session, w.clone()));
            }
        }
        for (key, session, w) in todo {
            self.widgets.seen.insert(key);
            if self.widget_tab_id(&session, &w.id).is_some() {
                continue;
            }
            crate::script::log(&format!("widget {} restored in {session}", w.id));
            let tab = WidgetTab {
                session: session.clone(),
                id: w.id.clone(),
                name: w.name.clone(),
            };
            self.add_browser_tab_quietly(&session, is_global(&w), widget_url(&session, &w.id), Some(tab));
            let place = self.ui.widget_places.get(&w.id).copied();
            if let Some(n) = place.filter(|n| *n != 0 && self.frames.contains_key(n)) {
                let owner = if is_global(&w) { String::new() } else { self.workspace_owner(&session) };
                let e = (owner, ItemKey::Browser(self.next_browser));
                crate::script::log(&format!("widget {} back in window {n}", w.id));
                let win = self.dwins.entry(n).or_default();
                win.items.push(e.clone());
                if win.active.is_none() {
                    win.active = Some(e);
                }
                self.edit_frames(pc, |f| {
                    if let Some(f) = f.get_mut(&n) {
                        f.dormant = false;
                    }
                });
                self.persist_wins();
            }
        }
    }

    /// Tabs of widgets that are no longer registered close.
    fn drop_unregistered_tabs(&mut self, pc: &mut Pc) {
        let gone: Vec<u32> = self
            .all_browsers()
            .filter(|b| {
                b.widget
                    .as_ref()
                    .is_some_and(|w| self.widgets.get(&w.id).is_none())
            })
            .map(|b| b.id)
            .collect();
        for id in gone {
            self.close_browser(pc, id);
        }
    }

    /// The agent's `meninx_widget` `register` / `open` / `close` (the server checked the widget).
    pub(crate) fn agent_widget(&mut self, pc: &mut Pc, request: u64, session: String, args: &serde_json::Value) -> Task<Message> {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let widget = s("widget");
        crate::script::log(&format!("agent {session}: widget {args}"));
        if self.live(&session).is_none() {
            return self.reply_agent(Some(request), Err("this session is not open in the Meninx window".into()));
        }
        match s("action").as_str() {
            "register" => {
                if self.modal.is_some() {
                    return self.reply_agent(
                        Some(request),
                        Err("the user is busy with another Meninx dialog; try again in a moment".into()),
                    );
                }
                let tools = args
                    .get("tools")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                self.modal = Some(Modal::WidgetRegister(RegisterForm {
                    request,
                    session,
                    widget,
                    name: s("name"),
                    description: s("description"),
                    tools,
                    scope: s("scope"),
                    ask: s("ask"),
                    by: s("by"),
                    busy: false,
                    error: None,
                }));
                Task::none()
            }
            "open" => self.fetch_and_open(session, widget, Some(request)),
            "close" => {
                let r = match self.close_widget(pc, &session, &widget) {
                    Some(t) => (Ok("closed".to_owned()), t),
                    None => (Ok("it was not open".to_owned()), Task::none()),
                };
                Task::batch([r.1, self.reply_agent(Some(request), r.0)])
            }
            _ => self.reply_agent(Some(request), Err(format!("{AGENT_TOOL_WIDGET}: unknown action"))),
        }
    }

    /// The registration dialog closes without 허용: the agent is told the user refused.
    pub(crate) fn widget_register_closed(&self) -> Task<Message> {
        match &self.modal {
            Some(Modal::WidgetRegister(f)) => self.reply_agent(
                Some(f.request),
                Err("the user did not allow registering the widget".into()),
            ),
            _ => Task::none(),
        }
    }

    pub(crate) fn on_widget(&mut self, pc: &mut Pc, m: WidgetMsg) -> Task<Message> {
        match m {
            WidgetMsg::Listed(r) => {
                if let Ok(list) = r {
                    self.widgets.list = list;
                    if self
                        .widgets
                        .selected
                        .as_deref()
                        .is_some_and(|s| self.widgets.get(s).is_none())
                    {
                        self.widgets.selected = None;
                        self.widgets.delete_armed = false;
                    }
                    self.drop_unregistered_tabs(pc);
                    self.restore_widget_tabs(pc);
                    return self.sync_detail(pc);
                }
                Task::none()
            }
            WidgetMsg::Open { session, widget } => {
                self.new_menu = false;
                match self.widgets.get(&widget).cloned() {
                    Some(w) => self.show_widget(pc, &session, &w, Opener::Person),
                    None => self.fetch_and_open(session, widget, None),
                }
            }
            WidgetMsg::Close { session, widget } => {
                        self.close_widget(pc, &session, &widget).unwrap_or_else(Task::none)
            }
            WidgetMsg::Fetched {
                session,
                widget,
                request,
                result,
            } => {
                let list = match result {
                    Ok(l) => l,
                    Err(e) => return self.reply_agent(request, Err(e.to_string())),
                };
                self.widgets.list = list;
                let Some(w) = self.widgets.get(&widget).cloned() else {
                    if request.is_none()
                        && let Some(d) = self.detail_mut(&session)
                    {
                        d.toast(crate::notices::Tone::Error, tr::widget_gone(&widget));
                    }
                    return self.reply_agent(request, Err(format!("no registered widget `{widget}`")));
                };
                let reloaded = self.widget_tab_id(&session, &w.id).is_some();
                let opener = if request.is_some() { Opener::Agent } else { Opener::Person };
                let show = self.show_widget(pc, &session, &w, opener);
                let answer = self.reply_agent(
                    request,
                    Ok(if reloaded { "reloaded" } else { "opened" }.to_owned()),
                );
                Task::batch([show, answer])
            }
            WidgetMsg::Allow => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(Modal::WidgetRegister(f)) = &mut self.modal else {
                    return Task::none();
                };
                f.busy = true;
                f.error = None;
                let (s, w, t) = (f.session.clone(), f.widget.clone(), f.tools.clone());
                Task::perform(async move { c.widget_register(&s, &w, t).await }, |r| {
                    Message::Widget(WidgetMsg::Registered(r))
                })
            }
            WidgetMsg::Registered(r) => {
                let Some(Modal::WidgetRegister(f)) = &mut self.modal else {
                    return Task::none();
                };
                match r {
                    Ok(()) => {
                        let (request, widget) = (f.request, f.widget.clone());
                        self.modal = None;
                        let text = format!(
                            "registered; every session can open it now. Show it here with {{\"action\":\"open\",\"widget\":\"{widget}\"}}"
                        );
                        Task::batch([self.reply_agent(Some(request), Ok(text)), self.load_widgets()])
                    }
                    Err(e) => {
                        f.busy = false;
                        f.error = Some(crate::i18n::proto_error(&e));
                        Task::none()
                    }
                }
            }
            WidgetMsg::Request(req, resp) => self.serve_widget(pc, req, resp),
            WidgetMsg::Reload(id) => {
                if let Some(b) = self.browser_mut(id)
                    && let (Some(v), Some(w)) = (&b.view, &b.widget)
                {
                    v.navigate(&widget_url(&w.session, &w.id));
                }
                Task::none()
            }
            WidgetMsg::Select(id) => {
                self.widgets.selected = Some(id);
                self.widgets.delete_armed = false;
                self.widgets.error = None;
                Task::none()
            }
            WidgetMsg::DeleteArm(on) => {
                self.widgets.delete_armed = on;
                Task::none()
            }
            WidgetMsg::Delete(id) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                self.widgets.delete_armed = false;
                Task::perform(async move { c.widget_delete(&id).await }, |r| {
                    Message::Widget(WidgetMsg::Changed(r))
                })
            }
            WidgetMsg::SetBlocked { widget, name, blocked } => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                Task::perform(async move { c.widget_set_blocked(&widget, &name, blocked).await }, |r| {
                    Message::Widget(WidgetMsg::Changed(r))
                })
            }
            WidgetMsg::Changed(r) => {
                if let Err(e) = r {
                    self.widgets.error = Some(crate::i18n::proto_error(&e));
                }
                self.load_widgets()
            }
        }
    }

    /// Answer a widget page's request: only for the tab the app opened for that widget.
    fn serve_widget(&mut self, pc: &mut Pc, req: SchemeRequest, resp: Responder) -> Task<Message> {
        let Some((widget, session, path)) = parse_url(&req.url) else {
            resp.respond(SchemeResponse::text(400, "bad widget URL"));
            return Task::none();
        };
        let tab = req.view.and_then(|v| self.widget_tab_of(v)).and_then(|b| b.widget.clone());
        if tab.as_ref().is_none_or(|t| t.id != widget || t.session != session) {
            crate::script::log(&format!("widget request refused (no widget tab of view {:?}): {}", req.view, req.url));
            resp.respond(SchemeResponse::text(403, "not a widget tab of Meninx"));
            return Task::none();
        }
        let Some(c) = self.online() else {
            resp.respond(SchemeResponse::text(503, "Meninx is not connected to its server"));
            return Task::none();
        };
        if let Some(endpoint) = path.strip_prefix(API) {
            if endpoint == "meninx.js" {
                resp.respond(SchemeResponse::new(200, "text/javascript; charset=utf-8", MENINX_JS));
                return Task::none();
            }
            // The API answers the widget's own page only (not pages it embeds).
            // The frame's origin: its URL, or the `Origin` header while CEF has not filled in
            // the URL of a reloaded page's new frame yet (`SchemeRequest::requester_origin`).
            let from = req.requester_origin();
            if req.method != "POST" || from.is_empty() || from != origin(&req.url) {
                crate::script::log(&format!(
                    "widget API refused: {} from frame {:?} / origin {:?} ({})",
                    req.method, req.frame_url, req.origin, req.url
                ));
                resp.respond(SchemeResponse::text(403, "Meninx API: POST from the widget's page only"));
                return Task::none();
            }
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let text = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
            match endpoint {
                // The session the user has selected now (a 공용 tab is shown in every session).
                "context" => {
                    resp.respond(json(serde_json::json!({
                        "ok": true,
                        "selected": self.selected,
                        "session": session,
                    })));
                    return Task::none();
                }
                // Open a web page in Meninx's browser, in a session (default: the selected one).
                "browser" => {
                    let url = text("url");
                    let r = self.widget_open_browser(pc, &widget, &url, &text("session"));
                    let (r, task) = match r {
                        Ok(t) => (json(serde_json::json!({ "ok": true })), t),
                        Err(e) => (api_error(e), Task::none()),
                    };
                    resp.respond(r);
                    return task;
                }
                "call" => {
                    let tool = text("tool");
                    let args = body.get("args").cloned().unwrap_or_else(|| serde_json::json!({})).to_string();
                    crate::script::log(&format!("widget {widget}: call {tool}"));
                    return Task::perform(
                        async move {
                            resp.respond(match c.widget_call(&session, &widget, &tool, &args).await {
                                Ok(r) if !r.is_error => json(serde_json::json!({ "ok": true, "text": r.text })),
                                Ok(r) => api_error(r.text),
                                Err(e) => api_error(crate::i18n::proto_error(&e)),
                            });
                        },
                        |_| (),
                    )
                    .discard();
                }
                "host" => {
                    let method = text("method");
                    let args = body.get("args").cloned().unwrap_or_else(|| serde_json::json!({})).to_string();
                    crate::script::log(&format!("widget {widget}: host {method}"));
                    return Task::perform(
                        async move {
                            resp.respond(match c.widget_host(&session, &widget, &method, &args).await {
                                Ok(r) if !r.is_error => json(serde_json::json!({ "ok": true, "text": r.text })),
                                Ok(r) => api_error(r.text),
                                Err(e) => api_error(crate::i18n::proto_error(&e)),
                            });
                        },
                        |_| (),
                    )
                    .discard();
                }
                "data" => {
                    let key = text("key");
                    let op = match text("op").as_str() {
                        "get" => WidgetDataOp::Get { key },
                        "set" => WidgetDataOp::Set { key, value: text("value") },
                        "delete" => WidgetDataOp::Delete { key },
                        "keys" => WidgetDataOp::Keys,
                        _ => {
                            resp.respond(api_error("meninx.data: unknown op"));
                            return Task::none();
                        }
                    };
                    return Task::perform(
                        async move {
                            resp.respond(match c.widget_data(&session, &widget, op).await {
                                Ok(v) => json(serde_json::json!({ "ok": true, "value": v })),
                                Err(e) => api_error(crate::i18n::proto_error(&e)),
                            });
                        },
                        |_| (),
                    )
                    .discard();
                }
                _ => {
                    resp.respond(SchemeResponse::text(404, "unknown Meninx endpoint"));
                    return Task::none();
                }
            }
        }
        Task::perform(
            async move {
                resp.respond(match c.widget_file(&session, &widget, &path).await {
                    Ok((mime, data)) if mime.starts_with("text/html") => {
                        let html = String::from_utf8_lossy(&data);
                        SchemeResponse::new(200, mime, inject_bridge(&html).into_bytes())
                    }
                    Ok((mime, data)) => SchemeResponse::new(200, mime, data),
                    Err(e) => SchemeResponse::text(404, e.get("detail").unwrap_or(&e.to_string()).to_owned()),
                });
            },
            |_| (),
        )
        .discard()
    }

    /// A widget page opens `url` in a browser tab of `session` (empty: the selected session).
    /// Allowed like the agent tool `meninx_browser_open` (declared, not blocked); no site approval:
    /// the widget is the user's own.
    fn widget_open_browser(&mut self, pc: &mut Pc, widget: &str, url: &str, session: &str) -> Result<Task<Message>, String> {
        let w = self.widgets.get(widget).ok_or("the widget is not registered")?;
        let name = meninx_proto::browser::TOOL_OPEN;
        let has = |l: &[String]| l.iter().any(|t| t == name || t == "*");
        if !has(&w.tools) {
            return Err(crate::i18n::tr::err_widget_not_allowed(name));
        }
        if has(&w.blocked) {
            return Err(crate::i18n::tr::err_widget_blocked(name));
        }
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Err("only http(s) addresses".into());
        }
        let sid = if session.is_empty() { self.selected.clone() } else { Some(session.to_owned()) };
        let sid = sid.filter(|s| self.live(s).is_some()).ok_or("no such open session")?;
        crate::script::log(&format!("widget {widget}: browser {url} in {sid}"));
        pc.prefs.page = crate::ui_state::Page::Work;
        // Beside the widget's tab that asked.
        let opener = match self.widget_tab_id(&sid, widget) {
            Some(tab) => Opener::Tab((self.entry_owner(&sid, &ItemKey::Browser(tab)), ItemKey::Browser(tab))),
            None => Opener::Agent,
        };
        Ok(self.open_browser_tab(pc, Some(sid), false, url.to_owned(), None, opener))
    }

    /// The pane's header for a widget tab: its name, reload, developer tools.
    pub(crate) fn widget_identity<'a>(&'a self, b: &'a Browser, w: &'a WidgetTab) -> El<'a> {
        row![
            crate::icons::icon(crate::icons::Icon::Puzzle, 14.0, style::DIM),
            text(w.name.clone())
                .size(13)
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::End)
                .width(Fill),
            svg_button(crate::icons::Icon::Refresh, style::DIM, Some(Message::Widget(WidgetMsg::Reload(b.id))), tr::web_reload()),
            self.devtools_buttons(b),
        ]
        .spacing(6)
        .padding([0, 4])
        .align_y(Alignment::Center)
        .boxed()
    }

    /// The menu rows of the registered widgets ("+ 새로 열기"), opened in `session`.
    pub(crate) fn widget_menu_rows<'a>(&'a self, session: &str, global: bool) -> Vec<El<'a>> {
        let list: Vec<&WidgetInfo> = self.widgets.list.iter().filter(|w| is_global(w) == global).collect();
        if list.is_empty() {
            return Vec::new();
        }
        let mut rows: Vec<El<'a>> = vec![
            container(text(tr::new_widgets()).size(11).color(style::DIM))
                .padding([6, 10])
                .boxed(),
        ];
        for w in list {
            let label = row![
                crate::icons::icon(crate::icons::Icon::Puzzle, 13.0, style::DIM),
                text(w.name.clone())
                    .size(13)
                    .wrapping(text::Wrapping::None)
                    .ellipsis(text::Ellipsis::End)
                    .width(Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            let b = button(label)
                .padding([5, 10])
                .width(Fill)
                .style(style::row(false))
                .on_press(Message::Widget(WidgetMsg::Open {
                    session: session.to_owned(),
                    widget: w.id.clone(),
                }));
            let hint = if w.description.is_empty() {
                w.id.clone()
            } else {
                w.description.clone()
            };
            rows.push(tip(b.boxed(), hint));
        }
        rows
    }

    /// The registration dialog (Desk's "모드 등록 (모든 세션에서 사용)" ask).
    pub(crate) fn widget_register_card<'a>(&'a self, f: &'a RegisterForm) -> El<'a> {
        let who = self
            .live(&f.session)
            .map_or_else(|| f.session.clone(), |l| l.info.title.clone());
        let body = match f.ask.as_str() {
            "other" if !f.by.is_empty() => tr::widget_register_other(&who, &f.name, &f.by),
            "other" => tr::widget_register_other(&who, &f.name, &tr::widget_session_gone()),
            "tools" => tr::widget_register_tools(&who, &f.name),
            _ => tr::widget_register_new(&who, &f.name),
        };
        let mut c = column![
            text(tr::widget_register_title()).size(18).font(style::bold()).boxed(),
            text(body).size(13).boxed(),
        ]
        .spacing(10);
        if !f.description.is_empty() {
            c = c.push(text(f.description.clone()).size(12).color(style::DIM).boxed());
        }
        c = c.push(
            row![
                text(tr::widget_label_data()).size(12).color(style::DIM).width(90),
                text(crate::widgets_page::scope_text(&f.scope)).size(12),
            ]
            .spacing(8)
            .boxed(),
        );
        if f.tools.is_empty() {
            c = c.push(text(tr::widget_register_no_tools()).size(12).color(style::DIM).boxed());
        } else {
            let mut tools = column![].spacing(4);
            for t in &f.tools {
                tools = tools.push(text(t.clone()).size(12).font(style::mono()));
            }
            c = c.push(text(tr::widget_register_uses()).size(13).boxed());
            c = c.push(container(tools).padding([6, 10]).style(style::card).boxed());
            c = c.push(text(tr::widget_grant_note()).size(12).color(style::DIM).boxed());
        }
        if let Some(e) = &f.error {
            c = c.push(crate::view::error_box(e));
        }
        c.push(
            row![
                space().width(Fill),
                button(text(tr::widget_register_refuse()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                button(text(tr::widget_register_allow()).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe((!f.busy).then_some(Message::Widget(WidgetMsg::Allow))),
            ]
            .spacing(8)
            .boxed(),
        )
        .width(480)
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(widget_url("s1", "board"), "meninx-widget://board.s1/");
        assert_eq!(
            parse_url("meninx-widget://board.s1/js/a%20b.js?x=1#y"),
            Some(("board".into(), "s1".into(), "/js/a b.js".into()))
        );
        assert_eq!(parse_url("meninx-widget://board.s1"), Some(("board".into(), "s1".into(), "/".into())));
        assert_eq!(parse_url("https://board.s1/"), None);
        assert_eq!(parse_url("meninx-widget://board/"), None);
        assert_eq!(parse_url("meninx-widget://board.s1/%zz"), None);
        assert_eq!(origin("meninx-widget://board.s1/a/b"), "meninx-widget://board.s1");
        assert_eq!(origin("meninx-widget://board.s1"), "meninx-widget://board.s1");
        assert_ne!(origin("https://evil.example/x"), origin("meninx-widget://board.s1/"));
    }

    #[test]
    fn bridge_goes_first_in_head() {
        let tag = "<script src=\"/__meninx/meninx.js\"></script>";
        assert_eq!(
            inject_bridge("<!DOCTYPE html><html lang=\"en\"><HEAD><title>x</title></HEAD></html>"),
            format!("<!DOCTYPE html><html lang=\"en\"><HEAD>{tag}<title>x</title></HEAD></html>")
        );
        // `<header>` is not `<head>`.
        assert_eq!(
            inject_bridge("<html><body><header>h</header></body></html>"),
            format!("<html>{tag}<body><header>h</header></body></html>")
        );
        assert_eq!(inject_bridge("<!doctype html><p>x"), format!("<!doctype html>{tag}<p>x"));
        assert_eq!(inject_bridge("<p>x</p>"), format!("{tag}<p>x</p>"));
    }
}
