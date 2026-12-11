//! The side panel's 작업 대상 dropdown, above the 변경 사항 · 히스토리 · 탐색기 tabs
//! (`docs/work-targets.md`): every work target of the session by kind (worktrees, original
//! repositories, folders, SSH folders), the folders entered behind a command prefix, the
//! session's own folder (세션 폴더) and 작업 대상 추가…. The target shown decides the tabs: a
//! folder that is not a git work tree has only 탐색기.
//!
//! Under it, always (so the tabs stay where they are), the place row: a git target's branch
//! dropdown, a folder's machine and account, an SSH folder's host and account, or the container a folder was
//! entered through; on its right 들어가기 (or 나가기 inside a container).

use iced::widget::{Column, Space, button, container, row, text};
use iced::{Alignment, Border, Element, Fill, Widget as _};
use meninx_client::{SessionRepo, TargetKind};

use crate::app::{Live, Message, ServerApp};
use crate::changes_view::{capped, picker_row};
use crate::detail::DetailMsg;
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::pc::Pc;
use crate::style;
use crate::view::{svg_button, tip};

type El<'a> = Element<'a, Message>;

/// A target's kind in a word (the dropdown's badges).
fn kind_word(r: &SessionRepo) -> String {
    match r.kind {
        TargetKind::Worktree => tr::session_kind_worktrees(),
        TargetKind::Original => tr::tp_sum_original(),
        TargetKind::Dir => tr::session_kind_path(),
        TargetKind::Remote => tr::session_kind_ssh(),
        TargetKind::SessionFolder => tr::side_session_folder(),
    }
}

fn kind_icon(r: &SessionRepo) -> Icon {
    match r.kind {
        TargetKind::Worktree | TargetKind::Original => Icon::GitBranch,
        TargetKind::Remote => Icon::Server,
        TargetKind::Dir if r.git => Icon::GitBranch,
        _ => Icon::FolderOpen,
    }
}

/// What a row names: a repository by its name, a folder by its path.
fn label_of(r: &SessionRepo) -> String {
    match r.kind {
        TargetKind::Worktree | TargetKind::Original => r.name.clone(),
        _ => r.path.clone(),
    }
}

fn kind_badge<'a>(t: String) -> El<'a> {
    container(text(t).size(10).color(style::DIM))
        .padding([0, 5])
        .style(|_| container::Style {
            border: Border { color: style::BORDER, width: 1.0, radius: 4.0.into() },
            ..Default::default()
        })
        .boxed()
}

impl ServerApp {
    /// The dropdown, 들어가기… and the session settings (⚙).
    pub(crate) fn target_bar<'a>(&'a self, pc: &'a Pc, live: &'a Live) -> El<'a> {
        let d = &live.detail;
        let sid = live.info.id.clone();
        let open = d.target_menu;
        let entered = crate::via_ui::root_of(live, &d.repo);
        let target = live.info.repos.iter().find(|r| r.repo == d.repo);
        let is_root = target.is_none() && entered.is_none() && !live.info.root_key.is_empty() && d.repo == live.info.root_key;
        let (glyph, label, kind, tip_text) = match (entered, target) {
            (Some(r), _) => (
                Icon::Package,
                crate::via_ui::root_title(r),
                None,
                Some(tr::via_root_tip(&crate::via_ui::runner_label(&r.runner), &r.prefix, &r.path)),
            ),
            (None, Some(r)) => (kind_icon(r), label_of(r), Some(kind_word(r)), Some(r.path.clone())),
            (None, None) if is_root => (Icon::Folder, tr::side_session_folder(), None, Some(live.info.root.clone())),
            (None, None) => (Icon::FolderOpen, tr::no_repos(), None, None),
        };
        let mut inner = row![
            icons::icon(glyph, 14.0, style::DIM),
            text(label)
                .size(12)
                .font(style::bold())
                .wrapping(text::Wrapping::None)
                .ellipsis(text::Ellipsis::Start)
                .width(Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(k) = kind {
            inner = inner.push(kind_badge(k));
        }
        inner = inner.push(icons::icon(Icon::ChevronDown, 14.0, style::DIM));
        let s2 = sid.clone();
        let btn = button(inner)
            .padding(iced::Padding { top: 2.0, right: 8.0, bottom: 2.0, left: 10.0 })
            .height(30)
            .width(Fill)
            .style(move |_, status| button::Style {
                background: Some(
                    match status {
                        button::Status::Hovered | button::Status::Pressed => style::HOVER,
                        _ => style::PANEL,
                    }
                    .into(),
                ),
                text_color: style::TEXT,
                border: Border {
                    color: if open { style::ACCENT } else { iced::Color::from_rgb8(0x37, 0x3a, 0x40) },
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            })
            .on_press(Message::Detail(s2, DetailMsg::TargetMenu(!open)));
        let btn: El<'a> = match tip_text {
            Some(t) => tip(btn.boxed(), t),
            None => btn.boxed(),
        };
        let pick = |key: String| Message::Detail(sid.clone(), DetailMsg::PickRepo(key));
        let popup = open.then(|| {
            let mut list: Column<El<'a>> = Column::new();
            let mut rows = 0usize;
            for r in live.info.repos.iter().filter(|r| r.kind != TargetKind::SessionFolder) {
                let on = entered.is_none() && r.repo == d.repo;
                let badge = row![kind_badge(kind_word(r))].align_y(Alignment::Center).boxed();
                list = list.push(tip(picker_row(label_of(r), on, false, Some(badge), Some(pick(r.repo.clone()))), r.path.clone()));
                rows += 1;
            }
            for row in self.via_root_rows(live, pick) {
                list = list.push(row);
                rows += 1;
            }
            // The session's own folder (guidance, outputs), and more targets.
            if !live.info.root_key.is_empty() {
                list = list.push(crate::detail_view::hline());
                list = list.push(tip(
                    picker_row(tr::side_session_folder(), is_root || live.info.folder_only && target.is_some(), false, None, Some(pick(live.info.root_key.clone()))),
                    live.info.root.clone(),
                ));
                rows += 1;
            }
            if live.info.mode == meninx_client::SessionMode::Workspace && !live.info.shared {
                list = list.push(picker_row(
                    tr::targets_add(),
                    false,
                    !self.connected(),
                    None,
                    self.connected().then(|| {
                        Message::Target(crate::target_pick::TpMsg::Open(crate::target_pick::TpFor::Add(sid.clone())))
                    }),
                ));
                rows += 1;
            }
            container(capped(container(list).padding(4), rows as f32 * 28.0 + 12.0, 340.0))
                .width(self.side_w(pc) - 16.0)
                .style(style::modal_card)
                .boxed()
        });
        let dropdown = iced::widget::popover(btn, popup)
            .position(iced::widget::popover::Position::Bottom)
            .gap(4)
            .on_close(Message::Detail(sid.clone(), DetailMsg::TargetMenu(false)));
        // 들어가기 is on the place row below.
        let mut bar = row![dropdown].spacing(6).align_y(Alignment::Center);
        if live.info.mode == meninx_client::SessionMode::Workspace {
            bar = bar.push(svg_button(
                Icon::Settings,
                style::DIM,
                self.connected().then(|| Message::SessionRepos(sid.clone())),
                tr::session_repos_open(),
            ));
        }
        container(bar).padding([5, 8]).width(Fill).style(style::bg(style::SIDEBAR)).boxed()
    }

    /// The place row under the target dropdown (always there, 30 px): what the shown target is
    /// looked at as. A git target: its branch (`changes_view.rs`, branches only: the repository
    /// is picked above). A folder: its machine and the server's account (copy the path). An SSH folder: host and account. A folder
    /// entered behind a prefix: the container, its host and prefix, and 나가기.
    pub(crate) fn place_bar<'a>(&'a self, pc: &'a Pc, live: &'a Live) -> El<'a> {
        let d = &live.detail;
        let sid = live.info.id.clone();
        let entered = crate::via_ui::root_of(live, &d.repo);
        let target = live.info.repos.iter().find(|r| r.repo == d.repo);
        let line = |t: String, c: iced::Color, bold: bool| -> El<'a> {
            let t = text(t).size(12).color(c).wrapping(text::Wrapping::None).ellipsis(text::Ellipsis::End);
            if bold { t.font(style::bold()).boxed() } else { t.boxed() }
        };
        let dot = || -> El<'a> { text("·").size(12).color(style::DIM).boxed() };
        let info = |r: iced::widget::Row<El<'a>>| -> El<'a> {
            container(r.spacing(6).align_y(Alignment::Center))
                .padding(iced::Padding { top: 0.0, right: 4.0, bottom: 0.0, left: 9.0 })
                .height(30)
                .width(Fill)
                .align_y(Alignment::Center)
                .boxed()
        };
        let enter = self.via_enter_button(live);
        let (left, right): (El<'a>, El<'a>) = if let Some(r) = entered {
            // Inside a container: its name and where it runs. The ⓘ icon's tooltip has the
            // rest (runner, prefix, user, folder); 나가기 (an icon) closes it.
            let runner = crate::via_ui::runner_label(&r.runner);
            let details = tr::side_place_via_details(
                &runner,
                &r.prefix,
                r.user.as_deref().unwrap_or("-"),
                &r.path,
            );
            let more = tip(icons::icon(Icon::InfoCircle, 14.0, style::DIM), details);
            let leave = svg_button(
                Icon::Logout,
                style::DIM,
                self.connected().then(|| Message::Via(crate::via_ui::ViaMsg::Remove(sid.clone(), r.key.clone()))),
                tr::side_place_leave(),
            );
            let w = row![
                icons::icon(Icon::Package, 14.0, style::ACCENT_TEXT),
                line(r.name.clone(), style::TEXT, true),
                dot(),
                container(line(runner, style::DIM, false)).width(Fill),
                more,
            ];
            (info(w), leave)
        } else if !d.repo.is_empty() && live.info.git_target(&d.repo) {
            (self.repo_branch_picker(pc, live), enter)
        } else if let Some(rt) = target.and_then(|t| t.remote.as_ref()) {
            // An SSH folder: `user@host` reads as host · user.
            let (user, host) = match rt.host.split_once('@') {
                Some((u, h)) => (Some(u.to_owned()), h.to_owned()),
                None => (None, rt.host.clone()),
            };
            let mut w = row![icons::icon(Icon::Server, 14.0, style::DIM), line(host, style::TEXT, false)];
            if let Some(u) = user {
                w = w.push(dot()).push(icons::icon(Icon::User, 13.0, style::DIM)).push(line(u, style::TEXT, false));
            }
            if let Some(v) = &rt.via {
                w = w.push(dot()).push(line(v.clone(), style::DIM, false));
            }
            w = w.push(Space::new().width(Fill).boxed());
            (tip(info(w), format!("{}:{}", rt.host, rt.path)), enter)
        } else {
            // A folder on the server's machine or the session folder: the path is the target
            // dropdown's already, so this row says where it is: 이 PC (or the server's name) and
            // the OS account the server runs as; 경로 복사 copies the path.
            let path = match target {
                Some(t) => t.path.clone(),
                None if !d.repo.is_empty() && d.repo == live.info.root_key => live.info.root.clone(),
                None => String::new(),
            };
            let (glyph, machine) = if self.target.local {
                (Icon::DeviceLaptop, tr::work_path_pc())
            } else {
                let name = pc
                    .servers
                    .iter()
                    .find(|b| b.id == pc.shown)
                    .map(|b| b.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| self.server_label());
                (Icon::Server, name)
            };
            let account = match &self.conn {
                crate::app::Conn::Connected(w) if !w.user.name.is_empty() => Some(w.user.name.clone()),
                _ => None,
            };
            let mut w = row![icons::icon(glyph, 14.0, style::DIM), line(machine, style::TEXT, false)];
            if let Some(u) = account {
                w = w.push(dot()).push(icons::icon(Icon::User, 13.0, style::DIM)).push(line(u, style::DIM, false));
            }
            w = w.push(Space::new().width(Fill).boxed());
            if !path.is_empty() {
                w = w.push(svg_button(Icon::Copy, style::DIM, Some(Message::CopyText(path.clone())), tr::side_place_copy_path()));
            }
            let left = if path.is_empty() { info(w) } else { tip(info(w), path) };
            (left, enter)
        };
        container(row![left, right].spacing(6).align_y(Alignment::Center))
            .padding(iced::Padding { top: 0.0, right: 8.0, bottom: 5.0, left: 8.0 })
            .width(Fill)
            .style(style::bg(style::SIDEBAR))
            .boxed()
    }
}
