//! Folders entered through a command prefix in the app (`docs/via.md` "Explorer"): the roots a
//! session's explorer shows beside its own folder (`via.root_add` / `via.root_remove`, kept
//! with the session), the file requests of such a root and of a 원격(SSH) session created
//! with 들어가기, container detection for the dialogs (`via.detect`) and the server's saved
//! 들어가기 (`via.entries`). These are the user's own actions in the app: no approval is asked
//! (unlike an agent's `via`, `remote_tools.rs`); every change is audited.

use meninx_core::via::{ViaEntry, ViaRoot, ViaRunner};
use meninx_core::{Session, SessionId};
use meninx_proto::{Notify, ProtoError, Request, Response};

use super::{UserCtx, core_error};
use crate::via::fs::ViaFs;
use crate::via::{Prefix, Runner, Via};

/// The agent tool that opens a folder behind a prefix in its session's explorer (`docs/via.md`
/// "세션에 맡기기"): the user's `via.root_add`, asked first.
pub const TOOL_EXPLORER_OPEN: &str = "meninx_explorer_open_via";
/// An agent opening a folder in the explorer: asked per session, target `<where> · <prefix>`
/// and action `<path>`.
pub(crate) const CAP_EXPLORER_VIA: &str = "explorer.via";

pub fn tools() -> Vec<meninx_proto::AgentTool> {
    vec![meninx_proto::AgentTool {
        name: TOOL_EXPLORER_OPEN.into(),
        description: "Open a folder in this session's explorer (the app's file tree) through a \
                      command prefix, so the user can browse and edit it there with the prefix's \
                      permissions: for a folder the explorer could not list. `via`: the prefix \
                      (`docker exec -i -u <uid>:<gid> <container>`, `kubectl exec -i … --`, `sudo \
                      -n -u <user>`), run on the session's SSH host (원격(SSH) session) or on this \
                      PC; `path`: the folder as seen behind the prefix (absolute; inside a \
                      container: the container path). Check first that the prefix lists the \
                      folder. The user is asked in Meninx; a refusal fails the call."
            .into(),
        input_schema: r#"{"type":"object","properties":{"via":{"type":"string","description":"The command prefix to go through."},"path":{"type":"string","description":"Absolute folder path behind the prefix."},"name":{"type":"string","description":"Optional short name shown for the root (default: from the prefix)."}},"required":["via","path"],"additionalProperties":false}"#.into(),
    }]
}

/// How many targets holding a path get their user named (one process each).
const NAMED_TARGETS: usize = 6;

/// What a session's `(session, repo)` file requests reach when it is not a local folder.
pub(crate) enum RemoteFs {
    /// A 원격(SSH) session's folder over SFTP.
    Sftp { host: String, root: String },
    /// A folder behind a prefix.
    Via { runner: ViaRunner, prefix: String, root: String },
}

fn runner_to_proto(r: &ViaRunner) -> meninx_proto::ViaRunner {
    match r {
        ViaRunner::Local => meninx_proto::ViaRunner::Local,
        ViaRunner::Ssh { host } => meninx_proto::ViaRunner::Ssh { host: host.clone() },
    }
}

fn runner_from_proto(r: &meninx_proto::ViaRunner) -> Result<ViaRunner, ProtoError> {
    match r {
        meninx_proto::ViaRunner::Local => Ok(ViaRunner::Local),
        meninx_proto::ViaRunner::Ssh { host } => {
            let host = host.trim();
            if !meninx_core::valid_ssh_target(host, "/") {
                return Err(ProtoError::new("ssh-target-invalid").arg("host", host).arg("path", ""));
            }
            Ok(ViaRunner::Ssh { host: host.to_owned() })
        }
    }
}

fn entry_to_proto(e: &ViaEntry) -> meninx_proto::ViaEntry {
    meninx_proto::ViaEntry {
        name: e.name.clone(),
        runner: runner_to_proto(&e.runner),
        prefix: e.prefix.clone(),
        path: e.path.clone(),
    }
}

/// A root as the app shows it.
pub(crate) fn root_info(r: &ViaRoot) -> meninx_proto::ViaRootInfo {
    let user = Prefix::parse(&r.prefix).ok().and_then(|p| meninx_core::via::prefix_user(p.words()));
    meninx_proto::ViaRootInfo {
        key: r.key(),
        name: r.name.clone(),
        runner: runner_to_proto(&r.runner),
        prefix: r.prefix.clone(),
        path: r.path.clone(),
        user,
    }
}

impl UserCtx {
    /// `meninx_explorer_open_via`; `None`: another tool. The user is asked first (nothing runs
    /// through the prefix before); then it is `via.root_add`, audited as the agent's.
    pub(crate) async fn explorer_tool(
        self: &std::sync::Arc<Self>,
        session: &str,
        tool: &str,
        args: &str,
    ) -> Option<meninx_proto::AgentToolResult> {
        if tool != TOOL_EXPLORER_OPEN {
            return None;
        }
        let res = |text: String, is_error: bool| Some(meninx_proto::AgentToolResult { text, is_error, image: None });
        let args: serde_json::Value = match serde_json::from_str(if args.trim().is_empty() { "{}" } else { args }) {
            Ok(v) => v,
            Err(e) => return res(format!("invalid arguments: {e}"), true),
        };
        let arg = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
        let (Some(via), Some(path)) = (arg("via"), arg("path")) else {
            return res("`via` and `path` are required".into(), true);
        };
        let prefix = match Prefix::parse(via) {
            Ok(p) => p.text(),
            Err(e) => return res(format!("invalid via: {}", e.id), true),
        };
        let path = if path.len() > 1 { path.trim_end_matches('/') } else { path };
        if !meninx_core::via::valid_via_path(path) {
            return res(format!("invalid path `{path}`: give the absolute path of the folder behind the prefix"), true);
        }
        let s = match self.resolve_session(session) {
            Ok(s) => s,
            Err(e) => return res(format!("session not available: {}", e.id), true),
        };
        // Where the prefix runs: the session's SSH host named by `host` (else its first one),
        // else this machine.
        let remotes = s.remotes();
        let runner = match arg("host") {
            Some(h) => match remotes.iter().find(|r| r.host == h) {
                Some(r) => meninx_proto::ViaRunner::Ssh { host: r.host.to_owned() },
                None => return res(format!("`{h}` is not one of this session's SSH hosts"), true),
            },
            None => match remotes.first() {
                Some(r) => meninx_proto::ViaRunner::Ssh { host: r.host.to_owned() },
                None => meninx_proto::ViaRunner::Local,
            },
        };
        let (place, place_words) = match &runner {
            meninx_proto::ViaRunner::Ssh { host } => (host.clone(), format!("on {host}")),
            meninx_proto::ViaRunner::Local => ("local".to_owned(), "on this server's machine".to_owned()),
        };
        let target = format!("{place} · {prefix}");
        let detail = format!(
            "Open the folder\n  {path}\nin this session's explorer through the command prefix\n  {prefix}\n({place_words}). Files there can then be read and changed in the explorer with the permissions of the prefix's user."
        );
        if let Err(why) = self.approve_action(session, CAP_EXPLORER_VIA, &target, path, &detail).await {
            return res(why, true);
        }
        self.audit("explorer.via.open", &format!("{session} {target} {path}"));
        let (me, sid, path, name) = (self.clone(), session.to_owned(), path.to_owned(), arg("name").map(str::to_owned));
        // Blocking: the prefix is run to check the folder.
        let r = tokio::task::spawn_blocking(move || me.via_root_add(&sid, &runner, &prefix, &path, name.as_deref(), false)).await;
        match r {
            Ok(Ok(Response::ViaRoot(root))) => res(
                format!(
                    "opened {} in the session's explorer as `{}` (through {}; root {})",
                    root.path, root.name, root.prefix, root.key
                ),
                false,
            ),
            Ok(Err(e)) => {
                let args: Vec<String> = e.args.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                res(
                    format!(
                        "could not open it ({}{}{}): check with the other tools that the prefix runs and lists the folder, or tell the user why it cannot be opened",
                        e.id,
                        if args.is_empty() { "" } else { "; " },
                        args.join(", ")
                    ),
                    true,
                )
            }
            _ => res("the tool failed".into(), true),
        }
    }

    /// The session whose entered folders `s` shows: the owner of its folder (a shared child
    /// shows its parent's, like the rest of the detail area).
    fn via_owner(&self, s: &Session) -> Session {
        let owner = self.folder_owner(s);
        if owner == s.id {
            return s.clone();
        }
        self.sessions.lock().unwrap().get(&owner).cloned().unwrap_or_else(|| s.clone())
    }

    /// The entered folders of `s` for [`meninx_proto::SessionInfo::via_roots`].
    pub(crate) fn via_root_infos(&self, s: &Session) -> Vec<meninx_proto::ViaRootInfo> {
        if s.via_roots.is_empty() && !s.shared {
            return Vec::new();
        }
        self.via_owner(s).via_roots.iter().map(root_info).collect()
    }

    /// What `(session, repo)` reaches when `repo` is the key of a 원격(SSH) session's remote
    /// folder or of an entered folder; `None`: a local folder (or nothing).
    pub(crate) fn remote_fs(&self, session: &str, repo: &str) -> Result<Option<RemoteFs>, ProtoError> {
        let s = self.resolve_session(session)?;
        if let Some(r) = s.remote_by_key(repo) {
            return Ok(Some(match r.via {
                Some(via) => RemoteFs::Via {
                    runner: ViaRunner::Ssh { host: r.host.to_owned() },
                    prefix: via.to_owned(),
                    root: r.path.to_owned(),
                },
                None => RemoteFs::Sftp {
                    host: r.host.to_owned(),
                    root: r.path.to_owned(),
                },
            }));
        }
        if s.via_roots.is_empty() && !s.shared {
            return Ok(None);
        }
        Ok(self.via_owner(&s).via_root(repo).map(|r| RemoteFs::Via {
            runner: r.runner.clone(),
            prefix: r.prefix.clone(),
            root: r.path.clone(),
        }))
    }

    /// Run `f` with the prefix `prefix` where `runner` says.
    pub(crate) fn with_via<T>(
        &self,
        runner: &ViaRunner,
        prefix: &str,
        f: impl FnOnce(Via<'_>) -> Result<T, ProtoError>,
    ) -> Result<T, ProtoError> {
        let prefix = Prefix::parse(prefix)?;
        match runner {
            ViaRunner::Local => f(Via { runner: Runner::Local, prefix }),
            ViaRunner::Ssh { host } => f(Via {
                runner: Runner::Ssh { remote: self.remote(), host },
                prefix,
            }),
        }
    }

    /// The file requests of a folder behind a prefix. Every change is audited as
    /// `via.fs.<what>` with `<session> <where> · <prefix> <absolute path>` (never the content).
    pub(crate) fn handle_via_files(
        &self,
        req: &Request,
        session: &str,
        runner: &ViaRunner,
        prefix: &str,
        root: &str,
    ) -> Result<Response, ProtoError> {
        self.with_via(runner, prefix, |via| {
            let label = via.label();
            let fs = ViaFs { via, root: root.to_owned() };
            let audit = |what: &str, target: &str| self.audit(&format!("via.fs.{what}"), &format!("{session} {label} {target}"));
            match req {
                Request::FsList { dir, .. } => fs.list(dir).map(Response::Entries),
                Request::FsStat { path, .. } => fs.stat(path).map(Response::Stat),
                Request::FsRead { path, max_bytes, .. } => fs.read(path, *max_bytes).map(Response::File),
                Request::FsWrite {
                    path,
                    content,
                    expected_version,
                    encoding,
                    ..
                } => {
                    audit("write", &fs.abs(path));
                    fs.write(path, content, expected_version.as_deref(), encoding.as_ref())
                        .map(|version| Response::Written { version })
                }
                Request::FsCreateFile { path, content, .. } => {
                    audit("create_file", &fs.abs(path));
                    fs.create_file(path, content).map(|version| Response::Written { version })
                }
                Request::FsCreateDir { path, .. } => {
                    audit("create_dir", &fs.abs(path));
                    fs.create_dir(path).map(|_| Response::Unit)
                }
                Request::FsRename { from, to, .. } => {
                    audit("rename", &format!("{} -> {}", fs.abs(from), fs.abs(to)));
                    fs.rename(from, to).map(|_| Response::Unit)
                }
                // No recycle bin behind a prefix: 삭제 removes for good (the app says so).
                Request::FsDelete { path, recursive, trash, .. } => {
                    audit("delete", &fs.abs(path));
                    fs.delete(path, *recursive || *trash).map(|_| Response::Unit)
                }
                _ => Err(ProtoError::new("not-supported").arg("what", req.method())),
            }
        })
    }

    /// `via.*` requests; `Err(req)`: not one of them.
    #[allow(clippy::result_large_err)] // the request goes back as it came, to the next handler
    pub(crate) fn handle_via(&self, req: Request) -> Result<Result<Response, ProtoError>, Request> {
        Ok(match req {
            Request::ViaRootAdd {
                session,
                runner,
                prefix,
                path,
                name,
                save,
            } => self.via_root_add(&session, &runner, &prefix, &path, name.as_deref(), save),
            Request::ViaRootRemove { session, key } => self.via_root_remove(&session, &key),
            Request::ViaDetect { runner, path } => self.via_detect(&runner, path.as_deref()).map(Response::ViaDetection),
            Request::ViaBrowse { runner, prefix, dir } => self.via_browse(&runner, &prefix, dir.as_deref()).map(Response::Browse),
            Request::ViaEntries => Ok(Response::ViaEntries(
                meninx_core::via::entries(&self.paths).iter().map(entry_to_proto).collect(),
            )),
            Request::ViaEntriesSet { entries } => self.via_entries_set(&entries),
            other => return Err(other),
        })
    }

    fn via_entries_set(&self, entries: &[meninx_proto::ViaEntry]) -> Result<Response, ProtoError> {
        let mut list = Vec::new();
        for e in entries {
            // Only what can run is kept.
            let prefix = Prefix::parse(&e.prefix)?.text();
            let path = e.path.trim();
            if !path.is_empty() && !meninx_core::via::valid_via_path(path) {
                return Err(crate::jail::invalid(path));
            }
            list.push(ViaEntry {
                name: e.name.trim().to_owned(),
                runner: runner_from_proto(&e.runner)?,
                prefix,
                path: path.to_owned(),
            });
        }
        let kept = meninx_core::via::set_entries(&self.paths, &list).map_err(|e| core_error(&e))?;
        self.audit("via.entries.set", &format!("{} entries", kept.len()));
        Ok(Response::ViaEntries(kept.iter().map(entry_to_proto).collect()))
    }

    fn via_root_add(
        &self,
        session: &str,
        runner: &meninx_proto::ViaRunner,
        prefix: &str,
        path: &str,
        name: Option<&str>,
        save: bool,
    ) -> Result<Response, ProtoError> {
        let s = self.resolve_session(session)?;
        let owner = self.via_owner(&s);
        let runner = runner_from_proto(runner)?;
        let parsed = Prefix::parse(prefix)?;
        let prefix = parsed.text();
        let path = match path.trim() {
            "" => "/".to_owned(),
            p if p.len() > 1 => p.trim_end_matches('/').to_owned(),
            p => p.to_owned(),
        };
        if !meninx_core::via::valid_via_path(&path) {
            return Err(crate::jail::invalid(&path));
        }
        let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => n.to_owned(),
            None => meninx_core::via::prefix_name(parsed.words()),
        };
        let root = ViaRoot {
            runner: runner.clone(),
            prefix: prefix.clone(),
            path: path.clone(),
            name: name.clone(),
        };
        let key = root.key();
        if owner.via_root(&key).is_none() {
            // The prefix must run and the folder be one, before it becomes a root.
            let st = self.with_via(&runner, &prefix, |v| v.stat(&path))?;
            if st.kind == meninx_proto::EntryKind::File {
                return Err(ProtoError::new("fs-io").arg("path", path).arg("detail", "not a folder"));
            }
            let added = root.clone();
            self.sessions
                .lock()
                .unwrap()
                .update(&owner.id, move |x| {
                    if x.via_root(&added.key()).is_none() {
                        x.via_roots.push(added);
                    }
                })
                .map_err(|e| core_error(&e))?;
            self.audit("via.root.add", &format!("{} {} · {prefix} {path}", owner.id, runner.label()));
            self.notify(Notify::SessionsChanged);
        }
        if save {
            meninx_core::via::add_entry(
                &self.paths,
                ViaEntry {
                    name,
                    runner,
                    prefix,
                    path,
                },
            )
            .map_err(|e| core_error(&e))?;
        }
        Ok(Response::ViaRoot(root_info(&root)))
    }

    fn via_root_remove(&self, session: &str, key: &str) -> Result<Response, ProtoError> {
        let s = self.resolve_session(session)?;
        let owner: SessionId = self.folder_owner(&s);
        let key = key.to_owned();
        let mut gone = None;
        self.sessions
            .lock()
            .unwrap()
            .update(&owner, |x| {
                if let Some(i) = x.via_roots.iter().position(|r| r.key() == key) {
                    gone = Some(x.via_roots.remove(i));
                }
            })
            .map_err(|e| core_error(&e))?;
        if let Some(r) = gone {
            self.audit("via.root.remove", &format!("{owner} {} · {} {}", r.runner.label(), r.prefix, r.path));
            self.notify(Notify::SessionsChanged);
        }
        Ok(Response::Unit)
    }

    /// `via.browse`: the sub-folders of `dir` behind `prefix` (hidden ones left out).
    fn via_browse(
        &self,
        runner: &meninx_proto::ViaRunner,
        prefix: &str,
        dir: Option<&str>,
    ) -> Result<meninx_proto::BrowseListing, ProtoError> {
        const MAX: usize = 500;
        let path = match dir.map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) if d.len() > 1 => d.trim_end_matches('/').to_owned(),
            Some(d) => d.to_owned(),
            None => "/".to_owned(),
        };
        if !meninx_core::via::valid_via_path(&path) {
            return Err(crate::jail::invalid(&path));
        }
        let runner = runner_from_proto(runner)?;
        let all = self.with_via(&runner, prefix, |v| v.list(&path))?;
        let mut entries: Vec<meninx_proto::BrowseEntry> = all
            .into_iter()
            .filter(|e| e.kind == meninx_proto::EntryKind::Dir && !e.name.starts_with('.'))
            .map(|e| meninx_proto::BrowseEntry {
                path: crate::remote::join(&path, &e.name),
                name: e.name,
                is_git_repo: false,
                is_file: false,
            })
            .collect();
        let truncated = entries.len() > MAX;
        entries.truncate(MAX);
        Ok(meninx_proto::BrowseListing {
            parent: (path != "/").then(|| crate::via::parent_of(&path)),
            path,
            is_git_repo: false,
            entries,
            truncated,
        })
    }

    fn via_detect(&self, runner: &meninx_proto::ViaRunner, path: Option<&str>) -> Result<meninx_proto::ViaDetection, ProtoError> {
        let path = path.map(str::trim).filter(|p| !p.is_empty());
        let runner = runner_from_proto(runner)?;
        let mut d = self.via_detect_raw(&runner, path)?;
        // Who each prefix holding the path runs as (`id -un` behind it; a few targets only).
        for t in d.targets.iter_mut().filter(|t| t.path.is_some()).take(NAMED_TARGETS) {
            let written = Prefix::parse(&t.via).ok().and_then(|p| meninx_core::via::prefix_user(p.words()));
            let name = self
                .with_via(&runner, &t.via, |v| v.exec(None, "id -un 2>/dev/null", std::time::Duration::from_secs(15), 256))
                .ok()
                .filter(|x| x.code == Some(0))
                .map(|x| x.stdout.lines().next().unwrap_or_default().trim().to_owned())
                .unwrap_or_default();
            t.user = crate::via::detect::user_label(written.as_deref(), &name);
        }
        Ok(d)
    }

    fn via_detect_raw(&self, runner: &ViaRunner, path: Option<&str>) -> Result<meninx_proto::ViaDetection, ProtoError> {
        match runner.clone() {
            ViaRunner::Local => Ok(crate::via::detect::local(path)),
            ViaRunner::Ssh { host } => {
                if let Some(p) = path
                    && !meninx_core::via::valid_via_path(p)
                {
                    return Err(crate::jail::invalid(p));
                }
                let script = crate::via::detect::script(path);
                let x = self.remote().exec(&host, "/", &script, std::time::Duration::from_secs(60))?;
                if x.timed_out {
                    return Err(ProtoError::new("ssh-failed").arg("host", host).arg("detail", "timed out"));
                }
                Ok(crate::via::detect::to_proto(&crate::via::detect::parse(&x.stdout)))
            }
        }
    }
}
