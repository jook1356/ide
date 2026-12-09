//! Several servers in one window (`docs/multi-server.md`): the app's own state ([`Pc`], one)
//! and one [`ServerApp`] per server (Local first, then the list of `app.json`), all connected (unless
//! auto-connect is off), one shown.
//!
//! Every `ServerApp` message is tagged with its `ServerApp`'s serial, so replies reach the `ServerApp` that asked
//! also after a switch, and a rebuilt `ServerApp` (new serial) ignores the old one's. Each `ServerApp` gets the
//! [`Pc`] as context in `update` / `view`: what the app has once (its prefs, self-update, ssh's
//! questions, the servers' summaries) is never copied into a server. Web view events and
//! widget / canvas requests are subscribed to once here and go to the `ServerApp` that owns the
//! view. Window and keyboard events reach only the shown `ServerApp` (its foreground subscriptions).

use iced::{Size, Subscription, Task, window};
use meninx_web::{ViewId, WebRuntime, WebViewEvent};

use crate::app::{Conn, ServerApp, Message, build_target};
use crate::i18n::tr;
use crate::notices::{ActionStyle, Notice, NoticeKey, Text};
use crate::old_server::OldServerMsg;
use crate::pc::Pc;
use crate::ui_state::{LOCAL_SERVER, ServerEntry, ServerPref};


/// A server's connection, for the server menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    /// Connecting or reconnecting.
    Connecting,
    /// Disconnected with a client (it retries, or the retry button does).
    Lost,
    /// No client: auto-connect is off.
    Off,
    /// The server was stopped (`Conn::Stopped`): it stays off until the user starts it.
    Stopped,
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
    /// Agent questions of this server not answered yet (`ServerApp::approvals_asking`): their dialog
    /// shows only while this server is shown, so the other tabs and a toast tell the user.
    pub asking: usize,
    /// The running server is from another Meninx build: its row offers 서버 재시작.
    pub outdated: bool,
}

#[derive(Debug, Clone)]
pub enum ShellMsg {
    /// A message of the `ServerApp` with this serial.
    Server(u64, Message),
    Web(WebViewEvent),
    /// A widget or canvas page's request (`Message::Widget` / `Message::Canvas`).
    Routed(Message),
    WindowOpened(window::Id),
    /// The app window's HWND, for windowed browsers (`MENINX_BROWSER_WINDOWED`).
    AppHwnd(Option<isize>),
    /// ssh's questions (`askpass_ui.rs`), from the broker.
    Ask(crate::askpass_ui::AskMsg),
    /// Read the self-update's status file (`self_update.rs`; while a run is going).
    UpdateTick,
    /// Drop toasts whose time is over; turn the notice loaders.
    Expire,
    /// A message of the app's own (`pc_dialogs.rs`), from a task the shell started.
    Pc(Message),
}

pub(crate) struct Slot {
    pub(crate) serial: u64,
    /// The list entry (`None` for Local, or the one server of `MENINX_REMOTE`).
    entry: Option<ServerEntry>,
    pub(crate) app: ServerApp,
    /// Its agent questions as last seen (`asking_toasts`).
    asking: usize,
}

pub struct Shell {
    /// The app's own state: one, whichever server is shown.
    pub(crate) pc: Pc,
    /// Local first, then the list's order.
    pub(crate) slots: Vec<Slot>,
    /// The shown one.
    pub(crate) cur: usize,
    next_serial: u64,
    /// `MENINX_REMOTE`: that server alone; the list is not used.
    pub(crate) single: bool,
    /// The server list the slots were last built from (`reconcile` follows `pc.prefs.servers`).
    built: Vec<ServerEntry>,
}

impl Shell {
    pub fn boot(data_dir: std::path::PathBuf, runtime: WebRuntime, remote: Option<String>) -> (Self, Task<ShellMsg>) {
        crate::widgets_ui::install();
        crate::canvas_ui::install();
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
            shell.pc.env_remote = Some(name.clone());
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
        // closing it is handled by the shown `ServerApp`.
        let (_, open) = window::open(crate::frame::frameless(window::Settings {
            size: Size::new(1440.0, 880.0),
            min_size: Some(Size::new(640.0, 400.0)),
            exit_on_close_request: false,
            ..window::Settings::default()
        }));
        (shell, open.map(ShellMsg::WindowOpened))
    }

    fn new_slot(&mut self, entry: Option<ServerEntry>, server: (String, String), target: crate::app::Target, connect: bool) -> Slot {
        let mut app = ServerApp::start(&self.pc, server, target, connect);
        app.adopt_frames(&mut self.pc);
        self.next_serial += 1;
        Slot {
            serial: self.next_serial,
            entry,
            app,
            asking: 0,
        }
    }
    pub(crate) fn index_of(&self, id: &str) -> Option<usize> {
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
                self.pc.win.id = Some(id);
                let hwnd = window::run(id, crate::frame::hwnd_of).map(ShellMsg::AppHwnd);
                Task::batch([self.deliver(self.cur, Message::WindowOpened(Some(id))), hwnd])
            }
            ShellMsg::AppHwnd(hwnd) => {
                self.pc.win.hwnd = hwnd;
                // Tabs waiting for the parent of windowed browsers.
                let cur = self.cur;
                self.slots[cur].app.sync_web(&mut self.pc);
                Task::none()
            }
            ShellMsg::Ask(m) => self.on_ask(m),
            ShellMsg::Pc(m) => self.pc_msg(m),
            ShellMsg::Expire => {
                self.pc.notices.expire(std::time::Instant::now());
                Task::none()
            }
            ShellMsg::UpdateTick => {
                // This app's run swaps: it quits (the servers and their sessions stay).
                if self.pc.update.tick(&self.pc.data_dir) {
                    // Like quitting: the detail window's place is kept, its pages move back first.
                    let s = &self.slots[self.cur];
                    let serial = s.serial;
                    return s.app.exit_after_saving_detail(&self.pc).map(move |m| ShellMsg::Server(serial, m));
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
                    | Message::Canvas(crate::canvas_ui::CanvasMsg::Request(req, _)) => req.view,
                    _ => None,
                };
                let k = view.map_or(self.cur, |v| self.owner(v));
                self.deliver(k, msg)
            }
            ShellMsg::Server(serial, msg) => {
                // A rebuilt or removed server's late reply.
                let Some(k) = self.slots.iter().position(|s| s.serial == serial) else {
                    return Task::none();
                };
                match &msg {
                    Message::Askpass(m) => return self.on_ask(m.clone()),
                    Message::Notice(m) => return self.on_notice(m.clone()),
                    // Settings -> servers: restart another (outdated) server in its `ServerApp`.
                    Message::OldServer(OldServerMsg::Restart(id)) if *id != self.slots[k].app.server_id => {
                        return self.restart_old(k, id.clone());
                    }
                    // A server's stop: its `ServerApp` (disconnect) and the app's dialog.
                    Message::ServerStopped(id, r) => {
                        let dialog = self.on_server_stopped(id, r);
                        return Task::batch([self.deliver(k, msg), dialog]);
                    }
                    // The shown `ServerApp`'s stop / restart dialog waits for another server's result.
                    Message::OldServer(OldServerMsg::Stopped(..)) if k != self.cur => {
                        let here = self.deliver(k, msg.clone());
                        return Task::batch([here, self.deliver(self.cur, msg)]);
                    }
                    _ => {}
                }
                match self.on_pc_msg(msg) {
                    Ok(t) => Task::batch([t, self.after_update()]),
                    Err(msg) => self.deliver(k, msg),
                }
            }
        }
    }

    /// The notification centre (the app's): a notice's click and buttons go to the server it is
    /// about (the app's own notices to the shown one); opening one shows that server.
    fn on_notice(&mut self, m: crate::notice_view::NoticeMsg) -> Task<ShellMsg> {
        use crate::notice_view::NoticeMsg;
        let notices = &mut self.pc.notices;
        let (target, msg, show) = match m {
            NoticeMsg::Toggle => {
                self.pc.notice_open = !self.pc.notice_open;
                crate::script::log(&format!("notice list open: {}", self.pc.notice_open));
                return Task::none();
            }
            NoticeMsg::Close => {
                self.pc.notice_open = false;
                return Task::none();
            }
            NoticeMsg::Open(id) => {
                let Some(n) = notices.get(id) else { return Task::none() };
                let (server, open) = (n.server.clone(), n.open.clone());
                notices.mark_read(id);
                notices.hide_toast(id);
                let Some(msg) = open else { return Task::none() };
                self.pc.notice_open = false;
                (server, msg, true)
            }
            NoticeMsg::Action(id, i) => {
                let Some(n) = notices.get(id) else { return Task::none() };
                let Some(a) = n.actions.get(i) else { return Task::none() };
                let (server, msg) = (n.server.clone(), a.msg.clone());
                notices.mark_read(id);
                notices.hide_toast(id);
                (server, msg, false)
            }
            NoticeMsg::GoSession(id) => {
                let Some(n) = notices.get(id) else { return Task::none() };
                let Some(sid) = n.session.clone() else { return Task::none() };
                let server = n.server.clone();
                self.pc.notice_open = false;
                (server, Message::GoSession(sid), true)
            }
            NoticeMsg::Read(id) => {
                notices.mark_read(id);
                return Task::none();
            }
            NoticeMsg::ReadAll => {
                notices.mark_all_read();
                return Task::none();
            }
            NoticeMsg::Dismiss(id) => {
                notices.remove(id);
                return Task::none();
            }
            NoticeMsg::ClearFinished => {
                notices.clear_finished();
                return Task::none();
            }
            NoticeMsg::HideToast(id) => {
                notices.hide_toast(id);
                return Task::none();
            }
        };
        let k = target.and_then(|id| self.index_of(&id)).unwrap_or(self.cur);
        let shown = if show { self.switch_to(k) } else { Task::none() };
        Task::batch([shown, self.deliver(k, msg)])
    }

    fn on_ask(&mut self, m: crate::askpass_ui::AskMsg) -> Task<ShellMsg> {
        let t = self.pc.ask.update(m).map(ShellMsg::Ask);
        let store = self.pc.ask.take_store();
        if store.is_empty() {
            return t;
        }
        Task::batch([t, self.store_ssh_secrets(store)])
    }

    /// Save or forget SSH passwords in Local's common profile (`docs/profile-editing.md`
    /// "SSH passwords"); Local's lists follow (`ConfigurationsChanged`), and with them the broker.
    pub(crate) fn store_ssh_secrets(&self, store: Vec<crate::askpass_ui::Store>) -> Task<ShellMsg> {
        use crate::askpass_ui::{AskMsg, Store};
        let Some(c) = self
            .slots
            .iter()
            .find(|s| s.app.server_id == LOCAL_SERVER)
            .and_then(|s| s.app.client())
        else {
            tracing::warn!("SSH password not stored: Local is not connected");
            return Task::none();
        };
        Task::perform(
            async move {
                for s in store {
                    let r = match s {
                        Store::Save { who, prompt, value } => c.ssh_secret_set(&who, &prompt, &value).await,
                        Store::Forget { who, key } => c.ssh_secret_delete(&who, Some(&key)).await,
                    };
                    r.map_err(|e| format!("{e:?}"))?;
                }
                Ok(())
            },
            |r| ShellMsg::Ask(AskMsg::Stored(r)),
        )
    }

    /// The server names of connection `who` (`ssh <host>`), else `who` (a server being added).
    pub(crate) fn server_of(&self, who: &str) -> String {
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

    /// Run `msg` in `ServerApp` `k`, then share what it changed (globals, the list, the shown one).
    /// An app message from the shell's own task; another goes to the shown server.
    fn pc_msg(&mut self, m: Message) -> Task<ShellMsg> {
        match self.on_pc_msg(m) {
            Ok(t) => Task::batch([t, self.after_update()]),
            Err(m) => self.deliver(self.cur, m),
        }
    }

    pub(crate) fn deliver(&mut self, k: usize, msg: Message) -> Task<ShellMsg> {
        let serial = self.slots[k].serial;
        let task = self.slots[k].app.update(&mut self.pc, msg).map(move |m| ShellMsg::Server(serial, m));
        let after = self.after_update();
        Task::batch([task, after])
    }

    /// After a message: save the PC's prefs when they changed, follow the server list and the
    /// shown server they name, refresh the servers' summaries.
    fn after_update(&mut self) -> Task<ShellMsg> {
        let mut tasks = vec![self.tidy_frames()];
        self.pc.sync_update_notice();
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

    /// Every server follows the PC's detached windows (`detail_hosts.rs`): tabs of a window
    /// dropped onto another move there, tabs of a closed window go back to the app window (a
    /// toast counts those the person did not see go), and a window left with no tab of any
    /// session of any server closes; one empty since the start (its tabs were not brought
    /// back) falls asleep instead (`Frame::dormant`).
    fn tidy_frames(&mut self) -> Task<ShellMsg> {
        let merges = std::mem::take(&mut self.pc.frame_merges);
        for (from, into) in &merges {
            for s in &mut self.slots {
                s.app.fold_frame(*from, *into);
            }
        }
        let back: usize = self.slots.iter_mut().map(|s| s.app.prune_frames(&self.pc)).sum();
        if back > 0 {
            crate::script::log(&format!("detail: {back} tab(s) of other sessions back in the app window"));
            let n = back as i64;
            self.pc
                .notices
                .push(Notice::info(Text::tr(move || tr::detail_window_closed_others(n))).toast());
        }
        let mut empty = Vec::new();
        let mut asleep = Vec::new();
        let mut woke = Vec::new();
        for (n, f) in &self.pc.prefs.frames {
            if self.slots.iter().any(|s| s.app.has_tabs_in(*n)) {
                self.pc.frames_live.insert(*n);
                if f.dormant {
                    woke.push(*n);
                }
            } else if self.pc.frames_live.contains(n) {
                empty.push(*n);
            } else if !f.dormant {
                asleep.push(*n);
            }
        }
        if empty.is_empty() && asleep.is_empty() && woke.is_empty() {
            return Task::none();
        }
        for n in &woke {
            if let Some(f) = self.pc.prefs.frames.get_mut(n) {
                f.dormant = false;
            }
        }
        if !empty.is_empty() {
            crate::script::log(&format!("detail: window(s) {empty:?} have no tab left: closed"));
        }
        if !asleep.is_empty() {
            crate::script::log(&format!("detail: window(s) {asleep:?} have no tab since the start: asleep"));
        }
        self.pc.prefs.frames.retain(|n, _| !empty.contains(n));
        for n in &asleep {
            if let Some(f) = self.pc.prefs.frames.get_mut(n) {
                f.dormant = true;
            }
        }
        self.pc.frames_live.retain(|n| !empty.contains(n));
        let s = &mut self.slots[self.cur];
        let serial = s.serial;
        s.app.prune_frames(&self.pc);
        s.app.sync_detail_window(&mut self.pc).map(move |m| ShellMsg::Server(serial, m))
    }

    /// A server that is not shown asks the user (an approval, a widget's registration): its
    /// dialog waits until it is shown, so the shown `ServerApp` gets a toast with 전환. The toast goes
    /// when the questions are answered or that server is shown.
    fn asking_toasts(&mut self) {
        for i in 0..self.slots.len() {
            let now = self.slots[i].app.approvals_asking();
            let before = std::mem::replace(&mut self.slots[i].asking, now);
            let key = asking_key(&self.slots[i].app.server_id);
            if i == self.cur || now == 0 {
                if before > 0 {
                    self.pc.notices.remove_key(None, &key);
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
                self.pc.notices.push(notice);
            }
        }
    }

    fn mark_shown(&mut self) {
        self.pc.shown = self.slots[self.cur].app.server_id.clone();
        for (i, s) in self.slots.iter_mut().enumerate() {
            s.app.shown = i == self.cur;
        }
    }

    fn refresh_briefs(&mut self) {
        let briefs: Vec<ServerBrief> = self.slots.iter().map(|s| s.app.brief()).collect();
        if self.pc.servers != briefs {
            self.pc.servers = briefs;
            // No question any more: the next one starts bright.
            if !self.pc.others_asking() {
                self.pc.blink_dim = false;
            }
        }
    }

    /// Show `ServerApp` `k`: the old one hides its views; the windows stay (they are the PC's) and now
    /// show the new one, which is connected if it was not.
    pub(crate) fn switch_to(&mut self, k: usize) -> Task<ShellMsg> {
        if k == self.cur || k >= self.slots.len() {
            return Task::none();
        }
        self.slots[self.cur].app.suspend(&mut self.pc);
        let sk = self.slots[k].serial;
        let to = &mut self.slots[k].app;
        crate::script::log(&format!("show server {}", to.server_id));
        // A stopped server stays off (connecting would start it): its page offers 서버 시작.
        if to.link.is_none() && to.conn != Conn::Stopped && to.target.transport.is_ok() {
            to.connect();
        }
        let shown = to.resume(&mut self.pc).map(move |m| ShellMsg::Server(sk, m));
        self.cur = k;
        self.mark_shown();
        if !self.single {
            self.pc.prefs.current_server = self.slots[k].app.server_id.clone();
            self.pc.save_if_changed();
        }
        // Its questions are on screen now: its toast goes.
        self.asking_toasts();
        self.refresh_briefs();
        shown
    }

    /// Follow the server list: start `ServerApp`s for new entries, rebuild changed ones, drop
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
        let cur_id = self.slots[self.cur].app.server_id.clone();
        let mut old: Vec<Slot> = self.slots.drain(1..).collect();
        for e in &want {
            match old.iter().position(|s| s.app.server_id == e.id) {
                Some(p) if old[p].entry.as_ref().is_some_and(|x| x.pref == e.pref) => {
                    let mut s = old.remove(p);
                    s.app.server_name = e.name.clone();
                    let turned_on = e.auto_connect && !s.entry.as_ref().is_some_and(|x| x.auto_connect);
                    if turned_on
                        && s.app.link.is_none()
                        && s.app.conn != Conn::Stopped
                        && s.app.target.transport.is_ok()
                    {
                        s.app.connect();
                    }
                    s.entry = Some(e.clone());
                    self.slots.push(s);
                }
                found => {
                    // New, or another host / command: a new `ServerApp` (the old one is dropped,
                    // which disconnects it).
                    let was = found.map(|p| old.remove(p));
                    let shown = e.id == cur_id;
                    let connect = e.auto_connect || shown;
                    let target = build_target(&e.pref, None);
                    let s = self.new_slot(Some(e.clone()), (e.id.clone(), e.name.clone()), target, connect);
                    if shown && let Some(mut w) = was {
                        w.app.suspend(&mut self.pc);
                    }
                    let serial = s.serial;
                    self.slots.push(s);
                    if shown {
                        let app = &mut self.slots.last_mut().expect("pushed").app;
                        tasks.push(app.resume(&mut self.pc).map(move |m| ShellMsg::Server(serial, m)));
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

    pub fn title(&self, window: window::Id) -> String {
        self.slots[self.cur].app.title(&self.pc, window)
    }

    pub fn theme(&self, window: window::Id) -> iced::Theme {
        self.slots[self.cur].app.theme(window)
    }

    pub fn subscription(&self) -> Subscription<ShellMsg> {
        let mut subs = vec![
            meninx_web::events().map(ShellMsg::Web),
            crate::widgets_ui::subscription().map(ShellMsg::Routed),
            crate::canvas_ui::subscription().map(ShellMsg::Routed),
            crate::askpass_ui::subscription().map(ShellMsg::Ask),
        ];
        if self.pc.update.polling() {
            subs.push(iced::time::every(crate::self_update::POLL).map(|_| ShellMsg::UpdateTick));
        }
        // Escape closes the app's dialog (with a server's dialog open too, its `CloseModal`
        // reaches the shell first: `on_pc_msg`).
        if self.pc.modal.is_some() && self.slots[self.cur].app.modal.is_none() {
            use iced::{Event, event, keyboard};
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(ShellMsg::Pc(Message::CloseModal)),
                _ => None,
            }));
        }
        if self.pc.notices.has_toast() {
            subs.push(iced::time::every(std::time::Duration::from_millis(500)).map(|_| ShellMsg::Expire));
        }
        if self.pc.notices.running() > 0 {
            // Turns the bell's and the list's loaders (`icons::spinner`).
            subs.push(iced::time::every(crate::icons::SPIN_FRAME).map(|_| ShellMsg::Expire));
        }
        for (i, s) in self.slots.iter().enumerate() {
            subs.push(
                s.app
                    .subscription(&self.pc, i == self.cur)
                    .with(s.serial)
                    .map(|(serial, m)| ShellMsg::Server(serial, m)),
            );
        }
        Subscription::batch(subs)
    }
}

/// The key of server `id`'s "asks the user" toast.
fn asking_key(id: &str) -> NoticeKey {
    NoticeKey::Other(format!("server-asking:{id}"))
}
