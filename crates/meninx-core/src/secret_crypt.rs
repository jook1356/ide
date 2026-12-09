//! Secrets at rest (`docs/profile-editing.md` "Secrets", "Encryption"): every value in a secret
//! store file is sealed with XChaCha20-Poly1305 (the entry's key as associated data, so a value
//! cannot be moved to another name), as `v2:<base64(nonce || ciphertext)>`.
//!
//! The 32-byte key of a secrets folder lives in the OS store where there is one (Windows
//! Credential Manager, macOS Keychain; service `meninx`, account `secrets-key:<hash of the
//! folder>`, so each data dir has its own), else in `<folder>/.key` (Linux, or when the OS
//! store cannot be used, e.g. a Windows logon without credentials such as an SSH key logon).
//! A `.key` file, once there, wins: the key never moves between the two.
//!
//! What this protects: the files themselves (copies, backups, a stray `cat`). It does not hide
//! the values from programs of the same user, which can ask the OS store too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

/// The prefix of a sealed value.
pub const SEALED: &str = "v2:";
/// The key file of a folder whose key is not in the OS store.
pub const KEY_FILE: &str = ".key";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;

/// A folder's key.
#[derive(Clone)]
pub struct Key([u8; KEY_LEN]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

/// Keys already read, per folder (the OS store is asked once per process).
fn cache() -> &'static Mutex<HashMap<PathBuf, Key>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Key>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Whether `value` is sealed.
pub fn is_sealed(value: &str) -> bool {
    value.starts_with(SEALED)
}

/// Seal `value` stored under `name`.
pub fn seal(key: &Key, name: &str, value: &str) -> Result<String, String> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| format!("no random numbers: {e}"))?;
    let cipher = XChaCha20Poly1305::new((&key.0).into());
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: value.as_bytes(), aad: name.as_bytes() })
        .map_err(|_| "encryption failed".to_owned())?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    Ok(format!("{SEALED}{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(out)))
}

/// Open `sealed` stored under `name`.
pub fn open(key: &Key, name: &str, sealed: &str) -> Result<String, String> {
    let body = sealed.strip_prefix(SEALED).ok_or("not a sealed value")?;
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(body.trim())
        .map_err(|_| "a sealed value is damaged".to_owned())?;
    if bytes.len() < NONCE_LEN {
        return Err("a sealed value is damaged".into());
    }
    let (nonce, ct) = bytes.split_at(NONCE_LEN);
    let cipher = XChaCha20Poly1305::new((&key.0).into());
    let plain = cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad: name.as_bytes() })
        .map_err(|_| "a sealed value cannot be opened with this key (another key, or damaged)".to_owned())?;
    String::from_utf8(plain).map_err(|_| "a sealed value is damaged".into())
}

/// The key of secrets folder `dir`. `existing`: the folder already holds sealed values (then
/// a missing key is an error, never replaced by a new one, which would lose them).
pub fn key(dir: &Path, existing: bool) -> Result<Key, String> {
    if let Some(k) = cache().lock().unwrap().get(dir) {
        return Ok(k.clone());
    }
    let k = find_or_create(dir, existing)?;
    cache().lock().unwrap().insert(dir.to_owned(), k.clone());
    Ok(k)
}

fn find_or_create(dir: &Path, existing: bool) -> Result<Key, String> {
    let file = dir.join(KEY_FILE);
    if let Some(k) = read_key_file(&file)? {
        return Ok(k);
    }
    let account = os_account(dir);
    match os_store::get(&account) {
        Ok(Some(k)) => return Ok(k),
        Ok(None) if existing => {
            return Err("the key of the secret store is gone from the OS credential store".into());
        }
        Err(e) if existing => {
            return Err(format!("the OS credential store cannot be used here: {e}"));
        }
        Ok(None) | Err(_) => {}
    }
    let mut raw = [0u8; KEY_LEN];
    getrandom::fill(&mut raw).map_err(|e| format!("no random numbers: {e}"))?;
    let k = Key(raw);
    // Kept in the OS store when it takes it and gives it back; else in the folder.
    match os_store::set(&account, &k).and_then(|()| os_store::get(&account)) {
        Ok(Some(back)) if back.0 == k.0 => return Ok(k),
        Ok(_) => tracing::warn!("secret store key: the OS store did not keep it; using {}", file.display()),
        Err(e) => tracing::info!("secret store key in {} ({e})", file.display()),
    }
    write_key_file(&file, &k)?;
    Ok(k)
}

/// The OS store's account name of folder `dir`: stable per folder, short.
fn os_account(dir: &Path) -> String {
    use sha2::Digest as _;
    let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
    let h = sha2::Sha256::digest(canon.to_string_lossy().as_bytes());
    let hex: String = h.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("secrets-key:{hex}")
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD_NO_PAD
}

fn read_key_file(file: &Path) -> Result<Option<Key>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("`{}` not read: {e}", file.display())),
    };
    decode_key(text.trim()).map(Some).ok_or_else(|| format!("`{}` is not a key", file.display()))
}

fn decode_key(text: &str) -> Option<Key> {
    let bytes = b64().decode(text).ok()?;
    let raw: [u8; KEY_LEN] = bytes.try_into().ok()?;
    Some(Key(raw))
}

fn write_key_file(file: &Path, k: &Key) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("`{}` not created: {e}", parent.display()))?;
    }
    let text = format!("{}\n", b64().encode(k.0));
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(file)
            .map_err(|e| format!("`{}` not written: {e}", file.display()))?;
        f.write_all(text.as_bytes()).map_err(|e| format!("`{}` not written: {e}", file.display()))
    }
    #[cfg(not(unix))]
    {
        std::fs::write(file, text).map_err(|e| format!("`{}` not written: {e}", file.display()))
    }
}

/// The OS credential store (`keyring`): Windows and macOS. Elsewhere, and in tests, there is
/// none (the key goes into the folder).
mod os_store {
    use super::Key;

    #[cfg(all(any(windows, target_os = "macos"), not(test)))]
    fn entry(account: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new("meninx", account).map_err(|e| e.to_string())
    }

    #[cfg(all(any(windows, target_os = "macos"), not(test)))]
    pub fn get(account: &str) -> Result<Option<Key>, String> {
        if std::env::var_os("MENINX_SECRETS_KEY_FILE").is_some() {
            return Err("off (MENINX_SECRETS_KEY_FILE)".into());
        }
        match entry(account)?.get_password() {
            Ok(text) => super::decode_key(text.trim())
                .map(Some)
                .ok_or_else(|| "the stored key is not a key".to_owned()),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), not(test)))]
    pub fn set(account: &str, k: &Key) -> Result<(), String> {
        use base64::Engine as _;
        if std::env::var_os("MENINX_SECRETS_KEY_FILE").is_some() {
            return Err("off (MENINX_SECRETS_KEY_FILE)".into());
        }
        entry(account)?.set_password(&super::b64().encode(k.0)).map_err(|e| e.to_string())
    }

    #[cfg(not(all(any(windows, target_os = "macos"), not(test))))]
    pub fn get(_account: &str) -> Result<Option<Key>, String> {
        Err("no OS credential store".into())
    }

    #[cfg(not(all(any(windows, target_os = "macos"), not(test))))]
    pub fn set(_account: &str, _k: &Key) -> Result<(), String> {
        Err("no OS credential store".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_util::TempDir;

    #[test]
    fn seal_open_and_keys() {
        let t = TempDir::new("secret-crypt");
        let dir = t.0.join("secrets");
        // Sealed values exist but no key: an error, no new key.
        assert!(key(&dir, true).is_err());
        assert!(!dir.join(KEY_FILE).exists());
        let k = key(&dir, false).unwrap();
        assert!(dir.join(KEY_FILE).is_file(), "no OS store in tests: the folder keeps it");
        let s = seal(&k, "TOKEN", "p@ss=word").unwrap();
        assert!(is_sealed(&s));
        assert!(!s.contains("p@ss"));
        assert_ne!(s, seal(&k, "TOKEN", "p@ss=word").unwrap(), "a new nonce each time");
        assert_eq!(open(&k, "TOKEN", &s).unwrap(), "p@ss=word");
        assert!(open(&k, "OTHER", &s).is_err(), "bound to its name");
        assert!(open(&k, "TOKEN", "v2:AAAA").is_err());
        // Read back from the file (a new process).
        cache().lock().unwrap().clear();
        let k2 = key(&dir, true).unwrap();
        assert_eq!(open(&k2, "TOKEN", &s).unwrap(), "p@ss=word");
    }
}
