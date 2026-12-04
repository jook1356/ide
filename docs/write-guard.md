# Write guard

Status: implemented. An agent writes freely only inside its own session; writing anywhere else
needs the user's approval, per folder and kind of write, through Meninx's approval system
(`docs/approvals.md`).
Code: `meninx-core/src/write_guard.rs` (what a tool call writes, what leaves the session),
`meninx-server/src/service/write_guard.rs` (scope, asking), hooks in `meninx-agents` (Claude, Codex).

## Why

Sessions used to read *and write* anything: an agent asked to "merge into main" would `cd` into
the registered repository's own checkout, merge there and push. Meninx then could not follow the
session's work (its branch badge went from 커밋 있음 to 변경 없음 instead of 머지됨, the merge
happened outside every session). Reading stays free; writing outside the session goes through
the user.

## The session's own area (free)

- The session folder (`Session::root`: the workspace folder, also for original-repo sessions;
  older original-repo sessions: the repository) and attached repositories outside it (an
  original-repo session's checkouts). A 지정 경로 session's work folder, or every drive for
  이 PC (`Session::work_dirs`): that session writes anywhere there without asking.
- Git writes in the session's worktrees **on the session's branch** (`meninx/<id>`); an
  original-repo session on the repository's **current** branch.
- The session's data folder (`<data>/sessions/<id>`: scratch files, attachments), the agents'
  account folders (`<data>/accounts`; without an account, the CLI's default config home that
  its provider names, `AgentProvider::default_state_dirs`: memory, plans, settings) and the OS
  temp folder.

## What needs approval

| Write | Folder asked for |
|---|---|
| A file edit (Write / Edit / apply_patch) outside the area | the file's repository top level, else the nearest existing folder |
| A shell command that writes there: redirects (`>`, `>>`), `rm` / `mv` / `cp` / `mkdir` / `touch` / `tee` / `sed -i`, PowerShell `Remove-Item` / `Set-Content` / `Copy-Item` / `New-Item` ... | same |
| A git command that changes a repository outside the area (`cd <repo> && git merge`, `git -C <repo> commit`, ...) | that repository's top level |
| A git command in the session's own worktree that writes **another branch**: `git push origin HEAD:main`, `git push origin main`, `git branch -f/-D/-m`, `git checkout -b`, `git switch other`, `git checkout <existing branch>`, `git update-ref`, `git worktree add`, or any write while the worktree is not on the session's branch | the registered repository's folder |

Git reads are never asked for (`status`, `log`, `diff`, `show`, `fetch`, `branch` listing,
`worktree list`, `config <key>`, ...).

## Kinds of write

Every write has an action (`write_guard::Write::action`): `file` for file edits and file
commands, `git <subcommand>` for git (`git push`, `git merge`, `git worktree`, `git branch`, ...).
A grant covers one action in a folder and everything below it: allowing `git push` on the
repository also covers "push to main" from the worktree, but not `git worktree add`, `git branch
-D` or file edits there; each new kind is asked once. One question per folder and action.

Why: a grant used to cover every write in the folder, so a session allowed to push could then
create worktrees and branches of the repository that Meninx does not track (its changes, branch
badge, merge and cleanup only know the session's own worktrees), without another question.
The standing instructions (workspace `CLAUDE.md`, bridge instructions) tell agents never to
create extra worktrees, clones or copies and to use a child session
(`meninx_create_child_session`) for work that needs its own checkout or branch; a refusal says
the same. Folder grants kept before actions existed (no `action` in `approvals.json`) allow
nothing and are asked again.

Answers are the approval system's: 거절, 이번만, 이 세션 동안, 항상 (`approvals.json`);
Settings -> 권한 lists folder grants as `폴더에 쓰기` with `<folder> · <action>` as target.

## How

1. The CLI's `PreToolUse` hook (`meninx-server hook`) sends edits (`PreEdit { paths }`) and shell
   commands (`PreShell { command, cwd }`) to the daemon. Claude: every tool (Bash and PowerShell
   are shells); Codex: `apply_patch|Edit|Write|Bash|exec_command|shell|PowerShell`.
2. The daemon (`UserCtx::write_refusal`, off the connection loop) turns the call into writes
   (`write_guard::shell_writes`: follows `cd` / `pushd` / `Set-Location`, `git -C`, `bash -c` /
   `powershell -Command` / `cmd /c`, skips heredoc bodies and quoted text, maps Git Bash
   `/c/...` to `C:/...`), keeps those outside the scope (`write_guard::needs`, one per folder),
   and checks the grants (`Grants::allows_folder`: a grant on the folder or one above).
3. Not granted: the user is asked (`folder.write`, target = the folder). Refused, closed, timed
   out or no Meninx window open: the hook denies the tool call with a reason telling the agent not
   to work around it and to ask the user instead.
4. The hook waits as long as the question can take: the wait the user chose
   (`docs/approvals.md`); `PreToolUse` hook timeout 1 day, the hook program a day less a minute
   once connected, then it refuses; other hooks stay at 10 s / 5 s.

## Limits

A guard, not a sandbox: a shell can always write in ways a command line does not show
(variables, scripts, programs writing files themselves, `git` aliases). Unknown paths (a
variable, a relative path without a cwd) are not asked for. Sessions without hooks (the plain
shell provider, a Codex account without Meninx's hooks installed) are not guarded. A provider
whose hooks come from an account integration (`AgentProvider::integration_status`) marks its
sessions `SessionInfo::unguarded` while that integration is missing or outdated (or the session
has no account): the session list shows a warning mark after the title, pointing to the
account's settings; installing or removing an integration refreshes the list. Meninx's own git
actions (footer commit / PR / merge, child merges) run in the daemon and are not affected.
