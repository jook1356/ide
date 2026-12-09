//! The askpass wire format (`docs/ssh-askpass.md`): `ssh` runs `SSH_ASKPASS` (`meninx-server`
//! with [`ENV_ADDR`] set) with the prompt as `argv[1]`; that helper ([`helper_main`]) sends the
//! prompt to the app's broker (`meninx_client::askpass`, a loopback TCP listener) and prints the
//! answer for `ssh`. Std only: the helper is a few lines of blocking I/O.
//!
//! Request (helper -> app), one write: `<token>\n<hint>\n<prompt, escaped>\n`, where `hint` is
//! `SSH_ASKPASS_PROMPT` (`confirm`, `none` or empty) and the prompt escapes `\` as `\\` and line
//! breaks as `\n`. The helper keeps the socket open until the answer (the app sees it close when
//! `ssh` kills the helper). Reply (app -> helper): `ok <answer>\n` or `cancel\n`.

use std::io::{BufRead as _, BufReader, Write as _};

/// The broker's address (`127.0.0.1:<port>`); set only on `ssh` processes the app starts. Its
/// presence makes `meninx-server` act as the askpass helper.
pub const ENV_ADDR: &str = "MENINX_ASKPASS";
/// `<secret>-<spawn id>`: proves the request comes from an `ssh` the app started and says which.
pub const ENV_TOKEN: &str = "MENINX_ASKPASS_TOKEN";

/// The longest request the broker reads.
pub const MAX_REQUEST: usize = 64 * 1024;

/// The key an SSH password is saved and looked up under (`docs/profile-editing.md` "SSH
/// passwords"): for `ssh <host>` (`Transport::describe`) the account ssh reaches,
/// `ssh user@hostname` (`:port` unless 22) as `ssh -G` resolves it, so a `~/.ssh/config` alias
/// and its `user@hostname` are one entry. Anything else, or a host ssh cannot resolve, as given.
pub fn ssh_account(who: &str) -> String {
    let who = who.trim();
    match who.strip_prefix("ssh ").and_then(|h| ssh_resolve(h.trim())) {
        Some(account) => format!("ssh {account}"),
        None => who.to_owned(),
    }
}

/// `user@hostname` (`:port` unless 22) of `host` as `ssh -G` resolves it (config and
/// defaults), cached for a minute; `None` when ssh cannot say.
pub fn ssh_resolve(host: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    type Resolved = HashMap<String, (Instant, Option<String>)>;
    static CACHE: Mutex<Option<Resolved>> = Mutex::new(None);
    if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
        return None;
    }
    if let Some((at, v)) = CACHE.lock().unwrap().get_or_insert_with(HashMap::new).get(host)
        && at.elapsed() < Duration::from_secs(60)
    {
        return v.clone();
    }
    let mut cmd = std::process::Command::new("ssh");
    // The same config the daemon's ssh reads (`MENINX_SSH_CONFIG`: a scratch one in tests).
    if let Some(f) = std::env::var_os("MENINX_SSH_CONFIG").filter(|v| !v.is_empty()) {
        cmd.arg("-F").arg(f);
    }
    cmd.args(["-G", "--", host])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let v = cmd.output().ok().filter(|o| o.status.success()).and_then(|o| {
        let text = String::from_utf8_lossy(&o.stdout);
        let get = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix(' ')))
                .map(|v| v.trim().to_lowercase())
        };
        let (user, host, port) = (get("user")?, get("hostname")?, get("port")?);
        Some(if port == "22" { format!("{user}@{host}") } else { format!("{user}@{host}:{port}") })
    });
    CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(host.to_owned(), (Instant::now(), v.clone()));
    v
}

pub fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\r', "").replace('\n', "\\n")
}

pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// The request line block for `prompt`.
pub fn encode_request(token: &str, hint: &str, prompt: &str) -> String {
    format!("{}\n{}\n{}\n", token.trim(), hint.trim(), escape(prompt))
}

/// The broker's reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Ok(String),
    Cancel,
}

impl Reply {
    pub fn encode(&self) -> String {
        match self {
            // An answer never holds a line break (ssh reads one line).
            Reply::Ok(a) => format!("ok {}\n", a.replace(['\r', '\n'], "")),
            Reply::Cancel => "cancel\n".into(),
        }
    }

    pub fn decode(line: &str) -> Reply {
        let line = line.trim_end_matches(['\r', '\n']);
        match line.strip_prefix("ok ") {
            Some(a) => Reply::Ok(a.to_owned()),
            None if line == "ok" => Reply::Ok(String::new()),
            None => Reply::Cancel,
        }
    }
}

/// `meninx-server` run as `SSH_ASKPASS` (`prompt` = its `argv[1]`): asks the app, prints the
/// answer -> the exit code (0 = answered, 1 = cancelled or no app). A notice (`hint` `none`,
/// e.g. "touch your security key") ends with 0 when cancelled: `ssh` does not read it.
pub fn helper_main(prompt: &str) -> i32 {
    let (Ok(addr), Ok(token)) = (std::env::var(ENV_ADDR), std::env::var(ENV_TOKEN)) else {
        eprintln!("meninx askpass: {ENV_ADDR} / {ENV_TOKEN} not set");
        return 1;
    };
    let hint = std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    let reply = (|| -> std::io::Result<Reply> {
        let mut s = std::net::TcpStream::connect(addr.trim())?;
        s.write_all(encode_request(&token, &hint, prompt).as_bytes())?;
        s.flush()?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line)?;
        Ok(Reply::decode(&line))
    })();
    match reply {
        Ok(Reply::Ok(answer)) => {
            println!("{answer}");
            0
        }
        Ok(Reply::Cancel) if hint == "none" => 0,
        Ok(Reply::Cancel) => 1,
        Err(e) => {
            eprintln!("meninx askpass: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire() {
        let p = "The authenticity of host 'x' can't be established.\r\nED25519 key fingerprint is SHA256:a\\b.\nAre you sure (yes/no)? ";
        let req = encode_request("s-1", "", p);
        let lines: Vec<&str> = req.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "s-1");
        assert_eq!(lines[1], "");
        assert_eq!(unescape(lines[2]), p.replace('\r', ""));
        assert_eq!(Reply::decode(&Reply::Ok("a b\nc".into()).encode()), Reply::Ok("a bc".into()));
        assert_eq!(Reply::decode(&Reply::Ok(String::new()).encode()), Reply::Ok(String::new()));
        assert_eq!(Reply::decode(&Reply::Cancel.encode()), Reply::Cancel);
        assert_eq!(Reply::decode(""), Reply::Cancel);
    }

    /// Resolution through the system `ssh -G` (skipped without ssh). Only what needs no
    /// `~/.ssh/config`: `user@host` is its own key, the port shows unless 22.
    #[test]
    fn ssh_account_by_resolution() {
        assert_eq!(ssh_account("tailscale ssh box"), "tailscale ssh box");
        assert_eq!(ssh_account("ssh -oProxyCommand=x"), "ssh -oProxyCommand=x");
        if ssh_resolve("me@10.9.8.7").is_none() {
            return; // no ssh here
        }
        assert_eq!(ssh_account("ssh me@10.9.8.7"), "ssh me@10.9.8.7");
        assert_eq!(ssh_account(" ssh  me@10.9.8.7 "), "ssh me@10.9.8.7");
        assert_eq!(ssh_account("ssh ssh://me@10.9.8.7:2222"), "ssh me@10.9.8.7:2222");
    }
}
