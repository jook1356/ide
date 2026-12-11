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

## App

- **New-session dialog** (`view.rs`, `NewForm.pick`: a `TargetPickForm` of purpose
  `TpFor::New`): two columns, at most 85 % of the window tall (`ServerApp::win_h`). Left: agent,
  account, profile, title, then **고른 대상 N** (`tp_picked_list`): one entry per target, a
  colored kind icon (worktree blue, original amber, SSH teal, local purple), its name and, faint
  under it, what it is; a click shows it in the tree (`TpMsg::Reveal`: opens the way down,
  highlights it, scrolls there), ✕ takes it out, 트리에서 보기 / 모두 보기 is 고른 것만. Right:
  작업 대상 and the tree (`tp_tree`). Under both: 기준 브랜치 최신화 (off and dimmed without a
  worktree; its tooltip says what it does), 취소, 만들기. The profile's default targets fill
  it when the dialog opens and when the profile changes (`work_path_ui.rs` `default_targets_for`).
- **The tree** (`target_pick.rs`; the same in the dialog and in the picker): a search / path
  input, jump buttons and 고른 것만, then three foldable sections. Every row (sections included)
  is highlighted on a click and opens or closes on a double click (`TpMsg::Select` /
  `Activate`).
  - 레포: each registered repository is a row; its checkbox means a worktree from the default
    base and a closed row sums up the choice (`워크트리 ← main`, `원본 레포`). Opened: 원본 레포,
    a line, then the branches (the default first, marked 기본; the first 10, then 브랜치 N개 더
    보기), each with a checkbox (a worktree from that branch); one per repository. The search
    matches branch names too and then lists only those branches.
  - 원격(SSH): the hosts of `~/.ssh/config`, recent and typed ones; a host's checkbox means its
    home folder; opened, its containers, a line, its folders. A host whose listing failed shows
    접속 실패 (red) instead of a checkbox and, opened, only the error with 비밀번호 입력…, which
    opens ＋ 새 호스트 추가… for it with the password input focused.
  - 로컬(이 PC): 이 PC 전체, the home folder and each drive, as folder trees.
  - A folder (host, container, drive) above a chosen one shows a partly checked box (–). A
    folder under a chosen one is checked and locked (상위 폴더에 포함됨); a folder that is a
    registered repository is chosen as one (레포에서 고르기). A path typed and Enter opens the
    tree down to it and scrolls there (`user@host:/path` for a host).
  - 고른 것만 lists only the way down to each chosen target (a repository with only its chosen
    child), opened; nothing chosen says so.
- **작업 대상 선택 picker** (`Modal::TargetPick`, `target_pick_card`): the tree in a dialog of
  its own, for the profile page and session settings, at most 85 % of the window tall with the
  tree scrolling inside; the chosen count, 취소, 선택.
- **Session settings**: 작업 대상 추가… opens the same picker in add mode: what the session has
  is checked and locked (세션에 있음); 선택 calls `session.add_targets`, then
  `session.attach_repo` (in the background) for each worktree.
- **Side panel** (`target_bar.rs`): above the 변경 사항 · 히스토리 · 탐색기 tabs, a dropdown of
  the session's targets by kind, the folders entered behind a command prefix, 세션 폴더
  (`SessionInfo.root_key`) and 작업 대상 추가…, beside ⚙. A target that is not a git work tree
  shows only 탐색기. Under the dropdown, always (the tabs never move when the target changes),
  the **place row** (`target_bar.rs::place_bar`): a git target's branch dropdown (branches only;
  the repository is picked above), a folder's machine (이 PC, or the server's name) · the server's OS account with 경로 복사 (the path itself is the dropdown's), an SSH folder's host · user
  (and its prefix), or an entered root's container · runner (runner, prefix, user and folder in the tooltip of an ⓘ icon); on its
  right 들어가기 (the package icon), or 나가기 (an icon) for an entered root.

## Adding a host

The picker's 원격(SSH) section ends with **＋ 새 호스트 추가…**: an inline box with 호스트 (`user@host`,
`user@host:2222` or a `Host` of `~/.ssh/config`) and 비밀번호 on rows of their own, 이 서버에
비밀번호 저장, then a note on the left and 연결 on the right.

1. 연결 gives the server the password first, when one was typed (`ssh_secret.set` with 저장, else
   `ssh_secret.keep`, under `ssh <host>`; ssh sends it to the host only after the host key was
   checked), then asks `ssh.host_key`.
2. `ssh.host_key` (`meninx-server/src/remote/hostkey.rs`): `ssh -G` says the address
   (`HostKeyAlias` or the host name, `[name]:port` unless 22) and the `known_hosts` files;
   `ssh-keygen -F` whether one knows it. Unknown: one `ssh` with a scratch `UserKnownHostsFile`,
   `StrictHostKeyChecking=accept-new` and `PreferredAuthentications=none` records the key it is
   offered without logging in (ssh's config counts: `ProxyJump`, algorithms; `ssh-keyscan` was
   dropped because Windows OpenSSH's cannot speak every key exchange), and the answer carries each
   key's type and `SHA256:` fingerprint.
3. A host met for the first time shows the fingerprints in the box (amber) and 신뢰하고 연결:
   `ssh.trust_host { host, fingerprints }` asks again and appends only the keys whose fingerprints
   were shown to the first user `known_hosts` file (`ssh-host-key-changed` when none match;
   audited `ssh.trust_host`).
4. The host is then listed after the known ones and opened: its folders (`remote.browse`), its
   home folder and its containers. A login that fails shows under it (`ssh-auth`).

A path typed in the input as `user@host:/path` + Enter adds the host the same way, without the
box (no password, no key check: a new key fails with `ssh-host-key`).

## Containers

An opened host first lists **컨테이너 N** (then a line and its folders) (`via.detect` with the host's runner: docker / podman
containers). Opened, each container is a row whose checkbox means its `/` and whose folders are
listed behind its suggested prefix (`via.browse { runner, prefix, dir }`, protocol 43: the
sub-folders behind a prefix without a session; hidden ones left out). ＋ 다른 컨테이너 (명령
입력)… takes any prefix (`kubectl exec -i pod --`, `sudo -n -u svc`), listed under the host
for this picker. A folder chosen there is `WorkPath::Ssh { host, path, via }`.

## Profile defaults

A profile's **기본 작업 대상** (profile page) is what the new-session dialog starts with, picked
with the same picker (`TpFor::Profile`: no base branches, a worktree uses its repository's
default base):

- `default_repos: Option<Vec<RepoId>>`: repositories as worktrees (`None` = every registered
  one, as before; registering a repository pins `None` to the ones registered before).
- `default_originals: Vec<RepoId>`: repositories in their own checkout (protocol 43).
- `default_work_paths: Vec<WorkPath>`: this PC, folders, SSH folders (with a container's prefix)
  (protocol 43; a folder the server does not have is dropped from the dialog when it opens).

Older profiles had one `default_mode` (with `default_path`, `default_ssh_host`,
`default_ssh_path`). `Configuration::migrate_work_mode` turns them into the fields above when the
profile is read (saved so with its next change): 지정 경로 → its folder (or this PC), 원격(SSH) →
the SSH folder, 없음 → nothing, 원본 레포 over saved repositories → those as originals. 원본 레포
over every repository stays `default_mode: original` (which repositories is known only when the
dialog opens); the app shows them all as originals, and saving from the page writes the new
fields and clears the old ones.
