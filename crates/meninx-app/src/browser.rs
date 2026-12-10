//! Browser tabs of the detail area (Hermes Desk's `BrowserPane`, `main/browsers.ts`), opened
//! from "+ 새로 열기" (address or 즐겨찾기), by a page's "open in a new window", by the footer's
//! PR links and by agents; 공용 ones belong to no session. And the 즐겨찾기 (bookmarks,
//! `ui.json`, shared by every session), toggled with ☆ in a page's header.

use crate::pc::Pc;
use iced::widget::{container, image, text, text_input};
use iced::{Alignment, Element, Fill, Size, Task, Widget as _};
use meninx_web::{WebView, WebViewWidget};

use crate::app::{ServerApp, Live, Message, URL_ID};
use crate::detail::ItemKey;
use crate::i18n::tr;
use crate::style;
use crate::tab_place::Opener;
use crate::ui_state::{Bookmark, PlaceKind};
use crate::icons::Icon;
use crate::view::svg_button;

type El<'a> = Element<'a, Message>;


/// Google search for what is not an address (Desk's `SEARCH_URL`).
const SEARCH_URL: &str = "https://www.google.com/search?q=";

/// One browser tab.
pub struct Browser {
    pub id: u32,
    /// Created when first shown.
    pub view: Option<WebView>,
    pub url_input: String,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub error: Option<String>,
    /// The tab shows a widget (`widgets_ui.rs`): its page is served by Meninx, the header shows
    /// its name instead of the address.
    pub widget: Option<crate::widgets_ui::WidgetTab>,
    /// The tab shows an agent's canvas (`canvas_ui.rs`).
    pub canvas: Option<crate::canvas_ui::CanvasTab>,
    /// The page's icon, once loaded; dropped when the tab goes to another site.
    pub favicon: Option<image::Handle>,
    /// Open 개발자 도구 (`devtools_ui.rs`).
    pub devtools: Option<crate::devtools_ui::DevToolsOpen>,
    /// A remote server's tab whose page on this host failed from this PC: the banner
    /// suggesting the server's route (`remote_browser.rs`, C).
    pub route_hint: Option<String>,
}

impl Browser {
    pub(crate) fn new(id: u32, url: String) -> Self {
        Self {
            id,
            view: None,
            url_input: url,
            title: String::new(),
            loading: false,
            can_back: false,
            can_forward: false,
            error: None,
            widget: None,
            canvas: None,
            favicon: None,
            devtools: None,
            route_hint: None,
        }
    }

    /// The tab's icon at `size`: the page's favicon, else the globe.
    pub fn icon<'a>(&self, size: f32) -> El<'a> {
        match &self.favicon {
            Some(h) => image(h.clone()).width(size).height(size).boxed(),
            None => globe(size),
        }
    }

    /// Name in 열린 항목 (Desk: title, else the address, else 새 탭; a widget's name).
    pub fn label(&self) -> String {
        if let Some(w) = &self.widget {
            w.name.clone()
        } else if let Some(p) = self.canvas.as_ref().filter(|p| p.is_page()) {
            p.title.clone()
        } else if !self.title.trim().is_empty() {
            self.title.clone()
        } else if !self.url_input.trim().is_empty() {
            self.url_input.clone()
        } else {
            tr::browser_new_tab()
        }
    }
}

#[derive(Debug, Clone)]
pub enum BrowserMsg {
    /// Open `url` in a new tab of the session (`global`: 공용).
    Open { global: bool, url: String },
    /// "+ 새로 열기"'s address field and its submit.
    Address(String),
    AddressSubmit,
    /// ☆ of a page: add / remove the bookmark.
    BookmarkToggle { url: String, title: String },
    BookmarkRemove(String),
    /// Rename a bookmark: start, typing, done.
    BookmarkEdit(String),
    BookmarkEditInput(String),
    BookmarkEditDone,
    /// A remote server's tab: open / close the route badge's popover (`remote_browser.rs`).
    RouteMenu(Option<u32>),
    /// The badge's choice for a host: through the server or from this PC.
    Route { host: String, server: bool },
    /// The suggestion banner's 닫기 (tab id).
    RouteHintDismiss(u32),
}

/// What the address field means (Desk's `addressToUrl`): a web address (http for local hosts
/// and IPs, https else) or a Google search.
pub fn address_to_url(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let search = || format!("{SEARCH_URL}{}", encode(text));
    if text.chars().any(char::is_whitespace) {
        return Some(search());
    }
    let lower = text.to_ascii_lowercase();
    // Web addresses, and the page schemes a browser opens as they are (Desk searches every
    // other scheme; `data:` / `about:` / `file:` pages must still open here).
    if ["http://", "https://", "data:", "about:", "file:", "view-source:"]
        .iter()
        .any(|s| lower.starts_with(s))
    {
        return Some(text.to_owned());
    }
    // Another scheme (not `host:port`) is searched.
    if let Some((scheme, rest)) = lower.split_once(':')
        && !scheme.is_empty()
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        && !rest.starts_with(|c: char| c.is_ascii_digit())
    {
        return Some(search());
    }
    let host_end = lower.find(['/', '?', '#']).unwrap_or(lower.len());
    let hostport = &lower[..host_end];
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') || h.ends_with(']') => (h, Some(p)),
        _ => (hostport, None),
    };
    let loopback = matches!(host, "localhost" | "0.0.0.0" | "[::1]");
    let ip = host.starts_with('[')
        || (host.split('.').count() == 4 && host.split('.').all(|p| p.parse::<u8>().is_ok()));
    let labels: Vec<&str> = host.split('.').collect();
    let domain = labels.len() > 1
        && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && labels.last().is_some_and(|l| l.starts_with(|c: char| c.is_ascii_alphabetic()));
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit()));
    if !port_ok || (!loopback && !ip && !domain && port.is_none()) {
        return Some(search());
    }
    let scheme = if loopback || ip { "http" } else { "https" };
    Some(format!("{scheme}://{text}"))
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl ServerApp {
    /// A browser tab of `live`'s session or a 공용 one.
    pub fn browser<'a>(&'a self, live: &'a Live, id: u32) -> Option<&'a Browser> {
        live.browsers
            .iter()
            .chain(self.global_browsers.iter())
            .find(|b| b.id == id)
    }

    /// Browser tab `id` of any session, or a 공용 one.
    pub(crate) fn browser_by_id(&self, id: u32) -> Option<&Browser> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find(|b| b.id == id)
    }

    /// Where browser tab `id` is shown (its id is unique: any owner matches).
    pub(crate) fn browser_host(&self, id: u32) -> crate::detail_hosts::Host {
        self.host_of("", &ItemKey::Browser(id))
    }

    /// The view of browser tab `id` (any session's or 공용), once created.
    pub(crate) fn browser_view_of(&self, id: u32) -> Option<WebView> {
        self.sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter())
            .find(|b| b.id == id)
            .and_then(|b| b.view.clone())
    }

    pub(crate) fn browser_mut(&mut self, id: u32) -> Option<&mut Browser> {
        if let Some(i) = self.global_browsers.iter().position(|b| b.id == id) {
            return self.global_browsers.get_mut(i);
        }
        self.sessions
            .iter_mut()
            .flat_map(|l| l.browsers.iter_mut())
            .find(|b| b.id == id)
    }

    /// The browser tab shown in the pane used last (a detached window's, else the selected
    /// session's in the app window), if one is: its toolbar and the web shortcuts act on it.
    pub(crate) fn shown_browser(&self) -> Option<u32> {
        if let crate::detail_hosts::Host::Win(n) = self.ui_host
            && self.win_visible(n)
        {
            return match self.win_active(n) {
                Some((_, ItemKey::Browser(id))) if self.browser_by_id(id).is_some() => Some(id),
                _ => None,
            };
        }
        self.main_browser()
    }

    /// The browser tab shown in the app window's pane, if one is.
    fn main_browser(&self) -> Option<u32> {
        if let Some((ol, k)) = self.main_common() {
            return match k {
                ItemKey::Browser(id) if self.browser(ol, id).is_some() => Some(id),
                _ => None,
            };
        }
        let live = self.shown_live()?;
        match &live.detail.active {
            ItemKey::Browser(id) if self.browser(live, *id).is_some() => Some(*id),
            _ => None,
        }
    }

    /// Every browser tab on screen: the app window pane's (when `main`) and each shown
    /// detached window's.
    pub(crate) fn shown_browsers(&self, main: bool) -> Vec<u32> {
        let mut out: Vec<u32> = main.then(|| self.main_browser()).flatten().into_iter().collect();
        for n in self.dwins.keys() {
            if self.win_visible(*n)
                && let Some((_, ItemKey::Browser(id))) = self.win_active(*n)
                && self.browser_by_id(id).is_some()
            {
                out.push(id);
            }
        }
        out
    }

    /// Create the views of the shown browser tabs and hide every other one.
    pub(crate) fn sync_browsers(&mut self, pc: &mut Pc, shown: Vec<u32>) {
        // Another server is shown: every tab of this one stays hidden (`shell.rs`).
        let shown: Vec<u32> = if self.shown { shown } else { Vec::new() };
        let runtime = pc.runtime.clone();
        // A remote server's tabs wait for its browser proxy (`remote_browser.rs`): created
        // now they would open on this PC's network.
        let context = self.web_context(pc);
        for &id in &shown {
            let Ok(context) = context.clone() else { break };
            let Some(b) = self.browser_mut(id) else { continue };
            if b.view.is_some() {
                continue;
            }
            let url = if b.widget.is_some() || b.canvas.is_some() {
                b.url_input.clone()
            } else {
                address_to_url(&b.url_input).unwrap_or_else(|| crate::app::DEFAULT_URL.into())
            };
            let options = meninx_web::ViewOptions {
                size: Size::new(640.0, 600.0),
                context,
                parent_window: windowed_parent(pc),
                ..Default::default()
            };
            // A windowed browser waits for the app window's HWND (`ShellMsg::AppHwnd`).
            if !meninx_web::windowed_requested() || options.parent_window.is_some() {
                match WebView::with_options(&runtime, &url, options) {
                    Ok(v) => b.view = Some(v),
                    Err(e) => b.error = Some(tr::err_web_view(&format!("{e:#}"))),
                }
            }
        }
        let all = self
            .sessions
            .iter()
            .flat_map(|l| l.browsers.iter())
            .chain(self.global_browsers.iter());
        for b in all {
            if let Some(v) = &b.view {
                v.set_hidden(!shown.contains(&b.id));
            }
            if let Some(d) = &b.devtools {
                d.view.set_hidden(d.hidden(shown.contains(&b.id)));
            }
        }
    }

    /// Open a new browser tab and show it in the selected session's pane.
    pub(crate) fn open_browser(&mut self, pc: &mut Pc, sid: Option<String>, global: bool, url: String) -> Task<Message> {
        self.open_browser_by(pc, sid, global, url, Opener::Person)
    }

    /// Open a new browser tab asked for by `opener` (`tab_place.rs` puts it).
    pub(crate) fn open_browser_by(
        &mut self,
        pc: &mut Pc,
        sid: Option<String>,
        global: bool,
        url: String,
        opener: Opener,
    ) -> Task<Message> {
        self.open_browser_tab(pc, sid, global, url, None, opener)
    }

    /// Open a new browser tab (a widget's when `widget` is set).
    pub(crate) fn open_browser_tab(
        &mut self,
        pc: &mut Pc,
        sid: Option<String>,
        global: bool,
        url: String,
        widget: Option<crate::widgets_ui::WidgetTab>,
        opener: Opener,
    ) -> Task<Message> {
        self.next_browser += 1;
        let id = self.next_browser;
        let mut b = Browser::new(id, url);
        let widget_id = widget.as_ref().map(|w| w.id.clone());
        b.widget = widget;
        let Some(sid) = sid.or_else(|| self.selected.clone()) else {
            return Task::none();
        };
        // Browser tabs belong to the folder's detail area.
        let sid = self.workspace_owner(&sid);
        if global {
            self.global_browsers.push(b);
        } else if let Some(l) = self.live_mut(&sid) {
            l.browsers.push(b);
        } else {
            return Task::none();
        }
        self.new_menu = false;
        self.rail_open = false;
        // The person's: in the detached window used last, if that is where it was asked for.
        let owner = if global { String::new() } else { sid.clone() };
        let kind = if widget_id.is_some() { PlaceKind::Widget } else { PlaceKind::Browser };
        self.place_opened(pc, &opener, (owner, ItemKey::Browser(id)), kind, widget_id.as_deref());
        let show = self.show_opened(pc, &opener, &sid, ItemKey::Browser(id));
        Task::batch([show, self.sync_detail(pc)])
    }

    /// A new tab opened from browser tab `from` (a page's new window, a link in its
    /// DevTools): in its area (공용 stays 공용).
    pub(crate) fn open_beside_tab(&mut self, pc: &mut Pc, from: u32, url: String) -> Task<Message> {
        let global = self.global_browsers.iter().any(|b| b.id == from);
        let sid = self
            .sessions
            .iter()
            .find(|l| l.browsers.iter().any(|b| b.id == from))
            .map(|l| l.info.id.clone());
        let owner = if global { String::new() } else { sid.clone().unwrap_or_default() };
        self.open_browser_by(pc, sid, global, url, Opener::Tab((owner, ItemKey::Browser(from))))
    }

    /// Show `url` in a browser tab of `sid`'s folder: the tab that already shows it, else a new
    /// one (PR pages opened from the footer).
    pub(crate) fn show_url(&mut self, pc: &mut Pc, sid: &str, url: &str) -> Task<Message> {
        let owner = self.workspace_owner(sid);
        let same = |b: &Browser| {
            b.widget.is_none()
                && b.canvas.is_none()
                && b.view.as_ref().map(WebView::url).unwrap_or_else(|| b.url_input.clone()) == url
        };
        let found = self
            .live(&owner)
            .and_then(|l| l.browsers.iter().find(|b| same(b)))
            .map(|b| b.id);
        match found {
            Some(id) => {
                pc.prefs.detail_collapsed = false;
                let show = self.activate(pc, &owner, ItemKey::Browser(id));
                Task::batch([show, self.sync_detail(pc)])
            }
            None => self.open_browser(pc, Some(owner), false, url.to_owned()),
        }
    }

    /// Close a browser tab (its page goes); the widget it showed, if any.
    pub(crate) fn close_browser(&mut self, pc: &mut Pc, id: u32) -> Option<crate::widgets_ui::WidgetTab> {
        let take = |v: &mut Vec<Browser>| v.iter().position(|b| b.id == id).map(|i| v.remove(i));
        let gone = take(&mut self.global_browsers).or_else(|| {
            self.sessions
                .iter_mut()
                .find_map(|l| take(&mut l.browsers))
        });
        let widget = gone.as_ref().and_then(|b| b.widget.clone());
        if let Some(b) = gone {
            if let Some(d) = b.devtools {
                d.view.close();
            }
            if let Some(v) = b.view {
                v.close();
            }
        }
        if self.devtools_drag == Some(id) {
            self.devtools_drag = None;
        }
        for l in &mut self.sessions {
            if l.detail.active == ItemKey::Browser(id) {
                l.detail.active = ItemKey::Nothing;
            }
        }
        self.sync_web(pc);
        widget
    }

    /// Add a browser tab without showing it (a widget tab restored at start).
    pub(crate) fn add_browser_tab_quietly(
        &mut self,
        sid: &str,
        global: bool,
        url: String,
        widget: Option<crate::widgets_ui::WidgetTab>,
    ) {
        self.next_browser += 1;
        let mut b = Browser::new(self.next_browser, url);
        b.widget = widget;
        let sid = self.workspace_owner(sid);
        if global {
            self.global_browsers.push(b);
        } else if let Some(l) = self.live_mut(&sid) {
            l.browsers.push(b);
        }
    }

    /// A page event of a browser tab (`false`: not one of them).
    pub(crate) fn browser_web_event(&mut self, pc: &mut Pc, ev: &meninx_web::WebViewEvent) {
        use meninx_web::WebEvent;
        // Every tab on screen, as `sync_web` has them: the app window's pane and each detached
        // window's. Not only the pane used last (`shown_browser`): a page an agent opened
        // quietly in another window (`no_raise`) would hide as it is created, until the next
        // `sync_web` (a click on its tab).
        let shown = if self.shown { self.shown_browsers(self.detail_in_app(pc)) } else { Vec::new() };
        // A remote server's tab: a page that failed from this PC may open through the server.
        let route_hint = match &ev.event {
            WebEvent::LoadError { url, error } => self.route_hint_for(url, error),
            _ => None,
        };
        let mut new_tab = None;
        let Some(b) = self
            .sessions
            .iter_mut()
            .flat_map(|l| l.browsers.iter_mut())
            .chain(self.global_browsers.iter_mut())
            .find(|b| b.view.as_ref().is_some_and(|v| v.id() == ev.view))
        else {
            return;
        };
        match &ev.event {
            WebEvent::Created => {
                if let Some(v) = &b.view {
                    v.set_hidden(!shown.contains(&b.id));
                }
            }
            WebEvent::UrlChanged(u) => {
                // Another site: its icon comes with its page (the globe until then).
                let site = meninx_proto::browser::origin;
                if site(u) != site(&b.url_input) {
                    b.favicon = None;
                }
                if b.route_hint.is_some()
                    && crate::remote_browser::url_host(u) != crate::remote_browser::url_host(&b.url_input)
                {
                    b.route_hint = None;
                }
                b.url_input = u.clone();
            }
            WebEvent::FaviconChanged(f) => {
                b.favicon = f
                    .as_ref()
                    .map(|f| image::Handle::from_rgba(f.width, f.height, f.rgba.clone()));
            }
            // A widget's tab keeps its name.
            WebEvent::TitleChanged(t) if b.widget.is_none() => b.title = t.clone(),
            WebEvent::LoadingStateChanged {
                is_loading,
                can_go_back,
                can_go_forward,
            } => {
                b.loading = *is_loading;
                b.can_back = *can_go_back;
                b.can_forward = *can_go_forward;
            }
            WebEvent::NewWindowRequested(url) => new_tab = Some((b.id, url.clone())),
            // A real page of the host loaded: the suggestion is moot.
            WebEvent::LoadEnd { http_status } if (100..600).contains(http_status) => b.route_hint = None,
            WebEvent::LoadError { url, error } => {
                tracing::warn!("browser tab load error {url}: {error}");
                crate::script::log(&format!("browser tab load error {url}: {error}"));
                if route_hint.is_some() {
                    b.route_hint = route_hint;
                }
                if let Some(n) = crate::notice_view::load_error_notice(url, error) {
                    pc.notices.push(n);
                }
            }
            WebEvent::Console { message, .. } if b.widget.is_some() => {
                crate::widgets_ui::console(&b.widget.as_ref().map(|w| w.id.clone()).unwrap_or_default(), message);
            }
            WebEvent::Console { message, .. } if b.canvas.is_some() => {
                crate::canvas_ui::console(&b.canvas.as_ref().map(|p| p.id.clone()).unwrap_or_default(), message);
            }
            _ => {}
        }
        if let Some((from, url)) = new_tab {
            // Desk: a page's new window is a new tab beside it (공용 stays 공용).
            let _ = self.open_beside_tab(pc, from, url);
        }
    }

    pub(crate) fn on_browser(&mut self, pc: &mut Pc, m: BrowserMsg) -> Task<Message> {
        match m {
            BrowserMsg::Open { global, url } => {
                // Alt+click / Alt+Enter opens as 공용 whatever the switch says (Desk).
                let global = global || pc.win.modifiers.alt();
                let Some(url) = address_to_url(&url) else {
                    return Task::none();
                };
                self.open_browser(pc, None, global, url)
            }
            BrowserMsg::Address(v) => {
                self.new_address = v;
                Task::none()
            }
            BrowserMsg::AddressSubmit => {
                let url = std::mem::take(&mut self.new_address);
                let global = self.new_global;
                self.on_browser(pc, BrowserMsg::Open { global, url })
            }
            BrowserMsg::BookmarkToggle { url, title } => {
                let b = &mut pc.prefs.bookmarks;
                match b.iter().position(|x| x.url == url) {
                    Some(i) => {
                        b.remove(i);
                    }
                    None => b.push(Bookmark {
                        title: if title.trim().is_empty() { url.clone() } else { title },
                        url,
                    }),
                }
                self.save_ui();
                Task::none()
            }
            BrowserMsg::BookmarkRemove(url) => {
                pc.prefs.bookmarks.retain(|b| b.url != url);
                self.save_ui();
                Task::none()
            }
            BrowserMsg::BookmarkEdit(url) => {
                let title = pc
                    .prefs
                    .bookmarks
                    .iter()
                    .find(|b| b.url == url)
                    .map(|b| b.title.clone())
                    .unwrap_or_default();
                self.bookmark_edit = Some((url, title));
                iced::widget::operation::focus(BOOKMARK_EDIT_ID)
            }
            BrowserMsg::BookmarkEditInput(v) => {
                if let Some((_, t)) = &mut self.bookmark_edit {
                    *t = v;
                }
                Task::none()
            }
            BrowserMsg::BookmarkEditDone => {
                if let Some((url, title)) = self.bookmark_edit.take()
                    && let Some(b) = pc.prefs.bookmarks.iter_mut().find(|b| b.url == url)
                    && !title.trim().is_empty()
                {
                    b.title = title.trim().to_owned();
                    self.save_ui();
                }
                Task::none()
            }
            BrowserMsg::RouteMenu(id) => self.on_route_menu(id),
            BrowserMsg::Route { host, server } => self.on_route(host, server),
            BrowserMsg::RouteHintDismiss(id) => self.on_route_hint_dismiss(id),
        }
    }

    /// ☆ / ★ of a page's header: the address in 즐겨찾기 or not.
    pub(crate) fn bookmark_star<'a>(&self, pc: &Pc, url: &str, title: &str) -> El<'a> {
        let on = pc.prefs.bookmarks.iter().any(|b| b.url == url);
        let (icon, color) = if on {
            (crate::icons::Icon::StarFilled, style::YELLOW)
        } else {
            (crate::icons::Icon::Star, style::DIM)
        };
        let msg = (!url.trim().is_empty()).then(|| {
            Message::Browser(BrowserMsg::BookmarkToggle {
                url: url.to_owned(),
                title: title.to_owned(),
            })
        });
        let label = if on { tr::bookmark_remove() } else { tr::bookmark_add() };
        crate::view::svg_button(icon, color, msg, label)
    }

    /// The pane's header for a browser tab: back, forward, reload, the address, ☆.
    pub(crate) fn browser_identity<'a>(&'a self, pc: &'a Pc, live: &'a Live, id: u32) -> El<'a> {
        let Some(b) = self.browser(live, id) else {
            return container(text("")).boxed();
        };
        if let Some(w) = &b.widget {
            return self.widget_identity(b, w);
        }
        if let Some(p) = b.canvas.as_ref().filter(|p| p.is_page()) {
            return self.canvas_identity(b, p);
        }
        // The address field holds, on its left, the route badge of a remote server's tab
        // (`remote_browser.rs`) and the page's icon (like a browser's site button): drawn over
        // the field's left padding, so the field keeps its focus border.
        // Every icon sits in an ICON_BOX square, ADDRESS_INSET from the field's top, bottom and
        // left edges alike (the field is ADDRESS_H tall: fixed line height + padding).
        let badge = self.route_badge(b);
        let boxes = 1.0 + f32::from(u8::from(badge.is_some()));
        let left = ADDRESS_INSET + boxes * (ICON_BOX + ADDRESS_GAP);
        let mut icons: Vec<El<'a>> = Vec::new();
        icons.extend(badge);
        icons.push(container(b.icon(14.0)).center(ICON_BOX).boxed());
        let pad_y = (ADDRESS_H - ADDRESS_LINE) / 2.0;
        let field = iced::widget::stack![
            text_input(tr::url_placeholder(), &b.url_input)
                .id(URL_ID)
                .on_input(Message::UrlInput)
                .on_submit(Message::UrlSubmit)
                .size(13)
                .line_height(iced::widget::text::LineHeight::Absolute(ADDRESS_LINE.into()))
                .padding(iced::Padding {
                    top: pad_y,
                    bottom: pad_y,
                    left,
                    right: 10.0,
                })
                .style(style::input)
                .width(Fill),
            container(
                iced::widget::Row::with_children(icons)
                    .spacing(ADDRESS_GAP)
                    .align_y(Alignment::Center)
            )
            .padding(iced::Padding {
                left: ADDRESS_INSET,
                ..iced::Padding::ZERO
            })
            .height(Fill)
            .center_y(Fill),
        ]
        .width(Fill);
        iced::widget::Row::with_children([
            svg_button(Icon::ArrowLeft, style::DIM, b.can_back.then_some(Message::WebBack), tr::web_back()),
            svg_button(Icon::ArrowRight, style::DIM, b.can_forward.then_some(Message::WebForward), tr::web_forward()),
            svg_button(Icon::Refresh, style::DIM, Some(Message::WebReload), tr::web_reload()),
            field.boxed(),
            self.bookmark_star(pc, &b.url_input, &b.title),
            self.devtools_buttons(b),
        ])
        .spacing(4)
        .align_y(Alignment::Center)
        .boxed()
    }

    /// The pane's body for a browser tab.
    pub(crate) fn browser_body<'a>(&'a self, pc: &'a Pc, live: &'a Live, id: u32) -> El<'a> {
        match self.browser(live, id) {
            Some(b @ Browser { view: Some(v), .. }) => {
                let page = self.with_devtools(pc, 
                    b,
                    WebViewWidget::new(v)
                        .width(Fill)
                        .height(Fill)
                        .dimmed(self.web_covered(pc, self.browser_host(id)))
                        .boxed(),
                );
                // A remote server's tab whose page failed from this PC (`remote_browser.rs`).
                match self.route_banner(b) {
                    Some(banner) => iced::widget::column![banner, page].boxed(),
                    None => page,
                }
            }
            Some(Browser { error: Some(e), .. }) => {
                container(text(e.clone()).size(12)).center(Fill).boxed()
            }
            _ => container(text("")).center(Fill).boxed(),
        }
    }
}

/// The parent of the browser tabs' windowed browsers (spike, `MENINX_BROWSER_WINDOWED=1`,
/// `meninx_web::WindowedHost`): the app window, once its HWND is known; `None` keeps them
/// off-screen.
pub(crate) fn windowed_parent(pc: &Pc) -> Option<isize> {
    meninx_web::windowed_requested().then_some(pc.win.hwnd).flatten()
}

/// The detail window's host of windowed browsers: a page drawn there becomes a child of it
/// (`meninx_web::WindowedHost`, `docs/detail-window.md`); `None` while its HWND is unknown
/// (a page drawn there meanwhile stays hidden).
pub(crate) fn windowed_detail_parent(hwnd: Option<isize>) -> Option<isize> {
    meninx_web::windowed_requested().then_some(hwnd).flatten()
}

/// Every dialog of the app: `card` centred on the window's dimmed backdrop; a click beside it
/// sends `on_close` (`None`: only the card's buttons answer). Windowed browsers freeze into a
/// snapshot under it (`meninx_web::covering_web`), so no dialog has to ask for that itself.
pub(crate) fn dialog<'a, M: Clone + 'a>(
    card: impl iced::advanced::Widget<M, iced::Theme, iced::Renderer> + 'a,
    on_close: Option<M>,
) -> iced::Element<'a, M> {
    use iced::widget::{center, container, mouse_area, opaque};
    // The margin keeps a dialog clear of the window's edges when it is as tall as the window
    // allows (the new-session dialog then scrolls its fields).
    let backdrop = mouse_area(
        center(opaque(container(card).padding(20).style(style::modal_card)))
            .padding(24)
            .style(style::backdrop),
    );
    let backdrop = match on_close {
        Some(m) => backdrop.on_press(m),
        None => backdrop,
    };
    meninx_web::covering_web(opaque(backdrop)).into()
}

/// A page's icon while it has no favicon: Tabler's globe, drawn centred in its box (a "◍"
/// glyph sat high on the font's baseline).
pub(crate) fn globe<'a>(size: f32) -> El<'a> {
    crate::icons::icon(crate::icons::Icon::World, size, style::DIM)
}

/// The address field: its height (a fixed line height plus equal top / bottom padding), the
/// square box of each icon inside it on the left (the route badge, `remote_browser.rs`, and
/// the page's icon), the inset of the first box from the field's edges (the same at the top,
/// bottom and left: `(height - box) / 2`) and the gap after each box.
const ADDRESS_H: f32 = 32.0;
const ADDRESS_LINE: f32 = 18.0;
const ICON_BOX: f32 = crate::remote_browser::ROUTE_BADGE;
const ADDRESS_INSET: f32 = (ADDRESS_H - ICON_BOX) / 2.0;
const ADDRESS_GAP: f32 = 6.0;

/// The bookmark name field of "+ 새로 열기".
pub const BOOKMARK_EDIT_ID: &str = "meninx-bookmark-edit";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_like_desk() {
        assert_eq!(address_to_url("localhost:5173").as_deref(), Some("http://localhost:5173"));
        assert_eq!(address_to_url("example.com/a").as_deref(), Some("https://example.com/a"));
        assert_eq!(address_to_url("10.0.0.1:80").as_deref(), Some("http://10.0.0.1:80"));
        assert_eq!(address_to_url("https://x.dev").as_deref(), Some("https://x.dev"));
        assert_eq!(address_to_url("data:text/html,hi").as_deref(), Some("data:text/html,hi"));
        assert_eq!(address_to_url("about:blank").as_deref(), Some("about:blank"));
        assert!(address_to_url("mailto:a@b.c").unwrap().starts_with(SEARCH_URL));
        assert!(address_to_url("rust iced").unwrap().starts_with(SEARCH_URL));
        assert_eq!(address_to_url("file.txt").as_deref(), Some("https://file.txt"));
        assert!(address_to_url("word").unwrap().starts_with(SEARCH_URL));
        assert!(address_to_url("javascript:alert(1)").unwrap().starts_with(SEARCH_URL));
        assert_eq!(address_to_url("  "), None);
    }
}
