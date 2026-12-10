# Repositories and session workspaces

This mirrors Hermes Desk (`powered_ide`, read at commit 2028c9d). Each row names the Desk source,
what it does, and where Meninx does the same. Deviations are listed at the end.

## Desk behaviour -> Meninx

| Hermes Desk | Behaviour | Meninx |
|---|---|---|
| `src/main/workspace.ts` `Workspace` state (`workspace.json`: `repos`, `worktrees`, `sessions`) | One registry of repositories plus session workspaces and their worktrees | `meninx-core::registry::RepoStore` (`<data>/repos.json`) + per-session `Session::worktrees` / `Session::root` (`sessions.json`) |
| `Repo { id (8 hex), name (folder name), path (top level), baseBranch? }` | Registered repo | `meninx_core::RegisteredRepo { id, name, path, base_branch, created_at }` (`RepoId` = 8 hex) |
| `addRepo(path, init)`: `git rev-parse --show-toplevel`; missing folder -> "폴더가 없습니다"; a plain folder -> `NotGitRepoError` unless `init`; an already registered top level returns the existing entry | Register | `RepoStore::register(path, init)` (`folder-not-found`, `not-a-git-folder`) -> RPC `repo.register { path, init }` |
| `ws:pickRepo` (`src/main/index.ts`) + `initRepository()` (`workspace.ts`): a plain folder asks "Git 저장소가 아니에요" / "<path> 폴더가 Git 저장소가 아니에요. 초기화해서 추가할까요?" with the detail text, buttons 초기화하고 추가 / 취소; then `git init --initial-branch=main`, `git add --all` (.gitignore respected), `commit --allow-empty --no-verify -m "Initial commit"` (identity `-c user.name=Hermes Desk` only when none is configured); an existing `.git` is refused, a failure removes the new `.git` | git init of a plain folder | `meninx_core::base::init_repository` (same commands; fallback identity `meninx`); the 레포 page opens the same question (`Modal::InitRepo`) on `not-a-git-folder` and re-registers with `init: true` |
| `removeRepo(id)` (레포 page "등록 해제 (파일 유지)") | Unregister, files kept | `RepoStore::unregister` -> `repo.unregister { id }` (see deviations: refused while sessions use it) |
| `mainBranch(repo)`: `main`, else `master`, else origin's default (`origin/HEAD`), else the current branch; start from `origin/<name>` when the local branch is missing or only behind it | Automatic base branch | `meninx_core::base::main_branch` (same order and start-point rule) |
| `setRepoBaseBranch` + `configuredBase` + `ReposPage.tsx` `FixedBaseSettings` ("고정 브랜치": Select of `refs/heads/*` + `refs/remotes/*` from `ws:branches`, "자동 (기본 브랜치)" placeholder, "(로컬에 없음)", 자동 기본값으로 초기화 / 취소 / 저장; stored as the full ref, legacy short names upgraded on next use; saving a fixed branch drops the rule; no fetch) | Fixed base | `RepoStore::set_base_branch` / `base::configured_base` -> RPCs `repo.branches`, `repo.set_base_branch`; 레포 page card "기준 브랜치" (segmented 고정 브랜치 / 규칙으로 자동 선택) |
| `BaseBranchRule { remote, pattern, match? }` (`shared/baseBranchRule.ts`), `setRepoBaseBranchRule` / `previewBaseBranchRule`, `BaseBranchRuleSettings.tsx`: glob (`*` incl. `/`, `?`) + optional regex over `git ls-remote --heads <remote>` (60 s), highest version first (`compareVersions`: numeric parts, shorter wins on a prefix tie), saving checks the live remote (no match -> refused), `ruleResolved` = `refs/remotes/<remote>/<pick>`; every new worktree re-resolves and fetches the pick (`fetchRemoteBranch`, 120 s); no match / unreachable remote fails instead of using the previous release; changed picks are reported ("기준 브랜치가 규칙에 따라 바뀌었습니다") | Rule base | `meninx_core::base::{BaseBranchRule, apply_rule, compare_versions, resolve_rule, fetch_remote_branch}`, `RegisteredRepo::{base_branch_rule, rule_resolved}`; RPCs `repo.preview_base_rule`, `repo.set_base_rule`; `SessionCreated.base_changes` shown in the banner; the rule card shows 원격 / 후보 패턴 / 허용 형식, 현재 적용될 브랜치 with matched / excluded lists, 원격 다시 확인, 규칙 해제 / 취소 / 저장 |
| `createWorktree` base order: base picked for this session (origin's branch: fetched with 최신화, else `refs/remotes/origin/<pick>` must exist: "origin에 X 브랜치가 없습니다 (기준 브랜치 최신화를 켜 보세요)"), else the rule, else fixed / automatic | Base choice per worktree | `meninx_core::base::plan_base` (same order, same errors `origin-branch-missing`, `base-rule-no-match`) |
| `NewSessionModal` 기준 브랜치 per repo (`RepoBaseTable`: placeholder = repo default, choices = `ws:originBranches` = `refs/remotes/origin/*` as of the last fetch; only picks that differ from `repoDefaultBase` are sent) | Per-session base at creation | New-session dialog: a base pick list beside each checked repo (`repo.origin_branches`), `NewSession.bases` |
| `SessionWorkspace.bases` + `resolveBaseBranch(repo, wt, session)` (session's own base, else `repoDefaultBase` = rule pick / fixed setting, else the worktree's base); pinned for old sessions at start; `setSessionBase` (origin branch must exist: "(fetch 후 다시 시도하세요)"; null = back to the repo default; not rebased) from `SessionSettingsModal` "레포 · 기준 브랜치" | Session base override | `Session::bases` + `Session::base_of`; `pin_session_bases` at server start; `set_session_base` -> RPC `session.set_base`; session repos dialog: a base pick list per repo (also for repos being added: `session.attach_repo { base }`); `SessionRepo.base` and Changes' default compare base use the resolved base |
| 기준 브랜치 최신화 (`NewSessionModal` checkbox, on each time it opens; "원격 최신 커밋으로 생성합니다. 로컬 기준 브랜치는 변경하지 않으며, 가져오기 실패 시 해당 레포는 생성하지 않습니다."): `refreshedBase(start)`: remote = the ref's remote, or the local branch's upstream, else `origin`; `git fetch --no-tags --no-write-fetch-head -- <remote> +<src>:<tracking>` (60 s, `GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`), start from the fetched commit; no remote -> "기준 브랜치에 원격 저장소가 없습니다. 최신화를 해제하거나 upstream을 설정하세요."; failure -> "기준 브랜치 최신화 실패: …" and that repo's worktree is not created (no offline fallback: the user unchecks 최신화 to use the last-fetched state). Attaching a repo to a live session never refreshes | Fetch before creating worktrees | `NewSession.refresh_base`; `meninx_core::base::refreshed_base` (same refs, timeouts, env via `repo::git_timeout`; timeout -> `git-timeout`); failures come back per repo (`base-refresh-failed`, `base-no-remote`) and the session is still created (Desk's "일부 레포의 워크트리를 만들지 못했습니다") |
| `createSession(repoIds, ...)`: key, folder `<root>/<key>/`, one worktree per picked repo at `<folder>/<repo name>` (`-2`, `-3` on name clash, `freeName`), branch `hermes/<key>` from the base, `git worktree add --no-track -b`; a repo failure is reported, not fatal; then `HERMES.md` | New session workspace | `meninx_core::workspace::create_session`: folder `<data>/workspaces/<session-id>/`, worktree `<folder>/<repo name>` (same suffix rule), branch `meninx/<session-id>`, failures per repo returned with the session (`SessionCreated.failures`, shown as Desk's "일부 레포의 워크트리를 만들지 못했습니다"), then the session guidance |
| `worktreeAdd` cleanup on failure (half-written folder, registration, new branch) | No leftovers | `workspace::add_worktree` removes the folder, prunes and deletes the new branch on failure |
| `sessionInstructions()` -> `<folder>/HERMES.md`, loaded by Hermes as project context because the folder is the cwd | Session guidance: worktree folder, repo, branch, base; rules (work only here, originals are read-only, commit to the listed branches, read each repo's AGENTS.md) | `meninx_core::workspace::session_guidance()`; written by the session's provider where its CLI loads project context from the cwd (Claude `CLAUDE.md`, Codex `AGENTS.md` in the session folder; other providers get it through their instructions mechanism). Never inside a worktree |
| Session cwd = the workspace folder | Agent root | `Session::root` = the workspace folder (agent cwd); `--add-dir <repo>/.git` for Claude/Codex so commits in the worktrees can write the shared git dir |
| `NewSessionModal.tsx`: repos pre-checked from `defaultReposFor(agent, repoIds)` (agent's saved list, every repo when none is saved), user adds/removes any, zero repos = empty workspace ("레포를 고르지 않으면 빈 워크스페이스로 시작해요") | New-session dialog | New-session modal: configuration picker -> its 기본 작업 대상 (`docs/work-targets.md`); check/uncheck any registered repo; 워크트리 and 원본 레포 need at least one (no repository: 지정 경로) |
| `lib/agentRepos.ts` (per agent/profile, renderer localStorage) + `AgentsPage.tsx` MultiSelect "기본 레포" ("새 세션을 만들 때 미리 선택되는 레포입니다") | Default work mode and repos | `Configuration::default_repos: Option<Vec<RepoId>>` (worktrees; `None` = every registered repo, as Desk; registering a repo (the first one too) pins each `None` profile to the repos registered before, so the new one starts unchecked), `default_originals` and `default_work_paths` (folders, this PC, SSH folders), picked on the profile page's 기본 작업 대상 section with the target picker (`docs/work-targets.md`, "Profile defaults"; the older single `default_mode` is migrated) |
| — (no Desk equivalent) | 지정 경로 (folder) mode | Kind 지정 경로: no repository. `NewSession { work_path: Some(Pc \| Dir(folder)) }` (`SessionMode::Path`, `Session::work_path`). `Session::root` = its own session folder (cwd, guidance, skills); the folder, or every drive for 이 PC (`pc_roots`: `C:\`, `D:\` ... on Windows, `/` elsewhere), is passed with `--add-dir` and is the session's free write area (no approval asked there). `SessionInfo::repos` lists the work folders keyed by `work_dir_key` (8 hex digits), so the file requests browse them like a repository (`worktree_root`); git requests find none and `fs.watch` is refused. The app shows only 탐색기 (with a drive picker for 이 PC): no Changes, History, footer, scripts, branch badge or repo settings, and nothing is watched or searched for scripts. Deleting removes only the session folder. The dialog's folder field keeps one height with the 이 PC badge or a typed path; chips: 이 PC, the server's home folder and drives (`browse.pick_list` start list); 찾아보기… opens the server folder picker (drives may be picked), the dialog comes back after it. A profile's folder missing on the server makes the dialog start with 이 PC. **A folder that is the root of a git work tree** (it has a `.git`; `Session::git_work_dir`, `SessionRepo::git`, checked whenever the session is listed, so `git init` later counts too): the app shows 변경 사항, 히스토리 and the commit / sync footer for it like for an original-repo session (no base branch, no repo settings gear; the 스크립트 section lists its script files too), and `fs.watch` is allowed (`SessionInfo::plain_path` is false). 이 PC never counts |
| — (no Desk equivalent) | 원격(SSH) mode | Kind 원격(SSH): a 지정 경로 session whose folder is on an SSH host (`WorkPath::Ssh { host, path }`, nothing installed there); the daemon serves its files over SFTP, its terminals run `ssh -t`, its agent uses `meninx_remote_*`. `docs/ssh-workspace.md` |
| `NewSessionModal` "워크트리 사용" unchecked -> `direct` session: runs in the registered repo's own checkout, no workspace, no worktree | Original-repo mode | Kind 원본 레포 in the dialog (picked like the profile dialog's 일반 / 봇), any number of checked repos: `NewSession { original: true, repos }` (`SessionMode::OriginalRepo`). `Session::root` = its own session folder `<data>/workspaces/<id>` (the agent's cwd, guidance and skills files there, like a workspace); one `SessionWorktree` per repo pointing at its own checkout and current branch, passed with `--add-dir`; nothing is written into the repos. No attach/detach, base, merge or worktree cleanup: deleting removes only the session folder |
| `SessionSettingsModal.tsx` + `addRepoToSessions(repoId, [key])` (+ the agent's `desk_repo attach`) | Attach a repo to a running session; guidance rewritten | RPC `session.attach_repo { id, repo }` from the session repos dialog (⚙ next to the Changes/Explore repo picker; Desk's "세션 설정" repo table: add = check + 저장); guidance regenerated at once (`refresh_root`) |
| `removeSession(key, deleteBranches)` -> `removeWorktree` each (`git worktree remove --force`, `rm` fallback inside managed folders, `worktree prune`, `branch -D`), then `rm -r` of the folder | Delete cleanup | `meninx_core::workspace::remove_session_files` (same steps; folder removed only inside `<data>/workspaces`). The delete dialogs (single and bulk) have two checkboxes, both off by default: worktree도 삭제 (`remove_worktree`: worktrees and session folder) and 브랜치도 삭제 (`delete_branch`, protocol 36, only with the first: a checked-out branch cannot be deleted). The branch is deleted whatever its name (the session follows renames, below), except the session's base and the repository's main branch (`base::main_branch`); without either box only the session record and its process go. A 지정 경로 session: the delete dialogs show no worktree / branch checkbox and its session folder always goes; its work folder is never touched |
| `ChangesPanel.tsx` + `BranchSelect.tsx` `repo / branch` button; popover "레포" lists the session's worktrees (`dirOptions` in `pages/Workspace.tsx`), picking one switches the panel; Changes / History / Explore share it | Repo selector | Detail side panel: a `repo / branch` pick list above Changes and Explore (one selection per session, like Desk's per-tab folder), ⚙ opens the session repos dialog. Items (files, diffs) are keyed `<repo id>:<path>` so tabs of several repos coexist |
| `ReposPage.tsx` + `RepoList.tsx` ("레포", "레포 추가", name + path rows) | 레포 page | Rail -> 레포 관리: repo list left (name, session count, 레포 추가 = server folder picker, typed path + Enter), selected repo right (name, path, 기준 브랜치, sessions using it, "등록 해제 (파일 유지)" -> confirm "등록 해제" / 취소 like Desk's `RepoActions`) |
| `writeGuard()` + `isManagedPath()` | Agents blocked from originals; only managed folders are deleted | File/git/search RPCs resolve `(session, repo)` to that session's worktree only (`RootJail` per worktree); deletes only inside `<data>/workspaces` |

## Data layout
```text
<data>/repos.json                         registered repos
<data>/workspaces/<session-id>/           session folder = agent cwd
    <repo name>/                          worktree on meninx/<session-id>
    CLAUDE.md | AGENTS.md                 session guidance (by provider)
    .claude/skills/ | .agents/skills/     configuration skills (by provider)
<data>/sessions/<session-id>/agent/       scratch files (MCP JSON, instructions file, plugin)
```

## Background worktree creation
The new-session dialog sends `NewSession.background` (workspace sessions with repos):
`meninx_core::create_session` only makes the session folder and records each repo as
`Session::pending` (`PendingWorktree { repo, name, pick, refresh }`, the folder name planned
with the `-2` rule), writes `<folder>/.worktrees-pending` (`PENDING_MARKER`, one planned folder
per line), and the server answers `SessionCreated` and starts the agent right away; the dialog
closes. A server thread per session (`UserCtx::prepare_worktrees`) then runs `add_worktree` for
each pending repo outside the store lock, moves it to `worktrees` (or reports it as a failure),
rewrites the guidance, updates the marker and sends `SessionsChanged`; at the end
`Notify::SessionPrepared { failures, base_changes }` carries what `SessionCreated` carries in the
synchronous mode (the app shows the same notices). Meanwhile:
- `SessionInfo.preparing` is set and the session list shows 워크트리 생성 중 / Creating
  worktrees in place of the agent phase.
- The guidance lists pending worktrees as *being created* and tells the agent to answer what does
  not need them at once, and otherwise to say it is waiting and poll until the marker is gone;
  `--add-dir` already includes their repos' git dirs.
- detach / child creation and a synchronous attach are refused (`session-preparing`); deleting
  the session is allowed (a worktree finished afterwards is removed again with its branch).
- The session settings dialog adds repos the same way: `session.attach_repo { background: true }`
  (`meninx_core::attach_repo_pending`) records the repo as pending, rewrites the marker and the
  guidance and starts the session's job (or lets the running one pick it up; the job checks for
  more under the `preparing` lock before it ends), so the dialog closes at once. Allowed while
  the session is preparing; children still attach synchronously. `SessionInfo.pending_repos`
  lists the repos being made (the dialog shows them as 워크트리 생성 중).
- A server that went away mid-way resumes the pending worktrees on its next start.

## Deviations (no Desk equivalent or deliberately different)
- Branch `meninx/<session-id>` instead of `hermes/<key>`.
- The session's branch follows git: `SessionWorktree::branch` is set to the branch the worktree
  has checked out after the app's branch switch / 새 브랜치 / 새 브랜치로 이어가기, and whenever
  the branch badges' ref pass (a HEAD change of the watched worktree, at the latest every 30 s
  while a client is connected) sees HEAD on another branch: a `git branch -m` or checkout in a
  terminal. Detached HEAD (rebase, bisect, a commit checkout) and worktrees being created keep
  the recorded branch. Following saves the session, regenerates its (and its parent's)
  guidance and sends `SessionsChanged`, so the header, the repos dialog, children's landing
  checks and the guidance all name the real branch.
- Session folder under the data dir (`<data>/workspaces`) instead of `~/hermes-workspaces`.
- Default repos live in the server-side configuration instead of the renderer's localStorage
  per agent (server-authoritative).
- Unregistering a repo used by sessions is refused (`repo-in-use`); Desk unregisters and leaves
  the worktrees. Refusal keeps cleanup possible (deletes need the repo).
- Detach (remove one repo's worktree from a live session, branch kept) has no Desk UI equivalent:
  Desk's session settings only add repos ("repos can be added, not removed").
- Guidance is not a fixed `HERMES.md`; each provider puts the same text where its CLI reads project
  context.
- Text search (in the Explore tab) searches every attached repo and groups results under a repo header;
  Desk has no repo-wide text search panel to mirror, so this follows the task spec. Quick open
  (Ctrl+P) also covers every repo.
- Agent guidance per provider: Claude `CLAUDE.md`, Codex `AGENTS.md` in the session folder (the
  file Desk calls `HERMES.md`); original-repo sessions get their own text (the checkouts by
  absolute path, work on their checked-out branch, outputs in the session folder) in the same
  file. See
  `agent-providers.md` for what was verified.
- The new-session dialog uses one checkbox per registered repo instead of Desk's add/remove table
  (same result: pre-checked defaults, any non-empty subset; no repository = 지정 경로). The list is ordered
  most recently used first (latest creation / activity of a session with the repo, then registry
  order), grows to about eight rows and then scrolls; from six registered repos on it adds a
  search box (every word in the name or path) and shows the checked repos as chips above it
  (`crates/meninx-app/src/new_session_repos.rs`). The repos checked when the dialog opens (the
  profile's defaults), the profile changes or the search text changes are listed first under a
  선택됨 divider, the rest under 다른 레포 (`split_pinned`); checking or unchecking moves no row,
  so the row under the pointer stays put, and the pinned rows show whatever the search. The
  세션 설정 dialog's 레포 추가 list and the 부모 세션으로 묶기 dialog's session list work the same
  way (same order, search and chips from six entries on, pinned rows). The dialog itself never
  outgrows the window: the title and the 취소 / 만들기 buttons stay, the fields between them scroll.
- Not ported: per-repo branch names in the new dialog, orphan workspace reuse, child sessions,
  task prompts per repo, the agent-side `desk_repo` tool, the rule card's "AI로 만들기" regex
  draft (needs an LLM call), Desk's later uses of the base (PR target, parallel merge, 커밋 보유,
  브랜치 갱신) because Meninx has no PR / merge features yet.
- Base branches: worktrees are created one after the other (Desk: in parallel). `create_session`
  runs on a snapshot of the registry so a slow fetch does not hold the registry lock; rule picks
  are written back afterwards. The rule card re-evaluates only on 원격 다시 확인 (Desk
  re-applies the rule to the cached branch list on every keystroke). Regexes use `fancy-regex`
  (JavaScript-like, with look-around). Korean texts use 해요체 per AGENTS.md (Desk mixes
  합니다체). The plain-folder question is an in-app modal (Desk: a native message box); a plain
  folder typed or picked on the 레포 page gets it.
