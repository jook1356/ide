//! The profile's secrets on the profiles page (`docs/profile-editing.md` "Secrets"): the names
//! (values never come back from the server), a value set or replaced in a masked field, values
//! imported from an env file on the server's machine, and a delete with an inline confirm.
//! Changes apply at once (`secret.*`), not with the page's 저장.

use crate::pc::Pc;
use iced::widget::{Column, button, column, row, space, text, text_input};
use iced::{Alignment, Element, Fill, Task, Widget as _};

use meninx_client::ProtoError;

use crate::app::{ServerApp, Message};
use crate::i18n::{self, tr};
use crate::notices::{Notice, Text};
use crate::style;

type El<'a> = Element<'a, Message>;

#[derive(Debug, Clone)]
pub enum SecretsMsg {
    /// The names of a profile (slug) arrived.
    Loaded(String, Result<Vec<String>, ProtoError>),
    Name(String),
    Value(String),
    Set,
    File(String),
    Key(String),
    ImportName(String),
    Import,
    /// Arm the inline confirm of a delete (`None` = cancel).
    DeleteArm(Option<String>),
    Delete(String),
    /// A change answered: the profile, the names after it, and what to tell the user.
    Done(String, Result<Vec<String>, ProtoError>, Done),
    /// The SSH passwords saved in Local's common profile (`(who, prompt key)`; the values went
    /// to the askpass broker, never into a message).
    SshLoaded(Result<Vec<(String, String)>, ProtoError>),
    /// Arm the inline confirm of forgetting one (`None` = cancel).
    SshDeleteArm(Option<(String, String)>),
    SshDelete(String, String),
    /// The add row: host (`~/.ssh/config` Host or `user@host`), password, save.
    SshHost(String),
    SshPassword(String),
    SshSet,
    SshDone(Result<Vec<(String, String)>, ProtoError>),
}

/// What a change did (for its notice).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Saved(String),
    Imported(String),
    Deleted(String),
}

/// The secrets section's state.
#[derive(Debug, Default)]
pub struct SecretsState {
    /// The profile whose names are shown, and its names (or why they could not be read).
    pub list: Option<(String, Result<Vec<String>, String>)>,
    pub name: String,
    pub value: String,
    pub file: String,
    pub key: String,
    pub import_name: String,
    pub delete_armed: Option<String>,
    pub busy: bool,
    /// The last refused change.
    pub error: Option<String>,
    /// The SSH passwords saved on this PC (Local's 공용 page): `(who, prompt key)`.
    pub ssh: Option<Result<Vec<(String, String)>, String>>,
    pub ssh_delete_armed: Option<(String, String)>,
    pub ssh_host: String,
    pub ssh_password: String,
}

impl ServerApp {
    /// Read the shown profile's secret names again (only while the profiles page is open).
    pub(crate) fn load_profile_secrets(&self, pc: &Pc) -> Task<Message> {
        if pc.prefs.page != crate::ui_state::Page::Configurations {
            return Task::none();
        }
        let (Some(c), Some(slug)) = (self.online(), self.profile_shown().map(|p| p.slug.clone()))
        else {
            return Task::none();
        };
        Task::perform(
            async move {
                let r = c.secret_names(&slug).await;
                (slug, r)
            },
            |(slug, r)| Message::ProfileSecrets(SecretsMsg::Loaded(slug, r)),
        )
    }

    pub(crate) fn on_profile_secrets(&mut self, pc: &mut Pc, m: SecretsMsg) -> Task<Message> {
        let slug = self.profile_shown().map(|p| p.slug.clone());
        let client = self.online();
        let st = &mut self.settings.secrets;
        match m {
            SecretsMsg::SshLoaded(r) | SecretsMsg::SshDone(r) => {
                st.busy = false;
                st.ssh = Some(r.map_err(|e| i18n::proto_error(&e)));
                Task::none()
            }
            SecretsMsg::SshHost(v) => {
                st.ssh_host = v;
                Task::none()
            }
            SecretsMsg::SshPassword(v) => {
                st.ssh_password = v;
                Task::none()
            }
            SecretsMsg::SshSet => {
                let Some(c) = client else {
                    return Task::none();
                };
                // The connection as ssh's questions name it (`Transport::describe`).
                let who = format!("ssh {}", st.ssh_host.trim());
                let pw = std::mem::take(&mut st.ssh_password);
                st.ssh_host.clear();
                st.busy = true;
                Task::perform(
                    async move { c.ssh_secret_set(&who, meninx_client::askpass::PASSWORD_KEY, &pw).await },
                    |r| Message::ProfileSecrets(SecretsMsg::SshDone(r)),
                )
            }
            SecretsMsg::SshDeleteArm(k) => {
                st.ssh_delete_armed = k;
                Task::none()
            }
            SecretsMsg::SshDelete(who, key) => {
                let Some(c) = client else {
                    return Task::none();
                };
                st.busy = true;
                st.ssh_delete_armed = None;
                Task::perform(
                    async move { c.ssh_secret_delete(&who, Some(&key)).await },
                    |r| Message::ProfileSecrets(SecretsMsg::SshDone(r)),
                )
            }
            SecretsMsg::Loaded(s, r) => {
                if st.list.as_ref().is_none_or(|(old, _)| *old != s) {
                    // Another profile: nothing typed for the last one carries over.
                    let ssh = st.ssh.take();
                    *st = SecretsState::default();
                    st.ssh = ssh;
                }
                st.list = Some((s, r.map_err(|e| i18n::proto_error(&e))));
                Task::none()
            }
            SecretsMsg::Name(v) => {
                st.name = v;
                Task::none()
            }
            SecretsMsg::Value(v) => {
                st.value = v;
                Task::none()
            }
            SecretsMsg::File(v) => {
                st.file = v;
                Task::none()
            }
            SecretsMsg::Key(v) => {
                st.key = v;
                Task::none()
            }
            SecretsMsg::ImportName(v) => {
                st.import_name = v;
                Task::none()
            }
            SecretsMsg::DeleteArm(n) => {
                st.delete_armed = n;
                Task::none()
            }
            SecretsMsg::Set => {
                let (Some(c), Some(slug)) = (client, slug) else {
                    return Task::none();
                };
                let (name, value) = (st.name.trim().to_owned(), st.value.clone());
                st.busy = true;
                let done = Done::Saved(name.clone());
                Task::perform(
                    async move {
                        let r = c.secret_set(&slug, &name, &value).await;
                        (slug, r)
                    },
                    move |(slug, r)| Message::ProfileSecrets(SecretsMsg::Done(slug, r, done.clone())),
                )
            }
            SecretsMsg::Import => {
                let (Some(c), Some(slug)) = (client, slug) else {
                    return Task::none();
                };
                let file = st.file.trim().to_owned();
                let key = st.key.trim().to_owned();
                let name = match st.import_name.trim() {
                    "" => key.clone(),
                    n => n.to_owned(),
                };
                st.busy = true;
                let done = Done::Imported(name.clone());
                Task::perform(
                    async move {
                        let r = c.secret_import(&slug, &file, vec![(key, name)]).await;
                        (slug, r)
                    },
                    move |(slug, r)| Message::ProfileSecrets(SecretsMsg::Done(slug, r, done.clone())),
                )
            }
            SecretsMsg::Delete(name) => {
                let (Some(c), Some(slug)) = (client, slug) else {
                    return Task::none();
                };
                st.busy = true;
                st.delete_armed = None;
                let done = Done::Deleted(name.clone());
                Task::perform(
                    async move {
                        let r = c.secret_delete(&slug, &name).await;
                        (slug, r)
                    },
                    move |(slug, r)| Message::ProfileSecrets(SecretsMsg::Done(slug, r, done.clone())),
                )
            }
            SecretsMsg::Done(s, r, done) => {
                st.busy = false;
                match r {
                    Ok(names) => {
                        st.error = None;
                        match &done {
                            Done::Saved(_) => {
                                st.name.clear();
                                st.value.clear();
                            }
                            Done::Imported(_) => {
                                st.key.clear();
                                st.import_name.clear();
                            }
                            Done::Deleted(_) => {}
                        }
                        st.list = Some((s, Ok(names)));
                        let msg = move || match &done {
                            Done::Saved(n) => tr::secret_saved(n),
                            Done::Imported(n) => tr::secret_imported(n),
                            Done::Deleted(n) => tr::secret_deleted(n),
                        };
                        self.notify(pc, Notice::success(Text::tr(msg)).toast());
                    }
                    Err(e) => st.error = Some(i18n::proto_error(&e)),
                }
                Task::none()
            }
        }
    }

    /// Load the SSH passwords saved on this PC (Local only): their values go to the askpass
    /// broker, their names to the 공용 page.
    pub(crate) fn load_ssh_secrets(&self) -> Task<Message> {
        let Some(c) = self.client() else {
            return Task::none();
        };
        // Another server: its own list (its daemon answers its 원격(SSH) folders); the values
        // stay there.
        if self.server_id != crate::ui_state::LOCAL_SERVER {
            return Task::perform(async move { c.ssh_secrets().await }, |r| {
                Message::ProfileSecrets(SecretsMsg::SshLoaded(r))
            });
        }
        // Local: the values also go to the app's askpass broker (connecting to servers).
        Task::perform(
            async move {
                c.ssh_secret_values().await.map(|v| {
                    let names = v.iter().map(|(w, k, _)| (w.clone(), k.clone())).collect();
                    meninx_client::askpass::set_saved(v);
                    names
                })
            },
            |r| Message::ProfileSecrets(SecretsMsg::SshLoaded(r)),
        )
    }

    /// 설정 → 서버's "SSH 비밀번호" card: the shown server's saved answers.
    pub(crate) fn ssh_secrets_section(&self) -> El<'_> {
        let online = self.connected();
        column![
            text(tr::ssh_secrets_title()).size(11).color(style::DIM),
            text(if self.server_id == crate::ui_state::LOCAL_SERVER {
                tr::ssh_secrets_note()
            } else {
                tr::ssh_secrets_note_remote()
            })
            .size(12)
            .color(style::DIM),
            self.ssh_secrets_view(online),
        ]
        .spacing(8)
        .boxed()
    }

    /// The "SSH 비밀번호" body: the saved answers, each with 삭제, then a row to add one.
    pub(crate) fn ssh_secrets_view<'a>(&'a self, online: bool) -> El<'a> {
        let st = &self.settings.secrets;
        let can = online && !st.busy;
        let mut c: Column<El<'_>> = Column::new().spacing(8);
        match &st.ssh {
            None => c = c.push(text("…").size(11).color(style::FAINT).boxed()),
            Some(Err(e)) => c = c.push(text(tr::secrets_failed(e)).size(11).color(style::RED).boxed()),
            Some(Ok(list)) if list.is_empty() => {
                c = c.push(text(tr::ssh_secrets_none()).size(11).color(style::FAINT).boxed());
            }
            Some(Ok(list)) => {
                for (who, key) in list {
                    let kind = if key == meninx_client::askpass::PASSWORD_KEY {
                        tr::ssh_secret_password()
                    } else {
                        key.clone()
                    };
                    let entry = (who.clone(), key.clone());
                    let action: El<'_> = if st.ssh_delete_armed.as_ref() == Some(&entry) {
                        row![
                            text(tr::secret_delete_question()).size(11).color(style::DIM),
                            button(text(tr::delete()).size(11))
                                .padding([3, 10])
                                .style(style::danger)
                                .on_press_maybe(can.then(|| {
                                    Message::ProfileSecrets(SecretsMsg::SshDelete(who.clone(), key.clone()))
                                })),
                            button(text(tr::cancel()).size(11))
                                .padding([3, 10])
                                .style(style::secondary)
                                .on_press(Message::ProfileSecrets(SecretsMsg::SshDeleteArm(None))),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .boxed()
                    } else {
                        button(text(tr::delete()).size(11))
                            .padding([3, 10])
                            .style(style::secondary)
                            .on_press_maybe(can.then(|| Message::ProfileSecrets(SecretsMsg::SshDeleteArm(Some(entry)))))
                            .boxed()
                    };
                    c = c.push(
                        row![
                            text(who.as_str()).size(12).font(style::mono()),
                            text(kind).size(11).color(style::DIM).wrapping(text::Wrapping::None).ellipsis(text::Ellipsis::End),
                            text("••••••").size(12).color(style::FAINT),
                            space().width(Fill),
                            action,
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .boxed(),
                    );
                }
            }
        }
        let host = st.ssh_host.trim();
        let ok = can && !host.is_empty() && !host.contains(char::is_whitespace) && !st.ssh_password.is_empty();
        let set = ok.then_some(Message::ProfileSecrets(SecretsMsg::SshSet));
        let input = |ph: String, v: &'a str| text_input(ph, v).size(12).padding([5, 8]).style(style::input);
        c = c.push(
            row![
                input(tr::ssh_work_host_placeholder(), &st.ssh_host)
                    .on_input(|v| Message::ProfileSecrets(SecretsMsg::SshHost(v)))
                    .width(260),
                input(tr::ssh_secret_password(), &st.ssh_password)
                    .secure(true)
                    .on_input(|v| Message::ProfileSecrets(SecretsMsg::SshPassword(v)))
                    .on_submit_maybe(set.clone())
                    .width(Fill),
                button(text(tr::save()).size(11))
                    .padding([4, 12])
                    .style(style::primary)
                    .on_press_maybe(set),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .boxed(),
        );
        c.boxed()
    }

    /// The "비밀값" section's body for profile `slug`.
    pub(crate) fn profile_secrets_view<'a>(&'a self, slug: &str, online: bool) -> El<'a> {
        let st = &self.settings.secrets;
        let can = online && !st.busy;
        let input = |ph: String, v: &'a str| {
            text_input(ph, v)
                .size(12)
                .padding([5, 8])
                .style(style::input)
        };
        let mut c: Column<El<'_>> = Column::new().spacing(8);
        match &st.list {
            Some((s, Ok(names))) if s == slug => {
                if names.is_empty() {
                    c = c.push(text(tr::secrets_none()).size(11).color(style::FAINT).boxed());
                }
                for n in names {
                    let action: El<'_> = if st.delete_armed.as_deref() == Some(n.as_str()) {
                        row![
                            text(tr::secret_delete_question()).size(11).color(style::DIM),
                            button(text(tr::delete()).size(11))
                                .padding([3, 10])
                                .style(style::danger)
                                .on_press_maybe(can.then(|| {
                                    Message::ProfileSecrets(SecretsMsg::Delete(n.clone()))
                                })),
                            button(text(tr::cancel()).size(11))
                                .padding([3, 10])
                                .style(style::secondary)
                                .on_press(Message::ProfileSecrets(SecretsMsg::DeleteArm(None))),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .boxed()
                    } else {
                        row![
                            button(text(tr::secret_replace()).size(11))
                                .padding([3, 10])
                                .style(style::secondary)
                                .on_press_maybe(
                                    can.then(|| Message::ProfileSecrets(SecretsMsg::Name(n.clone()))),
                                ),
                            button(text(tr::delete()).size(11))
                                .padding([3, 10])
                                .style(style::secondary)
                                .on_press_maybe(can.then(|| {
                                    Message::ProfileSecrets(SecretsMsg::DeleteArm(Some(n.clone())))
                                })),
                        ]
                        .spacing(6)
                        .boxed()
                    };
                    c = c.push(
                        row![
                            text(n.as_str()).size(12).font(style::mono()),
                            text("••••••").size(12).color(style::FAINT),
                            space().width(Fill),
                            action,
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .boxed(),
                    );
                }
            }
            Some((s, Err(e))) if s == slug => {
                c = c.push(text(tr::secrets_failed(e)).size(11).color(style::RED).boxed());
            }
            _ => c = c.push(text("…").size(11).color(style::FAINT).boxed()),
        }

        let set_ok = can && !st.name.trim().is_empty() && !st.value.is_empty();
        let set_msg = set_ok.then_some(Message::ProfileSecrets(SecretsMsg::Set));
        c = c.push(
            row![
                input(tr::secret_name_placeholder(), &st.name)
                    .on_input(|v| Message::ProfileSecrets(SecretsMsg::Name(v)))
                    .width(200),
                input(tr::secret_value_placeholder(), &st.value)
                    .secure(true)
                    .on_input(|v| Message::ProfileSecrets(SecretsMsg::Value(v)))
                    .on_submit_maybe(set_msg.clone())
                    .width(Fill),
                button(text(tr::save()).size(11))
                    .padding([4, 12])
                    .style(style::primary)
                    .on_press_maybe(set_msg),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .boxed(),
        );

        let import_ok = can && !st.file.trim().is_empty() && !st.key.trim().is_empty();
        let import_msg = import_ok.then_some(Message::ProfileSecrets(SecretsMsg::Import));
        c = c.push(
            column![
                text(tr::secret_import_label()).size(11).color(style::DIM),
                row![
                    input(tr::secret_file_placeholder(), &st.file)
                        .on_input(|v| Message::ProfileSecrets(SecretsMsg::File(v)))
                        .width(Fill),
                    input(tr::secret_key_placeholder(), &st.key)
                        .on_input(|v| Message::ProfileSecrets(SecretsMsg::Key(v)))
                        .width(130),
                    input(tr::secret_import_name_placeholder(), &st.import_name)
                        .on_input(|v| Message::ProfileSecrets(SecretsMsg::ImportName(v)))
                        .on_submit_maybe(import_msg.clone())
                        .width(150),
                    button(text(tr::secret_import()).size(11))
                        .padding([4, 12])
                        .style(style::secondary)
                        .on_press_maybe(import_msg),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(4)
            .boxed(),
        );
        if let Some(e) = &st.error {
            c = c.push(text(e.as_str()).size(11).color(style::RED).boxed());
        }
        c.boxed()
    }
}
