//! 원격(SSH) against a real host (`docs/ssh-workspace.md`), opt-in:
//! `MENINX_SSH_TEST_HOST=<host> [MENINX_SSH_TEST_PASS_FILE=<file with the password>]
//! cargo test -p meninx-server --test ssh_remote -- --ignored`.
//! Works only under `/tmp/meninx-ssh-test-<pid>` on the host and removes it. With a password
//! file, the password is answered through the daemon's askpass broker and the real
//! `meninx-server` helper (the file is read here, never printed).

use std::sync::Arc;
use std::time::Duration;

use meninx_server::remote::{Remote, askpass::Broker};

/// The remote of `MENINX_SSH_TEST_HOST`. With `MENINX_SSH_TEST_PASS_FILE`, its password is kept
/// as the 공용 profile's SSH password of `ssh <host>` in a scratch data folder and answered by the
/// daemon's own source (`meninx_core::secrets::ssh_answer`); `MENINX_SECRETS_KEY_FILE` must be set
/// so the scratch secrets key stays out of the OS credential store.
fn remote() -> Option<(Remote, String, meninx_core::TempDir)> {
    let host = std::env::var("MENINX_SSH_TEST_HOST").ok().filter(|h| !h.is_empty())?;
    let data = meninx_core::TempDir::new("ssh-remote");
    let paths = meninx_core::Paths::new(&data.0);
    if let Some(f) = std::env::var_os("MENINX_SSH_TEST_PASS_FILE") {
        assert!(
            std::env::var_os("MENINX_SECRETS_KEY_FILE").is_some(),
            "set MENINX_SECRETS_KEY_FILE=1 (keeps the scratch key out of the OS credential store)"
        );
        let pass = std::fs::read_to_string(f).expect("password file");
        let file = meninx_core::secrets::ssh_file(&paths);
        meninx_core::secrets::ssh_set(&file, &format!("ssh {host}"), "me@host's password: ", pass.trim_end_matches(['\r', '\n']))
            .expect("kept");
    }
    let broker = Broker::start_with(
        env!("CARGO_BIN_EXE_meninx-server").into(),
        Arc::new(move |who: &str, prompt: &str| meninx_core::secrets::ssh_answer(&paths, who, prompt)),
    )
    .expect("broker");
    Some((Remote::new(Some(broker)), host, data))
}

#[test]
#[ignore = "needs MENINX_SSH_TEST_HOST"]
fn files_exec_and_reconnect_on_a_real_host() {
    let Some((r, host, _data)) = remote() else {
        eprintln!("MENINX_SSH_TEST_HOST not set: skipped");
        return;
    };
    let root = format!("/tmp/meninx-ssh-test-{}", std::process::id());
    let t = Duration::from_secs(60);
    let x = r.exec(&host, "/tmp", &format!("rm -rf '{root}' && mkdir -p '{root}/sub' && printf 'one\\ntwo\\n' > '{root}/a.txt'"), t).unwrap();
    assert_eq!(x.code, Some(0), "{x:?}");

    let names: Vec<String> = r.list(&host, &root, "").unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["sub", "a.txt"]);
    let f = r.read(&host, &root, "a.txt", 0).unwrap();
    assert_eq!(f.text, "one\ntwo\n");
    let v2 = r.write(&host, &root, "a.txt", "one\nTWO\n", Some(&f.version), None).unwrap();
    assert_eq!(r.write(&host, &root, "a.txt", "x", Some("s0-0"), None).unwrap_err().id, "fs-conflict");
    assert_eq!(r.read(&host, &root, "a.txt", 0).unwrap().version, v2);
    r.create_dir(&host, &root, "made/deep").unwrap();
    r.rename(&host, &root, "a.txt", "made/b.txt").unwrap();
    let b = r.browse(&host, Some(&root)).unwrap();
    assert_eq!(b.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["made", "sub"]);
    assert!(r.browse(&host, None).unwrap().path.starts_with('/'), "login folder");

    // A command in the remote folder: its output, exit code and the time limit.
    let x = r.exec(&host, &root, "cat made/b.txt; echo err >&2; exit 3", t).unwrap();
    assert_eq!((x.code, x.stdout.as_str(), x.stderr.trim()), (Some(3), "one\nTWO\n", "err"));
    let x = r.exec(&host, &root, "sleep 30", Duration::from_secs(2)).unwrap();
    assert!(x.timed_out);

    // The connection is made again after it was closed.
    r.forget(&host);
    assert_eq!(r.read(&host, &root, "made/b.txt", 0).unwrap().text, "one\nTWO\n");

    r.delete(&host, &root, "made", true).unwrap();
    let x = r.exec(&host, "/tmp", &format!("rm -rf '{root}'"), t).unwrap();
    assert_eq!(x.code, Some(0));
}

#[test]
#[ignore = "needs MENINX_SSH_TEST_HOST"]
fn a_wrong_password_is_a_clear_error() {
    let Ok(host) = std::env::var("MENINX_SSH_TEST_HOST") else { return };
    if std::env::var_os("MENINX_SSH_TEST_PASS_FILE").is_none() {
        return; // a key login would not ask
    }
    let broker = Broker::start_with(
        env!("CARGO_BIN_EXE_meninx-server").into(),
        Arc::new(|_: &str, _: &str| Some("definitely-not-the-password".into())),
    )
    .unwrap();
    let r = Remote::new(Some(broker));
    let e = r.list(&host, "/tmp", "").unwrap_err();
    assert_eq!(e.id, "ssh-auth", "{e:?}");
    // No saved answer at all: the same error.
    let none = Remote::new(Broker::start_with(env!("CARGO_BIN_EXE_meninx-server").into(), Arc::new(|_: &str, _: &str| None)));
    assert_eq!(none.list(&host, "/tmp", "").unwrap_err().id, "ssh-auth");
}
