//! Showing files to the user and knowing what the user looks at (`docs/open-file.md`):
//! - the agent tool `meninx_open_file`: the daemon resolves the path to a root of the
//!   session's explorer (a repository / work folder, the remote folder, a folder entered
//!   through a command prefix) and checks it is a file there; an app opens it in the editor
//!   (`Notify::AgentRequest`). Nothing is changed and nothing leaves the user's window: no
//!   approval, audited like a canvas (`file.open`).
//! - `ui.report`: each app says what it shows (the selected session's tab in use, the
//!   explorer's selection); the last report of the connected apps is `meninx_session`'s `ui`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use meninx_proto::{AgentTool, AgentToolResult, EntryKind, Request, Response, SessionInfo, UiState, UiTabKind};

use super::UserCtx;
use crate::via::Prefix;

pub use meninx_proto::AGENT_TOOL_OPEN_FILE as TOOL_OPEN_FILE;

/// Longest path or id a report may carry.
const MAX_TEXT: usize = 4096;

pub fn tools() -> Vec<AgentTool> {
    vec![AgentTool {
        name: TOOL_OPEN_FILE.into(),
        description: "Show a file to the user: opens it as an editor tab in this session's \
                      detail area in Meninx (or shows the tab if it is open) and, with `line`, \
                      puts the cursor there. `path`: relative to the session folder or a \
                      repository / work folder of the session, or absolute inside one; in a \
                      원격(SSH) session a path on the host (relative to the remote folder or \
                      absolute inside it). With `via`: a path inside a folder already opened \
                      in the explorer through that command prefix (open one with \
                      `meninx_explorer_open_via` first). Only shows: nothing is changed, no \
                      approval is asked. Fails when the file does not exist, is a folder, is \
                      outside the session's folders, or no Meninx window is open."
            .into(),
        input_schema: r#"{"type":"object","properties":{"path":{"type":"string","description":"The file to show."},"line":{"type":"integer","minimum":1,"description":"1-based line to go to."},"column":{"type":"integer","minimum":1,"description":"1-based column (with line)."},"via":{"type":"string","description":"The command prefix of an explorer root the path is in."}},"required":["path"],"additionalProperties":false}"#.into(),
    }]
}

fn err(t: impl Into<String>) -> AgentToolResult {
    AgentToolResult {
        text: t.into(),
        is_error: true,
        image: None,
    }
}

/// A root of a session's explorer.
#[derive(Debug, Clone, PartialEq)]
enum Root {
    /// A repository's worktree or a work folder on the server's machine.
    Local { key: String, name: String, dir: PathBuf },
    /// A 원격(SSH) session's folder (over SFTP, or behind `via` when created with 들어가기).
    Remote { key: String, host: String, dir: String, via: Option<String> },
    /// A folder entered through a command prefix.
    Via { key: String, name: String, runner: String, prefix: String, dir: String },
}

impl Root {
    fn key(&self) -> &str {
        match self {
            Root::Local { key, .. } | Root::Remote { key, .. } | Root::Via { key, .. } => key,
        }
    }

    /// The full path of root-relative `rel`, as the agent's tools name it.
    fn full(&self, rel: &str) -> String {
        match self {
            Root::Local { dir, .. } => {
                let mut p = dir.clone();
                p.extend(rel.split('/').filter(|c| !c.is_empty()));
                p.display().to_string()
            }
            Root::Remote { dir, .. } | Root::Via { dir, .. } => posix_join(dir, rel),
        }
    }

    /// For the audit log and error texts.
    fn label(&self) -> String {
        match self {
            Root::Local { dir, .. } => dir.display().to_string(),
            Root::Remote { host, dir, via: None, .. } => format!("{host}:{dir}"),
            Root::Remote { host, dir, via: Some(v), .. } => format!("{host} · {v} {dir}"),
            Root::Via { runner, prefix, dir, .. } => format!("{runner} · {prefix} {dir}"),
        }
    }

    fn json(&self) -> serde_json::Value {
        match self {
            Root::Local { name, dir, .. } => serde_json::json!({ "name": name, "folder": dir.display().to_string() }),
            Root::Remote { host, dir, via, .. } => {
                let mut v = serde_json::json!({ "host": host, "folder": dir });
                if let Some(via) = via {
                    v["via"] = serde_json::Value::String(via.clone());
                }
                v
            }
            Root::Via { name, runner, prefix, dir, .. } => {
                serde_json::json!({ "name": name, "via": prefix, "runs_on": runner, "folder": dir })
            }
        }
    }
}

fn posix_join(dir: &str, rel: &str) -> String {
    if rel.is_empty() {
        dir.to_owned()
    } else if dir.ends_with('/') {
        format!("{dir}{rel}")
    } else {
        format!("{dir}/{rel}")
    }
}

/// `path` (absolute, POSIX) relative to folder `dir`; `None`: outside it.
fn posix_rel(dir: &str, path: &str) -> Option<String> {
    let dir = if dir.len() > 1 { dir.trim_end_matches('/') } else { dir };
    let rest = if dir == "/" { path.strip_prefix('/')? } else { path.strip_prefix(dir)? };
    if dir != "/" && !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    clean_rel(rest)
}

/// A relative POSIX path without `.` and empty parts; `None` with `..`.
fn clean_rel(p: &str) -> Option<String> {
    let mut out = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => return None,
            c => out.push(c),
        }
    }
    Some(out.join("/"))
}

/// The explorer roots of a session as its app shows them.
fn roots_of(info: &SessionInfo) -> Vec<Root> {
    let mut out = Vec::new();
    match &info.remote {
        Some(r) => {
            if let Some(repo) = info.repos.first() {
                out.push(Root::Remote {
                    key: repo.repo.clone(),
                    host: r.host.clone(),
                    dir: r.path.clone(),
                    via: r.via.clone().filter(|v| !v.trim().is_empty()),
                });
            }
        }
        None => out.extend(info.repos.iter().map(|r| Root::Local {
            key: r.repo.clone(),
            name: r.name.clone(),
            dir: PathBuf::from(&r.path),
        })),
    }
    out.extend(info.via_roots.iter().map(|r| Root::Via {
        key: r.key.clone(),
        name: r.name.clone(),
        runner: match &r.runner {
            meninx_proto::ViaRunner::Local => "local".to_owned(),
            meninx_proto::ViaRunner::Ssh { host } => host.clone(),
        },
        prefix: r.prefix.clone(),
        dir: r.path.clone(),
    }));
    out
}

/// Where `path` of a call is: the root and the root-relative path. `Err`: what to tell the
/// agent.
fn resolve(roots: &[Root], folder: &str, path: &str, via: Option<&str>) -> Result<(Root, String), String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("`path` is required".into());
    }
    if let Some(via) = via {
        let prefix = Prefix::parse(via).map_err(|e| format!("invalid via: {}", e.id))?.text();
        // The folders open through this prefix: entered ones, and the remote folder of a
        // session created inside it.
        let open: Vec<(&Root, &str)> = roots
            .iter()
            .filter_map(|r| match r {
                Root::Via { prefix: p, dir, .. } if *p == prefix => Some((r, dir.as_str())),
                Root::Remote { via: Some(p), dir, .. } if *p == prefix => Some((r, dir.as_str())),
                _ => None,
            })
            .collect();
        if open.is_empty() {
            let others: Vec<String> = roots
                .iter()
                .filter_map(|r| match r {
                    Root::Via { prefix, dir, .. } => Some(format!("`{prefix}` at {dir}")),
                    _ => None,
                })
                .collect();
            return Err(format!(
                "no folder is open in this session's explorer through `{prefix}`{}: open one with \
                 meninx_explorer_open_via {{via, path}} first (the user is asked), then call this again",
                if others.is_empty() { String::new() } else { format!(" (open: {})", others.join(", ")) }
            ));
        }
        let posix = path.replace('\\', "/");
        if posix.starts_with('/') {
            // The deepest open folder that holds it.
            return open
                .iter()
                .filter_map(|(r, dir)| posix_rel(dir, &posix).map(|rel| ((*r).clone(), rel, dir.len())))
                .max_by_key(|(_, _, depth)| *depth)
                .map(|(r, rel, _)| (r, rel))
                .ok_or_else(|| {
                    let dirs: Vec<&str> = open.iter().map(|(_, d)| *d).collect();
                    format!(
                        "`{path}` is outside the folder(s) open through `{prefix}` ({}): open its folder with meninx_explorer_open_via first",
                        dirs.join(", ")
                    )
                });
        }
        let [(root, _)] = open.as_slice() else {
            return Err(format!("several folders are open through `{prefix}`: give the absolute path behind the prefix"));
        };
        let rel = clean_rel(&posix).ok_or_else(|| format!("`{path}`: `..` is not allowed"))?;
        return Ok(((*root).clone(), rel));
    }
    if let Some(root @ Root::Remote { dir, host, .. }) = roots.first() {
        let posix = path.replace('\\', "/");
        let rel = if posix.starts_with('/') {
            posix_rel(dir, &posix).ok_or_else(|| {
                format!(
                    "`{path}` is outside this session's remote folder {host}:{dir}: the explorer shows only that folder (and folders opened with meninx_explorer_open_via, with `via`)"
                )
            })?
        } else {
            clean_rel(&posix).ok_or_else(|| format!("`{path}`: `..` is not allowed"))?
        };
        return Ok((root.clone(), rel));
    }
    let locals: Vec<(&Root, &Path)> = roots
        .iter()
        .filter_map(|r| match r {
            Root::Local { dir, .. } => Some((r, dir.as_path())),
            _ => None,
        })
        .collect();
    if locals.is_empty() {
        return Err("this session has no repository or work folder whose files Meninx can show".into());
    }
    let inside = |file: &Path| -> Option<(Root, String)> {
        let file = std::fs::canonicalize(file).ok()?;
        locals
            .iter()
            .filter_map(|(r, dir)| {
                let dir = std::fs::canonicalize(dir).ok()?;
                let rel = file.strip_prefix(&dir).ok()?;
                let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                Some(((*r).clone(), parts.join("/"), dir.components().count()))
            })
            .max_by_key(|(_, _, depth)| *depth)
            .map(|(r, rel, _)| (r, rel))
    };
    let given = Path::new(path);
    let folders = || locals.iter().map(|(_, d)| d.display().to_string()).collect::<Vec<_>>().join(", ");
    if given.is_absolute() {
        if !given.exists() {
            return Err(format!("`{path}` does not exist"));
        }
        return inside(given).ok_or_else(|| {
            format!(
                "`{path}` is outside this session's folders ({}): Meninx's editor opens only files inside them (show another file with meninx_canvas kind `file`, or give its content)",
                folders()
            )
        });
    }
    if path.replace('\\', "/").split('/').any(|c| c == "..") {
        return Err(format!("`{path}`: `..` is not allowed"));
    }
    // Relative: to the session folder, then to each repository / work folder.
    let bases = std::iter::once(PathBuf::from(folder)).chain(locals.iter().map(|(_, d)| d.to_path_buf()));
    let mut found_outside = false;
    for base in bases {
        let file = base.join(given);
        if file.exists() {
            match inside(&file) {
                Some(hit) => return Ok(hit),
                None => found_outside = true,
            }
        }
    }
    Err(if found_outside {
        format!(
            "`{path}` is in the session folder but not inside a repository or work folder ({}): Meninx's editor opens only files inside them (show it with meninx_canvas kind `file` instead)",
            folders()
        )
    } else {
        format!("`{path}` does not exist (looked in the session folder {folder} and in {})", folders())
    })
}

/// What the connected apps show (`ui.report`), by app connection; in memory.
#[derive(Default)]
pub(crate) struct UiReports {
    by_conn: Mutex<HashMap<u64, Report>>,
    seq: std::sync::atomic::AtomicU64,
}

struct Report {
    state: UiState,
    /// Unix seconds.
    at: u64,
    /// Order of arrival (two reports within one second).
    seq: u64,
}

impl UserCtx {
    /// `ui.report` of app connection `conn`.
    pub fn ui_report(&self, conn: u64, mut state: UiState) {
        let cut = |s: &mut String| {
            if s.len() > MAX_TEXT {
                let mut end = MAX_TEXT;
                while !s.is_char_boundary(end) {
                    end -= 1;
                }
                s.truncate(end);
            }
        };
        state.selected.truncate(meninx_proto::UI_SELECTED_MAX);
        state.selected.iter_mut().for_each(|e| cut(&mut e.path));
        if let Some(t) = &mut state.tab {
            cut(&mut t.path);
            cut(&mut t.id);
            cut(&mut t.root);
        }
        cut(&mut state.explorer_root);
        let seq = self.ui_reports.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.ui_reports.by_conn.lock().unwrap().insert(
            conn,
            Report {
                state,
                at: meninx_core::now_unix(),
                seq,
            },
        );
    }

    /// App connection `conn` closed: what it showed is gone.
    pub(crate) fn ui_forget(&self, conn: u64) {
        self.ui_reports.by_conn.lock().unwrap().remove(&conn);
    }

    /// `meninx_session`'s answer: the session, plus `ui` (what the app that reported last
    /// shows of it: the tab in use, the explorer's selection; `null` with `ui_note` when no
    /// connected app shows the session).
    pub(crate) fn session_tool(&self, session: &str) -> AgentToolResult {
        let s = match self.resolve_session(session) {
            Ok(s) => s,
            Err(e) => return err(format!("session not available: {e}")),
        };
        let info = self.info(&s);
        let mut v = crate::bridge::session_value(&info);
        let owner = self.folder_owner(&s);
        // The newest report about this session's detail area (shared by its folder's sessions).
        let newest = {
            let reports = self.ui_reports.by_conn.lock().unwrap();
            let mut all: Vec<(u64, u64, UiState)> = reports.values().map(|r| (r.seq, r.at, r.state.clone())).collect();
            all.sort_by_key(|(seq, _, _)| std::cmp::Reverse(*seq));
            all
        };
        let any = !newest.is_empty();
        let mine = newest.into_iter().find(|(_, _, st)| {
            st.session
                .as_deref()
                .and_then(|x| self.resolve_session(x).ok())
                .is_some_and(|x| self.folder_owner(&x) == owner)
        });
        match mine {
            Some((_, at, st)) => v["ui"] = ui_json(&info, &st, at),
            None => {
                v["ui"] = serde_json::Value::Null;
                v["ui_note"] = serde_json::Value::String(
                    if any {
                        "no Meninx window shows this session now"
                    } else {
                        "no Meninx window is connected"
                    }
                    .into(),
                );
            }
        }
        AgentToolResult {
            text: serde_json::to_string_pretty(&v).expect("json"),
            is_error: false,
            image: None,
        }
    }

    /// `meninx_open_file`; `None`: another tool.
    pub(crate) async fn open_file_tool(self: &Arc<Self>, session: &str, tool: &str, args: &str) -> Option<AgentToolResult> {
        if tool != TOOL_OPEN_FILE {
            return None;
        }
        let args: serde_json::Value = match serde_json::from_str(if args.trim().is_empty() { "{}" } else { args }) {
            Ok(v) => v,
            Err(e) => return Some(err(format!("invalid arguments: {e}"))),
        };
        let text = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
        let num = |k: &str| args.get(k).and_then(|v| v.as_u64()).map(|n| n.min(u32::MAX as u64) as u32).unwrap_or(0);
        let Some(path) = text("path") else {
            return Some(err("`path` is required"));
        };
        let (line, column, via) = (num("line"), num("column"), text("via"));
        // Blocking: the session store, the disk, SFTP or the prefix.
        let (me, sid) = (self.clone(), session.to_owned());
        let checked = tokio::task::spawn_blocking(move || -> Result<(Root, String), String> {
            let s = me.resolve_session(&sid).map_err(|e| format!("session not available: {e}"))?;
            let info = me.info(&s);
            let (root, rel) = resolve(&roots_of(&info), &info.root, &path, via.as_deref())?;
            if rel.is_empty() {
                return Err(format!("`{path}` is a folder: give a file"));
            }
            let stat = me.handle_files(Request::FsStat {
                session: sid.clone(),
                repo: root.key().to_owned(),
                path: rel.clone(),
            });
            match stat {
                Ok(Response::Stat(st)) if st.kind == EntryKind::Dir => Err(format!("`{}` is a folder: give a file", root.full(&rel))),
                Ok(Response::Stat(_)) => Ok((root, rel)),
                Ok(_) => Err("the tool failed".into()),
                Err(e) if e.id == "fs-not-found" => Err(format!("`{}` does not exist", root.full(&rel))),
                Err(e) => {
                    let args: Vec<String> = e.args.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                    Err(format!("could not look at `{}` ({}{}{})", root.full(&rel), e.id, if args.is_empty() { "" } else { "; " }, args.join(", ")))
                }
            }
        })
        .await;
        let (root, rel) = match checked {
            Ok(Ok(x)) => x,
            Ok(Err(why)) => return Some(err(why)),
            Err(_) => return Some(err("the tool failed")),
        };
        self.audit("file.open", &format!("{session} {} {rel}", root.label()));
        let app_args = serde_json::json!({ "root": root.key(), "path": rel, "line": line, "column": column }).to_string();
        // One window opens it: the one in use first; a window that does not show the session
        // declines.
        let order: Vec<u64> = self.bridge.apps_by_use().into_iter().map(|(c, _)| c).collect();
        let asked = crate::bridge::ask_apps_in_turn(
            &self.bridge,
            session,
            TOOL_OPEN_FILE,
            app_args,
            order,
            |n| self.notify(n),
            crate::bridge::APP_TIMEOUT,
        )
        .await;
        Some(match asked {
            Ok((_, Ok(how))) => {
                let mut v = serde_json::json!({ "tab": how, "file": root.full(&rel), "in": root.json() });
                if line > 0 {
                    v["line"] = line.into();
                }
                AgentToolResult {
                    text: serde_json::to_string_pretty(&v).expect("json"),
                    is_error: false,
                    image: None,
                }
            }
            Ok((_, Err(why))) => err(why),
            Err(why) => err(why),
        })
    }
}

/// `meninx_session`'s `ui` from a report.
fn ui_json(info: &SessionInfo, st: &UiState, at: u64) -> serde_json::Value {
    let roots = roots_of(info);
    let root = |key: &str| roots.iter().find(|r| r.key() == key);
    // An entry of a root: where it is, as the agent's tools name it.
    let place = |v: &mut serde_json::Value, key: &str, rel: &str| {
        match root(key) {
            Some(r) => {
                v["path"] = serde_json::Value::String(r.full(rel));
                v["relative_path"] = serde_json::Value::String(rel.to_owned());
                match r {
                    Root::Local { name, .. } => v["repository"] = serde_json::Value::String(name.clone()),
                    Root::Remote { host, via, .. } => {
                        v["host"] = serde_json::Value::String(host.clone());
                        if let Some(via) = via {
                            v["via"] = serde_json::Value::String(via.clone());
                        }
                    }
                    Root::Via { prefix, runner, .. } => {
                        v["via"] = serde_json::Value::String(prefix.clone());
                        v["runs_on"] = serde_json::Value::String(runner.clone());
                    }
                }
            }
            // A root closed since the report.
            None => v["relative_path"] = serde_json::Value::String(rel.to_owned()),
        }
    };
    let tab = match &st.tab {
        None => serde_json::Value::Null,
        Some(t) => {
            let mut v = serde_json::json!({ "kind": t.kind.as_str() });
            match t.kind {
                UiTabKind::File => {
                    place(&mut v, &t.root, &t.path);
                    if t.line > 0 {
                        v["line"] = t.line.into();
                        v["column"] = t.column.max(1).into();
                    }
                    v["unsaved_changes"] = t.dirty.into();
                }
                UiTabKind::Diff => place(&mut v, &t.root, &t.path),
                UiTabKind::Commit => {
                    v["commit"] = serde_json::Value::String(t.id.clone());
                    if t.path.is_empty() {
                        if let Some(Root::Local { name, .. }) = root(&t.root) {
                            v["repository"] = serde_json::Value::String(name.clone());
                        }
                    } else {
                        place(&mut v, &t.root, &t.path);
                    }
                }
                UiTabKind::Terminal | UiTabKind::Canvas | UiTabKind::Widget => {
                    if !t.id.is_empty() {
                        v["id"] = serde_json::Value::String(t.id.clone());
                    }
                }
                UiTabKind::Browser => {}
            }
            v
        }
    };
    let selected: Vec<serde_json::Value> = st
        .selected
        .iter()
        .map(|e| {
            let mut v = serde_json::json!({ "kind": if e.dir { "folder" } else { "file" } });
            place(&mut v, &st.explorer_root, &e.path);
            v
        })
        .collect();
    let mut v = serde_json::json!({
        "reported_at": at,
        "reported_secs_ago": meninx_core::now_unix().saturating_sub(at),
        "active_tab": tab,
        "explorer_selection": selected,
    });
    if let Some(r) = root(&st.explorer_root) {
        v["explorer_root"] = r.json();
    }
    if st.session.as_deref() != Some(info.id.as_str()) {
        // The window shows another session of the same folder (they share the detail area).
        v["shown_session"] = serde_json::json!(st.session);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn via(key: &str, dir: &str) -> Root {
        Root::Via {
            key: key.into(),
            name: "box".into(),
            runner: "local".into(),
            prefix: "docker exec -i box".into(),
            dir: dir.into(),
        }
    }

    #[test]
    fn posix_paths() {
        assert_eq!(posix_rel("/opt", "/opt/a/b"), Some("a/b".into()));
        assert_eq!(posix_rel("/opt/", "/opt/a"), Some("a".into()));
        assert_eq!(posix_rel("/", "/a/./b"), Some("a/b".into()));
        assert_eq!(posix_rel("/opt", "/optical/a"), None);
        assert_eq!(posix_rel("/opt", "/opt/../etc"), None);
        assert_eq!(posix_rel("/opt", "/opt"), Some(String::new()));
        assert_eq!(posix_join("/", "a"), "/a");
        assert_eq!(posix_join("/opt", "a/b"), "/opt/a/b");
    }

    #[test]
    fn via_paths_pick_the_deepest_open_root() {
        let roots = [via("aaaaaaaa", "/opt"), via("bbbbbbbb", "/opt/data")];
        let at = |path: &str, v: &str| resolve(&roots, "/nowhere", path, Some(v));
        let (r, rel) = at("/opt/data/x.txt", "docker  exec -i box").unwrap();
        assert_eq!((r.key(), rel.as_str()), ("bbbbbbbb", "x.txt"));
        let (r, rel) = at("/opt/etc/y", "docker exec -i box").unwrap();
        assert_eq!((r.key(), rel.as_str()), ("aaaaaaaa", "etc/y"));
        // Two folders through the prefix: a relative path is ambiguous.
        assert!(at("x.txt", "docker exec -i box").unwrap_err().contains("absolute"));
        assert!(at("/etc/passwd", "docker exec -i box").unwrap_err().contains("outside"));
        let e = at("/opt/x", "sudo -n -u hermes").unwrap_err();
        assert!(e.contains("meninx_explorer_open_via") && e.contains("docker exec -i box"), "{e}");
        assert!(at("/opt/x", "a; b").unwrap_err().contains("invalid via"));
        // One folder: relative to it.
        let (r, rel) = resolve(&roots[..1], "/nowhere", "etc/./y", Some("docker exec -i box")).unwrap();
        assert_eq!((r.key(), rel.as_str(), r.full(&rel).as_str()), ("aaaaaaaa", "etc/y", "/opt/etc/y"));
    }

    #[test]
    fn remote_paths_stay_in_the_remote_folder() {
        let roots = [Root::Remote {
            key: "cccccccc".into(),
            host: "box".into(),
            dir: "/srv/app".into(),
            via: None,
        }];
        let at = |path: &str| resolve(&roots, "/nowhere", path, None);
        let (r, rel) = at("src/./main.rs").unwrap();
        assert_eq!((r.key(), rel.as_str(), r.full(&rel).as_str()), ("cccccccc", "src/main.rs", "/srv/app/src/main.rs"));
        assert_eq!(at("/srv/app/a.txt").unwrap().1, "a.txt");
        assert!(at("/etc/passwd").unwrap_err().contains("outside"));
        assert!(at("../x").unwrap_err().contains(".."));
        // A session created inside a prefix: its folder is also what `via` names.
        let inside = [Root::Remote {
            key: "cccccccc".into(),
            host: "box".into(),
            dir: "/opt/data".into(),
            via: Some("docker exec -i box".into()),
        }];
        assert_eq!(resolve(&inside, "/nowhere", "/opt/data/a", Some("docker exec -i box")).unwrap().1, "a");
        assert_eq!(resolve(&inside, "/nowhere", "a", None).unwrap().1, "a");
    }
}
