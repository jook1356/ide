# Work targets: mixing worktrees, original repositories, folders and SSH

A session no longer has one 작업 방식. It always has its own session folder (`workspaces/<id>`, the
agent's cwd: guidance, skills, outputs) and any mix of **work targets**:

| Kind | Stored in | What the session does there |
|---|---|---|
| 워크트리 (worktree) | `Session::worktrees` | a git worktree of a registered repo in the session folder, on `meninx/<id>` |
| 원본 레포 (original) | `Session::worktrees` with `original: true` | the registered repo's own checkout, in place, on whatever branch is checked out |
| 지정 경로 (folder) | `Session::work_paths`: `WorkPath::Dir` / `WorkPath::Pc` | a folder on the server's machine, or every drive (이 PC) |
| 원격(SSH) | `Session::work_paths`: `WorkPath::Ssh { host, path, via: None }` | a folder on an SSH host, over SFTP (`docs/ssh-workspace.md`) |
| 컨테이너 (container) | `Session::work_paths`: `WorkPath::Ssh { host, path, via: Some(prefix) }` | a folder behind a command prefix on an SSH host (`docs/via.md`) |

No target at all is 없음: the session works in its session folder only (`Session::folder_only`).

Every kind can be combined with every other (a worktree and an original repo, a worktree and an SSH
folder, several SSH folders on one or more hosts...). A repo is a target one way only: a worktree
*or* an original (`repo-already-attached` otherwise).

## Model (`meninx-core`)

- `SessionMode::Workspace` is the mode of every session made now. `SessionMode::Path` and an
  original-repo session in its own folder are only read from stored sessions: `SessionStore::open`
  turns them into workspace sessions (`Session::mix_targets`): a 지정 경로 session's `work_path`
  moves to `work_paths`, an original-repo session's repos get `original: true`. Original-repo
  sessions made before original repos got a session folder (`root` = the repo) stay as they were.
  The store is written back in the new form.
- `NewSession { repos, originals, work_paths, .. }` (`create_session`); `add_work_path`,
  `attach_original`, `attach_repo` / `attach_repo_pending` add to a session; `detach_repo` takes an
  original repo off the list without touching it.
- `Session::work_dirs()` (local folders, every drive for 이 PC), `remotes()` / `remote()` (the
  first) / `remote_by_key()`, `git_work_dirs()`, `own_worktrees()` (not originals).
- Deleting a session removes its worktrees (and their branches when asked) and its folder; original
  repos and folders are never touched. A session without worktrees always loses its folder.

## Protocol 43

- `NewSession`: `repos` (worktrees), `originals`, `work_paths` (replace `original` / `work_path`).
- `SessionInfo::repos` lists every target, each with `kind` (`TargetKind::Worktree`, `Original`,
  `Dir`, `Remote`, `SessionFolder`) and, for remote folders, `remote`. Order: worktrees and
  originals, folders, remote folders. A session with no target lists its own folder
  (`SessionFolder`) so the explorer can browse it. Keys: repo id; `work_dir_key` of a folder;
  `RemoteTarget::key` of a remote folder (with the prefix in it, so a host's folder and a
  container's same path differ).
- `SessionInfo::git_target(key)`: Changes, History, the commit footer and scripts are shown and the
  target is watched only for git targets (repos, folders that are a git root).
- `SessionInfo::remote` is the first remote folder (the remote tools' default); `folder_only` is "no
  target".
- `session.add_targets { id, originals, work_paths }` adds original repos and folders to a
  workspace session (what it has already is skipped; nothing is ever removed); worktrees are still
  `session.attach_repo`. A repo that is a worktree cannot become an original and the other way round
  (`repo-already-attached`). Shared children follow their parent's targets and cannot add their
  own (`shared-child-repos`).

## Bridge

- `meninx_session` lists `repositories` (worktrees and originals, an original marked
  `"original": true`), `work_folders`, `remote_folders` (with `via` for a container) and, for a
  session without targets, a `note`.
- `meninx_add_work_targets { targets: [{ kind: worktree|original|folder|ssh, ... }] }` adds targets
  to the calling session. Worktrees are added at once (in the background for a top-level session);
  original repos and folders are the user's own files, so the user is asked first (approval
  capability `session.targets`).

## Agents

- The guidance (`session_guidance`) is one document with a section per kind present: "Worktrees"
  (with "Worktrees being created"), "Original repositories", "Folders on this PC", "Folders on SSH
  hosts". The rules common to all come first.
- Worktrees inside the session folder need nothing; original repos and local folders are passed to
  the CLI as outside dirs.
- The remote tools (`meninx_remote_*`) act on the first remote folder by default; `host` (and `via`
  when one host has several folders) picks another. A `via` that is one of the session's folders'
  prefixes is used without asking; any other prefix is asked once (`remote.via`).
  `meninx_explorer_open_via` takes `host` too.

## Families

Every workspace session can have children. A shared child works in its parent's folder and targets.
A separate child gets its own folder, one worktree per picked worktree repo of the parent (branched
from the parent's branch) and the parent's original repos and folders as they are (they cannot be
branched); picking an original repo for it is `repo-not-in-parent`.

## Still to do (later steps of this feature)

- New-session dialog: one 작업 대상 선택 picker (repos with 워크트리/원본 radios and branches, SSH hosts
  with containers, local folders) instead of the 작업 방식 chips.
- Session settings: the same picker in add-only mode (over `session.add_targets` and
  `session.attach_repo`).
- Profile settings: default targets instead of one default 작업 방식.
- Side panel: the target dropdown above the 변경 사항 · 히스토리 · 탐색기 tabs.
- SSH: adding a host (address, password, fingerprint) and listing a host's containers.
