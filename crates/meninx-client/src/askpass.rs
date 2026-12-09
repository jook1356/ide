//! Answering ssh's questions in the app (`docs/ssh-askpass.md`): the broker.
//!
//! [`start`] (the app, once) opens a loopback listener. Every `ssh` the app starts is prepared
//! with [`prepare`]: `SSH_ASKPASS` = the helper (`meninx-server`, which acts as the helper when
//! [`ENV_ADDR`] is set), `SSH_ASKPASS_REQUIRE=force`, and the broker's address and a token naming
//! this `ssh` ([`Spawn`]). The helper sends ssh's prompt here; the app gets an
//! [`AskEvent::Open`] (from [`take_events`]), shows it and answers with [`answer`]. Without a
//! broker (tests, no helper found) nothing changes: `ssh` keeps `BatchMode=yes`.
//!
//! Failing cleanly: a [`Spawn`] dropped (its `ssh` ended or was killed) cancels its open prompts;
//! a prompt unanswered for [`PROMPT_TIMEOUT`] is cancelled; after a cancel the same connection's
//! next prompts are cancelled without asking (ssh asks for a password up to three times), and
//! the connection's other `ssh` processes too (a background reconnect must not ask again and
//! again) until [`unmute`] (the user retries). A host-key question is answered `no` when
//! cancelled: ssh repeats it for any other answer.
//!
//! Secrets are not kept unless the user asks: then in memory until the app exits, and dropped
//! when ssh asks the same question again in the same process (it was wrong). Answers the user
//! saved on this PC (Local's common profile, `docs/profile-editing.md` "SSH passwords") are
//! given to the broker by the app ([`set_saved`]); a saved one that was wrong is reported
//! ([`AskEvent::SavedWrong`]) so the app forgets it there too. Questions are matched by their
//! key ([`prompt_key`]): every password question of a connection is one.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use meninx_proto::askpass::{MAX_REQUEST, Reply, unescape};
pub use meninx_proto::askpass::{ENV_ADDR, ENV_TOKEN};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, oneshot};

/// An unanswered prompt is cancelled after this.
pub const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);
/// The longest a connect may be held up by prompts (several in a row: host key, passphrase, ...).
pub const MAX_USER_WAIT: Duration = Duration::from_secs(900);

/// What ssh asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// A key passphrase, a password, a verification code: masked input. `remember`: the app may
    /// offer to keep it until it exits (passphrases and passwords).
    Secret { remember: bool },
    /// The host is unknown (or its key is not the remembered one): yes / no, with the
    /// fingerprint in the text.
    HostKey,
    /// Something to do elsewhere ("Confirm user presence for key ..."): nothing to answer.
    Notice,
}

/// What a prompt's `ssh` asks, for the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub id: u64,
    /// The connection (`ssh <host>`, as `Transport::describe`).
    pub who: String,
    /// ssh's text as it wrote it (several lines for a host key).
    pub text: String,
    pub kind: PromptKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskEvent {
    Open(Prompt),
    /// Answered, cancelled, timed out, or its `ssh` ended: no longer to be shown.
    Closed(u64),
    /// The saved answer to `(who, prompt key)` was wrong (ssh asked again): forget it.
    SavedWrong { who: String, key: String },
}

/// The prompt key of every password question: one saved password answers them all.
pub const PASSWORD_KEY: &str = "*password";

/// The key a question is remembered and saved under (as `meninx_core::secrets::ssh_prompt_key`):
/// [`PASSWORD_KEY`] for a password, else the text trimmed.
pub fn prompt_key(prompt: &str) -> String {
    let t = prompt.trim();
    if t.to_lowercase().ends_with("password:") {
        PASSWORD_KEY.to_owned()
    } else {
        t.to_owned()
    }
}

/// The user's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The text (`yes` / `no` for a host key); `remember`: keep it until the app exits.
    Text { text: String, remember: bool },
    Cancel,
}

/// ssh's prompt `text` with `SSH_ASKPASS_PROMPT` `hint` -> its kind.
pub fn classify(text: &str, hint: &str) -> PromptKind {
    let lower = text.to_lowercase();
    if hint == "none" {
        PromptKind::Notice
    } else if lower.contains("(yes/no") || lower.contains("'yes', 'no'") || lower.contains("fingerprint is") {
        PromptKind::HostKey
    } else {
        PromptKind::Secret {
            remember: lower.contains("passphrase") || lower.contains("password"),
        }
    }
}

/// The fingerprint in a host-key prompt (`SHA256:...`), if one.
pub fn fingerprint(text: &str) -> Option<&str> {
    text.split_whitespace()
        .find(|w| w.starts_with("SHA256:") || w.starts_with("MD5:"))
        .map(|w| w.trim_end_matches(['.', ',']))
}

struct SpawnState {
    who: String,
    /// The user cancelled one of its prompts: the rest are cancelled too.
    cancelled: bool,
    /// Remembered answers it was given (asked again = wrong: forget).
    used: HashSet<String>,
    open: usize,
    open_since: Option<Instant>,
    waited: Duration,
}

struct Pending {
    spawn: u64,
    reply: oneshot::Sender<Answer>,
}

#[derive(Default)]
struct State {
    next: u64,
    spawns: HashMap<u64, SpawnState>,
    pending: HashMap<u64, Pending>,
    /// `(who, prompt key)` -> the answer, kept on request until the app exits.
    remembered: HashMap<(String, String), String>,
    /// `(who, prompt key)` -> the answer the user saved on this PC ([`set_saved`]).
    saved: HashMap<(String, String), String>,
    /// Connections whose prompt was cancelled: their next `ssh` processes do not ask.
    muted: HashSet<String>,
}

struct Broker {
    helper: PathBuf,
    addr: SocketAddr,
    secret: String,
    state: Mutex<State>,
    events: mpsc::UnboundedSender<AskEvent>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<AskEvent>>>,
}

static BROKER: OnceLock<Arc<Broker>> = OnceLock::new();

fn broker() -> Option<&'static Arc<Broker>> {
    BROKER.get()
}

/// Start the broker with `helper` as `SSH_ASKPASS` (the app's `meninx-server`). Once per
/// process; later calls do nothing.
pub fn start(helper: PathBuf) -> io::Result<()> {
    if BROKER.get().is_some() {
        return Ok(());
    }
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let (tx, rx) = mpsc::unbounded_channel();
    let b = Arc::new(Broker {
        helper,
        addr,
        secret: new_secret(),
        state: Mutex::new(State::default()),
        events: tx,
        rx: Mutex::new(Some(rx)),
    });
    if BROKER.set(b.clone()).is_err() {
        return Ok(());
    }
    std::thread::Builder::new()
        .name("askpass".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => return tracing::warn!("askpass runtime: {e}"),
            };
            rt.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(std_listener) {
                    Ok(l) => l,
                    Err(e) => return tracing::warn!("askpass listener: {e}"),
                };
                loop {
                    match listener.accept().await {
                        Ok((sock, _)) => {
                            tokio::spawn(serve(b.clone(), sock));
                        }
                        Err(e) => {
                            tracing::debug!("askpass accept: {e}");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
            });
        })?;
    tracing::info!(%addr, "askpass broker");
    Ok(())
}

/// The broker runs: `ssh` may ask (no `BatchMode`).
pub fn enabled() -> bool {
    BROKER.get().is_some()
}

/// The prompts for the app (once; `None` after the first call or without a broker).
pub fn take_events() -> Option<mpsc::UnboundedReceiver<AskEvent>> {
    broker()?.rx.lock().unwrap().take()
}

/// Answer prompt `id` (unknown ids are ignored: it closed meanwhile).
pub fn answer(id: u64, a: Answer) {
    let Some(b) = broker() else { return };
    let p = b.state.lock().unwrap().pending.remove(&id);
    if let Some(p) = p {
        let _ = p.reply.send(a);
    }
}

/// The user tries connection `who` again: it may ask again after a cancel.
pub fn unmute(who: &str) {
    if let Some(b) = broker() {
        b.state.lock().unwrap().muted.remove(who);
    }
}

/// Forget every remembered answer.
pub fn forget() {
    if let Some(b) = broker() {
        b.state.lock().unwrap().remembered.clear();
    }
}

/// The answers saved on this PC (`(who, prompt key, value)`): replaces the earlier set.
pub fn set_saved(entries: Vec<(String, String, String)>) {
    if let Some(b) = broker() {
        b.state.lock().unwrap().saved = entries.into_iter().map(|(w, k, v)| ((w, k), v)).collect();
    }
}

/// Remember `value` as the answer to question `prompt` (a prompt or a key) of connection `who`
/// until the app exits: a password typed before connecting (the server dialog).
pub fn remember(who: &str, prompt: &str, value: &str) {
    if let Some(b) = broker() {
        b.state.lock().unwrap().remembered.insert((who.to_owned(), prompt_key(prompt)), value.to_owned());
    }
}

/// Answers remembered for connection `who`.
pub fn remembered(who: &str) -> usize {
    broker().map_or(0, |b| b.state.lock().unwrap().remembered.keys().filter(|(w, _)| w == who).count())
}

/// Let `cmd` (an `ssh` of connection `who`) ask through the app. `None` without a broker.
pub fn prepare(cmd: &mut tokio::process::Command, who: &str) -> Option<Spawn> {
    let b = broker()?;
    let id = {
        let mut st = b.state.lock().unwrap();
        st.next += 1;
        let id = st.next;
        st.spawns.insert(
            id,
            SpawnState {
                who: who.to_owned(),
                cancelled: false,
                used: HashSet::new(),
                open: 0,
                open_since: None,
                waited: Duration::ZERO,
            },
        );
        id
    };
    cmd.env("SSH_ASKPASS", &b.helper)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(ENV_ADDR, b.addr.to_string())
        .env(ENV_TOKEN, format!("{}-{id}", b.secret));
    // OpenSSH before 8.4 ignores SSH_ASKPASS_REQUIRE and asks only with a DISPLAY.
    #[cfg(not(windows))]
    if std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
        cmd.env("DISPLAY", ":0");
    }
    Some(Spawn { id })
}

/// One `ssh` process that may ask (from [`prepare`]); dropping it cancels its open prompts.
#[derive(Debug)]
pub struct Spawn {
    id: u64,
}

impl Spawn {
    /// How long its prompts have waited for the user so far (an open one included).
    pub fn user_wait(&self) -> Duration {
        let Some(b) = broker() else { return Duration::ZERO };
        let st = b.state.lock().unwrap();
        st.spawns.get(&self.id).map_or(Duration::ZERO, |s| {
            s.waited + s.open_since.map_or(Duration::ZERO, |t| t.elapsed())
        })
    }

    /// A prompt of it is open now.
    pub fn asking(&self) -> bool {
        broker().is_some_and(|b| b.state.lock().unwrap().spawns.get(&self.id).is_some_and(|s| s.open > 0))
    }
}

impl Drop for Spawn {
    fn drop(&mut self) {
        let Some(b) = broker() else { return };
        let mut st = b.state.lock().unwrap();
        st.spawns.remove(&self.id);
        let ids: Vec<u64> = st.pending.iter().filter(|(_, p)| p.spawn == self.id).map(|(k, _)| *k).collect();
        for id in ids {
            if let Some(p) = st.pending.remove(&id) {
                let _ = p.reply.send(Answer::Cancel);
            }
        }
    }
}

/// [`limit`] ran out of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedOut;

/// `fut` with time limit `limit`, not counting the time `spawn`'s prompts wait for the user
/// (at most [`MAX_USER_WAIT`]).
pub async fn limit<F: Future>(spawn: Option<&Spawn>, limit: Duration, fut: F) -> Result<F::Output, TimedOut> {
    let Some(spawn) = spawn else {
        return tokio::time::timeout(limit, fut).await.map_err(|_| TimedOut);
    };
    let start = Instant::now();
    tokio::pin!(fut);
    loop {
        let waited = spawn.user_wait().min(MAX_USER_WAIT);
        let deadline = start + limit + waited;
        let now = Instant::now();
        if now >= deadline && !(spawn.asking() && waited < MAX_USER_WAIT) {
            return Err(TimedOut);
        }
        // Check again at least every second while a prompt may open or close.
        let nap = deadline.saturating_duration_since(now).clamp(Duration::from_millis(50), Duration::from_secs(1));
        tokio::select! {
            out = &mut fut => return Ok(out),
            _ = tokio::time::sleep(nap) => {}
        }
    }
}

fn new_secret() -> String {
    use sha2::Digest as _;
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut h = sha2::Sha256::new();
    for _ in 0..4 {
        // `RandomState` is seeded from the OS's random source.
        let mut x = std::collections::hash_map::RandomState::new().build_hasher();
        x.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        h.update(x.finish().to_le_bytes());
    }
    h.update(std::process::id().to_le_bytes());
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

async fn read_request(sock: &mut tokio::net::TcpStream) -> io::Result<(String, String, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while buf.iter().filter(|&&c| c == b'\n').count() < 3 {
        let n = sock.read(&mut chunk).await?;
        if n == 0 || buf.len() + n > MAX_REQUEST {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "short or long request"));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let s = String::from_utf8_lossy(&buf);
    let mut it = s.split('\n');
    let token = it.next().unwrap_or_default().trim().to_owned();
    let hint = it.next().unwrap_or_default().trim().to_owned();
    let prompt = unescape(it.next().unwrap_or_default());
    Ok((token, hint, prompt))
}

/// What to do with a prompt before asking the user.
enum Decide {
    Reply(Reply),
    Ask(u64, String, oneshot::Receiver<Answer>),
}

async fn serve(b: Arc<Broker>, mut sock: tokio::net::TcpStream) {
    let Ok(Ok((token, hint, text))) = tokio::time::timeout(Duration::from_secs(10), read_request(&mut sock)).await
    else {
        return;
    };
    let kind = classify(&text, &hint);
    // Cancel means `no` for a host key (ssh asks again for anything but yes / no).
    let cancel = || if kind == PromptKind::HostKey { Reply::Ok("no".into()) } else { Reply::Cancel };
    let spawn = token
        .strip_prefix(b.secret.as_str())
        .and_then(|r| r.strip_prefix('-'))
        .and_then(|r| r.parse::<u64>().ok());
    let Some(spawn) = spawn else {
        tracing::warn!("askpass: request with a wrong token");
        return;
    };
    let decide = {
        let mut st = b.state.lock().unwrap();
        let st = &mut *st;
        match st.spawns.get_mut(&spawn) {
            None => Decide::Reply(cancel()),
            Some(s) if s.cancelled || st.muted.contains(&s.who) => Decide::Reply(cancel()),
            Some(s) => {
                let pk = prompt_key(&text);
                let key = (s.who.clone(), pk.clone());
                // Remembered in this run first, then saved on this PC (secrets only).
                let secret = matches!(kind, PromptKind::Secret { .. });
                let found = st
                    .remembered
                    .get(&key)
                    .map(|a| (a.clone(), None))
                    .or_else(|| {
                        // Saved under this name, else under another name of the same account
                        // (a `~/.ssh/config` alias and its `user@hostname`).
                        let saved = st.saved.get_key_value(&key).or_else(|| {
                            st.saved.iter().find(|((w, k), _)| {
                                *k == pk && meninx_proto::askpass::same_ssh_target(&s.who, w)
                            })
                        });
                        saved.filter(|_| secret).map(|(k, a)| (a.clone(), Some(k.clone())))
                    });
                match found {
                    Some((a, _)) if !s.used.contains(&pk) => {
                        s.used.insert(pk.clone());
                        Decide::Reply(Reply::Ok(a))
                    }
                    found => {
                        if let Some((_, saved)) = found {
                            // Asked again after the remembered / saved answer: it was wrong.
                            st.remembered.remove(&key);
                            if let Some(sk) = saved
                                && st.saved.remove(&sk).is_some()
                            {
                                let _ = b.events.send(AskEvent::SavedWrong { who: sk.0, key: sk.1 });
                            }
                        }
                        st.next += 1;
                        let id = st.next;
                        let (tx, rx) = oneshot::channel();
                        st.pending.insert(id, Pending { spawn, reply: tx });
                        s.open += 1;
                        s.open_since.get_or_insert_with(Instant::now);
                        Decide::Ask(id, s.who.clone(), rx)
                    }
                }
            }
        }
    };
    let reply = match decide {
        Decide::Reply(r) => r,
        Decide::Ask(id, who, rx) => {
            let _ = b.events.send(AskEvent::Open(Prompt { id, who: who.clone(), text: text.clone(), kind }));
            let mut probe = [0u8; 1];
            let answer = tokio::select! {
                a = rx => a.unwrap_or(Answer::Cancel),
                // The helper went away (ssh killed it: a notice that is over, or ssh ended).
                _ = sock.read(&mut probe) => Answer::Cancel,
                _ = tokio::time::sleep(PROMPT_TIMEOUT) => Answer::Cancel,
            };
            let mut st = b.state.lock().unwrap();
            let st = &mut *st;
            st.pending.remove(&id);
            if let Some(s) = st.spawns.get_mut(&spawn) {
                s.open = s.open.saturating_sub(1);
                if s.open == 0
                    && let Some(t) = s.open_since.take()
                {
                    s.waited += t.elapsed();
                }
            }
            let _ = b.events.send(AskEvent::Closed(id));
            match answer {
                Answer::Text { text: a, remember } => {
                    if remember && matches!(kind, PromptKind::Secret { remember: true }) {
                        let pk = prompt_key(&text);
                        st.remembered.insert((who, pk.clone()), a.clone());
                        if let Some(s) = st.spawns.get_mut(&spawn) {
                            s.used.insert(pk);
                        }
                    }
                    Reply::Ok(a)
                }
                Answer::Cancel => {
                    if kind != PromptKind::Notice {
                        if let Some(s) = st.spawns.get_mut(&spawn) {
                            s.cancelled = true;
                        }
                        st.muted.insert(who);
                    }
                    cancel()
                }
            }
        }
    };
    let _ = sock.write_all(reply.encode().as_bytes()).await;
    let _ = sock.flush().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead as _, Write as _};

    #[test]
    fn kinds() {
        let hk = "The authenticity of host '[127.0.0.1]:2222 ([127.0.0.1]:2222)' can't be established.\n\
                  ED25519 key fingerprint is SHA256:abcDEF+/12.\n\
                  This key is not known by any other names.\n\
                  Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(classify(hk, ""), PromptKind::HostKey);
        assert_eq!(fingerprint(hk), Some("SHA256:abcDEF+/12"));
        assert_eq!(classify("Please type 'yes', 'no' or the fingerprint: ", ""), PromptKind::HostKey);
        assert_eq!(
            classify("Enter passphrase for key 'C:\\t\\id': ", ""),
            PromptKind::Secret { remember: true }
        );
        assert_eq!(classify("me@host's password: ", ""), PromptKind::Secret { remember: true });
        assert_eq!(classify("Verification code: ", ""), PromptKind::Secret { remember: false });
        assert_eq!(classify("Confirm user presence for key ED25519-SK", "none"), PromptKind::Notice);
    }

    /// A helper's side of the wire (as `meninx_proto::askpass::helper_main` does it).
    fn ask(token: &str, prompt: &str) -> std::thread::JoinHandle<Reply> {
        let addr = broker().unwrap().addr;
        let req = meninx_proto::askpass::encode_request(token, "", prompt);
        std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            let mut line = String::new();
            std::io::BufReader::new(s).read_line(&mut line).unwrap();
            Reply::decode(&line)
        })
    }

    async fn next_open(rx: &mut mpsc::UnboundedReceiver<AskEvent>) -> Prompt {
        loop {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap() {
                AskEvent::Open(p) => return p,
                AskEvent::Closed(_) | AskEvent::SavedWrong { .. } => {}
            }
        }
    }

    async fn join(h: std::thread::JoinHandle<Reply>) -> Reply {
        tokio::task::spawn_blocking(move || h.join().unwrap()).await.unwrap()
    }

    /// One test (the broker is per process): answer, remember, a wrong remembered answer,
    /// cancel + mute, host key cancel = `no`, a dropped spawn, a wrong token, the time limit.
    #[tokio::test(flavor = "multi_thread")]
    async fn broker_flow() {
        start(PathBuf::from("meninx-server")).unwrap();
        let mut rx = take_events().unwrap();
        assert!(take_events().is_none());
        let secret = broker().unwrap().secret.clone();
        let mut cmd = tokio::process::Command::new("ssh");
        let sp = prepare(&mut cmd, "ssh a").unwrap();
        let token = format!("{secret}-{}", sp.id);
        let pass = "Enter passphrase for key 'k': ";

        // Answered, remembered.
        let h = ask(&token, pass);
        let p = next_open(&mut rx).await;
        assert_eq!((p.who.as_str(), p.text.as_str(), p.kind), ("ssh a", pass, PromptKind::Secret { remember: true }));
        assert!(sp.asking());
        answer(p.id, Answer::Text { text: "pw".into(), remember: true });
        assert_eq!(join(h).await, Reply::Ok("pw".into()));
        assert!(!sp.asking());
        assert_eq!(remembered("ssh a"), 1);
        // The same question in the same ssh: the remembered answer was wrong -> asked, forgotten.
        let h = ask(&token, pass);
        let p = next_open(&mut rx).await;
        assert_eq!(remembered("ssh a"), 0);
        answer(p.id, Answer::Text { text: "pw2".into(), remember: true });
        assert_eq!(join(h).await, Reply::Ok("pw2".into()));
        // Another ssh of the connection gets it without a prompt.
        let mut cmd2 = tokio::process::Command::new("ssh");
        let sp2 = prepare(&mut cmd2, "ssh a").unwrap();
        assert_eq!(join(ask(&format!("{secret}-{}", sp2.id), pass)).await, Reply::Ok("pw2".into()));
        forget();
        assert_eq!(remembered("ssh a"), 0);

        // Cancel: this ssh's next prompt and the connection's other ssh are cancelled unasked.
        let h = ask(&token, "a@b's password: ");
        let p = next_open(&mut rx).await;
        answer(p.id, Answer::Cancel);
        assert_eq!(join(h).await, Reply::Cancel);
        assert_eq!(join(ask(&token, "a@b's password: ")).await, Reply::Cancel);
        assert_eq!(join(ask(&format!("{secret}-{}", sp2.id), "x's password: ")).await, Reply::Cancel);
        // A host key while muted: `no`.
        let hk = "ED25519 key fingerprint is SHA256:x.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(join(ask(&format!("{secret}-{}", sp2.id), hk)).await, Reply::Ok("no".into()));
        unmute("ssh a");

        // Host key: cancelled -> `no`; answered -> the answer.
        let mut cmd3 = tokio::process::Command::new("ssh");
        let sp3 = prepare(&mut cmd3, "ssh c").unwrap();
        let t3 = format!("{secret}-{}", sp3.id);
        let h = ask(&t3, hk);
        let p = next_open(&mut rx).await;
        assert_eq!(p.kind, PromptKind::HostKey);
        answer(p.id, Answer::Text { text: "yes".into(), remember: true });
        assert_eq!(join(h).await, Reply::Ok("yes".into()));
        assert_eq!(remembered("ssh c"), 0, "host keys are not remembered");
        let h = ask(&t3, hk);
        let p = next_open(&mut rx).await;
        answer(p.id, Answer::Cancel);
        assert_eq!(join(h).await, Reply::Ok("no".into()));
        unmute("ssh c");

        // The ssh ends while asking: the prompt closes, the helper gets cancel.
        let mut cmd4 = tokio::process::Command::new("ssh");
        let sp4 = prepare(&mut cmd4, "ssh d").unwrap();
        let h = ask(&format!("{secret}-{}", sp4.id), pass);
        let p = next_open(&mut rx).await;
        drop(sp4);
        assert_eq!(join(h).await, Reply::Cancel);
        loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap() {
                AskEvent::Closed(id) if id == p.id => break,
                _ => {}
            }
        }
        // A wrong token is not answered (the connection just closes).
        let addr = broker().unwrap().addr;
        let line = tokio::task::spawn_blocking(move || {
            let mut s = std::net::TcpStream::connect(addr).unwrap();
            s.write_all(meninx_proto::askpass::encode_request("bad-1", "", "x").as_bytes()).unwrap();
            let mut line = String::new();
            let _ = std::io::BufReader::new(s).read_line(&mut line);
            line
        })
        .await
        .unwrap();
        assert_eq!(line, "");

        // The time limit does not count the time a prompt waits for the user.
        let mut cmd5 = tokio::process::Command::new("ssh");
        let sp5 = prepare(&mut cmd5, "ssh e").unwrap();
        let h = ask(&format!("{secret}-{}", sp5.id), pass);
        let p = next_open(&mut rx).await;
        let id = p.id;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            answer(id, Answer::Text { text: "x".into(), remember: false });
        });
        let r = limit(Some(&sp5), Duration::from_millis(500), tokio::time::sleep(Duration::from_millis(1800))).await;
        assert!(r.is_ok(), "waited for the user, then ran on");
        assert_eq!(join(h).await, Reply::Ok("x".into()));
        assert!(sp5.user_wait() >= Duration::from_millis(1400));
        let r = limit(Some(&sp5), Duration::from_millis(200), tokio::time::sleep(Duration::from_secs(5))).await;
        assert!(r.is_err(), "no prompt: the limit holds (plus the earlier wait)");
        assert!(limit(None, Duration::from_millis(100), tokio::time::sleep(Duration::from_secs(5))).await.is_err());
        // Saved on this PC: answered without asking; one that was wrong is reported once.
        set_saved(vec![("ssh f".into(), PASSWORD_KEY.into(), "saved".into())]);
        let mut cmd6 = tokio::process::Command::new("ssh");
        let sp6 = prepare(&mut cmd6, "ssh f").unwrap();
        let t6 = format!("{secret}-{}", sp6.id);
        assert_eq!(join(ask(&t6, "root@f's password: ")).await, Reply::Ok("saved".into()));
        let h = ask(&t6, "root@f's password: ");
        let mut wrong = false;
        let p = loop {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap() {
                AskEvent::SavedWrong { who, key } => {
                    assert_eq!((who.as_str(), key.as_str()), ("ssh f", PASSWORD_KEY));
                    wrong = true;
                }
                AskEvent::Open(p) => break p,
                AskEvent::Closed(_) => {}
            }
        };
        assert!(wrong);
        answer(p.id, Answer::Text { text: "right".into(), remember: false });
        assert_eq!(join(h).await, Reply::Ok("right".into()));
        // Typed before connecting (the server dialog): any password question of it.
        remember("ssh g", PASSWORD_KEY, "typed");
        let mut cmd7 = tokio::process::Command::new("ssh");
        let sp7 = prepare(&mut cmd7, "ssh g").unwrap();
        assert_eq!(join(ask(&format!("{secret}-{}", sp7.id), "me@g's password: ")).await, Reply::Ok("typed".into()));
        // The env of a prepared ssh.
        let envs: HashMap<String, String> = cmd5
            .as_std()
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned())))
            .collect();
        assert_eq!(envs["SSH_ASKPASS_REQUIRE"], "force");
        assert_eq!(envs["SSH_ASKPASS"], "meninx-server");
        assert_eq!(envs[ENV_TOKEN], format!("{secret}-{}", sp5.id));
        assert_eq!(envs[ENV_ADDR], addr.to_string());
    }
}
