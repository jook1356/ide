# Files through a command prefix (via)

Status: phase 1 (the agent tools of 원격(SSH) sessions: `meninx_remote_*` with `via`,
`meninx_remote_containers`) and phase 2 (the explorer: 들어가기, **protocol 39**; copies between
folders of any kind and attachments, **protocol 41**) implemented (2026-12-10). Code: `meninx-server/src/via/` (`mod.rs` prefix, runners, script, replies;
`process.rs` running one process; `detect.rs` containers and WSL; `fs.rs` a root's files),
`service/remote_tools.rs` (tools, approval, audit), `service/via_roots.rs` (roots, saved entries,
detection, `fs.*` of a root), `remote/mod.rs` (`Remote::run_line`, the SSH runner's transport),
`meninx-core/src/via.rs` (roots, saved entries), `meninx-app/src/via_ui.rs` (the UI).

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

## Explorer: 들어가기 (phase 2)

A folder behind a prefix is a **root** of a session's explorer. Protocol 39 (the handshake wants
the same version on both sides, so an older server is refused with `proto-version` as always).

- **Roots** (`meninx-core/src/via.rs` `ViaRoot {runner, prefix, path, name}`): kept on the
  session that owns the folder (`Session::via_roots`, in `sessions.json`), sent as
  `SessionInfo::via_roots` (`ViaRootInfo`: `key`, `name`, `runner`, `prefix`, `path`, `user` =
  the prefix's `-u` / `--user`), beside `repos` (git, the watcher and Changes never see them).
  A root's `key` (8 hex digits, a hash of runner + prefix + path) is used **as the repo** of the
  existing `fs.list / stat / read / write / create_file / create_dir / rename / delete`
  requests: no new file requests. The server answers them through `via::fs::ViaFs` (root-relative
  paths, `..` refused, errors name the root-relative path). `fs.write` checks the rev the file
  was read at (`fs-conflict`, the editor's conflict bar); `trash` deletes (there is no recycle
  bin behind a prefix: the confirm says so); `.git` is hidden in listings. Not for roots:
  `fs.watch`, `fs.copy`, search, git (`repo-not-attached`); the app does not ask for them.
- **Runner**: a 원격(SSH) session's roots run on its host (`ViaRunner::Ssh {host}`), any other
  session's on the server's own machine (`ViaRunner::Local`: `wsl -d Ubuntu -e`, Docker Desktop's
  `docker exec -i <name>`). The server accepts either for any session (a valid host).
- **`via.browse {runner, prefix, dir?}`** → `Browse`: the sub-folders behind a prefix without a
  session, for the target picker's containers (protocol 43, `docs/work-targets.md`).
- **Requests**: `via.root_add {session, runner, prefix, path, name?, save}` (the folder must be a
  folder behind the prefix; `save` also adds a saved entry) → the root; `via.root_remove
  {session, key}`; `via.detect {runner, path?}` → `ViaDetection {runtimes, targets, path, owner}`
  (phase 1's detection as data: targets holding the path first, with the path inside and a
  suggested prefix; on the local runner docker / podman are run directly, a Windows path is
  matched against Docker Desktop's mount sources, and WSL distributions are targets
  `wsl -d <name> -e` with the path as `/mnt/<drive>/…`); `via.entries` / `via.entries_set`.
- **Saved entries** (설정 → 서버 → 들어가기): `<data>/via-entries.json`, per server: `name`,
  `runner` (이 PC or an SSH host), `prefix`, `path` (default folder). At most 64; a prefix that
  does not parse or a relative folder is refused.
- **A 원격(SSH) session inside a prefix**: `WorkPath::Ssh {host, path, via}` (새 세션 → 원격(SSH)
  → 들어가기 (선택): 없음 (SFTP), the host's saved entries, + 접두어 입력). Its remote folder is
  then a folder behind the prefix: the explorer's own root goes through `ViaFs` instead of SFTP
  (`service/via_roots.rs` `remote_fs`), the session guidance says so, and the agent's
  `meninx_remote_*` tools **default `via` to that prefix** (`via: "-"` = the host itself, SFTP).
  The session's terminal still opens the host's login shell (no `cd`: the folder is not a host
  path).

App (`meninx-app/src/via_ui.rs`):

- Explorer header: a 들어가기 button (the package icon) opens the dialog: what was detected
  (containers; WSL distributions locally), the saved entries of that runner, the prefix, the
  folder inside, "이 서버의 들어가기에 저장". Entered roots are picked from the header's dropdown, styled
  like the `repo / branch` one: a 지정 경로 / 원격(SSH) session's folder header (or an entered
  root's) becomes a dropdown showing the root shown (its folder, or `name:/path` with the
  prefix's user as a badge) whose list has the session's folders, then each entered root with ✕
  to close it (the side panel's target dropdown, `target_bar.rs`). The place row under it shows
  an entered root's container and runner (runner, prefix, user and folder in an ⓘ icon's tooltip) with a 나가기 icon. Picking one
  shows its tree
  (탐색기 only: no 변경 사항 / 히스토리 / footer / scripts / search). Files open in the editor with
  a badge of the root beside the title; the subtitle is `name:/absolute/folder`.
- A folder that could not be listed is **one line** in the tree: a padlock (a refusal) or a
  warning sign, a few words (권한이 없어요. / 불러오지 못했어요.) and the text button 자세히
  (`meninx-views` `FileTree::set_error(dir, summary, denied)` / `TreeEvent::ErrorDetails`; the
  session's root itself: the same line in place of the tree). The whole error is kept in the
  app (`Detail::tree_errors`). 자세히 opens a popup (`Modal::ViaEnter`, `Stage::Details`): the
  path, and for SFTP's `fs-permission-owner` the owner (`uid:gid`), the mode and the login
  account. For the session's own SFTP folder the app asks `via.detect` for the path; only when a
  running container mounts it the popup has 컨테이너 안에서 열기, which turns **the same popup**
  into the choice (`Stage::Pick`): "<folder> 폴더를 어디서 열까요?", the containers that mount the
  path (name, the path inside, who the prefix runs as, 읽기 전용), the prefix to type instead
  (filled with the picked container's), "이 서버의 “들어가기”에 저장", 취소 / 열기.
  `ViaTarget.user` is that user: the server runs `id -un` behind each matching prefix (at most 6)
  and answers `name (uid)`, else the prefix's `-u` as written.
- **세션에 맡기기** (the popup of a refused folder and its choice screen; only in a session
  whose provider is an agent, hidden in a Shell session; offered whether containers were found
  or not): the popup closes and the session's agent gets a request through
  `session.send_prompt`, like the footer's requests: the folder, the SSH host or this PC, the
  prefix it is behind (an entered root), owner / mode / login account when the refusal named
  them, the containers found, and what to do (`via_ui.rs::ask_prompt`, strings `via-ask-*`; a
  unit test checks the text). The agent then opens the folder with the tool
  **`meninx_explorer_open_via {via, path, name?}`** (offered to every session; the prefix runs
  on the session's SSH host, else on the server's machine): it is `via.root_add`, but **asked
  first** (capability `explorer.via`, target `<host|local> · <prefix>`, action `<path>`;
  nothing runs through the prefix before the answer; refused: the call fails), and audited
  (`approval`, `explorer.via.open`, `via.root.add`). The 원격(SSH) guidance tells the agent the
  flow (`meninx_remote_containers` → list with the `via` → the tool) and to answer the user
  with the reason when no prefix works. No protocol change (tool, capability and prompt only).
- The agent shows a file of an entered root with `meninx_open_file {path, via}` (`docs/open-file.md`):
  only inside a root that is already open; it never enters one.
- Not there for entered roots: 파일 관리자에서 보기 and the git remote URL (a toast says so).

### Copy and paste, attachments (protocol 41)

- 복사 / 잘라내기 / 붙여넣기 work in every folder the explorer shows and **between** them: another
  session, repo or root, whether each is a local folder, a 원격(SSH) folder (SFTP) or a folder
  behind a prefix. The app remembers the entries (`ExploreClip`: session, repo, paths). Files of
  this machine (a local server's local folder) also go on the OS clipboard as before; entries
  of an SSH host or behind a prefix do not (not files of this PC): their paths are written as
  text, so that files copied in the file manager earlier do not win the next paste.
- `fs.copy_between { from_session, from_repo, from[], to_session, to_repo, to_dir, remove }`
  (`service/transfer.rs`): the daemon reads the source and writes the destination with what
  each folder is reached by (`fsops` / SFTP / the prefix's helper). Folders are copied with
  what is in them, parents first; links are not copied; a taken name gets ` copy`, ` copy 2`
  (as `fs.copy`); a folder is not copied into itself; `.git` is neither read nor written in a
  local folder. Everything is listed and counted **before** anything is written: at most 5000
  entries (`fs-copy-too-many`), 64 MiB a file (`fs-copy-too-large`), 512 MiB in all
  (`fs-copy-too-much`). A failure midway leaves what was copied so far. Answers `FsTransfer {
  paths, removed, kept, kept_error }`.
- 잘라내기 pasted in the same folder is a move (`fs.rename`, as before). Pasted anywhere else it
  is `remove: true`: each source is removed after its copy; one that cannot be removed (no
  write permission there) stays, and the app says "복사는 됐지만 원본 N개를 지우지 못했어요: …".
- `fs.copy` itself is unchanged (a local folder; files dropped from this PC) and is still
  `not-supported` for remote folders: pasting files of this PC's file manager into an SSH
  folder or behind a prefix says it cannot be done yet.
- 입력창에 첨부, a drop on the input, an open file's 첨부: a file of an entered root has no path
  the agent reads, so `attach.from { session, from_session, from_repo, path }` copies it to the
  session's attachments (`<data>/sessions/<id>/attachments/`, at most `ATTACH_MAX` = 50 MiB,
  `attach-too-large`; a folder: `fs-is-a-dir`) and that copy is attached. A 원격(SSH) session's
  own folder (also one made with 들어가기) keeps attaching the remote path: its agent reads and
  edits that path with the `meninx_remote_*` tools, and a copy would be edited in its place.
- Audit: `fs.copy_between <from> -> <to> (<n> entries, <bytes>)` for every copy; through a
  prefix also `via.fs.copy_in <session> <where> · <prefix> <path>` and, for a cut,
  `via.fs.delete …`; elsewhere `fs.delete`; `attach.from`.

### Download (protocol 41)

- The explorer's menu has **다운로드…** on entries that are not on this PC's disk: the app is
  connected to another Meninx server (`!target.local`), the folder is a 원격(SSH) session's, or
  it is a root behind a prefix. There it takes the place of "show in the file manager"; a local
  server's local folder keeps the file manager and the OS clipboard and has no 다운로드…
  (`FileTree::set_download`, `ServerApp::can_download`). The 열린 항목 menu follows the same
  test: for such a file it has no "show in the file manager" (and VS Code is off). Files, folders and several selected
  entries; an entry inside another selected one is not downloaded twice.
- A folder dialog of this PC (`rfd`, starting in the user's Downloads folder) asks where to. A
  name already there is never overwritten: `name (1).ext`, `name (2).ext`, ... (`download.rs`
  `free_name`).
- `fs.download_list { session, repo, paths }` answers every folder and file below the entries
  (folders first, links left out, at most 50 000) and, in `failed`, what could not be listed.
  `fs.download_read { session, repo, path, offset }` answers a piece of a file (at most
  `ATTACH_CHUNK`), its size and whether it ends there. A local file is read where asked (any
  size); a file over SFTP or behind a prefix is read whole once and kept by the daemon while
  its pieces are asked for, so it is limited to 64 MiB (`fs-copy-too-large`). No `tar`: the
  prefix's helper reads files one by one, which works wherever the helper does and lets one
  unreadable file fail without the rest.
- The app writes the folders and files (`create_new`, never over a file). One notice follows a
  download: files and bytes while it runs with 취소, then "파일 N개를 내려받았어요" with 폴더
  열기; what failed (no permission, gone, too large) is listed there with its reason and the
  rest is still downloaded. 취소 stops before the next piece and removes the unfinished file.
- Audit: `via.fs.download <session> <where> · <prefix> <path>` for each file read through a
  prefix, `fs.download` for the others; the path only, never the content.

## Approval and audit

- `write`, `edit` and `exec` with `via` ask the user once (`docs/approvals.md`): capability
  `remote.via`, requester the session, target `<host> · <prefix>` (each prefix asked on its own);
  the question names the host, the prefix and the first change. 이 세션 동안 covers every later
  change and command through that prefix in that session. Reads (`list`, `read`) and detection
  are not asked, like SFTP reads.
- Audited: `remote.via.write` / `remote.via.edit` / `remote.via.exec` with `<session> <host> ·
  <prefix> <path>` (exec: `<cwd or -> <command>`); never the content.
- A session created inside a prefix (`WorkPath::Ssh.via`): its **own** prefix is not asked (the
  user entered it when creating the session); it is still audited. Any other prefix is asked as
  above.
- The explorer (the user's own actions) asks nothing. Audited: `via.root.add` /
  `via.root.remove` (`<session> <this PC|host> · <prefix> <path>`), `via.fs.write` /
  `create_file` / `create_dir` / `rename` / `delete` (`… <absolute path>`, rename: `from -> to`),
  `via.entries.set` (the count); never the content.

## Tests

- `cargo test -p meninx-server --lib via`: prefix parsing and quoting, command lines, replies,
  listings, no-shell classification, detection parsing and path mapping; the local runner runs
  every operation (write with quotes / NUL, conflicts, mode kept, no temp file left, hidden and odd
  names, links, errors, mkdir / rename / delete, exec with cwd / exit code / time limit) through
  `wsl -e` (GNU, Ubuntu) and `wsl -d docker-desktop -e` (busybox), the `cksum` rev without
  `sha256sum` (a busybox `PATH` of its own) and a prefix with no `sh`; skipped when WSL is
  missing (`MENINX_VIA_TEST_PREFIX=<prefix>` picks another; elsewhere `env`).
- `tests/via_e2e.rs` (through `wsl -e` on Windows, skipped without WSL; `env` elsewhere): a root added to a local session,
  every `fs.*` request through its key (conflict, `..`, `.git` hidden, permanent delete), what
  is refused for roots, removal, saved entries (validation, duplicates, `save`), local detection.
- App script `MENINX_APP_SCRIPT_ONLY=via` (`script_via.rs`; prefix `MENINX_APP_TEST_VIA`, default
  `wsl -e`; needs a user `nobody` behind it): 설정's list (add, refused prefix, detection, delete
  confirm), the dialog (detected, a missing folder refused, a saved entry), a root's tree, open,
  save, a conflicting save, new file / folder, rename, permanent delete (each checked behind the
  prefix), a folder that may not be listed (its one line, 자세히's popup without and with
  containers holding it: the detection is injected, the choice in the same popup), a second
  root as `root` with 저장, ✕, 새 세션's chips, the 세션에 맡기기 button
  (shown / hidden by provider; nothing is sent), the `explorer.via` question, and copy / cut /
  paste (inside a root, root → session folder, a cut moved behind the prefix, a cut whose
  original stays, into another session; the entries are remembered without the OS clipboard)
  and 입력창에 첨부 of a file behind the prefix, and 다운로드… (the menu with and without it, a
  folder with a 40 MB file and a file into a folder of this PC, ` (1)` names, one entry that
  fails, 취소; the folder is given, no dialog; the 열린 항목 menu without the file manager). 119 checks
  passed 2026-12-10.
  `via_e2e.rs` `entries_are_copied_between_folders_of_any_kind`: local ↔ prefix, prefix ↔ prefix,
  session ↔ session, cuts (also refused), the limits, `attach.from`, the audit. The SFTP side of
  `fs.copy_between` has no automatic test (no fake host at this level).
  `via_e2e.rs` `a_root_behind_a_prefix_is_downloaded_byte_for_byte`: a file and a folder (sub-folders,
  a binary file of three pieces, an empty file, an empty folder, a link left out), a missing
  entry and a refused folder beside the rest, a local folder, the audit. `download.rs` unit
  test: names and places on this PC. `via_e2e.rs` `an_agent_opens_a_folder_in_the_explorer_only_when_allowed`: the tool
  refused and allowed, with the local runner.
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

- Not done in phase 2: a Containers tree in the remote explorer; watching a root (the tree
  refreshes when a folder is opened again or after the app's own changes); search, copy / paste
  and upload into a root; the blocked-folder button for local sessions (their folders are read by
  the server's own account) and for folders inside an entered root; a session's terminal opening
  inside the prefix.
- Not planned here: asking for a sudo password (`sudo -n` only), masking sensitive files,
  kubectl detection, `delete` / `rename` / `mkdir` as agent tools (the agent uses `exec` with the
  same `via`).
- Swarm service containers have generated names (`<service>.<slot>.<task id>`): a suggested `via`
  stops working when the task is replaced; detection must be asked again then.
