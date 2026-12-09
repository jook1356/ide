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
use crate::secret_crypt;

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

/// Why a secret change was refused (nothing changed). `Display` is English, for the agent;
/// the server maps it to a protocol error for the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// Not an environment variable name (a letter or `_`, then letters, digits and `_`).
    BadName(String),
    /// A name Meninx or the agent uses itself.
    Reserved(String),
    /// The value of `name` is empty, has a line break or is too large.
    BadValue(String),
    /// More than [`MAX_SECRETS`].
    TooMany,
    /// An import's key is not in the file.
    KeyMissing { key: String, file: String },
    /// No secret of that name (delete).
    NotFound(String),
    /// Reading or writing a file failed.
    Io(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretError::BadName(n) => write!(
                f,
                "`{n}`: a secret's name is an environment variable name: a letter or _, then \
                 letters, digits and _ (e.g. DEPLOY_PASSWORD; `249_PASSWORD` would be SERVER_249_PASSWORD)"
            ),
            SecretError::Reserved(n) => {
                write!(f, "`{n}` is used by Meninx or the agent itself: pick another name")
            }
            SecretError::BadValue(n) => write!(
                f,
                "`{n}`: the value must be one line, not empty, at most {} KiB",
                MAX_VALUE / 1024
            ),
            SecretError::TooMany => write!(f, "a profile has at most {MAX_SECRETS} secrets"),
            SecretError::KeyMissing { key, file } => write!(f, "`{key}` is not in `{file}`"),
            SecretError::NotFound(n) => write!(f, "the profile has no secret `{n}`"),
            SecretError::Io(d) => f.write_str(d),
        }
    }
}

impl std::error::Error for SecretError {}

/// Whether `name` can be a secret's name. A name is an environment variable every shell can
/// use: a letter or `_`, then letters, digits and `_`.
pub fn check_name(name: &str) -> std::result::Result<(), SecretError> {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !first_ok || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') || name.len() > 128 {
        return Err(SecretError::BadName(name.to_owned()));
    }
    let upper = name.to_ascii_uppercase();
    if RESERVED.contains(&upper.as_str()) || RESERVED_PREFIXES.iter().any(|p| upper.starts_with(p)) {
        return Err(SecretError::Reserved(name.to_owned()));
    }
    Ok(())
}

/// Whether `value` can be the value of secret `name`.
pub fn check_value(name: &str, value: &str) -> std::result::Result<(), SecretError> {
    if value.is_empty() || value.contains(['\n', '\r', '\0']) || value.len() > MAX_VALUE {
        return Err(SecretError::BadValue(name.to_owned()));
    }
    Ok(())
}

/// The secrets in `file` (`NAME=value` lines, in file order, values sealed:
/// `secret_crypt.rs`); a missing file has none. Lines that are not a valid `NAME=value` are
/// skipped. Values of an older file kept in plain text are sealed now (best effort).
pub fn load(file: &Path) -> Result<Vec<(String, String)>> {
    let Some(text) = read_text(file)? else {
        return Ok(Vec::new());
    };
    let mut raw: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        if check_name(k).is_err() || v.is_empty() {
            continue;
        }
        match raw.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => slot.1 = v.to_owned(),
            None => raw.push((k.to_owned(), v.to_owned())),
        }
    }
    let (out, plain) = open_all(file, raw)?;
    if plain && let Err(e) = save(file, &out) {
        tracing::warn!(file = %file.display(), "secrets not sealed: {e}");
    }
    Ok(out)
}

/// The text of `file` (`None`: there is none).
fn read_text(file: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(file) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(IoAction::Reading, file, e)),
    }
}

/// Open the sealed values of `raw` (read from `file`); whether some were still plain text.
fn open_all(file: &Path, raw: Vec<(String, String)>) -> Result<(Vec<(String, String)>, bool)> {
    let fail = |d: String| Error::io(IoAction::Reading, file, std::io::Error::other(d));
    let plain = raw.iter().any(|(_, v)| !secret_crypt::is_sealed(v));
    if raw.iter().all(|(_, v)| !secret_crypt::is_sealed(v)) {
        return Ok((raw, plain));
    }
    let key = secret_crypt::key(folder(file), true).map_err(fail)?;
    let mut out = Vec::with_capacity(raw.len());
    for (k, v) in raw {
        let v = if secret_crypt::is_sealed(&v) { secret_crypt::open(&key, &k, &v).map_err(fail)? } else { v };
        out.push((k, v));
    }
    Ok((out, plain))
}

/// The folder of a secrets file (its key's folder).
fn folder(file: &Path) -> &Path {
    file.parent().unwrap_or(Path::new("."))
}

/// Whether some file of secrets folder `dir` holds sealed values already (its key exists).
fn folder_sealed(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| {
        let p = e.path();
        p.is_file()
            && p.file_name().is_some_and(|n| n != secret_crypt::KEY_FILE)
            && std::fs::read_to_string(&p).is_ok_and(|t| t.contains(&format!("={}", secret_crypt::SEALED)))
    })
}

/// Seal `entries` (`(key, value)`) for `file`, with `encode` turning a key into its text on
/// the line; written through a temporary file, so a reader never sees half of it.
fn write_sealed(
    file: &Path,
    header: &str,
    entries: &[(String, String)],
    encode: impl Fn(&str) -> String,
) -> Result<()> {
    let dir = folder(file);
    crate::paths::ensure_dir(dir)?;
    let fail = |d: String| Error::io(IoAction::Writing, file, std::io::Error::other(d));
    let key = secret_crypt::key(dir, folder_sealed(dir)).map_err(fail)?;
    let mut text = String::from(header);
    for (k, v) in entries {
        text.push_str(&encode(k));
        text.push('=');
        text.push_str(&secret_crypt::seal(&key, k, v).map_err(fail)?);
        text.push('\n');
    }
    let tmp = file.with_extension(format!(
        "{}.tmp",
        file.extension().and_then(|e| e.to_str()).unwrap_or("secrets")
    ));
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| Error::io(IoAction::Writing, &tmp, e))?;
    std::fs::rename(&tmp, file).map_err(|e| Error::io(IoAction::Writing, file, e))
}

/// The names in `file`, sorted.
pub fn names(file: &Path) -> Result<Vec<String>> {
    let mut n: Vec<String> = load(file)?.into_iter().map(|(k, _)| k).collect();
    n.sort();
    Ok(n)
}

/// Write `secrets` to `file`, sealed.
fn save(file: &Path, secrets: &[(String, String)]) -> Result<()> {
    write_sealed(
        file,
        "# Meninx profile secrets: written by Meninx, values sealed, given to sessions as env vars\n",
        secrets,
        str::to_owned,
    )
}

fn io_err(e: Error) -> SecretError {
    SecretError::Io(e.to_string())
}

/// Set (add or replace) the secrets `pairs` in `file`, all or none; whether each one replaced
/// an existing value.
pub fn set(file: &Path, pairs: &[(String, String)]) -> std::result::Result<Vec<bool>, SecretError> {
    for (k, v) in pairs {
        check_name(k)?;
        check_value(k, v)?;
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
        return Err(SecretError::TooMany);
    }
    save(file, &all).map_err(io_err)?;
    Ok(replaced)
}

/// Copy the values of `keys` (`(key in src, secret name)`) from the user's env file `src` into
/// `file`, all or none, without them leaving Meninx; the names set. The last of a repeated key
/// counts, as when a shell reads the file.
pub fn import(
    file: &Path,
    src: &Path,
    keys: &[(String, String)],
) -> std::result::Result<Vec<String>, SecretError> {
    let text = std::fs::read_to_string(src)
        .map_err(|e| SecretError::Io(format!("`{}` not read: {e}", src.display())))?;
    let entries = parse_env_file(&text);
    let mut pairs = Vec::new();
    for (key, name) in keys {
        let (_, value) = entries.iter().rev().find(|(k, _)| k == key).ok_or_else(|| {
            SecretError::KeyMissing {
                key: key.clone(),
                file: src.display().to_string(),
            }
        })?;
        pairs.push((name.clone(), value.clone()));
    }
    set(file, &pairs)?;
    Ok(pairs.into_iter().map(|(k, _)| k).collect())
}

/// What a change of a profile's secrets does (`apply`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretChange {
    Set { name: String, value: String },
    /// From the user's env file: `(key, name)` pairs.
    Import { file: std::path::PathBuf, keys: Vec<(String, String)> },
    Delete { name: String },
}

impl SecretChange {
    /// English, names only (the audit line and the user's notice).
    pub fn summary(&self) -> String {
        match self {
            SecretChange::Set { name, .. } => format!("Saved secret {name}"),
            SecretChange::Import { file, keys } => {
                let n: Vec<&str> = keys.iter().map(|(_, n)| n.as_str()).collect();
                format!("Imported secret {} from {}", n.join(", "), file.display())
            }
            SecretChange::Delete { name } => format!("Deleted secret {name}"),
        }
    }
}

/// Apply `change` to the secrets in `file`.
pub fn apply(file: &Path, change: &SecretChange) -> std::result::Result<(), SecretError> {
    match change {
        SecretChange::Set { name, value } => set(file, &[(name.clone(), value.clone())]).map(drop),
        SecretChange::Import { file: src, keys } => {
            if !src.is_absolute() {
                return Err(SecretError::Io(format!("`{}` is not an absolute path", src.display())));
            }
            import(file, src, keys).map(drop)
        }
        SecretChange::Delete { name } => match remove(file, name).map_err(io_err)? {
            true => Ok(()),
            false => Err(SecretError::NotFound(name.clone())),
        },
    }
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

// ---------------------------------------------------------------------------------------------
// SSH passwords (`docs/profile-editing.md` "SSH passwords"): what ssh asks when the app (or the
// daemon) connects somewhere, kept in the common profile's `<COMMON>.ssh` next to its secrets,
// sealed the same way, never given to sessions as environment variables and never shown.
// An entry is `(who, prompt)`: the connection as `Transport::describe` names it (`ssh myhost`)
// and the question's key ([`ssh_prompt_key`]).

/// The prompt key of every password question (`me@host's password:`): one saved password
/// answers it whatever the exact text (the server dialog saves one before ssh asks).
pub const SSH_PASSWORD: &str = "*password";

/// The key a question of ssh is kept under: [`SSH_PASSWORD`] for a password, else the text as
/// ssh wrote it (trimmed; e.g. `Enter passphrase for key '...':`).
pub fn ssh_prompt_key(prompt: &str) -> String {
    let t = prompt.trim();
    if t.to_lowercase().ends_with("password:") {
        SSH_PASSWORD.to_owned()
    } else {
        t.to_owned()
    }
}

/// The SSH password file of the data dir (the common profile's).
pub fn ssh_file(paths: &crate::paths::Paths) -> std::path::PathBuf {
    paths
        .configuration_secrets_file(crate::configuration::COMMON_CONFIGURATION)
        .with_extension("ssh")
}

fn ssh_join(who: &str, key: &str) -> String {
    format!("{who}\t{key}")
}

/// Every saved answer: `(who, prompt key, value)`.
pub fn ssh_all(file: &Path) -> Result<Vec<(String, String, String)>> {
    use base64::Engine as _;
    let Some(text) = read_text(file)? else {
        return Ok(Vec::new());
    };
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let mut raw: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let Some(k) = b64.decode(k).ok().and_then(|b| String::from_utf8(b).ok()) else { continue };
        if !k.contains('\t') || v.is_empty() {
            continue;
        }
        match raw.iter_mut().find(|(n, _)| *n == k) {
            Some(slot) => slot.1 = v.to_owned(),
            None => raw.push((k, v.to_owned())),
        }
    }
    let (out, _) = open_all(file, raw)?;
    Ok(out
        .into_iter()
        .filter_map(|(k, v)| {
            let (who, key) = k.split_once('\t')?;
            Some((who.to_owned(), key.to_owned(), v))
        })
        .collect())
}

/// The saved answers without their values: `(who, prompt key)`, sorted.
pub fn ssh_list(file: &Path) -> Result<Vec<(String, String)>> {
    let mut v: Vec<(String, String)> = ssh_all(file)?.into_iter().map(|(w, k, _)| (w, k)).collect();
    v.sort();
    Ok(v)
}

fn ssh_save(file: &Path, all: &[(String, String, String)]) -> Result<()> {
    use base64::Engine as _;
    let entries: Vec<(String, String)> = all.iter().map(|(w, k, v)| (ssh_join(w, k), v.clone())).collect();
    write_sealed(
        file,
        "# Meninx SSH passwords: written by Meninx, values sealed, never given to sessions\n",
        &entries,
        |k| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(k),
    )
}

/// Give every saved answer the key `account(who)` (the account ssh reaches); on the same key the
/// later entry wins. Whether the file changed.
pub fn ssh_rekey(file: &Path, account: impl Fn(&str) -> String) -> Result<bool> {
    let all = ssh_all(file)?;
    let mut out: Vec<(String, String, String)> = Vec::with_capacity(all.len());
    let mut changed = false;
    for (w, k, v) in all {
        let a = account(&w);
        if a.is_empty() || a.contains(['\t', '\n', '\r']) {
            out.push((w, k, v));
            continue;
        }
        changed |= a != w;
        match out.iter_mut().find(|(ow, ok, _)| *ow == a && *ok == k) {
            Some(slot) => slot.2 = v,
            None => out.push((a, k, v)),
        }
    }
    if changed {
        ssh_save(file, &out)?;
    }
    Ok(changed)
}

/// Save the answer `value` to question `prompt` (a prompt or a prompt key) of connection `who`.
pub fn ssh_set(file: &Path, who: &str, prompt: &str, value: &str) -> std::result::Result<(), SecretError> {
    let who = who.trim();
    if who.is_empty() || who.contains(['\t', '\n', '\r']) {
        return Err(SecretError::BadName(who.to_owned()));
    }
    check_value(who, value)?;
    let key = ssh_prompt_key(prompt);
    let mut all = ssh_all(file).map_err(io_err)?;
    match all.iter_mut().find(|(w, k, _)| w == who && *k == key) {
        Some(slot) => slot.2 = value.to_owned(),
        None => all.push((who.to_owned(), key, value.to_owned())),
    }
    if all.len() > MAX_SECRETS {
        return Err(SecretError::TooMany);
    }
    ssh_save(file, &all).map_err(io_err)
}

/// Remove the saved answers of `who` (only question `prompt`'s, when given); whether one was.
pub fn ssh_remove(file: &Path, who: &str, prompt: Option<&str>) -> Result<bool> {
    let key = prompt.map(ssh_prompt_key);
    let mut all = ssh_all(file)?;
    let before = all.len();
    all.retain(|(w, k, _)| !(w == who && key.as_ref().is_none_or(|p| p == k)));
    if all.len() == before {
        return Ok(false);
    }
    ssh_save(file, &all)?;
    Ok(true)
}

/// The saved answer to ssh's question `prompt` when connecting `who` (`None`: none saved, or
/// the store cannot be read: logged).
pub fn ssh_answer(paths: &crate::paths::Paths, who: &str, prompt: &str) -> Option<String> {
    let key = ssh_prompt_key(prompt);
    match ssh_all(&ssh_file(paths)) {
        Ok(all) => all.into_iter().find(|(w, k, _)| w == who && *k == key).map(|(_, _, v)| v),
        Err(e) => {
            tracing::warn!("SSH passwords not read: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_util::TempDir;

    #[test]
    fn names_and_values() {
        assert!(check_name("DEPLOY_PASSWORD").is_ok());
        assert!(check_name("_x1").is_ok());
        for bad in ["", "249_PASSWORD", "A-B", "A B"] {
            assert_eq!(check_name(bad), Err(SecretError::BadName(bad.into())), "{bad}");
        }
        for reserved in ["PATH", "path", "MENINX_X", "CLAUDE_CODE_X"] {
            assert!(matches!(check_name(reserved), Err(SecretError::Reserved(_))), "{reserved}");
        }
        assert!(check_value("A", "p@ss=word").is_ok());
        assert!(check_value("A", "").is_err());
        assert!(check_value("A", "a\nb").is_err());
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
    fn sealed_on_disk_and_plain_files_sealed() {
        let t = TempDir::new("secrets-sealed");
        let f = t.0.join("secrets").join("team.env");
        set(&f, &[("TOKEN".into(), "hunter2".into())]).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("TOKEN=v2:"), "{text}");
        assert_eq!(load(&f).unwrap(), [("TOKEN".to_owned(), "hunter2".to_owned())]);
        // An older plain file: read as it is, sealed on the way.
        let old = t.0.join("secrets").join("old.env");
        std::fs::write(&old, "# x\nA=plain\n").unwrap();
        assert_eq!(load(&old).unwrap(), [("A".to_owned(), "plain".to_owned())]);
        assert!(!std::fs::read_to_string(&old).unwrap().contains("plain"));
        assert_eq!(load(&old).unwrap(), [("A".to_owned(), "plain".to_owned())]);
    }

    #[test]
    fn ssh_passwords() {
        let t = TempDir::new("secrets-ssh");
        let paths = crate::paths::Paths::new(&t.0);
        let f = ssh_file(&paths);
        assert_eq!(ssh_prompt_key("me@box's password: "), SSH_PASSWORD);
        assert_eq!(ssh_prompt_key("Enter passphrase for key 'k': "), "Enter passphrase for key 'k':");
        assert_eq!(ssh_answer(&paths, "ssh box", "me@box's password: "), None);
        ssh_set(&f, "ssh box", SSH_PASSWORD, "pw=1").unwrap();
        ssh_set(&f, "ssh box", "Enter passphrase for key 'k': ", "pp").unwrap();
        ssh_set(&f, "ssh other", "x@other's Password:", "o").unwrap();
        assert!(!std::fs::read_to_string(&f).unwrap().contains("pw=1"));
        assert_eq!(ssh_answer(&paths, "ssh box", "root@box's password: ").as_deref(), Some("pw=1"));
        assert_eq!(ssh_answer(&paths, "ssh box", "Enter passphrase for key 'k':").as_deref(), Some("pp"));
        assert_eq!(ssh_answer(&paths, "ssh nope", "a's password:"), None);
        assert_eq!(ssh_list(&f).unwrap().len(), 3);
        assert!(ssh_set(&f, "", SSH_PASSWORD, "x").is_err());
        assert!(ssh_set(&f, "ssh box", SSH_PASSWORD, "a\nb").is_err());
        assert!(ssh_remove(&f, "ssh box", Some("me@box's password:")).unwrap());
        assert_eq!(ssh_answer(&paths, "ssh box", "me@box's password:"), None);
        assert!(ssh_remove(&f, "ssh box", None).unwrap());
        assert_eq!(ssh_list(&f).unwrap(), [("ssh other".to_owned(), SSH_PASSWORD.to_owned())]);
        // Re-keyed by account: an alias joins its user@host entry (the later one wins).
        ssh_set(&f, "ssh me@10.0.0.5", SSH_PASSWORD, "old").unwrap();
        ssh_set(&f, "ssh box", SSH_PASSWORD, "new").unwrap();
        let account = |w: &str| if w == "ssh box" { "ssh me@10.0.0.5".to_owned() } else { w.to_owned() };
        assert!(ssh_rekey(&f, account).unwrap());
        assert!(!ssh_rekey(&f, account).unwrap(), "already keyed");
        assert_eq!(ssh_answer(&paths, "ssh me@10.0.0.5", "a's password:").as_deref(), Some("new"));
        assert_eq!(ssh_list(&f).unwrap().len(), 2);
        // The profile secrets of the same folder share the key.
        set(&paths.configuration_secrets_file("p"), &[("A".into(), "b".into())]).unwrap();
        assert_eq!(load(&paths.configuration_secrets_file("p")).unwrap().len(), 1);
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
