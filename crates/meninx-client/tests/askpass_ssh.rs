//! Real `ssh` through the askpass broker (`docs/ssh-askpass.md`). Opt-in (ignored): needs an
//! sshd, a key with a passphrase and an ssh config for it:
//! `MENINX_ASKPASS_SSH=<host> MENINX_ASKPASS_SSH_CONFIG=<config> MENINX_ASKPASS_SSH_PASS=<passphrase>
//! MENINX_ASKPASS_HELPER=<meninx-server> cargo test -p meninx-client --test askpass_ssh -- --ignored`.
//! The config's `UserKnownHostsFile` should be a scratch file: the test empties it (an unknown
//! host key is asked first).

use std::time::Duration;

use meninx_client::askpass::{self, Answer, AskEvent, PromptKind};
use meninx_client::remote_install::Failure;
use meninx_client::transport::{RemoteExec as _, Ssh};
use tokio::sync::mpsc::UnboundedReceiver;

async fn next_open(rx: &mut UnboundedReceiver<AskEvent>) -> askpass::Prompt {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("a prompt").unwrap() {
            AskEvent::Open(p) => return p,
            AskEvent::Closed(_) | AskEvent::SavedWrong { .. } => {}
        }
    }
}

/// Nothing was asked since the last look (closed prompts are fine).
fn no_open(rx: &mut UnboundedReceiver<AskEvent>, why: &str) {
    while let Ok(e) = rx.try_recv() {
        assert!(!matches!(e, AskEvent::Open(_)), "{why}: asked {e:?}");
    }
}

async fn run(ssh: &Ssh, remote: &str) -> Result<String, Failure> {
    let (program, args) = ssh.argv(remote);
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let spawn = ssh.prepare(&mut cmd);
    assert!(spawn.is_some());
    let child = cmd.spawn().unwrap();
    let out = askpass::limit(spawn.as_ref(), Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| Failure::Timeout)?
        .unwrap();
    match out.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned()),
        c => Err(Failure::Remote(c.unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim().to_owned())),
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn real_ssh_prompts() {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} not set"));
    let (host, config, pass, helper) = (
        var("MENINX_ASKPASS_SSH"),
        var("MENINX_ASKPASS_SSH_CONFIG"),
        var("MENINX_ASKPASS_SSH_PASS"),
        var("MENINX_ASKPASS_HELPER"),
    );
    // The config's known hosts file: emptied, so the host key is asked.
    let cfg = std::fs::read_to_string(&config).unwrap();
    if let Some(kh) = cfg.lines().find_map(|l| l.trim().strip_prefix("UserKnownHostsFile ")) {
        let _ = std::fs::remove_file(kh.trim());
    }
    askpass::start(helper.into()).unwrap();
    let mut rx = askpass::take_events().unwrap();
    let mut ssh = Ssh::new(host);
    ssh.extra_args = vec!["-F".into(), config];
    let who = "ssh ".to_owned() + &ssh.host;

    // 1. Host key: no -> ssh fails ("Host key verification failed"), no other prompt.
    let t = tokio::spawn({
        let ssh = ssh.clone();
        async move { run(&ssh, "echo REMOTE-OK").await }
    });
    let p = next_open(&mut rx).await;
    assert_eq!(p.kind, PromptKind::HostKey, "{p:?}");
    assert!(askpass::fingerprint(&p.text).is_some(), "{}", p.text);
    askpass::answer(p.id, Answer::Text { text: "no".into(), remember: false });
    let r = t.await.unwrap();
    assert!(matches!(&r, Err(Failure::Remote(255, m)) if m.contains("verification failed")), "{r:?}");

    // 2. Host key yes, then the passphrase: cancel -> ssh fails, asked once only.
    let t = tokio::spawn({
        let ssh = ssh.clone();
        async move { run(&ssh, "echo REMOTE-OK").await }
    });
    let p = next_open(&mut rx).await;
    assert_eq!(p.kind, PromptKind::HostKey);
    askpass::answer(p.id, Answer::Text { text: "yes".into(), remember: false });
    let p = next_open(&mut rx).await;
    assert_eq!(p.kind, PromptKind::Secret { remember: true }, "{p:?}");
    assert!(p.text.contains("passphrase"), "{}", p.text);
    let started = std::time::Instant::now();
    askpass::answer(p.id, Answer::Cancel);
    let r = t.await.unwrap();
    assert!(matches!(&r, Err(Failure::Remote(255, _))), "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(15), "cancel ends ssh quickly");
    while let Ok(e) = rx.try_recv() {
        assert!(!matches!(e, AskEvent::Open(_)), "asked again after cancel: {e:?}");
    }

    // 3. Muted until retried: the next ssh fails without asking.
    let r = run(&ssh, "echo REMOTE-OK").await;
    assert!(r.is_err(), "{r:?}");
    no_open(&mut rx, "muted");
    askpass::unmute(&who);

    // 4. A wrong passphrase, then the right one (remembered): connected; the next ssh is not asked.
    let t = tokio::spawn({
        let ssh = ssh.clone();
        async move { run(&ssh, "echo REMOTE-OK").await }
    });
    let p = next_open(&mut rx).await;
    assert!(p.text.contains("passphrase"), "host key known now: {}", p.text);
    askpass::answer(p.id, Answer::Text { text: "wrong".into(), remember: false });
    let p = next_open(&mut rx).await;
    assert!(p.text.contains("passphrase"), "{}", p.text);
    askpass::answer(p.id, Answer::Text { text: pass.clone(), remember: true });
    assert_eq!(t.await.unwrap().unwrap(), "REMOTE-OK");
    assert_eq!(askpass::remembered(&who), 1);
    assert_eq!(run(&ssh, "echo AGAIN").await.unwrap(), "AGAIN");
    no_open(&mut rx, "remembered");

    // 5. Forgotten: asked again; the ssh is killed while asking -> the prompt closes.
    askpass::forget();
    let t = tokio::spawn({
        let ssh = ssh.clone();
        async move { tokio::time::timeout(Duration::from_secs(4), run(&ssh, "echo X")).await }
    });
    let p = next_open(&mut rx).await;
    assert!(t.await.unwrap().is_err(), "dropped while asking");
    loop {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap() {
            AskEvent::Closed(id) if id == p.id => break,
            _ => {}
        }
    }
}
