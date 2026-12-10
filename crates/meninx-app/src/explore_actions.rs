//! Explore's menu and drag actions beyond create / rename (Hermes Desk's `ExploreTree.tsx`):
//! 입력창에 첨부, 잘라내기 / 복사 / 붙여넣기, OS 탐색기에서 보기, 경로 / 상대 경로 / 원격 파일 URL
//! 복사, delete to the recycle bin, and dragging entries (into a folder of the tree: a move;
//! anywhere else: the input box / the agent's input, `composer.rs`).
//!
//! - Cut / copy remember the entries (session, repo, root-relative paths) and, when they are
//!   files of this machine (a local server, a local folder), also put them on the OS clipboard
//!   (Windows Explorer can paste them). Entries of a 원격(SSH) folder or of a folder behind a
//!   command prefix are no files of this machine: only remembered here (their paths go to the
//!   OS clipboard as text, so files copied in the file manager before do not win the paste).
//! - Paste reads the OS clipboard first: files copied in the file manager (not ours) are copied
//!   in from their paths (a local server only); else the remembered entries are pasted,
//!   whichever session, repo or root they are from: a cut inside one folder is a move
//!   (rename), everything else `fs.copy_between` (the server reads the source and writes the
//!   destination; a cut removes the source after, and says so when it could not).
//! - 입력창에 첨부 / a drop on the input: the entry's path; for a folder entered through a
//!   prefix (no path the agent reads) the server copies the file to the session's attachments
//!   (`attach.from`) and that copy is attached.

use crate::pc::Pc;
use std::path::PathBuf;

use iced::Task;
use meninx_client::ProtoError;
use meninx_views::TreeEvent;

use crate::app::{ServerApp, Message};
use crate::detail::{DetailMsg, FsOp, file_name, join, msg};
use crate::i18n::{self, tr};

/// Entries cut or copied in Explore.
#[derive(Debug, Clone)]
pub struct ExploreClip {
    pub session: String,
    pub repo: String,
    /// Root-relative paths.
    pub paths: Vec<String>,
    /// Their absolute server paths (to tell our OS clipboard entries from others).
    pub abs: Vec<String>,
    pub cut: bool,
}

impl ServerApp {
    /// The absolute server path of `rel` in repo `repo` of session `sid` (its worktree).
    pub(crate) fn explore_abs(&self, sid: &str, repo: &str, rel: &str) -> Option<String> {
        let live = self.live(sid)?;
        // A folder entered through a command prefix: the path behind the prefix.
        let base = match crate::via_ui::root_of(live, repo) {
            Some(r) => r.path.clone(),
            None => live.info.repos.iter().find(|x| x.repo == repo).map(|x| x.path.clone())?,
        };
        let sep = if base.contains('\\') { '\\' } else { '/' };
        let base = base.trim_end_matches(['/', '\\']);
        if rel.is_empty() {
            return Some(base.to_owned());
        }
        let rel = if sep == '\\' {
            rel.replace('/', "\\")
        } else {
            rel.to_owned()
        };
        Some(format!("{base}{sep}{rel}"))
    }

    fn explore_toast(&mut self, sid: &str, tone: crate::notices::Tone, text: String) {
        if let Some(d) = self.detail_mut(sid) {
            d.toast(tone, text);
        }
    }

    /// Explore's menu / drag events beyond create and rename.
    pub(crate) fn on_explore_event(&mut self, pc: &mut Pc, sid: &str, repo: &str, ev: TreeEvent) -> Task<Message> {
        let abs = |this: &Self, rels: &[String]| -> Vec<String> {
            rels.iter()
                .filter_map(|r| this.explore_abs(sid, repo, r))
                .collect()
        };
        let is_cut = matches!(ev, TreeEvent::Cut(_));
        let via = self.live(sid).is_some_and(|l| crate::via_ui::root_of(l, repo).is_some());
        // Behind a command prefix there is no file manager and no git remote.
        if via && matches!(ev, TreeEvent::Reveal(_) | TreeEvent::CopyRemoteUrl(_)) {
            self.explore_toast(sid, crate::notices::Tone::Warning, tr::via_unsupported());
            return Task::none();
        }
        match ev {
            TreeEvent::DragStart(paths) => {
                let list = abs(self, &paths);
                crate::script::log(&format!("drag from the tree: {list:?}"));
                // Dropped on the input, entries behind a prefix are attached as copies.
                self.file_drag_via = (via && !list.is_empty()).then(|| (repo.to_owned(), paths));
                self.file_drag = (!list.is_empty()).then(|| (sid.to_owned(), list));
                Task::none()
            }
            TreeEvent::DragEnd => self.end_file_drag(pc),
            TreeEvent::Move { paths, to_dir } => {
                // A move inside the tree is not a drop into the input box.
                self.file_drag = None;
                self.file_drag_via = None;
                self.drop_target = None;
                self.drag_pointer = None;
                self.explore_move(sid, repo, paths, &to_dir)
            }
            TreeEvent::Attach(paths) if via => {
                let dest = self.attach_dest(sid);
                self.attach_via(sid, repo, paths, dest)
            }
            TreeEvent::Attach(paths) => {
                let dest = self.attach_dest(sid);
                let list = abs(self, &paths);
                Task::batch(
                    list.into_iter()
                        .map(|p| self.deliver(pc, sid, &p, dest))
                        .collect::<Vec<_>>(),
                )
            }
            TreeEvent::Cut(paths) | TreeEvent::Copy(paths) if !paths.is_empty() => {
                let cut = is_cut;
                let list = abs(self, &paths);
                let n = paths.len() as i64;
                self.explore_clip = Some(ExploreClip {
                    session: sid.to_owned(),
                    repo: repo.to_owned(),
                    paths,
                    abs: list.clone(),
                    cut,
                });
                self.explore_toast(
                    sid,
                    crate::notices::Tone::Success,
                    if cut {
                        tr::explore_cut_done(n)
                    } else {
                        tr::explore_copied_done(n)
                    },
                );
                if self.explore_on_this_pc(sid, repo) {
                    // The server's files are this machine's: other apps can paste them too.
                    let files: Vec<PathBuf> = list.into_iter().map(PathBuf::from).collect();
                    iced::clipboard::write(iced::clipboard::Content::Files(files)).discard()
                } else {
                    // No files of this machine (another server, an SSH host, behind a prefix):
                    // remembered here only. Their paths as text replace files the OS
                    // clipboard may still hold, which would win the next paste.
                    iced::clipboard::write(list.join("\n")).discard()
                }
            }
            TreeEvent::Cut(_) | TreeEvent::Copy(_) => Task::none(),
            TreeEvent::Paste(dir) => {
                let (s, r) = (sid.to_owned(), repo.to_owned());
                iced::clipboard::read_files().map(move |files| {
                    msg(
                        &s,
                        DetailMsg::ExplorePaste(r.clone(), dir.clone(), files.ok().map(|f| f.to_vec())),
                    )
                })
            }
            TreeEvent::Download(paths) => Task::done(Message::Download(crate::download::DownloadMsg::Ask(
                sid.to_owned(),
                repo.to_owned(),
                paths,
            ))),
            TreeEvent::Reveal(path) => {
                if !self.target.local {
                    self.explore_toast(sid, crate::notices::Tone::Warning, tr::explore_reveal_remote());
                    return Task::none();
                }
                let Some(p) = self.explore_abs(sid, repo, path.as_deref().unwrap_or("")) else {
                    return Task::none();
                };
                if let Err(e) = crate::item_menu::reveal_in_file_manager(&p) {
                    self.explore_toast(sid, crate::notices::Tone::Error, tr::item_reveal_os_failed(&e));
                }
                Task::none()
            }
            TreeEvent::CopyPath(path) => {
                let Some(p) = self.explore_abs(sid, repo, &path) else {
                    return Task::none();
                };
                self.explore_toast(sid, crate::notices::Tone::Success, tr::item_copied_path());
                iced::clipboard::write(p).discard()
            }
            TreeEvent::CopyRelPath(path) => {
                self.explore_toast(sid, crate::notices::Tone::Success, tr::item_copied_rel());
                iced::clipboard::write(path).discard()
            }
            TreeEvent::CopyRemoteUrl(path) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let (s, r, s2) = (sid.to_owned(), repo.to_owned(), sid.to_owned());
                Task::perform(
                    async move { c.git_remote_url(&s, &r, &path).await },
                    move |res| msg(&s2, DetailMsg::RemoteUrl(res)),
                )
            }
            _ => Task::none(),
        }
    }

    /// Move entries into `to_dir` (one rename each; the tree follows each result).
    fn explore_move(&mut self, sid: &str, repo: &str, paths: Vec<String>, to_dir: &str) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        crate::script::log(&format!("move {paths:?} -> {to_dir:?}"));
        let tasks: Vec<Task<Message>> = paths
            .into_iter()
            .map(|from| {
                let to = join(to_dir, file_name(&from));
                let op = FsOp::Renamed {
                    from: from.clone(),
                    to: to.clone(),
                };
                let (c, s, r, s2, r2) = (c.clone(), sid.to_owned(), repo.to_owned(), sid.to_owned(), repo.to_owned());
                Task::perform(async move { c.fs_rename(&s, &r, &from, &to).await }, move |res| {
                    msg(&s2, DetailMsg::FsDone(r2.clone(), op.clone(), res))
                })
            })
            .collect();
        Task::batch(tasks)
    }

    /// Explore's 붙여넣기 into `dir`, with what the OS clipboard held.
    pub(crate) fn explore_paste(
        &mut self,
        sid: &str,
        repo: &str,
        dir: &str,
        os_files: Option<Vec<PathBuf>>,
    ) -> Task<Message> {
        if self.online().is_none() {
            return Task::none();
        }
        let os: Vec<String> = os_files
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.display().to_string())
            .collect();
        let ours = self
            .explore_clip
            .as_ref()
            .is_some_and(|k| !os.is_empty() && k.abs == os);
        // Files copied in the file manager (not ours): copied in from their paths.
        if !os.is_empty() && !ours {
            // Only into a local folder of a local server (`fs.copy` from a path of this PC).
            if !self.explore_on_this_pc(sid, repo) {
                self.explore_toast(sid, crate::notices::Tone::Warning, tr::explore_paste_remote());
                return Task::none();
            }
            return self.explore_copy(sid, repo, os, true, dir);
        }
        let Some(clip) = self.explore_clip.clone() else {
            return Task::none();
        };
        let here = clip.session == sid && clip.repo == repo;
        if clip.cut {
            // A cut moves once.
            self.explore_clip = None;
        }
        if clip.cut && here {
            let movable: Vec<String> = clip
                .paths
                .into_iter()
                .filter(|p| crate::detail::parent(p) != dir && p != dir)
                .collect();
            return self.explore_move(sid, repo, movable, dir);
        }
        // From another session, repo or root (or a copy): the server reads there and writes
        // here, whatever each folder is.
        let Some(c) = self.online() else {
            return Task::none();
        };
        crate::script::log(&format!(
            "paste {:?} of {} {} -> {sid} {repo} {dir:?} (cut {})",
            clip.paths, clip.session, clip.repo, clip.cut
        ));
        let from = (clip.session.clone(), clip.repo.clone());
        let (s, r, d, s2, r2) = (sid.to_owned(), repo.to_owned(), dir.to_owned(), sid.to_owned(), repo.to_owned());
        Task::perform(
            async move { c.fs_copy_between(&clip.session, &clip.repo, clip.paths, &s, &r, &d, clip.cut).await },
            move |res| msg(&s2, DetailMsg::Pasted(r2.clone(), from.clone(), res)),
        )
    }

    /// `fs.copy_between` answered: the tree follows the copies (and, after a cut, the source's
    /// tree the removed entries); a cut whose source could not be removed says so.
    pub(crate) fn explore_pasted(
        &mut self,
        pc: &mut Pc,
        sid: &str,
        repo: &str,
        from: (String, String),
        res: Result<meninx_client::FsTransfer, ProtoError>,
    ) -> Task<Message> {
        let t = match res {
            Ok(t) => t,
            Err(e) => {
                crate::script::log(&format!("paste failed: {e:?}"));
                self.explore_toast(sid, crate::notices::Tone::Error, i18n::proto_error(&e));
                return Task::none();
            }
        };
        crate::script::log(&format!("pasted {:?}, removed {:?}, kept {:?}", t.paths, t.removed, t.kept));
        let mut tasks = Vec::new();
        let n = t.paths.len() as i64;
        for p in t.paths {
            // The tree lists the copy's folder (`is_dir`: nothing is opened).
            tasks.push(self.update(pc, msg(sid, DetailMsg::FsDone(repo.to_owned(), FsOp::Created { path: p, is_dir: true }, Ok(())))));
        }
        let (from_sid, from_repo) = from;
        if self.detail(&from_sid).is_some() {
            for p in t.removed {
                tasks.push(self.update(pc, msg(&from_sid, DetailMsg::FsDone(from_repo.clone(), FsOp::Deleted { path: p }, Ok(())))));
            }
        }
        if t.kept.is_empty() {
            self.explore_toast(sid, crate::notices::Tone::Success, tr::explore_pasted_done(n));
        } else {
            let why = t.kept_error.as_ref().map(i18n::proto_error).unwrap_or_default();
            self.explore_toast(sid, crate::notices::Tone::Warning, tr::explore_cut_kept(t.kept.len() as i64, &why));
        }
        Task::batch(tasks)
    }

    /// Are the entries of `(sid, repo)` files of this machine (a local server's local folder)?
    pub(crate) fn explore_on_this_pc(&self, sid: &str, repo: &str) -> bool {
        self.target.local
            && self
                .live(sid)
                .is_some_and(|l| l.info.remote.is_none() && crate::via_ui::root_of(l, repo).is_none())
    }

    /// Attach files of a folder behind a prefix: the agent reads no path there, so the server
    /// copies each to the session's attachments and that copy is attached (`attach.from`).
    pub(crate) fn attach_via(&mut self, sid: &str, repo: &str, paths: Vec<String>, dest: crate::composer::Dest) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        crate::script::log(&format!("attach from behind a prefix: {paths:?}"));
        Task::batch(paths.into_iter().map(|p| {
            let (c, s, r, s2) = (c.clone(), sid.to_owned(), repo.to_owned(), sid.to_owned());
            Task::perform(async move { c.attach_from(&s, &s, &r, &p).await }, move |res| {
                Message::Composer(crate::composer::ComposerMsg::Uploaded(s2.clone(), dest, res))
            })
        }))
    }

    /// Copy entries (root-relative, or absolute with `external`) into `dir`.
    fn explore_copy(&mut self, sid: &str, repo: &str, from: Vec<String>, external: bool, dir: &str) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        crate::script::log(&format!("copy {from:?} -> {dir:?} (external {external})"));
        let tasks: Vec<Task<Message>> = from
            .into_iter()
            .map(|f| {
                let (c, s, r, d, s2, r2) = (
                    c.clone(),
                    sid.to_owned(),
                    repo.to_owned(),
                    dir.to_owned(),
                    sid.to_owned(),
                    repo.to_owned(),
                );
                Task::perform(async move { c.fs_copy(&s, &r, &f, external, &d).await }, move |res| {
                    // The tree lists the copy's folder (`is_dir`: nothing is opened).
                    let (op, res) = match res {
                        Ok(p) => (FsOp::Created { path: p, is_dir: true }, Ok(())),
                        Err(e) => (
                            FsOp::Created {
                                path: String::new(),
                                is_dir: true,
                            },
                            Err(e),
                        ),
                    };
                    msg(&s2, DetailMsg::FsDone(r2.clone(), op, res))
                })
            })
            .collect();
        Task::batch(tasks)
    }

    /// 원격 파일 URL 복사 answered: on the clipboard, or why not.
    pub(crate) fn remote_url_done(&mut self, sid: &str, r: Result<String, ProtoError>) -> Task<Message> {
        match r {
            Ok(url) => {
                self.explore_toast(sid, crate::notices::Tone::Success, tr::explore_remote_url_copied());
                iced::clipboard::write(url).discard()
            }
            Err(e) => {
                self.explore_toast(sid, crate::notices::Tone::Error, i18n::proto_error(&e));
                Task::none()
            }
        }
    }
}
