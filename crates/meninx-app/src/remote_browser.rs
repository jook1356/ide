//! Browser tabs of another machine's sessions (`docs/remote-browser.md`): a remote server's
//! `ServerApp` runs a `BrowserProxy` (SOCKS5 on this PC, routing by the server's `browser_routes`)
//! and creates its web views in a `BrowserContext` of its own that sends every request to
//! it, so `localhost` in those tabs is the server's. The address badge (A) shows and changes
//! where the page's host goes.

use crate::pc::Pc;
use std::sync::Arc;

use iced::widget::{Column, button, column, container, row, text};
use iced::{Alignment, Element, Task, Widget as _};
use meninx_client::browser_proxy::{BrowserProxy, Route, is_loopback};
use meninx_web::{BrowserContext, Proxy};

use crate::app::{ServerApp, Message};
use crate::browser::{Browser, BrowserMsg};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::style;

/// The route badge: a square of this side with an icon of this size (`route_badge`).
pub(crate) const ROUTE_BADGE: f32 = 24.0;
const ROUTE_ICON: f32 = 15.0;

type El<'a> = Element<'a, Message>;

/// The browser network of this `ServerApp`'s server.
#[derive(Default)]
pub enum RemoteNet {
    /// Local, an older server without `net-connect`, or not connected yet: views use this
    /// PC's context (`Pc::local_web`, this PC's network).
    #[default]
    Off,
    /// The proxy is starting: views wait (they would open on this PC's network otherwise).
    Starting,
    Ready {
        proxy: Arc<BrowserProxy>,
        context: BrowserContext,
    },
    /// The proxy or the context could not be made (logged): views use this PC's context.
    Failed,
}

impl ServerApp {
    /// After connecting: start the proxy of a remote server that offers `net.connect`. The
    /// proxy follows the client across reconnects, so it starts once per `ServerApp`.
    pub(crate) fn start_remote_net(&mut self) -> Task<Message> {
        if self.target.local || !matches!(self.remote_net, RemoteNet::Off | RemoteNet::Failed) {
            return Task::none();
        }
        let Some(client) = self.client().filter(|c| c.has_capability("net-connect")) else {
            return Task::none();
        };
        self.remote_net = RemoteNet::Starting;
        let rules = self.ui.browser_routes.rules();
        Task::perform(
            async move {
                BrowserProxy::start(client, rules)
                    .await
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            },
            Message::RemoteNet,
        )
    }

    /// The proxy started (or not): make the context and create the views that waited.
    pub(crate) fn on_remote_net(&mut self, pc: &mut Pc, r: Result<Arc<BrowserProxy>, String>) -> Task<Message> {
        let name = format!("server-{}", self.server_id);
        let made = r.and_then(|proxy| {
            BrowserContext::new(&pc.runtime, &name, Proxy::Socks5(proxy.addr()))
                .map(|context| (proxy, context))
                .map_err(|e| format!("{e:#}"))
        });
        self.remote_net = match made {
            Ok((proxy, context)) => {
                tracing::info!(server = %self.server_id, proxy = %proxy.addr(), "remote browser ready");
                crate::script::log(&format!("remote browser ready: proxy {}", proxy.addr()));
                RemoteNet::Ready { proxy, context }
            }
            Err(e) => {
                tracing::warn!(server = %self.server_id, error = %e, "remote browser unavailable");
                crate::script::log(&format!("remote browser unavailable: {e}"));
                RemoteNet::Failed
            }
        };
        self.sync_web(pc);
        Task::none()
    }

    /// The context new web views use: the server's (its proxy), else this PC's
    /// (`Pc::local_web`; `Ok(None)` = CEF's global one when that could not be made);
    /// `Err(())` while the proxy is starting (create the view later).
    pub(crate) fn web_context(&self, pc: &mut Pc) -> Result<Option<BrowserContext>, ()> {
        match &self.remote_net {
            RemoteNet::Starting => Err(()),
            RemoteNet::Ready { context, .. } => Ok(Some(context.clone())),
            RemoteNet::Off | RemoteNet::Failed => Ok(pc.local_web()),
        }
    }

    /// The proxy's tunnel counts (diagnostics, the app script).
    pub(crate) fn remote_proxy_stats(&self) -> Option<meninx_client::browser_proxy::ProxyStats> {
        match &self.remote_net {
            RemoteNet::Ready { proxy, .. } => Some(proxy.stats()),
            _ => None,
        }
    }

    /// This server's ports can be opened in its tabs (`localhost` reaches it).
    pub(crate) fn remote_ready(&self) -> bool {
        matches!(self.remote_net, RemoteNet::Ready { .. })
    }

    /// Where a page of this server's tabs goes: its host and route (`None` for Local / no
    /// proxy / no host).
    pub(crate) fn page_route(&self, url: &str) -> Option<(String, Route)> {
        if !self.remote_ready() {
            return None;
        }
        let host = url_host(url)?;
        let route = self.ui.browser_routes.rules().route(&host);
        Some((host, route))
    }

    /// `meninx.open_url`: a program in a terminal of this server opened `url` (`$BROWSER`).
    /// A remote server's window opens it in a tab of the session (or 공용 for ""), so a
    /// login's `localhost` callback reaches the server; a window on the server's own machine
    /// declines (the helper then uses the desktop's browser).
    pub(crate) fn open_url_from_terminal(&mut self, pc: &mut Pc, session: &str, url: String) -> (Result<String, String>, Task<Message>) {
        if self.target.local {
            return (Err("this Meninx window runs on the same machine: use its browser".into()), Task::none());
        }
        if !self.remote_ready() {
            return (Err("this Meninx window has no browser route to the server".into()), Task::none());
        }
        crate::script::log(&format!("open url from a terminal of {session:?}: {url}"));
        let task = if session.is_empty() || self.live(session).is_none() {
            if self.selected.is_some() {
                self.open_browser_by(pc, None, true, url, crate::tab_place::Opener::Agent)
            } else {
                self.add_browser_tab_quietly("", true, url, None);
                Task::none()
            }
        } else {
            self.open_browser_by(pc, Some(session.to_owned()), false, url, crate::tab_place::Opener::Agent)
        };
        (Ok("opened in Meninx".into()), task)
    }

    /// The badge's popover: open for tab `id` or closed.
    pub(crate) fn on_route_menu(&mut self, id: Option<u32>) -> Task<Message> {
        self.route_menu = id;
        Task::none()
    }

    /// The badge's choice for `host`: through the server or from this PC. Stored as an
    /// exact route host; applied at once and the shown tab reloaded.
    pub(crate) fn on_route(&mut self, host: String, server: bool) -> Task<Message> {
        self.route_menu = None;
        let hosts = &mut self.ui.browser_routes.hosts;
        hosts.retain(|h| !h.eq_ignore_ascii_case(&host));
        if server {
            hosts.push(host.to_ascii_lowercase());
        }
        self.save_ui();
        if let RemoteNet::Ready { proxy, .. } = &self.remote_net {
            proxy.set_rules(self.ui.browser_routes.rules());
        }
        self.clear_route_hints(&host);
        self.with_web(|w| w.reload())
    }

    /// The settings' (D) routes of this server.
    pub(crate) fn set_browser_routes(&mut self, routes: crate::ui_state::BrowserRoutes) {
        crate::script::log(&format!("browser routes of {}: {routes:?}", self.server_id));
        self.ui.browser_routes = routes;
        self.save_ui();
        if let RemoteNet::Ready { proxy, .. } = &self.remote_net {
            proxy.set_rules(self.ui.browser_routes.rules());
        }
    }

    /// The suggestion banner (C) of tabs whose page on `host` failed goes.
    fn clear_route_hints(&mut self, host: &str) {
        for b in self
            .sessions
            .iter_mut()
            .flat_map(|l| l.browsers.iter_mut())
            .chain(self.global_browsers.iter_mut())
        {
            if b.route_hint.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(host)) {
                b.route_hint = None;
            }
        }
    }

    /// C: a page of this server's tabs that failed from this PC with a name / connection error
    /// may open through the server (an intranet host): the host to suggest, `None` otherwise.
    pub(crate) fn route_hint_for(&self, url: &str, error: &str) -> Option<String> {
        let (host, route) = self.page_route(url)?;
        (route == Route::Local && is_route_error(error)).then_some(host)
    }

    /// The suggestion banner (C) above a tab's page.
    pub(crate) fn route_banner<'a>(&'a self, b: &'a Browser) -> Option<El<'a>> {
        let host = b.route_hint.as_ref()?;
        let content = row![
            text(tr::browser_route_banner(host, &self.server_name))
                .size(12)
                .color(style::AMBER)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .width(iced::Fill),
            button(text(tr::browser_route_banner_open()).size(12))
                .padding([4, 10])
                .style(style::primary)
                .on_press(Message::Browser(BrowserMsg::Route {
                    host: host.clone(),
                    server: true,
                })),
            button(text(tr::close()).size(12))
                .padding([4, 10])
                .style(style::secondary)
                .on_press(Message::Browser(BrowserMsg::RouteHintDismiss(b.id))),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        Some(container(content).padding([6, 10]).width(iced::Fill).style(style::warn_box).boxed())
    }

    /// The banner's 닫기.
    pub(crate) fn on_route_hint_dismiss(&mut self, id: u32) -> Task<Message> {
        if let Some(b) = self.browser_mut(id) {
            b.route_hint = None;
        }
        Task::none()
    }

    /// Badge A before the address field of a remote server's tab: where the page opened,
    /// with a popover to change it for the page's host.
    pub(crate) fn route_badge<'a>(&'a self, b: &'a Browser) -> Option<El<'a>> {
        let url = b.view.as_ref().map(|v| v.url()).unwrap_or_else(|| b.url_input.clone());
        let (host, route) = self.page_route(&url)?;
        let server = route == Route::Server;
        // A square with where the page came from: a server (teal) or this PC's laptop (grey).
        // No name: the header is narrow when the detail pane is (a name squeezed the address
        // field away); the tooltip and popover name the server.
        let (icon, color, bg) = if server {
            (Icon::Server, style::TEAL, style::TEAL_BG)
        } else {
            (Icon::DeviceLaptop, style::DIM, style::HOVER)
        };
        let open = self.route_menu == Some(b.id);
        let chip = button(container(icons::icon(icon, ROUTE_ICON, color)).center(ROUTE_BADGE))
        .padding(0)
        .style(style::badge(bg))
        .on_press_maybe((!open).then_some(Message::Browser(BrowserMsg::RouteMenu(Some(b.id)))));
        let tip_text = if server {
            tr::browser_route_tip_server(&self.server_name)
        } else {
            tr::browser_route_tip_local()
        };
        let chip = crate::view::tip(chip.boxed(), tip_text);
        let popup = open.then(|| self.route_popup(host, route));
        // Below the badge and opening to the right (the badge is at the field's left edge;
        // centred, the popup hung over the buttons left of the field).
        Some(crate::side_popover::start_popover(
            container(chip),
            popup.map(container),
            4.0,
            Message::Browser(BrowserMsg::RouteMenu(None)),
        ))
    }

    fn route_popup<'a>(&'a self, host: String, route: Route) -> El<'a> {
        let mut col: Column<El<'a>> = Column::new().spacing(2).width(300);
        col = col.push(text(tr::browser_route_title(&host)).size(12.5).color(style::TEXT).boxed());
        if is_loopback(&host) {
            col = col.push(
                text(tr::browser_route_loopback(&self.server_name))
                    .size(11.5)
                    .color(style::DIM)
                    .boxed(),
            );
        } else {
            col = col.push(
                container(text(tr::browser_route_note(&self.server_name)).size(11.5).color(style::DIM))
                    .padding(iced::Padding { bottom: 6.0, ..iced::Padding::ZERO })
                    .boxed(),
            );
            let option = |on: bool, title: String, hint: String, server: bool| {
                let mark = if on { "◉" } else { "○" };
                button(
                    row![
                        text(mark).size(13).color(if on { style::ACCENT_TEXT } else { style::FAINT }),
                        column![
                            text(title).size(12.5).color(style::TEXT),
                            text(hint).size(11).color(style::DIM)
                        ]
                        .spacing(1),
                    ]
                    .spacing(9),
                )
                .padding([6, 8])
                .width(iced::Fill)
                .style(style::row(on))
                .on_press(Message::Browser(BrowserMsg::Route {
                    host: host.clone(),
                    server,
                }))
                .boxed()
            };
            col = col.push(option(
                route == Route::Server,
                tr::browser_route_server(&self.server_name),
                tr::browser_route_server_hint(),
                true,
            ));
            col = col.push(option(
                route == Route::Local,
                tr::browser_route_local(),
                tr::browser_route_local_hint(),
                false,
            ));
        }
        container(col)
            .padding(10)
            .style(style::card)
            .boxed()
    }
}

/// A load error that a route through the server may fix: the name or the connection failed
/// (through the browser proxy, Chromium reports a failed dial as a SOCKS / proxy error).
pub fn is_route_error(error: &str) -> bool {
    const ERRORS: [&str; 10] = [
        "NAME_NOT_RESOLVED",
        "NAME_RESOLUTION_FAILED",
        "CONNECTION_REFUSED",
        "CONNECTION_TIMED_OUT",
        "CONNECTION_FAILED",
        "ADDRESS_UNREACHABLE",
        "SOCKS_CONNECTION_FAILED",
        "SOCKS_CONNECTION_HOST_UNREACHABLE",
        "PROXY_CONNECTION_FAILED",
        "TUNNEL_CONNECTION_FAILED",
    ];
    let e = error.to_ascii_uppercase();
    ERRORS.iter().any(|x| e.contains(x))
}

/// The settings' (D) add field: a checked route host added to `routes` (`Err`: why not, in
/// the UI language).
pub fn add_route(routes: &mut crate::ui_state::BrowserRoutes, input: &str) -> Result<(), String> {
    use meninx_client::browser_proxy::{RouteHostError, check_route_host};
    let host = check_route_host(input).map_err(|e| match e {
        RouteHostError::Empty => tr::route_host_empty(),
        RouteHostError::Everything => tr::route_host_everything(),
        RouteHostError::Invalid => tr::route_host_invalid(),
        RouteHostError::Loopback => tr::route_host_loopback(),
    })?;
    if routes.hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
        return Err(tr::route_host_duplicate());
    }
    routes.hosts.push(host);
    Ok(())
}

/// The host of an `http(s)` / `ws(s)` URL (IPv6 without brackets), lower case.
pub fn url_host(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_errors() {
        assert!(is_route_error("net::ERR_NAME_NOT_RESOLVED"));
        assert!(is_route_error("ERR_SOCKS_CONNECTION_FAILED"));
        assert!(is_route_error("err_connection_refused"));
        assert!(!is_route_error("ERR_ABORTED"));
        assert!(!is_route_error("ERR_CERT_AUTHORITY_INVALID"));
    }

    #[test]
    fn adding_routes() {
        let mut r = crate::ui_state::BrowserRoutes::default();
        assert_eq!(add_route(&mut r, " Jenkins.Corp "), Ok(()));
        assert_eq!(add_route(&mut r, "10.0.0.0/8"), Ok(()));
        assert!(add_route(&mut r, "jenkins.corp").is_err(), "duplicate");
        assert!(add_route(&mut r, "localhost").is_err());
        assert!(add_route(&mut r, "*").is_err());
        assert!(add_route(&mut r, "a b").is_err());
        assert!(add_route(&mut r, "").is_err());
        assert_eq!(r.hosts, ["jenkins.corp", "10.0.0.0/8"]);
    }

    #[test]
    fn hosts_of_urls() {
        assert_eq!(url_host("http://localhost:3000/x").as_deref(), Some("localhost"));
        assert_eq!(url_host("https://User@Jenkins.Corp/job?a#b").as_deref(), Some("jenkins.corp"));
        assert_eq!(url_host("http://[::1]:8080/").as_deref(), Some("::1"));
        assert_eq!(url_host("ws://10.0.0.1:9/").as_deref(), Some("10.0.0.1"));
        assert_eq!(url_host("meninx-widget://x/"), None);
        assert_eq!(url_host("about:blank"), None);
        assert_eq!(url_host("http:///x"), None);
    }
}
