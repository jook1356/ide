//! The agent tools of 원격(SSH) sessions (`docs/ssh-workspace.md`): `meninx_remote_*`, answered
//! by the daemon over the same SFTP connection the explorer uses (`crate::remote`); commands
//! run in an `ssh <host> -- <command>` of their own. Offered only to 원격(SSH) sessions.

use std::sync::Arc;
use std::time::Duration;

use meninx_proto::{AgentTool, AgentToolResult};

use super::UserCtx;
use crate::remote::join;

pub const TOOL_LIST: &str = "meninx_remote_list";
pub const TOOL_READ: &str = "meninx_remote_read";
pub const TOOL_WRITE: &str = "meninx_remote_write";
pub const TOOL_EDIT: &str = "meninx_remote_edit";
pub const TOOL_EXEC: &str = "meninx_remote_exec";
pub const TOOL_CONTAINERS: &str = "meninx_remote_containers";
pub const ALL: [&str; 6] = [TOOL_LIST, TOOL_READ, TOOL_WRITE, TOOL_EDIT, TOOL_EXEC, TOOL_CONTAINERS];

/// Writing or running commands through a prefix (`docs/via.md`): asked once per session and
/// prefix (target `<host> · <prefix>`).
pub(crate) const CAP_REMOTE_VIA: &str = "remote.via";

/// `via` of a session made with 들어가기 meaning "not through its prefix: the host itself".
const HOST_ITSELF: &str = "-";

/// Largest file `read` / `edit` handle.
const MAX_FILE: u64 = 8 * 1024 * 1024;
/// Lines `read` returns without `limit`.
const DEFAULT_LINES: usize = 2000;
/// `exec`'s default and longest time limit.
const DEFAULT_TIMEOUT: u64 = 120;
const MAX_TIMEOUT: u64 = 600;

fn ok(text: impl Into<String>) -> AgentToolResult {
    AgentToolResult {
        text: text.into(),
        is_error: false,
        image: None,
    }
}

fn err(text: impl Into<String>) -> AgentToolResult {
    AgentToolResult {
        text: text.into(),
        is_error: true,
        image: None,
    }
}

const PATH_DOC: &str = "Relative to the session's remote folder, or absolute on the host.";
/// The `host` argument of every remote tool: which of the session's remote folders.
const HOST_PROP: &str = r#""host":{"type":"string","description":"Which of the session's remote folders to act on, by its SSH host (the guidance lists them; give `via` too when two folders of one host differ by it). Omit for the first folder listed."}"#;
/// The `via` argument of every remote tool (with [`HOST_PROP`]).
const VIA_PROP: &str = r#""host":{"type":"string","description":"Which of the session's remote folders to act on, by its SSH host (the guidance lists them; give `via` too when two folders of one host differ by it). Omit for the first folder listed."},"via":{"type":"string","description":"Optional command prefix on the host to go through, e.g. `docker exec -i -u 10000:10000 my-container`, `podman exec -i …`, `kubectl exec -i -n ns pod --`, `sudo -n -u someone`: the file is handled by a POSIX `sh` behind it, with that user's permissions (use it when the login account may not read a folder; meninx_remote_containers suggests one for a host path). Paths are then the ones behind the prefix (inside a container: absolute container paths). Writes and commands through a prefix are asked once per session in Meninx. Omit for plain SFTP; in a session made with 들어가기 (its guidance names the prefix) omitting it means that prefix, and `-` the host itself."}"#;

pub fn tools() -> Vec<AgentTool> {
    let t = |name: &str, description: String, schema: &str| AgentTool {
        name: name.into(),
        description,
        input_schema: schema.into(),
    };
    vec![
        t(
            TOOL_LIST,
            "List a folder of this session's SSH host (원격(SSH) session): one line per entry, \
             folders with a trailing `/`, files with their size."
                .into(),
            &format!(
                r#"{{"type":"object","properties":{{"path":{{"type":"string","description":"The folder (default: the remote folder). {PATH_DOC}"}},{VIA_PROP}}},"additionalProperties":false}}"#
            ),
        ),
        t(
            TOOL_READ,
            "Read a text file on this session's SSH host: numbered lines and the file's `rev` \
             (pass it to meninx_remote_write / meninx_remote_edit). `offset`: the first line \
             (1-based), `limit`: how many lines (default 2000)."
                .into(),
            &format!(
                r#"{{"type":"object","properties":{{"path":{{"type":"string","description":"{PATH_DOC}"}},"offset":{{"type":"integer","minimum":1}},"limit":{{"type":"integer","minimum":1}},{VIA_PROP}}},"required":["path"],"additionalProperties":false}}"#
            ),
        ),
        t(
            TOOL_WRITE,
            "Write a whole file on this session's SSH host (parent folders are made). An \
             existing file needs the `rev` meninx_remote_read gave: a file changed since is \
             refused, not overwritten. Answers the new `rev`."
                .into(),
            &format!(
                r#"{{"type":"object","properties":{{"path":{{"type":"string","description":"{PATH_DOC}"}},"content":{{"type":"string"}},"rev":{{"type":"string","description":"The file's rev from meninx_remote_read; omit for a new file."}},{VIA_PROP}}},"required":["path","content"],"additionalProperties":false}}"#
            ),
        ),
        t(
            TOOL_EDIT,
            "Edit a text file on this session's SSH host: replace `old` with `new`; `old` must \
             occur exactly once (add surrounding lines to make it unique). `rev` (optional): \
             refuse when the file changed since that read. Answers the new `rev`."
                .into(),
            &format!(
                r#"{{"type":"object","properties":{{"path":{{"type":"string","description":"{PATH_DOC}"}},"old":{{"type":"string"}},"new":{{"type":"string"}},"rev":{{"type":"string"}},{VIA_PROP}}},"required":["path","old","new"],"additionalProperties":false}}"#
            ),
        ),
        t(
            TOOL_EXEC,
            "Run a shell command on this session's SSH host (its login shell, in the remote \
             folder unless `cwd` says otherwise; with `via`: the prefix's `sh`, where the prefix starts unless \
             `cwd` says otherwise), without a terminal or input. Answers the exit \
             code, stdout and stderr (256 KiB each at most). `timeout`: seconds (default 120, \
             at most 600); the command is stopped after it."
                .into(),
            &format!(
                r#"{{"type":"object","properties":{{"command":{{"type":"string"}},"cwd":{{"type":"string","description":"{PATH_DOC}"}},"timeout":{{"type":"integer","minimum":1,"maximum":600}},{VIA_PROP}}},"required":["command"],"additionalProperties":false}}"#
            ),
        ),
        t(
            TOOL_CONTAINERS,
            "Find the running docker / podman containers on this session's SSH host with their \
             mounts (host folder -> container folder), and where a host `path` (default: the \
             remote folder) is inside them, each with a suggested `via` for the other remote \
             tools (as the path's owner on the host). Empty, with the reason, when neither \
             runtime can be used there."
                .into(),
            &format!(
                r#"{{"type":"object","properties":{{"path":{{"type":"string","description":"A host path to map. {PATH_DOC}"}},{HOST_PROP}}},"additionalProperties":false}}"#
            ),
        ),
    ]
}

/// A path argument on the host: absolute as given, else under `root`.
fn resolve(root: &str, p: &str) -> Result<String, String> {
    let p = p.trim();
    if p.chars().any(char::is_control) {
        return Err(format!("invalid path `{p}`"));
    }
    if p.starts_with('/') {
        return Ok(p.to_owned());
    }
    let rel = crate::jail::normalize_rel(p).map_err(|_| format!("invalid path `{p}` (use an absolute path to leave the remote folder)"))?;
    Ok(join(root, &rel))
}

fn str_arg<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

/// Numbered lines `offset..offset+limit` (1-based) of `text`, `cat -n` style.
fn numbered(text: &str, offset: usize, limit: usize) -> (String, usize, usize) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let total = lines.len();
    let start = offset.saturating_sub(1).min(total);
    let end = start.saturating_add(limit).min(total);
    let width = end.to_string().len().max(4);
    let mut out = String::new();
    for (i, l) in lines[start..end].iter().enumerate() {
        out.push_str(&format!("{:>width$}\t{}", start + i + 1, l.trim_end_matches(['\n', '\r'])));
        out.push('\n');
    }
    (out, start + 1, end)
}

/// What a remote tool call acts on: one of the session's remote folders (`host`, and `via`
/// when one host has several folders), and a prefix of the call's own.
struct Call {
    /// The folder's host.
    host: String,
    /// The folder (behind `own` when there is one).
    root: String,
    /// The folder's own prefix (a container's): used without asking.
    own: Option<String>,
    /// A prefix the call gave that is none of the session's folders': asked once before writes.
    asked: Option<String>,
    /// `via: "-"`: the host itself, outside the folder's prefix.
    host_itself: bool,
}

impl Call {
    fn of(s: &meninx_core::Session, args: &serde_json::Value) -> Result<Call, String> {
        let remotes = s.remotes();
        if remotes.is_empty() {
            return Err("this session has no remote folder (no SSH host among its work targets)".into());
        }
        let candidates: Vec<_> = match str_arg(args, "host").map(str::trim).filter(|h| !h.is_empty()) {
            Some(h) => {
                let c: Vec<_> = remotes.iter().filter(|r| r.host == h).copied().collect();
                if c.is_empty() {
                    let hosts: Vec<&str> = remotes.iter().map(|r| r.host).collect();
                    return Err(format!("`{h}` is not one of this session's SSH hosts ({})", hosts.join(", ")));
                }
                c
            }
            None => remotes.clone(),
        };
        let via = str_arg(args, "via").map(str::trim).filter(|v| !v.is_empty());
        let host_itself = via == Some(HOST_ITSELF);
        let parsed = via
            .filter(|_| !host_itself)
            .map(|v| crate::via::Prefix::parse(v).map(|p| p.text()).map_err(|e| via_error_text(&e)))
            .transpose()?;
        // A prefix that is one of the folders': that folder, without asking.
        let listed = parsed.as_deref().and_then(|p| candidates.iter().find(|r| r.via == Some(p)));
        let (t, asked) = match listed {
            Some(t) => (*t, None),
            None => (candidates.iter().find(|r| r.via.is_none()).copied().unwrap_or(candidates[0]), parsed),
        };
        Ok(Call {
            host: t.host.to_owned(),
            root: t.path.to_owned(),
            own: t.via.map(str::to_owned),
            asked,
            host_itself,
        })
    }
}

impl UserCtx {
    /// The remote tools; `None` = not one of them.
    pub(crate) async fn remote_tool(self: &Arc<Self>, session: &str, tool: &str, args: &str) -> Option<AgentToolResult> {
        if !ALL.contains(&tool) {
            return None;
        }
        let args: serde_json::Value = match serde_json::from_str(if args.trim().is_empty() { "{}" } else { args }) {
            Ok(v) => v,
            Err(e) => return Some(err(format!("invalid arguments: {e}"))),
        };
        // Writes and commands through a prefix: the user's approval first (`docs/via.md`).
        // Not for the session's own prefix (들어가기): the user entered it when creating the
        // session, like the remote folder itself.
        let call = match self.resolve_session(session) {
            Ok(s) => match Call::of(&s, &args) {
                Ok(c) => c,
                Err(e) => return Some(err(e)),
            },
            Err(e) => return Some(err(format!("session not available: {e}"))),
        };
        if let Some(via) = &call.asked
            && [TOOL_WRITE, TOOL_EDIT, TOOL_EXEC].contains(&tool)
        {
            let prefix = match crate::via::Prefix::parse(via) {
                Ok(p) => p,
                Err(e) => return Some(err(via_error_text(&e))),
            };
            let host = call.host.clone();
            let what = match tool {
                TOOL_EXEC => format!("run: {}", str_arg(&args, "command").unwrap_or("")),
                _ => format!("write: {}", str_arg(&args, "path").unwrap_or("")),
            };
            let target = format!("{host} · {}", prefix.text());
            let detail = format!(
                "On {host}, through the command prefix\n  {}\nas the prefix's user ({tool}). Allowing it covers every file change and command through this prefix in this session.\nFirst: {what}",
                prefix.text()
            );
            if let Err(why) = self.approve(session, CAP_REMOTE_VIA, &target, &detail).await {
                return Some(err(why));
            }
        }
        let (me, session, tool) = (self.clone(), session.to_owned(), tool.to_owned());
        // Blocking: SFTP and ssh processes.
        let r = tokio::task::spawn_blocking(move || me.remote_tool_blocking(&session, &tool, &args)).await;
        Some(r.unwrap_or_else(|_| err("the tool failed")))
    }

    fn remote_tool_blocking(&self, session: &str, tool: &str, args: &serde_json::Value) -> AgentToolResult {
        let s = match self.resolve_session(session) {
            Ok(s) => s,
            Err(e) => return err(format!("session not available: {e}")),
        };
        let Call { host, root, own, asked, host_itself } = match Call::of(&s, args) {
            Ok(c) => c,
            Err(e) => return err(e),
        };
        let r = self.remote();
        if tool == TOOL_CONTAINERS {
            return self.containers_tool(r, &host, &root, args);
        }
        // `via`: the argument, else the folder's own prefix (a container); `-`: the host itself.
        match (&asked, &own) {
            _ if host_itself => {}
            (None, None) => {}
            (Some(via), _) => return self.via_tool(r, session, &host, &root, tool, via, false, args),
            (None, Some(via)) => return self.via_tool(r, session, &host, &root, tool, via, true, args),
        }
        // On the host itself the session's folder (behind its prefix) means nothing: only
        // absolute host paths.
        let root = if own.is_some() { "/".to_owned() } else { root };
        let fail = |e: meninx_proto::ProtoError| err(remote_error_text(&host, &e));
        let path = |key: &str| -> Result<String, AgentToolResult> {
            match str_arg(args, key) {
                Some(p) if !p.trim().is_empty() => resolve(&root, p).map_err(err),
                _ if key == "path" && tool == TOOL_LIST => Ok(root.clone()),
                _ if key == "cwd" => Ok(root.clone()),
                _ => Err(err(format!("`{key}` is required"))),
            }
        };
        match tool {
            TOOL_LIST => {
                let dir = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let listed = r.with(&host, |c| c.list(&dir), |e| sftp_error(&host, &dir, e));
                match listed {
                    Ok(mut entries) => {
                        entries.sort_by(|a, b| {
                            (!a.attrs.is_dir())
                                .cmp(&!b.attrs.is_dir())
                                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                        });
                        let mut out = format!("{host}:{dir}\n");
                        for e in entries {
                            if e.attrs.is_dir() {
                                out.push_str(&format!("{}/\n", e.name));
                            } else if e.attrs.is_link() {
                                out.push_str(&format!("{} (link)\n", e.name));
                            } else {
                                out.push_str(&format!("{}  {}\n", e.name, e.attrs.size.unwrap_or(0)));
                            }
                        }
                        ok(out)
                    }
                    Err(e) => fail(e),
                }
            }
            TOOL_READ => {
                let file = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let (bytes, size, rev) = match r.read_abs(&host, &file, &file, MAX_FILE + 1) {
                    Ok(v) => v,
                    Err(e) => return fail(e),
                };
                if size > MAX_FILE {
                    return err(format!("{file} is larger than 8 MiB: read parts of it with meninx_remote_exec (e.g. sed -n)"));
                }
                let (text, enc, binary) = crate::fsops::decode(&bytes, false);
                if binary {
                    return err(format!("{file} is a binary file ({size} bytes)"));
                }
                let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
                let limit = args.get("limit").and_then(|v| v.as_u64()).map_or(DEFAULT_LINES, |l| l.max(1) as usize);
                let (body, first, last) = numbered(&text, offset, limit);
                let total = text.split_inclusive('\n').count();
                let encoding = if enc.label.eq_ignore_ascii_case("utf-8") && !enc.bom {
                    String::new()
                } else {
                    format!(", encoding {}{}", enc.label, if enc.bom { " with BOM" } else { "" })
                };
                let range = if total == 0 {
                    "empty file".to_owned()
                } else {
                    format!("lines {first}-{last} of {total}")
                };
                ok(format!("{host}:{file} (rev {rev}, {range}{encoding})\n{body}"))
            }
            TOOL_WRITE => {
                let file = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let Some(content) = str_arg(args, "content") else {
                    return err("`content` is required");
                };
                // No rev: the file must not exist yet (`Some("")`).
                let expected = str_arg(args, "rev").map(str::trim).unwrap_or("");
                match r.write_abs(&host, &file, &file, content.as_bytes(), Some(expected), false) {
                    Ok(rev) => ok(format!("wrote {host}:{file} ({} bytes, rev {rev})", content.len())),
                    Err(e) if e.id == "fs-conflict" && expected.is_empty() => err(format!(
                        "{file} exists: read it with meninx_remote_read and pass its rev to replace it"
                    )),
                    Err(e) => fail(e),
                }
            }
            TOOL_EDIT => {
                let file = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let (Some(old), Some(new)) = (str_arg(args, "old"), str_arg(args, "new")) else {
                    return err("`old` and `new` are required");
                };
                if old.is_empty() {
                    return err("`old` must not be empty");
                }
                let (bytes, size, rev) = match r.read_abs(&host, &file, &file, MAX_FILE + 1) {
                    Ok(v) => v,
                    Err(e) => return fail(e),
                };
                if size > MAX_FILE {
                    return err(format!("{file} is larger than 8 MiB"));
                }
                if let Some(want) = str_arg(args, "rev").map(str::trim).filter(|v| !v.is_empty())
                    && want != rev
                {
                    return err(format!("{file} changed since rev {want} (now {rev}): read it again"));
                }
                let (text, enc, binary) = crate::fsops::decode(&bytes, false);
                if binary {
                    return err(format!("{file} is a binary file"));
                }
                match text.matches(old).count() {
                    0 => return err(format!("`old` was not found in {file}")),
                    1 => {}
                    n => return err(format!("`old` occurs {n} times in {file}: add surrounding text to make it unique")),
                }
                let changed = text.replacen(old, new, 1);
                let out = match crate::fsops::encode(&changed, &enc, &file) {
                    Ok(b) => b,
                    Err(e) => return fail(e),
                };
                match r.write_abs(&host, &file, &file, &out, Some(&rev), false) {
                    Ok(v) => ok(format!("edited {host}:{file} (rev {v})")),
                    Err(e) => fail(e),
                }
            }
            TOOL_EXEC => {
                let Some(command) = str_arg(args, "command").filter(|c| !c.trim().is_empty()) else {
                    return err("`command` is required");
                };
                let cwd = match path("cwd") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let secs = args
                    .get("timeout")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(DEFAULT_TIMEOUT)
                    .clamp(1, MAX_TIMEOUT);
                self.audit("remote.exec", &format!("{session} {host} {command}"));
                match r.exec(&host, &cwd, command, Duration::from_secs(secs)) {
                    Ok(x) => exec_text(secs, x.timed_out, x.code, &x.stdout, &x.stderr, x.truncated),
                    Err(e) => fail(e),
                }
            }
            _ => err(format!("unknown tool `{tool}`")),
        }
    }
}

impl UserCtx {
    /// `meninx_remote_containers`.
    fn containers_tool(&self, r: &crate::remote::Remote, host: &str, root: &str, args: &serde_json::Value) -> AgentToolResult {
        let path = match str_arg(args, "path").filter(|p| !p.trim().is_empty()) {
            Some(p) => match resolve(root, p) {
                Ok(p) => p,
                Err(e) => return err(e),
            },
            None => root.to_owned(),
        };
        let script = crate::via::detect::script(Some(&path));
        match r.exec(host, "/", &script, Duration::from_secs(60)) {
            Ok(x) if x.timed_out => err(format!("asking {host} for its containers timed out")),
            Ok(x) => {
                let d = crate::via::detect::parse(&x.stdout);
                let mut v = serde_json::to_value(&d).unwrap_or_default();
                v["host"] = serde_json::Value::String(host.to_owned());
                v["asked"] = serde_json::Value::String(path);
                ok(serde_json::to_string_pretty(&v).unwrap_or_default())
            }
            Err(e) => err(remote_error_text(host, &e)),
        }
    }

    /// A remote tool with `via`: through the prefix on the host (`docs/via.md`). The approval
    /// was asked before (`remote_tool`); every change and command is audited here (prefix and
    /// path, never the content).
    #[allow(clippy::too_many_arguments)]
    fn via_tool(
        &self,
        r: &crate::remote::Remote,
        session: &str,
        host: &str,
        root: &str,
        tool: &str,
        via: &str,
        // The session's own prefix (들어가기): commands start in its folder.
        own: bool,
        args: &serde_json::Value,
    ) -> AgentToolResult {
        use crate::via::{Prefix, Runner, Via};
        let prefix = match Prefix::parse(via) {
            Ok(p) => p,
            Err(e) => return err(via_error_text(&e)),
        };
        let v = Via { runner: Runner::Ssh { remote: r, host }, prefix };
        let label = v.label();
        let fail = |e: meninx_proto::ProtoError| {
            err(if e.id.starts_with("via-") { via_error_text(&e) } else { remote_error_text(host, &e) })
        };
        let path = |key: &str| -> Result<String, AgentToolResult> {
            match str_arg(args, key) {
                Some(p) if !p.trim().is_empty() => resolve(root, p).map_err(err),
                _ if key == "path" && tool == TOOL_LIST => Ok(root.to_owned()),
                _ => Err(err(format!("`{key}` is required"))),
            }
        };
        let audit = |what: &str, target: &str| self.audit(&format!("remote.via.{what}"), &format!("{session} {label} {target}"));
        match tool {
            TOOL_LIST => {
                let dir = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                match v.list(&dir) {
                    Ok(entries) => {
                        let mut out = format!("{host}:{dir} (via {})\n", v.prefix.text());
                        for e in entries {
                            match e.kind {
                                meninx_proto::EntryKind::Dir => out.push_str(&format!("{}/\n", e.name)),
                                meninx_proto::EntryKind::Symlink => out.push_str(&format!("{} (link)\n", e.name)),
                                _ => out.push_str(&format!("{}  {}\n", e.name, e.size)),
                            }
                        }
                        ok(out)
                    }
                    Err(e) => fail(e),
                }
            }
            TOOL_READ => {
                let file = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let f = match v.read(&file, MAX_FILE) {
                    Ok(f) => f,
                    Err(e) => return fail(e),
                };
                if f.truncated {
                    return err(format!("{file} is larger than 8 MiB: read parts of it with meninx_remote_exec (e.g. sed -n) through the same via"));
                }
                let (text, enc, binary) = crate::fsops::decode(&f.bytes, false);
                if binary {
                    return err(format!("{file} is a binary file ({} bytes)", f.size));
                }
                let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
                let limit = args.get("limit").and_then(|v| v.as_u64()).map_or(DEFAULT_LINES, |l| l.max(1) as usize);
                let (body, first, last) = numbered(&text, offset, limit);
                let total = text.split_inclusive('\n').count();
                let encoding = if enc.label.eq_ignore_ascii_case("utf-8") && !enc.bom {
                    String::new()
                } else {
                    format!(", encoding {}{}", enc.label, if enc.bom { " with BOM" } else { "" })
                };
                let range = if total == 0 { "empty file".to_owned() } else { format!("lines {first}-{last} of {total}") };
                ok(format!("{host}:{file} via {} (rev {}, {range}{encoding})\n{body}", v.prefix.text(), f.rev))
            }
            TOOL_WRITE => {
                let file = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let Some(content) = str_arg(args, "content") else {
                    return err("`content` is required");
                };
                let expected = str_arg(args, "rev").map(str::trim).unwrap_or("");
                audit("write", &file);
                match v.write(&file, content.as_bytes().to_vec(), Some(expected)) {
                    Ok(rev) => ok(format!("wrote {host}:{file} via {} ({} bytes, rev {rev})", v.prefix.text(), content.len())),
                    Err(e) if e.id == "fs-conflict" && expected.is_empty() => {
                        err(format!("{file} exists: read it with meninx_remote_read (same via) and pass its rev to replace it"))
                    }
                    Err(e) => fail(e),
                }
            }
            TOOL_EDIT => {
                let file = match path("path") {
                    Ok(p) => p,
                    Err(e) => return e,
                };
                let (Some(old), Some(new)) = (str_arg(args, "old"), str_arg(args, "new")) else {
                    return err("`old` and `new` are required");
                };
                if old.is_empty() {
                    return err("`old` must not be empty");
                }
                let f = match v.read(&file, MAX_FILE) {
                    Ok(f) => f,
                    Err(e) => return fail(e),
                };
                if f.truncated {
                    return err(format!("{file} is larger than 8 MiB"));
                }
                if let Some(want) = str_arg(args, "rev").map(str::trim).filter(|v| !v.is_empty())
                    && want != f.rev
                {
                    return err(format!("{file} changed since rev {want} (now {}): read it again", f.rev));
                }
                let (text, enc, binary) = crate::fsops::decode(&f.bytes, false);
                if binary {
                    return err(format!("{file} is a binary file"));
                }
                match text.matches(old).count() {
                    0 => return err(format!("`old` was not found in {file}")),
                    1 => {}
                    n => return err(format!("`old` occurs {n} times in {file}: add surrounding text to make it unique")),
                }
                let changed = text.replacen(old, new, 1);
                let out = match crate::fsops::encode(&changed, &enc, &file) {
                    Ok(b) => b,
                    Err(e) => return fail(e),
                };
                audit("edit", &file);
                match v.write(&file, out, Some(&f.rev)) {
                    Ok(rev) => ok(format!("edited {host}:{file} via {} (rev {rev})", v.prefix.text())),
                    Err(e) => fail(e),
                }
            }
            TOOL_EXEC => {
                let Some(command) = str_arg(args, "command").filter(|c| !c.trim().is_empty()) else {
                    return err("`command` is required");
                };
                let cwd = match str_arg(args, "cwd").filter(|c| !c.trim().is_empty()) {
                    Some(c) => match resolve(root, c) {
                        Ok(c) => Some(c),
                        Err(e) => return err(e),
                    },
                    None => own.then(|| root.to_owned()),
                };
                let secs = args.get("timeout").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_TIMEOUT).clamp(1, MAX_TIMEOUT);
                audit("exec", &format!("{} {command}", cwd.as_deref().unwrap_or("-")));
                match v.exec(cwd.as_deref(), command, Duration::from_secs(secs), crate::remote::EXEC_MAX_OUTPUT) {
                    Ok(x) => exec_text(secs, x.timed_out, x.code, &x.stdout, &x.stderr, x.truncated),
                    Err(e) => fail(e),
                }
            }
            _ => err(format!("unknown tool `{tool}`")),
        }
    }
}

/// `exec`'s answer for the agent.
fn exec_text(secs: u64, timed_out: bool, code: Option<i32>, stdout: &str, stderr: &str, truncated: bool) -> AgentToolResult {
    let status = match (timed_out, code) {
        (true, _) => format!("stopped after {secs} s (timeout)"),
        (false, Some(c)) => format!("exit code {c}"),
        (false, None) => "ended by a signal".to_owned(),
    };
    let mut out = format!("{status}\n");
    if !stdout.is_empty() {
        out.push_str(&format!("--- stdout ---\n{}\n", stdout.trim_end()));
    }
    if !stderr.is_empty() {
        out.push_str(&format!("--- stderr ---\n{}\n", stderr.trim_end()));
    }
    if truncated {
        out.push_str("(output cut at 256 KiB per stream)\n");
    }
    AgentToolResult {
        text: out,
        is_error: timed_out || code != Some(0),
        image: None,
    }
}

/// A prefix's error for the agent, in English.
pub fn via_error_text(e: &meninx_proto::ProtoError) -> String {
    let via = e.get("via").unwrap_or("");
    let detail = e.get("detail").unwrap_or("");
    match e.id.as_str() {
        "via-invalid" => format!(
            "invalid via `{via}` ({detail}): give a command prefix such as `docker exec -i -u hermes box` or `sudo -n -u hermes`"
        ),
        "via-no-shell" => format!(
            "`{via}` has no shell to work with (no `sh` behind the prefix, e.g. a distroless image): files cannot be opened through it ({detail})"
        ),
        "via-failed" => format!("the command prefix `{via}` failed: {detail}"),
        _ => format!("{} {:?}", e.id, e.args),
    }
}

fn sftp_error(host: &str, path: &str, e: crate::remote::sftp::SftpError) -> meninx_proto::ProtoError {
    use crate::remote::sftp::SftpError;
    match e {
        SftpError::Status { code: crate::remote::sftp::FX_NO_SUCH_FILE, .. } => {
            meninx_proto::ProtoError::new("fs-not-found").arg("path", path)
        }
        SftpError::Status { message, code } => meninx_proto::ProtoError::new("fs-io")
            .arg("path", path)
            .arg("detail", if message.is_empty() { format!("SFTP status {code}") } else { message }),
        SftpError::Io(e) => meninx_proto::ProtoError::new("ssh-failed").arg("host", host).arg("detail", e.to_string()),
    }
}

/// An error for the agent, in English.
pub fn remote_error_text(host: &str, e: &meninx_proto::ProtoError) -> String {
    let arg = |k: &str| e.args.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or("");
    match e.id.as_str() {
        "ssh-auth" => format!(
            "SSH login to {host} failed: no usable key or saved password. Use a key (ssh-agent) or \
             save the SSH password in the 공용 profile, then try again."
        ),
        "ssh-host-key" => format!(
            "{host}'s host key is not trusted yet: open a terminal of this session (it runs ssh {host}) \
             and confirm the host key once, then try again."
        ),
        "ssh-failed" => format!("SSH connection to {host} failed: {}", arg("detail")),
        "fs-not-found" => format!("{} does not exist", arg("path")),
        "fs-permission" => format!("permission denied: {}", arg("path")),
        "fs-is-a-dir" => format!("{} is a folder", arg("path")),
        "fs-conflict" => format!(
            "{} changed since rev {} (now {}): read it again",
            arg("path"),
            arg("expected"),
            arg("actual")
        ),
        _ => format!("{} {:?}", e.id, e.args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_lines() {
        assert_eq!(resolve("/srv/app", "src/a.rs").unwrap(), "/srv/app/src/a.rs");
        assert_eq!(resolve("/srv/app", "/etc/hosts").unwrap(), "/etc/hosts");
        assert!(resolve("/srv/app", "../x").is_err());
        let (body, a, b) = numbered("one\ntwo\r\nthree", 2, 5);
        assert_eq!((a, b), (2, 3));
        assert_eq!(body, "   2\ttwo\n   3\tthree\n");
        let (body, _, _) = numbered("", 1, 10);
        assert_eq!(body, "");
        // Every schema is valid JSON; every file / command tool takes `via`.
        for t in tools() {
            let v = serde_json::from_str::<serde_json::Value>(&t.input_schema).unwrap();
            if t.name != TOOL_CONTAINERS {
                assert!(v["properties"]["via"]["type"] == "string", "{}", t.name);
            }
        }
        assert_eq!(tools().len(), ALL.len());
    }
}
