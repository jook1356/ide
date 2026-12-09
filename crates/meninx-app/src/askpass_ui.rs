//! ssh's questions in the app (`docs/ssh-askpass.md`): a key passphrase, a password, an
//! unknown host key. `meninx_client::askpass` (the broker) hands them over; the shell keeps them
//! in a queue (prompts of every server, background ones too) and shows the first over the shown
//! server's window, with the server's name. One at a time; the rest wait.
//!
//! A password or passphrase can be saved on this PC (Local's common profile, sealed:
//! `docs/profile-editing.md` "SSH passwords"): the shell takes it from [`AskpassUi::take_store`]
//! and hands it to Local's daemon.

use iced::widget::{button, checkbox, column, container, row, space, text, text_input};
use iced::{Element, Fill, Subscription, Task, Widget as _};
use meninx_client::askpass::{self, Answer, AskEvent, Prompt, PromptKind};

use crate::i18n::tr;
use crate::style;

const INPUT_ID: &str = "askpass-input";

#[derive(Debug, Clone)]
pub enum AskMsg {
    Event(AskEvent),
    Input(String),
    Remember(bool),
    /// Save on this PC (implies remember).
    Save(bool),
    /// Local's answer to a save or a forget (`Err`: why it failed; logged).
    Stored(Result<(), String>),
    /// OK (the typed text), or 연결 for a host key.
    Submit,
    Cancel,
}

/// The shown prompt, for the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskBrief {
    pub id: u64,
    /// `secret`, `hostkey` or `notice`.
    pub kind: &'static str,
    pub who: String,
    pub text: String,
    /// Prompts waiting behind it.
    pub queued: usize,
}

#[derive(Default)]
pub struct AskpassUi {
    queue: Vec<Prompt>,
    input: String,
    remember: bool,
    save: bool,
    /// What to tell Local's daemon: save `(who, prompt, value)` or forget `(who, prompt key)`.
    store: Vec<Store>,
}

/// A change of the SSH passwords saved on this PC.
#[derive(Clone)]
pub enum Store {
    Save { who: String, prompt: String, value: String },
    Forget { who: String, key: String },
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Store::Save { who, .. } => write!(f, "Save({who})"),
            Store::Forget { who, key } => write!(f, "Forget({who}, {key})"),
        }
    }
}

/// The broker's prompts (its one receiver: taken by the first subscription).
pub fn subscription() -> Subscription<AskMsg> {
    use iced::futures::stream::{self, StreamExt as _};
    Subscription::run(|| {
        stream::once(async {
            match askpass::take_events() {
                Some(rx) => stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) }).boxed(),
                None => stream::pending().boxed(),
            }
        })
        .flatten()
    })
    .map(AskMsg::Event)
}

fn kind_name(k: PromptKind) -> &'static str {
    match k {
        PromptKind::Secret { .. } => "secret",
        PromptKind::HostKey => "hostkey",
        PromptKind::Notice => "notice",
    }
}

impl AskpassUi {
    pub fn brief(&self) -> Option<AskBrief> {
        self.queue.first().map(|p| AskBrief {
            id: p.id,
            kind: kind_name(p.kind),
            who: p.who.clone(),
            text: p.text.clone(),
            queued: self.queue.len() - 1,
        })
    }

    /// Queue a saved-password change for Local's daemon (the server dialog's password).
    pub fn push_store(&mut self, s: Store) {
        self.store.push(s);
    }

    /// The saved-password changes to hand to Local's daemon (taken once).
    pub fn take_store(&mut self) -> Vec<Store> {
        std::mem::take(&mut self.store)
    }

    pub fn update(&mut self, m: AskMsg) -> Task<AskMsg> {
        let head = self.queue.first().map(|p| p.id);
        match m {
            AskMsg::Event(AskEvent::Open(p)) => {
                crate::script::log(&format!("askpass: {} prompt from {}", kind_name(p.kind), p.who));
                self.queue.push(p);
            }
            AskMsg::Event(AskEvent::Closed(id)) => self.queue.retain(|p| p.id != id),
            AskMsg::Event(AskEvent::SavedWrong { who, key }) => {
                crate::script::log(&format!("askpass: the saved answer of {who} was wrong"));
                self.store.push(Store::Forget { who, key });
            }
            AskMsg::Input(v) => self.input = v,
            AskMsg::Remember(on) => {
                self.remember = on;
                self.save &= on;
            }
            AskMsg::Save(on) => {
                self.save = on;
                self.remember |= on;
            }
            AskMsg::Stored(r) => {
                if let Err(e) = r {
                    tracing::warn!("SSH password not stored on this PC: {e}");
                }
            }
            AskMsg::Submit => {
                if let Some(p) = self.queue.first() {
                    let text = match p.kind {
                        PromptKind::HostKey => "yes".to_owned(),
                        _ => std::mem::take(&mut self.input),
                    };
                    let remember = self.remember && matches!(p.kind, PromptKind::Secret { remember: true });
                    if remember && self.save && !text.is_empty() {
                        self.store.push(Store::Save {
                            who: p.who.clone(),
                            prompt: p.text.clone(),
                            value: text.clone(),
                        });
                    }
                    askpass::answer(p.id, Answer::Text { text, remember });
                    self.queue.remove(0);
                }
            }
            AskMsg::Cancel => {
                if let Some(p) = self.queue.first() {
                    askpass::answer(p.id, Answer::Cancel);
                    self.queue.remove(0);
                }
            }
        }
        let new_head = self.queue.first().map(|p| p.id);
        if new_head != head {
            // Never carry a typed secret over to another prompt.
            self.input.clear();
            self.remember = false;
            self.save = false;
            if self.queue.first().is_some_and(|p| matches!(p.kind, PromptKind::Secret { .. })) {
                return iced::widget::operation::focus(INPUT_ID);
            }
        }
        Task::none()
    }

    /// The first prompt as a dialog over the window (`name`: the server's name of a
    /// connection, `ssh <host>`).
    pub fn view<'a>(&'a self, name: impl Fn(&str) -> String) -> Option<Element<'a, AskMsg>> {
        let p = self.queue.first()?;
        let server = name(&p.who);
        let title = match p.kind {
            PromptKind::Secret { .. } => tr::askpass_title_secret(),
            PromptKind::HostKey => tr::askpass_title_host_key(),
            PromptKind::Notice => tr::askpass_title_notice(),
        };
        let mut c = column![
            column![
                text(title).size(18).font(style::bold()),
                text(tr::askpass_server(&server)).size(12).color(style::DIM),
            ]
            .spacing(2),
        ]
        .spacing(12);
        let prompt = |t: &'a str| {
            container(text(t.trim_end()).size(12).font(style::mono()).wrapping(text::Wrapping::WordOrGlyph))
                .padding([8, 10])
                .width(Fill)
                .style(style::bg(style::BORDER))
                .boxed()
        };
        match p.kind {
            PromptKind::Secret { remember } => {
                c = c.push(prompt(&p.text)).push(
                    text_input("", &self.input)
                        .id(INPUT_ID)
                        .secure(true)
                        .on_input(AskMsg::Input)
                        .on_submit(AskMsg::Submit)
                        .size(13)
                        .padding([6, 9])
                        .style(style::input)
                        .boxed(),
                );
                if remember {
                    c = c.push(
                        column![
                            checkbox(self.remember)
                                .label(tr::askpass_remember())
                                .on_toggle(AskMsg::Remember)
                                .size(15)
                                .text_size(13),
                            text(tr::askpass_remember_hint()).size(11).color(style::FAINT),
                            checkbox(self.save)
                                .label(tr::askpass_save())
                                .on_toggle(AskMsg::Save)
                                .size(15)
                                .text_size(13),
                            text(tr::askpass_save_hint()).size(11).color(style::FAINT),
                        ]
                        .spacing(4)
                        .boxed(),
                    );
                }
            }
            PromptKind::HostKey => {
                c = c.push(text(tr::askpass_host_key_body()).size(13).wrapping(text::Wrapping::WordOrGlyph).boxed());
                if let Some(fp) = askpass::fingerprint(&p.text) {
                    c = c.push(
                        column![
                            text(tr::askpass_fingerprint()).size(12).color(style::DIM),
                            text(fp).size(13).font(style::mono()),
                        ]
                        .spacing(2)
                        .boxed(),
                    );
                }
                c = c.push(prompt(&p.text));
            }
            PromptKind::Notice => c = c.push(prompt(&p.text)),
        }
        if self.queue.len() > 1 {
            c = c.push(
                text(tr::askpass_more(crate::i18n::count(self.queue.len() - 1)))
                    .size(11)
                    .color(style::FAINT)
                    .boxed(),
            );
        }
        let ok = match p.kind {
            PromptKind::Secret { .. } => Some(tr::askpass_ok()),
            PromptKind::HostKey => Some(tr::askpass_connect()),
            PromptKind::Notice => None,
        };
        let mut buttons = row![space().width(Fill)].spacing(8);
        buttons = buttons.push(
            button(text(if ok.is_some() { tr::cancel() } else { tr::close() }).size(13))
                .padding([6, 14])
                .style(style::secondary)
                .on_press(AskMsg::Cancel)
                .boxed(),
        );
        if let Some(ok) = ok {
            buttons = buttons.push(
                button(text(ok).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press(AskMsg::Submit)
                    .boxed(),
            );
        }
        c = c.push(buttons.boxed());
        // No click-outside to close: a stray click must not cancel a login.
        Some(crate::browser::dialog(c.width(480), None))
    }
}
