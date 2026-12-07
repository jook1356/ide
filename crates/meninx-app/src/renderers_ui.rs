//! Canvas renderers (`docs/canvas-renderers.md` "7. 렌더러 설치"). Settings -> 서버 -> 캔버스
//! 렌더러 keeps the server's installed renderers: where each came from, the profiles that turned
//! it on, 업데이트 / 삭제, and the 렌더러 설치 dialog, where the user picks what to install from
//! (폴더 / zip 파일 / URL / Git; nothing is guessed from what was typed), a folder or `.zip` with
//! the server's file picker, and one of several renderers found. A profile's page only turns
//! each on or off and blocks its tools for that profile.

use iced::widget::{Column, button, column, container, row, space, text, text_input};
use iced::{Alignment, Element, Fill, Task, Widget as _};

use meninx_client::{ConfigurationInfo, ProtoError, RendererInstallResult, RendererSource};

use crate::app::{Message, Modal, PickPurpose, PickRootForm, ServerApp};
use crate::i18n::{self, tr};
use crate::style;
use crate::view::error_box;

type El<'a> = Element<'a, Message>;

/// What to install from (the user's choice).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceKind {
    #[default]
    Folder,
    Zip,
    Url,
    Git,
}

impl SourceKind {
    fn key(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Zip => "zip",
            Self::Url => "url",
            Self::Git => "git",
        }
    }

    fn from_key(k: &str) -> Self {
        match k {
            "zip" => Self::Zip,
            "url" => Self::Url,
            "git" => Self::Git,
            _ => Self::Folder,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Folder => tr::renderer_kind_folder(),
            Self::Zip => tr::renderer_kind_zip(),
            Self::Url => tr::renderer_kind_url(),
            Self::Git => tr::renderer_kind_git(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum RendererMsg {
    /// Open the install dialog (settings).
    Open,
    /// Profile page: show settings -> 서버, where renderers are installed.
    Manage,
    Kind(SourceKind),
    Location(String),
    Reference(String),
    Sha(String),
    /// The server's file picker for the folder / `.zip`.
    Browse,
    /// What the picker chose.
    Picked(String),
    /// Install (`subpath` of one found, `replace` an installed one).
    Install(String, bool),
    Installed(Box<Result<RendererInstallResult, ProtoError>>),
    /// Profile page: turn renderer `id` on or off for profile `slug`.
    Toggle(String, String, bool),
    /// Open the dialog to install renderer `id` again: its source filled in, to keep or change.
    Update(String),
    /// Remove: arm the inline confirm (`None` = cancel), then confirm.
    RemoveArm(Option<String>),
    Remove(String),
    Removed(Result<(), ProtoError>),
    /// A change of a profile's renderers applied.
    Done(Box<Result<ConfigurationInfo, ProtoError>>),
}

/// The renderer sections' state (settings and profile page).
#[derive(Debug, Default)]
pub struct RenderersState {
    /// The renderer being updated or removed.
    pub busy: Option<String>,
    pub remove_armed: Option<String>,
    pub error: Option<String>,
}

/// The 렌더러 설치 dialog.
#[derive(Debug, Clone, Default)]
pub struct InstallForm {
    /// Updating this installed renderer (else installing a new one).
    pub update: Option<String>,
    /// The folder of the renderer in the source, kept from the record until the source changes.
    pub subpath: String,
    pub kind: SourceKind,
    pub location: String,
    pub reference: String,
    pub sha256: String,
    pub busy: bool,
    pub error: Option<String>,
    /// Several found, or one installed already: the user picks.
    pub choose: Vec<meninx_client::RendererCandidate>,
    /// The renderer installed.
    pub done: Option<meninx_client::RendererInfo>,
}

impl InstallForm {
    fn source(&self, subpath: &str) -> RendererSource {
        let opt = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
        RendererSource {
            kind: self.kind.key().into(),
            location: self.location.trim().to_owned(),
            reference: (self.kind == SourceKind::Git).then(|| opt(&self.reference)).flatten(),
            sha256: (self.kind == SourceKind::Url).then(|| opt(&self.sha256)).flatten(),
            subpath: if subpath.is_empty() { self.subpath.clone() } else { subpath.to_owned() },
        }
    }
}

impl ServerApp {
    fn install_form(&mut self) -> Option<&mut InstallForm> {
        match &mut self.modal {
            Some(Modal::RendererInstall(f)) => Some(f),
            _ => None,
        }
    }

    /// The installed renderers (each profile lists them all, with its own switch), and the
    /// names of the profiles that turned each on. A renderer a profile turned on that is not
    /// installed is left out unless another profile lists it as installed but off.
    pub(crate) fn installed_renderers(&self) -> Vec<(&meninx_client::RendererInfo, Vec<String>)> {
        let mut out: Vec<(&meninx_client::RendererInfo, Vec<String>)> = Vec::new();
        for c in &self.configs {
            for r in &c.renderers {
                let i = match out.iter().position(|(x, _)| x.id == r.id) {
                    Some(i) => i,
                    None => {
                        out.push((r, Vec::new()));
                        out.len() - 1
                    }
                };
                // Prefer an entry that is the installed one (not "turned on, not installed").
                let missing = |x: &meninx_client::RendererInfo| x.enabled && x.error.is_some() && x.source.is_none();
                if missing(out[i].0) && !missing(r) {
                    out[i].0 = r;
                }
                if r.enabled {
                    out[i].1.push(if c.name.is_empty() { c.slug.clone() } else { c.name.clone() });
                }
            }
        }
        out.retain(|(r, _)| !(r.enabled && r.error.is_some() && r.source.is_none()));
        out.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        out
    }

    pub(crate) fn on_renderer(&mut self, m: RendererMsg) -> Task<Message> {
        match m {
            RendererMsg::Open => {
                self.modal = Some(Modal::RendererInstall(Box::default()));
                Task::none()
            }
            RendererMsg::Manage => Task::batch([
                Task::done(Message::Page(crate::ui_state::Page::Settings)),
                Task::done(Message::SettingsTab(crate::ui_state::SettingsTab::Server)),
            ]),
            RendererMsg::Kind(k) => {
                if let Some(f) = self.install_form().filter(|f| !f.busy) {
                    if f.kind != k {
                        f.location.clear();
                        f.subpath.clear();
                    }
                    f.kind = k;
                    f.choose.clear();
                    f.error = None;
                }
                Task::none()
            }
            RendererMsg::Location(v) => self.with_install(|f| {
                f.location = v;
                f.subpath.clear();
            }),
            RendererMsg::Reference(v) => self.with_install(|f| f.reference = v),
            RendererMsg::Sha(v) => self.with_install(|f| f.sha256 = v),
            RendererMsg::Browse => {
                let Some(Modal::RendererInstall(f)) = self.modal.take() else {
                    return Task::none();
                };
                let zip = f.kind == SourceKind::Zip;
                // Start where the last pick was (the folder holding a picked zip).
                let start = Some(f.location.trim().to_owned()).filter(|l| !l.is_empty()).map(|l| {
                    if zip && l.to_ascii_lowercase().ends_with(".zip") {
                        std::path::Path::new(&l).parent().map(|p| p.display().to_string()).unwrap_or(l)
                    } else {
                        l
                    }
                });
                self.modal = Some(Modal::PickRoot(PickRootForm {
                    purpose: PickPurpose::Renderer(zip),
                    back: Some(Box::new(Modal::RendererInstall(f))),
                    ..PickRootForm::default()
                }));
                self.pick_go(start)
            }
            RendererMsg::Picked(path) => self.with_install(|f| {
                f.location = path;
                f.subpath.clear();
                f.choose.clear();
                f.error = None;
            }),
            RendererMsg::Install(subpath, replace) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(f) = self.install_form() else {
                    return Task::none();
                };
                if f.busy || f.location.trim().is_empty() {
                    return Task::none();
                }
                f.busy = true;
                f.error = None;
                let source = f.source(&subpath);
                crate::script::log(&format!(
                    "renderer: {} {} {} {:?} replace={replace}",
                    f.update.as_deref().map_or("install".to_owned(), |id| format!("update {id} from")),
                    source.kind,
                    source.location,
                    source.subpath
                ));
                match f.update.clone() {
                    Some(id) => Task::perform(async move { c.renderer_update(&id, Some(source)).await }, |r| {
                        Message::Renderer(RendererMsg::Installed(Box::new(r)))
                    }),
                    None => Task::perform(async move { c.renderer_install(source, replace).await }, |r| {
                        Message::Renderer(RendererMsg::Installed(Box::new(r)))
                    }),
                }
            }
            RendererMsg::Installed(r) => {
                let Some(f) = self.install_form() else {
                    return Task::none();
                };
                f.busy = false;
                match *r {
                    Ok(RendererInstallResult { installed: Some(info), .. }) => {
                        crate::script::log(&format!("renderer: installed {}", info.id));
                        f.choose.clear();
                        f.done = Some(info);
                    }
                    Ok(RendererInstallResult { choose, .. }) => {
                        crate::script::log(&format!("renderer: choose {}", choose.len()));
                        f.choose = choose;
                    }
                    Err(e) => {
                        crate::script::log(&format!("renderer: install failed: {e}"));
                        f.error = Some(i18n::proto_error(&e));
                    }
                }
                Task::none()
            }
            RendererMsg::Toggle(slug, id, on) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                self.settings.renderers.error = None;
                crate::script::log(&format!("renderer: {slug}/{id} on={on}"));
                Task::perform(async move { c.renderer_enable(&slug, &id, on).await }, |r| {
                    Message::Renderer(RendererMsg::Done(Box::new(r)))
                })
            }
            RendererMsg::Done(r) => {
                if let Err(e) = &*r {
                    self.settings.renderers.error = Some(i18n::proto_error(e));
                }
                // The profile with its renderers as they are now.
                if let Ok(c) = *r
                    && let Some(old) = self.configs.iter_mut().find(|x| x.slug == c.slug)
                {
                    *old = c;
                }
                Task::none()
            }
            RendererMsg::Update(id) => {
                let source = self.installed_renderers().into_iter().find(|(r, _)| r.id == id).and_then(|(r, _)| r.source.clone());
                let mut f = InstallForm { update: Some(id), ..Default::default() };
                if let Some(s) = source {
                    f.kind = SourceKind::from_key(&s.kind);
                    f.location = s.location;
                    f.reference = s.reference.unwrap_or_default();
                    f.sha256 = s.sha256.unwrap_or_default();
                    f.subpath = s.subpath;
                }
                self.settings.renderers.error = None;
                self.modal = Some(Modal::RendererInstall(Box::new(f)));
                Task::none()
            }
            RendererMsg::RemoveArm(id) => {
                self.settings.renderers.remove_armed = id;
                Task::none()
            }
            RendererMsg::Remove(id) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let s = &mut self.settings.renderers;
                s.remove_armed = None;
                s.busy = Some(id.clone());
                s.error = None;
                crate::script::log(&format!("renderer: remove {id}"));
                Task::perform(async move { c.renderer_remove(&id).await }, |r| {
                    Message::Renderer(RendererMsg::Removed(r))
                })
            }
            RendererMsg::Removed(r) => {
                let s = &mut self.settings.renderers;
                s.busy = None;
                s.error = r.err().map(|e| i18n::proto_error(&e));
                Task::none()
            }
        }
    }

    fn with_install(&mut self, f: impl FnOnce(&mut InstallForm)) -> Task<Message> {
        if let Some(form) = self.install_form().filter(|f| !f.busy) {
            f(form);
        }
        Task::none()
    }

    /// The profile section's "설정에서 관리" button (installing is in settings).
    pub(crate) fn renderer_manage_button(&self) -> El<'static> {
        button(text(tr::renderer_manage()).size(11))
            .padding([3, 10])
            .style(style::secondary)
            .on_press(Message::Renderer(RendererMsg::Manage))
            .boxed()
    }

    /// Settings -> 서버 -> 캔버스 렌더러: the installed renderers, the profiles that turned each
    /// on, where each came from, 업데이트 / 삭제 and 렌더러 설치.
    pub(crate) fn renderers_settings_section(&self) -> El<'static> {
        let online = self.connected();
        let s = &self.settings.renderers;
        let idle = online && s.busy.is_none();
        let mut col: Column<El<'static>> = Column::new().spacing(8);
        col = col.push(
            row![
                text(tr::profile_renderers()).size(11).color(style::DIM),
                space().width(Fill),
                button(text(tr::renderer_install()).size(11))
                    .padding([3, 10])
                    .style(style::secondary)
                    .on_press_maybe(online.then_some(Message::Renderer(RendererMsg::Open))),
            ]
            .align_y(Alignment::Center)
            .boxed(),
        );
        col = col.push(text(tr::renderers_settings_note()).size(12).color(style::DIM).boxed());
        if let Some(e) = &s.error {
            col = col.push(text(e.clone()).size(11).color(style::RED).boxed());
        }
        let list = self.installed_renderers();
        if list.is_empty() {
            return col.push(text(tr::renderers_settings_none()).size(11).color(style::FAINT).boxed()).boxed();
        }
        for (r, on_in) in list {
            let name = if r.name.is_empty() { r.id.clone() } else { r.name.clone() };
            let mut c: Column<El<'static>> = Column::new().spacing(4);
            c = c.push(
                row![
                    text(name).size(13).font(style::bold()),
                    text(tr::renderer_kind(&r.id)).size(11).font(style::mono()).color(style::DIM),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .boxed(),
            );
            if let Some(why) = &r.error {
                c = c.push(text(tr::renderer_broken(why)).size(11).color(style::RED).boxed());
            } else if !r.description.is_empty() {
                c = c.push(text(r.description.clone()).size(12).color(style::TEXT).boxed());
            }
            c = c.push(
                text(if on_in.is_empty() { tr::renderer_on_nowhere() } else { tr::renderer_on_in(&on_in.join(", ")) })
                    .size(11)
                    .color(if on_in.is_empty() { style::FAINT } else { style::DIM })
                    .boxed(),
            );
            let armed = s.remove_armed.as_deref() == Some(r.id.as_str());
            // Where it came from, 업데이트 / 삭제.
            let mut foot: iced::widget::Row<El<'static>> = iced::widget::Row::new().spacing(6).align_y(Alignment::Center);
            if let Some(src) = &r.source {
                let mut place = src.location.clone();
                if let Some(rf) = &src.reference {
                    place.push_str(&format!(" ({rf})"));
                }
                if !src.subpath.is_empty() {
                    place.push_str(&format!(" · {}", src.subpath));
                }
                let kind = match src.kind.as_str() {
                    "folder" => tr::renderer_kind_folder(),
                    "zip" => tr::renderer_kind_zip(),
                    "url" => tr::renderer_kind_url(),
                    "git" => tr::renderer_kind_git(),
                    k => k.to_owned(),
                };
                foot = foot.push(
                    text(tr::renderer_source(&kind, &place))
                        .size(11)
                        .color(style::DIM)
                        .width(Fill)
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::Start).boxed()
                );
            } else {
                foot = foot.push(space().width(Fill).boxed());
            }
            if s.busy.as_deref() == Some(r.id.as_str()) {
                foot = foot.push(text(tr::renderer_installing()).size(11).color(style::DIM).boxed());
            } else if armed {
                foot = foot.push(
                    button(text(tr::renderer_remove_confirm()).size(11))
                        .padding([2, 8])
                        .style(style::danger)
                        .on_press_maybe(idle.then(|| Message::Renderer(RendererMsg::Remove(r.id.clone())))).boxed()
                );
                foot = foot.push(
                    button(text(tr::cancel()).size(11))
                        .padding([2, 8])
                        .style(style::secondary)
                        .on_press(Message::Renderer(RendererMsg::RemoveArm(None))).boxed()
                );
            } else {
                foot = foot.push(
                    button(text(tr::renderer_update()).size(11))
                        .padding([2, 8])
                        .style(style::secondary)
                        .on_press_maybe(idle.then(|| Message::Renderer(RendererMsg::Update(r.id.clone())))).boxed()
                );
                {
                    foot = foot.push(
                        button(text(tr::renderer_remove()).size(11))
                            .padding([2, 8])
                            .style(style::secondary)
                            .on_press_maybe(idle.then(|| Message::Renderer(RendererMsg::RemoveArm(Some(r.id.clone()))))).boxed()
                    );
                }
            }
            c = c.push(foot.boxed());
            col = col.push(container(c).padding([8, 10]).width(Fill).style(style::card).boxed());
        }
        col.boxed()
    }

    /// The installed renderers as profile `slug` sees them.
    pub(crate) fn renderers_view(&self, slug: &str, online: bool) -> El<'static> {
        let list = self
            .configs
            .iter()
            .find(|c| c.slug == slug)
            .map(|c| c.renderers.as_slice())
            .unwrap_or_default();
        let s = &self.settings.renderers;
        let mut col: Column<El<'static>> = Column::new().spacing(8);
        if let Some(e) = &s.error {
            col = col.push(text(e.clone()).size(11).color(style::RED).boxed());
        }
        if list.is_empty() {
            return col.push(text(tr::profile_renderers_none()).size(11).color(style::FAINT).boxed()).boxed();
        }
        let idle = online;
        for r in list {
            let name = if r.name.is_empty() { r.id.clone() } else { r.name.clone() };
            let toggle = iced::widget::toggler(r.enabled)
                .label(tr::renderer_use())
                .text_size(11)
                .size(14)
                .on_toggle_maybe((idle && (r.error.is_none() || r.enabled)).then(|| {
                    let (slug, id) = (slug.to_owned(), r.id.clone());
                    move |on| Message::Renderer(RendererMsg::Toggle(slug.clone(), id.clone(), on))
                }));
            let mut head: iced::widget::Row<El<'static>> = row![
                text(name).size(13).font(style::bold()),
                text(tr::renderer_kind(&r.id)).size(11).font(style::mono()).color(style::DIM),
                space().width(Fill),
                toggle,
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            let mut c: Column<El<'static>> = Column::new().spacing(4);
            if let Some(why) = &r.error {
                c = c.push(head.boxed());
                c = c.push(text(tr::renderer_broken(why)).size(11).color(style::RED).boxed());
            } else {
                let facts = [tr::renderer_content(&r.content), tr::renderer_events(&r.events)]
                    .into_iter()
                    .chain(r.guide.then(tr::renderer_guide))
                    .collect::<Vec<_>>()
                    .join("  ·  ");
                head = head.push(text(facts).size(11).color(style::FAINT).boxed());
                c = c.push(head.boxed());
                if !r.description.is_empty() {
                    c = c.push(text(r.description.clone()).size(12).color(style::TEXT).boxed());
                }
            }
            if r.error.is_none() {
                c = c.push(self.renderer_tools(slug, r, online).boxed());
            }
            col = col.push(container(c).padding([8, 10]).width(Fill).style(style::card).boxed());
        }
        col.boxed()
    }

    /// The tools renderer `r` lists, with 차단 / 허용 for profile `slug`.
    fn renderer_tools(&self, slug: &str, r: &meninx_client::RendererInfo, online: bool) -> El<'static> {
        if r.tools.is_empty() {
            return text(tr::renderer_tools_none()).size(11).color(style::DIM).boxed();
        }
        let mut c: Column<El<'static>> = Column::new().spacing(4);
        for t in &r.tools {
            let blocked = r.blocked.iter().any(|b| b == t);
            let what = match t.as_str() {
                "exec" => Some(tr::widget_feature_exec()),
                "fs" => Some(tr::widget_feature_fs()),
                "terminal" => Some(tr::widget_feature_terminal()),
                "sessions" => Some(tr::widget_feature_sessions()),
                _ => None,
            };
            let mut line: iced::widget::Row<El<'static>> =
                row![text(t.clone()).size(12).font(style::mono())].spacing(8).align_y(Alignment::Center);
            if let Some(what) = what {
                line = line.push(text(what).size(12).color(style::DIM).boxed());
            }
            line = line.push(space().width(Fill).boxed());
            if blocked {
                line = line.push(text(tr::widget_feature_blocked()).size(11).color(style::RED).boxed());
            }
            line = line.push(
                button(text(if blocked { tr::widget_unblock() } else { tr::widget_block() }).size(11))
                    .padding([2, 8])
                    .style(style::secondary)
                    .on_press_maybe(online.then(|| Message::RendererBlock(slug.to_owned(), r.id.clone(), t.clone(), !blocked))).boxed()
            );
            c = c.push(line.boxed());
        }
        c.push(text(tr::renderer_tools_note()).size(11).color(style::FAINT).boxed()).boxed()
    }

    /// The 렌더러 설치 dialog.
    pub(crate) fn renderer_install_card<'a>(&'a self, f: &'a InstallForm) -> El<'a> {
        let online = self.connected();
        let can = online && !f.busy;
        let msg = |m: RendererMsg| Message::Renderer(m);
        let mut c: Column<El<'a>> = column![
            text(match &f.update {
                Some(id) => tr::renderer_update_title(id),
                None => tr::renderer_install_title(),
            })
            .size(18)
            .font(style::bold()),
            text(if f.update.is_some() { tr::renderer_update_note() } else { tr::renderer_install_note() })
                .size(12)
                .color(style::DIM),
        ]
        .spacing(10);

        if let Some(info) = &f.done {
            let name = if info.name.is_empty() { info.id.clone() } else { info.name.clone() };
            if f.update.is_some() {
                c = c.push(text(tr::renderer_updated_done(&name, &info.id)).size(13).color(style::GREEN).boxed());
            } else {
                c = c.push(text(tr::renderer_installed_done(&name, &info.id)).size(13).color(style::GREEN).boxed());
                c = c.push(text(tr::renderer_turn_on_hint()).size(12).color(style::DIM).boxed());
            }
            c = c.push(
                row![
                    space().width(Fill),
                    button(text(tr::close()).size(13))
                        .padding([6, 14])
                        .style(style::primary)
                        .on_press(Message::CloseModal),
                ]
                .align_y(Alignment::Center)
                .boxed(),
            );
            return c.width(560).boxed();
        }

        // What to install from: the user's choice.
        let mut kinds = row![text(tr::renderer_source_kind()).size(12).color(style::DIM).width(90)]
            .spacing(6)
            .align_y(Alignment::Center);
        for k in [SourceKind::Folder, SourceKind::Zip, SourceKind::Url, SourceKind::Git] {
            kinds = kinds.push(
                button(text(k.label()).size(12))
                    .padding([4, 12])
                    .style(style::choice(f.kind == k))
                    .on_press_maybe((!f.busy).then(|| msg(RendererMsg::Kind(k)))).boxed()
            );
        }
        c = c.push(kinds.boxed());
        let field = |placeholder: String, value: &'a str, on: fn(String) -> RendererMsg| {
            text_input(placeholder, value)
                .on_input_maybe((!f.busy).then_some(move |v| Message::Renderer(on(v))))
                .on_submit_maybe(can.then(|| Message::Renderer(RendererMsg::Install(String::new(), false))))
                .size(12)
                .font(style::mono())
                .padding([5, 8])
                .style(style::input)
                .width(Fill)
        };
        match f.kind {
            SourceKind::Folder | SourceKind::Zip => {
                let placeholder = if f.kind == SourceKind::Zip {
                    tr::renderer_zip_placeholder()
                } else {
                    tr::renderer_folder_placeholder()
                };
                c = c.push(
                    row![
                        // Picked with 찾아보기, not typed.
                        container(
                            text(if f.location.is_empty() { placeholder } else { f.location.clone() })
                                .size(12)
                                .font(style::mono())
                                .color(if f.location.is_empty() { style::FAINT } else { style::TEXT })
                                .wrapping(text::Wrapping::None)
                                .ellipsis(text::Ellipsis::Start),
                        )
                        .padding([6, 8])
                        .width(Fill)
                        .style(style::card),
                        button(text(tr::renderer_browse()).size(12))
                            .padding([5, 12])
                            .style(style::secondary)
                            .on_press_maybe(can.then(|| msg(RendererMsg::Browse))),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center).boxed()
                );
            }
            SourceKind::Url => {
                c = c.push(field(tr::renderer_url_placeholder(), &f.location, RendererMsg::Location).boxed());
                c = c.push(field(tr::renderer_sha_placeholder(), &f.sha256, RendererMsg::Sha).boxed());
            }
            SourceKind::Git => {
                c = c.push(field(tr::renderer_git_placeholder(), &f.location, RendererMsg::Location).boxed());
                c = c.push(field(tr::renderer_ref_placeholder(), &f.reference, RendererMsg::Reference).boxed());
            }
        }

        // Several found, or one installed already: the user picks.
        if !f.choose.is_empty() {
            let single = f.choose.len() == 1 && f.choose[0].installed;
            c = c.push(
                text(if single { tr::renderer_replace_ask(&f.choose[0].id) } else { tr::renderer_choose() })
                    .size(12)
                    .color(style::AMBER).boxed()
            );
            let mut list: Column<El<'a>> = Column::new().spacing(4);
            for k in &f.choose {
                let name = if k.name.is_empty() { k.id.clone() } else { k.name.clone() };
                let mut line = row![
                    text(name).size(12).font(style::bold()),
                    text(tr::renderer_kind(&k.id)).size(11).font(style::mono()).color(style::DIM),
                    text(if k.subpath.is_empty() { "/".to_owned() } else if k.subpath == k.id { String::new() } else { k.subpath.clone() })
                        .size(11)
                        .font(style::mono())
                        .color(style::FAINT)
                        .width(Fill)
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::Start),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if let Some(e) = &k.error {
                    line = line.push(text(e.clone()).size(11).color(style::RED).width(220).wrapping(text::Wrapping::None).ellipsis(text::Ellipsis::End).boxed());
                } else {
                    if k.installed {
                        line = line.push(text(tr::renderer_candidate_installed()).size(11).color(style::DIM).boxed());
                    }
                    line = line.push(
                        button(text(if f.update.is_some() { tr::renderer_update() } else if k.installed { tr::renderer_replace() } else { tr::renderer_install_go() }).size(11))
                            .padding([2, 10])
                            .style(if k.installed { style::secondary } else { style::primary })
                            .on_press_maybe(can.then(|| msg(RendererMsg::Install(k.subpath.clone(), k.installed || f.update.is_some())))).boxed()
                    );
                }
                list = list.push(container(line).padding([4, 8]).width(Fill).style(style::card).boxed());
            }
            c = c.push(list.boxed());
        }
        if let Some(e) = &f.error {
            c = c.push(error_box(e).boxed());
        }
        let status: El<'a> = if f.busy {
            text(tr::renderer_installing()).size(12).color(style::DIM).boxed()
        } else {
            space().width(Fill).boxed()
        };
        c = c.push(
            row![
                container(status).width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press_maybe((!f.busy).then_some(Message::CloseModal)),
                button(text(if f.update.is_some() { tr::renderer_update() } else { tr::renderer_install_go() }).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press_maybe(
                        (can && !f.location.trim().is_empty() && f.choose.is_empty())
                            .then(|| msg(RendererMsg::Install(String::new(), false)))
                    ),
            ]
            .spacing(8)
            .align_y(Alignment::Center).boxed()
        );
        c.width(600).boxed()
    }
}
