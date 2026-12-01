//! Claude Code's account integration (`docs/agent-bridge.md`, "Account integration"): the
//! folders Meninx sets up ([`HookTargets::trust_dirs`]) are marked trusted in the account's
//! `.claude.json` (`projects.<folder>.hasTrustDialogAccepted`), so a new session folder
//! ("Accessing workspace") and the folders it adds ("Adding a new directory": handoff files,
//! repositories' git dirs) start without a question. Claude Code also takes a trusted parent
//! folder for its children (checked 2026-12-01 with the data folder and the repositories).
//!
//! Without an account (the CLI's default login) the file is `$CLAUDE_CONFIG_DIR/.claude.json`,
//! else `~/.claude.json`: Claude Code keeps it beside, not inside, `~/.claude` ([`config_file`]).
//!
//! Only entries Meninx changed carry [`MARK`]; uninstall clears the trust of those only, so a
//! folder the user trusted is left alone. Everything else in the file is kept.

use std::path::{Path, PathBuf};

use meninx_core::{Error, IoAction, Result};
use serde_json::{Map, Value};

use crate::{AccountDir, HookTargets, IntegrationReport, IntegrationStatus};

/// Set on a project entry whose trust Meninx set.
const MARK: &str = "meninxTrusted";
const TRUSTED: &str = "hasTrustDialogAccepted";

/// The `.claude.json` Claude Code reads for `acct` (`None`: its default login).
pub(crate) fn config_file(acct: Option<&AccountDir>) -> Option<PathBuf> {
    if let Some(a) = acct {
        return Some(a.dir.join(".claude.json"));
    }
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d).join(".claude.json"));
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".claude.json"))
}

/// [`config_file`], or an error when there is no home folder to find it in.
fn require_file(acct: Option<&AccountDir>) -> Result<PathBuf> {
    config_file(acct).ok_or_else(|| {
        Error::io(
            IoAction::Reading,
            ".claude.json",
            std::io::Error::new(std::io::ErrorKind::NotFound, "no home folder"),
        )
    })
}

/// A folder as Claude Code keys it: forward slashes, no verbatim prefix.
fn key(p: &Path) -> String {
    let s = p.display().to_string();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.replace('\\', "/").trim_end_matches('/').to_owned()
}

fn same(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

fn read(path: &Path) -> Result<Value> {
    match std::fs::read(path) {
        Ok(b) if b.iter().all(u8::is_ascii_whitespace) => Ok(Value::Object(Map::new())),
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|e| Error::io(IoAction::Reading, path, std::io::Error::other(e.to_string()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(e) => Err(Error::io(IoAction::Reading, path, e)),
    }
}

/// Written next to the file and moved over it, so Claude Code never reads half of it.
fn write(path: &Path, v: &Value) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    meninx_core::ensure_dir(dir)?;
    let text = serde_json::to_string_pretty(v).expect("json");
    let tmp = dir.join(".claude.json.meninx-tmp");
    std::fs::write(&tmp, &text).map_err(|e| Error::io(IoAction::Writing, &tmp, e))?;
    if std::fs::rename(&tmp, path).is_err() {
        // The file is held open (Windows): write it in place.
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, text).map_err(|e| Error::io(IoAction::Writing, path, e))?;
    }
    Ok(())
}

/// Whether `dir` or a folder above it is trusted.
fn trusted(projects: &Map<String, Value>, dir: &str) -> bool {
    projects.iter().any(|(k, v)| {
        let k = k.trim_end_matches('/');
        let under = same(k, dir)
            || (dir.get(..k.len()).is_some_and(|head| same(head, k)) && dir.as_bytes().get(k.len()) == Some(&b'/'));
        under && v.get(TRUSTED).and_then(Value::as_bool) == Some(true)
    })
}

fn projects(v: &Value) -> Map<String, Value> {
    v.get("projects").and_then(Value::as_object).cloned().unwrap_or_default()
}

/// Missing: the first folder (Meninx's data folder) is not trusted. Outdated: it is, another
/// (e.g. a repository registered since) is not. Installed: all are.
pub(crate) fn status(acct: Option<&AccountDir>, targets: &HookTargets) -> IntegrationStatus {
    let Some(first) = targets.trust_dirs.first() else {
        return IntegrationStatus::NotNeeded;
    };
    let Some(Ok(v)) = config_file(acct).map(|f| read(&f)) else {
        return IntegrationStatus::Missing;
    };
    let p = projects(&v);
    if !trusted(&p, &key(first)) {
        IntegrationStatus::Missing
    } else if targets.trust_dirs.iter().all(|d| trusted(&p, &key(d))) {
        IntegrationStatus::Installed
    } else {
        IntegrationStatus::Outdated
    }
}

pub(crate) fn install(acct: Option<&AccountDir>, targets: &HookTargets) -> Result<IntegrationReport> {
    let file = require_file(acct)?;
    let mut v = read(&file)?;
    if !v.is_object() {
        v = Value::Object(Map::new());
    }
    if !v.get("projects").is_some_and(Value::is_object) {
        v["projects"] = Value::Object(Map::new());
    }
    let projects = v["projects"].as_object_mut().expect("object");
    let mut changed = false;
    for d in &targets.trust_dirs {
        let k = key(d);
        if trusted(projects, &k) {
            continue;
        }
        let existing = projects.keys().find(|e| same(e.trim_end_matches('/'), &k)).cloned();
        let entry = projects
            .entry(existing.unwrap_or(k))
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        entry[TRUSTED] = true.into();
        entry[MARK] = true.into();
        changed = true;
    }
    if changed {
        write(&file, &v)?;
    }
    Ok(IntegrationReport::default())
}

pub(crate) fn uninstall(acct: Option<&AccountDir>) -> Result<()> {
    let file = require_file(acct)?;
    if !file.exists() {
        return Ok(());
    }
    let mut v = read(&file)?;
    let Some(projects) = v.get_mut("projects").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    let mut changed = false;
    for entry in projects.values_mut() {
        if let Some(o) = entry.as_object_mut()
            && o.remove(MARK).is_some()
        {
            o.insert(TRUSTED.into(), false.into());
            changed = true;
        }
    }
    if changed {
        write(&file, &v)?;
    }
    Ok(())
}
