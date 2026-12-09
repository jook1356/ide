use std::time::Duration;

use super::*;
use crate::remote::sh_quote;

fn out(stdout: &[u8], stderr: &str, code: i32) -> RunOutput {
    RunOutput {
        code: Some(code),
        stdout: stdout.to_vec(),
        stderr: stderr.to_owned(),
        timed_out: false,
        truncated: false,
    }
}

#[test]
fn prefixes_are_words() {
    let p = Prefix::parse("docker exec -i -u hermes sw-hermes-gateway").unwrap();
    assert_eq!(
        p.words(),
        ["docker", "exec", "-i", "-u", "hermes", "sw-hermes-gateway"]
    );
    assert_eq!(p.text(), "docker exec -i -u hermes sw-hermes-gateway");
    let p = Prefix::parse(r#"kubectl exec -i -n "my ns" 'pod x' --"#).unwrap();
    assert_eq!(
        p.words(),
        ["kubectl", "exec", "-i", "-n", "my ns", "pod x", "--"]
    );
    assert_eq!(p.text(), "kubectl exec -i -n 'my ns' 'pod x' --");
    let p = Prefix::parse(r#"sudo -n -u it\'s "a\"b" 'semi;colon'"#).unwrap();
    assert_eq!(
        p.words(),
        ["sudo", "-n", "-u", "it's", "a\"b", "semi;colon"]
    );
    assert_eq!(p.text(), r#"sudo -n -u 'it'\''s' 'a"b' 'semi;colon'"#);
    for bad in [
        "",
        "   ",
        "-o x",
        "docker exec x; rm -rf /",
        "a && b",
        "a | b",
        "a > f",
        "a $(id)",
        "a `id`",
        "a \"$HOME\"",
        "a 'open",
        "a\nb",
        "a \\",
    ] {
        let e = Prefix::parse(bad).unwrap_err();
        assert_eq!(e.id, "via-invalid", "{bad:?}");
    }
}

#[test]
fn command_lines_quote_each_word_once() {
    let argv: Vec<String> = [
        "docker",
        "exec",
        "-i",
        "box",
        "sh",
        "-c",
        "echo 'hi' \"$1\"",
        "meninx-via",
        "",
        "a b",
    ]
    .map(str::to_owned)
    .into();
    assert_eq!(
        command_line(&argv),
        r#"docker exec -i box sh -c 'echo '\''hi'\'' "$1"' meninx-via '' 'a b'"#
    );
}

#[test]
fn replies_parse() {
    let o = out(b"MENINX-VIA 1\nOK 5 habc\nhello", "", 0);
    let (line, rest) = parse_reply("p", &o, "/f").unwrap();
    assert_eq!((line, rest), ("5 habc", &b"hello"[..]));

    let err = |stdout: &[u8]| parse_reply("p", &out(stdout, "", 0), "/f").unwrap_err();
    assert_eq!(
        err(b"MENINX-VIA 1\nERR notfound ls: /f: No such file or directory\n").id,
        "fs-not-found"
    );
    assert_eq!(
        err(b"MENINX-VIA 1\nERR perm Permission denied\n").id,
        "fs-permission"
    );
    assert_eq!(
        err(b"MENINX-VIA 1\nERR isdir Is a directory\n").id,
        "fs-is-a-dir"
    );
    assert_eq!(err(b"MENINX-VIA 1\nERR exists\n").id, "fs-exists");
    assert_eq!(err(b"MENINX-VIA 1\nERR notempty\n").id, "fs-dir-not-empty");
    let c = err(b"MENINX-VIA 1\nERR conflict h123\n");
    assert_eq!(
        (c.id.as_str(), c.get("actual")),
        ("fs-conflict", Some("h123"))
    );
    let io = err(b"MENINX-VIA 1\nERR io mv: cannot move\nsecond line\n");
    assert_eq!(
        (io.id.as_str(), io.get("detail")),
        ("fs-io", Some("mv: cannot move\nsecond line"))
    );
}

#[test]
fn a_prefix_without_a_shell_is_told_apart() {
    // What docker, podman, kubectl and sudo say when `sh` is missing.
    for stderr in [
        "OCI runtime exec failed: exec failed: unable to start container process: exec: \"sh\": executable file not found in $PATH: unknown",
        "Error: crun: executable file `sh` not found in $PATH: No such file or directory: OCI runtime attempted to invoke a command that was not found",
        "sudo: sh: command not found",
    ] {
        let e = parse_reply("docker exec -i box", &out(b"", stderr, 126), "/f").unwrap_err();
        assert_eq!(e.id, "via-no-shell", "{stderr}");
        assert_eq!(
            no_shell_error("p", &out(b"", stderr, 127)).id,
            "via-no-shell"
        );
    }
    // Anything else is the prefix failing, with its words.
    let e = parse_reply(
        "docker exec -i box",
        &out(b"", "Error response from daemon: No such container: box", 1),
        "/f",
    )
    .unwrap_err();
    assert_eq!(
        (e.id.as_str(), e.get("detail")),
        (
            "via-failed",
            Some("Error response from daemon: No such container: box")
        )
    );
    let e = parse_reply("p", &out(b"", "", 1), "/f").unwrap_err();
    assert_eq!(e.get("detail"), Some("exit code 1"));
}

#[test]
fn listings_parse_with_any_name() {
    let rest = b"d 0 1700000000 sub\0f 12 1700000001 a b.txt\0l 0 5 link\0f 3 9 new\nline\0";
    let l = parse_listing(rest);
    let names: Vec<&str> = l.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["sub", "a b.txt", "link", "new\nline"]);
    assert_eq!(
        (l[1].kind, l[1].size, l[1].mtime),
        (EntryKind::File, 12, 1_700_000_001_000)
    );
    assert_eq!(l[2].kind, EntryKind::Symlink);
    assert_eq!(parent_of("/a/b/c.txt"), "/a/b");
    assert_eq!(parent_of("/c.txt"), "/");
}

#[test]
fn detection_maps_host_paths() {
    let mounts = r#"[{"Type":"bind","Source":"/home/u/ws/hermes/state","Destination":"/opt/data","Mode":"","RW":true,"Propagation":"rprivate"},{"Type":"bind","Source":"/home/u/ws","Destination":"/ws","RW":false}]"#;
    let text = format!(
        "PATH\t/home/u/ws/hermes/state/sub\t10000:10000\nRT\tdocker\tok\nC\tdocker\t/gw\tsome/image:1\thermes\t{mounts}\nC\tdocker\t/other\talpine\t\t[]\nRT\tpodman\tmissing\n"
    );
    let d = detect::parse(&text);
    assert_eq!(d.owner.as_deref(), Some("10000:10000"));
    assert_eq!(d.containers.len(), 2);
    assert_eq!(
        d.matches,
        [detect::Match {
            runtime: "docker".into(),
            container: "gw".into(),
            container_path: "/opt/data/sub".into(),
            rw: true,
            via: "docker exec -i -u 10000:10000 gw".into(),
        }]
    );
    assert_eq!(d.reason, None);
    // The mount itself; no owner known: the container's user.
    let m = detect::matches(&d.containers, "/home/u/ws/hermes/state", None);
    assert_eq!(
        (m[0].container_path.as_str(), m[0].via.as_str()),
        ("/opt/data", "docker exec -i -u hermes gw")
    );
    // `/home/u/wsx` is not under `/home/u/ws`.
    assert!(detect::matches(&d.containers, "/home/u/wsx", None).is_empty());

    let none = detect::parse(
        "RT\tdocker\terror\tpermission denied while trying to connect to the Docker daemon socket\nRT\tpodman\tmissing\n",
    );
    assert!(
        none.reason
            .unwrap()
            .contains("docker cannot be used: permission denied")
    );
    // Every schema line of the script is valid shell text with the path quoted.
    assert!(detect::script(Some("/a b/'c")).starts_with("P='/a b/'\\''c'\n"));
}

// ---- The scripts against real shells on this machine (skipped when none answers) -------------

/// A local prefix that starts a POSIX `sh`: `MENINX_VIA_TEST_PREFIX`, else WSL's default
/// distribution (GNU) on Windows.
fn local_prefixes() -> Vec<(&'static str, Prefix)> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("MENINX_VIA_TEST_PREFIX") {
        if !p.trim().is_empty() {
            out.push(("env", Prefix::parse(&p).unwrap()));
        }
        return out;
    }
    if cfg!(windows) {
        for (name, p) in [
            ("wsl", "wsl -e"),
            ("wsl busybox", "wsl -d docker-desktop -e"),
        ] {
            let prefix = Prefix::parse(p).unwrap();
            let v = Via {
                runner: Runner::Local,
                prefix: prefix.clone(),
            };
            match v.exec(
                None,
                "busybox true 2>/dev/null; echo ok",
                Duration::from_secs(30),
                4096,
            ) {
                Ok(x) if x.stdout.trim() == "ok" => out.push((name, prefix)),
                r => eprintln!("{p}: not usable here ({r:?}), skipped"),
            }
        }
    } else {
        out.push(("env", Prefix::parse("env").unwrap()));
    }
    out
}

fn exec(v: &Via, cmd: &str) -> ViaExec {
    v.exec(Some("/"), cmd, Duration::from_secs(30), 1 << 20)
        .unwrap()
}

fn all_operations(v: &Via, root: &str) {
    let x = exec(v, &format!("rm -rf '{root}' && mkdir -p '{root}/sub'"));
    assert_eq!(x.code, Some(0), "{x:?}");

    // Write a new file (no rev: must not exist), with quotes, NUL and newlines in it.
    let content: Vec<u8> = b"it's \"quoted\" $HOME `id`\n\0bin\r\n".to_vec();
    let f = format!("{root}/new dir/a file's.txt");
    let rev = v.write(&f, content.clone(), Some("")).unwrap();
    assert!(!rev.is_empty());
    // Exists now: a write that expects nothing is a conflict.
    let e = v.write(&f, b"x".to_vec(), Some("")).unwrap_err();
    assert_eq!(
        (e.id.as_str(), e.get("actual")),
        ("fs-conflict", Some(rev.as_str()))
    );
    let r = v.read(&f, 1 << 20).unwrap();
    assert_eq!(
        (r.bytes.as_slice(), r.rev.as_str(), r.size, r.truncated),
        (
            content.as_slice(),
            rev.as_str(),
            content.len() as u64,
            false
        )
    );
    let cut = v.read(&f, 4).unwrap();
    assert_eq!((cut.bytes.as_slice(), cut.truncated), (&b"it's"[..], true));

    // Replace with the right rev; a stale rev is refused and leaves the file alone.
    let rev2 = v.write(&f, b"two\n".to_vec(), Some(&rev)).unwrap();
    assert_ne!(rev2, rev);
    assert_eq!(
        v.write(&f, b"three\n".to_vec(), Some(&rev)).unwrap_err().id,
        "fs-conflict"
    );
    assert_eq!(v.read(&f, 100).unwrap().bytes, b"two\n");
    // The same content gives the same rev (content-based).
    assert_eq!(v.write(&f, b"two\n".to_vec(), Some(&rev2)).unwrap(), rev2);
    // An empty file.
    let empty = format!("{root}/empty");
    v.write(&empty, Vec::new(), None).unwrap();
    assert_eq!(v.read(&empty, 10).unwrap().size, 0);

    // A replaced file keeps its mode (no permission change).
    exec(v, &format!("chmod 600 {}", sh_quote(&f)));
    let rev3 = v.read(&f, 100).unwrap().rev;
    v.write(&f, b"four\n".to_vec(), Some(&rev3)).unwrap();
    let mode = exec(v, &format!("ls -l {} | cut -c1-10", sh_quote(&f)));
    assert_eq!(mode.stdout.trim(), "-rw-------");
    // No temporary file is left.
    let names: Vec<String> = v
        .list(&format!("{root}/new dir"))
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["a file's.txt"]);

    // Listing: folders first, hidden files, odd names.
    exec(
        v,
        &format!("cd '{root}' && touch .hidden 'semi;colon' && ln -s sub link"),
    );
    let l = v.list(root).unwrap();
    let shown: Vec<(String, EntryKind)> = l.iter().map(|e| (e.name.clone(), e.kind)).collect();
    assert_eq!(
        shown,
        [
            ("new dir".to_owned(), EntryKind::Dir),
            ("sub".to_owned(), EntryKind::Dir),
            (".hidden".to_owned(), EntryKind::File),
            ("empty".to_owned(), EntryKind::File),
            ("link".to_owned(), EntryKind::Symlink),
            ("semi;colon".to_owned(), EntryKind::File),
        ]
    );
    assert!(l.iter().all(|e| e.mtime > 0), "{l:?}");
    let s = v.stat(&f).unwrap();
    assert_eq!((s.kind, s.size), (EntryKind::File, 5));
    assert_eq!(v.stat(&format!("{root}/sub")).unwrap().kind, EntryKind::Dir);

    // Errors.
    assert_eq!(
        v.read(&format!("{root}/nope"), 10).unwrap_err().id,
        "fs-not-found"
    );
    assert_eq!(
        v.read(&format!("{root}/sub"), 10).unwrap_err().id,
        "fs-is-a-dir"
    );
    assert_eq!(
        v.list(&format!("{root}/nope")).unwrap_err().id,
        "fs-not-found"
    );
    assert_eq!(
        v.stat(&format!("{root}/nope")).unwrap_err().id,
        "fs-not-found"
    );
    assert_eq!(v.read("relative", 10).unwrap_err().id, "path-invalid");

    // mkdir, rename, delete.
    v.mkdir(&format!("{root}/made/deep")).unwrap();
    assert_eq!(
        v.mkdir(&format!("{root}/made")).unwrap_err().id,
        "fs-exists"
    );
    v.rename(&f, &format!("{root}/made/deep/moved.txt"))
        .unwrap();
    assert_eq!(
        v.read(&format!("{root}/made/deep/moved.txt"), 100)
            .unwrap()
            .bytes,
        b"four\n"
    );
    assert_eq!(
        v.rename(&empty, &format!("{root}/sub")).unwrap_err().id,
        "fs-exists"
    );
    v.rename(&empty, &format!("{root}/to/new/place")).unwrap();
    assert_eq!(
        v.delete(&format!("{root}/made"), false).unwrap_err().id,
        "fs-dir-not-empty"
    );
    v.delete(&format!("{root}/made"), true).unwrap();
    v.delete(&format!("{root}/link"), false).unwrap();
    assert_eq!(
        v.stat(&format!("{root}/sub")).unwrap().kind,
        EntryKind::Dir,
        "the link's target stays"
    );
    assert_eq!(
        v.delete(&format!("{root}/made"), true).unwrap_err().id,
        "fs-not-found"
    );

    // exec: output, exit code, stderr, cwd and the time limit.
    let x = v
        .exec(
            Some(root),
            "pwd; echo err >&2; exit 3",
            Duration::from_secs(30),
            4096,
        )
        .unwrap();
    assert_eq!(
        (x.code, x.stdout.trim(), x.stderr.trim()),
        (Some(3), root, "err")
    );
    let x = v
        .exec(
            Some(&format!("{root}/nope")),
            "true",
            Duration::from_secs(30),
            4096,
        )
        .unwrap_err();
    assert_eq!(x.id, "fs-io");
    let x = v
        .exec(None, "sleep 20", Duration::from_secs(2), 4096)
        .unwrap();
    assert!(x.timed_out);

    let x = exec(v, &format!("rm -rf '{root}'"));
    assert_eq!(x.code, Some(0));
}

#[test]
fn local_runner_does_every_operation() {
    for (name, prefix) in local_prefixes() {
        eprintln!("local runner through {name}: {}", prefix.text());
        let v = Via {
            runner: Runner::Local,
            prefix,
        };
        all_operations(&v, &format!("/tmp/meninx-via-test-{}", std::process::id()));
    }
}

/// Without `sha256sum` the rev comes from `cksum` (busybox: a folder of its applets on `PATH`).
#[test]
fn local_runner_falls_back_to_cksum() {
    let Some((_, busybox)) = local_prefixes()
        .into_iter()
        .find(|(n, _)| *n == "wsl busybox")
    else {
        eprintln!("no busybox distribution: skipped");
        return;
    };
    let bin = format!("/tmp/meninx-via-bin-{}", std::process::id());
    let setup = Via {
        runner: Runner::Local,
        prefix: busybox.clone(),
    };
    let x = exec(
        &setup,
        &format!(
            "rm -rf {bin} && mkdir -p {bin} && for a in sh ls wc stat date cat cp mv rm mkdir head cksum readlink; do ln -s \"$(command -v busybox)\" {bin}/$a; done"
        ),
    );
    assert_eq!(x.code, Some(0), "{x:?}");
    let mut words = busybox.words().to_vec();
    words.extend(["env".to_owned(), format!("PATH={bin}")]);
    let v = Via {
        runner: Runner::Local,
        prefix: Prefix::parse(&command_line(&words)).unwrap(),
    };
    let f = format!("{bin}/x.txt");
    let rev = v.write(&f, b"abc\n".to_vec(), None).unwrap();
    assert!(rev.starts_with('k'), "{rev}");
    assert_eq!(v.read(&f, 100).unwrap().rev, rev);
    assert_eq!(
        v.write(&f, b"x".to_vec(), Some("h0")).unwrap_err().id,
        "fs-conflict"
    );
    exec(&setup, &format!("rm -rf {bin}"));
}

/// A prefix whose program has no `sh` behind it.
#[test]
fn local_runner_without_a_shell() {
    if local_prefixes().is_empty() {
        return;
    }
    // `env PATH=/nonexistent` finds no `sh`: env says `sh: No such file or directory`.
    let p = if cfg!(windows) {
        "wsl -e env PATH=/nonexistent"
    } else {
        "env PATH=/nonexistent"
    };
    let v = Via {
        runner: Runner::Local,
        prefix: Prefix::parse(p).unwrap(),
    };
    let e = v.list("/tmp").unwrap_err();
    assert_eq!(e.id, "via-no-shell", "{e:?}");
    let e = v
        .exec(None, "true", Duration::from_secs(30), 4096)
        .unwrap_err();
    assert_eq!(e.id, "via-no-shell", "{e:?}");
}

#[test]
fn detection_for_the_app_lists_what_holds_the_path_first() {
    let out = "PATH\t/home/me/state\t10000:10000\n\
               RT\tdocker\tok\n\
               RT\tpodman\tmissing\n\
               C\tdocker\t/web\tnginx:1\t\t[]\n\
               C\tdocker\t/gw\thermes:2\thermes\t[{\"Source\":\"/home/me/state\",\"Destination\":\"/opt/data\",\"RW\":true}]\n";
    let d = detect::to_proto(&detect::parse(out));
    assert_eq!(d.path.as_deref(), Some("/home/me/state"));
    assert_eq!(d.owner.as_deref(), Some("10000:10000"));
    assert_eq!(d.runtimes.len(), 2);
    let t: Vec<(&str, &str, Option<&str>, bool)> =
        d.targets.iter().map(|t| (t.name.as_str(), t.via.as_str(), t.path.as_deref(), t.rw)).collect();
    assert_eq!(
        t,
        [
            ("gw", "docker exec -i -u 10000:10000 gw", Some("/opt/data"), true),
            ("web", "docker exec -i web", None, false),
        ]
    );
    assert_eq!(d.matches().count(), 1);
}

#[test]
fn local_paths_as_mount_sources_and_wsl_paths() {
    assert_eq!(
        detect::local_sources(r"C:\Users\me\data\"),
        ["C:/Users/me/data", "/run/desktop/mnt/host/c/Users/me/data", "/host_mnt/c/Users/me/data", "/c/Users/me/data"]
    );
    assert_eq!(detect::local_sources("/srv/data/"), ["/srv/data"]);
    assert_eq!(detect::wsl_path(r"D:\work\x").as_deref(), Some("/mnt/d/work/x"));
    assert_eq!(detect::wsl_path("/srv"), None);
    // `wsl -l -q` answers UTF-16LE on Windows.
    let utf16: Vec<u8> = "Ubuntu\r\ndocker-desktop\r\n한글 distro\r\n\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(detect::parse_wsl_list(&utf16), ["Ubuntu", "한글 distro"]);
    assert_eq!(detect::parse_wsl_list(b"Debian\n"), ["Debian"]);
}

#[test]
fn a_target_user_is_named_when_known() {
    use detect::user_label;
    assert_eq!(user_label(Some("10000:10000"), "hermes\n"), "hermes (10000)");
    assert_eq!(user_label(Some("10000:10000"), ""), "10000:10000");
    assert_eq!(user_label(Some("postgres"), "postgres"), "postgres");
    assert_eq!(user_label(Some("0"), "root"), "root (0)");
    assert_eq!(user_label(None, "root"), "root");
    assert_eq!(user_label(None, ""), "");
}

