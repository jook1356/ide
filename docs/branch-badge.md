# Session list branch badge

The badge on each session row (변경 없음, 커밋 필요, 푸시 필요 / 게시 필요, PR 열림 / PR 충돌,
커밋 보유, PR 머지됨, 부모에 머지됨, 머지됨; 확인 중 before the first check, 조회 실패 when it
failed) started as Hermes Desk's `SessionBranchBadge`. The server computes and keeps it.
Where its numbers differ from what `git status` or GitHub Desktop show: `docs/git-differences.md`.

A shared child (`docs/session-family.md`) has none: it works in its parent's worktrees, so the
parent's badge already shows their state, and the server does not check it.

## Rule: git decides what is merged

A session's work is merged where **git** says it is: a target contains it by ancestry
(`git merge-base --is-ancestor`, what `git branch --merged` uses). It does not matter who merged,
how (Meninx's 머지, an agent's `git merge`, a terminal, GitHub) or into which target.

| How the work moved | git | Badge |
|---|---|---|
| Merge commit (conflicts resolved any way) | merged | 부모에 머지됨 / 머지됨 |
| Fast-forward; a child rebased onto its parent, then fast-forwarded | merged | 부모에 머지됨 / 머지됨 |
| Squash, cherry-pick, `checkout <branch> -- .`, `diff \| apply`, copied files | not merged | 커밋 보유 |
| The target's branch rewritten after the merge (the commits are gone from it) | not merged | 커밋 보유 |
| A pull request merged on GitHub by squash / rebase, or merged but not fetched yet | not merged (yet) | PR 머지됨 (GitHub's fact, shown apart) |

Meninx does not try to see through what git does not record (no content matching, no guessing
where copied files came from).

## Per repo of a session

- **Targets**, nearest first: the branches of its parents (separate children; a shared child
  works on its parent's branch), then the base of the root workspace session: local
  `<base>` and `origin/<base>`. Original-repo sessions have none (no 커밋 보유 / 머지됨).
- **Base deleted** (`BranchState::base_gone`, 기준 삭제됨): a root session's `origin/<base>` does
  not exist (deleted on the remote, e.g. `release/2026.23.0` replaced by `release/2026.24.0`;
  repos with a remote only). The commits are then not measured (no 커밋 보유 / 머지됨 / PR 머지됨
  from a stale local `<base>`); the base is not switched implicitly either: the user changes
  the session's base. As a hint, `base_gone_in` names the repo's current default base (its
  rule's pick) when `origin/<default>` has every commit of the branch. Children are not
  flagged: they land in their parent's branch.
- **Unlanded** (`BranchState::unlanded`): `git rev-list --count --no-merges HEAD --not
  <targets>`, the commits no target has (a sync merge from the parent is not counted).
- **Own work**: the newest commit made on the branch, from its reflog (commit, amend,
  cherry-pick, revert, am, and a rebase of such work; not merges, fast-forwards, resets or
  the branch's creation). A child that only synced from its parent has none, so it shows
  변경 없음, not 머지됨. Branch reflogs expire (git's default: 90 days): an older session whose
  reflog is gone shows 변경 없음 once everything is merged.
- **Landed** (`BranchState::landed`): with nothing unlanded, the farthest target that contains
  the own work: `Parent`, `LocalBase` (the local base only), `Base` (`origin/<base>`).
- **Commits to push**: `git.sync_status` (no fetch). A branch not on the remote asks to be
  published (게시 필요) only while it has unlanded work and is a root session: a child lands in
  its parent's local branch. With a merged PR its head counts as delivered (`merged_head`, as
  the footer does): the remote branch is often deleted on merge (`gone`), and before the base
  is fetched every commit of the PR would otherwise ask to be published. The same holds with a
  live upstream: a branch that tracks the base (`origin/main`, set outside Meninx) stays ahead
  of it after a squash merge and would otherwise show 푸시 필요 instead of PR 머지됨. Commits a
  remote-tracking branch has are not to push either (`HEAD ^upstream ^merged_head --not
  --remotes`): a branch moved onto the base after its PR was squashed there (`git reset
  origin/main`) is ahead of its own remote branch by the squash commit, which is on the remote
  already; that showed 푸시 필요 for as long as the remote-tracking branch, deleted on the remote
  with the merge, was not pruned here.
- **Remote branch of a merged PR**: when a repo's PR is first seen merged, the commits check
  asks the remote once whether the branch's upstream still exists (`git ls-remote`,
  `git_actions.rs::prune_deleted_upstream`) and, if not, deletes that one remote-tracking ref
  (what `git fetch --prune` would do for it). The branch then reads as `gone` instead of as
  ahead and behind of a branch that is no more. Asked again with the next commits check when
  the remote did not answer; nothing else is fetched (see "Remote base" below).
- **PR** (with a remote): open, conflict (`mergeable_state == "dirty"`); `pr_merged` when the PR
  is merged, git still sees unlanded commits, and nothing was added or edited since: no edits,
  nothing to push, and no commit, amend, cherry-pick, revert or `am` in the branch's reflog after
  it was last at the PR's head (a rebase or sync onto others' merges is not new work; a reflog
  that never had the head, a PR pushed from elsewhere, counts as none). New work after a merged
  PR shows as 커밋 보유 until a new PR opens.
- **Which PR** (`pr.rs::status`, also the footer's): the PR of the branch's name; else of its
  upstream's name on origin; else the PR (from this repository) whose head is exactly HEAD
  (`commits/<HEAD>/pulls`), only when HEAD was made on the branch (its reflog has it from a
  commit, amend, cherry-pick, revert, `am` or rebase, or HEAD is a merge commit whose first
  parent is where the branch was just before, e.g. the base merged in before the push; not a
  fast-forward or reset to another branch's commit): a PR pushed under another name
  (`git push origin HEAD:<other>`, no upstream) still shows as PR 머지됨, while a branch only
  created at another branch's PR head does not take that PR.

## Aggregation and display

Repos aggregate (`branch_badges.rs::aggregate`): counts add up, any edit / open PR / conflict
shows, a repo whose PR was merged on GitHub does not count as unlanded, and `landed` is the
nearest place among the repos with work of their own (an idle repo does not count).

The app (`meninx-app` `branch_badge.rs::kind`) shows the most pressing state:
PR 충돌 / PR 열림, 커밋 필요, 푸시 필요 / 게시 필요, 기준 삭제됨 (`base_gone`), 커밋 보유 (unlanded), PR 머지됨,
부모에 머지됨 (`Parent`), 머지됨 (`LocalBase` / `Base`; the tooltip says which), else 변경 없음.

Hovering the badge lists each repo (Desk's `SessionRepositoryTooltip`): the server sends every
repo's own state with the aggregate (`BranchState::repos`, `RepoBranch`), and the tooltip shows the
repo's name, every state it is in (`branch_badge.rs::repo_kinds`: 커밋 필요, 푸시 / 게시 필요, then
its PR, or else 커밋 보유 / PR 머지됨 / 부모에 머지됨 / 머지됨; none: 변경 없음) and a short line
for each that has more to say (counts, where it was merged; `short_detail`, `badge-repo-*`
messages, so the tooltip stays narrow). A server from before `repos` sends none:
the tooltip then shows the aggregate's single line. A failed check is still one 조회 실패 with the
error.

## When it is checked

Only what changed, as soon as it changed (`service/branch_badges/schedule.rs`; Desk's
`sessionBranchSync.ts` asks once per `branch@HEAD` and on signals, with no timer per listed
session). Each repo has three parts, each checked again only when what it depends on moved:

| Part | Cost | Checked again when |
|---|---|---|
| Edits (`git::dirty`: one `git status`) | 1 git | the worktree's watcher reports a path that is not ignored (`.gitignore` / `info/exclude` / global excludes: build output, `node_modules` do not count), or a git event (index, HEAD) |
| Commits (`local_part`: `git.sync_status`, [`landing`]) | a few git | a ref tip it depends on moved: HEAD, `origin/<branch>`, the parents' branches, the local and remote base |
| PR (`pr.status`, then `pr::poll`) | GitHub | `origin/<branch>` moved (a push, by the app or not: read now, after 45 s and 3 min, since the PR often follows), another branch checked out, the app's push / commit action / PR create / merge / close / update, an open PR every 2 min, a client's window focus (`branch.focus`, at most once a minute; also when a client connects), the list's refresh button (`branch.refresh`), an unanswered lookup after 5 min |

- **Signals.** The server watches every listed session's worktrees itself (the shared `fs.watch`
  watchers of `watch.rs`, one reference held by the badges: a worktree also watched by a client
  counts as shown) and each repository's common `refs/` and `packed-refs` (a commit in one
  worktree, a merge in the original checkout, a fetch: the repos of that repository compare their
  tips). Changes the server makes itself (`Notify::FsChanged` / `GitChanged` through `notify`)
  mark the session too. The app's own `pr.status` answers are kept instead of asking again.
- **Ref tips without git.** `refs.rs` reads loose ref files, then `packed-refs` (a `reftable`
  repository: one `git for-each-ref`). Tips are compared for every repo every 30 s
  (`REFS_EVERY`): a missed event, a base moved by a fetch, a `git gc` are caught there.
- **Safety net.** Edits and commits of every repo every 5 min (`SAFETY_EVERY`); the PR part never
  runs on a timer except for open PRs.
- **GitHub cost.** A known open PR is read with one conditional GET (`If-None-Match`, its
  `ETag`): GitHub answers `304` without counting it against the rate limit when nothing changed
  (the `gh` fallback exits 1 on a 304 but prints its status line, which is read). Reviews are not
  read for the badge.
- **Load.** Edits of one worktree are checked at most every 1 s when a client shows it, else every
  2 s; a burst of events makes one check. Checks run on at most 3 threads for git and 3 for
  GitHub, and their processes start at a lower priority (`meninx_core::background`, Windows
  `BELOW_NORMAL_PRIORITY_CLASS`; `docs/platforms.md`), so they do not compete with builds and
  tests. `git status` runs with `GIT_OPTIONAL_LOCKS=0` (no `index.lock` fights with an agent's
  commit). Nothing runs while no client is connected; the watchers keep collecting what changed.
- **No half-known badge.** A repo with commits to land is not shown until its PR was read
  (unless GitHub cannot be reached) and, for a PR merged on GitHub, until its commits were
  measured with that PR's head: the last badge stays meanwhile, instead of 커밋 보유 flashing
  before PR 머지됨 after a restart or a branch switch.
- **A check that ran while things changed** is run again: a signal during a check sets its want
  again, and the next round picks it up.

## Mechanics

| Piece | Where |
|---|---|
| Per repo parts (`git::dirty`; `git.sync_status`, targets and [`landing`]; `pr.status` / `pr::poll`) | `meninx-server` `service/branch_badges.rs` (`Parts`, `local_part`, `repo_state`), scheduled by `branch_badges/schedule.rs` |
| Repos aggregated | `branch_badges.rs::aggregate` -> `meninx_proto::BranchState`; `with_repos` adds each repo's state (`repos`) |
| Last result per session, kept across restarts | `<data>/branch-badges.json` (`BranchBadge::Known` / `Failed`); badges of deleted sessions are dropped when the list is next matched (every 2 s) |
| Sent to clients | `SessionInfo::branch` (`None` = not checked yet) and `Notify::Branch { session, badge }` when a check changes it |
| When | See "When it is checked" |
| Remote base | Never fetched by the badges: a background fetch raced the user's own fetches (기준 브랜치 최신화 failed on the `origin/<base>` ref lock). `origin/<base>` is as fresh as the last fetch (최신화, pull, the branch picker); a PR merged on GitHub shows as PR 머지됨 until then. The one ref the badges remove is the session branch's own remote-tracking branch after its PR was merged and the remote deleted it ("Remote branch of a merged PR"): no fetch, no lock on the base's ref. |
| Off switch | `ServerConfig::branch_badges` / `MENINX_BRANCH_BADGES=0` (tests that script every GitHub answer in order, e.g. `pr_e2e`) |
| Tests | `branch_badges.rs` tests: aggregation, a repo's state from its parts, own work from the reflog (also since a merged PR's head), and `landing` on a real repo (a merge with a resolved conflict, a fast-forward, a squash, a child that only synced); `schedule.rs` (ignored paths, ref tips); `refs.rs`; `pr/tests.rs` (`poll`: ETag, 304); `tests/badges_e2e.rs` (an edit, a commit, a merge into the base from the original checkout and a parent's merge of a child each reach the client within seconds) |

[`landing`]: ../crates/meninx-server/src/service/branch_badges.rs
