//! Copies between any two folders the explorer shows (`fs.copy_between`, `docs/via.md`
//! "Copy and paste"): a session's local folder, a 원격(SSH) session's folder over SFTP and a
//! folder behind a command prefix, of the same session or of two. The daemon reads the source
//! and writes the destination, whatever each is; a cut removes the source after its copy. Also
//! the attachment made from a file the agent cannot read by path (`attach.from`).
//!
//! Limits (a clear error instead of a long or huge transfer): [`MAX_ENTRIES`] entries,
//! [`MAX_FILE`] bytes a file, [`MAX_TOTAL`] bytes in all. Links are not copied.

use meninx_core::via::ViaRunner;
use meninx_proto::{EntryKind, FsEntry, ProtoError, Response};

use super::UserCtx;
use super::via_roots::RemoteFs;
use crate::jail::{RootJail, normalize_rel};
use crate::via::fs::ViaFs;

/// Most files and folders one request copies.
pub const MAX_ENTRIES: usize = 5000;
/// The largest file copied (each is held in memory once).
pub const MAX_FILE: u64 = 64 * 1024 * 1024;
/// The most bytes one request copies.
pub const MAX_TOTAL: u64 = 512 * 1024 * 1024;

/// Most folders and files one download lists.
pub const MAX_DOWNLOAD_ENTRIES: usize = 50_000;

/// A folder the explorer shows, as the daemon reaches it.
enum Store {
    Local(RootJail),
    Sftp { host: String, root: String },
    Via { runner: ViaRunner, prefix: String, root: String },
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

fn name_of(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn too_large(path: &str) -> ProtoError {
    ProtoError::new("fs-copy-too-large").arg("path", path).arg("max", (MAX_FILE >> 20).to_string())
}

/// `name`, or `stem copy.ext`, `stem copy 2.ext`, ... (VS Code), the first `taken` does not hold.
fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    std::iter::once(format!("{stem} copy{ext}"))
        .chain((2..).map(|n| format!("{stem} copy {n}{ext}")))
        .find(|c| !taken(c))
        .expect("a free name")
}

/// What a copy does, in order: folders before what is in them.
struct Plan {
    /// (source path, path below the copy's own, is a folder, size).
    items: Vec<(String, String, bool, u64)>,
    bytes: u64,
}

impl UserCtx {
    fn store(&self, session: &str, repo: &str) -> Result<Store, ProtoError> {
        Ok(match self.remote_fs(session, repo)? {
            Some(RemoteFs::Sftp { host, root }) => Store::Sftp { host, root },
            Some(RemoteFs::Via { runner, prefix, root }) => Store::Via { runner, prefix, root },
            None => Store::Local(self.worktree_root(session, repo)?.2),
        })
    }

    fn via_fs<T>(&self, runner: &ViaRunner, prefix: &str, root: &str, f: impl FnOnce(ViaFs<'_>) -> Result<T, ProtoError>) -> Result<T, ProtoError> {
        self.with_via(runner, prefix, |via| f(ViaFs { via, root: root.to_owned() }))
    }

    /// The entry's kind and size (`None`: nothing there).
    fn store_stat(&self, st: &Store, rel: &str) -> Result<Option<(EntryKind, u64)>, ProtoError> {
        let r = match st {
            Store::Local(j) => crate::fsops::stat(j, rel),
            Store::Sftp { host, root } => self.remote().stat(host, root, rel),
            Store::Via { runner, prefix, root } => self.via_fs(runner, prefix, root, |fs| fs.stat(rel)),
        };
        match r {
            Ok(s) => Ok(Some((s.kind, s.size))),
            Err(e) if e.id == "fs-not-found" => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn store_list(&self, st: &Store, dir: &str) -> Result<Vec<FsEntry>, ProtoError> {
        match st {
            Store::Local(j) => crate::fsops::list(j, dir, true, &Default::default()),
            Store::Sftp { host, root } => self.remote().list(host, root, dir),
            Store::Via { runner, prefix, root } => self.via_fs(runner, prefix, root, |fs| fs.list(dir)),
        }
    }

    /// The whole file, refused when it is larger than `max`.
    fn store_read(&self, st: &Store, rel: &str, max: u64, large: &dyn Fn(&str) -> ProtoError) -> Result<Vec<u8>, ProtoError> {
        let bytes = match st {
            Store::Local(j) => {
                let abs = j.resolve_entry(rel)?;
                let m = std::fs::metadata(&abs).map_err(|e| crate::fsops::io_error(rel, &e))?;
                if m.is_dir() {
                    return Err(ProtoError::new("fs-is-a-dir").arg("path", rel));
                }
                if m.len() > max {
                    return Err(large(rel));
                }
                std::fs::read(&abs).map_err(|e| crate::fsops::io_error(rel, &e))?
            }
            Store::Sftp { host, root } => {
                let (bytes, size, _) = self.remote().read_abs(host, &crate::remote::join(root, rel), rel, max + 1)?;
                if size > max {
                    return Err(large(rel));
                }
                bytes
            }
            Store::Via { runner, prefix, root } => {
                let f = self.with_via(runner, prefix, |via| via.read(&crate::remote::join(root, rel), max + 1))?;
                if f.truncated {
                    return Err(large(rel));
                }
                f.bytes
            }
        };
        if bytes.len() as u64 > max {
            return Err(large(rel));
        }
        Ok(bytes)
    }

    /// A new file (an existing one is refused); missing parent folders are made.
    fn store_write(&self, st: &Store, rel: &str, bytes: Vec<u8>) -> Result<(), ProtoError> {
        match st {
            Store::Local(j) => {
                let abs = j.resolve(rel)?;
                let _g = self.write_lock.lock().unwrap();
                if let Some(p) = abs.parent() {
                    std::fs::create_dir_all(p).map_err(|e| crate::fsops::io_error(rel, &e))?;
                }
                use std::io::Write as _;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&abs)
                    .map_err(|e| crate::fsops::io_error(rel, &e))?;
                f.write_all(&bytes).map_err(|e| crate::fsops::io_error(rel, &e))
            }
            Store::Sftp { host, root } => self
                .remote()
                .write_abs(host, &crate::remote::join(root, rel), rel, &bytes, Some(""), true)
                .map(|_| ()),
            Store::Via { runner, prefix, root } => self
                .with_via(runner, prefix, |via| via.write(&crate::remote::join(root, rel), bytes, Some("")))
                .map(|_| ()),
        }
    }

    fn store_mkdir(&self, st: &Store, rel: &str) -> Result<(), ProtoError> {
        match st {
            Store::Local(j) => {
                let abs = j.resolve(rel)?;
                let _g = self.write_lock.lock().unwrap();
                std::fs::create_dir_all(&abs).map_err(|e| crate::fsops::io_error(rel, &e))
            }
            Store::Sftp { host, root } => self.remote().create_dir(host, root, rel),
            Store::Via { runner, prefix, root } => self.via_fs(runner, prefix, root, |fs| fs.create_dir(rel)),
        }
    }

    /// Remove an entry for good, with what is in it.
    fn store_delete(&self, st: &Store, rel: &str) -> Result<(), ProtoError> {
        match st {
            Store::Local(j) => {
                let _g = self.write_lock.lock().unwrap();
                crate::fsops::delete(j, rel, true)
            }
            Store::Sftp { host, root } => self.remote().delete(host, root, rel, true),
            Store::Via { runner, prefix, root } => self.via_fs(runner, prefix, root, |fs| fs.delete(rel, true)),
        }
    }

    /// Everything `from` holds (itself first), within the limits; `budget`: (entries, bytes)
    /// used by the request so far.
    fn plan(&self, st: &Store, from: &str, budget: &mut (usize, u64)) -> Result<Plan, ProtoError> {
        let (kind, size) = self
            .store_stat(st, from)?
            .ok_or_else(|| ProtoError::new("fs-not-found").arg("path", from))?;
        let mut plan = Plan { items: Vec::new(), bytes: 0 };
        let mut add = |plan: &mut Plan, src: String, below: String, dir: bool, size: u64| -> Result<(), ProtoError> {
            if !dir && size > MAX_FILE {
                return Err(too_large(&src));
            }
            budget.0 += 1;
            budget.1 += size;
            if budget.0 > MAX_ENTRIES {
                return Err(ProtoError::new("fs-copy-too-many").arg("max", MAX_ENTRIES.to_string()));
            }
            if budget.1 > MAX_TOTAL {
                return Err(ProtoError::new("fs-copy-too-much").arg("max", (MAX_TOTAL >> 20).to_string()));
            }
            plan.bytes += size;
            plan.items.push((src, below, dir, size));
            Ok(())
        };
        match kind {
            EntryKind::Dir => {
                add(&mut plan, from.to_owned(), String::new(), true, 0)?;
                // Folders still to list: (source, below the copy).
                let mut todo = vec![(from.to_owned(), String::new())];
                while let Some((dir, below)) = todo.pop() {
                    for e in self.store_list(st, &dir)? {
                        let (src, sub) = (join(&dir, &e.name), join(&below, &e.name));
                        match e.kind {
                            EntryKind::Dir => {
                                add(&mut plan, src.clone(), sub.clone(), true, 0)?;
                                todo.push((src, sub));
                            }
                            EntryKind::File => add(&mut plan, src, sub, false, e.size)?,
                            // Links are not copied.
                            _ => {}
                        }
                    }
                }
                // Parents before children whatever the order of listing.
                plan.items.sort_by(|a, b| a.1.matches('/').count().cmp(&b.1.matches('/').count()).then_with(|| a.1.cmp(&b.1)));
            }
            EntryKind::File => add(&mut plan, from.to_owned(), String::new(), false, size)?,
            _ => return Err(ProtoError::new("fs-io").arg("path", from).arg("detail", "a link is not copied")),
        }
        Ok(plan)
    }

    /// `fs.copy_between`: copy `from` (paths of `(from_session, from_repo)`) into the folder
    /// `to_dir` of `(to_session, to_repo)`; with `remove` each source is removed after its
    /// copy (a cut). Answers what was made and which sources could not be removed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fs_copy_between(
        &self,
        from_session: &str,
        from_repo: &str,
        from: &[String],
        to_session: &str,
        to_repo: &str,
        to_dir: &str,
        remove: bool,
    ) -> Result<Response, ProtoError> {
        let src = self.store(from_session, from_repo)?;
        let dst = self.store(to_session, to_repo)?;
        let to_dir = normalize_rel(to_dir)?;
        let local_git = |rel: &str| -> Result<(), ProtoError> {
            if rel.split('/').any(|p| p.eq_ignore_ascii_case(".git")) {
                return Err(crate::jail::denied(rel));
            }
            Ok(())
        };
        if matches!(dst, Store::Local(_)) {
            local_git(&to_dir)?;
        }
        match self.store_stat(&dst, &to_dir)? {
            Some((EntryKind::Dir, _)) => {}
            _ => return Err(ProtoError::new("fs-not-found").arg("path", to_dir.as_str())),
        }
        // The same folder on both sides: a folder is not copied into itself.
        let same = match (&src, &dst) {
            (Store::Local(a), Store::Local(b)) => a.root() == b.root(),
            (Store::Sftp { host: a, root: ra }, Store::Sftp { host: b, root: rb }) => a == b && ra == rb,
            (
                Store::Via { runner: a, prefix: pa, root: ra },
                Store::Via { runner: b, prefix: pb, root: rb },
            ) => a == b && pa == pb && ra == rb,
            _ => false,
        };
        let mut froms = Vec::new();
        for f in from {
            let f = normalize_rel(f)?;
            if f.is_empty() {
                return Err(crate::jail::invalid(&f));
            }
            if matches!(src, Store::Local(_)) {
                local_git(&f)?;
            }
            if same && (to_dir == f || to_dir.starts_with(&format!("{f}/"))) {
                return Err(crate::jail::invalid(&to_dir));
            }
            froms.push(f);
        }
        // Everything is counted before anything is written.
        let mut budget = (0usize, 0u64);
        let mut plans = Vec::new();
        for f in &froms {
            plans.push(self.plan(&src, f, &mut budget)?);
        }
        let via_label = |st: &Store| match st {
            Store::Via { runner, prefix, .. } => Some(format!("{} · {prefix}", runner.label())),
            _ => None,
        };
        let abs = |st: &Store, rel: &str| match st {
            Store::Via { root, .. } | Store::Sftp { root, .. } => crate::remote::join(root, rel),
            Store::Local(_) => rel.to_owned(),
        };
        let mut out = meninx_proto::FsTransfer::default();
        for (f, plan) in froms.iter().zip(plans) {
            let name = free_name(name_of(f), |n| !matches!(self.store_stat(&dst, &join(&to_dir, n)), Ok(None)));
            let top = join(&to_dir, &name);
            self.audit(
                "fs.copy_between",
                &format!("{from_session} {from_repo} {f} -> {to_session} {to_repo} {top} ({} entries, {} bytes)", plan.items.len(), plan.bytes),
            );
            // Through a prefix: audited like its other changes (prefix and path).
            if let Some(label) = via_label(&dst) {
                self.audit("via.fs.copy_in", &format!("{to_session} {label} {}", abs(&dst, &top)));
            }
            for (from, below, is_dir, _) in &plan.items {
                let to = if below.is_empty() { top.clone() } else { join(&top, below) };
                if *is_dir {
                    self.store_mkdir(&dst, &to)?;
                } else {
                    let bytes = self.store_read(&src, from, MAX_FILE, &too_large)?;
                    self.store_write(&dst, &to, bytes)?;
                }
            }
            out.paths.push(top);
            if remove {
                if let Some(label) = via_label(&src) {
                    self.audit("via.fs.delete", &format!("{from_session} {label} {}", abs(&src, f)));
                } else {
                    self.audit_fs("fs.delete", from_session, from_repo, f);
                }
                match self.store_delete(&src, f) {
                    Ok(()) => out.removed.push(f.clone()),
                    Err(e) => {
                        out.kept.push(f.clone());
                        out.kept_error.get_or_insert(e);
                    }
                }
            }
        }
        Ok(Response::FsTransferred(out))
    }

    /// `fs.download_list`: what a download of `paths` holds. What cannot be listed is answered
    /// beside the rest (a download goes on without it).
    pub(crate) fn fs_download_list(&self, session: &str, repo: &str, paths: &[String]) -> Result<Response, ProtoError> {
        let st = self.store(session, repo)?;
        let mut out = meninx_proto::DownloadList::default();
        let fail = |out: &mut meninx_proto::DownloadList, path: &str, error: ProtoError| {
            out.failed.push(meninx_proto::DownloadFailed { path: path.to_owned(), error });
        };
        for p in paths {
            let p = normalize_rel(p)?;
            match self.store_stat(&st, &p) {
                Ok(Some((EntryKind::File, size))) => out.items.push(meninx_proto::DownloadItem { path: p, dir: false, size }),
                Ok(Some((EntryKind::Dir, _))) => {
                    out.items.push(meninx_proto::DownloadItem { path: p.clone(), dir: true, size: 0 });
                    let mut todo = vec![p];
                    while let Some(dir) = todo.pop() {
                        let entries = match self.store_list(&st, &dir) {
                            Ok(e) => e,
                            Err(e) => {
                                fail(&mut out, &dir, e);
                                continue;
                            }
                        };
                        for e in entries {
                            let path = join(&dir, &e.name);
                            match e.kind {
                                EntryKind::Dir => {
                                    out.items.push(meninx_proto::DownloadItem { path: path.clone(), dir: true, size: 0 });
                                    todo.push(path);
                                }
                                EntryKind::File => out.items.push(meninx_proto::DownloadItem { path, dir: false, size: e.size }),
                                // Links are not downloaded.
                                _ => {}
                            }
                        }
                        if out.items.len() > MAX_DOWNLOAD_ENTRIES {
                            return Err(ProtoError::new("fs-copy-too-many").arg("max", MAX_DOWNLOAD_ENTRIES.to_string()));
                        }
                    }
                }
                // A link, or nothing there.
                Ok(Some(_)) => fail(&mut out, &p, ProtoError::new("fs-io").arg("path", p.as_str()).arg("detail", "a link is not downloaded")),
                Ok(None) => fail(&mut out, &p, ProtoError::new("fs-not-found").arg("path", p.as_str())),
                Err(e) => fail(&mut out, &p, e),
            }
        }
        // A folder before what is in it, whatever the order of listing.
        out.items.sort_by(|a, b| a.path.matches('/').count().cmp(&b.path.matches('/').count()).then_with(|| a.path.cmp(&b.path)));
        Ok(Response::DownloadList(out))
    }

    /// `fs.download_read`: a piece of a file for the app to write on its own machine. A local
    /// file is read where asked; a file over SFTP or behind a prefix is read whole once (at
    /// most [`MAX_FILE`]) and kept while its pieces are asked for. Audited once a file (its
    /// path, never its content); behind a prefix as `via.fs.download`.
    pub(crate) fn fs_download_read(&self, session: &str, repo: &str, path: &str, offset: u64) -> Result<Response, ProtoError> {
        let rel = normalize_rel(path)?;
        let st = self.store(session, repo)?;
        if offset == 0 {
            match &st {
                Store::Via { runner, prefix, root } => self.audit(
                    "via.fs.download",
                    &format!("{session} {} · {prefix} {}", runner.label(), crate::remote::join(root, &rel)),
                ),
                _ => self.audit_fs("fs.download", session, repo, &rel),
            }
        }
        let chunk = meninx_proto::ATTACH_CHUNK;
        if let Store::Local(j) = &st {
            use std::io::{Read as _, Seek as _};
            if rel.split('/').any(|p| p.eq_ignore_ascii_case(".git")) {
                return Err(crate::jail::denied(&rel));
            }
            let abs = j.resolve_entry(&rel)?;
            let io = |e: std::io::Error| crate::fsops::io_error(&rel, &e);
            let mut f = std::fs::File::open(&abs).map_err(io)?;
            let total = f.metadata().map_err(io)?.len();
            f.seek(std::io::SeekFrom::Start(offset)).map_err(io)?;
            let mut data = Vec::with_capacity(chunk.min(total.saturating_sub(offset) as usize));
            f.take(chunk as u64).read_to_end(&mut data).map_err(io)?;
            let eof = offset + data.len() as u64 >= total;
            return Ok(Response::DownloadChunk { data, total, eof });
        }
        let key = format!("{session}\u{0}{repo}\u{0}{rel}");
        let kept = {
            let mut c = self.download.lock().unwrap();
            match c.as_ref() {
                Some((k, bytes)) if *k == key && offset > 0 => Some(bytes.clone()),
                _ => {
                    *c = None;
                    None
                }
            }
        };
        let bytes = match kept {
            Some(b) => b,
            None => {
                let b = std::sync::Arc::new(self.store_read(&st, &rel, MAX_FILE, &too_large)?);
                *self.download.lock().unwrap() = Some((key, b.clone()));
                b
            }
        };
        let total = bytes.len() as u64;
        let from = (offset.min(total)) as usize;
        let to = (from + chunk).min(bytes.len());
        let eof = to == bytes.len();
        if eof {
            *self.download.lock().unwrap() = None;
        }
        Ok(Response::DownloadChunk { data: bytes[from..to].to_vec(), total, eof })
    }

    /// `attach.from`: a file of a folder the agent does not read by path (behind a command
    /// prefix, on an SSH host) copied to the session's attachments; answers where it is.
    pub(crate) fn attach_from(&self, session: &str, from_session: &str, from_repo: &str, path: &str) -> Result<Response, ProtoError> {
        let s = self.resolve_session(session)?;
        let rel = normalize_rel(path)?;
        let st = self.store(from_session, from_repo)?;
        let large = |_: &str| ProtoError::new("attach-too-large").arg("max", (meninx_proto::ATTACH_MAX >> 20).to_string());
        match self.store_stat(&st, &rel)? {
            Some((EntryKind::File, size)) if size > meninx_proto::ATTACH_MAX => return Err(large(&rel)),
            Some((EntryKind::File, _)) => {}
            Some(_) => return Err(ProtoError::new("fs-is-a-dir").arg("path", rel.as_str())),
            None => return Err(ProtoError::new("fs-not-found").arg("path", rel.as_str())),
        }
        let bytes = self.store_read(&st, &rel, meninx_proto::ATTACH_MAX, &large)?;
        let dir = self.paths.session_dir(&s.id.to_string()).join("attachments");
        let io = |e: std::io::Error| ProtoError::new("io").arg("detail", e.to_string());
        std::fs::create_dir_all(&dir).map_err(io)?;
        let name = super::unique_name(&dir, &super::attachment_name(name_of(&rel)));
        let to = dir.join(&name);
        std::fs::write(&to, &bytes).map_err(io)?;
        self.audit("attach.from", &format!("{session}/{name} <- {from_session} {from_repo} {rel}"));
        Ok(Response::AttachPath { name, path: to.display().to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_copy() {
        let taken = ["a.txt", "a copy.txt", "dir", ".env"];
        let t = |n: &str| taken.contains(&n);
        assert_eq!(free_name("b.txt", t), "b.txt");
        assert_eq!(free_name("a.txt", t), "a copy 2.txt");
        assert_eq!(free_name("dir", t), "dir copy");
        assert_eq!(free_name(".env", t), ".env copy");
        assert_eq!((join("", "a"), join("x/y", "a")), ("a".to_owned(), "x/y/a".to_owned()));
        assert_eq!((name_of("x/y/a.txt"), name_of("a")), ("a.txt", "a"));
    }
}
