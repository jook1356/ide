# Installing the server on a remote server

Status: implemented (2026-11-28; checked against sshd in WSL Ubuntu 22.04, x86_64: app script `MENINX_APP_SCRIPT_ONLY=servers` with `MENINX_APP_TEST_REMOTE`; 2026-11-29 also over the WSL connection). Code: `meninx-client/src/remote_install.rs` (probe, install,
restart, POSIX `cksum`), `meninx-app/src/server_menu.rs` (the server dialog's check and
설치 / 업데이트), `crates/xtask` (the bundled builds). See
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

## On the host

- Installed to `~/.meninx/bin/meninx-server` (no root, no `PATH` change). The default SSH
  command (`meninx_client::transport::DEFAULT_REMOTE_COMMAND`, used when an entry has no server
  command) runs it through `sh`, else `meninx-server` on `PATH`.
- Everything runs over the entry's own connection (`RemoteExec`, `docs/connections.md`; for SSH the same options and the app's questions, `docs/ssh-askpass.md`;
  `MENINX_SSH_CONFIG=<file>` adds `-F <file>`), as `sh -c '...'` so the login shell does not
  matter:
  - **probe**: `uname -sm`; the installed server's `--version` and `cksum` (POSIX, present
    everywhere), or `none`.
  - **install**: the build on stdin -> `meninx-server.new`, `chmod 755`, `mv -f` over the old
    one (a running daemon keeps its file), `--version`.
  - **restart**: `kill` the pid in `${XDG_DATA_HOME:-~/.local/share}/meninx/meninx-server.pid`
    (the daemon's default data dir); the next connection starts the installed server.

## Windows hosts (OpenSSH)

- Found when the POSIX probe fails (no `sh`; or a MinGW / MSYS / Cygwin `sh`): a PowerShell probe
  (`-EncodedCommand`, so neither `cmd.exe` nor a PowerShell login shell touches the quotes):
  `PROCESSOR_ARCHITECTURE`, the installed server's `--version` and SHA-256 (`Get-FileHash`).
- The build is the app's own `meninx-server.exe` (same build as the app; `windows-<arch>` of the
  app only), installed to `%USERPROFILE%.meninxinmeninx-server.exe`: sent as base64 lines
  to `findstr "^" > %TEMP%meninx-server.b64` (PowerShell, given a large stdin over Windows
  OpenSSH, never sees its end: 64 KiB already hung, 2026-11-30), then decoded by PowerShell to a
  `.<ticks>.new` file; the old exe is renamed aside (a running exe cannot be replaced).
- Server command: `WINDOWS_SERVER_COMMAND` (`%USERPROFILE%.meninxinmeninx-server.exe --stdio`,
  for `cmd.exe`, OpenSSH's default shell): the dialog fills it in under 고급 when a Windows host
  is found and the field is empty; the entry keeps it. A host whose login shell is PowerShell
  needs its own command.
- Restart: `Stop-Process` of the pid in `%APPDATA%meninxmeninxdatameninx-server.pid`.
- The server shares the host's data dir with a Meninx app there: one daemon per data dir, so a
  daemon the host's own app started serves the connection (same protocol required; 업데이트 of
  an incompatible one restarts it and stops its sessions).
- Checked 2026-11-30 against a Windows 11 PC over Tailscale (`사용자@jh-pc`), whose own Meninx
  daemon (protocol 23) was running: install, connect, show, update (`MENINX_APP_TEST_REMOTE_WINDOWS=1`).
  Not checked: a daemon started through SSH (whether it outlives the SSH session).

## The dialog's check (연결 테스트)

Probe, then a throwaway connection:

| Found | Shown | Action |
|---|---|---|
| connected, same build (or nothing to compare with) | 연결됨 · server version | — |
| nothing installed, nothing answered | 이 서버에 Meninx 서버가 없어요 | 설치 (when the app has a build for the platform; else "no build for <platform>") |
| another build, connects | 다른 빌드가 설치돼 있어요 | 업데이트: replaces the file; the running daemon keeps going until it is idle |
| another build, `proto-version` | 이 앱과 맞지 않아요 | 업데이트: replaces the file and restarts the daemon (its sessions stop) |
| `ssh` failed (exit 255) | ssh's own message (host, refused, authentication) | — |

An entry with its own server command is the user's: only the connection is checked.
ssh's questions on the way (key passphrase, password, unknown host key) open their own dialog
over this one (`docs/ssh-askpass.md`); a cancelled one ends the check as `ssh` failed.
Install / update run the check again at the end.

## Not done

- macOS hosts (no build); Windows on ARM hosts (no build unless the app is one).
- Agent CLIs on the host (`claude`, `codex`, `git`): not checked yet.
