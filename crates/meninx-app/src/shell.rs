//! Several servers in one window (`docs/multi-server.md`): the app's own state ([`Pc`], one)
//! and one [`App`] per server (Local first, then the list of `app.json`), all connected (unless
//! auto-connect is off), one shown.
//!
//! Every `App` message is tagged with its `App`'s serial, so replies reach the `App` that asked
//! also after a switch, and a rebuilt `App` (new serial) ignores the old one's. Each `App` gets the
//! [`Pc`] as context in `update` / `view`: what the app has once (its prefs, self-update, ssh's
//! questions, the servers' summaries) is never copied into a server. Web view events and
//! widget / preview requests are subscribed to once here and go to the `App` that owns the
//! view. Window and keyboard events reach only the shown `App` (its foreground subscriptions).

use iced::{Size, Subscription, Task, Widget as _, window};
use meninx_web::{ViewId, WebRuntime, WebViewEvent};

use crate::app::{App, Message, build_target};
use crate::i18n::tr;
use crate::notices::{ActionStyle, Notice, NoticeKey, Text};
use crate::old_server::OldServerMsg;
use crate::pc::Pc;
use crate::ui_state::{CloseAction, LOCAL_SERVER, ServerEntry, ServerPref};


/// A server's connection, for the server menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    /// Connecting or reconnecting.
    Connecting,
    /// Disconnected with a client (it retries, or the retry button does).
    Lost,
    /// No client: auto-connect is off, or the server was stopped.
    Off,
}

/// One line of the server menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBrief {
    pub id: String,
    pub name: String,
    /// `Local` or `ssh <host>`.
    pub detail: String,
    pub state: LinkState,
    /// Running agent sessions working / waiting for the user, and new answers not seen yet.
    pub working: usize,
    pub waiting: usize,
    pub fresh: usize,
    /// Agent questions of this server not answered yet (`App::approvals_asking`): their dialog
    /// shows only while this server is shown, so the other tabs and a toast tell the user.
    pub asking: usize,
    /// The running server is from another Meninx build: its row offers 서버 재시작.
    pub outdated: bool,
}

#[derive(Debug, Clone)]
pub enum ShellMsg {
    /// A message of the `App` with this serial.
    App(u64, Message),
    Web(WebViewEvent),
    /// A widget or preview page's request (`Message::Widget` / `Message::Preview`).
    Routed(Message),
    WindowOpened(window::Id),
    /// ssh's questions (`askpass_ui.rs`), from the broker.
    Ask(crate::askpass_ui::AskMsg),
    /// Read the self-update's status file (`self_update.rs`; while a run is going).
    UpdateTick,
}

struct Slot {
    serial: u64,
    /// The list entry (`None` for Local, or the one server of `MENINX_REMOTE`).
    entry: Option<ServerEntry>,
    app: App,
    /// Its agent questions as last seen (`asking_toasts`).
    asking: usize,
}

pub struct Shell {
    /// The app's own state: one, whichever server is shown.
    pc: Pc,
    /// Local first, then the list's order.
    slots: Vec<Slot>,
    /// The shown one.
    cur: usize,
    next_serial: u64,
    /// `MENINX_REMOTE`: that server alone; the list is not used.
    single: bool,
    /// The server list the slots were last built from (`reconcile` follows `pc.prefs.servers`).
    built: Vec<ServerEntry>,
}

impl Shell {
    pub fn boot(data_dir: std::path::PathBuf, runtime: WebRuntime, remote: Option<String>) -> (Self, Task<ShellMsg>) {
        crate::widgets_ui::install();
        crate::previews_ui::install();
        // Self-update: a run that started this app learns it came up.
        crate::self_update::confirm_started(&data_dir);
        crate::connections::init(&data_dir);
        let pc = Pc::load(data_dir, runtime);
        // ssh asks the user through the app (`docs/ssh-askpass.md`); the server binary is the
        // helper. Without it ssh stays in BatchMode.
        match meninx_client::LocalChild::find().map(|l| meninx_client::askpass::start(l.program)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("askpass broker: {e}"),
            Err(e) => tracing::warn!("askpass helper: {e}"),
        }
        let mut shell = Self {
            pc,
            slots: Vec::new(),
            cur: 0,
            next_serial: 0,
            single: remote.is_some(),
            built: Vec::new(),
        };
        if let Some(r) = &remote {
            let target = build_target(&ServerPref::Local, Some(r));
            let name = target.remote.clone();
            let slot = shell.new_slot(None, (LOCAL_SERVER.into(), name), target, true);
            shell.slots.push(slot);
        } else {
            let local = build_target(&ServerPref::Local, None);
            let slot = shell.new_slot(None, (LOCAL_SERVER.into(), tr::conn_local()), local, true);
            shell.slots.push(slot);
            let current = shell.pc.prefs.current_server.clone();
            shell.built = shell.pc.prefs.servers.clone();
            for e in shell.built.clone() {
                let connect = e.auto_connect || e.id == current;
                let target = build_target(&e.pref, None);
                let slot = shell.new_slot(Some(e.clone()), (e.id.clone(), e.name.clone()), target, connect);
                shell.slots.push(slot);
            }
            shell.cur = shell.index_of(&current).unwrap_or(0);
        }
        shell.mark_shown();
        shell.refresh_briefs();
        // The app window (a daemon opens none by itself, frameless like the detail window);
        // closing it is handled by the shown `App`.
        let (_, open) = window::open(crate::frame::frameless(window::Settings {
            size: Size::new(1440.0, 880.0),
            min_size: Some(Size::new(640.0, 400.0)),
            exit_on_close_request: false,
            ..window::Settings::default()
        }));
        (shell, open.map(ShellMsg::WindowOpened))
    }

    fn new_slot(&mut self, entry: Option<ServerEntry>, server: (String, String), target: crate::app::Target, connect: bool) -> Slot {
        let mut app = App::start(&self.pc, server, target, connect);
        // Local's has the window when another server is shown too (`reconcile`).
        if let Some(first) = self.slots.first() {
            take_window(&first.app, &mut app);
            app.focused = false;
        }
        self.next_serial += 1;
        Slot {
            serial: self.next_serial,
            entry,
            app,
            asking: 0,
        }
    }
    fn index_of(&self, id: &str) -> Option<usize> {
        self.slots.iter().position(|s| s.app.server_id == id)
    }

    fn owner(&self, view: ViewId) -> usize {
        self.slots
            .iter()
            .position(|s| s.app.owns_view(view))
            .unwrap_or(self.cur)
    }

    pub fn update(&mut self, m: ShellMsg) -> Task<ShellMsg> {
        match m {
            ShellMsg::WindowOpened(id) => {
                for s in &mut self.slots {
                    s.app.window = Some(id);
                }
                self.deliver(self.cur, Message::WindowOpened(Some(id)))
            }
            ShellMsg::Ask(m) => self.on_ask(m),
            ShellMsg::UpdateTick => {
                // This app's run swaps: it quits (the servers and their sessions stay).
                if self.pc.update.tick(&self.pc.data_dir) {
                    return iced::exit();
                }
                self.after_update()
            }
            ShellMsg::Web(ev) => {
                let k = self.owner(ev.view);
                self.deliver(k, Message::Web(ev))
            }
            ShellMsg::Routed(msg) => {
                let view = match &msg {
                    Message::Widget(crate::widgets_ui::WidgetMsg::Request(req, _))
                    | Message::Preview(crate::previews_ui::PreviewMsg::Request(req, _)) => req.view,
                    _ => None,
                };
                let k = view.map_or(self.cur, |v| self.owner(v));
                self.deliver(k, msg)
            }
            ShellMsg::App(serial, msg) => {
                // A rebuilt or removed server's late reply.
                let Some(k) = self.slots.iter().position(|s| s.serial == serial) else {
                    return Task::none();
                };
                match &msg {
                    Message::Askpass(m) => return self.on_ask(m.clone()),
                    // The window's focus is every server's (only the shown `App` hears it): a
                    // background server's agent notice flashes the taskbar only while unfocused.
                    Message::WindowFocus(w, on) => {
                        for (i, s) in self.slots.iter_mut().enumerate() {
                            if i != k && s.app.window == Some(*w) {
                                s.app.focused = *on;
                            }
                        }
                    }
                    Message::PickServer(id) if !self.single => {
                        let close = self.deliver(k, Message::ServerMenu(false));
                        let Some(j) = self.index_of(id) else { return close };
                        return Task::batch([close, self.switch_to(j)]);
                    }
                    Message::ServerRetry(id) if *id != self.slots[k].app.server_id => {
                        let close = self.deliver(k, Message::ServerMenu(false));
                        let Some(j) = self.index_of(id) else { return close };
                        return Task::batch([close, self.deliver(j, Message::Retry)]);
                    }
                    // Settings -> servers: stop another server (its `App` has the client).
                    Message::ShutdownServer(id) if *id != self.slots[k].app.server_id => {
                        let Some(j) = self.index_of(id) else {
                            let r = Err(meninx_client::ProtoError::new("disconnected"));
                            return self.deliver(k, Message::ServerStopped(id.clone(), r));
                        };
                        return self.deliver(j, msg);
                    }
                    // Settings -> servers: another server's browser routes live in its `App`.
                    Message::SetBrowserRoutes(id, _) if *id != self.slots[k].app.server_id => {
                        let Some(j) = self.index_of(id) else { return Task::none() };
                        return self.deliver(j, msg);
                    }
                    // Settings -> servers: restart another (outdated) server in its `App`.
                    Message::OldServer(OldServerMsg::Restart(id)) if *id != self.slots[k].app.server_id => {
                        let Some(j) = self.index_of(id) else {
                            let r = Err(tr::server_state_off());
                            return self.deliver(k, Message::OldServer(OldServerMsg::Stopped(id.clone(), r)));
                        };
                        return self.deliver(j, msg);
                    }
                    // The shown `App`'s stop / restart dialog waits for another server's result.
                    Message::ServerStopped(..) | Message::OldServer(OldServerMsg::Stopped(..)) if k != self.cur => {
                        let here = self.deliver(k, msg.clone());
                        return Task::batch([here, self.deliver(self.cur, msg)]);
                    }
                    Message::WindowCloseRequest(w)
                        if k == self.cur && k != 0 && self.slots[k].app.window == Some(*w) =>
                    {
                        // Local's running sessions: its question (or stop) needs it shown.
                        let local = &self.slots[0].app;
                        let running = local.target.local
                            && local.connected()
                            && local.sessions.iter().any(|l| l.state.is_alive());
                        if running && self.pc.prefs.on_close != CloseAction::Keep {
                            let shown = self.switch_to(0);
                            return Task::batch([shown, self.deliver(0, msg)]);
                        }
                    }
                    _ => {}
                }
                self.deliver(k, msg)
            }
        }
    }

    fn on_ask(&mut self, m: crate::askpass_ui::AskMsg) -> Task<ShellMsg> {
        self.pc.ask.update(m).map(ShellMsg::Ask)
    }

    /// The server names of connection `who` (`ssh <host>`), else `who` (a server being added).
    fn server_of(&self, who: &str) -> String {
        let names: Vec<String> = self
            .slots
            .iter()
            .filter(|s| s.app.target.remote == who)
            .map(|s| s.app.display_name())
            .collect();
        if names.is_empty() {
            who.to_owned()
        } else {
            format!("{} ({who})", names.join(", "))
        }
    }

    /// Run `msg` in `App` `k`, then share what it changed (globals, the list, the shown one).
    fn deliver(&mut self, k: usize, msg: Message) -> Task<ShellMsg> {
        let serial = self.slots[k].serial;
        let task = self.slots[k].app.update(&mut self.pc, msg).map(move |m| ShellMsg::App(serial, m));
        let after = self.after_update();
        Task::batch([task, after])
    }

    /// After a message: save the PC's prefs when they changed, follow the server list and the
    /// shown server they name, refresh the servers' summaries.
    fn after_update(&mut self) -> Task<ShellMsg> {
        let mut tasks = Vec::new();
        self.pc.save_if_changed();
        if !self.single {
            if self.pc.prefs.servers != self.built {
                tasks.push(self.reconcile());
            }
            if self.pc.prefs.current_server != self.slots[self.cur].app.server_id {
                let j = self.index_of(&self.pc.prefs.current_server).unwrap_or(0);
                tasks.push(self.switch_to(j));
            }
        }
        self.asking_toasts();
        self.refresh_briefs();
        Task::batch(tasks)
    }

    /// A server that is not shown asks the user (an approval, a widget's registration): its
    /// dialog waits until it is shown, so the shown `App` gets a toast with 전환. The toast goes
    /// when the questions are answered or that server is shown.
    fn asking_toasts(&mut self) {
        for i in 0..self.slots.len() {
            let now = self.slots[i].app.approvals_asking();
            let before = std::mem::replace(&mut self.slots[i].asking, now);
            let key = asking_key(&self.slots[i].app.server_id);
            if i == self.cur || now == 0 {
                if before > 0 {
                    for s in &mut self.slots {
                        s.app.notices.remove_key(&key);
                    }
                }
                continue;
            }
            if now > before {
                let (id, name) = (self.slots[i].app.server_id.clone(), self.slots[i].app.display_name());
                let n = now as i64;
                let notice = Notice::warning(Text::tr(move || tr::server_asking_toast(&name, n)))
                    .key(key)
                    .action(Text::tr(tr::server_asking_switch), Message::GoServer(id), ActionStyle::Primary)
                    .toast();
                crate::script::log(&format!("server {} asks ({now}): toast", self.slots[i].app.server_id));
                self.slots[self.cur].app.notify(notice);
            }
        }
    }

    fn mark_shown(&mut self) {
        for (i, s) in self.slots.iter_mut().enumerate() {
            s.app.shown = i == self.cur;
        }
    }

    fn refresh_briefs(&mut self) {
        let briefs: Vec<ServerBrief> = self.slots.iter().map(|s| s.app.brief()).collect();
        if self.pc.servers != briefs {
            self.pc.servers = briefs;
            // No question any more: the next one starts bright.
            if !self.pc.others_asking(&self.slots[self.cur].app.server_id) {
                self.pc.blink_dim = false;
            }
        }
    }

    /// Show `App` `k`: the old one hides its views and hands over the app window and the detail
    /// window (kept open: it now shows the new one's items), the new one is connected if it was
    /// not.
    fn switch_to(&mut self, k: usize) -> Task<ShellMsg> {
        if k == self.cur || k >= self.slots.len() {
            return Task::none();
        }
        let old = self.cur;
        let focused = self.slots[old].app.focused;
        let (so, sk) = (self.slots[old].serial, self.slots[k].serial);
        let (from, to) = if old < k {
            let (a, b) = self.slots.split_at_mut(k);
            (&mut a[old].app, &mut b[0].app)
        } else {
            let (a, b) = self.slots.split_at_mut(old);
            (&mut b[0].app, &mut a[k].app)
        };
        from.hand_detail_window(to);
        let hidden = from.suspend(&mut self.pc).map(move |m| ShellMsg::App(so, m));
        take_window(from, to);
        to.focused = focused;
        crate::script::log(&format!("show server {}", to.server_id));
        if to.link.is_none() && to.target.transport.is_ok() {
            to.connect();
        }
        let shown = to.resume(&mut self.pc).map(move |m| ShellMsg::App(sk, m));
        self.cur = k;
        self.mark_shown();
        if !self.single {
            self.pc.prefs.current_server = self.slots[k].app.server_id.clone();
            self.pc.save_if_changed();
        }
        // Its questions are on screen now: its toast goes.
        self.asking_toasts();
        self.refresh_briefs();
        Task::batch([hidden, shown])
    }

    /// Follow the server list: start `App`s for new entries, rebuild changed ones, drop
    /// removed ones (their sessions keep running on their servers), keep the list's order.
    fn reconcile(&mut self) -> Task<ShellMsg> {
        if self.single {
            return Task::none();
        }
        let want = self.pc.prefs.servers.clone();
        self.built = want.clone();
        let mut tasks = Vec::new();
        // A removed shown server: Local is shown first.
        let cur_id = self.slots[self.cur].app.server_id.clone();
        if cur_id != LOCAL_SERVER && !want.iter().any(|e| e.id == cur_id) {
            tasks.push(self.switch_to(0));
        }
        if self.cur != 0 {
            let (a, b) = self.slots.split_at_mut(self.cur);
            take_window(&b[0].app, &mut a[0].app);
        }
        let cur_id = self.slots[self.cur].app.server_id.clone();
        let mut old: Vec<Slot> = self.slots.drain(1..).collect();
        for e in &want {
            match old.iter().position(|s| s.app.server_id == e.id) {
                Some(p) if old[p].entry.as_ref().is_some_and(|x| x.pref == e.pref) => {
                    let mut s = old.remove(p);
                    s.app.server_name = e.name.clone();
                    let turned_on = e.auto_connect && !s.entry.as_ref().is_some_and(|x| x.auto_connect);
                    if turned_on && s.app.link.is_none() && s.app.target.transport.is_ok() {
                        s.app.connect();
                    }
                    s.entry = Some(e.clone());
                    self.slots.push(s);
                }
                found => {
                    // New, or another host / command: a new `App` (the old one is dropped,
                    // which disconnects it).
                    let mut was = found.map(|p| old.remove(p));
                    let shown = e.id == cur_id;
                    let connect = e.auto_connect || shown;
                    let target = build_target(&e.pref, None);
                    let mut s = self.new_slot(Some(e.clone()), (e.id.clone(), e.name.clone()), target, connect);
                    if shown && let Some(w) = &mut was {
                        w.app.hand_detail_window(&mut s.app);
                        let serial = w.serial;
                        tasks.push(w.app.suspend(&mut self.pc).map(move |m| ShellMsg::App(serial, m)));
                    }
                    if let Some(w) = &was {
                        take_window(&w.app, &mut s.app);
                        s.app.focused = w.app.focused;
                    }
                    let serial = s.serial;
                    self.slots.push(s);
                    if shown {
                        let app = &mut self.slots.last_mut().expect("pushed").app;
                        tasks.push(app.resume(&mut self.pc).map(move |m| ShellMsg::App(serial, m)));
                    }
                }
            }
        }
        // `old` now holds removed servers: dropped here.
        drop(old);
        self.cur = self.index_of(&cur_id).unwrap_or(0);
        self.mark_shown();
        self.refresh_briefs();
        Task::batch(tasks)
    }

    pub fn view(&self, window: window::Id) -> iced::Element<'_, ShellMsg> {
        let s = &self.slots[self.cur];
        let serial = s.serial;
        let view = s.app.view_window(&self.pc, window).map(move |m| ShellMsg::App(serial, m));
        // ssh's question over the app window (not the detail window).
        if s.app.window == Some(window)
            && let Some(ask) = self.pc.ask.view(|who| self.server_of(who))
        {
            return iced::widget::stack![view, ask.map(ShellMsg::Ask)].boxed();
        }
        view.boxed()
    }

    pub fn title(&self, window: window::Id) -> String {
        self.slots[self.cur].app.title(window)
    }

    pub fn theme(&self, window: window::Id) -> iced::Theme {
        self.slots[self.cur].app.theme(window)
    }

    pub fn subscription(&self) -> Subscription<ShellMsg> {
        let mut subs = vec![
            meninx_web::events().map(ShellMsg::Web),
            crate::widgets_ui::subscription().map(ShellMsg::Routed),
            crate::previews_ui::subscription().map(ShellMsg::Routed),
            crate::askpass_ui::subscription().map(ShellMsg::Ask),
        ];
        if self.pc.update.polling() {
            subs.push(iced::time::every(crate::self_update::POLL).map(|_| ShellMsg::UpdateTick));
        }
        for (i, s) in self.slots.iter().enumerate() {
            subs.push(
                s.app
                    .subscription(&self.pc, i == self.cur)
                    .with(s.serial)
                    .map(|(serial, m)| ShellMsg::App(serial, m)),
            );
        }
        Subscription::batch(subs)
    }
}

/// The key of server `id`'s "asks the user" toast.
fn asking_key(id: &str) -> NoticeKey {
    NoticeKey::Other(format!("server-asking:{id}"))
}

/// The window as `from` has it (id, size, maximised / minimised, modifiers).
fn take_window(from: &App, to: &mut App) {
    to.window = from.window;
    to.window_size = from.window_size;
    to.window_maximized = from.window_maximized;
    to.window_minimized = from.window_minimized;
    to.modifiers = from.modifiers;
}
