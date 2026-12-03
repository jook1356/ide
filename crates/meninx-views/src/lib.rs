//! Client-side iced views fed by plain view models (no protocol types): the owner maps its data
//! (e.g. `meninx-proto` messages) to these models, keeps each view's state struct, forwards the
//! view's messages to its `update` and acts on the returned events.
//!
//! - [`FileTree`]: lazy file tree ([`TreeEntry`] → [`TreeEvent`]).
//! - [`CodeView`]: file viewer/editor with highlighting, find, go-to-line, save/revert,
//!   Ctrl+click ([`CodeEvent`]).
//! - [`DiffView`]: unified / side-by-side diff of [`DiffFile`]s with word highlights and
//!   collapsible unchanged regions.
//! - [`ChangesList`]: staged / unstaged / untracked groups ([`ChangeEntry`] → [`ChangesEvent`]).
//!
//! Every `update` returns `(Task<Msg>, Option<Event>)`: map the task into your message type and
//! handle the event. All user-visible strings come from `meninx_i18n::tr`.

pub mod changes;
pub mod code;
pub mod diff;
pub mod drop_zone;
pub mod editor;
pub mod icons;
mod interact;
mod reorder;
pub mod syntax;
pub mod theme;
pub mod tree;
mod vlist;

pub use changes::{ChangeEntry, ChangeGroup, ChangesEvent, ChangesList, ChangesMessage};
pub use code::{CodeEvent, CodeMessage, CodeView};
pub use diff::{DiffFile, DiffLine, DiffMode, DiffView, DiffViewEvent, DiffViewMessage, Hunk, LineKind};
pub use drop_zone::{drop_zone, zone_at, zone_scope};
pub use interact::Interact;
pub use reorder::Reorder;
pub use vlist::{BAR_ROOM, bar as scroll_bar, scroll, scroll_style};
pub use tree::{FileTree, MenuAction, TreeEntry, TreeEvent, TreeMessage};

use iced::Color;

/// Where a context menu of size `menu` opened at `at` goes inside `area` (both relative to the
/// same origin): right of / below the pointer when it fits, else flipped to the left of / above
/// it (not squeezed against the edge, which wrapped its labels), never past the top-left corner.
pub fn menu_origin(at: iced::Point, menu: iced::Size, area: iced::Size) -> iced::Point {
    const MARGIN: f32 = 4.0;
    let flip = |p: f32, len: f32, room: f32| {
        if p + len + MARGIN <= room {
            p
        } else {
            (p - len).min(room - len - MARGIN).max(0.0)
        }
    };
    iced::Point::new(flip(at.x, menu.width, area.width), flip(at.y, menu.height, area.height))
}

/// Git status of a file (tree badge, changes list letter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitStatus {
    Modified,
    Added,
    Deleted,
    Untracked,
    Renamed,
    Conflicted,
}

impl GitStatus {
    /// One-letter badge (`M A D U R !`).
    pub fn letter(self) -> char {
        match self {
            GitStatus::Modified => 'M',
            GitStatus::Added => 'A',
            GitStatus::Deleted => 'D',
            GitStatus::Untracked => 'U',
            GitStatus::Renamed => 'R',
            GitStatus::Conflicted => '!',
        }
    }

    pub fn color(self) -> Color {
        match self {
            GitStatus::Modified => theme::GIT_MODIFIED,
            GitStatus::Added | GitStatus::Untracked => theme::GIT_ADDED,
            GitStatus::Deleted => theme::GIT_DELETED,
            GitStatus::Renamed => theme::GIT_RENAMED,
            GitStatus::Conflicted => theme::GIT_CONFLICT,
        }
    }

    /// Translated name (tooltips).
    pub fn label(self) -> String {
        use meninx_i18n::tr;
        match self {
            GitStatus::Modified => tr::git_modified(),
            GitStatus::Added => tr::git_added(),
            GitStatus::Deleted => tr::git_deleted(),
            GitStatus::Untracked => tr::git_untracked(),
            GitStatus::Renamed => tr::git_renamed(),
            GitStatus::Conflicted => tr::git_conflicted(),
        }
    }
}
