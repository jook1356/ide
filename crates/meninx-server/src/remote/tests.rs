//! The remote file operations against a local `sftp-server` run directly (no ssh): the same
//! SFTP the daemon speaks with `ssh -s <host> sftp`. Skipped when no `sftp-server` is found.

use super::*;

fn sftp_server() -> Option<std::path::PathBuf> {
    let candidates: &[&str] = if cfg!(windows) {
        &[r"C:\Windows\System32\OpenSSH\sftp-server.exe"]
    } else {
        &[
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            "/usr/lib/ssh/sftp-server",
        ]
    };
    candidates.iter().map(std::path::PathBuf::from).find(|p| p.is_file())
}

/// The SFTP path of a local folder (`/D:/x/y` on Windows).
fn remote_path(p: &std::path::Path) -> String {
    let s = p.display().to_string().replace('\\', "/");
    if cfg!(windows) { format!("/{s}") } else { s }
}

fn setup() -> Option<(Remote, meninx_core::TempDir, String)> {
    let Some(server) = sftp_server() else {
        eprintln!("no sftp-server: skipped");
        return None;
    };
    let r = Remote::with_launcher(Arc::new(move |_host: &str| {
        let mut c = Command::new(&server);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            c.creation_flags(0x0800_0000);
        }
        c
    }));
    let t = meninx_core::TempDir::new("remote");
    let root = remote_path(&t.0);
    Some((r, t, root))
}

#[test]
fn files_round_trip() {
    let Some((r, t, root)) = setup() else { return };
    std::fs::write(t.0.join("a.txt"), "hello\n").unwrap();
    std::fs::create_dir(t.0.join("sub")).unwrap();
    std::fs::create_dir(t.0.join(".git")).unwrap();

    let list = r.list("h", &root, "").unwrap();
    let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["sub", "a.txt"], "dirs first, .git hidden");
    assert_eq!(list[1].size, 6);

    let f = r.read("h", &root, "a.txt", 0).unwrap();
    assert_eq!(f.text, "hello\n");
    assert!(!f.truncated && !f.binary);
    let st = r.stat("h", &root, "a.txt").unwrap();
    assert_eq!(st.kind, EntryKind::File);

    // Write with the read version; a stale version is a conflict.
    let v2 = r.write("h", &root, "a.txt", "hello, world\n", Some(&f.version), None).unwrap();
    assert_eq!(std::fs::read_to_string(t.0.join("a.txt")).unwrap(), "hello, world\n");
    let stale = r.write("h", &root, "a.txt", "x", Some(&f.version), None).unwrap_err();
    assert_eq!(stale.id, "fs-conflict");
    assert_ne!(v2, f.version);

    // Truncated read.
    let cut = r.read("h", &root, "a.txt", 5).unwrap();
    assert!(cut.truncated);
    assert_eq!(cut.text, "hello");
    assert_eq!(cut.size, 13);

    // New file in a new folder; exclusive create refuses an existing one.
    r.write("h", &root, "deep/er/n.txt", "n", None, None).unwrap();
    assert!(t.0.join("deep/er/n.txt").is_file());
    assert_eq!(r.create_file("h", &root, "a.txt", "").unwrap_err().id, "fs-exists");
    r.create_file("h", &root, "c.txt", "c").unwrap();

    r.create_dir("h", &root, "made/two").unwrap();
    assert!(t.0.join("made/two").is_dir());
    assert_eq!(r.create_dir("h", &root, "made").unwrap_err().id, "fs-exists");

    r.rename("h", &root, "c.txt", "made/c2.txt").unwrap();
    assert!(t.0.join("made/c2.txt").is_file());
    assert_eq!(r.rename("h", &root, "a.txt", "made/c2.txt").unwrap_err().id, "fs-exists");

    assert_eq!(r.delete("h", &root, "deep", false).unwrap_err().id, "fs-dir-not-empty");
    r.delete("h", &root, "deep", true).unwrap();
    assert!(!t.0.join("deep").exists());
    r.delete("h", &root, "a.txt", false).unwrap();
    assert_eq!(r.read("h", &root, "a.txt", 0).unwrap_err().id, "fs-not-found");
    assert_eq!(r.list("h", &root, "..").unwrap_err().id, r.list("h", &root, "../x").unwrap_err().id);

    // Picker.
    let b = r.browse("h", Some(&root)).unwrap();
    assert!(b.is_git_repo);
    assert_eq!(b.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["made", "sub"]);
    assert_eq!(b.entries[0].path, format!("{}/made", b.path.trim_end_matches('/')));
}

#[test]
fn reconnects_after_a_lost_connection() {
    let Some((r, t, root)) = setup() else { return };
    std::fs::write(t.0.join("x"), "1").unwrap();
    assert_eq!(r.read("h", &root, "x", 0).unwrap().text, "1");
    // Kill the server under the open connection: the next request connects again.
    {
        let slot = r.slot("h");
        let mut g = slot.lock().unwrap();
        let c = g.as_mut().unwrap();
        c.child.kill().unwrap();
        c.child.wait().unwrap();
    }
    assert_eq!(r.read("h", &root, "x", 0).unwrap().text, "1");
}

#[test]
fn helpers() {
    assert_eq!(join("/a/", "b/c"), "/a/b/c");
    assert_eq!(join("/", "b"), "/b");
    assert_eq!(join("/a", ""), "/a");
    assert_eq!(parent("/a/b"), Some("/a".into()));
    assert_eq!(parent("/a"), Some("/".into()));
    assert_eq!(parent("/"), None);
    assert_eq!(sh_quote("it's"), r"'it'\''s'");
    let lines = config_lines("Host a b *.x\n  HostName=1.2.3.4\n# c\nInclude conf.d/x\n");
    assert_eq!(lines, [("Host", "a b *.x"), ("HostName", "1.2.3.4"), ("Include", "conf.d/x")]);
}

#[test]
fn hosts_from_config() {
    let t = meninx_core::TempDir::new("sshcfg");
    let ssh = t.0.join(".ssh");
    std::fs::create_dir_all(ssh.join("conf.d")).unwrap();
    std::fs::write(ssh.join("config"), "Host web db\n  User me\nHost *.corp !x\nInclude conf.d/more\nHost web\n").unwrap();
    std::fs::write(ssh.join("conf.d/more"), "Host build\n").unwrap();
    let mut out = Vec::new();
    hosts_of(&ssh.join("config"), &ssh, &mut out, &mut Vec::new());
    assert_eq!(out, ["web", "db", "build"]);
}
