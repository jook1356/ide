# Files through a command prefix (via)

Status: phase 1 implemented (2026-12-09; no protocol change, still 38). Wired to the agent tools of
원격(SSH) sessions only (`meninx_remote_*` with `via`, `meninx_remote_containers`). Code:
`meninx-server/src/via/` (`mod.rs` prefix, runners, script, replies; `process.rs` running one
process; `detect.rs` containers), `service/remote_tools.rs` (tools, approval, audit),
`remote/mod.rs` (`Remote::run_line`, the SSH runner's transport).

## Why

A folder the login account may not read: e.g. on 192.168.1.248 `~/smart-workspace/hermes-248/state`
belongs to a container's user (uid 10000, mode 0700), so SFTP as `mzcadm` is refused
(`fs-permission-owner`). The container `sw-hermes-gateway` mounts it as `/opt/data`; going
through `docker exec -u 10000:10000 …` reaches it with the container user's own permissions.

## Model: runner + prefix

- **Runner**: where processes start.
  - `Runner::Local`: the Meninx server's own machine; the prefix's first word is the program,
    started directly (no shell in between), also on Windows (`wsl -e`, `wsl -d <distro> -e`,
    Docker Desktop's `docker exec`). A local runner always has a prefix: plain local files stay
    with `fsops`.
  - `Runner::Ssh { remote, host }`: an SSH host through `crate::remote::Remote::run_line`
    (`ssh -T -- <host> <line>`: `~/.ssh/config`, keys and the daemon's askpass answers as for
    SFTP, `docs/ssh-workspace.md`). The words are quoted again for the login shell.
- **Prefix** (`via`, `Prefix::parse`): a command and its arguments, POSIX quoting (`'…'`, `"…"`,
  `\`). No `;`, `&`, `|`, redirections, `$`, backquotes or control characters (quoted inside an
  argument they are fine, except `$` / backquotes in double quotes): the words are passed as
  they are, so what the user approves is exactly what runs, on both runners. Examples:
  `docker exec -i -u hermes sw-hermes-gateway`, `podman exec -i box`,
  `kubectl exec -i -n ns pod --`, `sudo -n -u hermes`.
- The core code does not know what a prefix is; docker / podman are known only to the
  detection helper.

Every operation runs `<prefix…> sh -c <script> meninx-via <op> <args…>` (`via::SCRIPT`):

| Op | Args | Reply (stdout after the marker line `MENINX-VIA 1`) |
|---|---|---|
| `stat` | path | `OK <d/f/l/o> <size> <mtime>` |
| `list` | folder | `OK`, then NUL-ended `<kind> <size> <mtime> <name>` records (any name, also with newlines) |
| `read` | path, max | `OK <size> <rev>`, then the bytes (`head -c max` past it) |
| `write` | path, parent, expected rev (`""` must not exist, `*` any) | `OK <rev>`; content on **stdin** |
| `delete` | path, recursive `0/1` | `OK` |
| `rename` | from, to, parent of to | `OK` (an existing target: `ERR exists`) |
| `mkdir` | path | `OK` (parents made) |

Errors: `ERR <kind> <message>` → `fs-not-found` / `fs-permission` / `fs-is-a-dir` / `fs-exists`
/ `fs-dir-not-empty` / `fs-conflict` (`actual` = the current rev) / `fs-io`. The script sets
`LC_ALL=C` and classifies tool messages; it uses only `test`, `wc`, `stat -c %Y` or `date -r`,
`cat`, `head -c`, `cp -p`, `mv`, `rm`, `mkdir -p`, `readlink -f`, `ls -d` (for an error's
message) and `sha256sum` or `cksum`: GNU coreutils and busybox both serve (tested on both).

- **No marker** = the shell never ran. stderr naming `sh` as not found (`exec: "sh":
  executable file not found`, `` `sh` not found``, `sudo: sh: command not found`, `env: 'sh': No
  such file`) → `via-no-shell` ("셸이 없어 열 수 없어요", e.g. a distroless image); anything else
  → `via-failed` with the prefix's last stderr lines (no such container, no permission on the
  docker socket, …). An invalid prefix: `via-invalid`.
- **exec**: `sh -c 'printf marker >&2; [cd -- "$1"]; eval "$2"' meninx-via <cwd or ""> <command>`:
  the marker is taken out of stderr; without `cwd` the command runs where the prefix starts
  (a container's workdir), since the session's remote folder may not exist behind the prefix.
- **Content** travels only on stdin / stdout, never on a command line: quotes, `$`, NUL bytes
  are safe.

## Revs

Content-based, computed behind the prefix: `h<sha256>` (`sha256sum`), else `k<crc>-<size>`
(`cksum`), else `m<size>-<mtime>`. Same meaning as SFTP's `s<size>-<mtime>`: `read` gives it,
`write` / `edit` with it are refused (`fs-conflict`) when the file changed since; no rev = the file
must not exist yet. Unlike SFTP's, two writes of the same size within one second are told apart,
and an unchanged content keeps its rev. The rev is taken before the bytes are sent, so a change
in between can only cause a needless conflict, never a lost one.

## Writes keep permissions

`write` checks the rev, makes missing parent folders, copies the old file to a temporary file
beside it with `cp -p` (mode, and owner where allowed), writes stdin into it and `mv`s it over the
file. A file through a link is written at the link's target (`readlink -f`). When the folder is not
writable but the file is, it is written in place. Meninx never runs `chmod`, `chown`, `setfacl` or
anything that changes permissions: the prefix's user's permissions decide, and a refusal is an
`fs-permission` error.

## Agent tools (원격(SSH) sessions)

- `meninx_remote_list / read / write / edit / exec` take an optional `via`. Without it nothing
  changed (SFTP, `ssh … cd <cwd>`). With it the paths are the ones behind the prefix (relative
  paths still join the session's remote folder: use absolute container paths); `read` refuses
  files over 8 MiB and binary files as before.
- `meninx_remote_containers {path?}` (default: the remote folder): runs on the host for docker
  and podman: `ps` names, then `inspect` of `.Name`, `.Config.Image`, `.Config.User` and `.Mounts`
  only (never `Env`). Answers JSON: `runtimes` (`ok` / `missing` / `error` + message),
  `containers` (mounts: source, destination, rw), `path` (resolved with `readlink -f`), `owner`
  (`uid:gid`), `matches` (container, container path through the deepest mount, `rw`, suggested
  `via` = `<runtime> exec -i -u <owner uid:gid> <name>`, else the container's user, else none) and
  `reason` when nothing was found (no runtime, no permission on its socket, no running
  containers, nothing mounts the path).
- The session guidance (`workspace::ssh_guidance`) has a line about `via` and the detection
  tool and tells the agent never to change permissions to get around a refusal.

## Approval and audit

- `write`, `edit` and `exec` with `via` ask the user once (`docs/approvals.md`): capability
  `remote.via`, requester the session, target `<host> · <prefix>` (each prefix asked on its own);
  the question names the host, the prefix and the first change. 이 세션 동안 covers every later
  change and command through that prefix in that session. Reads (`list`, `read`) and detection
  are not asked, like SFTP reads.
- Audited: `remote.via.write` / `remote.via.edit` / `remote.via.exec` with `<session> <host> ·
  <prefix> <path>` (exec: `<cwd or -> <command>`); never the content.

## Tests

- `cargo test -p meninx-server --lib via`: prefix parsing and quoting, command lines, replies,
  listings, no-shell classification, detection parsing and path mapping; the local runner runs
  every operation (write with quotes / NUL, conflicts, mode kept, no temp file left, hidden and odd
  names, links, errors, mkdir / rename / delete, exec with cwd / exit code / time limit) through
  `wsl -e` (GNU, Ubuntu) and `wsl -d docker-desktop -e` (busybox), the `cksum` rev without
  `sha256sum` (a busybox `PATH` of its own) and a prefix with no `sh`; skipped when WSL is
  missing (`MENINX_VIA_TEST_PREFIX=<prefix>` picks another; elsewhere `env`).
- `tests/agents_e2e.rs`: an invalid `via` is refused, a `via` exec asks first (no app: refused
  before ssh).
- Real host, opt-in: `MENINX_SSH_TEST_HOST=<host> [MENINX_SSH_TEST_DATA_DIR=<a Meninx data
  folder whose saved SSH passwords answer>] [MENINX_VIA_TEST_READ=<host path>] cargo test -p
  meninx-server --test ssh_remote via_on_a_real_host -- --ignored`: every operation in a scratch
  `alpine` container of its own (`docker run --rm -d`, removed at the end and checked gone),
  another user's refusal, no shell, a missing container, detection; with `MENINX_VIA_TEST_READ`
  the path is mapped to its container and listed / read there, **read only**. Passed 2026-12-09
  against 192.168.1.248 (`mzcadm`, docker group): `~/smart-workspace/hermes-248/state` →
  the `sw-hermes-gateway` service container's `/opt/data`, owner `10000:10000`, via
  `docker exec -i -u 10000:10000 <task container>` (75 entries listed, one file read).

## Next

- Phase 2: the explorer of 원격(SSH) sessions opens a folder through a prefix ("이 폴더를
  컨테이너 안에서 열기"), a Containers tree in the remote explorer; then the **local** runner in
  the explorer of local sessions and of sessions on other servers (`docs/multi-server.md`), e.g.
  `wsl -e` or Docker Desktop's containers on this PC. The operations already take a runner and a
  prefix, so this is UI and request plumbing (`fs.*` with a via target).
- Not planned here: asking for a sudo password (`sudo -n` only), masking sensitive files,
  kubectl detection, `delete` / `rename` / `mkdir` as agent tools (the agent uses `exec` with the
  same `via`).
- Swarm service containers have generated names (`<service>.<slot>.<task id>`): a suggested `via`
  stops working when the task is replaced; detection must be asked again then.
