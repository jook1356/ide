//! Right-click menu of an open item (Hermes Desk's `DetailItemMenu`), opened from the detail
//! window's tab list or the 열린 항목 popover, drawn at the pointer at the root of the window
//! that shows the detail pane.

use crate::pc::Pc;
use iced::widget::{Column, button, container, mouse_area, pin, space, stack, text};
use iced::{Element, Fill, Point, Task, Widget as _};

use crate::app::{ServerApp, Message};
use crate::detail_hosts::Host;
use crate::detail::{CloseSet, DetailMsg, ItemKey, SideTab, split_q};
use crate::detail_view::commit_info;
use crate::i18n::tr;
use crate::style;

type El<'a> = Element<'a, Message>;

const MENU_W: f32 = 240.0;
const ITEM_H: f32 = 28.0;

/// An open item's menu: where it was asked for (window coordinates of the detail pane's window).
#[derive(Debug, Clone)]
pub struct ItemMenu {
    pub session: String,
    pub key: ItemKey,
    pub at: Point,
}

#[derive(Debug, Clone)]
pub enum ItemAct {
    /// 입력창에 첨부: the file's path, the commit or the page's address.
    Attach,
    CopyPath,
    CopyRelPath,
    RevealExplore,
    RevealOs,
    OpenVsCode,
    CopySha,
    CopySubject,
    CopyUrl,
    OpenExternal,
    CopyCommand,
    /// 공통 탭으로 고정 / 공통 해제.
    ToggleCommon,
    /// Move the item to another window (`None`: a new one; `detail_hosts.rs`).
    MoveTo(Option<Host>),
}

/// Dragging an open item: within its group it reorders (Desk's `useItemDrag`); elsewhere it
/// moves to another window (`detail_drag.rs`).
#[derive(Debug, Clone)]
pub enum DragMsg {
    /// A row of `Host`'s list: session, item.
    Start(String, ItemKey, Host),
    /// The pointer is over this item's top (`true`) or bottom half.
    Over(ItemKey, bool),
    End,
}

#[derive(Debug, Clone)]
pub struct ItemDrag {
    pub session: String,
    pub key: ItemKey,
    pub host: Host,
    pub over: Option<(ItemKey, bool)>,
}

/// The 열린 항목 group of an item (rows move only within their group).
pub(crate) fn group(k: &ItemKey) -> u8 {
    match k {
        ItemKey::Nothing | ItemKey::Browser(_) => 0,
        ItemKey::Diff { .. } | ItemKey::Compare(_) => 1,
        ItemKey::Commit { .. } => 2,
        ItemKey::File(_) => 3,
        ItemKey::Terminal(_) => 4,
    }
}

impl ServerApp {
    /// An item row of `host`'s tab list or the popover: right-click menu, drag (within its
    /// group to reorder, out to another window) and the drop line above / below it.
    pub(crate) fn item_row<'a>(&self, live: &crate::app::Live, row: El<'a>, key: &ItemKey, host: Host) -> El<'a> {
        let sid = live.info.id.as_str();
        let drag = self.item_drag.as_ref().filter(|d| d.host == host);
        let active = drag.is_some_and(|d| group(&d.key) == group(key));
        let mark = drag
            .filter(|d| active && d.key != *key)
            .and_then(|d| d.over.as_ref())
            .filter(|(k, _)| k == key)
            .map(|(_, top)| *top);
        let line: El<'a> = match mark {
            Some(top) => container(
                container(space())
                    .height(2)
                    .width(Fill)
                    .style(style::bg(style::ACCENT)),
            )
            .height(Fill)
            .align_y(if top {
                iced::Alignment::Start
            } else {
                iced::Alignment::End
            })
            .boxed(),
            None => space().boxed(),
        };
        let k = key.clone();
        let r = meninx_views::Reorder::new(stack![row, line].boxed())
            .active(active)
            .on_over(move |top| Message::ItemDrag(DragMsg::Over(k.clone(), top)))
            .on_end(Message::ItemDrag(DragMsg::End))
            .on_start(Message::ItemDrag(DragMsg::Start(sid.to_owned(), key.clone(), host)));
        with_menu(r.into(), sid, key)
    }

    pub(crate) fn on_item_drag(&mut self, pc: &mut Pc, m: DragMsg) -> Task<Message> {
        match m {
            DragMsg::Start(session, key, host) => {
                self.item_menu = None;
                let owner = self.entry_owner(&session, &key);
                self.item_drag = Some(ItemDrag {
                    session,
                    key: key.clone(),
                    host,
                    over: None,
                });
                // Also a drag that may leave the list for another window.
                self.on_xdrag(
                    pc,
                    crate::detail_drag::XMsg::Start(crate::detail_drag::DragWhat::Items(host, vec![(owner, key)])),
                )
            }
            DragMsg::Over(k, top) => {
                if let Some(d) = &mut self.item_drag {
                    d.over = Some((k, top));
                }
                Task::none()
            }
            // The button came up in the window the row is in: the drag ends where the pointer is
            // (`detail_drag.rs`), a reorder when that is the row's own list.
            DragMsg::End => {
                if self.xdrag.is_some() {
                    return self.on_xdrag(pc, crate::detail_drag::XMsg::ReleasedInWindow);
                }
                match self.item_drag.take() {
                    Some(d) => self.finish_reorder(d),
                    None => Task::none(),
                }
            }
        }
    }

    /// Drop row `d` above / below the row it is over, within its group of its list.
    pub(crate) fn finish_reorder(&mut self, d: ItemDrag) -> Task<Message> {
        let Some((target, top)) = d.over else {
            return Task::none();
        };
        if target == d.key || group(&target) != group(&d.key) {
            return Task::none();
        }
        if let Host::Win(n) = d.host {
            let Some(w) = self.dwins.get_mut(&n) else {
                return Task::none();
            };
            let Some(from) = w.items.iter().position(|(_, k)| *k == d.key) else {
                return Task::none();
            };
            let item = w.items.remove(from);
            let Some(at) = w.items.iter().position(|(_, k)| *k == target) else {
                w.items.insert(from, item);
                return Task::none();
            };
            w.items.insert(if top { at } else { at + 1 }, item);
            self.persist_wins();
            return Task::none();
        }
        let Some(det) = self.detail_mut(&d.session) else {
            return Task::none();
        };
        let Some(from) = det.items.iter().position(|(k, _)| *k == d.key) else {
            return Task::none();
        };
        let item = det.items.remove(from);
        let Some(at) = det.items.iter().position(|(k, _)| *k == target) else {
            det.items.insert(from, item);
            return Task::none();
        };
        det.items.insert(if top { at } else { at + 1 }, item);
        self.persist_detail(&d.session);
        Task::none()
    }
}

/// Wraps an item row: a right-click opens its menu at the pointer.
pub fn with_menu<'a>(row: El<'a>, sid: &str, key: &ItemKey) -> El<'a> {
    let (sid, key) = (sid.to_owned(), key.clone());
    meninx_views::Interact::new(row)
        .absolute()
        .on_right_press(move |at| {
            Message::ItemMenu(Some(ItemMenu {
                session: sid.clone(),
                key: key.clone(),
                at,
            }))
        })
        .into()
}

impl ServerApp {
    pub(crate) fn on_item_menu(&mut self, m: Option<ItemMenu>) -> Task<Message> {
        if m.is_some() {
            // Opened from a message of that window (`Message::In`): it stays in that window.
            self.item_menu_host = self.ui_host;
            // 열린 항목 stays open under it (`on_top`); the rail's own menu goes.
            self.rail_menu = false;
        }
        self.item_menu = m;
        Task::none()
    }

    pub(crate) fn on_item_act(&mut self, pc: &mut Pc, act: ItemAct) -> Task<Message> {
        let Some(m) = self.item_menu.take() else {
            return Task::none();
        };
        // Where it goes: every OS (dragging between windows needs the OS pointer).
        if let ItemAct::MoveTo(to) = act {
            let entry = (self.entry_owner(&m.session, &m.key), m.key.clone());
            return match to {
                None => self.new_window(pc, vec![entry], None),
                Some(h) => self.move_entries(pc, vec![entry], h, None),
            };
        }
        let sid = m.session.as_str();
        let Some(live) = self.live(sid) else {
            return Task::none();
        };
        let path = match &m.key {
            ItemKey::File(p)
            | ItemKey::Diff { path: p, .. }
            | ItemKey::Compare(p)
            | ItemKey::Commit { path: Some(p), .. } => Some(p.clone()),
            _ => None,
        };
        // The file on the server's disk: the repo's worktree + the repo-relative path.
        let abs = path.as_deref().and_then(|q| {
            let (repo, rel) = split_q(q);
            live.info
                .repos
                .iter()
                .find(|r| r.repo == repo)
                .map(|r| native(&format!("{}/{rel}", r.path.trim_end_matches(['/', '\\']))))
        });
        let rel = path.as_deref().map(|q| split_q(q).1.to_owned());
        let (sha, subject) = match &m.key {
            ItemKey::Commit { sha, .. } => (
                Some(sha.clone()),
                commit_info(&m.key, live).map(|c| c.subject.clone()),
            ),
            _ => (None, None),
        };
        let url = match &m.key {
            ItemKey::Browser(id) => self
                .browser(live, *id)
                .map(|b| b.url_input.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let copy = |this: &mut Self, s: Option<String>, done: String| -> Task<Message> {
            let Some(s) = s else {
                return Task::none();
            };
            if let Some(d) = this.detail_mut(sid) {
                d.toast(crate::notices::Tone::Success, done);
            }
            iced::clipboard::write(s).discard()
        };
        match act {
            ItemAct::Attach => {
                if !self.can_attach(sid) {
                    return Task::none();
                }
                match &m.key {
                    ItemKey::Commit { repo, .. } => {
                        let Some(c) = commit_info(&m.key, live).cloned() else {
                            return Task::none();
                        };
                        // Several worktrees: say which one the commit is in.
                        let worktree = (live.info.repos.len() > 1)
                            .then(|| live.info.repos.iter().find(|r| r.repo == *repo))
                            .flatten()
                            .map(|r| r.path.clone());
                        let label = crate::composer::ref_label(&format!("{} {}", c.short, c.subject));
                        let text = crate::changes_actions::commit_ref(&c, worktree.as_deref());
                        self.deliver_ref(pc, sid, &label, &text)
                    }
                    ItemKey::Browser(_) => {
                        let url = url.trim().to_owned();
                        if url.is_empty() {
                            return Task::none();
                        }
                        self.deliver_ref(pc, sid, &crate::composer::ref_label(&url), &url)
                    }
                    _ => {
                        // A file of a folder behind a command prefix: attached as a copy the
                        // agent can read (`explore_actions.rs`).
                        if let Some((repo, rel)) = path.as_deref().map(split_q)
                            && crate::via_ui::root_of(live, repo).is_some()
                        {
                            let dest = self.attach_dest(sid);
                            return self.attach_via(sid, repo, vec![rel.to_owned()], dest);
                        }
                        // The server's path separators (a remote server may differ from this computer).
                        let Some(file) = path.as_deref().and_then(|q| {
                            let (repo, rel) = split_q(q);
                            self.explore_abs(sid, repo, rel)
                        }) else {
                            return Task::none();
                        };
                        let dest = self.attach_dest(sid);
                        self.deliver(pc, sid, &file, dest)
                    }
                }
            }
            ItemAct::CopyPath => copy(self, abs, tr::item_copied_path()),
            ItemAct::CopyRelPath => copy(self, rel, tr::item_copied_rel()),
            ItemAct::CopySha => copy(self, sha, tr::item_copied_sha()),
            ItemAct::CopySubject => copy(self, subject, tr::item_copied_subject()),
            ItemAct::CopyUrl => copy(self, Some(url), tr::item_copied_url()),
            // Handled above.
            ItemAct::MoveTo(_) => Task::none(),
            ItemAct::ToggleCommon => {
                self.toggle_common(m.session.clone(), m.key.clone());
                Task::none()
            }
            ItemAct::CopyCommand => {
                let cmd = match &m.key {
                    ItemKey::Terminal(id) => self
                        .live(sid)
                        .and_then(|l| self.find_uterm(l, id))
                        .map(|t| t.info.command.clone()),
                    _ => None,
                };
                copy(self, cmd, tr::item_copied_command())
            }
            ItemAct::RevealExplore => {
                let Some(q) = path else {
                    return Task::none();
                };
                self.set_side(pc, true);
                let side = self.on_detail(pc, m.session.clone(), DetailMsg::Side(SideTab::Explore));
                Task::batch([side, self.tree_reveal(pc, sid, &q)])
            }
            ItemAct::RevealOs | ItemAct::OpenVsCode | ItemAct::OpenExternal => {
                let r = match act {
                    ItemAct::RevealOs => abs.as_deref().map(reveal_in_file_manager),
                    ItemAct::OpenVsCode => abs.as_deref().map(open_in_vscode),
                    _ => Some(open_url(&url)),
                };
                if let Some(Err(e)) = r {
                    let msg = match act {
                        ItemAct::RevealOs => tr::item_reveal_os_failed(&e),
                        ItemAct::OpenVsCode => tr::item_vscode_failed(&e),
                        _ => tr::item_external_failed(&e),
                    };
                    if let Some(d) = self.detail_mut(sid) {
                        d.toast(crate::notices::Tone::Error, msg);
                    }
                }
                Task::none()
            }
        }
    }

    /// The open item menu as a layer over the window of `host`: `space()` when it is not shown
    /// there (it opens in the window it was asked from).
    pub(crate) fn item_menu_layer<'p>(&'p self, pc: &'p Pc, host: Host) -> El<'p> {
        let Some(m) = &self.item_menu else {
            return space().boxed();
        };
        if self.item_menu_host != host {
            return space().boxed();
        }
        let Some(live) = self.live(&m.session) else {
            return space().boxed();
        };
        let sid = m.session.as_str();
        let local = self.target.local;
        let entry = |label: String, msg: Option<Message>| -> El<'_> {
            let fg = if msg.is_some() { style::TEXT } else { style::FAINT };
            button(text(label).size(13).color(fg))
                .padding([5, 10])
                .height(ITEM_H)
                .width(Fill)
                .style(style::row(false))
                .on_press_maybe(msg)
                .boxed()
        };
        let act = |a: ItemAct| Some(Message::ItemAct(a));
        // Rules are 1 px tall, not a row: counted apart for the menu's height.
        let rules = std::cell::Cell::new(0u16);
        let rule = || -> El<'_> {
            rules.set(rules.get() + 1);
            container(space())
                .height(1)
                .width(Fill)
                .style(style::bg(style::BORDER))
                .boxed()
        };
        let close = |set: CloseSet| Some(Message::Detail(sid.to_owned(), DetailMsg::CloseSome(set)));
        let mut items: Vec<El<'_>> = Vec::new();
        // 입력창에 첨부 (Explore's tree, the History commit menu): not for terminals.
        if !matches!(m.key, ItemKey::Terminal(_)) {
            items.push(entry(tr::attach_to_input(), self.can_attach(sid).then(|| Message::ItemAct(ItemAct::Attach))));
            items.push(rule());
        }
        // 공용 items are everyone's already; others can be pinned for every session.
        let global = match &m.key {
            ItemKey::Browser(id) => self.global_browsers.iter().any(|b| b.id == *id),
            ItemKey::Terminal(id) => id.starts_with("g:t"),
            _ => false,
        };
        if !global {
            let pinned = self.is_common(&m.session, &m.key);
            items.push(entry(
                if pinned { tr::common_unpin() } else { tr::common_pin() },
                act(ItemAct::ToggleCommon),
            ));
            items.push(rule());
        }
        match &m.key {
            ItemKey::Terminal(id) => {
                items.push(entry(tr::uterm_copy_command(), act(ItemAct::CopyCommand)));
                if self.find_uterm(live, id).is_some_and(|t| t.info.state == meninx_client::SessionState::Running) {
                    items.push(entry(
                        tr::uterm_stop(),
                        Some(Message::UTerm(crate::uterm::UTermMsg::Stop(id.clone()))),
                    ));
                }
            }
            ItemKey::Browser(_) => {
                items.push(entry(tr::item_copy_url(), act(ItemAct::CopyUrl)));
                items.push(entry(tr::item_open_external(), act(ItemAct::OpenExternal)));
            }
            ItemKey::Commit { path: None, .. } => {
                items.push(entry(tr::item_copy_sha(), act(ItemAct::CopySha)));
                items.push(entry(tr::item_copy_subject(), act(ItemAct::CopySubject)));
            }
            ItemKey::Commit { path: Some(_), .. } => {
                items.push(entry(tr::item_copy_sha(), act(ItemAct::CopySha)));
                items.push(entry(tr::item_copy_subject(), act(ItemAct::CopySubject)));
                items.push(rule());
                items.push(entry(tr::item_copy_rel(), act(ItemAct::CopyRelPath)));
                items.push(entry(tr::chg_reveal(), act(ItemAct::RevealExplore)));
            }
            _ => {
                items.push(entry(tr::item_copy_path(), act(ItemAct::CopyPath)));
                items.push(entry(tr::item_copy_rel(), act(ItemAct::CopyRelPath)));
                items.push(entry(tr::chg_reveal(), act(ItemAct::RevealExplore)));
                // A file that is not on this PC's disk (another server, an SSH host, behind a
                // prefix: where Explore offers 다운로드…) has no place in its file manager.
                let on_pc = match &m.key {
                    ItemKey::File(q) | ItemKey::Diff { path: q, .. } | ItemKey::Compare(q) => !self.can_download(sid, split_q(q).0),
                    _ => local,
                };
                if on_pc {
                    items.push(entry(reveal_os_label(), Some(Message::ItemAct(ItemAct::RevealOs))));
                }
                items.push(entry(tr::item_open_vscode(), on_pc.then(|| Message::ItemAct(ItemAct::OpenVsCode))));
                if !local {
                    items.push(remote_note(&self.server_name));
                }
            }
        }
        // On only when they would close something in this list (`close_some_keys`).
        let can = |set: CloseSet| !self.close_some_keys(sid, &set, host).is_empty();
        let others = can(CloseSet::Others(m.key.clone()));
        let idle = can(CloseSet::Idle);
        let any = can(CloseSet::All);
        // 창으로 옮기기: a new window, the app window, the other detached windows.
        items.push(rule());
        let here = self.host_of(&self.entry_owner(sid, &m.key), &m.key);
        items.push(entry(tr::item_move_new_window(), Some(Message::ItemAct(ItemAct::MoveTo(None)))));
        if here != Host::Main {
            items.push(entry(tr::item_move_to_app(), Some(Message::ItemAct(ItemAct::MoveTo(Some(Host::Main))))));
        }
        for n in self.wins().into_iter().filter(|n| Host::Win(*n) != here) {
            items.push(entry(
                tr::item_move_to_window(&n.to_string()),
                Some(Message::ItemAct(ItemAct::MoveTo(Some(Host::Win(n))))),
            ));
        }
        items.push(rule());
        if let ItemKey::Terminal(id) = &m.key {
            let running = live
                .uterm(id)
                .is_some_and(|t| t.info.state == meninx_client::SessionState::Running);
            items.push(entry(
                if running { tr::uterm_stop_remove() } else { tr::uterm_remove() },
                Some(Message::UTerm(crate::uterm::UTermMsg::Remove(id.clone()))),
            ));
        } else {
            items.push(entry(
                tr::close(),
                Some(Message::Detail(sid.to_owned(), DetailMsg::Close(m.key.clone()))),
            ));
        }
        items.push(entry(tr::close_others(), others.then(|| close(CloseSet::Others(m.key.clone()))).flatten()));
        items.push(entry(tr::close_idle(), idle.then(|| close(CloseSet::Idle)).flatten()));
        items.push(entry(tr::close_all(), any.then(|| close(CloseSet::All)).flatten()));

        // Rows of ITEM_H (the remote note is about one) and 1 px rules, 1 px apart, padding 4.
        let n = items.len() as f32;
        let rules = f32::from(rules.get());
        let h = (n - rules) * ITEM_H + rules + (n - 1.0).max(0.0) + 8.0;
        let card = container(Column::with_children(items).spacing(1))
            .padding(4)
            .width(MENU_W)
            .style(style::modal_card);
        // Kept inside the window.
        let win = match host {
            Host::Win(n) => pc.dwin(n).map_or(pc.win.size, |w| w.size),
            Host::Main => pc.win.size,
        };
        // Flipped to the left / upwards near an edge.
        let iced::Point { x, y } = meninx_views::menu_origin(m.at, iced::Size::new(MENU_W, h), win);
        let backdrop = mouse_area(space().width(Fill).height(Fill))
            .on_press(Message::ItemMenu(None))
            .on_right_press(Message::ItemMenu(None));
        // Above an open pop-over too (열린 항목, the list it may come from).
        let card = crate::side_popover::on_top(card.boxed());
        stack![backdrop, pin(card).x(x).y(y).width(Fill).height(Fill)]
            .width(Fill)
            .height(Fill)
            .boxed()
    }
}

/// The faint line under menu entries that need the files on this PC (탐색기에서 열기, VS Code,
/// 작업 폴더 열기), shown when the server is another machine: why they are off.
pub(crate) fn remote_note<'a>(server: &str) -> Element<'a, Message> {
    container(text(tr::remote_files_note(server)).size(11).color(style::FAINT))
        .padding([3, 10])
        .width(Fill)
        .boxed()
}

/// `path` with the platform's separators.
fn native(path: &str) -> String {
    if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    }
}

/// Show `path` selected in the OS file manager.
pub(crate) fn reveal_in_file_manager(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    let r = std::process::Command::new("explorer.exe")
        .arg(format!("/select,{path}"))
        .spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").args(["-R", path]).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let r = std::process::Command::new("xdg-open")
        .arg(std::path::Path::new(path).parent().unwrap_or(std::path::Path::new(path)))
        .spawn();
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// Open `path` in VS Code (its `code` command on the PATH; on macOS, without it, the app bundle).
fn open_in_vscode(path: &str) -> Result<(), String> {
    // `code` is a batch file on Windows: Rust quotes the argument for cmd.exe safely.
    let program = if cfg!(windows) { "code.cmd" } else { "code" };
    let mut cmd = std::process::Command::new(program);
    cmd.arg(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let r = cmd.spawn();
    // macOS: `code` is on the PATH only after VS Code's "Install 'code' command in PATH", and an
    // app started from the Dock has no `/usr/local/bin` on it: open the app bundle instead.
    #[cfg(target_os = "macos")]
    if let Err(e) = &r
        && e.kind() == std::io::ErrorKind::NotFound
    {
        tracing::info!("vscode: `code` not found ({e}); trying open -a \"Visual Studio Code\"");
        return open_vscode_app(path);
    }
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// `open -a "Visual Studio Code" <path>` (macOS). `open` reports a missing app only through its
/// exit status, so it is awaited on a helper thread (the UI thread never blocks) and logged.
#[cfg(target_os = "macos")]
fn open_vscode_app(path: &str) -> Result<(), String> {
    let mut child = std::process::Command::new("open")
        .args(["-a", "Visual Studio Code", path])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || match child.wait() {
        Ok(s) if s.success() => {}
        Ok(s) => tracing::warn!("vscode: open -a \"Visual Studio Code\" failed ({s}): is VS Code installed?"),
        Err(e) => tracing::warn!("vscode: open -a: {e}"),
    });
    Ok(())
}

/// Open an http(s) `url` in the default browser.
fn open_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(url.to_owned());
    }
    #[cfg(windows)]
    let r = std::process::Command::new("explorer.exe").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// "<OS file manager>에서 보기" of the computer the app runs on (the local server's).
fn reveal_os_label() -> String {
    if cfg!(windows) {
        tr::item_reveal_windows()
    } else if cfg!(target_os = "macos") {
        tr::item_reveal_finder()
    } else {
        tr::item_reveal_files()
    }
}
