//! The session list's branch badge (Hermes Desk's `SessionBranchBadge`,
//! `lib/sessionIndicators.ts`): the server checks each session's repos (edits, commits to
//! push, its PR, where its commits are by git's ancestry), aggregates them and keeps the
//! result across restarts (`meninx-server` `service/branch_badges.rs`, `docs/branch-badge.md`);
//! this shows the most pressing state: PR 열림 / PR 충돌, 커밋 필요, 푸시 필요 / 게시 필요,
//! 기준 삭제됨, 커밋 보유, PR 머지됨, 부모에 머지됨, 머지됨, else 변경 없음 (확인 중 before the first
//! check, 조회 실패 when it failed).

use iced::widget::{column, container, row, text};
use iced::{Alignment, Color, Element, Widget as _};
use meninx_client::{BranchBadge, BranchState, Landed, RepoBranch};

use crate::app::{ServerApp, Message};
use crate::i18n::tr;
use crate::style;
use crate::view::{tip, tip_el};

type El<'a> = Element<'a, Message>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dirty,
    Ahead,
    Publish,
    Pr,
    PrConflict,
    BaseGone,
    Unlanded,
    PrMerged,
    InParent,
    Merged,
}

/// The most pressing state (Desk's `branchKind`; `None`: nothing to show).
fn kind(b: &BranchState) -> Option<Kind> {
    if b.open_pr == Some(true) {
        return Some(if b.pr_conflict { Kind::PrConflict } else { Kind::Pr });
    }
    if b.dirty == Some(true) {
        return Some(Kind::Dirty);
    }
    if b.ahead > 0 {
        return Some(if b.unpublished { Kind::Publish } else { Kind::Ahead });
    }
    if b.base_gone.is_some() {
        return Some(Kind::BaseGone);
    }
    if b.unlanded > 0 {
        return Some(Kind::Unlanded);
    }
    if b.pr_merged {
        return Some(Kind::PrMerged);
    }
    match b.landed? {
        Landed::Parent => Some(Kind::InParent),
        Landed::LocalBase | Landed::Base => Some(Kind::Merged),
    }
}

/// Every state of one repo, in Desk's tooltip order (`SessionRepositoryTooltip`): edits,
/// commits to push, then its PR, or else where its commits are.
fn repo_kinds(b: &BranchState) -> Vec<Kind> {
    let mut out = Vec::new();
    if b.dirty == Some(true) {
        out.push(Kind::Dirty);
    }
    if b.ahead > 0 {
        out.push(if b.unpublished { Kind::Publish } else { Kind::Ahead });
    }
    if b.open_pr == Some(true) {
        out.push(if b.pr_conflict { Kind::PrConflict } else { Kind::Pr });
    } else if b.base_gone.is_some() {
        out.push(Kind::BaseGone);
    } else if b.pr_merged {
        out.push(Kind::PrMerged);
    } else if b.unlanded > 0 {
        out.push(Kind::Unlanded);
    } else {
        match b.landed {
            Some(Landed::Parent) => out.push(Kind::InParent),
            Some(Landed::LocalBase | Landed::Base) => out.push(Kind::Merged),
            None => {}
        }
    }
    out
}

fn label_color(k: Kind) -> (String, Color) {
    match k {
        Kind::Dirty => (tr::badge_dirty(), style::YELLOW),
        Kind::Ahead => (tr::badge_ahead(), style::ACCENT),
        Kind::Publish => (tr::badge_publish(), style::ACCENT),
        Kind::Pr => (tr::badge_pr(), style::GREEN),
        Kind::PrConflict => (tr::badge_pr_conflict(), style::ORANGE),
        Kind::BaseGone => (tr::badge_base_gone(), style::RED),
        Kind::Unlanded => (tr::badge_unmerged(), style::CYAN),
        Kind::PrMerged => (tr::badge_pr_merged(), style::PURPLE),
        Kind::InParent => (tr::badge_in_parent(), style::PURPLE),
        Kind::Merged => (tr::badge_merged(), style::PURPLE),
    }
}

/// The line that explains `k` (`None`: its label says it all).
fn detail(k: Kind, b: &BranchState) -> Option<String> {
    Some(match k {
        Kind::Unlanded => tr::badge_unmerged_tip(i64::from(b.unlanded)),
        Kind::BaseGone => tr::badge_base_gone_tip(b.base_gone.as_deref().unwrap_or_default()),
        Kind::Ahead | Kind::Publish => tr::badge_ahead_tip(i64::from(b.ahead)),
        Kind::PrMerged => tr::badge_pr_merged_tip(),
        Kind::InParent => tr::badge_in_parent_tip(),
        Kind::Merged if b.landed == Some(Landed::LocalBase) => tr::badge_merged_local_tip(),
        Kind::Merged => tr::badge_merged_tip(),
        Kind::Dirty | Kind::Pr | Kind::PrConflict => return None,
    })
}

/// [`detail`] kept short for the per-repo tooltip, so it stays narrow (`None`: the label says
/// it all, also for work merged into the base on the remote).
fn short_detail(k: Kind, b: &BranchState) -> Option<String> {
    Some(match k {
        Kind::Unlanded => tr::badge_repo_unmerged(i64::from(b.unlanded)),
        Kind::BaseGone => {
            let base = b.base_gone.as_deref().unwrap_or_default();
            match b.base_gone_in.as_deref() {
                Some(d) => tr::badge_repo_base_gone_in(base, d),
                None => tr::badge_repo_base_gone(base),
            }
        }
        Kind::Ahead => tr::badge_repo_ahead(i64::from(b.ahead)),
        Kind::Publish => tr::badge_repo_publish(i64::from(b.ahead)),
        Kind::PrMerged => tr::badge_repo_pr_merged(),
        Kind::InParent => tr::badge_repo_in_parent(),
        Kind::Merged if b.landed == Some(Landed::LocalBase) => tr::badge_repo_merged_local(),
        Kind::Merged | Kind::Dirty | Kind::Pr | Kind::PrConflict => return None,
    })
}

/// The badge's tooltip with each repo's facts (Desk's `SessionRepositoryTooltip`): its name
/// and every state it is in, with a short line for each that has more to say.
fn repos_tip<'a>(repos: &[RepoBranch]) -> El<'a> {
    let mut col = column![].spacing(8);
    for r in repos {
        let kinds = repo_kinds(&r.state);
        let mut labels = row![].spacing(8);
        if kinds.is_empty() {
            labels = labels.push(text(tr::badge_none()).size(11).color(style::DIM).boxed());
        }
        for &k in &kinds {
            let (label, color) = label_color(k);
            labels = labels.push(text(label).size(11).color(color).wrapping(text::Wrapping::None).boxed());
        }
        let mut repo = column![
            row![
                text(r.name.clone()).size(12).color(style::TEXT),
                labels,
            ]
            .spacing(16)
            .align_y(Alignment::Center)
        ]
        .spacing(2);
        for d in kinds.iter().filter_map(|&k| short_detail(k, &r.state)) {
            repo = repo.push(text(d).size(11).color(style::DIM).boxed());
        }
        col = col.push(repo);
    }
    col.boxed()
}

impl ServerApp {
    /// The badge of a session row (nothing for sessions without repos).
    pub(crate) fn branch_badge(&self, badge: Option<&BranchBadge>, has_repos: bool) -> Option<El<'_>> {
        if !has_repos {
            return None;
        }
        let (label, color, tooltip) = match badge {
            None => (tr::badge_checking(), style::DIM, tr::badge_checking()),
            Some(BranchBadge::Failed(e)) => (tr::badge_failed(), style::DIM, crate::i18n::proto_error(e)),
            Some(BranchBadge::Known(b)) => match kind(b) {
                None => (tr::badge_none(), style::DIM, tr::badge_none_tip()),
                Some(k) => {
                    let (label, color) = label_color(k);
                    let tip_text = detail(k, b).unwrap_or_else(|| label.clone());
                    (label, color, tip_text)
                }
            },
        };
        let pill = container(
            text(label)
                .size(10)
                .color(color)
                .wrapping(text::Wrapping::None),
        )
            .padding([1, 6])
            .style(move |_| container::Style {
                background: Some(Color { a: 0.14, ..color }.into()),
                border: iced::Border {
                    radius: 8.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        // Each repo's facts when the server sent them (older servers: the aggregate's line).
        Some(match badge {
            Some(BranchBadge::Known(b)) if !b.repos.is_empty() => tip_el(pill.boxed(), repos_tip(&b.repos)),
            _ => tip(pill.boxed(), tooltip),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(f: impl FnOnce(&mut BranchState)) -> BranchState {
        let mut x = BranchState {
            dirty: Some(false),
            open_pr: Some(false),
            ..Default::default()
        };
        f(&mut x);
        x
    }

    #[test]
    fn the_most_pressing_state_wins() {
        assert_eq!(kind(&b(|_| {})), None);
        assert_eq!(kind(&b(|x| x.dirty = Some(true))), Some(Kind::Dirty));
        assert_eq!(kind(&b(|x| x.ahead = 2)), Some(Kind::Ahead));
        assert_eq!(kind(&b(|x| { x.ahead = 2; x.unpublished = true })), Some(Kind::Publish));
        assert_eq!(kind(&b(|x| { x.open_pr = Some(true); x.dirty = Some(true) })), Some(Kind::Pr));
        assert_eq!(kind(&b(|x| { x.open_pr = Some(true); x.pr_conflict = true })), Some(Kind::PrConflict));
        assert_eq!(kind(&b(|x| x.unlanded = 3)), Some(Kind::Unlanded));
        // Commits to push come before commits to merge.
        assert_eq!(kind(&b(|x| { x.unlanded = 3; x.ahead = 1 })), Some(Kind::Ahead));
        assert_eq!(kind(&b(|x| x.pr_merged = true)), Some(Kind::PrMerged));
        assert_eq!(kind(&b(|x| x.landed = Some(Landed::Parent))), Some(Kind::InParent));
        assert_eq!(kind(&b(|x| x.landed = Some(Landed::LocalBase))), Some(Kind::Merged));
        assert_eq!(kind(&b(|x| x.landed = Some(Landed::Base))), Some(Kind::Merged));
        // New edits after a merge show.
        assert_eq!(kind(&b(|x| { x.landed = Some(Landed::Base); x.dirty = Some(true) })), Some(Kind::Dirty));
        // A base deleted on the remote: after the things to do now, before commits and merges.
        let gone = |x: &mut BranchState| x.base_gone = Some("release/1".into());
        assert_eq!(kind(&b(|x| { gone(x); x.pr_merged = true; x.landed = Some(Landed::Base) })), Some(Kind::BaseGone));
        assert_eq!(kind(&b(|x| { gone(x); x.ahead = 1 })), Some(Kind::Ahead));
        assert_eq!(kind(&b(|x| { gone(x); x.open_pr = Some(true) })), Some(Kind::Pr));
    }

    #[test]
    fn a_repo_shows_every_state_it_is_in() {
        assert_eq!(repo_kinds(&b(|_| {})), []);
        assert_eq!(
            repo_kinds(&b(|x| { x.dirty = Some(true); x.ahead = 1; x.unlanded = 2 })),
            [Kind::Dirty, Kind::Ahead, Kind::Unlanded]
        );
        // An open PR stands for the commits it carries.
        assert_eq!(
            repo_kinds(&b(|x| { x.open_pr = Some(true); x.pr_conflict = true; x.unlanded = 2 })),
            [Kind::PrConflict]
        );
        assert_eq!(repo_kinds(&b(|x| { x.pr_merged = true; x.unlanded = 2 })), [Kind::PrMerged]);
        assert_eq!(
            repo_kinds(&b(|x| { x.dirty = Some(true); x.base_gone = Some("release/1".into()) })),
            [Kind::Dirty, Kind::BaseGone]
        );
        assert_eq!(repo_kinds(&b(|x| x.landed = Some(Landed::Parent))), [Kind::InParent]);
        assert_eq!(
            repo_kinds(&b(|x| { x.dirty = Some(true); x.landed = Some(Landed::Base) })),
            [Kind::Dirty, Kind::Merged]
        );
    }
}
