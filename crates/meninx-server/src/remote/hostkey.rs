//! A new SSH host's keys, shown before the first connection and trusted on the user's word
//! (`ssh.host_key`, `ssh.trust_host`; `docs/work-targets.md` "Adding a host"). The daemon's
//! own ssh never answers a host key question (`askpass`: `no`), so the target picker asks
//! first: `ssh -G` says where the host is and which `known_hosts` files count,
//! `ssh-keygen -F` whether one knows it, and an `ssh` that stops before logging in what key
//! it offers. Trusting asks again and writes only the keys whose fingerprints the user saw.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use base64::Engine as _;
use meninx_proto::ProtoError;
use meninx_proto::rpc::SshHostKey;
use sha2::{Digest as _, Sha256};

/// What `ssh -G` says about a host.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Where {
    /// `known_hosts`'s name for it: `HostKeyAlias`, else the host name; `[name]:port` unless 22.
    address: String,
    files: Vec<PathBuf>,
}

fn quiet(mut c: Command) -> Command {
    c.stdin(Stdio::null()).stderr(Stdio::piped()).stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

fn failed(host: &str, detail: impl Into<String>) -> ProtoError {
    ProtoError::new("ssh-failed").arg("host", host).arg("detail", detail.into())
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// `~/x` under the home folder.
fn expand(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), home()) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(p),
    }
}

/// `ssh -G`'s answer, parsed.
fn parse_g(text: &str) -> Option<Where> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix(' '))).map(str::trim);
    let hostname = get("hostname")?;
    let port = get("port").unwrap_or("22");
    let name = get("hostkeyalias").filter(|a| !a.is_empty() && *a != "none").unwrap_or(hostname);
    let address = if port == "22" { name.to_owned() } else { format!("[{name}]:{port}") };
    let mut files: Vec<PathBuf> = Vec::new();
    for k in ["userknownhostsfile", "globalknownhostsfile"] {
        files.extend(get(k).unwrap_or_default().split_whitespace().filter(|f| *f != "none").map(expand));
    }
    Some(Where { address, files })
}

fn resolve(host: &str) -> Result<Where, ProtoError> {
    let mut c = Command::new("ssh");
    if let Some(f) = std::env::var_os("MENINX_SSH_CONFIG").filter(|v| !v.is_empty()) {
        c.arg("-F").arg(f);
    }
    c.args(["-G", "--", host]);
    let out = quiet(c).output().map_err(|e| failed(host, format!("ssh: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout);
    parse_g(&text).filter(|_| out.status.success()).ok_or_else(|| failed(host, String::from_utf8_lossy(&out.stderr).trim().to_owned()))
}

/// `SHA256:…` of a key's base64 blob, as `ssh-keygen -l` writes it.
fn fingerprint(blob_b64: &str) -> Option<String> {
    let blob = base64::engine::general_purpose::STANDARD.decode(blob_b64).ok()?;
    let sum = Sha256::digest(&blob);
    Some(format!("SHA256:{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(sum)))
}

/// A `known_hosts` file's key lines: `(type, base64)`.
fn parse_scan(text: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (_, t, k) = (it.next()?, it.next()?, it.next()?);
            Some((t.to_owned(), k.to_owned()))
        })
        .collect();
    v.dedup();
    v
}

/// The keys ssh meets at `host`: one `ssh` that records them in a scratch `known_hosts`
/// (`accept-new`) and logs in with no method (`PreferredAuthentications=none`), so nothing is
/// authenticated. ssh's own config counts (`HostKeyAlias`, `ProxyJump`, algorithms), which
/// `ssh-keyscan` would not follow.
fn scan(host: &str) -> Result<Vec<(String, String)>, ProtoError> {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("meninx-hostkey-{}-{n}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let file = format!("UserKnownHostsFile={}", tmp.display().to_string().replace('\\', "/"));
    let mut c = Command::new("ssh");
    if let Some(f) = std::env::var_os("MENINX_SSH_CONFIG").filter(|v| !v.is_empty()) {
        c.arg("-F").arg(f);
    }
    c.args([
        "-o", "BatchMode=yes",
        "-o", "StrictHostKeyChecking=accept-new",
        "-o", &file,
        "-o", "GlobalKnownHostsFile=none",
        "-o", "UpdateHostKeys=no",
        "-o", "PreferredAuthentications=none",
        "-o", "ConnectTimeout=15",
        "-T", "--", host, "exit",
    ]);
    let out = quiet(c).output().map_err(|e| failed(host, format!("ssh: {e}")));
    let keys = parse_scan(&std::fs::read_to_string(&tmp).unwrap_or_default());
    let _ = std::fs::remove_file(&tmp);
    let out = out?;
    if keys.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("no host key");
        return Err(failed(host, last.to_owned()));
    }
    Ok(keys)
}

fn known(w: &Where) -> bool {
    w.files.iter().filter(|f| f.is_file()).any(|f| {
        let mut c = Command::new("ssh-keygen");
        c.arg("-F").arg(&w.address).arg("-f").arg(f);
        quiet(c).output().is_ok_and(|o| o.status.success() && !o.stdout.is_empty())
    })
}

/// `ssh.host_key`.
pub fn host_key(host: &str) -> Result<SshHostKey, ProtoError> {
    let w = resolve(host)?;
    if known(&w) {
        return Ok(SshHostKey { address: w.address, known: true, keys: Vec::new() });
    }
    let keys = scan(host)?.into_iter().filter_map(|(t, k)| Some((t, fingerprint(&k)?))).collect();
    Ok(SshHostKey { address: w.address, known: false, keys })
}

/// `ssh.trust_host`: the keys the host offers now whose fingerprints are in `fingerprints`
/// go to the first user `known_hosts` file.
pub fn trust(host: &str, fingerprints: &[String]) -> Result<String, ProtoError> {
    let w = resolve(host)?;
    let lines: Vec<String> = scan(host)?
        .into_iter()
        .filter(|(_, k)| fingerprint(k).is_some_and(|f| fingerprints.contains(&f)))
        .map(|(t, k)| format!("{} {t} {k}\n", w.address))
        .collect();
    if lines.is_empty() {
        return Err(ProtoError::new("ssh-host-key-changed").arg("host", host));
    }
    let file = w.files.first().cloned().ok_or_else(|| failed(host, "no known_hosts file"))?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed(host, format!("{}: {e}", dir.display())))?;
    }
    let before = std::fs::read(&file).unwrap_or_default();
    let mut text = String::new();
    if !before.is_empty() && !before.ends_with(b"\n") {
        text.push('\n');
    }
    text.extend(lines);
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| failed(host, format!("{}: {e}", file.display())))?;
    Ok(w.address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_from_ssh_g() {
        let g = "user me\nhostname 10.0.0.5\nport 2222\nuserknownhostsfile /k/known_hosts /k/known_hosts2\nglobalknownhostsfile none\n";
        let w = parse_g(g).unwrap();
        assert_eq!(w.address, "[10.0.0.5]:2222");
        assert_eq!(w.files, [PathBuf::from("/k/known_hosts"), PathBuf::from("/k/known_hosts2")]);
        let w = parse_g("hostname box.lan\nport 22\nhostkeyalias boxy\n").unwrap();
        assert_eq!(w.address, "boxy");
        assert!(parse_g("port 22\n").is_none());
    }

    #[test]
    fn scanned_keys_and_fingerprints() {
        let out = "# 10.0.0.5:22 SSH-2.0-OpenSSH_9.6\n10.0.0.5 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl\n\n";
        let keys = parse_scan(out);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].0, "ssh-ed25519");
        // The same as `ssh-keygen -lf` gives for the line.
        assert_eq!(fingerprint(&keys[0].1).unwrap(), "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU");
        assert!(fingerprint("not base64!").is_none());
    }

    /// Against a real host with a scratch `known_hosts`: `MENINX_TEST_SSH_HOST=<host>`,
    /// `MENINX_SSH_CONFIG=<a config whose UserKnownHostsFile is a scratch file>`.
    #[test]
    #[ignore = "needs an SSH host"]
    fn unknown_then_trusted() {
        let host = std::env::var("MENINX_TEST_SSH_HOST").expect("MENINX_TEST_SSH_HOST");
        let k = host_key(&host).unwrap();
        assert!(!k.known && !k.keys.is_empty(), "{k:?}");
        let fps: Vec<String> = k.keys.iter().map(|(_, f)| f.clone()).collect();
        assert_eq!(trust(&host, &["SHA256:nope".into()]).unwrap_err().id, "ssh-host-key-changed");
        trust(&host, &fps).unwrap();
        let again = host_key(&host).unwrap();
        assert!(again.known, "{again:?}");
    }
}
