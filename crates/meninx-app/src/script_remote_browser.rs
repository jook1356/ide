//! App script steps for the browser of a remote server (`MENINX_APP_SCRIPT_ONLY=rbrowser`,
//! `docs/remote-browser.md`): this PC and the server each serve a page on the same port
//! (`PC` here, `SERVER` there, from a 공용 terminal of the server running `python3`). A 공용
//! browser tab of the server opening `http://localhost:<port>` must show the server's page,
//! with the route badge on the server; the badge's choice for another host is stored and
//! reaches the proxy.
//!
//! Run against a remote server: `MENINX_REMOTE=wsl:Ubuntu` (or `ssh:<host>`), with
//! `MENINX_REMOTE_COMMAND` for a test daemon with its own data dir; the server needs `python3`.
//! A child module of `script.rs`: it uses the script's helpers.

use crate::pc::Pc;
use super::*;

use meninx_client::browser_proxy::Route;

#[derive(Debug, Clone)]
pub(super) enum RStep {
    /// The browser proxy and context of the server are ready.
    WaitNet(u64),
    /// Serve `PC` on a free port of this PC (a helper thread).
    ServePc,
    /// Open a 공용 terminal of the server.
    OpenTerm,
    /// Wait until it is attached and printed its prompt.
    WaitTerm(u64),
    /// Serve `SERVER` on the same port there (`python3 -m http.server`).
    ServeRemote,
    /// The terminal shows this text.
    ExpectText(&'static str, u64),
    /// Open `http://localhost:<port>/` in a 공용 tab of the server.
    OpenTab,
    /// The tab's title is this within the time.
    ExpectTitle(&'static str, u64),
    /// The badge: the page went through the server.
    ExpectBadge,
    /// The badge's choice for another host is stored and reaches the proxy, and is undone.
    RouteChoice,
    /// The server's ports open in its tabs now.
    ExpectPortsOpen,
    /// Run `"$BROWSER" <url>` in the terminal (what `gh auth login` does) and print its exit.
    BrowserCli,
    /// The URL `$BROWSER` got is open in a tab that shows the server's page.
    ExpectCliTab(u64),
    /// Create a shell session of the server (an empty workspace) and select it: its tabs show
    /// in the detail pane (badge, banner).
    MakeSession,
    WaitSession(u64),
    /// Open this address in a tab of the session (`None`: the page served on both sides).
    OpenSessionTab(Option<&'static str>),
    /// The session's newest tab shows this title.
    ExpectSessionTitle(&'static str, u64),
    /// The session's newest tab suggests the server's route for this host (banner C).
    ExpectHint(&'static str, u64),
    /// The banner's 서버를 거쳐 열기: stored, applied, the banner gone; then undone.
    BannerRoute(&'static str),
    /// Open / close the badge's popover of the newest tab.
    Popover(bool),
    /// Settings D: the server dialog's 브라우저 경로 (a stand-in entry): add, refuse, show.
    SettingsOpen,
    SettingsClose,
    /// Routes saved from the settings reach this server's proxy.
    SetRoutes,
    /// Stop the server's listener and remove the terminal.
    Cleanup,
}

fn r(x: RStep) -> Step {
    Step::RBrowser(x)
}

/// An address no machine resolves (`.invalid` is reserved): it fails from this PC.
const INVALID_HOST: &str = "meninx-rbrowser.invalid";
const INVALID_URL: &str = "http://meninx-rbrowser.invalid/";
/// The stand-in server entry of the settings check.
const STAND_IN: &str = "rbrowser-stand-in";

/// The session the script made.
static SESSION: Mutex<String> = Mutex::new(String::new());

/// The port both pages use.
static PORT: Mutex<u16> = Mutex::new(0);
/// The 공용 terminal's id.
static TERM: Mutex<String> = Mutex::new(String::new());

/// `MENINX_APP_SCRIPT_ONLY=rbrowser`: startup, these steps and the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    vec![
        Log("--- startup (remote browser only)"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        WaitReady(120_000),
        Log("--- remote browser: localhost of the server's tabs is the server's"),
        r(RStep::WaitNet(60_000)),
        r(RStep::ServePc),
        r(RStep::OpenTerm),
        r(RStep::WaitTerm(30_000)),
        Wait(1000),
        r(RStep::ServeRemote),
        r(RStep::ExpectText("Serving HTTP", 20_000)),
        r(RStep::OpenTab),
        r(RStep::ExpectTitle("SERVER", 30_000)),
        r(RStep::ExpectBadge),
        r(RStep::RouteChoice),
        r(RStep::ExpectPortsOpen),
        Log("--- a program in the server's terminal opens a browser ($BROWSER)"),
        r(RStep::BrowserCli),
        r(RStep::ExpectText("OPEN_EXIT=0", 20_000)),
        r(RStep::ExpectCliTab(20_000)),
        Log("--- badge, banner and settings on screen (a session of the server)"),
        r(RStep::MakeSession),
        r(RStep::WaitSession(30_000)),
        r(RStep::OpenSessionTab(None)),
        r(RStep::ExpectSessionTitle("SERVER", 30_000)),
        Wait(800),
        Shot("rbrowser_01_badge_server"),
        r(RStep::OpenSessionTab(Some(INVALID_URL))),
        r(RStep::ExpectHint(INVALID_HOST, 30_000)),
        Wait(800),
        Shot("rbrowser_02_banner"),
        r(RStep::Popover(true)),
        Wait(600),
        Shot("rbrowser_03_badge_popover"),
        r(RStep::Popover(false)),
        r(RStep::BannerRoute(INVALID_HOST)),
        r(RStep::SettingsOpen),
        Wait(800),
        Shot("rbrowser_04_settings_routes"),
        r(RStep::SettingsClose),
        r(RStep::SetRoutes),
        r(RStep::Cleanup),
        Wait(1000),
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        Exit,
    ]
}

/// A page titled `PC` on 127.0.0.1:<free port>, served until the script ends.
fn serve_pc() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for s in l.incoming().flatten() {
            let mut s = s;
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let body = "<!doctype html><title>PC</title>this PC";
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

fn term_text(app: &ServerApp) -> String {
    let id = TERM.lock().unwrap().clone();
    app.global_uterms
        .iter()
        .find(|t| t.info.id == id)
        .map(|t| t.term.visible_text().join("\n"))
        .unwrap_or_default()
}

/// The newest browser tab of the script's session.
fn newest_tab(app: &ServerApp) -> Option<&crate::browser::Browser> {
    let sid = SESSION.lock().unwrap().clone();
    app.live(&sid).and_then(|l| l.browsers.last())
}

fn tab_url() -> String {
    format!("http://localhost:{}/", *PORT.lock().unwrap())
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: RStep, el: Duration) -> (bool, Task<Message>) {
    use crate::uterm::UTermMsg;
    let mut task = Task::none();
    let next = match st {
        RStep::WaitNet(ms) => {
            if app.remote_ready() {
                sc.check(true, "the server's browser proxy and context are ready");
                true
            } else if el > Duration::from_millis(ms) || app.target.local {
                sc.check(false, "timeout: no browser proxy (Local, an old server, or it failed: see the log)");
                true
            } else {
                false
            }
        }
        RStep::ServePc => {
            let port = serve_pc();
            *PORT.lock().unwrap() = port;
            log(&format!("this PC serves `PC` on 127.0.0.1:{port}"));
            true
        }
        RStep::OpenTerm => {
            task = Task::batch([
                app.update(pc, Message::UTerm(UTermMsg::Scope(true))),
                app.update(pc, Message::UTerm(UTermMsg::Open(String::new(), None, false))),
            ]);
            true
        }
        RStep::WaitTerm(ms) => match app.global_uterms.iter().find(|t| t.attached && t.term.last_offset() > 0) {
            Some(t) => {
                *TERM.lock().unwrap() = t.info.id.clone();
                sc.check(true, &format!("공용 terminal {} of the server is attached", t.info.id));
                true
            }
            None if el > Duration::from_millis(ms) => {
                sc.check(false, "timeout: no attached 공용 terminal");
                true
            }
            None => false,
        },
        RStep::ServeRemote => {
            let id = TERM.lock().unwrap().clone();
            let port = *PORT.lock().unwrap();
            let cmd = format!(
                "mkdir -p /tmp/meninx-rbrowser && cd /tmp/meninx-rbrowser && printf '<!doctype html><title>SERVER</title>the server' > index.html && printf '<!doctype html><title>SERVER-CLI</title>opened by $BROWSER' > cli.html && (python3 -m http.server {port} --bind 127.0.0.1 &)\r"
            );
            log(&format!("the server serves `SERVER` on 127.0.0.1:{port}"));
            task = app.update(pc, Message::TermInput(id, cmd.into_bytes()));
            true
        }
        RStep::ExpectText(want, ms) => {
            let got = term_text(app);
            if got.contains(want) {
                sc.check(true, &format!("the server's terminal shows {want:?}"));
                true
            } else if el > Duration::from_millis(ms) {
                let tail: String = got.chars().rev().take(400).collect::<Vec<_>>().into_iter().rev().collect();
                sc.check(false, &format!("timeout: terminal without {want:?}: …{tail}"));
                true
            } else {
                false
            }
        }
        RStep::OpenTab => {
            let url = tab_url();
            log(&format!("open {url} in a 공용 tab of the server"));
            // No session is selected (a fresh data dir): "open" needs one, so add the 공용 tab
            // and create its view as showing it would.
            app.add_browser_tab_quietly("", true, url, None);
            if let Some(id) = app.global_browsers.last().map(|b| b.id) {
                app.sync_browsers(pc, vec![id]);
            }
            true
        }
        RStep::ExpectTitle(want, ms) => {
            let url = tab_url();
            let title = app
                .global_browsers
                .iter()
                .rev()
                .find(|b| b.url_input.starts_with(&url) || b.view.as_ref().is_some_and(|v| v.url().starts_with(&url)))
                .and_then(|b| b.view.as_ref())
                .map(|v| v.title())
                .unwrap_or_default();
            if title == want {
                sc.check(true, &format!("{url} in the server's tab is the server's page ({title:?})"));
                true
            } else if el > Duration::from_millis(ms) {
                let tabs: Vec<String> = app
                    .global_browsers
                    .iter()
                    .map(|b| {
                        format!(
                            "tab {} input={:?} view={:?} error={:?}",
                            b.id,
                            b.url_input,
                            b.view.as_ref().map(|v| (v.url(), v.title(), v.is_loading(), v.is_created())),
                            b.error
                        )
                    })
                    .collect();
                sc.check(
                    false,
                    &format!(
                        "timeout: {url} shows {title:?}, want {want:?}; {tabs:?}; proxy {:?}",
                        app.remote_proxy_stats()
                    ),
                );
                true
            } else {
                false
            }
        }
        RStep::ExpectBadge => {
            let route = app.page_route(&tab_url());
            sc.check(
                route == Some(("localhost".into(), Route::Server)),
                &format!("badge: localhost went through the server ({route:?})"),
            );
            let other = app.page_route("https://example.com/");
            sc.check(
                matches!(other, Some((_, Route::Local))),
                &format!("badge: other sites open from this PC ({other:?})"),
            );
            true
        }
        RStep::RouteChoice => {
            let _ = app.on_route("Jenkins.Corp".into(), true);
            let stored = app.ui.browser_routes.hosts.contains(&"jenkins.corp".to_owned());
            let routed = app.page_route("http://jenkins.corp/");
            sc.check(
                stored && routed == Some(("jenkins.corp".into(), Route::Server)),
                &format!("the badge's choice is stored and applies ({:?}, {routed:?})", app.ui.browser_routes),
            );
            let saved = std::fs::read_to_string(&app.ui_file).unwrap_or_default();
            sc.check(saved.contains("jenkins.corp"), "the route host is in the server's ui.json");
            let _ = app.on_route("jenkins.corp".into(), false);
            let routed = app.page_route("http://jenkins.corp/");
            sc.check(
                app.ui.browser_routes.hosts.is_empty() && matches!(routed, Some((_, Route::Local))),
                &format!("choosing this PC removes it again ({routed:?})"),
            );
            true
        }
        RStep::ExpectPortsOpen => {
            sc.check(app.remote_ready() && !app.target.local, "the server's running ports are openable in its tabs");
            true
        }
        RStep::BrowserCli => {
            let id = TERM.lock().unwrap().clone();
            let cmd = format!("\"$BROWSER\" {}cli.html; echo OPEN_EXIT=$?\r", tab_url());
            log(&format!("run in the server's terminal: {}", cmd.trim_end()));
            task = app.update(pc, Message::TermInput(id, cmd.into_bytes()));
            true
        }
        RStep::ExpectCliTab(ms) => {
            let url = format!("{}cli.html", tab_url());
            // A fresh data dir has no session: the tab is added without showing it, so create
            // its view as showing it would.
            let id = app.global_browsers.iter().rev().find(|b| b.url_input == url).map(|b| b.id);
            if let Some(id) = id {
                app.sync_browsers(pc, vec![id]);
            }
            let title = id
                .and_then(|id| app.global_browsers.iter().find(|b| b.id == id))
                .and_then(|b| b.view.as_ref())
                .map(|v| v.title())
                .unwrap_or_default();
            if title == "SERVER-CLI" {
                sc.check(true, &format!("$BROWSER opened {url} in a tab of the server ({title:?})"));
                true
            } else if el > Duration::from_millis(ms) {
                let tabs: Vec<&str> = app.global_browsers.iter().map(|b| b.url_input.as_str()).collect();
                sc.check(false, &format!("timeout: no tab of {url} with the server's page ({title:?}, tabs {tabs:?})"));
                true
            } else {
                false
            }
        }
        RStep::MakeSession => {
            let Some(c) = app.online() else {
                sc.check(false, "not connected: no session made");
                return (true, task);
            };
            task = Task::perform(
                async move {
                    let r = c
                        .create_session(meninx_client::NewSession {
                            provider: "shell".into(),
                            account: None,
                            configuration: "default".into(),
                            repos: Vec::new(),
                            originals: Vec::new(),
                            work_paths: Vec::new(),
                            refresh_base: false,
                            bases: Default::default(),
                            background: false,
                            title: "rbrowser".into(),
                            start: true,
                            cols: 100,
                            rows: 30,
                        })
                        .await;
                    log(&format!("session for the badge: {:?}", r.as_ref().map(|(s, _)| s.id.as_str().to_owned())));
                },
                |_| (),
            )
            .discard();
            true
        }
        RStep::WaitSession(ms) => match app.sessions.iter().find(|l| l.info.title == "rbrowser") {
            Some(l) => {
                let id = l.info.id.as_str().to_owned();
                *SESSION.lock().unwrap() = id.clone();
                sc.check(true, &format!("session {id} of the server"));
                pc.prefs.detail_collapsed = false;
                // A wide detail pane, so the screenshots show the address field as used.
                pc.prefs.split_ratio = 0.3;
                task = app.update(pc, Message::Select(id));
                true
            }
            None if el > Duration::from_millis(ms) => {
                sc.check(false, "timeout: no session `rbrowser`");
                true
            }
            None => false,
        },
        RStep::OpenSessionTab(url) => {
            let url = url.map(str::to_owned).unwrap_or_else(tab_url);
            let sid = SESSION.lock().unwrap().clone();
            log(&format!("open {url} in a tab of session {sid}"));
            task = app.open_browser(pc, Some(sid), false, url);
            true
        }
        RStep::ExpectSessionTitle(want, ms) => {
            let title = newest_tab(app).and_then(|b| b.view.as_ref()).map(|v| v.title()).unwrap_or_default();
            if title == want {
                sc.check(true, &format!("the session's tab shows {title:?}"));
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(false, &format!("timeout: the session's tab shows {title:?}, want {want:?}"));
                true
            } else {
                false
            }
        }
        RStep::ExpectHint(host, ms) => {
            let hint = newest_tab(app).and_then(|b| b.route_hint.clone());
            if hint.as_deref() == Some(host) {
                sc.check(true, &format!("banner: {host} failed from this PC, the server's route is suggested"));
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(false, &format!("timeout: no suggestion for {host} ({hint:?}; see the load error in the log)"));
                true
            } else {
                false
            }
        }
        RStep::BannerRoute(host) => {
            task = app.update(pc, Message::Browser(crate::browser::BrowserMsg::Route {
                host: host.to_owned(),
                server: true,
            }));
            let routed = app.page_route(&format!("http://{host}/"));
            let hint = newest_tab(app).and_then(|b| b.route_hint.clone());
            sc.check(
                hint.is_none() && matches!(routed, Some((_, Route::Server))) && app.ui.browser_routes.hosts.contains(&host.to_owned()),
                &format!("banner's 서버를 거쳐 열기: stored and applied, banner gone ({routed:?}, {hint:?})"),
            );
            let _ = app.on_route(host.to_owned(), false);
            true
        }
        RStep::Popover(open) => {
            let id = newest_tab(app).map(|b| b.id);
            task = app.update(pc, Message::Browser(crate::browser::BrowserMsg::RouteMenu(id.filter(|_| open))));
            true
        }
        RStep::SettingsOpen => {
            use crate::ui_state::{ServerEntry, ServerPref};
            pc.prefs.servers.push(ServerEntry {
                id: STAND_IN.into(),
                name: "stand-in".into(),
                pref: ServerPref::Exec {
                    via: "wsl".into(),
                    host: "Ubuntu".into(),
                    command: String::new(),
                    windows: false,
                },
                auto_connect: false,
            });
            // The server dialog is the app's (`pc_dialogs.rs`): driven on `pc` directly.
            pc.open_server_form(STAND_IN.into(), Default::default());
            let _ = pc.on_server_form(Message::ServerFormBrowser);
            for (input, ok) in [("Jenkins.Corp", true), ("*.corp", true), ("a b", false)] {
                let _ = pc.on_server_form(Message::ServerFormRouteInput(input.into()));
                let _ = pc.on_server_form(Message::ServerFormRouteAdd);
                let (hosts, error) = match &pc.modal {
                    Some(crate::pc_dialogs::PcModal::Server(f)) => (f.routes.hosts.clone(), f.route_error.clone()),
                    _ => (Vec::new(), Some("no dialog".into())),
                };
                sc.check(
                    error.is_none() == ok,
                    &format!("settings: {input:?} {} ({hosts:?}, {error:?})", if ok { "added" } else { "refused" }),
                );
            }
            let _ = pc.on_server_form(Message::ServerFormRouteAll(true));
            true
        }
        RStep::SettingsClose => {
            pc.modal = None;
            pc.prefs.servers.retain(|e| e.id != STAND_IN);
            true
        }
        RStep::SetRoutes => {
            let routes = crate::ui_state::BrowserRoutes {
                all: false,
                hosts: vec!["*.corp".into()],
            };
            task = app.update(pc, Message::SetBrowserRoutes(app.server_id.clone(), routes));
            let routed = app.page_route("http://jenkins.corp/");
            sc.check(
                matches!(routed, Some((_, Route::Server))) && app.remote_proxy_stats().is_some(),
                &format!("routes saved from the settings apply to this server ({routed:?})"),
            );
            let _ = app.update(pc, Message::SetBrowserRoutes(app.server_id.clone(), Default::default()));
            true
        }
        RStep::Cleanup => {
            let id = TERM.lock().unwrap().clone();
            let stop = format!("pkill -f 'http.server {}'\r", *PORT.lock().unwrap());
            task = Task::batch([
                app.update(pc, Message::TermInput(id.clone(), stop.into_bytes())),
                app.update(pc, Message::UTerm(UTermMsg::Remove(id))),
            ]);
            true
        }
    };
    (next, task)
}
