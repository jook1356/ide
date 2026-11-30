//! A profile's secrets (`docs/profile-editing.md` "Secrets"): passwords, tokens and keys its
//! sessions need, given to every session of the profile as environment variables. They live in
//! `<data>/secrets/<slug>.env`, outside the profile's folder, so they are never committed to its
//! history, never copied into a session folder and never shown to an agent: an agent sees the
//! names and uses `$NAME`; Meninx reads a value from a file the user points at (`import`)
//! without it passing through the agent.
//!
//! The file is `NAME=value` lines (no quoting: the value is the rest of the line), written by
//! Meninx only.

use std::path::Path;

use crate::error::{Error, IoAction, Result};

/// Longest secret value (bytes).
pub const MAX_VALUE: usize = 32 * 1024;
/// Most secrets of one profile.
pub const MAX_SECRETS: usize = 200;

/// Names a session's environment needs for itself (set by the launch, or changing which
/// account or config home the agent uses).
const RESERVED: &[&str] = &[
    "PATH",
    "PATHEXT",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "SYSTEMROOT",
    "COMSPEC",
    "SHELL",
    "TERM",
    "COLORTERM",
    "TEMP",
    "TMP",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
];
/// Prefixes of names Meninx and the agent CLIs use for themselves.
const RESERVED_PREFIXES: &[&str] = &["MENINX_", "CLAUDE_CODE_"];

/// Why `name` cannot be a secret's name (`None`: it can). A name is an environment variable
/// every shell can use: a letter or `_`, then letters, digits and `_`.
pub fn invalid_name(name: &str) -> Option<String> {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !first_ok || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') || name.len() > 128 {
        return Some(format!(
            "`{name}`: a secret's name is an environment variable name: a letter or _, then \
             letters, digits and _ (e.g. DEPLOY_PASSWORD; `249_PASSWORD` would be SERVER_249_PASSWORD)"
        ));
    }
    let upper = name.to_ascii_uppercase();
    if RESERVED.contains(&upper.as_str()) || RESERVED_PREFIXES.iter().any(|p| upper.starts_with(p)) {
        return Some(format!("`{name}` is used by Meninx or the agent itself: pick another name"));
    }
    None
}

/// Why `value` cannot be a secret's value (`None`: it can).
pub fn invalid_value(value: &str) -> Option<String> {
    if value.is_empty() {
        return Some("the value is empty".into());
    }
    if value.contains(['\n', '\r', '\0']) {
        return Some("the value has a line break or NUL (one line only)".into());
    }
    if value.len() > MAX_VALUE {
        return Some(format!("the value is larger than {} KiB", MAX_VALUE / 1024));
    }
    None
}

/// The secrets in `file` (`NAME=value` lines, in file order); a missing file has none.
/// Lines that are not a valid `NAME=value` are skipped.
pub fn load(file: &Path) -> Result<Vec<(String, String)>> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(IoAction::Reading, file, e)),
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        if invalid_name(k).is_some() || v.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => slot.1 = v.to_owned(),
            None => out.push((k.to_owned(), v.to_owned())),
        }
    }
    Ok(out)
}

/// The names in `file`, sorted.
pub fn names(file: &Path) -> Result<Vec<String>> {
    let mut n: Vec<String> = load(file)?.into_iter().map(|(k, _)| k).collect();
    n.sort();
    Ok(n)
}

/// Write `secrets` to `file` (through a temporary file, so a reader never sees half of it).
fn save(file: &Path, secrets: &[(String, String)]) -> Result<()> {
    if let Some(parent) = file.parent() {
        crate::paths::ensure_dir(parent)?;
    }
    let mut text = String::from("# Meninx profile secrets: written by Meninx, given to sessions as env vars\n");
    for (k, v) in secrets {
        text.push_str(k);
        text.push('=');
        text.push_str(v);
        text.push('\n');
    }
    let tmp = file.with_extension("env.tmp");
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| Error::io(IoAction::Writing, &tmp, e))?;
    std::fs::rename(&tmp, file).map_err(|e| Error::io(IoAction::Writing, file, e))
}

/// Why a [`set`] was refused (`Display` is English, for the agent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretError::Invalid(s) | SecretError::Io(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for SecretError {}

fn io_err(e: Error) -> SecretError {
    SecretError::Io(e.to_string())
}

/// Set (add or replace) the secrets `pairs` in `file`, all or none; whether each one replaced
/// an existing value.
pub fn set(file: &Path, pairs: &[(String, String)]) -> std::result::Result<Vec<bool>, SecretError> {
    for (k, v) in pairs {
        if let Some(why) = invalid_name(k) {
            return Err(SecretError::Invalid(why));
        }
        if let Some(why) = invalid_value(v) {
            return Err(SecretError::Invalid(format!("`{k}`: {why}")));
        }
    }
    let mut all = load(file).map_err(io_err)?;
    let mut replaced = Vec::new();
    for (k, v) in pairs {
        match all.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => {
                slot.1 = v.clone();
                replaced.push(true);
            }
            None => {
                all.push((k.clone(), v.clone()));
                replaced.push(false);
            }
        }
    }
    if all.len() > MAX_SECRETS {
        return Err(SecretError::Invalid(format!("a profile has at most {MAX_SECRETS} secrets")));
    }
    save(file, &all).map_err(io_err)?;
    Ok(replaced)
}

/// Remove secret `name` from `file`; whether it was there.
pub fn remove(file: &Path, name: &str) -> Result<bool> {
    let mut all = load(file)?;
    let before = all.len();
    all.retain(|(k, _)| k != name);
    if all.len() == before {
        return Ok(false);
    }
    save(file, &all)?;
    Ok(true)
}

/// The `KEY=value` entries of a user's `.env` file, for an import: `export ` prefixes and `#`
/// comment lines skipped, surrounding quotes removed. Keys are taken as written (also ones a
/// shell could not use, e.g. `249_PASSWORD`: the import gives them a valid name).
pub fn parse_env_file(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        let v = v.trim();
        let v = ['"', '\'']
            .iter()
            .find_map(|q| v.strip_prefix(*q).and_then(|r| r.strip_suffix(*q)))
            .unwrap_or(v);
        out.push((k.to_owned(), v.to_owned()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_util::TempDir;

    #[test]
    fn names_and_values() {
        assert!(invalid_name("DEPLOY_PASSWORD").is_none());
        assert!(invalid_name("_x1").is_none());
        for bad in ["", "249_PASSWORD", "A-B", "A B", "PATH", "path", "MENINX_X", "CLAUDE_CODE_X"] {
            assert!(invalid_name(bad).is_some(), "{bad}");
        }
        assert!(invalid_value("p@ss=word").is_none());
        assert!(invalid_value("").is_some());
        assert!(invalid_value("a\nb").is_some());
    }

    #[test]
    fn set_load_remove() {
        let t = TempDir::new("secrets");
        let f = t.0.join("secrets").join("team.env");
        assert_eq!(load(&f).unwrap(), []);
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(set(&f, &[pair("B_TOKEN", "t=1"), pair("A_PASS", "p")]).unwrap(), [false, false]);
        assert_eq!(set(&f, &[pair("A_PASS", "q")]).unwrap(), [true]);
        assert_eq!(load(&f).unwrap(), [pair("B_TOKEN", "t=1"), pair("A_PASS", "q")]);
        assert_eq!(names(&f).unwrap(), ["A_PASS", "B_TOKEN"]);
        // One invalid pair: nothing is written.
        assert!(set(&f, &[pair("C", "c"), pair("9X", "x")]).is_err());
        assert_eq!(names(&f).unwrap(), ["A_PASS", "B_TOKEN"]);
        assert!(remove(&f, "A_PASS").unwrap());
        assert!(!remove(&f, "A_PASS").unwrap());
        assert_eq!(names(&f).unwrap(), ["B_TOKEN"]);
    }

    #[test]
    fn env_file() {
        let text = "# c\n249_IP=10.0.0.1\nexport TOKEN=\"a b\"\nQ='x'\nbad line\n=v\nE=\n";
        assert_eq!(
            parse_env_file(text),
            [
                ("249_IP".to_owned(), "10.0.0.1".to_owned()),
                ("TOKEN".into(), "a b".into()),
                ("Q".into(), "x".into()),
                ("E".into(), String::new()),
            ]
        );
    }
}
