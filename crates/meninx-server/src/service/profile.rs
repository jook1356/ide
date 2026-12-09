//! Profile tools (`docs/profile-editing.md`): a session's agent reads and changes the profile
//! (configuration) it was started with through `meninx_profile_get` / `meninx_profile_edit`. Edits
//! are applied at once under the configuration store's lock, checked against the files as they
//! are then (`meninx_core::profile_files`), recorded in the profile's history and announced to
//! the user (`Notify::ConfigurationEdited`). Also `configuration.history` / `.restore`.

use std::sync::Arc;

use meninx_core::profile_files::{EditError, EditOp, INSTRUCTIONS_FILE};
use meninx_core::{ChangeNote, ChangeSource, HistoryEntry};
use meninx_proto::{AgentToolResult, ConfigurationChange, Notify, ProtoError};

use super::UserCtx;
use crate::bridge::{TOOL_PROFILE_EDIT, TOOL_PROFILE_GET, TOOL_PROFILE_SECRET};

/// Most operations in one `meninx_profile_edit` call.
const MAX_OPS: usize = 50;

fn ok(v: serde_json::Value) -> AgentToolResult {
    AgentToolResult {
        text: serde_json::to_string_pretty(&v).expect("json"),
        is_error: false,
        image: None,
    }
}

fn err(t: impl Into<String>) -> AgentToolResult {
    AgentToolResult {
        text: t.into(),
        is_error: true,
        image: None,
    }
}

fn str_arg<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

/// The operations of an `meninx_profile_edit` call.
fn parse_ops(args: &serde_json::Value) -> Result<Vec<EditOp>, String> {
    let ops = args
        .get("ops")
        .and_then(|o| o.as_array())
        .filter(|o| !o.is_empty())
        .ok_or("`ops` is required: a list of {op, path, ...}")?;
    if ops.len() > MAX_OPS {
        return Err(format!("at most {MAX_OPS} operations per call"));
    }
    ops.iter()
        .enumerate()
        .map(|(i, o)| {
            let n = i + 1;
            let path = str_arg(o, "path")
                .filter(|p| !p.trim().is_empty())
                .ok_or(format!("operation {n}: `path` is required"))?
                .to_owned();
            let need = |key: &str| {
                str_arg(o, key)
                    .map(str::to_owned)
                    .ok_or(format!("operation {n} ({path}): `{key}` is required"))
            };
            match str_arg(o, "op") {
                Some("patch") => Ok(EditOp::Patch {
                    old: need("old")?,
                    new: need("new")?,
                    path: path.clone(),
                }),
                Some("write") => Ok(EditOp::Write {
                    content: need("content")?,
                    rev: str_arg(o, "rev").filter(|r| !r.trim().is_empty()).map(str::to_owned),
                    path: path.clone(),
                }),
                Some("delete") => Ok(EditOp::Delete {
                    rev: need("rev")?,
                    path: path.clone(),
                }),
                _ => Err(format!("operation {n}: `op` is patch, write or delete")),
            }
        })
        .collect()
}

fn change_info(e: HistoryEntry) -> ConfigurationChange {
    ConfigurationChange {
        id: e.id,
        time: e.time,
        source: e.source.id().to_owned(),
        summary: e.summary,
        session: e.session,
        session_title: e.session_title,
        files: e.files,
    }
}

impl UserCtx {
    /// The profile tools; `None` = not one of them.
    pub(crate) async fn profile_tool(
        self: &Arc<Self>,
        session: &str,
        tool: &str,
        args: &str,
    ) -> Option<AgentToolResult> {
        if tool != TOOL_PROFILE_GET && tool != TOOL_PROFILE_EDIT && tool != TOOL_PROFILE_SECRET {
            return None;
        }
        let args: serde_json::Value =
            match serde_json::from_str(if args.trim().is_empty() { "{}" } else { args }) {
                Ok(v) => v,
                Err(e) => return Some(err(format!("invalid arguments: {e}"))),
            };
        let (me, session, tool) = (self.clone(), session.to_owned(), tool.to_owned());
        // Blocking: file reads and git commits under the store's lock.
        let r = tokio::task::spawn_blocking(move || {
            if tool == TOOL_PROFILE_GET {
                me.profile_get(&session, &args)
            } else if tool == TOOL_PROFILE_SECRET {
                me.profile_secret(&session, &args)
            } else {
                me.profile_edit(&session, &args)
            }
        })
        .await;
        Some(r.unwrap_or_else(|_| err("the tool failed")))
    }

    /// `meninx_profile_get`.
    fn profile_get(&self, session: &str, args: &serde_json::Value) -> AgentToolResult {
        let s = match self.resolve_session(session) {
            Ok(s) => s,
            Err(e) => return err(format!("session not available: {e}")),
        };
        let store = self.configs.lock().unwrap();
        let Some(c) = store.get(&s.configuration) else {
            return err(profile_missing(&s.configuration));
        };
        let dir = match store.folder(&c.slug) {
            Ok(d) => d,
            Err(e) => return err(e.to_string()),
        };
        if let Some(path) = str_arg(args, "path").filter(|p| !p.trim().is_empty()) {
            return match meninx_core::profile_files::read(&dir, path) {
                Ok((text, rev)) => ok(serde_json::json!({
                    "path": path,
                    "rev": rev,
                    "content": text,
                })),
                Err(e) => err(e.to_string()),
            };
        }
        let files: Vec<serde_json::Value> = meninx_core::profile_files::list(&dir)
            .into_iter()
            .map(|f| serde_json::json!({ "path": f.path, "rev": f.rev, "size": f.size }))
            .collect();
        let instructions = meninx_core::profile_files::read(&dir, INSTRUCTIONS_FILE)
            .map(|(text, rev)| serde_json::json!({ "rev": rev, "text": text }))
            .unwrap_or(serde_json::Value::Null);
        let skills: Vec<serde_json::Value> = store
            .skill_list(&c.slug)
            .into_iter()
            .map(|k| {
                serde_json::json!({
                    "name": k.name,
                    "title": k.title,
                    "description": k.description,
                    "enabled": k.enabled,
                })
            })
            .collect();
        let mcp: Vec<&str> = c.mcp_servers.iter().map(|m| m.name.as_str()).collect();
        // From the folder, not the store: memory saved by other sessions since is shown too.
        let memory: Vec<serde_json::Value> =
            meninx_core::memory::scan(&dir.join(meninx_core::memory::MEMORY_DIR))
                .into_iter()
                .map(|m| serde_json::json!({ "path": m.path(), "description": m.description }))
                .collect();
        // What the common profile adds (read-only here: the user edits it on the profiles page).
        let common = store.common();
        let common_skills: Vec<String> = store
            .skill_list(&common.slug)
            .into_iter()
            .filter(|k| k.enabled)
            .map(|k| k.name)
            .collect();
        let common_mcp: Vec<&str> = common.mcp_servers.iter().map(|m| m.name.as_str()).collect();
        ok(serde_json::json!({
            "profile": { "slug": c.slug, "name": c.name },
            "instructions": instructions,
            "skills": skills,
            "mcp_servers": mcp,
            "memory": memory,
            "files": files,
            "common_profile": {
                "has_instructions": !common.instructions.trim().is_empty(),
                "skills": common_skills,
                "mcp_servers": common_mcp,
                "note": "The common profile (공용) is layered under every profile: its instructions come first, its skills, MCP servers and secrets are added (this profile's win on the same name). Only the user changes it, on the profiles page.",
            },
            "note": "Changes go through meninx_profile_edit and reach sessions when they start next.",
        }))
    }

    /// `meninx_profile_edit`.
    fn profile_edit(&self, session: &str, args: &serde_json::Value) -> AgentToolResult {
        let Some(reason) = str_arg(args, "reason").map(str::trim).filter(|r| !r.is_empty()) else {
            return err("`reason` is required: one line saying what you changed and why");
        };
        let ops = match parse_ops(args) {
            Ok(o) => o,
            Err(e) => return err(e),
        };
        let s = match self.resolve_session(session) {
            Ok(s) => s,
            Err(e) => return err(format!("session not available: {e}")),
        };
        let note = ChangeNote {
            source: ChangeSource::Agent,
            summary: reason.to_owned(),
            session: Some(s.id.to_string()),
            session_title: Some(s.title.clone()),
        };
        let (changed, name) = {
            let mut store = self.configs.lock().unwrap();
            let Some(name) = store.get(&s.configuration).map(|c| c.name.clone()) else {
                return err(profile_missing(&s.configuration));
            };
            match store.edit_files(&s.configuration, &ops, &note) {
                Ok(Ok(changed)) => (changed, name),
                Ok(Err(e)) => return err(edit_error_text(&e)),
                Err(e) => return err(e.to_string()),
            }
        };
        let slug = s.configuration.clone();
        let files: Vec<String> = changed.iter().map(|c| c.path.clone()).collect();
        self.audit("profile.edit", &format!("{slug}: {}", files.join(", ")));
        // Memory goes into instructions only (read at the next start): no session folder holds
        // a copy, so there is nothing to regenerate.
        if files.iter().all(|f| is_memory_path(f)) {
            self.notify(Notify::ConfigurationsChanged);
        } else {
            self.configuration_changed(&slug);
        }
        self.notify(Notify::ConfigurationEdited {
            slug,
            name: name.clone(),
            session: s.id.to_string(),
            session_title: s.title.clone(),
            summary: reason.to_owned(),
            files,
        });
        let out: Vec<serde_json::Value> = changed
            .into_iter()
            .map(|c| match c.rev {
                Some(rev) => serde_json::json!({ "path": c.path, "rev": rev }),
                None => serde_json::json!({ "path": c.path, "deleted": true }),
            })
            .collect();
        ok(serde_json::json!({
            "profile": name,
            "changed": out,
            "note": "Saved. Sessions using this profile get it when they start next; the user can undo it in the profile's history.",
        }))
    }

    /// The secrets of profile `slug` for a session's environment (none when unreadable: logged).
    pub(crate) fn profile_secrets(&self, slug: &str) -> Vec<(String, String)> {
        // A session without a profile has none.
        if slug.is_empty() {
            return Vec::new();
        }
        // The common profile's first, the profile's own replacing the same names
        // (`docs/profile-editing.md` "Common profile").
        let read = |slug: &str| {
            meninx_core::secrets::load(&self.paths.configuration_secrets_file(slug)).unwrap_or_else(|e| {
                tracing::warn!("profile {slug}: secrets not read: {e}");
                Vec::new()
            })
        };
        let mut out = if slug == meninx_core::COMMON_CONFIGURATION {
            Vec::new()
        } else {
            read(meninx_core::COMMON_CONFIGURATION)
        };
        for (k, v) in read(slug) {
            match out.iter_mut().find(|(n, _)| *n == k) {
                Some(slot) => slot.1 = v,
                None => out.push((k, v)),
            }
        }
        out
    }

    /// `ssh_secret.list`: the SSH passwords kept in the common profile, without values.
    pub(crate) fn ssh_secret_list(&self) -> Result<Vec<(String, String)>, ProtoError> {
        let _g = self.configs.lock().unwrap();
        self.ssh_secret_rekey();
        meninx_core::secrets::ssh_list(&meninx_core::secrets::ssh_file(&self.paths))
            .map_err(|e| super::core_error(&e))
    }

    /// `ssh_secret.values`: the same with the values (the app's askpass broker on this PC).
    pub(crate) fn ssh_secret_values(&self) -> Result<Vec<(String, String, String)>, ProtoError> {
        let _g = self.configs.lock().unwrap();
        self.ssh_secret_rekey();
        meninx_core::secrets::ssh_all(&meninx_core::secrets::ssh_file(&self.paths))
            .map_err(|e| super::core_error(&e))
    }

    /// Give entries saved under another name (before keys were accounts, or a config that
    /// changed) the account key; logged, never fatal. Under the store's lock.
    pub(crate) fn ssh_secret_rekey(&self) {
        let file = meninx_core::secrets::ssh_file(&self.paths);
        match meninx_core::secrets::ssh_rekey(&file, meninx_proto::askpass::ssh_account) {
            Ok(true) => tracing::info!("SSH passwords re-keyed by account"),
            Ok(false) => {}
            Err(e) => tracing::warn!("SSH passwords not re-keyed: {e}"),
        }
    }

    /// `ssh_secret.set`: kept under the account ssh reaches (`ssh_account`), audited with it only.
    pub(crate) fn ssh_secret_set(&self, who: &str, prompt: &str, value: &str) -> Result<Vec<(String, String)>, ProtoError> {
        let who = &meninx_proto::askpass::ssh_account(who);
        let file = meninx_core::secrets::ssh_file(&self.paths);
        {
            let _g = self.configs.lock().unwrap();
            meninx_core::secrets::ssh_set(&file, who, prompt, value).map_err(|e| secret_error(&e))?;
        }
        self.audit("ssh_secret.set", &format!("{who}: {}", meninx_core::secrets::ssh_prompt_key(prompt)));
        self.notify(Notify::ConfigurationsChanged);
        self.ssh_secret_list()
    }

    /// `ssh_secret.delete`.
    pub(crate) fn ssh_secret_delete(&self, who: &str, prompt: Option<&str>) -> Result<Vec<(String, String)>, ProtoError> {
        let who = &meninx_proto::askpass::ssh_account(who);
        let file = meninx_core::secrets::ssh_file(&self.paths);
        let removed = {
            let _g = self.configs.lock().unwrap();
            meninx_core::secrets::ssh_remove(&file, who, prompt).map_err(|e| super::core_error(&e))?
        };
        if removed {
            self.audit("ssh_secret.delete", who);
            self.notify(Notify::ConfigurationsChanged);
        }
        self.ssh_secret_list()
    }

    /// The names of profile `slug`'s secrets (`secret.list`, the tool's `list`).
    pub(crate) fn secret_names(&self, slug: &str) -> Result<Vec<String>, ProtoError> {
        let store = self.configs.lock().unwrap();
        store.require(slug).map_err(|e| super::core_error(&e))?;
        meninx_core::secrets::names(&self.paths.configuration_secrets_file(slug))
            .map_err(|e| super::core_error(&e))
    }

    /// Change profile `slug`'s secrets (under the store's lock, which serializes the writers);
    /// audited and announced with the names only. `by`: the session that asked (`None`: the
    /// profiles page). The names after it; the profile's name.
    fn secret_change(
        &self,
        slug: &str,
        change: &meninx_core::secrets::SecretChange,
        by: Option<&meninx_core::Session>,
    ) -> Result<(Vec<String>, String), SecretFail> {
        use meninx_core::secrets;
        let file = self.paths.configuration_secrets_file(slug);
        let profile = {
            let store = self.configs.lock().unwrap();
            let name = store.require(slug).map_err(SecretFail::Core)?.name.clone();
            secrets::apply(&file, change).map_err(SecretFail::Refused)?;
            name
        };
        let summary = change.summary();
        self.audit("profile.secret", &format!("{slug}: {summary}"));
        if let Some(s) = by {
            self.notify(Notify::ConfigurationEdited {
                slug: slug.to_owned(),
                name: profile.clone(),
                session: s.id.to_string(),
                session_title: s.title.clone(),
                summary,
                files: Vec::new(),
            });
        }
        self.notify(Notify::ConfigurationsChanged);
        Ok((secrets::names(&file).unwrap_or_default(), profile))
    }

    /// `secret.set` / `secret.import` / `secret.delete` from the profiles page.
    pub(crate) fn secret_request(
        &self,
        slug: &str,
        change: meninx_core::secrets::SecretChange,
    ) -> Result<Vec<String>, ProtoError> {
        match self.secret_change(slug, &change, None) {
            Ok((names, _)) => Ok(names),
            Err(SecretFail::Core(e)) => Err(super::core_error(&e)),
            Err(SecretFail::Refused(e)) => Err(secret_error(&e)),
        }
    }

    /// `meninx_profile_secret`: list the names, set, import from a file, delete. Values are
    /// never returned.
    fn profile_secret(&self, session: &str, args: &serde_json::Value) -> AgentToolResult {
        use meninx_core::secrets::SecretChange;
        let s = match self.resolve_session(session) {
            Ok(s) => s,
            Err(e) => return err(format!("session not available: {e}")),
        };
        let slug = s.configuration.clone();
        if slug.is_empty() {
            return err(profile_missing(&slug));
        }
        let change = match str_arg(args, "action").unwrap_or("list") {
            "list" => {
                return match self.secret_names(&slug) {
                    Ok(names) => ok(serde_json::json!({
                        "names": names,
                        "note": "Values are never shown. Sessions of this profile have them as environment variables (from their next start).",
                    })),
                    Err(e) => err(format!("{e:?}")),
                };
            }
            "set" => {
                let (Some(name), Some(value)) = (str_arg(args, "name"), str_arg(args, "value")) else {
                    return err("set: `name` and `value` are required");
                };
                SecretChange::Set {
                    name: name.to_owned(),
                    value: value.to_owned(),
                }
            }
            "import" => {
                let Some(file) = str_arg(args, "file").map(str::trim).filter(|f| !f.is_empty()) else {
                    return err("import: `file` (absolute path of the user's env file) is required");
                };
                let Some(list) = args.get("keys").and_then(|k| k.as_array()).filter(|k| !k.is_empty()) else {
                    return err("import: `keys` is required: [{key, name?}]");
                };
                let mut keys = Vec::new();
                for k in list {
                    let Some(key) = str_arg(k, "key") else {
                        return err("import: every entry of `keys` needs `key`");
                    };
                    let name = str_arg(k, "name").filter(|n| !n.trim().is_empty()).unwrap_or(key);
                    keys.push((key.to_owned(), name.to_owned()));
                }
                SecretChange::Import {
                    file: file.into(),
                    keys,
                }
            }
            "delete" => {
                let Some(name) = str_arg(args, "name") else {
                    return err("delete: `name` is required");
                };
                SecretChange::Delete { name: name.to_owned() }
            }
            _ => return err("`action` is list, set, import or delete"),
        };
        match self.secret_change(&slug, &change, Some(&s)) {
            Ok((names, profile)) => ok(serde_json::json!({
                "profile": profile,
                "done": change.summary(),
                "names": names,
                "note": "Sessions of this profile get it as an environment variable when they start next (restart this one to use it here). Never print its value.",
            })),
            Err(SecretFail::Core(e)) => err(e.to_string()),
            Err(SecretFail::Refused(e)) => err(format!("Nothing was changed. {e}")),
        }
    }

    /// `configuration.history`.
    pub(crate) fn configuration_history(
        &self,
        slug: &str,
        limit: u32,
    ) -> Result<Vec<ConfigurationChange>, ProtoError> {
        let store = self.configs.lock().unwrap();
        let log = store
            .history(slug, limit.clamp(1, 500) as usize)
            .map_err(|e| super::core_error(&e))?;
        Ok(log.into_iter().map(change_info).collect())
    }

    /// `configuration.restore`.
    pub(crate) fn configuration_restore(
        &self,
        slug: &str,
        id: &str,
    ) -> Result<meninx_proto::ConfigurationInfo, ProtoError> {
        let c = {
            let mut store = self.configs.lock().unwrap();
            let short: String = id.chars().take(7).collect();
            let note = ChangeNote::new(ChangeSource::Restore, format!("Restore version {short}"));
            store.restore(slug, id, &note).map_err(|e| super::core_error(&e))?;
            self.configuration_of(&store, slug)?
        };
        self.audit("configuration.restore", &format!("{slug}@{id}"));
        self.configuration_changed(slug);
        Ok(c)
    }
}

/// Why a secret change failed.
enum SecretFail {
    /// The profile is gone or the like.
    Core(meninx_core::Error),
    /// Refused (nothing changed).
    Refused(meninx_core::secrets::SecretError),
}

/// A refused secret change as the app reads it.
fn secret_error(e: &meninx_core::secrets::SecretError) -> ProtoError {
    use meninx_core::secrets::SecretError as E;
    match e {
        E::BadName(n) => ProtoError::new("invalid-secret-name").arg("name", n.clone()),
        E::Reserved(n) => ProtoError::new("reserved-secret-name").arg("name", n.clone()),
        E::BadValue(n) => ProtoError::new("invalid-secret-value").arg("name", n.clone()),
        E::TooMany => ProtoError::new("too-many-secrets")
            .arg("max", meninx_core::secrets::MAX_SECRETS.to_string()),
        E::KeyMissing { key, file } => ProtoError::new("secret-key-missing")
            .arg("key", key.clone())
            .arg("file", file.clone()),
        E::NotFound(n) => ProtoError::new("secret-not-found").arg("name", n.clone()),
        E::Io(d) => ProtoError::new("secret-io").arg("detail", d.clone()),
    }
}

/// What the profile tools answer when the session's profile cannot be used: it was started
/// without one (프로필 없음, an empty slug), or the profile was deleted since.
fn profile_missing(slug: &str) -> String {
    if slug.is_empty() {
        "this session was started without a profile: there is no profile to read or change. \
         Ask the user to start a session with a profile for that"
            .to_owned()
    } else {
        format!("this session's profile `{slug}` no longer exists")
    }
}

/// A file of the profile's memory (`memory/<name>.md`).
fn is_memory_path(path: &str) -> bool {
    path.strip_prefix(meninx_core::memory::MEMORY_DIR)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// What the agent reads when an edit was refused.
fn edit_error_text(e: &EditError) -> String {
    format!("Nothing was changed. {e}")
}
