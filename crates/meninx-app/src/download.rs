//! Explore's 다운로드… (`docs/via.md` "Download"): entries that are not on this PC's disk (the
//! app is on another Meninx server, a 원격(SSH) folder, a folder behind a command prefix) are
//! written into a folder of this PC. The server lists what the entries hold
//! (`fs.download_list`) and hands each file over in pieces (`fs.download_read`); the app writes
//! them. A name already there gets ` (1)`, ` (2)`, ... (nothing is overwritten). One notice
//! follows each download (files and bytes, 취소 while it runs, 폴더 열기 and what failed at the
//! end); what cannot be read is skipped and the rest goes on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use iced::Task;
use meninx_client::{Client, DownloadItem, ProtoError};

use crate::app::{Message, ServerApp};
use crate::i18n::{self, tr};
use crate::notices::{ActionStyle, Notice, NoticeKey, TaskState, Text};
use crate::pc::Pc;

#[derive(Debug, Clone)]
pub enum DownloadMsg {
    /// 다운로드… of these entries of `(session, repo)`: ask where to.
    Ask(String, String, Vec<String>),
    /// The folder picked (`None`: the dialog was closed).
    Picked(String, String, Vec<String>, Option<PathBuf>),
    /// Download into this folder of this PC.
    Start(String, String, Vec<String>, PathBuf),
    Event(u64, DownloadEvent),
    Cancel(u64),
    /// 폴더 열기 of a finished download.
    Open(PathBuf),
}

/// What a running download reports.
#[derive(Debug, Clone)]
pub enum DownloadEvent {
    /// What it holds: files and bytes.
    Listed(usize, u64),
    /// Done so far: files and bytes.
    Progress(usize, u64),
    Done(Summary),
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub files: usize,
    pub bytes: u64,
    /// What could not be downloaded (its path on the server) and why.
    pub failed: Vec<(String, ProtoError)>,
    pub cancelled: bool,
}

struct Running {
    session: String,
    dir: PathBuf,
    cancel: Arc<AtomicBool>,
    files: usize,
    bytes: u64,
}

/// The downloads running.
#[derive(Default)]
pub struct Downloads {
    next: u64,
    running: HashMap<u64, Running>,
}

impl Downloads {
    /// The downloads running.
    pub(crate) fn ids(&self) -> Vec<u64> {
        self.running.keys().copied().collect()
    }
}

/// `name` in `dir`, or `stem (1).ext`, `stem (2).ext`, ... when it is there (or `taken`).
pub(crate) fn free_name(dir: &Path, name: &str, taken: &[String]) -> String {
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n)) && std::fs::symlink_metadata(dir.join(n)).is_err();
    if free(name) {
        return name.to_owned();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..).map(|n| format!("{stem} ({n}){ext}")).find(|c| free(c)).expect("a free name")
}

/// The entries without those inside another of them (a folder and a file in it: the folder).
pub(crate) fn tops(paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let p = p.trim_matches('/');
        if p.is_empty() || out.iter().any(|o| o == p) {
            continue;
        }
        if paths.iter().any(|o| {
            let o = o.trim_matches('/');
            o != p && p.starts_with(o) && p.as_bytes().get(o.len()) == Some(&b'/')
        }) {
            continue;
        }
        out.push(p.to_owned());
    }
    out
}

/// Where the server's `path` goes on this PC: below the name its top entry got in `dir`.
fn local_path(dir: &Path, names: &[(String, String)], path: &str) -> Option<PathBuf> {
    let (top, name) = names
        .iter()
        .find(|(t, _)| path == t || (path.starts_with(t.as_str()) && path.as_bytes().get(t.len()) == Some(&b'/')))?;
    let mut out = dir.join(name);
    for part in path[top.len()..].split('/').filter(|p| !p.is_empty()) {
        // Names come from a listing; still nothing that leaves the folder.
        if part == ".." || part == "." || part.contains(['\\', ':']) && cfg!(windows) {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

/// The download itself, as a stream of its events.
fn run(
    c: Client,
    session: String,
    repo: String,
    paths: Vec<String>,
    dir: PathBuf,
    cancel: Arc<AtomicBool>,
) -> impl futures::Stream<Item = DownloadEvent> + Send + 'static {
    struct St {
        c: Client,
        session: String,
        repo: String,
        dir: PathBuf,
        cancel: Arc<AtomicBool>,
        names: Vec<(String, String)>,
        items: std::vec::IntoIter<DownloadItem>,
        /// The file being written: its item, where, the bytes written.
        open: Option<(DownloadItem, PathBuf, std::fs::File, u64)>,
        sum: Summary,
    }
    enum Step {
        List(Client, String, String, Vec<String>, PathBuf, Arc<AtomicBool>),
        Run(Box<St>),
        End,
    }
    fn io(path: &str, e: &std::io::Error) -> ProtoError {
        ProtoError::new("fs-io").arg("path", path).arg("detail", e.to_string())
    }
    futures::stream::unfold(Step::List(c, session, repo, paths, dir, cancel), |step| async move {
        use std::io::Write as _;
        let mut st = match step {
            Step::End => return None,
            Step::List(c, session, repo, paths, dir, cancel) => {
                let tops = tops(&paths);
                let list = match c.fs_download_list(&session, &repo, tops.clone()).await {
                    Ok(l) => l,
                    Err(e) => {
                        let sum = Summary { failed: vec![(tops.join(", "), e)], ..Summary::default() };
                        return Some((DownloadEvent::Done(sum), Step::End));
                    }
                };
                // Each entry's own name in the folder, none taken twice.
                let mut names: Vec<(String, String)> = Vec::new();
                for t in &tops {
                    let taken: Vec<String> = names.iter().map(|(_, n)| n.clone()).collect();
                    let name = free_name(&dir, t.rsplit('/').next().unwrap_or(t), &taken);
                    names.push((t.clone(), name));
                }
                let (files, bytes) = list.items.iter().filter(|i| !i.dir).fold((0, 0), |(n, b), i| (n + 1, b + i.size));
                let sum = Summary { failed: list.failed.into_iter().map(|f| (f.path, f.error)).collect(), ..Summary::default() };
                let st = St { c, session, repo, dir, cancel, names, items: list.items.into_iter(), open: None, sum };
                return Some((DownloadEvent::Listed(files, bytes), Step::Run(Box::new(st))));
            }
            Step::Run(st) => st,
        };
        loop {
            if st.cancel.load(Ordering::Relaxed) {
                // What was being written is not a whole file: removed.
                if let Some((_, to, f, _)) = st.open.take() {
                    drop(f);
                    let _ = std::fs::remove_file(to);
                }
                st.sum.cancelled = true;
                return Some((DownloadEvent::Done(st.sum.clone()), Step::End));
            }
            // The next piece of the open file.
            if let Some((item, to, mut f, at)) = st.open.take() {
                let piece = st.c.fs_download_read(&st.session, &st.repo, &item.path, at).await;
                let r = piece.and_then(|(data, _, eof)| f.write_all(&data).map(|()| (data.len() as u64, eof)).map_err(|e| io(&item.path, &e)));
                match r {
                    Ok((n, eof)) => {
                        st.sum.bytes += n;
                        if eof {
                            st.sum.files += 1;
                        } else {
                            st.open = Some((item, to, f, at + n));
                        }
                        return Some((DownloadEvent::Progress(st.sum.files, st.sum.bytes), Step::Run(st)));
                    }
                    Err(e) => {
                        drop(f);
                        let _ = std::fs::remove_file(&to);
                        st.sum.failed.push((item.path, e));
                        continue;
                    }
                }
            }
            let Some(item) = st.items.next() else {
                return Some((DownloadEvent::Done(st.sum.clone()), Step::End));
            };
            let Some(to) = local_path(&st.dir, &st.names, &item.path) else {
                st.sum.failed.push((item.path.clone(), ProtoError::new("path-invalid").arg("path", item.path.as_str())));
                continue;
            };
            let made = if item.dir {
                std::fs::create_dir_all(&to).map(|()| None)
            } else {
                to.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::OpenOptions::new().write(true).create_new(true).open(&to))
                    .map(Some)
            };
            match made {
                Ok(Some(f)) => st.open = Some((item, to, f, 0)),
                Ok(None) => {}
                Err(e) => st.sum.failed.push((item.path.clone(), io(&item.path, &e))),
            }
        }
    })
}

/// This PC's Downloads folder (else the home folder).
pub(crate) fn downloads_dir() -> Option<PathBuf> {
    let u = directories::UserDirs::new()?;
    Some(u.download_dir().unwrap_or(u.home_dir()).to_path_buf())
}

impl ServerApp {
    /// Are the entries of `(sid, repo)` not on this PC's disk (다운로드… is offered)?
    pub(crate) fn can_download(&self, sid: &str, repo: &str) -> bool {
        !self.explore_on_this_pc(sid, repo)
    }

    fn download_key(id: u64) -> NoticeKey {
        NoticeKey::Other(format!("download-{id}"))
    }

    /// The notice of download `id` while it runs.
    fn download_running(&self, pc: &mut Pc, id: u64, done: (usize, u64)) {
        let Some(r) = self.downloads.running.get(&id) else {
            return;
        };
        let (files, bytes, total_files, total_bytes) = (done.0 as i64, done.1, r.files as i64, r.bytes);
        let body = Text::tr(move || {
            tr::download_progress(files, total_files, &crate::detail_view::size_text(bytes), &crate::detail_view::size_text(total_bytes))
        });
        let n = Notice::info(Text::tr(tr::download_running))
            .key(Self::download_key(id))
            .session(r.session.clone())
            .task(TaskState::Running)
            .body(body)
            .action(Text::tr(tr::cancel), Message::Download(DownloadMsg::Cancel(id)), ActionStyle::Normal)
            .quiet()
            .toast_with_actions();
        pc.notices.push(n.server(self.server_id.clone()));
    }

    pub(crate) fn on_download(&mut self, pc: &mut Pc, m: DownloadMsg) -> Task<Message> {
        match m {
            DownloadMsg::Ask(sid, repo, paths) => {
                if paths.is_empty() || self.online().is_none() {
                    return Task::none();
                }
                let title = tr::download_pick_title();
                Task::perform(
                    async move {
                        let mut d = rfd::AsyncFileDialog::new().set_title(title);
                        if let Some(dir) = downloads_dir() {
                            d = d.set_directory(dir);
                        }
                        d.pick_folder().await.map(|f| f.path().to_path_buf())
                    },
                    move |dir| Message::Download(DownloadMsg::Picked(sid.clone(), repo.clone(), paths.clone(), dir)),
                )
            }
            DownloadMsg::Picked(sid, repo, paths, dir) => match dir {
                Some(dir) => self.on_download(pc, DownloadMsg::Start(sid, repo, paths, dir)),
                None => Task::none(),
            },
            DownloadMsg::Start(sid, repo, paths, dir) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                self.downloads.next += 1;
                let id = self.downloads.next;
                crate::script::log(&format!("download {id}: {paths:?} of {sid} {repo} -> {}", dir.display()));
                let cancel = Arc::new(AtomicBool::new(false));
                self.downloads.running.insert(
                    id,
                    Running {
                        session: sid.clone(),
                        dir: dir.clone(),
                        cancel: cancel.clone(),
                        files: 0,
                        bytes: 0,
                    },
                );
                self.download_running(pc, id, (0, 0));
                Task::run(run(c, sid, repo, paths, dir, cancel), move |e| Message::Download(DownloadMsg::Event(id, e)))
            }
            DownloadMsg::Event(id, DownloadEvent::Listed(files, bytes)) => {
                if let Some(r) = self.downloads.running.get_mut(&id) {
                    r.files = files;
                    r.bytes = bytes;
                }
                crate::script::log(&format!("download {id}: {files} file(s), {bytes} bytes"));
                self.download_running(pc, id, (0, 0));
                Task::none()
            }
            DownloadMsg::Event(id, DownloadEvent::Progress(files, bytes)) => {
                self.download_running(pc, id, (files, bytes));
                Task::none()
            }
            DownloadMsg::Event(id, DownloadEvent::Done(sum)) => {
                let Some(r) = self.downloads.running.remove(&id) else {
                    return Task::none();
                };
                crate::script::log(&format!(
                    "download {id} done: {} file(s), {} bytes, {} failed, cancelled {}: {:?}",
                    sum.files,
                    sum.bytes,
                    sum.failed.len(),
                    sum.cancelled,
                    sum.failed.iter().map(|(p, e)| format!("{p}: {}", e.id)).collect::<Vec<_>>()
                ));
                let (files, failed) = (sum.files as i64, sum.failed.len() as i64);
                let size = crate::detail_view::size_text(sum.bytes);
                let n = if sum.cancelled {
                    Notice::warning(Text::tr(move || tr::download_cancelled(files)))
                } else if failed > 0 {
                    Notice::warning(Text::tr(move || tr::download_done_failed(files, failed)))
                } else {
                    let size = size.clone();
                    Notice::success(Text::tr(move || tr::download_done(files, &size)))
                };
                // The folder, and what failed (the first few, with the reason).
                let shown: Vec<(String, ProtoError)> = sum.failed.iter().take(8).cloned().collect();
                let more = sum.failed.len().saturating_sub(shown.len()) as i64;
                let dir = r.dir.display().to_string();
                let body = Text::tr(move || {
                    let mut lines = vec![dir.clone()];
                    lines.extend(shown.iter().map(|(p, e)| format!("{p}: {}", i18n::proto_error(e))));
                    if more > 0 {
                        lines.push(tr::download_failed_more(more));
                    }
                    lines.join("\n")
                });
                let n = n
                    .key(Self::download_key(id))
                    .session(r.session)
                    .task(if sum.cancelled || failed > 0 { TaskState::Failed } else { TaskState::Done })
                    .body(body)
                    .action(Text::tr(tr::download_open_folder), Message::Download(DownloadMsg::Open(r.dir)), ActionStyle::Primary)
                    .toast_with_actions();
                self.notify(pc, n);
                Task::none()
            }
            DownloadMsg::Cancel(id) => {
                if let Some(r) = self.downloads.running.get(&id) {
                    crate::script::log(&format!("download {id}: cancel"));
                    r.cancel.store(true, Ordering::Relaxed);
                }
                Task::none()
            }
            DownloadMsg::Open(dir) => {
                if let Err(e) = crate::item_menu::reveal_in_file_manager(&dir.display().to_string()) {
                    self.notify(pc, Notice::error(Text::tr(move || tr::item_reveal_os_failed(&e))).toast());
                }
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_places_on_this_pc() {
        let dir = std::env::temp_dir().join(format!("meninx-download-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        std::fs::write(dir.join("a (1).txt"), "").unwrap();
        // Nothing is overwritten: a taken name gets ` (n)` before its extension.
        assert_eq!(free_name(&dir, "b.txt", &[]), "b.txt");
        assert_eq!(free_name(&dir, "a.txt", &[]), "a (2).txt");
        assert_eq!(free_name(&dir, "logs", &[]), "logs (1)");
        assert_eq!(free_name(&dir, "b.txt", &["B.TXT".into()]), "b (1).txt", "two entries of one name in one download");
        assert_eq!(free_name(&dir, ".env", &[".env".into()]), ".env (1)");
        // A folder and what is in it: the folder only.
        let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(tops(&own(&["a/b", "a", "ab", "a/b/c", "x/y", "a"])), own(&["a", "ab", "x/y"]));
        // Below the name its top entry got.
        let names = vec![("x/logs".to_owned(), "logs (1)".to_owned()), ("x/a.txt".to_owned(), "a (2).txt".to_owned())];
        assert_eq!(local_path(&dir, &names, "x/logs"), Some(dir.join("logs (1)")));
        assert_eq!(local_path(&dir, &names, "x/logs/deep/f.bin"), Some(dir.join("logs (1)").join("deep").join("f.bin")));
        assert_eq!(local_path(&dir, &names, "x/a.txt"), Some(dir.join("a (2).txt")));
        assert_eq!(local_path(&dir, &names, "x/logs/../../up"), None);
        assert_eq!(local_path(&dir, &names, "x/logs2/f"), None, "not below a top entry");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
