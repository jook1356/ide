# Meninx self-update (빌드 후 재시작)

The footer's hammer icon (Hermes Desk's "Desk 빌드 후 재시작", `docs/desk-self-update.md` there)
pulls the repository, builds a new Meninx **while this one keeps running**, then on the user's click
restarts into it. The server (daemon) and its sessions stay: the new app attaches to it. If the
protocol changed, the user restarts the server (Settings) afterwards.

Agents never run the build output: a daemon copies its program once to
`<data>/bin/meninx-server-<version>-<commit>-<time>.exe` (`bridge::stable_exe`) and writes that path into the
sessions' hooks and MCP config. The build renames `release\meninx-server.exe` away for minutes; hooks that ran
it then failed (a turn's `Stop` was lost and the session showed 답변 중 after its answer). Copies of other
builds are removed when no process uses them.

## Parts

| Part | File | Role |
|---|---|---|
| Script | `scripts/meninx-update.ps1` (Windows), `scripts/meninx-update.sh` (Linux / macOS, POSIX sh) | pull, build, wait for the restart, swap, start, health wait, roll back |
| Script test | `scripts/meninx-update-test.sh` | the `.sh`'s phases with a fake repository, build and app (also run by CI) |
| App | `crates/meninx-app/src/self_update.rs` | availability, confirm dialog, start the script, poll the status file, quit on `swapping`, confirm `done` at startup, the footer. One run for the app (`Pc::update`), whichever server is shown: the shell polls the status file and quits (`shell.rs`), the dialog is the app's (`pc_dialogs.rs`) |

## Availability

Windows, Linux and macOS; the binary runs from `<target>/release`; the repository it was built from
(`CARGO_MANIFEST_DIR/../..`) has `.git`, `Cargo.toml` and this OS's script in `scripts/`. When that
checkout is gone (a worktree: the update's own `<target>-src`, a session's; seen 2026-12-03 as
"os error 3" on 빌드 후 재시작), the original repository recorded at build time
(`MENINX_REPO_ORIGIN`, the common git dir's parent, `crates/meninx-app/build.rs`) is used. A macOS app
bundle does not qualify yet (`docs/platforms.md`, macOS "Self-update").

## What is built

Always the **original repository's branch as merged**, never the files of a checkout: other
worktrees (Meninx sessions) share the original checkout's branch, so its files can lag behind it.

- Repository: the original one, found from the build path's common git dir
  (`git rev-parse --git-common-dir`), also when the binary was built in a worktree.
- Commit: after `git fetch origin`, `origin/<branch>` (the original checkout's branch, `main`),
  or the local branch when it is ahead of it (merged but not pushed). Without a remote: the local branch.
- Build checkout: `<target>-src` (e.g. `C:\t\meninx-src`), a detached worktree of the original
  repository set to that commit (`checkout --force --detach` + `clean -fd`); the original checkout
  is never touched. The last built commit is kept in `<data>\self-update\built-commit` (`from` of
  the next run).
- Everything hangs off the running app's folder `<target>\release` (`AppDir`): the build checkout
  `<target>-src`, the build's own cargo dir `<target>-build`, and the finished files go back into
  `AppDir`, where the app restarts.
- Cargo dir: `CARGO_TARGET_DIR=<target>-build`, used by nothing else. `<target>` itself may be the
  `CARGO_TARGET_DIR` every checkout on the PC builds in, and cargo judges freshness by file times,
  not by checkout: 2026-12-02 a PC first got a day-old app (an xtask compiled in the original
  checkout built that checkout's files), then a failed build (packages last built from a
  session's older branch were taken as fresh). The first build in `<target>-build` is a full one.
- xtask (`cargo app`) builds the workspace `cargo run` gives it (`CARGO_MANIFEST_DIR` at run time,
  `crates/xtask`), not the one it was compiled in.
- The build fails (`failed`, the running app unchanged) when a `Compiling <name> v<version>
  (<folder>)` line names a folder outside the build checkout.
- A PC whose app was built in the original checkout copies the update script from there
  (`self_update::repo_root`): until that checkout has these fixes, update it once (`git pull`)
  before 빌드 후 재시작.

## Files (`<data>\self-update\`)

`meninx-update.ps1` / `meninx-update.sh` (copied before each run: the pull may rewrite the repository's copy),
`status.json` (UTF-8 without BOM, written tmp + rename), `update.log`, `apply-request`.

## Phases (status.json `phase`)

| Phase | Meaning |
|---|---|
| `pulling` | `git fetch origin`, pick the commit, set the build checkout to it (see above). A failed fetch builds the local branch. |
| `building` | `cargo app` (`crates/xtask`: the app, its server and the Linux servers for SSH installs, `docs/remote-install.md`; those are left out with a warning when zig is missing) in the build checkout with the user's `PATH`, `CEF_PATH`, `WGPU_BACKEND` and `CARGO_TARGET_DIR=<target>-build`; the app folder is not touched while it builds. Then `meninx.exe` / `meninx-server.exe` and the `remote` folder in `AppDir` (the Linux servers, so they always match the app) are renamed to `*.<run>.old` (a running exe can be renamed, not overwritten) and the new ones are copied in from `<target>-build\release`. A failed build, or a failed copy (the old files move back), ends in `failed`. Copies, not cargo's hard links: before 2026-12-02 the build ran in `<target>` and the running app was a hard link of the linker's output, so the next link failed with LNK1104 unless that was renamed too. |
| `ready` | Built; the footer shows a purple restart icon. Clicking writes the run id to `apply-request`. If the app closes first: `done` with message `closed-before-restart` (the next start uses the new build). |
| `swapping` | The app that applied quits; the script waits for its pid (killed after 60 s) and starts the new `meninx.exe`. |
| `done` | Written by the new app at startup (`confirm_started`). |
| `rolledBack` | No `done` within 120 s or the new app exited: the new files (and `remote`) become `*.<run>.failed`, the old ones come back, the old app starts. |
| `failed` | A step before `ready` failed; the running app is unchanged. |

`*.old` / `*.failed` files (also those older runs left in `release\build\*\*\out\`) are removed at the next run (a file still in use, such as the old
server copy a running daemon runs from, is kept).

The script is started with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`
(like the daemon) so it outlives the app. On Linux / macOS: `/bin/sh <script>` with the same
arguments (`-RepoRoot <dir>` ...) in its own process group (`process_group(0)`, like the daemon).

### The POSIX script

`meninx-update.sh` follows the `.ps1` step for step (same phases, files, status fields and
timeouts). Where they differ:

- Fresh-login environment: Windows reads `Path`, `CEF_PATH` and `WGPU_BACKEND` from the registry;
  the `.sh` asks the login shell (`$SHELL -lc`, Bourne-style shells only) and adds `~/.cargo/bin`.
- Renaming before the build is kept, though a running binary could be replaced in place here, so
  both scripts leave the same files; leftovers are always removable (a running daemon keeps its
  inode).
- The new app is the script's child: "it exited" also counts a zombie (`ps -o stat=`).
- `status.json` is written with `printf` and a small JSON escaper (`\`, `"`, tab, CR, newline;
  other control bytes dropped); the health check matches the app's compact
  `"runId":"<run>"` and `"phase":"done"`.

The run is one notice in the notification centre (`NoticeKey::Update`, `docs/notifications.md`): its steps as a running notice
(the first step pops up as a toast, later steps replace the line quietly), "ready" with a Restart button, then the
result as a toast, once per run (remembered as `update_seen`). A start that fails is an error toast too. While a run
works the footer shows only a turning loader (the step as its tooltip), no text.
