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
    // Agent canvases (canvas_ui.rs).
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
    // A canvas page's events switch (canvas_ui.rs): on, off.
    Broadcast,
    BroadcastOff,
    // A help popup's button (bot_profile_ui.rs: the hook's input and output).
    HelpCircle,
    // A folder entered through a command prefix (via_ui.rs): a container.
    Package,
    // A folder the account may not list (via_ui.rs: its popup).
    Lock,
    // The side panel's place row (target_bar.rs): copy a folder's path, an SSH account,
    // leave a folder entered behind a prefix.
    Copy,
    User,
    Logout,
}

const SOURCES: [&str; 72] = [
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
    include_str!("../assets/icons/broadcast.svg"),
    include_str!("../assets/icons/broadcast-off.svg"),
    include_str!("../assets/icons/help-circle.svg"),
    include_str!("../assets/icons/package.svg"),
    include_str!("../assets/icons/lock.svg"),
    include_str!("../assets/icons/copy.svg"),
    include_str!("../assets/icons/user.svg"),
    include_str!("../assets/icons/logout.svg"),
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

/// Bot faces (`meninx_core::bot::AVATARS`, the same order): Tabler name, file, search words.
pub const AVATARS: [(&str, &str, &str); 32] = [
    ("robot", include_str!("../assets/icons/robot.svg"), "로봇 봇"),
    ("message-chatbot", include_str!("../assets/icons/message-chatbot.svg"), "챗봇 대화"),
    ("brain", include_str!("../assets/icons/brain.svg"), "뇌 생각"),
    ("sparkles", include_str!("../assets/icons/sparkles.svg"), "반짝 마법"),
    ("eye", include_str!("../assets/icons/eye.svg"), "눈 감시"),
    ("telescope", include_str!("../assets/icons/telescope.svg"), "망원경 탐색"),
    ("radar", include_str!("../assets/icons/radar.svg"), "레이더 감시"),
    ("search", include_str!("../assets/icons/search.svg"), "검색 찾기"),
    ("bug", include_str!("../assets/icons/bug.svg"), "버그"),
    ("shield-check", include_str!("../assets/icons/shield-check.svg"), "보안 방패"),
    ("git-pull-request", include_str!("../assets/icons/git-pull-request.svg"), "PR 풀리퀘스트 리뷰"),
    ("code", include_str!("../assets/icons/code.svg"), "코드"),
    ("terminal-2", include_str!("../assets/icons/terminal-2.svg"), "터미널"),
    ("flask", include_str!("../assets/icons/flask.svg"), "실험"),
    ("rocket", include_str!("../assets/icons/rocket.svg"), "로켓 배포"),
    ("bolt", include_str!("../assets/icons/bolt.svg"), "번개 빠름"),
    ("book", include_str!("../assets/icons/book.svg"), "책 문서"),
    ("pencil", include_str!("../assets/icons/pencil.svg"), "연필 글쓰기"),
    ("clipboard-check", include_str!("../assets/icons/clipboard-check.svg"), "체크 할일"),
    ("list-check", include_str!("../assets/icons/list-check.svg"), "목록 할일"),
    ("chart-bar", include_str!("../assets/icons/chart-bar.svg"), "차트 통계"),
    ("bell", include_str!("../assets/icons/bell.svg"), "알림 종"),
    ("mail", include_str!("../assets/icons/mail.svg"), "메일"),
    ("calendar", include_str!("../assets/icons/calendar.svg"), "달력 일정"),
    ("compass", include_str!("../assets/icons/compass.svg"), "나침반"),
    ("planet", include_str!("../assets/icons/planet.svg"), "행성"),
    ("leaf", include_str!("../assets/icons/leaf.svg"), "잎 정리"),
    ("flame", include_str!("../assets/icons/flame.svg"), "불"),
    ("feather", include_str!("../assets/icons/feather.svg"), "깃털"),
    ("ghost", include_str!("../assets/icons/ghost.svg"), "유령"),
    ("cat", include_str!("../assets/icons/cat.svg"), "고양이"),
    ("dog", include_str!("../assets/icons/dog.svg"), "강아지 개"),
];

static AVATAR_HANDLES: LazyLock<Vec<svg::Handle>> = LazyLock::new(|| {
    AVATARS
        .iter()
        .map(|(_, s, _)| {
            let s = s.replace("stroke-width=\"2\"", &format!("stroke-width=\"{STROKE}\""));
            svg::Handle::from_memory(s.into_bytes())
        })
        .collect()
});

/// The bot face `name` (a Tabler name of [`AVATARS`]; an unknown one is the robot) at `size`
/// in `color`.
pub fn avatar<'a, M: 'a>(name: &str, size: f32, color: Color) -> Element<'a, M> {
    let i = AVATARS.iter().position(|(n, _, _)| *n == name).unwrap_or(0);
    svg(AVATAR_HANDLES[i].clone())
        .width(size)
        .height(size)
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
        assert_eq!(HANDLES.len(), Icon::Logout as usize + 1);
        for (name, s, _) in AVATARS {
            assert!(s.contains("viewBox=\"0 0 24 24\"") && s.contains("stroke-width=\"2\""), "{name}");
        }
        assert_eq!(AVATAR_HANDLES.len(), AVATARS.len());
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
