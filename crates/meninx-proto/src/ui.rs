//! What an app shows of a session (`ui.report`, protocol 40; `docs/open-file.md`): the tab in
//! use and the explorer's selection, so the session's agent can be told "this file" by
//! `meninx_session`. Paths and kinds only, never content.

use serde::{Deserialize, Serialize};

/// The agent tool that opens a file of its session in the app's editor
/// (`Notify::AgentRequest`; the daemon resolves and checks the path first).
pub const AGENT_TOOL_OPEN_FILE: &str = "meninx_open_file";

/// What an app shows: the selected session, its tab in use and its explorer's selection.
/// `session` `None`: the app shows no session (its earlier report no longer holds).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiState {
    pub session: Option<String>,
    /// The shown tab of the window used last (the app window's pane or a detached window).
    pub tab: Option<UiTab>,
    /// The root the explorer shows: a `SessionRepo::repo` or a `ViaRootInfo::key` (`""`: none).
    pub explorer_root: String,
    /// The explorer's selected entries (of `explorer_root`).
    pub selected: Vec<UiEntry>,
}

/// A detail tab.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTab {
    pub kind: UiTabKind,
    /// File, diff, compare, commit: the repo or entered root (`SessionRepo::repo` /
    /// `ViaRootInfo::key`).
    pub root: String,
    /// File, diff, compare, a commit's file: the root-relative path.
    pub path: String,
    /// Commit: its hash. Terminal, canvas, widget: its id.
    pub id: String,
    /// File: the cursor (1-based; 0: unknown).
    pub line: u32,
    pub column: u32,
    /// File: unsaved edits.
    pub dirty: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiTabKind {
    #[default]
    File,
    Diff,
    Commit,
    Terminal,
    Browser,
    Canvas,
    Widget,
}

impl UiTabKind {
    pub fn as_str(self) -> &'static str {
        match self {
            UiTabKind::File => "file",
            UiTabKind::Diff => "diff",
            UiTabKind::Commit => "commit",
            UiTabKind::Terminal => "terminal",
            UiTabKind::Browser => "browser",
            UiTabKind::Canvas => "canvas",
            UiTabKind::Widget => "widget",
        }
    }
}

/// A selected explorer entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiEntry {
    /// Root-relative path.
    pub path: String,
    pub dir: bool,
}

/// Most selected entries one report carries.
pub const UI_SELECTED_MAX: usize = 50;
