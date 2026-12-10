# 원격(SSH) work folders

Status: implemented (2026-12-09; protocol 37). Checked on Windows 11 with OpenSSH for Windows:
the SFTP client against the local `sftp-server.exe` (unit tests) and against a real Linux host
over `ssh` with a password login answered by the daemon's broker (`tests/ssh_remote.rs`). The app
screens and the SSH terminal were not run in the app yet (see "Not done"). Code: `meninx-server/src/remote/` (`sftp.rs` the SFTP client,
`mod.rs` the connections and file operations, `askpass.rs` the daemon's askpass broker),
`meninx-server/src/service/remote_tools.rs` (agent tools), `service.rs` (`handle_remote_files`,
`uterm_open_ssh`, `ssh.hosts`, `remote.browse`), `meninx-core/src/session.rs` (`WorkPath::Ssh`),
`meninx-app/src/work_path_ui.rs` (`ssh_target_editor`).

## What it is

A fourth 작업 방식 beside 워크트리 / 원본 레포 / 지정 경로: **원격(SSH)**. The session (its agent
CLI, its session folder, its guidance and skills) runs on the daemon's machine as always; only its
work target is a folder on an SSH host, `host:/path`. Nothing is installed on the host — this is
not the remote server of `docs/multi-server.md` / `docs/remote-install.md`, where a whole
`meninx-server` runs there. Like VS Code Remote-SSH, the detail area's explorer and editor open and
save the remote files directly (no local copy).

- Login: the system `ssh` with `~/.ssh/config`, keys and ssh-agent as they are (no SSH library).
  The session stores only `host` (a `~/.ssh/config` Host or `user@host`) and the absolute folder.
- The daemon's machine is the one that connects: with a remote Meninx server, its `~/.ssh/config`
  and keys count (the host suggestions come from the server, `ssh.hosts`: each `Host` with the
  account `ssh -G` resolves it to, shown faint on its chip, `192.168.1.250 · mzcadm`; protocol 38;
  then the hosts sessions were made with: `ssh-hosts.json`, newest first, 12 at most,
  `meninx_core::ssh_recent`, and the remote targets of this server's sessions).

## Model

- `meninx_core::WorkPath::Ssh { host, path }` on a 지정 경로 session (`SessionMode::Path`): the
  session behaves like a 지정 경로 session without git (explorer only; no Changes, History, footer,
  scripts, watching or search), except that `Session::work_dirs()` is empty (no local folder:
  nothing goes to `--add-dir`, the write guard's free area or a canvas's area) and
  `Session::remote()` gives the target. `valid_ssh_target`: a host without blanks, quotes or a
  leading `-` (no ssh option injection) and a folder starting with `/`
  (`ssh-target-invalid`).
- `SessionInfo::remote` (`RemoteTarget { host, path }`) and one `SessionRepo` whose key is
  `remote_key(host, path)` (`work_dir_key` of `ssh://host/path`), `path` `host:/path`, `git` false,
  so `plain_path()` holds and the app shows only 탐색기 over it.
- Profiles: an SSH folder among `default_work_paths` (protocol 43; the older `WorkMode::Ssh` with `default_ssh_host`/`default_ssh_path`, protocol 37, is migrated: `docs/work-targets.md`).

## File requests

A folder that cannot be read (SFTP permission denied) answers `fs-permission-owner`: its owner
(`uid:gid`), mode and the login account (`id`, asked once per host), e.g. `10000:10000`,
`0700`, `mzcadm(1000)`. The explorer shows it under the folder with a padlock (any listing error
shows there instead of 불러오는 중; expanding again asks again).

`UserCtx::handle_files` first asks `handle_remote_files`: an `fs.*` request whose `(session, repo)`
is an SSH session's remote key goes to `crate::remote::Remote` instead of `worktree_root` (which
never resolves the remote key: git, `fs.watch`, `scripts.list`, definitions get
`repo-not-attached` / `not-supported`; search finds no worktree).

- **Connection**: one `ssh -T -o ConnectTimeout=20 -o ServerAliveInterval=15 -o
  ServerAliveCountMax=3 -s -- <host> sftp` per host (`-F $MENINX_SSH_CONFIG` for tests), shared by
  every session and tool on that host; requests are serialized on it. A connection that breaks
  (I/O error) is dropped and made again once for the same request; a dead peer is noticed by ssh's
  keep-alives (~45 s).
- **SFTP**: a blocking SFTP v3 client written for this (`remote/sftp.rs`, ~500 lines, no new
  crate): realpath, stat, lstat, opendir / readdir, open / read / write / close (64 KiB pieces, one
  request in flight), mkdir, rmdir, remove, rename (`posix-rename@openssh.com` when asked to
  replace). Chosen over a crate because the file requests are synchronous and need little; the
  async crates (`russh-sftp`) would need a runtime bridge.
- **Versions**: `s<size>-<mtime>` (hex; SFTP v3 has whole seconds). `fs.write` with
  `expected_version` stats first and answers `fs-conflict` when it differs, as locally. Two writes
  of the same size within one second are not told apart.
- `fs.list` hides `.git`; no ignore rules or git badges. `fs.delete` deletes for good (no recycle
  bin over SFTP; the app's delete dialog says so). `fs.copy` (drops from this PC) is
  `not-supported`; copy / cut / paste inside the folder and to or from any other folder is
  `fs.copy_between` (protocol 41, `docs/via.md` "Copy and paste"). The menu's 다운로드… writes
  entries into a folder of this PC (`docs/via.md` "Download").
- `ssh.host_key` / `ssh.trust_host` (protocol 43): a new host's keys shown and trusted from the target picker (`docs/work-targets.md` "Adding a host").
- `remote.browse { host, dir }`: the folder picker (the app's `PickRootForm` with
  `PickPurpose::NewSshPath` / `ProfileSshPath`); no `dir` = the login folder (`realpath .`).

## Terminals

A new terminal of an SSH session (`uterm.open` without `dir`, with no repo or the remote key) runs
`ssh [-F …] -t -- <host> "cd '<folder>' && exec \"${SHELL:-/bin/sh}\" -l"` (a command: `cd … &&
<command>`) in the session folder. ssh asks its own questions in the terminal (host key, password),
so a terminal is also how a new host key is confirmed.

## Agent tools

Offered only to SSH sessions (`bridge::tools_for`, by the bridge's `agent.tools`), answered by the
daemon on the same connection:

| Tool | Args | What |
|---|---|---|
| `meninx_remote_list` | `{path?}` | entries, folders with `/`, files with their size |
| `meninx_remote_read` | `{path, offset?, limit?}` | numbered lines (default 2000) and the file's `rev`; 8 MiB at most; binary refused |
| `meninx_remote_write` | `{path, content, rev?}` | whole file; an existing file needs its `rev`; parents made |
| `meninx_remote_edit` | `{path, old, new, rev?}` | `old` must occur exactly once; keeps the file's encoding |
| `meninx_remote_exec` | `{command, cwd?, timeout?}` | `ssh -T -- <host> "cd '<cwd>' && { <command> }"`, its own process (SFTP cannot run commands; OpenSSH for Windows has no `ControlMaster`); 120 s default, 600 s at most; 256 KiB per stream; audited (`remote.exec`) |
| `meninx_remote_containers` | `{path?}` | docker / podman containers on the host with their mounts, where `path` is inside them and a suggested `via` (`docs/via.md`) |

Every tool but the last takes an optional `via`: a command prefix on the host to go through
(`docker exec -i -u 10000:10000 box`, `sudo -n -u hermes`, …) instead of SFTP, for folders the
login account may not read. Writes, edits and commands through a prefix are asked once per
session and prefix (`remote.via`) and audited. See "Command prefixes" below.

Paths are relative to the remote folder or absolute on the host. The session guidance
(`workspace::ssh_guidance`, the provider's CLAUDE.md / AGENTS.md) names `host:/path`, says the
agent's own file tools and shell act on this PC, and points at these tools; `meninx_session`
answers `mode: "ssh"` with `remote: {host, path, target, tools}`.

## Command prefixes (via)

Files through a command prefix are a feature of their own, not of SSH: `docs/via.md`. A
**runner** says where the processes start (`Local`: the Meninx server's machine; `Ssh(host)`:
this feature's ssh, askpass and all, `Remote::run_line`), a **prefix** what they go through; the
file operations (list, stat, read, write, edit, delete, rename, mkdir, exec) are one code for both
(`meninx-server/src/via/`). The agent tools above and the container detection use the SSH
runner. The explorer enters folders through a prefix too (들어가기, `docs/via.md` "Explorer"): 자세히
beside a folder SFTP may not list (its popup offers "컨테이너 안에서 열기" when a container holds
it), a
들어가기 button in the explorer's header, and a session can be created inside a prefix (새 세션 →
원격(SSH) → 들어가기 (선택); `WorkPath::Ssh.via`): its remote folder is then a folder behind the
prefix, the explorer goes through the prefix instead of SFTP and the tools default `via` to it
(`via: "-"` = the host itself). Local sessions enter folders on the server's own machine
(`wsl -d <distro> -e`, Docker Desktop).

## Authentication

Keys and ssh-agent first. When ssh asks (`SSH_ASKPASS`), the daemon answers by itself: it starts a
broker of its own on first use (`remote::askpass::Broker`, loopback, random secret; the same wire
format and helper as the app's, `docs/ssh-askpass.md`: `meninx-server` with `MENINX_ASKPASS` set).
Every `ssh` it starts for this feature gets `SSH_ASKPASS=<meninx-server>`,
`SSH_ASKPASS_REQUIRE=force` and a token. Answers:

- a password / passphrase: `meninx_core::secrets::ssh_answer(paths, "ssh <host>", prompt)`, the
  password kept from the 새 세션 dialog (`ssh_secret.keep`, memory) or the server's saved SSH
  passwords (설정 → 서버; every `…password:` prompt is the prompt key `*password`: one value
  whatever ssh's exact text; keyed by the account, `docs/profile-editing.md` "SSH passwords").
  No answer, or the same question again (a wrong answer; a kept one is forgotten): cancelled →
  `ssh-auth` ("type it with the host's 비밀번호 입력… (작업 대상 → 새 호스트 추가), use a key, or save it in 설정 → 서버").
- a host key question: `no` → `ssh-host-key` ("open a terminal of the session and confirm it").
- `SSH_ASKPASS_PROMPT=none` (touch a security key): cancelled at once.

Without the helper (a test binary, not `meninx-server`) ssh runs with `BatchMode=yes`. Other
connection failures give `ssh-failed` with ssh's last stderr lines.

## Tests

- `cargo test -p meninx-server --lib remote` (with `MENINX_TEST_TMP`): the file operations,
  conflicts, picker and a reconnect after the server process was killed, against a local
  `sftp-server` started directly (Windows: `C:\Windows\System32\OpenSSH\sftp-server.exe`; Unix:
  `/usr/lib/openssh/sftp-server` and friends; skipped when none); the askpass answers; ssh config
  hosts.
- `cargo test -p meninx-server --lib remote_tools`: path rules, numbered lines, tool schemas.
- `cargo test -p meninx-server --test agents_e2e`: an SSH session's model, guidance, launch
  arguments, refused watch / git, and an invalid target.
- Real host, opt-in: `MENINX_SSH_TEST_HOST=<host> [MENINX_SSH_TEST_PASS_FILE=<file holding the
  password> MENINX_SECRETS_KEY_FILE=1] cargo test -p meninx-server --test ssh_remote -- --ignored`
  (the password is kept with `secrets::ssh_set` in a scratch data folder and answered by
  `secrets::ssh_answer`, the daemon's own source; works under
  `/tmp/meninx-ssh-test-<pid>` there and removes it): files, conflict, picker, exec (exit code,
  stderr, time limit), reconnect, and with a password file the login through the broker and the
  real `meninx-server` helper plus `ssh-auth` for a wrong / missing password. Passed 2026-12-09
  against a Linux host (password login, OpenSSH for Windows' `ssh` first on `PATH`).

## Not done

- Not run in the app yet: the new-session dialog / profile page, the explorer and editor on an
  SSH session, and its `ssh -t` terminal (the app script has no SSH-session pass); a host-key
  question over the daemon's broker was not met (the test host was known).
- Asking for a password / passphrase / host key **in the app's dialog** (like the server dialog,
  `docs/ssh-askpass.md`): needs the daemon to forward the question to the app (a `Notify` and an
  answer request) — out of scope here; today only saved answers and keys work.
- Idle connections are not closed (they stay until the daemon exits or one breaks).
- Pipelined reads / writes (large files are slow on high latency: one 64 KiB request at a time).
- Remote search, git status, watching, go-to-definition; copying files from this PC to the host
  (`fs.copy`); a recycle bin.
- An agent's `--add-dir`-like access: the agent reaches the host only through the remote tools.
