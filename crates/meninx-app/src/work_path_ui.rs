//! The new-session dialog's first targets (a profile's 기본 작업 대상,
//! `docs/work-targets.md`), the server's lists the target picker shows (its `~/.ssh/config`
//! hosts, its home folder and drives) and giving the server an SSH password.

use iced::Task;
use meninx_client::{BrowseListing, ProtoError, WorkMode};

use crate::app::{Message, ServerApp};

#[derive(Debug, Clone)]
pub enum WpMsg {
    /// The new-session dialog's targets as one 작업 방식 had them (what scripts ask for): the
    /// chosen repos as worktrees or originals, 지정 경로 this PC, 없음 nothing.
    Mode(WorkMode),
    /// The server's start list (home folder, drives).
    Starts(Result<BrowseListing, ProtoError>),
    /// Whether a default folder of the profile exists on this server (the dialog drops it when
    /// it does not).
    Checked(String, bool),
    /// The server's `~/.ssh/config` hosts.
    SshHosts(Result<Vec<meninx_proto::rpc::SshHost>, ProtoError>),
}

impl ServerApp {
    pub(crate) fn on_work_path(&mut self, m: WpMsg) -> Task<Message> {
        match m {
            WpMsg::Mode(mode) => self.with_new(|f| {
                use crate::target_pick::RepoUse;
                let t = &mut f.pick.picked;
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
            WpMsg::Starts(r) => {
                match r {
                    Ok(l) => self.pc_starts = Some(l.entries),
                    Err(e) => crate::script::log(&format!("work path: start list: {e}")),
                }
                Task::none()
            }
            WpMsg::SshHosts(r) => {
                match r {
                    Ok(h) => self.ssh_hosts = Some(h),
                    Err(e) => crate::script::log(&format!("ssh hosts: {e}")),
                }
                Task::none()
            }
            WpMsg::Checked(path, ok) => {
                if !ok {
                    self.with_new(|f| f.pick.picked.dirs.retain(|d| d != &path))
                } else {
                    Task::none()
                }
            }
        }
    }

    /// The new-session dialog's first targets: the profile's 기본 작업 대상
    /// ([`crate::target_pick::Picked::of_profile`]; none for a bot profile or none picked).
    pub(crate) fn default_targets_for(&self, configuration: &str) -> crate::target_pick::Picked {
        let registered: Vec<String> = self.repos.iter().map(|r| r.id.clone()).collect();
        self.configs
            .iter()
            .find(|c| c.slug == configuration)
            .filter(|c| c.bot.is_none())
            .map(|c| crate::target_pick::Picked::of_profile(c, &registered))
            .unwrap_or_else(|| crate::target_pick::Picked {
                repos: registered.into_iter().map(|r| (r, crate::target_pick::RepoUse::Worktree(None))).collect(),
                ..Default::default()
            })
    }

    /// Load the server's `~/.ssh/config` hosts once (the 원격(SSH) suggestions).
    pub(crate) fn load_ssh_hosts(&self) -> Task<Message> {
        if self.ssh_hosts.is_some() {
            return Task::none();
        }
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(async move { c.ssh_hosts().await }, |r| {
            Message::WorkPath(WpMsg::SshHosts(r))
        })
    }

    /// Load the server's home folder and drives once (the 지정 경로 chips).
    pub(crate) fn load_pc_starts(&self) -> Task<Message> {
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

    /// Check that the profile's default folders exist on this server (a missing one is taken
    /// out of the dialog's targets).
    pub(crate) fn check_new_work_paths(&mut self, paths: Vec<String>) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::batch(paths.into_iter().map(|p| {
            let c = c.clone();
            Task::perform(
                {
                    let p = p.clone();
                    async move { c.browse_pick_list(Some(&p)).await.is_ok() }
                },
                move |ok| Message::WorkPath(WpMsg::Checked(p.clone(), ok)),
            )
        }))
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
