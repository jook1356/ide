//! The daemon's own `SSH_ASKPASS` broker for the `ssh` processes of 원격(SSH) sessions
//! (`docs/ssh-workspace.md`). Same wire format and helper as the app's broker
//! (`docs/ssh-askpass.md`, [`meninx_proto::askpass`]): `ssh` runs `meninx-server` with
//! `MENINX_ASKPASS` set, the helper asks this listener, and the answer comes from the saved
//! SSH passwords of the 공용 profile ([`ssh_answer`]); nobody is asked in a dialog. A host key question is
//! answered `no` (the user confirms a new host in an SSH terminal), and a question without a
//! saved answer is cancelled: [`Outcome`] tells the caller which, for a clear error.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use meninx_proto::askpass::{ENV_ADDR, ENV_TOKEN, MAX_REQUEST, Reply, unescape};

/// The saved answer to ssh's `prompt` for connection `who` (`ssh <host>`, as
/// `Transport::describe` names it): the SSH passwords kept in the 공용 profile
/// (`meninx_core::secrets`; every `…password:` prompt shares one saved value).
///
/// Looked up by the account ssh reaches ([`meninx_proto::askpass::ssh_account`]), the key it was
/// saved under.
/// Kept answers ([`ssh_keep`]) come first, then the saved ones.
pub fn ssh_answer(paths: &meninx_core::Paths, who: &str, prompt: &str) -> Option<String> {
    let account = meninx_proto::askpass::ssh_account(who);
    let key = meninx_core::secrets::ssh_prompt_key(prompt);
    if let Some(v) = kept().lock().unwrap().get(&(account.clone(), key)) {
        return Some(v.clone());
    }
    meninx_core::secrets::ssh_answer(paths, &account, prompt)
}

type Kept = HashMap<(String, String), String>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT: std::sync::OnceLock<Mutex<Kept>> = std::sync::OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// Keep `value` for `who`'s question `prompt` in memory until the daemon exits (`ssh_secret.keep`:
/// a password typed in the 새 세션 dialog without 저장).
pub fn ssh_keep(who: &str, prompt: &str, value: &str) {
    let key = (meninx_proto::askpass::ssh_account(who), meninx_core::secrets::ssh_prompt_key(prompt));
    kept().lock().unwrap().insert(key, value.to_owned());
}

/// Forget a kept answer ssh refused (a saved one stays: the user removes it in 설정 → 서버).
fn forget_kept(who: &str, prompt: &str) {
    let key = (meninx_proto::askpass::ssh_account(who), meninx_core::secrets::ssh_prompt_key(prompt));
    kept().lock().unwrap().remove(&key);
}

/// What happened to the questions of one `ssh` process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outcome {
    /// Nothing was asked (or every question was answered).
    #[default]
    None,
    /// ssh asked to trust an unknown host key: refused.
    HostKey,
    /// ssh asked for a password / passphrase that is not saved.
    NoSecret,
    /// The saved answer was refused (ssh asked the same question again).
    WrongSecret,
}

#[derive(Default)]
struct Spawn {
    host: String,
    outcome: Outcome,
    answered: Vec<String>,
}

struct Inner {
    secret: String,
    addr: String,
    seq: u64,
    spawns: HashMap<u64, Spawn>,
}

/// Where the answers come from: `(who, prompt)` -> the saved answer.
pub type Answers = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

/// The broker (started on first use; lives as long as the daemon).
#[derive(Clone)]
pub struct Broker {
    inner: Arc<Mutex<Inner>>,
    helper: PathBuf,
    answers: Answers,
}

/// The environment of one `ssh` process (drop it when the process ended).
pub struct Ticket {
    broker: Broker,
    id: u64,
    pub env: Vec<(String, String)>,
}

impl Ticket {
    /// What the questions of this process came to.
    pub fn outcome(&self) -> Outcome {
        self.broker
            .inner
            .lock()
            .unwrap()
            .spawns
            .get(&self.id)
            .map(|s| s.outcome)
            .unwrap_or_default()
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.broker.inner.lock().unwrap().spawns.remove(&self.id);
    }
}

fn host_key_question(prompt: &str) -> bool {
    let p = prompt.to_ascii_lowercase();
    p.contains("fingerprint") || p.contains("(yes/no") || p.contains("authenticity of host")
}

impl Broker {
    /// Start listening on loopback. `None`: no helper binary (this is not `meninx-server`) or
    /// no socket; ssh then runs with `BatchMode=yes`.
    pub fn start(paths: meninx_core::Paths) -> Option<Broker> {
        let helper = std::env::current_exe().ok()?;
        let stem = helper.file_stem()?.to_string_lossy().to_lowercase();
        if stem != "meninx-server" {
            return None;
        }
        Self::start_with(helper, Arc::new(move |who: &str, prompt: &str| ssh_answer(&paths, who, prompt)))
    }

    /// [`Broker::start`] with another helper binary (`meninx-server`) and answer source (tests).
    pub fn start_with(helper: PathBuf, answers: Answers) -> Option<Broker> {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let addr = listener.local_addr().ok()?.to_string();
        let secret = random_secret();
        let broker = Broker {
            inner: Arc::new(Mutex::new(Inner {
                secret,
                addr,
                seq: 0,
                spawns: HashMap::new(),
            })),
            helper,
            answers,
        };
        let b = broker.clone();
        std::thread::Builder::new()
            .name("ssh-askpass".into())
            .spawn(move || {
                for conn in listener.incoming().flatten() {
                    let b = b.clone();
                    std::thread::spawn(move || b.serve(conn));
                }
            })
            .ok()?;
        Some(broker)
    }

    /// A ticket for one `ssh` to `host`: its environment variables.
    pub fn ticket(&self, host: &str) -> Ticket {
        let mut i = self.inner.lock().unwrap();
        i.seq += 1;
        let id = i.seq;
        i.spawns.insert(
            id,
            Spawn {
                host: host.to_owned(),
                ..Default::default()
            },
        );
        let mut env = vec![
            ("SSH_ASKPASS".to_owned(), self.helper.display().to_string()),
            ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
            (ENV_ADDR.to_owned(), i.addr.clone()),
            (ENV_TOKEN.to_owned(), format!("{}-{id}", i.secret)),
        ];
        if !cfg!(windows) && std::env::var_os("DISPLAY").is_none() {
            // OpenSSH before 8.4 uses SSH_ASKPASS only with DISPLAY set.
            env.push(("DISPLAY".to_owned(), ":0".to_owned()));
        }
        drop(i);
        Ticket {
            broker: self.clone(),
            id,
            env,
        }
    }

    fn serve(&self, conn: TcpStream) {
        let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(10)));
        let Ok(mut out) = conn.try_clone() else { return };
        let mut r = BufReader::new(conn.take(MAX_REQUEST as u64));
        let line = |r: &mut BufReader<_>| {
            let mut l = String::new();
            r.read_line(&mut l).ok().map(|_| l.trim_end_matches(['\r', '\n']).to_owned())
        };
        let (Some(token), Some(hint), Some(prompt)) = (line(&mut r), line(&mut r), line(&mut r)) else {
            return;
        };
        let prompt = unescape(&prompt);
        let reply = self.answer(&token, &hint, &prompt);
        if let Some(reply) = reply {
            let _ = out.write_all(reply.encode().as_bytes());
        }
    }

    /// The reply to one question; `None` for a wrong token (not answered).
    fn answer(&self, token: &str, hint: &str, prompt: &str) -> Option<Reply> {
        let (secret, id) = token.rsplit_once('-')?;
        let id: u64 = id.parse().ok()?;
        let host = {
            let i = self.inner.lock().unwrap();
            if i.secret != secret {
                return None;
            }
            i.spawns.get(&id)?.host.clone()
        };
        let set = |o: Outcome| {
            if let Some(s) = self.inner.lock().unwrap().spawns.get_mut(&id) {
                s.outcome = o;
            }
        };
        if hint == "none" {
            // "Touch your security key": a notice, nothing to answer.
            return Some(Reply::Cancel);
        }
        if host_key_question(prompt) {
            set(Outcome::HostKey);
            return Some(Reply::Ok("no".into()));
        }
        // ssh asks again after a refused answer: the saved one is wrong, do not loop.
        let again = {
            let mut i = self.inner.lock().unwrap();
            let s = i.spawns.get_mut(&id)?;
            let again = s.answered.iter().any(|p| p == prompt);
            s.answered.push(prompt.to_owned());
            again
        };
        if again {
            forget_kept(&format!("ssh {host}"), prompt);
            set(Outcome::WrongSecret);
            return Some(Reply::Cancel);
        }
        match (self.answers)(&format!("ssh {host}"), prompt) {
            Some(a) => Some(Reply::Ok(a)),
            None => {
                set(Outcome::NoSecret);
                Some(Reply::Cancel)
            }
        }
    }
}

fn random_secret() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..4u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn broker() -> Broker {
        Broker {
            inner: Arc::new(Mutex::new(Inner {
                secret: "s".into(),
                addr: "127.0.0.1:1".into(),
                seq: 0,
                spawns: HashMap::new(),
            })),
            helper: PathBuf::from("meninx-server"),
            answers: Arc::new(|_: &str, _: &str| None),
        }
    }

    #[test]
    fn answers_and_outcomes() {
        let b = broker();
        let k = b.ticket("box");
        let token = k.env.iter().find(|(n, _)| n == ENV_TOKEN).unwrap().1.clone();
        // Wrong token: not answered.
        assert_eq!(b.answer("x-1", "", "pw:"), None);
        // Host key: refused, remembered as such.
        assert_eq!(
            b.answer(&token, "", "ED25519 key fingerprint is SHA256:x.\nAre you sure (yes/no/[fingerprint])?"),
            Some(Reply::Ok("no".into()))
        );
        assert_eq!(k.outcome(), Outcome::HostKey);
        // No saved password: cancelled.
        let k2 = b.ticket("box");
        let token2 = k2.env.iter().find(|(n, _)| n == ENV_TOKEN).unwrap().1.clone();
        assert_eq!(b.answer(&token2, "", "me@box's password: "), Some(Reply::Cancel));
        assert_eq!(k2.outcome(), Outcome::NoSecret);
        // A dropped ticket is no longer answered.
        drop(k2);
        assert_eq!(b.answer(&token2, "", "me@box's password: "), None);
    }
}
