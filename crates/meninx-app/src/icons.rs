//! Tabler icons (MIT, `assets/icons/`, unmodified files from github.com/tabler/tabler-icons)
//! drawn with iced's `svg` widget. Drawn like `@tabler/icons-react` with `stroke={1.5}`: the
//! files' `stroke-width="2"` is replaced when they are loaded; the colour comes from the style.

use std::sync::LazyLock;

use iced::widget::svg;
use iced::{Color, Element, Widget as _};

/// Icons used by the navigation rail, the side panel and the detail window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Messages,
    Key,
    Stack2,
    GitBranch,
    Settings,
    SidebarCollapse,
    SidebarExpand,
    FolderOpen,
    ArrowsSort,
    Search,
    GitCommit,
    ArrowUp,
    ChevronRight,
    ChevronDown,
    // Changes / History tab actions (changes_view.rs).
    Check,
    Minus,
    Archive,
    ArrowBackUp,
    ArrowRight,
    PackageExport,
    CopyCheck,
    Trash,
    Cloud,
    Plus,
    Folder,
    Refresh,
    // Detail window (detail_window.rs).
    WindowMaximize,
    Pin,
    /// Tabler's filled pin (no stroke).
    PinFilled,
    ArrowBarToLeft,
    // Changes panel's 스크립트 section (scripts_view.rs).
    ChevronsDown,
    ChevronsUp,
    /// Tabler's filled player-play (no stroke).
    PlayerPlayFilled,
    // App footer (self_update.rs).
    Hammer,
    // Session list edit mode (session_edit.rs).
    ListCheck,
    Dots,
    // Notification centre (notice_view.rs).
    Bell,
    InfoCircle,
    CircleCheck,
    AlertTriangle,
    CircleX,
    X,
    Checks,
    // Widgets (widgets_ui.rs, widgets_page.rs).
    Puzzle,
    // Agent previews (previews_ui.rs).
    Eye,
    // User terminals opened as administrator (uterm.rs).
    Shield,
    // Script favourites (scripts_view.rs).
    Star,
    /// `star.svg` filled in when loaded (Tabler's own filled star has another shape).
    StarFilled,
    // Agents page (agents_page.rs).
    Robot,
    // A remote server's browser tab: its page went through the server / opened from this PC
    // (the route badge, remote_browser.rs).
    Server,
    DeviceLaptop,
    // A page without a favicon (browser.rs `globe`).
    World,
    // The detail header's buttons (view.rs `svg_button`): back, developer tools, hide.
    ArrowLeft,
    Code,
    ChevronsRight,
    // Running work (notice_view.rs), turned by [`spinner`].
    Loader,
    // The detail area's file bar (detail_view.rs `file_bar`): save mine, compare with the disk.
    DeviceFloppy,
    GitCompare,
    // Rename a bookmark (uterm.rs 새로 열기 menu).
    Pencil,
    // Where docked DevTools go (devtools_ui.rs): below, right, a window of their own.
    LayoutBottombar,
    LayoutSidebarRight,
    AppWindow,
    // A terminal's tab (detail_view.rs `item_icon`).
    Terminal2,
    // Session sort criteria order (view.rs `sort_control`), the folder picker's parent folder.
    ChevronUp,
    CornerLeftUp,
}

const SOURCES: [&str; 65] = [
    include_str!("../assets/icons/messages.svg"),
    include_str!("../assets/icons/key.svg"),
    include_str!("../assets/icons/stack-2.svg"),
    include_str!("../assets/icons/git-branch.svg"),
    include_str!("../assets/icons/settings.svg"),
    include_str!("../assets/icons/layout-sidebar-left-collapse.svg"),
    include_str!("../assets/icons/layout-sidebar-left-expand.svg"),
    include_str!("../assets/icons/folder-open.svg"),
    include_str!("../assets/icons/arrows-sort.svg"),
    include_str!("../assets/icons/search.svg"),
    include_str!("../assets/icons/git-commit.svg"),
    include_str!("../assets/icons/arrow-up.svg"),
    include_str!("../assets/icons/chevron-right.svg"),
    include_str!("../assets/icons/chevron-down.svg"),
    include_str!("../assets/icons/check.svg"),
    include_str!("../assets/icons/minus.svg"),
    include_str!("../assets/icons/archive.svg"),
    include_str!("../assets/icons/arrow-back-up.svg"),
    include_str!("../assets/icons/arrow-right.svg"),
    include_str!("../assets/icons/package-export.svg"),
    include_str!("../assets/icons/copy-check.svg"),
    include_str!("../assets/icons/trash.svg"),
    include_str!("../assets/icons/cloud.svg"),
    include_str!("../assets/icons/plus.svg"),
    include_str!("../assets/icons/folder.svg"),
    include_str!("../assets/icons/refresh.svg"),
    include_str!("../assets/icons/window-maximize.svg"),
    include_str!("../assets/icons/pin.svg"),
    include_str!("../assets/icons/pin-filled.svg"),
    include_str!("../assets/icons/arrow-bar-to-left.svg"),
    include_str!("../assets/icons/chevrons-down.svg"),
    include_str!("../assets/icons/chevrons-up.svg"),
    include_str!("../assets/icons/player-play-filled.svg"),
    include_str!("../assets/icons/hammer.svg"),
    include_str!("../assets/icons/list-check.svg"),
    include_str!("../assets/icons/dots.svg"),
    include_str!("../assets/icons/bell.svg"),
    include_str!("../assets/icons/info-circle.svg"),
    include_str!("../assets/icons/circle-check.svg"),
    include_str!("../assets/icons/alert-triangle.svg"),
    include_str!("../assets/icons/circle-x.svg"),
    include_str!("../assets/icons/x.svg"),
    include_str!("../assets/icons/checks.svg"),
    include_str!("../assets/icons/puzzle.svg"),
    include_str!("../assets/icons/eye.svg"),
    include_str!("../assets/icons/shield.svg"),
    include_str!("../assets/icons/star.svg"),
    include_str!("../assets/icons/star.svg"),
    include_str!("../assets/icons/robot.svg"),
    include_str!("../assets/icons/server.svg"),
    include_str!("../assets/icons/device-laptop.svg"),
    include_str!("../assets/icons/world.svg"),
    include_str!("../assets/icons/arrow-left.svg"),
    include_str!("../assets/icons/code.svg"),
    include_str!("../assets/icons/chevrons-right.svg"),
    include_str!("../assets/icons/loader-2.svg"),
    include_str!("../assets/icons/device-floppy.svg"),
    include_str!("../assets/icons/git-compare.svg"),
    include_str!("../assets/icons/pencil.svg"),
    include_str!("../assets/icons/layout-bottombar.svg"),
    include_str!("../assets/icons/layout-sidebar-right.svg"),
    include_str!("../assets/icons/app-window.svg"),
    include_str!("../assets/icons/terminal-2.svg"),
    include_str!("../assets/icons/chevron-up.svg"),
    include_str!("../assets/icons/corner-left-up.svg"),
];

/// Stroke width the icons are drawn with (in the 24-unit view box).
const STROKE: &str = "1.5";

/// History's unpushed mark: Desk draws its arrow with `stroke={2.5}`.
const STROKE_BOLD: &str = "2.5";

static HANDLES: LazyLock<Vec<svg::Handle>> = LazyLock::new(|| {
    SOURCES
        .iter()
        .enumerate()
        .map(|(i, s)| {
            // Checkbox marks are bold like Mantine's.
            let bold = [Icon::ArrowUp, Icon::Check, Icon::Minus].map(|x| x as usize);
            let w = if bold.contains(&i) { STROKE_BOLD } else { STROKE };
            let mut s = s.replace("stroke-width=\"2\"", &format!("stroke-width=\"{w}\""));
            // The filled star is the outline star filled in: same shape and size as ☆.
            if i == Icon::StarFilled as usize {
                s = filled_in(&s);
            }
            svg::Handle::from_memory(s.into_bytes())
        })
        .collect()
});

/// An outline icon filled in: only the `<svg>` element's `fill="none"` (the first) becomes
/// `currentColor`; Tabler's invisible 24×24 box path keeps its own `fill="none"`.
fn filled_in(s: &str) -> String {
    s.replacen("fill=\"none\"", "fill=\"currentColor\"", 1)
}

fn handle(icon: Icon) -> svg::Handle {
    HANDLES[icon as usize].clone()
}

/// The icon at `size` logical pixels in `color`.
pub fn icon<'a, M: 'a>(icon: Icon, size: f32, color: Color) -> Element<'a, M> {
    svg(handle(icon))
        .width(size)
        .height(size)
        .style(move |_, _| svg::Style { color: Some(color) })
        .boxed()
}

/// Turns per second of [`spinner`].
const SPIN_HZ: f32 = 1.2;

/// How often a shown spinner is redrawn (the app's subscription while work runs).
pub const SPIN_FRAME: std::time::Duration = std::time::Duration::from_millis(80);

/// A turning loader at `size` in `color`. Its angle follows the clock, so it moves while
/// something redraws the view every [`SPIN_FRAME`].
pub fn spinner<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    static START: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);
    let turns = START.elapsed().as_secs_f32() * SPIN_HZ;
    let angle = turns.fract() * std::f32::consts::TAU;
    svg(handle(Icon::Loader))
        .width(size)
        .height(size)
        .rotation(iced::Radians(angle))
        .style(move |_, _| svg::Style { color: Some(color) })
        .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_tabler_outlines_with_thin_strokes() {
        for (i, s) in SOURCES.iter().enumerate() {
            assert!(s.contains("viewBox=\"0 0 24 24\""));
            if [Icon::PinFilled, Icon::PlayerPlayFilled].map(|x| x as usize).contains(&i) {
                assert!(s.contains("fill=\"currentColor\"") && !s.contains("stroke=\"currentColor\""));
                continue;
            }
            assert!(s.contains("stroke=\"currentColor\""));
            assert!(s.contains("stroke-width=\"2\""));
        }
        assert_eq!(HANDLES.len(), Icon::CornerLeftUp as usize + 1);
    }

    #[test]
    fn the_filled_star_fills_the_star_only() {
        let s = filled_in(SOURCES[Icon::StarFilled as usize]);
        let root = &s[..s.find('>').unwrap()];
        assert!(root.contains("fill=\"currentColor\""));
        // The box path stays unfilled (filling it drew a square).
        assert!(s.contains("d=\"M0 0h24v24H0z\" fill=\"none\""));
    }
}
