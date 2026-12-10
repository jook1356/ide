//! 작업 방식 (워크트리 / 원본 레포 / 지정 경로) and the 지정 경로 folder, shared by the
//! new-session dialog and the profile page's 기본 작업 방식 (`docs/repos-and-workspaces.md`).
//!
//! The folder is the server's: "이 PC" (no folder, every drive) or one folder, typed, picked
//! with the server folder picker or from chips of the server's home folder and drives. The
//! field keeps one height whether it shows the 이 PC badge or the typed path.

use iced::widget::{button, container, row, space, text, text_input};
use iced::{Alignment, Border, Element, Fill, Task, Widget as _};
use meninx_client::{BrowseListing, ProtoError, WorkMode};

use crate::app::{Modal, PickPurpose, PickRootForm, ServerApp, Message};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::style;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// Height of the 지정 경로 field: the badge and the text input both fit inside it.
pub const PATH_FIELD_H: f32 = 30.0;

/// Which form a [`WpMsg`] changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WpTarget {
    /// The new-session dialog.
    New,
    /// The profile page's editor.
    Profile,
}

#[derive(Debug, Clone)]
pub enum WpMsg {
    /// 작업 방식 picked.
    Mode(WpTarget, WorkMode),
    /// The folder set (`None` = 이 PC; a chip, ↺, or the badge pressed to type one).
    Path(WpTarget, Option<String>),
    /// The folder typed.
    Input(WpTarget, String),
    /// 찾아보기… (the server folder picker).
    Browse(WpTarget),
    /// The server's start list (home folder, drives) for the chips.
    Starts(Result<BrowseListing, ProtoError>),
    /// Whether the profile's default folder exists on this server (the dialog falls back to
    /// 이 PC when it does not).
    Checked(String, bool),
    /// 원격(SSH)'s host typed or picked from the suggestions.
    SshHost(WpTarget, String),
    /// 원격(SSH)'s folder typed.
    SshPath(WpTarget, String),
    /// 찾아보기… on the SSH host (the server lists its folders over SFTP).
    SshBrowse(WpTarget),
    /// The server's `~/.ssh/config` hosts.
    SshHosts(Result<Vec<meninx_proto::rpc::SshHost>, ProtoError>),
}

/// Id of the dialog's SSH host input.
pub const NEW_SSH_HOST_ID: &str = "new-ssh-host";
/// Most host suggestions shown under the field.
const MAX_HOST_CHIPS: usize = 12;

/// What a host chip shows beside `name` for the account it reaches (`user@hostname[:port]`):
/// only the user when the host is the name itself (`192.168.1.250 · mzcadm`), else the whole
/// account (`myserver · me@10.0.0.5`); nothing when the name already says it.
fn chip_account(name: &str, account: &str) -> Option<String> {
    if account.eq_ignore_ascii_case(name) {
        return None;
    }
    match account.split_once('@') {
        Some((user, host)) if host.eq_ignore_ascii_case(name) => Some(user.to_owned()),
        _ => Some(account.to_owned()),
    }
}

/// Id of the dialog's path input (focused when the badge is pressed).
pub const NEW_PATH_ID: &str = "new-work-path";
/// Id of the profile page's path input.
pub const PROFILE_PATH_ID: &str = "profile-work-path";

impl ServerApp {
    pub(crate) fn on_work_path(&mut self, m: WpMsg) -> Task<Message> {
        match m {
            // The dialog has no 작업 방식 now: the chosen repos become worktrees or originals,
            // 지정 경로 this PC, 없음 nothing (what scripts and old callers ask for).
            WpMsg::Mode(WpTarget::New, mode) => self.with_new(|f| {
                use crate::target_pick::RepoUse;
                let t = &mut f.targets;
                match mode {
                    WorkMode::Worktrees | WorkMode::Original => {
                        let u = if mode == WorkMode::Original { RepoUse::Original } else { RepoUse::Worktree(None) };
                        for r in &mut t.repos {
                            r.1 = u.clone();
                        }
                        (t.pc, t.dirs, t.ssh) = (false, Vec::new(), Vec::new());
                    }
                    WorkMode::Path => {
                        t.repos.clear();
                        t.ssh.clear();
                        t.pc = t.dirs.is_empty();
                    }
                    WorkMode::Ssh => {
                        t.repos.clear();
                        (t.pc, t.dirs) = (false, Vec::new());
                    }
                    WorkMode::SessionFolder => *t = Default::default(),
                }
                f.error = None;
            }),
            WpMsg::Mode(WpTarget::Profile, mode) => {
                let starts = match mode {
                    WorkMode::Path => Some(self.load_pc_starts()),
                    WorkMode::Ssh => Some(self.load_ssh_hosts()),
                    _ => None,
                };
                let t = self.with_cfg(|e| e.default_mode = mode);
                Task::batch([t, starts.unwrap_or_else(Task::none)])
            }
            WpMsg::Path(target, p) => {
                let typing = p.as_deref() == Some("");
                let t = self.set_work_path(target, p);
                if typing {
                    let id = match target {
                        WpTarget::New => NEW_PATH_ID,
                        WpTarget::Profile => PROFILE_PATH_ID,
                    };
                    return Task::batch([t, iced::widget::operation::focus(id)]);
                }
                t
            }
            WpMsg::Input(target, v) => self.set_work_path(target, Some(v)),
            WpMsg::Browse(target) => {
                if self.online().is_none() {
                    return Task::none();
                }
                let (purpose, start) = match target {
                    WpTarget::New => return self.open_target_pick(crate::target_pick::TpFor::New),
                    WpTarget::Profile => (
                        PickPurpose::ProfileWorkPath,
                        self.settings.cfg_edit.as_ref().and_then(|e| e.default_path.clone()),
                    ),
                };
                self.modal = Some(Modal::PickRoot(PickRootForm {
                    purpose,
                    back: None,
                    ..PickRootForm::default()
                }));
                self.pick_go(start.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()))
            }
            WpMsg::Starts(r) => {
                match r {
                    Ok(l) => self.pc_starts = Some(l.entries),
                    Err(e) => crate::script::log(&format!("work path: start list: {e}")),
                }
                Task::none()
            }
            WpMsg::SshHost(WpTarget::New, _) => Task::none(),
            WpMsg::SshHost(WpTarget::Profile, h) => self.with_cfg(|e| e.default_ssh_host = h),
            WpMsg::SshPath(WpTarget::New, _) => Task::none(),
            WpMsg::SshPath(WpTarget::Profile, p) => self.with_cfg(|e| e.default_ssh_path = p),
            WpMsg::SshHosts(r) => {
                match r {
                    Ok(h) => self.ssh_hosts = Some(h),
                    Err(e) => crate::script::log(&format!("ssh hosts: {e}")),
                }
                Task::none()
            }
            WpMsg::SshBrowse(target) => {
                if self.online().is_none() {
                    return Task::none();
                }
                let password: Option<SshPassword> = None;
                let (host, start) = match target {
                    WpTarget::New => return self.open_target_pick(crate::target_pick::TpFor::New),
                    WpTarget::Profile => match &self.settings.cfg_edit {
                        Some(e) => (e.default_ssh_host.trim().to_owned(), e.default_ssh_path.trim().to_owned()),
                        None => return Task::none(),
                    },
                };
                if host.is_empty() {
                    return Task::none();
                }
                let (purpose, back) = match target {
                    WpTarget::New => (PickPurpose::NewSshPath(host), self.modal.take().map(Box::new)),
                    WpTarget::Profile => (PickPurpose::ProfileSshPath(host), None),
                };
                self.modal = Some(Modal::PickRoot(PickRootForm {
                    purpose,
                    back,
                    ..PickRootForm::default()
                }));
                // The typed folder, else the login folder; the SSH password reaches the server first.
                let go = self.pick_go(Some(start).filter(|s| s.starts_with('/')));
                match (password, self.online()) {
                    (Some(p), Some(c)) => Task::future(async move { give_ssh_password(&c, p).await }).discard().chain(go),
                    _ => go,
                }
            }
            WpMsg::Checked(path, ok) => {
                if !ok {
                    // The profile's folder is not on this server: start from 이 PC.
                    self.with_new(|f| {
                        let before = f.targets.dirs.len();
                        f.targets.dirs.retain(|d| d != &path);
                        if f.targets.dirs.len() < before && f.targets.dirs.is_empty() {
                            f.targets.pc = true;
                        }
                    })
                } else {
                    Task::none()
                }
            }
        }
    }

    fn set_work_path(&mut self, target: WpTarget, p: Option<String>) -> Task<Message> {
        match target {
            // One folder (`None`: this PC) instead of the folders chosen.
            WpTarget::New => self.with_new(|f| {
                let t = &mut f.targets;
                match p.map(|p| p.trim().to_owned()) {
                    Some(p) if !p.is_empty() => (t.pc, t.dirs) = (false, vec![p]),
                    Some(_) => {}
                    None => (t.pc, t.dirs) = (true, Vec::new()),
                }
                f.error = None;
            }),
            WpTarget::Profile => self.with_cfg(|e| e.default_path = p),
        }
    }

    /// The new-session dialog's first targets: the profile's 기본 작업 방식 as targets (its
    /// repos as worktrees or originals, its folder, its SSH folder), and the folder to check.
    pub(crate) fn default_targets_for(&self, configuration: &str) -> (crate::target_pick::Picked, Option<String>) {
        use crate::target_pick::{Picked, RepoUse, SshPick};
        let repos = self.default_repos_for(configuration);
        let (mode, work_path) = self.default_work_for(configuration);
        let mut t = Picked::default();
        match mode {
            WorkMode::Worktrees => t.repos = repos.into_iter().map(|r| (r, RepoUse::Worktree(None))).collect(),
            WorkMode::Original => t.repos = repos.into_iter().map(|r| (r, RepoUse::Original)).collect(),
            WorkMode::Path => match &work_path {
                Some(p) => t.dirs.push(p.clone()),
                None => t.pc = true,
            },
            WorkMode::Ssh => {
                let (host, path) = self.default_ssh_for(configuration);
                if !host.trim().is_empty() && path.trim().starts_with('/') {
                    t.ssh.push(SshPick { host: host.trim().to_owned(), path: path.trim().to_owned(), via: None });
                }
            }
            WorkMode::SessionFolder => {}
        }
        let check = (mode == WorkMode::Path).then_some(work_path).flatten();
        (t, check)
    }

    /// The profile's 기본 작업 방식 and folder for the new-session dialog.
    pub(crate) fn default_work_for(&self, configuration: &str) -> (WorkMode, Option<String>) {
        self.configs
            .iter()
            .find(|c| c.slug == configuration)
            .filter(|c| c.bot.is_none())
            .map_or((WorkMode::Worktrees, None), |c| (c.default_mode, c.default_path.clone()))
    }

    /// The profile's 원격(SSH) host and folder for the new-session dialog.
    pub(crate) fn default_ssh_for(&self, configuration: &str) -> (String, String) {
        self.configs
            .iter()
            .find(|c| c.slug == configuration)
            .map(|c| {
                (
                    c.default_ssh_host.clone().unwrap_or_default(),
                    c.default_ssh_path.clone().unwrap_or_default(),
                )
            })
            .unwrap_or_default()
    }

    /// Load the server's `~/.ssh/config` hosts once (the 원격(SSH) suggestions).
    pub(crate) fn load_ssh_hosts(&mut self) -> Task<Message> {
        if self.ssh_hosts.is_some() {
            return Task::none();
        }
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(async move { c.ssh_hosts().await }, |r| Message::WorkPath(WpMsg::SshHosts(r)))
    }

    /// Load the server's home folder and drives once (the 지정 경로 chips).
    pub(crate) fn load_pc_starts(&mut self) -> Task<Message> {
        if self.pc_starts.is_some() {
            return Task::none();
        }
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(async move { c.browse_pick_list(None).await }, |r| {
            Message::WorkPath(WpMsg::Starts(r))
        })
    }

    /// Check that the profile's default folder exists on this server.
    pub(crate) fn check_new_work_path(&mut self, path: Option<String>) -> Task<Message> {
        let (Some(c), Some(p)) = (self.online(), path) else {
            return Task::none();
        };
        Task::perform(
            {
                let p = p.clone();
                async move { c.browse_pick_list(Some(&p)).await.is_ok() }
            },
            move |ok| Message::WorkPath(WpMsg::Checked(p.clone(), ok)),
        )
    }

    /// A folder picked for a 지정 경로 ([`PickPurpose::takes_roots`]).
    pub(crate) fn work_path_picked(&mut self, purpose: PickPurpose, path: String) -> Task<Message> {
        let back = match &mut self.modal {
            Some(Modal::PickRoot(f)) => f.back.take(),
            _ => None,
        };
        self.modal = back.map(|b| *b);
        match purpose {
            PickPurpose::NewSshPath(host) => self.with_new(|f| {
                f.targets.ssh.push(crate::target_pick::SshPick { host, path, via: None });
            }),
            PickPurpose::ProfileSshPath(_) => self.on_work_path(WpMsg::SshPath(WpTarget::Profile, path)),
            _ => self.set_work_path(WpTarget::Profile, Some(path)),
        }
    }

    /// The 작업 방식 buttons (워크트리 / 원본 레포 / 지정 경로 / 원격(SSH) / 없음), like the profile
    /// dialog's 일반 / 봇; they wrap when the row is too narrow.
    pub(crate) fn work_mode_picker<'a>(&self, mode: WorkMode, target: WpTarget, enabled: bool) -> El<'a> {
        let pick = |m: WorkMode, icon: Icon, t: String| {
            let on = mode == m;
            let c = if on { style::ACCENT_TEXT } else { style::DIM };
            button(
                row![icons::icon(icon, 15.0, c), text(t).size(13)]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([5, 14])
            .style(style::choice(on))
            .on_press_maybe(enabled.then_some(Message::WorkPath(WpMsg::Mode(target, m))))
        };
        row![
            pick(WorkMode::Worktrees, Icon::GitBranch, tr::session_kind_worktrees()),
            pick(WorkMode::Original, Icon::Folder, tr::session_kind_original()),
            pick(WorkMode::Path, Icon::FolderOpen, tr::session_kind_path()),
            pick(WorkMode::Ssh, Icon::Server, tr::session_kind_ssh()),
            pick(WorkMode::SessionFolder, Icon::Minus, tr::session_kind_none()),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .wrap()
        .vertical_spacing(6)
        .boxed()
    }

    /// The 지정 경로 field (fixed height: the 이 PC badge or the typed folder, ↺ back to 이 PC),
    /// 찾아보기…, and the chips (이 PC, home, drives).
    pub(crate) fn work_path_editor<'a>(&'a self, path: Option<&'a str>, target: WpTarget, enabled: bool) -> El<'a> {
        let msg = move |p: Option<String>| Message::WorkPath(WpMsg::Path(target, p));
        let id = match target {
            WpTarget::New => NEW_PATH_ID,
            WpTarget::Profile => PROFILE_PATH_ID,
        };
        let inner: El<'a> = match path {
            None => {
                // The badge: pressing it starts typing a folder.
                let badge = container(
                    row![
                        icons::icon(Icon::DeviceLaptop, 12.0, style::ACCENT_TEXT),
                        text(tr::work_path_pc_badge()).size(12).color(style::ACCENT_TEXT),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([0, 7])
                .height(20)
                .center_y(20)
                .style(|_| container::Style {
                    background: Some(style::SELECTED.into()),
                    border: Border {
                        color: style::ACCENT,
                        width: 1.0,
                        radius: 4.0.into(),
                    },
                    ..Default::default()
                });
                let b = button(badge)
                    .padding(0)
                    .style(|_, _| button::Style::default())
                    .on_press_maybe(enabled.then(|| msg(Some(String::new()))));
                row![tip(b.boxed(), tr::work_path_type_tip()), space().width(Fill)]
                    .align_y(Alignment::Center)
                    .boxed()
            }
            Some(p) => {
                let mut input = text_input(tr::work_path_placeholder(), p)
                    .id(id)
                    .size(12)
                    .font(style::mono())
                    .padding(0)
                    .style(bare_input)
                    .width(Fill);
                if enabled {
                    input = input.on_input(move |v| Message::WorkPath(WpMsg::Input(target, v)));
                }
                input.boxed()
            }
        };
        let reset: El<'a> = match path {
            Some(_) => tip(
                button(icons::icon(Icon::ArrowBackUp, 13.0, style::DIM))
                    .padding(2)
                    .style(style::icon)
                    .on_press_maybe(enabled.then(|| msg(None)))
                    .boxed(),
                tr::work_path_reset(),
            ),
            None => space().width(0).boxed(),
        };
        let field = container(row![inner, reset].spacing(6).align_y(Alignment::Center))
            .padding([0, 8])
            .height(PATH_FIELD_H)
            .center_y(PATH_FIELD_H)
            .width(Fill)
            .style(|_| container::Style {
                background: Some(style::INPUT.into()),
                border: Border {
                    color: style::BORDER,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            });
        // The label is centred in the field-high button (a button puts its content at the top).
        let browse = button(container(text(tr::work_path_browse()).size(12)).center_y(Fill))
            .padding([0, 12])
            .height(PATH_FIELD_H)
            .style(style::secondary)
            .on_press_maybe(
                (enabled && self.connected()).then_some(Message::WorkPath(WpMsg::Browse(target))),
            );
        let line = row![field, container(browse).center_y(PATH_FIELD_H)]
            .spacing(6)
            .align_y(Alignment::Center);

        // Chips: 이 PC, then the server's home folder and drives.
        let same = |a: &str, b: &str| {
            let n = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_lowercase();
            n(a) == n(b)
        };
        let chip = |label: String, value: Option<String>, on: bool| {
            button(text(label).size(11))
                .padding([2, 9])
                .style(style::choice(on))
                .on_press_maybe(enabled.then(|| msg(value)))
                .boxed()
        };
        let mut chips = row![chip(tr::work_path_pc(), None, path.is_none())].spacing(6);
        for e in self.pc_starts.iter().flatten() {
            let on = path.is_some_and(|p| same(p, &e.path));
            // The home folder is listed by its path; drives by their letter.
            let label = if e.name == e.path { tr::work_path_home() } else { e.path.clone() };
            chips = chips.push(chip(label, Some(e.path.clone()), on));
        }
        iced::widget::column![line, chips.wrap().vertical_spacing(4)]
            .spacing(7)
            .boxed()
    }
}

impl ServerApp {
    /// 원격(SSH): the host field with the server's `~/.ssh/config` hosts as chips, and the
    /// folder there (typed, or picked with 찾아보기…, listed by the server over SFTP).
    pub(crate) fn ssh_target_editor<'a>(&'a self, host: &'a str, path: &'a str, target: WpTarget, enabled: bool) -> El<'a> {
        let mut host_in = text_input(tr::ssh_work_host_placeholder(), host).size(12).font(style::mono()).padding([6, 8]).width(Fill);
        if target == WpTarget::New {
            host_in = host_in.id(NEW_SSH_HOST_ID);
        }
        if enabled {
            host_in = host_in.on_input(move |v| Message::WorkPath(WpMsg::SshHost(target, v)));
        }
        let typed = host.trim().to_lowercase();
        let mut chips = row![].spacing(6);
        let mut shown = 0;
        for sh in self.ssh_hosts.iter().flatten() {
            let h = &sh.name;
            let account = sh.account.as_deref().and_then(|a| chip_account(h, a));
            if !typed.is_empty()
                && !h.to_lowercase().contains(&typed)
                && !sh.account.as_deref().is_some_and(|a| a.to_lowercase().contains(&typed))
            {
                continue;
            }
            shown += 1;
            if shown > MAX_HOST_CHIPS {
                break;
            }
            let on = h.eq_ignore_ascii_case(host.trim());
            chips = chips.push(
                button(match account {
                    // The account it reaches, fainter: `192.168.1.250 · mzcadm`.
                    Some(a) => row![
                        text(h.clone()).size(11).font(style::mono()),
                        text(format!("· {a}")).size(11).font(style::mono()).color(style::FAINT),
                    ]
                    .spacing(5)
                    .boxed(),
                    None => text(h.clone()).size(11).font(style::mono()).boxed(),
                })
                    .padding([2, 9])
                    .style(style::choice(on))
                    .on_press_maybe(enabled.then(|| Message::WorkPath(WpMsg::SshHost(target, h.clone())))),
            );
        }
        let mut path_in = text_input("/home/me/project", path).size(12).font(style::mono()).padding([6, 8]).width(Fill);
        if enabled {
            path_in = path_in.on_input(move |v| Message::WorkPath(WpMsg::SshPath(target, v)));
        }
        let browse = button(container(text(tr::work_path_browse()).size(12)).center_y(Fill))
            .padding([0, 12])
            .height(PATH_FIELD_H)
            .style(style::secondary)
            .on_press_maybe(
                (enabled && self.connected() && !host.trim().is_empty())
                    .then_some(Message::WorkPath(WpMsg::SshBrowse(target))),
            );
        let mut c: iced::widget::Column<El<'a>> = iced::widget::column![
            text(tr::ssh_host_label()).size(12).font(style::bold()).boxed(),
            host_in.boxed(),
        ]
        .spacing(6);
        if shown > 0 {
            c = c.push(chips.wrap().vertical_spacing(4).boxed());
        } else if self.ssh_hosts.as_ref().is_some_and(Vec::is_empty) {
            c = c.push(text(tr::ssh_hosts_none()).size(11).color(style::FAINT).boxed());
        }
        c = c.push(text(tr::ssh_path_label()).size(12).font(style::bold()).boxed());
        c = c.push(row![path_in, container(browse).center_y(PATH_FIELD_H)].spacing(6).align_y(Alignment::Center).boxed());
        c = c.push(
            container(text(tr::ssh_mode_warning()).size(11))
                .padding(8)
                .width(Fill)
                .style(style::warn_box)
                .boxed(),
        );
        c.boxed()
    }
}

/// A password for the server's ssh (no `Debug`: never logged).
pub(crate) struct SshPassword {
    who: String,
    value: String,
    save: bool,
}

impl SshPassword {
    /// `who`: `ssh <host>`, as the server's askpass names the host.
    pub(crate) fn new(who: String, value: String, save: bool) -> Self {
        Self { who, value, save }
    }
}

/// Give the session's server the password before its ssh asks: saved in its SSH passwords
/// (설정 → 서버) with 저장, else kept in the daemon's memory until it exits. A failure is
/// logged; ssh then reports the login itself.
pub(crate) async fn give_ssh_password(c: &meninx_client::Client, p: SshPassword) {
    let key = meninx_client::askpass::PASSWORD_KEY;
    let r = if p.save {
        c.ssh_secret_set(&p.who, key, &p.value).await.map(drop)
    } else {
        c.ssh_secret_keep(&p.who, key, &p.value).await
    };
    if let Err(e) = r {
        tracing::warn!("SSH password for {} not given to the server: {e}", p.who);
    }
}

/// A text input without its own box (the 지정 경로 field draws the box).
fn bare_input(theme: &iced::Theme, status: text_input::Status) -> text_input::Style {
    let mut s = style::input(theme, status);
    s.background = iced::Background::Color(iced::Color::TRANSPARENT);
    s.border = Border::default();
    s
}

#[cfg(test)]
mod tests {
    use super::chip_account;

    #[test]
    fn chip_accounts() {
        assert_eq!(chip_account("192.168.1.250", "mzcadm@192.168.1.250").as_deref(), Some("mzcadm"));
        assert_eq!(chip_account("myserver", "me@10.0.0.5").as_deref(), Some("me@10.0.0.5"));
        assert_eq!(chip_account("box", "me@box:2222").as_deref(), Some("me@box:2222"));
        assert_eq!(chip_account("me@box", "me@box"), None);
    }
}
