//! The app's own dialogs and the title bar's server menu (`docs/multi-server.md`): what they
//! do concerns the app or a server picked in them, not the shown one, so they are [`Pc`]'s and
//! the shell handles their messages ([`Shell::on_pc_msg`]); a server's part of the work (stop
//! it, retry, its browser routes) goes to that server's `ServerApp`.
//!
//! - 빌드 후 재시작 (self-update) confirmation (`self_update.rs`);
//! - closing the window while Local's sessions run (keep them or stop Local);
//! - adding / editing a server (settings -> 이 PC), with its connection check;
//! - stopping a server (settings -> 이 PC);
//!
//! and the rest of settings -> 이 PC (language, fonts, what closing the window does).

use iced::widget::{button, checkbox, column, row, space, text};
use iced::{Element, Fill, Task, Widget as _};

use crate::app::{CloseForm, Message, STOP_SLOW_AFTER, StopServerForm};
use crate::i18n::{self, tr};
use crate::pc::Pc;
use crate::old_server::OldServerMsg;
use crate::server_menu::{Fix, ServerForm, ServerTest, check_server, next_test, server_dialog};
use crate::shell::{LinkState, Shell, ShellMsg};
use crate::style;
use crate::ui_state::{CloseAction, LOCAL_SERVER, ServerEntry, new_server_id};
use crate::view::error_box;

type El<'a> = Element<'a, Message>;

/// A dialog of the app (`Pc::modal`), over whichever server is shown.
pub enum PcModal {
    /// 빌드 후 재시작: confirm the run.
    SelfUpdate,
    /// The window is closed while Local's sessions run.
    Close(CloseForm),
    /// Add (`id` empty) or edit a server.
    Server(Box<ServerForm>),
    /// Stop a connected server.
    StopServer(StopServerForm),
}

impl PcModal {
    fn busy(&self) -> bool {
        match self {
            PcModal::Close(f) => f.busy,
            PcModal::StopServer(f) => f.busy && !f.slow,
            PcModal::SelfUpdate | PcModal::Server(_) => false,
        }
    }
}

impl Shell {
    /// The app's messages (its dialogs, the server menu, self-update, the window's close):
    /// handled here; any other comes back to go to a `ServerApp`.
    #[allow(clippy::result_large_err, reason = "the message comes back as it was, to go to a server")]
    pub(crate) fn on_pc_msg(&mut self, m: Message) -> Result<Task<ShellMsg>, Message> {
        let pc = &mut self.pc;
        match m {
            Message::Update(m) => pc.on_update(m),
            Message::CloseModal if pc.modal.is_some() => {
                if !pc.modal.as_ref().is_some_and(PcModal::busy) {
                    pc.modal = None;
                }
            }
            // The title bar's server menu.
            Message::ServerMenu(open) => pc.server_menu = open,
            // A late step after the questions ended stays bright.
            Message::Blink => pc.blink_dim = !pc.blink_dim && pc.others_asking(),
            Message::PickServer(id) | Message::GoServer(id) => {
                pc.server_menu = false;
                return Ok(match self.index_of(&id) {
                    Some(k) if !self.single => self.switch_to(k),
                    _ => Task::none(),
                });
            }
            Message::ServerRetry(id) => {
                pc.server_menu = false;
                let Some(k) = self.index_of(&id) else { return Ok(Task::none()) };
                return Ok(self.deliver(k, Message::Retry));
            }
            Message::ServerManage => {
                pc.server_menu = false;
                return Ok(self.deliver(self.cur, Message::SettingsTab(crate::ui_state::SettingsTab::Pc)));
            }
            // Settings -> 이 PC: the server list.
            Message::ServerRemove(id) => {
                crate::script::log(&format!("server list: remove {id}"));
                pc.prefs.servers.retain(|e| e.id != id);
                if pc.prefs.current_server == id {
                    pc.prefs.current_server = LOCAL_SERVER.to_owned();
                }
            }
            Message::ServerAutoConnect(id, on) => {
                if let Some(e) = pc.prefs.servers.iter_mut().find(|e| e.id == id) {
                    e.auto_connect = on;
                }
            }
            Message::ServerEdit(None) => {
                if matches!(pc.modal, Some(PcModal::Server(_))) {
                    pc.modal = None;
                }
            }
            Message::ServerEdit(Some(id)) => return Ok(self.open_server_form(id)),
            Message::ServerTested(n, t, windows) => {
                if let Some(PcModal::Server(f)) = &mut pc.modal
                    && f.test.run() == Some(n)
                {
                    f.test = t;
                    // The host's OS, saved with the entry: an empty server command follows it.
                    if let Some(w) = windows {
                        f.windows = w;
                    }
                }
            }
            m @ (Message::SettingsSshName(_)
            | Message::SettingsSshHost(_)
            | Message::SettingsSshCommand(_)
            | Message::ServerFormVia(_)
            | Message::ServerFormAdvanced
            | Message::ServerFormAuto(_)
            | Message::ServerFormPassword(_)
            | Message::ServerFormSavePassword(_)
            | Message::ServerFormBrowser
            | Message::ServerFormRouteInput(_)
            | Message::ServerFormRouteAdd
            | Message::ServerFormRouteRemove(_)
            | Message::ServerFormRouteAll(_)
            | Message::ServerTest
            | Message::ServerInstall
            | Message::SettingsApplyServer) => {
                let t = pc.on_server_form(m).map(ShellMsg::Pc);
                // A password to save on this PC goes to Local's daemon.
                let store = self.pc.ask.take_store();
                return Ok(if store.is_empty() { t } else { Task::batch([t, self.store_ssh_secrets(store)]) });
            }
            Message::SetBrowserRoutes(id, routes) => return Ok(self.set_routes(id, routes)),
            // Settings -> 이 PC: stop a server (its `ServerApp` has the client).
            Message::AskStopServer(id) => {
                if let Some(b) = pc.servers.iter().find(|b| b.id == id && b.state == LinkState::Connected) {
                    pc.modal = Some(PcModal::StopServer(StopServerForm {
                        server: id,
                        name: b.name.clone(),
                        ..Default::default()
                    }));
                }
            }
            Message::StopServerConfirm => {
                let Some(PcModal::StopServer(f)) = &mut pc.modal else {
                    return Ok(Task::none());
                };
                f.busy = true;
                f.slow = false;
                f.error = None;
                f.attempt += 1;
                let (id, attempt) = (f.server.clone(), f.attempt);
                // No answer for a while (a session that cannot be stopped, a hung server):
                // the dialog then offers 강제 종료.
                let slow = Task::perform(tokio::time::sleep(STOP_SLOW_AFTER), {
                    let id = id.clone();
                    move |()| ShellMsg::Pc(Message::StopServerSlow(id.clone(), attempt))
                });
                return Ok(Task::batch([self.shutdown(id), slow]));
            }
            Message::StopServerSlow(id, attempt) => {
                if let Some(PcModal::StopServer(f)) = &mut pc.modal
                    && f.server == id
                    && f.attempt == attempt
                    && f.busy
                {
                    crate::script::log(&format!("server {id}: no answer to stop, offering force stop"));
                    f.slow = true;
                }
            }
            Message::StopServerForce => {
                let Some(PcModal::StopServer(f)) = &mut pc.modal else {
                    return Ok(Task::none());
                };
                f.busy = true;
                f.slow = false;
                f.error = None;
                let id = f.server.clone();
                return Ok(self.force_stop(id));
            }
            // Settings -> 이 PC.
            Message::SetLanguage(pref) => {
                // Every `view` reads the current language, so the switch is instant.
                pc.prefs.language = pref;
                let lang = meninx_i18n::apply(pref);
                crate::script::log(&format!("language {pref:?} -> {}", lang.code()));
            }
            Message::SetOnClose(a) => pc.prefs.on_close = a,
            Message::SetTabPlace(s) => {
                pc.prefs.tab_place.apply(s);
                crate::script::log(&format!("new tab placement: {:?}", pc.prefs.tab_place));
            }
            Message::SetFont(slot, name) => {
                pc.prefs.fonts.set(slot, &name);
                let name = pc.prefs.fonts.get(slot).to_owned();
                match slot {
                    // iced's default font is fixed at start: applied by the next start.
                    crate::ui_state::FontSlot::Ui => {}
                    crate::ui_state::FontSlot::Code => meninx_views::theme::set_code_font(&name),
                    crate::ui_state::FontSlot::Terminal => pc.apply_terminal_font(),
                }
            }
            // Fixed for the run (`meninx_web::set_windowed` at start): saved now, applied by the
            // next start; ignored while `MENINX_BROWSER_WINDOWED` fixes the mode.
            Message::SetBrowserMode(mode) => {
                if pc.env_windowed.is_none() {
                    pc.prefs.browser_mode = Some(mode);
                }
                crate::script::log(&format!(
                    "browser mode setting {:?} (in effect {}, env {:?})",
                    pc.prefs.browser_mode,
                    if pc.boot_windowed { "windowed" } else { "offscreen" },
                    pc.env_windowed
                ));
            }
            // The window's close.
            Message::CloseRequested => return Ok(self.on_close_requested()),
            Message::CloseRemember(v) => {
                if let Some(PcModal::Close(f)) = &mut pc.modal {
                    f.remember = v;
                }
            }
            Message::CloseKeep => {
                if let Some(PcModal::Close(f)) = &pc.modal
                    && f.remember
                {
                    pc.prefs.on_close = CloseAction::Keep;
                }
                return Ok(self.exit());
            }
            Message::CloseStop => {
                let remember = matches!(&pc.modal, Some(PcModal::Close(f)) if f.remember);
                if remember {
                    pc.prefs.on_close = CloseAction::Stop;
                }
                return Ok(self.close_stopping());
            }
            m => return Err(m),
        }
        Ok(Task::none())
    }

    /// A server's stop finished (`Message::ServerStopped`, from its `ServerApp`): the stop dialog or
    /// the closing window's.
    pub(crate) fn on_server_stopped(&mut self, id: &str, r: &Result<(), meninx_client::ProtoError>) -> Task<ShellMsg> {
        match &mut self.pc.modal {
            Some(PcModal::StopServer(f)) if f.server == id => match r {
                Ok(()) => self.pc.modal = None,
                Err(e) => {
                    f.busy = false;
                    f.error = Some(i18n::proto_error(e));
                }
            },
            Some(PcModal::Close(f)) if id == LOCAL_SERVER => match r {
                Ok(()) => {
                    crate::script::log("closing: server stopped");
                    return self.exit();
                }
                Err(e) if e.id == "disconnected" => return self.exit(),
                Err(e) => {
                    f.busy = false;
                    f.error = Some(i18n::proto_error(e));
                }
            },
            _ => {}
        }
        Task::none()
    }

    /// Stop server `id` in its `ServerApp`: the reply is `Message::ServerStopped`.
    fn shutdown(&mut self, id: String) -> Task<ShellMsg> {
        match self.index_of(&id) {
            Some(k) => self.deliver(k, Message::ShutdownServer(id)),
            None => {
                let r = Err(meninx_client::ProtoError::new("disconnected"));
                self.on_server_stopped(&id, &r)
            }
        }
    }

    /// 강제 종료 of server `id` in its `ServerApp`: the reply is `Message::ServerStopped`.
    fn force_stop(&mut self, id: String) -> Task<ShellMsg> {
        match self.index_of(&id) {
            Some(k) => self.deliver(k, Message::ForceStopServer(id)),
            None => {
                let r = Err(meninx_client::ProtoError::new("disconnected"));
                self.on_server_stopped(&id, &r)
            }
        }
    }

    /// Local's sessions that run (the close dialog is about them).
    fn local_running(&self) -> usize {
        let Some(s) = self.slots.first() else { return 0 };
        let app = &s.app;
        if !(app.target.local && app.connected()) {
            return 0;
        }
        app.sessions.iter().filter(|l| l.state.is_alive()).count()
    }

    /// The app window's close: with Local's sessions running, ask (unless remembered) whether
    /// to keep them running in the background or stop Local.
    fn on_close_requested(&mut self) -> Task<ShellMsg> {
        if matches!(self.pc.modal, Some(PcModal::Close(_))) {
            return Task::none();
        }
        let running = self.local_running();
        let local = self.slots.first().is_some_and(|s| s.app.target.local && s.app.connected());
        crate::script::log(&format!(
            "close requested (local {local}, running {}, setting {:?})",
            running > 0,
            self.pc.prefs.on_close
        ));
        match self.pc.prefs.on_close {
            CloseAction::Ask if running > 0 => {
                self.pc.modal = Some(PcModal::Close(CloseForm::default()));
                Task::none()
            }
            CloseAction::Stop if local => {
                self.pc.modal = Some(PcModal::Close(CloseForm::default()));
                self.close_stopping()
            }
            // Keep (or nothing running): the daemon keeps running and exits by itself when
            // idle (no clients, no sessions) for its `--idle-exit` time.
            _ => self.exit(),
        }
    }

    /// 모두 종료: stop Local, then quit (`on_server_stopped`).
    fn close_stopping(&mut self) -> Task<ShellMsg> {
        if let Some(PcModal::Close(f)) = &mut self.pc.modal {
            f.busy = true;
            f.error = None;
        }
        self.shutdown(LOCAL_SERVER.to_owned())
    }

    /// Quit: the shown `ServerApp` saves and closes the windows (`ServerApp::exit_app`).
    fn exit(&mut self) -> Task<ShellMsg> {
        self.deliver(self.cur, Message::ExitApp)
    }

    /// The server dialog for `id` (`""`: a new one).
    fn open_server_form(&mut self, id: String) -> Task<ShellMsg> {
        // Its browser routes are the server's (its `ServerApp`'s UI state).
        let routes = match self.index_of(&id) {
            _ if id.is_empty() => Default::default(),
            Some(k) => self.slots[k].app.ui.browser_routes.clone(),
            None => crate::ui_state::ServerUi::load(&self.pc.data_dir, &id).browser_routes,
        };
        self.pc.open_server_form(id, routes);
        iced::widget::operation::focus(crate::app::SSH_HOST_ID)
    }

    /// Another server's browser routes (the server dialog saved them): its `ServerApp` keeps them.
    fn set_routes(&mut self, id: String, routes: crate::ui_state::BrowserRoutes) -> Task<ShellMsg> {
        if let Some(k) = self.index_of(&id) {
            return self.deliver(k, Message::SetBrowserRoutes(id, routes));
        }
        let file = crate::ui_state::ServerUi::file(&self.pc.data_dir, &id);
        let mut ui = crate::ui_state::ServerUi::load(&self.pc.data_dir, &id);
        ui.browser_routes = routes;
        ui.save_to(&file);
        Task::none()
    }

    /// The restart of an outdated server (settings -> 이 PC) runs in that server's `ServerApp`.
    pub(crate) fn restart_old(&mut self, k: usize, id: String) -> Task<ShellMsg> {
        match self.index_of(&id) {
            Some(j) => self.deliver(j, Message::OldServer(OldServerMsg::Restart(id))),
            None => {
                let r = Err(tr::server_state_off());
                self.deliver(k, Message::OldServer(OldServerMsg::Stopped(id, r)))
            }
        }
    }

    /// The app's dialog over the window, if one is open.
    pub(crate) fn pc_modal_layer(&self) -> El<'_> {
        let Some(modal) = &self.pc.modal else {
            return space().boxed();
        };
        let card = match modal {
            PcModal::SelfUpdate => self.pc.update_card(),
            PcModal::Server(f) => server_dialog(f),
            PcModal::StopServer(f) => stop_server_card(f),
            PcModal::Close(f) => close_card(f, self.local_running()),
        };
        crate::browser::dialog(card, Some(Message::CloseModal))
    }
}

fn stop_server_card(f: &StopServerForm) -> El<'_> {
    let mut c = column![
        text(tr::stop_server_title(&f.name)).size(18).font(style::bold()),
        text(tr::stop_server_body()).size(13).color(style::DIM),
    ]
    .spacing(10);
    if let Some(e) = &f.error {
        c = c.push(error_box(e));
    }
    if f.slow {
        c = c.push(text(tr::stop_server_slow()).size(13).color(style::AMBER).boxed());
    }
    // Waiting with no answer: the dialog may be closed (the stop goes on) or the server ended.
    let action = if f.slow {
        button(text(tr::stop_server_force()).size(13))
            .padding([6, 14])
            .style(style::danger)
            .on_press(Message::StopServerForce)
    } else {
        button(text(if f.busy { tr::stopping() } else { tr::stop_server_confirm() }).size(13))
            .padding([6, 14])
            .style(style::danger)
            .on_press_maybe((!f.busy).then_some(Message::StopServerConfirm))
    };
    let buttons = row![
        space().width(Fill),
        button(text(tr::cancel()).size(13))
            .padding([6, 14])
            .style(style::secondary)
            .on_press_maybe((!f.busy || f.slow).then_some(Message::CloseModal)),
        action,
    ]
    .spacing(8);
    c = c.push(buttons.boxed());
    c.width(460).boxed()
}

fn close_card(f: &CloseForm, running: usize) -> El<'_> {
    let mut c = column![
        text(tr::close_title()).size(18).font(style::bold()),
        text(tr::close_body(i18n::count(running))).size(13).color(style::DIM),
        checkbox(f.remember)
            .label(tr::close_remember())
            .on_toggle_maybe((!f.busy).then_some(Message::CloseRemember))
            .size(16)
            .text_size(13),
    ]
    .spacing(10);
    if let Some(e) = &f.error {
        c = c.push(error_box(e));
    }
    c = c.push(
        row![
            button(text(tr::cancel()).size(13))
                .padding([6, 14])
                .style(style::secondary)
                .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
            space().width(Fill),
            button(text(if f.busy { tr::stopping() } else { tr::close_stop() }).size(13))
                .padding([6, 14])
                .style(style::danger)
                .on_press_maybe((!f.busy).then_some(Message::CloseStop)),
            button(text(tr::close_keep()).size(13))
                .padding([6, 14])
                .style(style::primary)
                .on_press_maybe((!f.busy).then_some(Message::CloseKeep)),
        ]
        .spacing(8)
        .boxed(),
    );
    c.width(560).boxed()
}

impl Pc {
    /// Open the server dialog for `id` (`""`: a new one) with its browser routes.
    pub(crate) fn open_server_form(&mut self, id: String, routes: crate::ui_state::BrowserRoutes) {
        // Connection files may have changed since the start.
        crate::connections::reload();
        let entry = self.prefs.servers.iter().find(|e| e.id == id);
        let mut f = ServerForm::new(id, entry);
        f.browser = routes.all || !routes.hosts.is_empty();
        f.routes = routes;
        self.modal = Some(PcModal::Server(Box::new(f)));
    }

    /// The server dialog's own messages (it is open). Its tasks' messages (the check's result,
    /// the routes to keep) go to the shell (`ShellMsg::Pc`).
    pub(crate) fn on_server_form(&mut self, m: Message) -> Task<Message> {
        let pc = self;
        let Some(PcModal::Server(f)) = &mut pc.modal else {
            return Task::none();
        };
        match m {
            Message::SettingsSshName(v) => f.name = v,
            Message::SettingsSshHost(v) => {
                f.host = v;
                f.error = None;
                f.test = ServerTest::Idle;
                // Another host: its OS is found again by the check.
                f.windows = false;
            }
            Message::SettingsSshCommand(v) => {
                f.command = v;
                f.test = ServerTest::Idle;
            }
            Message::ServerFormVia(v) => {
                f.via = v;
                f.error = None;
                f.test = ServerTest::Idle;
                f.windows = false;
            }
            Message::ServerFormAdvanced => f.advanced = !f.advanced,
            Message::ServerFormAuto(on) => f.auto_connect = on,
            Message::ServerFormPassword(v) => f.password = v,
            Message::ServerFormSavePassword(on) => f.save_password = on,
            Message::ServerFormBrowser => f.browser = !f.browser,
            Message::ServerFormRouteInput(v) => {
                f.route_input = v;
                f.route_error = None;
            }
            Message::ServerFormRouteAdd => match crate::remote_browser::add_route(&mut f.routes, &f.route_input) {
                Ok(()) => {
                    f.route_input.clear();
                    f.route_error = None;
                }
                Err(e) => f.route_error = Some(e),
            },
            Message::ServerFormRouteRemove(i) => {
                if i < f.routes.hosts.len() {
                    f.routes.hosts.remove(i);
                }
            }
            Message::ServerFormRouteAll(on) => f.routes.all = on,
            Message::ServerTest | Message::ServerInstall => {
                let pref = match f.pref() {
                    Ok(p) => p,
                    Err(e) => {
                        f.error = Some(e);
                        return Task::none();
                    }
                };
                let n = next_test();
                let install = match (&m, &f.test) {
                    (Message::ServerInstall, ServerTest::Missing { platform, .. }) => {
                        Some((platform.clone(), Fix::Install))
                    }
                    (Message::ServerInstall, ServerTest::Differs { platform, incompatible, .. }) => {
                        Some((platform.clone(), if *incompatible { Fix::Restart } else { Fix::Install }))
                    }
                    // The installed build is kept; the restart lets the next connection start it.
                    (Message::ServerInstall, ServerTest::Stale { platform, .. }) => {
                        Some((platform.clone(), Fix::Restart))
                    }
                    (Message::ServerInstall, ServerTest::Respawned { platform, .. }) => {
                        Some((platform.clone(), Fix::StopApp))
                    }
                    (Message::ServerInstall, _) => return Task::none(),
                    _ => None,
                };
                f.test = if install.is_some() { ServerTest::Installing(n) } else { ServerTest::Running(n) };
                if let Some((who, value)) = f.use_password() {
                    pc.ask.push_store(crate::askpass_ui::Store::Save {
                        who,
                        prompt: meninx_client::askpass::PASSWORD_KEY.into(),
                        value,
                    });
                }
                return Task::perform(check_server(pref, install), move |(t, c)| Message::ServerTested(n, t, c));
            }
            Message::SettingsApplyServer => {
                let pref = match f.pref() {
                    Ok(p) => p,
                    Err(e) => {
                        f.error = Some(e);
                        return Task::none();
                    }
                };
                let name = match f.name.trim() {
                    "" => f.host.trim().to_owned(),
                    n => n.to_owned(),
                };
                let (id, auto_connect) = (f.id.clone(), f.auto_connect);
                if let Some((who, value)) = f.use_password() {
                    pc.ask.push_store(crate::askpass_ui::Store::Save {
                        who,
                        prompt: meninx_client::askpass::PASSWORD_KEY.into(),
                        value,
                    });
                }
                crate::script::log(&format!("server list: {id:?} = {name} {pref:?}"));
                // A text still in the add field counts when it is valid.
                let mut routes = f.routes.clone();
                let _ = crate::remote_browser::add_route(&mut routes, &f.route_input);
                pc.modal = None;
                if id.is_empty() {
                    let id = new_server_id(&name, &pc.prefs.servers);
                    pc.prefs.servers.push(ServerEntry {
                        id,
                        name,
                        pref,
                        auto_connect,
                    });
                    return Task::none();
                }
                if let Some(e) = pc.prefs.servers.iter_mut().find(|e| e.id == id) {
                    e.name = name;
                    e.pref = pref;
                    e.auto_connect = auto_connect;
                }
                return Task::done(Message::SetBrowserRoutes(id, routes));
            }
            _ => {}
        }
        Task::none()
    }
}
