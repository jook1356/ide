# Installing the server on a remote server

Status: implemented (2026-11-28; checked against sshd in WSL Ubuntu 22.04, x86_64: app script `MENINX_APP_SCRIPT_ONLY=servers` with `MENINX_APP_TEST_REMOTE`; 2026-11-29 also over the WSL connection; 2026-11-30 `server-path`). Code: `meninx-client/src/remote_install.rs` (probe, install,
restart, POSIX `cksum`), `meninx-server/src/install.rs` (`server-path`, `register`),
`meninx-proto/src/build_id.rs` (which build is newer), `meninx-app/src/server_menu.rs` (the
server dialog's check and 설치 / 업데이트), `crates/xtask` (the bundled builds). See
`docs/multi-server.md` for the server list.

## Builds the app ships

- Static Linux builds of `meninx-server` (musl, x86_64 and aarch64; profile `remote`: no
  debug info, stripped) in `<app folder>/remote/linux-<arch>/meninx-server`, cross-built on
  Windows with `cargo zigbuild` (zig on `PATH` or `<toolchain>/zig/zig.exe` beside
  `CARGO_HOME`, and `cargo install cargo-zigbuild`) by `cargo app` / `cargo app-debug`
  (`crates/xtask`), so the self-update builds them too; without zig they are left out with a
  warning (the dialog then says there is no build).
- The app and these builds come from the same commit, so an install always speaks the app's
  protocol. `MENINX_REMOTE_SERVERS=<dir>` points the app at another folder (tests).
- Build stamp (`build/stamp.rs`, the `build.rs` of `meninx-server` and `meninx-app`): the
  commit and its time. `meninx-server --version` prints `meninx-server 0.1.0 (b71466e
  1764400000)`; newer = higher version, then a later commit time (`BuildId::order`; builds of one
  commit are equal; builds before the stamp print `meninx-server 0.1.0` and are the oldest).

## One server per host: `~/.meninx/server-path`

A host has one daemon per user (its data, its sessions), so it should run one build: the newest
it has. `~/.meninx/server-path` (`%USERPROFILE%\.meninx\server-path`) names that file:

- **The app's own server registers itself**: every `--stdio` relay runs `register` for its own
  file (`daemon::relay_stdio`), so a PC with Meninx names the server next to `meninx.exe` and an
  SSH connection to that PC uses it: no second copy.
- **Installs** go to `~/.meninx/bin/<id>/` (`<id>`: the start of the build's SHA-256; builds stay
  side by side, a running one is never overwritten) and run `meninx-server register` there.
- `register` names the file unless the named one is newer, or the same build and not a `bin/`
  copy while this one is (an app's own server wins). It keeps the newest three folders of `bin/`;
  the old single file `bin/meninx-server[.exe]` stays (older apps' server command runs it).
- **The daemon**: a relay that finds no daemon starts the named file, so the daemon is the
  newest build whichever program a client ran. A running daemon is never replaced: the newer
  build runs from the next start (the daemon ends after 10 idle minutes; 서버 재시작; an
  incompatible install's restart). A daemon a relay started over SSH inherits sshd's
  `SSH_CONNECTION` / `SSH_CLIENT` / `SSH_TTY`; the runner removes them from terminal processes
  (`runner::SSH_SESSION_VARS`): Claude Code on Windows otherwise reads "Windows over SSH" and
  turns its fullscreen UI (mouse clicks) off in every session of that daemon, the host's own app
  included.
- Not with a separate data dir (`MENINX_DATA_DIR`: tests, a second instance) unless
  `MENINX_INSTALL_DIR` gives it its own install dir too (`install::enabled`).
- Same layout on every OS (a file in the home folder, no registry, no `PATH`: non-interactive
  SSH does not read the shell's rc files on every system, and `App Paths` is for the Windows
  shell only). On Windows the file is in the OEM code page: `cmd.exe`'s `for /f` reads it so,
  also after `chcp 65001` (seen 2026-11-30: a UTF-8 `C:\Users\사용자\...` came out broken).

## On the host

- The default server command (`meninx_client::transport::DEFAULT_REMOTE_COMMAND`, used when an
  entry has no server command) runs, through `sh`: the file `server-path` names, else the old
  single file `~/.meninx/bin/meninx-server`, else `meninx-server` on `PATH`.
- Everything runs over the entry's own connection (`RemoteExec`, `docs/connections.md`; for SSH the same options and the app's questions, `docs/ssh-askpass.md`;
  `MENINX_SSH_CONFIG=<file>` adds `-F <file>`), as `sh -c '...'` so the login shell does not
  matter:
  - **probe**: `uname -sm`; the server the command would run: its `--version` and `cksum`
    (POSIX, present everywhere), or `none`.
  - **install**: the build on stdin -> `bin/<id>/meninx-server.new`, `chmod 755`, `mv -f`,
    `register`, `--version`.
  - **restart**: `kill` the pid in `${XDG_DATA_HOME:-~/.local/share}/meninx/meninx-server.pid`
    (the daemon's default data dir); the next connection starts the named server.

## Windows hosts (OpenSSH)

- Found when the POSIX probe fails (no `sh`; or a MinGW / MSYS / Cygwin `sh`): a PowerShell probe
  (`-EncodedCommand`, so neither `cmd.exe` nor a PowerShell login shell touches the quotes):
  `PROCESSOR_ARCHITECTURE`, the named server's (`server-path`, read in the OEM code page; else
  the old `bin\meninx-server.exe`) `--version` and SHA-256 (`Get-FileHash`).
- The build is the app's own `meninx-server.exe` (same build as the app; `windows-<arch>` of the
  app only), installed to `%USERPROFILE%\.meninx\bin\<id>\meninx-server.exe`: sent as base64
  lines to `findstr "^" > %TEMP%\meninx-server.b64` (PowerShell, given a large stdin over Windows
  OpenSSH, never sees its end: 64 KiB already hung, 2026-11-30), then decoded by PowerShell
  (kept when that folder has it already), `register`, `--version`.
- Server command: `WINDOWS_SERVER_COMMAND`, for `cmd.exe`, OpenSSH's default shell:
  `if exist "%USERPROFILE%\.meninx\server-path" (for /f "usebackq delims=" %p in (...) do @"%p" --stdio) else "%USERPROFILE%\.meninx\bin\meninx-server.exe" --stdio`.
  It is not saved: the dialog's check marks the entry `windows` (`ServerPref`) when the probe
  finds a Windows host, and an entry with an empty command runs this one on such a host
  (`connections::server_command`). The 서버 명령 field under 고급 stays empty ("empty: the
  host's newest server"); it is for a command of the user's own (a host whose login shell is
  PowerShell, a test daemon with its own `MENINX_DATA_DIR`). Entries that saved
  `WINDOWS_SERVER_COMMAND` or the older `WINDOWS_SERVER_COMMAND_V1` become `windows` with an
  empty command when the app starts (`UiState::migrate_servers`).
- Restart: `Stop-Process` of the pid in `%APPDATA%\meninx\meninx\data\meninx-server.pid`.
- The server shares the host's data dir with a Meninx app there: one daemon per data dir, so a
  daemon the host's own app started serves the connection (same protocol required; 업데이트 of
  an incompatible older one restarts it and stops its sessions).
- The daemon's pipe names its own DACL (`meninx-server/src/pipe_acl.rs`: SYSTEM and the user's SID,
  Medium label). Before, it took the creating token's default DACL: a daemon a relay started over SSH
  as an administrator runs with the elevated token (High, default DACL Administrators + SYSTEM), so
  the host's own app (filtered token, Medium) got os error 5 both connecting and starting its own
  daemon, and could not reach Local until that daemon ended (seen 2026-11-30).
- Checked 2026-11-30 against a Windows 11 PC over Tailscale (`사용자@jh-pc`), whose own Meninx
  daemon (protocol 23) was running: install, connect, show, update (`MENINX_APP_TEST_REMOTE_WINDOWS=1`).
  Not checked: a daemon started through SSH (whether it outlives the SSH session).

## The dialog's check (연결 테스트)

Probe, then a throwaway connection:

| Found | Shown | Action |
|---|---|---|
| connected, same build, a newer one, or nothing to compare with | 연결됨 · server version | — |
| nothing installed, nothing answered | 이 서버에 Meninx 서버가 없어요 | 설치 (when the app has a build for the platform; else "no build for <platform>") |
| an older build, connects | 더 오래된 빌드가 설치돼 있어요 | 업데이트: installs beside it and names it; the running daemon keeps going until it is idle |
| an older build, `proto-version` | 이 앱과 맞지 않아요 | 업데이트: installs, names it and restarts the daemon (its sessions stop) |
| an installed build not older than the app's, `proto-version` from an older daemon (its `server` protocol is lower: it started before the install / `register` and keeps running) | 설치된 서버는 최신인데, 실행 중인 서버가 예전 빌드예요 | 다시 시작: restarts the daemon (its sessions stop); the next connection starts the named build |
| the same, right after 다시 시작 (Windows host) | 다시 시작하자마자 예전 서버가 다시 떴어요 … 그 앱을 닫으면 설치된 서버로 바뀌어요 | 그 PC의 Meninx 닫기: closes this user's `meninx.exe` in the folder of the running daemon's program (it restarts its own older server at once: a build before `server-path`, seen 2026-11-30), ends the daemon, checks again (`remote_install::stop_app`) |
| the same, right after 다시 시작 (other hosts) | … 그 호스트의 Meninx를 업데이트해 주세요 | — |
| a newer build, `proto-version` from a newer daemon | 이 서버는 더 새 빌드를 쓰고 있어요 | — (update this app) |
| `ssh` failed (exit 255) | ssh's own message (host, refused, authentication) | — |

"Older" compares the build stamps (`BuildId`); with `MENINX_REMOTE_SERVERS` (builds of unknown
stamp) another file counts as older. An entry with its own server command is the user's: only
the connection is checked.
ssh's questions on the way (key passphrase, password, unknown host key) open their own dialog
over this one (`docs/ssh-askpass.md`); a cancelled one ends the check as `ssh` failed.
Install / update run the check again at the end.

## Not done

- macOS hosts (no build); Windows on ARM hosts (no build unless the app is one).
- Agent CLIs on the host (`claude`, `codex`, `git`): not checked yet.
