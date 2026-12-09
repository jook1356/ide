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

/// The remote of `MENINX_SSH_TEST_HOST` whose passwords come from an existing Meninx data folder
/// (`MENINX_SSH_TEST_DATA_DIR`, e.g. the user's own: its saved SSH passwords, read only, never
/// printed), else [`remote`].
fn remote_with_saved() -> Option<(Remote, String)> {
    let host = std::env::var("MENINX_SSH_TEST_HOST").ok().filter(|h| !h.is_empty())?;
    if let Some(dir) = std::env::var_os("MENINX_SSH_TEST_DATA_DIR").filter(|d| !d.is_empty()) {
        let paths = meninx_core::Paths::new(std::path::Path::new(&dir));
        let broker = Broker::start_with(
            env!("CARGO_BIN_EXE_meninx-server").into(),
            Arc::new(move |who: &str, prompt: &str| meninx_server::remote::askpass::ssh_answer(&paths, who, prompt)),
        )
        .expect("broker");
        return Some((Remote::new(Some(broker)), host));
    }
    let (r, host, data) = remote()?;
    std::mem::forget(data);
    Some((r, host))
}

/// Removes the scratch container however the test ends.
struct Scratch<'a> {
    r: &'a Remote,
    host: String,
    name: String,
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        let _ = self.r.exec(&self.host, "/", &format!("docker rm -f {} >/dev/null 2>&1", self.name), Duration::from_secs(60));
    }
}

/// Files through a prefix on a real host (`docs/via.md`): every operation in a scratch alpine
/// container of its own (`docker run --rm -d … sleep 600`, removed at the end), then the
/// detection helper. Opt-in like the rest; needs docker on the host for the login account.
/// With `MENINX_VIA_TEST_READ=<host path>` it also maps that path to its container and lists /
/// reads in it through the suggested prefix: **read only**.
#[test]
#[ignore = "needs MENINX_SSH_TEST_HOST with docker"]
fn via_on_a_real_host() {
    use meninx_server::via::{Prefix, Runner, Via};
    let Some((r, host)) = remote_with_saved() else {
        eprintln!("MENINX_SSH_TEST_HOST not set: skipped");
        return;
    };
    let t = Duration::from_secs(300);
    let name = format!("meninx-via-test-{}", std::process::id());
    let x = r.exec(&host, "/", &format!("docker run --rm -d --name {name} alpine sleep 600"), t).unwrap();
    assert_eq!(x.code, Some(0), "{x:?}");
    let _scratch = Scratch { r: &r, host: host.clone(), name: name.clone() };

    let v = Via { runner: Runner::Ssh { remote: &r, host: &host }, prefix: Prefix::parse(&format!("docker exec -i {name}")).unwrap() };
    let root = "/tmp/meninx-via";
    let content = b"it's \"q\" $HOME `id`\n\0\r\n".to_vec();
    let f = format!("{root}/a b/c's.txt");
    let rev = v.write(&f, content.clone(), Some("")).unwrap();
    assert_eq!(v.write(&f, b"x".to_vec(), Some("")).unwrap_err().id, "fs-conflict");
    let got = v.read(&f, 1 << 20).unwrap();
    assert_eq!((got.bytes.as_slice(), got.rev.as_str()), (content.as_slice(), rev.as_str()));
    let rev2 = v.write(&f, b"two\n".to_vec(), Some(&rev)).unwrap();
    assert_eq!(v.write(&f, b"three\n".to_vec(), Some(&rev)).unwrap_err().id, "fs-conflict");
    assert_eq!(v.read(&f, 100).unwrap().bytes, b"two\n");
    let names: Vec<String> = v.list(&format!("{root}/a b")).unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["c's.txt"]);
    assert_eq!(v.stat(&f).unwrap().size, 4);
    v.mkdir(&format!("{root}/m/n")).unwrap();
    v.rename(&f, &format!("{root}/m/n/moved")).unwrap();
    assert_eq!(v.delete(&format!("{root}/m"), false).unwrap_err().id, "fs-dir-not-empty");
    v.delete(&format!("{root}/m"), true).unwrap();
    assert_eq!(v.read(&format!("{root}/m/n/moved"), 10).unwrap_err().id, "fs-not-found");
    let _ = rev2;
    // As another user of the container: its permissions, not ours.
    let nobody = Via { runner: Runner::Ssh { remote: &r, host: &host }, prefix: Prefix::parse(&format!("docker exec -i -u nobody {name}")).unwrap() };
    assert_eq!(nobody.write("/root/x", b"x".to_vec(), None).unwrap_err().id, "fs-permission");
    let x = v.exec(Some(root), "pwd; id -u; echo e >&2; exit 4", Duration::from_secs(60), 4096).unwrap();
    assert_eq!((x.code, x.stdout.as_str(), x.stderr.trim()), (Some(4), "/tmp/meninx-via\n0\n", "e"));
    // No shell found behind the prefix; a missing container.
    let none = Via { runner: Runner::Ssh { remote: &r, host: &host }, prefix: Prefix::parse(&format!("docker exec -i {name} env PATH=/nonexistent")).unwrap() };
    assert_eq!(none.list("/").unwrap_err().id, "via-no-shell");
    let gone = Via { runner: Runner::Ssh { remote: &r, host: &host }, prefix: Prefix::parse("docker exec -i meninx-no-such-container").unwrap() };
    let e = gone.list("/").unwrap_err();
    assert_eq!(e.id, "via-failed", "{e:?}");

    // The explorer's root (`docs/via.md` "Explorer"): root-relative paths over the same runner.
    let fs = meninx_server::via::fs::ViaFs {
        via: Via { runner: Runner::Ssh { remote: &r, host: &host }, prefix: Prefix::parse(&format!("docker exec -i {name}")).unwrap() },
        root: root.to_owned(),
    };
    let rev = fs.create_file("root/new.txt", "one\n").unwrap();
    assert_eq!(fs.write("root/new.txt", "two\n", Some("h0"), None).unwrap_err().id, "fs-conflict");
    fs.write("root/new.txt", "two\n", Some(&rev), None).unwrap();
    fs.create_dir("root/dir").unwrap();
    fs.rename("root/new.txt", "root/dir/moved.txt").unwrap();
    let names: Vec<String> = fs.list("root/dir").unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["moved.txt"]);
    assert_eq!(fs.read("root/dir/moved.txt", 100).unwrap().text, "two\n");
    assert_eq!(fs.list("../etc").unwrap_err().id, "path-denied");
    fs.delete("root", true).unwrap();
    assert_eq!(fs.stat("root").unwrap_err().id, "fs-not-found");

    // Detection: the scratch container is running (no mounts).
    let x = r.exec(&host, "/", &meninx_server::via::detect::script(None), Duration::from_secs(60)).unwrap();
    let d = meninx_server::via::detect::parse(&x.stdout);
    assert!(d.containers.iter().any(|c| c.name == name), "{d:?}");

    // A real service's folder, read only.
    if let Ok(p) = std::env::var("MENINX_VIA_TEST_READ") {
        let home = r.exec(&host, "/", "printf %s \"$HOME\"", Duration::from_secs(30)).unwrap().stdout;
        let p = p.replace('~', &home);
        let x = r.exec(&host, "/", &meninx_server::via::detect::script(Some(&p)), Duration::from_secs(60)).unwrap();
        let d = meninx_server::via::detect::parse(&x.stdout);
        let m = d.matches.first().unwrap_or_else(|| panic!("{p} not mounted: {d:?}"));
        eprintln!("{p} -> {}:{} (owner {:?}) via `{}`", m.container, m.container_path, d.owner, m.via);
        // What the app's 자세히 popup offers "컨테이너 안에서 열기" for: a target holding the folder.
        let shown = meninx_server::via::detect::to_proto(&d);
        let t = shown.matches().next().expect("a target holding the folder");
        assert_eq!((t.via.as_str(), t.path.as_deref()), (m.via.as_str(), Some(m.container_path.as_str())));
        assert_eq!(shown.owner, d.owner);
        assert!(r.list(&host, &p, "").is_err(), "the login account cannot read it over SFTP");
        let v = Via { runner: Runner::Ssh { remote: &r, host: &host }, prefix: Prefix::parse(&m.via).unwrap() };
        // Who the prefix runs as (the popup's badge): `id -un` behind it, read only.
        let who = v.exec(None, "id -un 2>/dev/null", Duration::from_secs(30), 256).unwrap();
        let written = meninx_core::via::prefix_user(v.prefix.words());
        let label = meninx_server::via::detect::user_label(written.as_deref(), who.stdout.lines().next().unwrap_or_default());
        eprintln!("runs as {label:?}");
        assert!(!label.is_empty());
        let entries = v.list(&m.container_path).unwrap();
        eprintln!("{} entries", entries.len());
        if let Some(e) = entries.iter().find(|e| e.kind == meninx_proto::EntryKind::File && e.size < 1 << 20) {
            let f = v.read(&format!("{}/{}", m.container_path, e.name), 1 << 20).unwrap();
            eprintln!("read {} ({} bytes, rev {})", e.name, f.size, f.rev);
            assert_eq!(f.size, e.size);
        }
    }
    // The scratch container is gone afterwards.
    drop(_scratch);
    let x = r.exec(&host, "/", &format!("docker ps -aq --filter name={name}"), Duration::from_secs(60)).unwrap();
    assert_eq!(x.stdout.trim(), "", "scratch container left");
}
