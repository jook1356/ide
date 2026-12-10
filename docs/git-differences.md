# Where Meninx reads git differently from git itself

`git status`, GitHub Desktop and VS Code compare a branch with its upstream and nothing else.
Meninx's badge, footer and History marks answer a different question — "is there anything left
for the user to do with this session's work?" — so in the places below they give another answer
than those tools on the same repository. This page collects them; each row names the document
that has the details. Anything not listed here is git's own answer.

A number that looks wrong next to `git status` is expected only when it matches a row below.

## Commits to push

`git.sync_status` (`git_actions.rs::sync_status`, `undelivered`): the footer's sync button and
the badge's 푸시 필요 / 게시 필요. Details: `docs/changes-actions.md`, `docs/branch-badge.md`.

| Situation | git / GitHub Desktop | Meninx | Why |
|---|---|---|---|
| Ahead of the upstream | every commit of `upstream..HEAD` | of those, only the commits **no remote-tracking branch has** (`HEAD ^upstream --not --remotes`) | A commit some remote branch has is on the remote already. After a squash merge the branch is often moved onto the base (`git reset origin/main`) while its own remote branch, deleted on the remote, is still known here: git says "ahead 1" for the squash commit itself. |
| The branch's PR is merged | no notion of a PR | the commits the **merged PR's head** reaches are not counted (`merged_head`) | A squash or rebase merge puts the work on the base as other commits; the branch's own commits would ask to be pushed or published forever. |
| No upstream | nothing shown (Desktop: "Publish branch", no count) | `unpublished`, with the commits no remote-tracking branch has (`HEAD --not --remotes`) | The count tells whether publishing would upload anything. |
| Upstream deleted on the remote and pruned (`gone`) | `git status`: "upstream is gone", no count | as "no upstream": `unpublished` + `gone` | Same reason. |
| Repository without a remote | every commit is local | `no_remote`, nothing counted, no push / publish | There is nowhere to push. |
| More than 500 commits | exact number | capped at 500 | Desk's limit; the count is a label, not a list. |

`behind` is git's number, unchanged.

Not changed by these rules: the base merged into a pushed branch counts its merge commit; a
branch rebased onto the base counts its rewritten commits; new commits after a merged PR count.
Only commits that are already on a remote, or belong to a merged PR, are left out.

## What the badge adds on top

`service/branch_badges.rs`. Details: `docs/branch-badge.md`.

| Situation | git / GitHub Desktop | Meninx | Why |
|---|---|---|---|
| Unpublished branch with nothing to land | would still offer to publish | no 게시 필요 | An empty branch on the remote is of no use. |
| Child session's branch not on the remote | would offer to publish | never 게시 필요 | A child lands in its parent's local branch, not through the remote. |
| Squash-merged PR | `git branch --merged` says not merged | the same (커밋 보유 by git), but **PR 머지됨** when GitHub says the PR is merged and nothing was added since | GitHub's fact is shown apart; git's ancestry is never overridden or guessed at (no content matching). |
| "Merged" with no work of its own | `git branch --merged` lists a branch that only followed its base | 변경 없음, not 머지됨 | 머지됨 means the session's own commits (from the branch's reflog) reached a target. |
| Commits not merged yet | `rev-list` counts merge commits too | merge commits left out (`--no-merges`) | A sync merge from the parent or base is not the session's work. |
| Base branch deleted on the remote | a stale `origin/<base>` or local base still compares | 기준 삭제됨, commits not measured | A stale copy of the base says nothing about where the work is. |

## Fetching and pruning

| Situation | git / GitHub Desktop | Meninx | Why |
|---|---|---|---|
| Background fetch | Desktop and VS Code (optional) fetch on a timer | the badges **never fetch**; the footer fetches the branch's upstream when shown and every 5 min, the branch picker fetches with `--prune` | A background fetch raced the user's own fetches on the base's ref lock (기준 브랜치 최신화 failed). |
| Remote branch deleted with a merged PR | the remote-tracking branch stays until a `fetch --prune` | when the PR is first seen merged, one `git ls-remote` for the branch's upstream; if the remote has none, that **one remote-tracking ref is deleted** (`git_actions.rs::prune_deleted_upstream`) | The branch then reads as `gone` instead of ahead and behind of a branch that is no more. Only the session branch's own ref: the base's ref is not touched. |

## History marks

`git.unpushed` (`git.rs::unpushed`): the ↑ marks and the tab's count. Details:
`docs/git-history.md`.

| Situation | git / GitHub Desktop | Meninx | Why |
|---|---|---|---|
| Ahead of the upstream | every commit of `upstream..HEAD` | only those no remote-tracking branch has | As "Commits to push": the marks and the footer agree. |
| Upstream `gone` | no upstream to compare with | nothing marked | The branch is to be published again as a whole (Desk's rule). |
| Repository without a remote | every commit | nothing marked | As "Commits to push". |
| Merged PR's commits | — | still marked (no `merged_head` here) | The marks say what the remote has, not what was delivered; the footer and badge use the PR. |
| Merge commit's files and diff | `git show`: a combined diff, `diff-tree`: nothing | compared with its first parent | Shows what the branch gained by the merge. |

## When adding a rule

Keep git's answer unless the user would otherwise be asked to do something that is already done
(push commits the remote has, publish a branch whose PR is merged). Add the case to this page
and to the page of the feature, and cover it with a test on a real repository
(`git_actions.rs` `sync_*`, `git.rs` `history_log_files_diff_unpushed`,
`branch_badges.rs` `landing_follows_git_ancestry`).
