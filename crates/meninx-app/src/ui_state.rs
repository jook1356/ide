//! UI state remembered across restarts, in two parts (`docs/multi-server.md`):
//! - [`PcPrefs`] (`<data>/app.json`): what this PC's app keeps once for every server: language,
//!   fonts, the server list, closing behaviour and the layout of the window and the detail window.
//! - [`ServerUi`] (`<data>/servers/<id>/ui.json`): what the app keeps per server: its selected
//!   session and configuration, its session list's folds, its sessions' open detail items, its
//!   terminals' defaults and its browser routes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use meninx_i18n::LanguagePref;
use serde::{Deserialize, Serialize};

use crate::session_sort::SortCriterion;

/// Default share of the centre (terminal) in the centre+detail area.
pub const DEFAULT_SPLIT: f32 = 0.5;
/// Limits of the centre share while dragging the divider.
pub const SPLIT_RANGE: (f32, f32) = (0.2, 0.85);

/// What closing the window does with a local server's running sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloseAction {
    /// Ask when sessions are running (default).
    #[default]
    Ask,
    /// Exit the app; the daemon keeps the sessions running.
    Keep,
    /// Stop every session and the daemon, then exit.
    Stop,
}

/// How browser tabs draw their pages (Settings -> 이 PC -> 브라우저 방식, Windows only;
/// `docs/windowed-browser.md`). Read once at start: a change applies after a restart;
/// `MENINX_BROWSER_WINDOWED` overrides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserMode {
    /// A native child window per page (Chromium's own drag and drop, pop-ups, dialogs).
    Windowed,
    /// The off-screen texture drawn by the app (the default for now).
    Offscreen,
}

/// Font families picked in Settings (blank = the default). The UI font applies at the next
/// start; the code and terminal fonts at once.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FontPrefs {
    /// UI text (iced's default font).
    pub ui: String,
    /// Editor, diff, hashes and paths.
    pub code: String,
    /// Terminals.
    pub terminal: String,
}

/// Which font of [`FontPrefs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSlot {
    Ui,
    Code,
    Terminal,
}

impl FontPrefs {
    pub fn get(&self, slot: FontSlot) -> &str {
        match slot {
            FontSlot::Ui => &self.ui,
            FontSlot::Code => &self.code,
            FontSlot::Terminal => &self.terminal,
        }
    }

    pub fn set(&mut self, slot: FontSlot, name: &str) {
        let v = name.trim().to_owned();
        match slot {
            FontSlot::Ui => self.ui = v,
            FontSlot::Code => self.code = v,
            FontSlot::Terminal => self.terminal = v,
        }
    }
}

/// A page of the navigation rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Page {
    /// Session list, terminal and detail area.
    #[default]
    Work,
    /// Agent CLIs: detection, their default login and integration, their accounts
    /// (`agents_page.rs`; was the accounts page).
    #[serde(alias = "accounts")]
    Agents,
    Configurations,
    /// Repository folders the new-session dialog can browse.
    Repos,
    /// Registered widgets (Desk's 모드 page, `widgets_page.rs`).
    Widgets,
    /// Language, server and closing behaviour.
    Settings,
}

/// A tab of the settings page: what the shown server keeps (its daemon's settings) or what
/// this PC's app keeps for every server (`ui.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SettingsTab {
    /// Auto answers and permissions of the shown server.
    #[default]
    Server,
    /// Language, fonts, the server list and closing behaviour.
    Pc,
}

/// Id of Local in [`PcPrefs::current_server`] (never an entry's id).
pub const LOCAL_SERVER: &str = "local";

/// A server of the list besides Local (`docs/multi-server.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEntry {
    /// Stable id: also the folder of its UI state (`<data>/servers/<id>/ui.json`).
    pub id: String,
    pub name: String,
    /// How to reach it (never `Local`).
    #[serde(flatten)]
    pub pref: ServerPref,
    /// Connected at start and kept connected while another server is shown (else when picked).
    #[serde(default = "yes")]
    pub auto_connect: bool,
}

fn yes() -> bool {
    true
}

/// A new entry id from `base` (a name or host): a lowercase slug, unique among `taken`.
pub fn new_server_id(base: &str, taken: &[ServerEntry]) -> String {
    let mut slug = String::new();
    for c in base.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(32).collect();
    let slug = if slug.is_empty() { "server".to_owned() } else { slug };
    let free = |s: &str| s != LOCAL_SERVER && !taken.iter().any(|e| e.id == s);
    if free(&slug) {
        return slug;
    }
    (2..).map(|n| format!("{slug}-{n}")).find(|s| free(s)).unwrap_or(slug)
}

/// Which server the app connects to.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ServerPref {
    /// `meninx-server --stdio` next to `meninx.exe` (attaches to or starts the local daemon).
    #[default]
    Local,
    /// `ssh <host> <command>` (command empty = the host's newest installed server:
    /// `meninx_client::transport::DEFAULT_REMOTE_COMMAND`, or
    /// `meninx_client::remote_install::WINDOWS_SERVER_COMMAND` on a `windows` host).
    Ssh {
        host: String,
        #[serde(default)]
        command: String,
        /// The host is Windows (OpenSSH, `cmd.exe`): found by the server dialog's check.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        windows: bool,
    },
    /// A connection of `connections.rs` (`via`: `tailscale`, `wsl`, `docker` or one of
    /// `<data>/connections/*.toml`) to `host`; `command` as for SSH.
    Exec {
        via: String,
        host: String,
        #[serde(default)]
        command: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        windows: bool,
    },
}

/// Open items of one session's detail area.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DetailUi {
    /// Open items in order: `web`, `file:<path>`, `diff:s:<path>` (staged) /
    /// `diff:w:<path>` (working tree).
    pub open: Vec<String>,
    /// The item shown.
    pub active: Option<String>,
    /// Side panel tab: `changes`, `explore` or `search`.
    pub side: String,
}

/// Deserialize a field, falling back to its default when the value is invalid (so one bad
/// field does not reset the whole file).
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// What this PC's app keeps for every server (`<data>/app.json`; held once by [`crate::pc::Pc`]):
/// language, fonts, the server list, closing behaviour, the layout of the window and of the
/// detail window. Older versions kept these fields in `<data>/ui.json` beside Local's own
/// state: a missing `app.json` is read from there once ([`PcPrefs::load`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PcPrefs {
    /// Centre share of the centre+detail width (0..1).
    pub split_ratio: f32,
    /// Detail area collapsed to a thin strip.
    pub detail_collapsed: bool,
    /// The input box under agent terminals (`composer.rs`).
    pub composer_open: bool,
    /// UI language (`"system"` or a language code); missing in older files = system.
    pub language: LanguagePref,
    /// Closing the window: ask / keep sessions running / stop them and the server.
    #[serde(deserialize_with = "lenient")]
    pub on_close: CloseAction,
    /// The one server of older files: read once, moved into `servers` (never written).
    #[serde(deserialize_with = "lenient", skip_serializing)]
    pub server: ServerPref,
    /// Servers besides Local (`docs/multi-server.md`; `MENINX_REMOTE` replaces the list).
    #[serde(deserialize_with = "lenient")]
    pub servers: Vec<ServerEntry>,
    /// The shown server: [`LOCAL_SERVER`] or an id of `servers`.
    pub current_server: String,
    /// Fonts picked in Settings.
    #[serde(deserialize_with = "lenient")]
    pub fonts: FontPrefs,
    /// Page shown next to the navigation rail.
    #[serde(deserialize_with = "lenient")]
    pub page: Page,
    /// The settings page's tab.
    #[serde(deserialize_with = "lenient")]
    pub settings_tab: SettingsTab,
    /// The session list column of the work page is open.
    pub sessions_open: bool,
    /// The session list shows every configuration (Hermes Desk's 전체), grouped by configuration.
    pub sessions_all: bool,
    /// Session list sort criteria (empty = server order).
    #[serde(deserialize_with = "lenient")]
    pub session_sort: Vec<SortCriterion>,
    /// The self-update run whose result was already shown (`self_update.rs`).
    pub update_seen: Option<String>,
    /// The whole detail area in one window of its own (before detail windows were per item,
    /// `detail_hosts.rs`): read, no longer used.
    pub detail_detached: bool,
    /// A new detail window is pinned (owned by the app window: it stays in front of it and
    /// minimises with it, Desk's `region-pinned:detail`); the last pin set.
    pub detail_pinned: bool,
    /// The old single detail window's last place: read, no longer used (each window keeps
    /// its own, `detail_hosts::WinUi::geom`).
    #[serde(deserialize_with = "lenient")]
    pub detail_window: Option<WindowGeom>,
    /// How 열린 항목 shows in the detail window (Desk's `detail-rail`).
    #[serde(deserialize_with = "lenient")]
    pub detail_rail: RailPrefs,
    /// Width of the side panel (Changes / History / Explore), set by dragging its left edge
    /// (Desk's `changes-panel-width`); clamped to the window when drawn.
    pub side_width: f32,
    /// The side panel is hidden (the session header's toggle shows it again).
    pub side_hidden: bool,
    /// Width of the session / profile list, set by dragging its right edge; clamped to the
    /// window when drawn.
    pub list_width: f32,
    /// The Changes panel's 스크립트 section is folded, and its height (Desk's
    /// `scripts-collapsed` / `scripts-height`).
    pub scripts_collapsed: bool,
    pub scripts_height: f32,
    /// Explore's 파일 찾기 leaves gitignored files and folders out (Desk's
    /// `explore-search-hide-ignored`, on by default).
    pub explore_hide_ignored: bool,
    /// Browser 즐겨찾기, shared by every session and server (Desk's `browser-bookmarks.json`).
    #[serde(deserialize_with = "lenient")]
    pub bookmarks: Vec<Bookmark>,
    /// Where a browser tab's 개발자 도구 open, and their share of the pane when docked.
    #[serde(deserialize_with = "lenient")]
    pub devtools: DevToolsPrefs,
    /// 브라우저 방식 as picked in Settings; `None` (never picked) is the default,
    /// [`PcPrefs::browser_windowed`].
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub browser_mode: Option<BrowserMode>,
    /// Where tabs that a session's agent or another tab opened go (`tab_place.rs`).
    #[serde(deserialize_with = "lenient")]
    pub tab_place: TabPlacePrefs,
    /// The detached detail windows (`detail_hosts.rs`): the PC's, whichever server and
    /// session is shown; each server keeps which of its tabs are in which.
    #[serde(deserialize_with = "lenient")]
    pub frames: BTreeMap<crate::detail_hosts::WinNo, Frame>,
    /// The area where a tab of each kind (`PlaceKind::key`) was focused last: its window, 0
    /// for the app window. 같은 종류의 탭이 최근에 포커스된 영역 uses it while no tab of the kind
    /// is left (after a restart).
    #[serde(deserialize_with = "lenient")]
    pub kind_places: BTreeMap<String, crate::detail_hosts::WinNo>,
}

/// A detached detail window of this PC (`PcPrefs::frames`): it stays while sessions and
/// servers change, empty for a session with no tab in it.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    /// Hidden by the 상세 영역 toggle or its menu: it waits with its tabs.
    pub hidden: bool,
    /// Owned by the app window (stays in front of it, minimises with it).
    pub pinned: bool,
    /// Its last place (physical px with the DPI on Windows).
    pub geom: Option<WindowGeom>,
    /// Asleep: its tabs were not brought back by a restart (browser, preview and widget tabs
    /// are not kept), so it is not shown; a tab that remembers it (a widget's last place, a
    /// kind's last focused area) opens it again at its place. One still asleep at the next
    /// start is forgotten.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dormant: bool,
}

/// How a new tab that the person did not open picks its area (Settings -> 이 PC -> 새 탭
/// 위치, `tab_place.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlaceRule {
    /// 같은 종류의 탭이 최근에 포커스된 영역.
    #[default]
    KindFocused,
    /// 최근에 포커스된 영역.
    Focused,
    /// 마지막 위치 기억 (widgets only).
    Remember,
    /// 위젯 설정값을 따름 (widgets only: `widget.json` `placement`).
    Widget,
}

/// A change of [`TabPlacePrefs`] (Settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabPlaceSet {
    Rule(PlaceKind, PlaceRule),
    BesideSource(bool),
    NoRaise(bool),
    RevealHidden(bool),
}

/// The kinds of tab whose placement is a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaceKind {
    Browser,
    Preview,
    Widget,
    Terminal,
    /// Diffs of 변경 사항 and commits of 히스토리.
    Changes,
}

impl PlaceKind {
    /// Its key in `PcPrefs::kind_places`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Preview => "preview",
            Self::Widget => "widget",
            Self::Terminal => "terminal",
            Self::Changes => "changes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabPlacePrefs {
    /// A tab opened from another tab (a link in a terminal, a page's new window) goes into
    /// that tab's area.
    pub beside_source: bool,
    pub browser: PlaceRule,
    pub preview: PlaceRule,
    pub widget: PlaceRule,
    pub terminal: PlaceRule,
    pub changes: PlaceRule,
    /// Such a tab does not bring its window to the front nor take the keyboard.
    pub no_raise: bool,
    /// Such a tab shows its area again when that is hidden (the folded pane, a hidden window).
    pub reveal_hidden: bool,
}

impl Default for TabPlacePrefs {
    fn default() -> Self {
        Self {
            beside_source: true,
            browser: PlaceRule::KindFocused,
            preview: PlaceRule::KindFocused,
            widget: PlaceRule::Remember,
            terminal: PlaceRule::KindFocused,
            changes: PlaceRule::KindFocused,
            no_raise: true,
            reveal_hidden: false,
        }
    }
}

impl TabPlacePrefs {
    pub fn rule(&self, k: PlaceKind) -> PlaceRule {
        match k {
            PlaceKind::Browser => self.browser,
            PlaceKind::Preview => self.preview,
            PlaceKind::Widget => self.widget,
            PlaceKind::Terminal => self.terminal,
            PlaceKind::Changes => self.changes,
        }
    }

    pub fn apply(&mut self, s: TabPlaceSet) {
        match s {
            TabPlaceSet::Rule(k, r) => self.set_rule(k, r),
            TabPlaceSet::BesideSource(v) => self.beside_source = v,
            TabPlaceSet::NoRaise(v) => self.no_raise = v,
            TabPlaceSet::RevealHidden(v) => self.reveal_hidden = v,
        }
    }

    fn set_rule(&mut self, k: PlaceKind, r: PlaceRule) {
        // The widget rules mean nothing for other tabs.
        let r = match (k, r) {
            (PlaceKind::Widget, r) => r,
            (_, PlaceRule::Remember | PlaceRule::Widget) => PlaceRule::KindFocused,
            (_, r) => r,
        };
        match k {
            PlaceKind::Browser => self.browser = r,
            PlaceKind::Preview => self.preview = r,
            PlaceKind::Widget => self.widget = r,
            PlaceKind::Terminal => self.terminal = r,
            PlaceKind::Changes => self.changes = r,
        }
    }
}

/// What the app keeps for one server (`<data>/servers/<id>/ui.json`, Local's id is `local`;
/// held by that server's [`crate::app::ServerApp`]): its selection and lists, the open detail items of
/// its sessions, its terminals' defaults and its browser routes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerUi {
    /// Selected session id.
    pub selected: Option<String>,
    /// Configuration whose sessions the sidebar shows (`profile` in older files: profiles
    /// were migrated to configurations with the same slug).
    #[serde(alias = "profile")]
    pub configuration: Option<String>,
    /// Open detail items per session id.
    #[serde(deserialize_with = "lenient")]
    pub detail: BTreeMap<String, DetailUi>,
    /// Folded groups of the session list: configuration slugs, or [`LOGIN_GROUP`].
    #[serde(deserialize_with = "lenient")]
    pub folded_groups: BTreeSet<String>,
    /// Session list groups whose 보관함 (archived sessions) is unfolded; same keys as
    /// `folded_groups`, "" for the single block of one configuration.
    #[serde(deserialize_with = "lenient")]
    pub archive_open: BTreeSet<String>,
    /// Parent sessions whose children are folded in the session list.
    #[serde(deserialize_with = "lenient")]
    pub folded_families: BTreeSet<String>,
    /// The 스크립트 section's 즐겨찾기 per repo: script file (its path in the repo) → script
    /// names.
    #[serde(deserialize_with = "lenient")]
    pub script_favorites: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    /// Default shell of new terminals (☆ in "+ 새로 열기"; `None` = the server's first), and the
    /// last 공용 start folders.
    pub default_shell: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub recent_term_dirs: Vec<String>,
    /// Which hosts this server's browser tabs reach through the server
    /// (`docs/remote-browser.md`; loopback always does). Unused for Local.
    #[serde(deserialize_with = "lenient")]
    pub browser_routes: BrowserRoutes,
    /// Detached detail windows: their items, place, pin and hidden flag
    /// (`detail_hosts.rs`).
    #[serde(deserialize_with = "lenient")]
    pub detail_windows: BTreeMap<crate::detail_hosts::WinNo, crate::detail_hosts::WinUi>,
    /// Where each widget's tab was last (`tab_place.rs`, 마지막 위치 기억): its window
    /// number, 0 for the app window. A window that goes takes its entries with it.
    #[serde(deserialize_with = "lenient")]
    pub widget_places: BTreeMap<String, u32>,
}


/// Where a browser tab's DevTools open (the last place used) and their size when docked.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevToolsPrefs {
    pub dock: DevToolsDock,
    /// DevTools' share (0..1) of the pane's height (docked below) / width (docked right).
    pub bottom: f32,
    pub right: f32,
}

impl Default for DevToolsPrefs {
    fn default() -> Self {
        Self {
            dock: DevToolsDock::Bottom,
            bottom: 0.45,
            right: 0.45,
        }
    }
}

/// DevTools' share of the pane is kept in this range.
pub const DEVTOOLS_RANGE: (f32, f32) = (0.15, 0.85);

impl DevToolsPrefs {
    /// The docked share for `dock` (clamped; a broken value gives the default).
    pub fn share(&self, dock: DevToolsDock) -> f32 {
        let v = match dock {
            DevToolsDock::Right => self.right,
            _ => self.bottom,
        };
        if v.is_finite() { v.clamp(DEVTOOLS_RANGE.0, DEVTOOLS_RANGE.1) } else { 0.45 }
    }
}

/// Where DevTools open: docked below or right of the page, or in a window of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DevToolsDock {
    #[default]
    Bottom,
    Right,
    Window,
}

/// A remote server's browser routes (`meninx_client::browser_proxy::RouteRules`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserRoutes {
    /// 모든 주소를 서버로.
    pub all: bool,
    /// Route hosts (`jenkins.corp`, `*.corp`, `10.0.0.0/8`).
    pub hosts: Vec<String>,
}

impl BrowserRoutes {
    pub fn rules(&self) -> meninx_client::browser_proxy::RouteRules {
        meninx_client::browser_proxy::RouteRules {
            all: self.all,
            hosts: self.hosts.clone(),
        }
    }
}

/// A browser bookmark.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

/// The detached windows' tab list (Hermes Desk's `lib/detailRail.ts`), beside the content.
/// The app window's pane uses the header's popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RailPrefs {
    /// Legacy (the detail window could show the popover instead): unused, windows always show
    /// the list.
    pub mode: RailMode,
    pub side: RailSide,
    /// The list stays open beside the content (else an icon rail that opens on hover).
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RailMode {
    #[default]
    Tabs,
    Popover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RailSide {
    #[default]
    Left,
    Right,
}

/// Position and size of a window: logical pixels, or with `dpi` (Windows) the restored outer
/// rectangle in physical pixels on a monitor of that DPI (`meninx_web::Placement`), which does not
/// depend on the scale the window had when it was saved.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct WindowGeom {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// The monitor's DPI when saved: the rectangle is in physical pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi: Option<u32>,
    /// The window was maximised (`x` .. `height` are then its restored rectangle).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
}


/// Key of the login-terminal group in [`ServerUi::folded_groups`] (not a valid slug).
pub const LOGIN_GROUP: &str = ":login";

/// Key of the bots section in [`ServerUi::folded_groups`] (not a valid slug; `docs/bots.md`).
pub const BOT_GROUP: &str = ":bots";

/// Key of the sessions block (every family but the bots') in [`ServerUi::folded_groups`].
pub const SESSION_GROUP: &str = ":sessions";

impl Default for PcPrefs {
    fn default() -> Self {
        Self {
            split_ratio: DEFAULT_SPLIT,
            detail_collapsed: false,
            composer_open: true,
            language: LanguagePref::System,
            on_close: CloseAction::Ask,
            server: ServerPref::Local,
            servers: Vec::new(),
            current_server: LOCAL_SERVER.to_owned(),
            fonts: FontPrefs::default(),
            page: Page::Work,
            settings_tab: SettingsTab::Server,
            sessions_open: true,
            sessions_all: false,
            session_sort: Vec::new(),
            update_seen: None,
            detail_detached: false,
            detail_pinned: false,
            detail_window: None,
            detail_rail: RailPrefs::default(),
            side_width: crate::detail::SIDE_W,
            side_hidden: false,
            list_width: crate::app::SIDEBAR_W,
            scripts_collapsed: false,
            scripts_height: crate::scripts_view::DEFAULT_H,
            explore_hide_ignored: true,
            bookmarks: Vec::new(),
            devtools: DevToolsPrefs::default(),
            tab_place: TabPlacePrefs::default(),
            browser_mode: None,
            frames: BTreeMap::new(),
            kind_places: BTreeMap::new(),
        }
    }
}

/// `<data>/ui.json`: before the split, Local's state and the PC's fields in one file. Read
/// only when a new file is missing (the file is left as it is).
fn legacy_file(data_dir: &Path) -> PathBuf {
    data_dir.join("ui.json")
}

/// Read a JSON state file: `None` when missing; the defaults when unreadable (logged).
fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    Some(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        tracing::warn!("ignoring invalid {}: {e}", path.display());
        T::default()
    }))
}

/// Write a JSON state file atomically (temp file + rename). Errors are logged, not fatal.
fn write_json<T: Serialize>(value: &T, path: &Path) {
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_vec_pretty(value)
        .map_err(std::io::Error::other)
        .and_then(|bytes| {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, path)
        });
    if let Err(e) = result {
        tracing::warn!("saving {}: {e}", path.display());
    }
}

impl PcPrefs {
    pub fn file(data_dir: &Path) -> PathBuf {
        data_dir.join("app.json")
    }

    /// Load `app.json` (else the PC's fields of an older `ui.json`); missing or unreadable
    /// gives the defaults.
    pub fn load(data_dir: &Path) -> Self {
        Self::load_from(&Self::file(data_dir))
            .or_else(|| Self::load_from(&legacy_file(data_dir)))
            .unwrap_or_default()
    }

    /// Load a file (`None` when missing), normalised.
    fn load_from(path: &Path) -> Option<Self> {
        let mut p: PcPrefs = read_json(path)?;
        if !p.split_ratio.is_finite() {
            p.split_ratio = DEFAULT_SPLIT;
        }
        p.split_ratio = p.split_ratio.clamp(SPLIT_RANGE.0, SPLIT_RANGE.1);
        p.session_sort = crate::session_sort::normalized(&p.session_sort);
        p.migrate_servers();
        Some(p)
    }

    pub fn save(&self, data_dir: &Path) {
        write_json(self, &Self::file(data_dir));
    }

    /// The setting asks for windowed browsers: picked, else the default (off-screen until
    /// windowed becomes the default, roadmap stage 8).
    pub fn browser_windowed(&self) -> bool {
        self.browser_mode == Some(BrowserMode::Windowed)
    }

    /// The one server of an older file becomes the list's entry, shown; entries that are
    /// Local, without an id or repeated are dropped; an unknown current server is Local.
    fn migrate_servers(&mut self) {
        if let ServerPref::Ssh { host, command, windows } = std::mem::take(&mut self.server)
            && self.servers.is_empty()
        {
            let id = new_server_id(&host, &[]);
            self.servers.push(ServerEntry {
                id: id.clone(),
                name: host.clone(),
                pref: ServerPref::Ssh { host, command, windows },
                auto_connect: true,
            });
            self.current_server = id;
        }
        // The Windows server commands Meninx used to save with an entry: the entry is a
        // Windows host with the default command (chosen when connecting).
        for e in &mut self.servers {
            if let ServerPref::Ssh { command, windows, .. } | ServerPref::Exec { command, windows, .. } = &mut e.pref
                && meninx_client::remote_install::is_windows_command(command.trim())
            {
                command.clear();
                *windows = true;
            }
        }
        let mut seen = BTreeSet::new();
        self.servers.retain(|e| {
            !e.id.is_empty()
                && e.id != LOCAL_SERVER
                && e.pref != ServerPref::Local
                && seen.insert(e.id.clone())
        });
        if !self.servers.iter().any(|e| e.id == self.current_server) {
            self.current_server = LOCAL_SERVER.to_owned();
        }
    }
}

impl ServerUi {
    /// The UI state file of server `id` (Local's id is [`LOCAL_SERVER`]).
    pub fn file(data_dir: &Path, id: &str) -> PathBuf {
        data_dir.join("servers").join(id).join("ui.json")
    }

    /// Load server `id`'s file; Local's falls back to an older `ui.json`. Missing or
    /// unreadable gives the defaults.
    pub fn load(data_dir: &Path, id: &str) -> Self {
        read_json(&Self::file(data_dir, id))
            .or_else(|| (id == LOCAL_SERVER).then(|| read_json(&legacy_file(data_dir))).flatten())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) {
        write_json(self, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("MENINX_TEST_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("meninx-app-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        base
    }

    #[test]
    fn servers() {
        let e = |id: &str| ServerEntry {
            id: id.into(),
            name: id.into(),
            pref: ServerPref::Ssh {
                host: id.into(),
                command: String::new(),
                windows: false,
            },
            auto_connect: true,
        };
        assert_eq!(new_server_id("me@Dev Box", &[]), "me-dev-box");
        assert_eq!(new_server_id("local", &[]), "local-2");
        assert_eq!(new_server_id("한글", &[]), "server");
        assert_eq!(new_server_id("a", &[e("a"), e("a-2")]), "a-3");

        // An older single server becomes the shown entry.
        let mut s: PcPrefs =
            serde_json::from_str(r#"{"server": {"kind": "ssh", "host": "me@h", "command": "x"}}"#)
                .unwrap();
        s.migrate_servers();
        assert_eq!(s.current_server, "me-h");
        assert_eq!(
            s.servers,
            [ServerEntry {
                id: "me-h".into(),
                name: "me@h".into(),
                pref: ServerPref::Ssh {
                    host: "me@h".into(),
                    command: "x".into(),
                    windows: false,
                },
                auto_connect: true,
            }]
        );
        let json = serde_json::to_value(&s).unwrap();
        assert!(json.get("server").is_none());
        assert_eq!(json["servers"][0]["kind"], "ssh");

        // Bad entries are dropped; an unknown current server is Local.
        let mut s: PcPrefs = serde_json::from_str(
            r#"{"servers": [{"id": "a", "name": "A", "kind": "ssh", "host": "h"},
                            {"id": "a", "name": "again", "kind": "ssh", "host": "h2"},
                            {"id": "local", "name": "L", "kind": "ssh", "host": "h3"},
                            {"id": "b", "name": "B", "kind": "local"}],
                "current_server": "zz"}"#,
        )
        .unwrap();
        s.migrate_servers();
        assert_eq!(s.servers.len(), 1);
        assert_eq!((s.servers[0].name.as_str(), s.servers[0].auto_connect), ("A", true));
        assert_eq!(s.current_server, LOCAL_SERVER);

        // A saved Windows server command (older and current) becomes a Windows host with the
        // default command; another command stays.
        let v1 = meninx_client::remote_install::WINDOWS_SERVER_COMMAND_V1;
        let v2 = meninx_client::remote_install::WINDOWS_SERVER_COMMAND;
        let mut s: PcPrefs = serde_json::from_value(serde_json::json!({"servers": [
            {"id": "a", "name": "A", "kind": "ssh", "host": "h", "command": v1},
            {"id": "b", "name": "B", "kind": "exec", "via": "tailscale", "host": "h", "command": v2},
            {"id": "c", "name": "C", "kind": "ssh", "host": "h", "command": "x"}]}))
        .unwrap();
        s.migrate_servers();
        let got: Vec<_> = s.servers.iter().map(|e| e.pref.clone()).collect();
        assert_eq!(
            got,
            [
                ServerPref::Ssh { host: "h".into(), command: String::new(), windows: true },
                ServerPref::Exec { via: "tailscale".into(), host: "h".into(), command: String::new(), windows: true },
                ServerPref::Ssh { host: "h".into(), command: "x".into(), windows: false },
            ]
        );
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["servers"][0]["windows"], true);
        assert!(json["servers"][2].get("windows").is_none());
    }

    #[test]
    fn round_trip_and_defaults() {
        let base = scratch("rt");
        assert_eq!(PcPrefs::load(&base), PcPrefs::default());
        assert_eq!(ServerUi::load(&base, LOCAL_SERVER), ServerUi::default());

        let p = PcPrefs {
            split_ratio: 0.42,
            detail_collapsed: true,
            side_hidden: true,
            language: LanguagePref::Fixed(meninx_i18n::Lang::Ko),
            on_close: CloseAction::Keep,
            page: Page::Repos,
            settings_tab: SettingsTab::Pc,
            sessions_open: false,
            sessions_all: true,
            session_sort: vec![crate::session_sort::SortCriterion {
                key: crate::session_sort::SortKey::Updated,
                dir: crate::session_sort::SortDir::Desc,
            }],
            detail_detached: true,
            detail_pinned: true,
            detail_window: Some(WindowGeom {
                x: 120.0,
                y: -40.0,
                width: 900.0,
                height: 640.0,
                dpi: Some(144),
                maximized: true,
            }),
            servers: vec![ServerEntry {
                id: "devbox".into(),
                name: "Dev box".into(),
                pref: ServerPref::Ssh {
                    host: "me@devbox".into(),
                    command: "/opt/meninx/meninx-server --stdio".into(),
                    windows: false,
                },
                auto_connect: false,
            }],
            current_server: "devbox".into(),
            fonts: FontPrefs {
                ui: "Pretendard".into(),
                code: "D2Coding".into(),
                terminal: String::new(),
            },
            browser_mode: Some(BrowserMode::Windowed),
            ..Default::default()
        };
        p.save(&base);
        assert_eq!(PcPrefs::load(&base), p);
        assert!(PcPrefs::load(&base).browser_windowed());

        let mut s = ServerUi {
            selected: Some("abc".into()),
            folded_groups: [LOGIN_GROUP.to_owned()].into(),
            ..Default::default()
        };
        s.detail.insert(
            "abc".into(),
            DetailUi {
                open: vec!["file:src/한글.ts".into()],
                active: Some("file:src/한글.ts".into()),
                side: "search".into(),
            },
        );
        s.save_to(&ServerUi::file(&base, LOCAL_SERVER));
        assert_eq!(ServerUi::load(&base, LOCAL_SERVER), s);
        // Each server has its own file.
        assert_eq!(ServerUi::load(&base, "devbox"), ServerUi::default());

        // Partial / older files fill in defaults; out-of-range ratios are clamped.
        let file = PcPrefs::file(&base);
        std::fs::write(&file, r#"{"split_ratio": 5.0}"#).unwrap();
        let l = PcPrefs::load(&base);
        assert_eq!(l.split_ratio, SPLIT_RANGE.1);
        assert!(!l.detail_collapsed);
        assert_eq!((l.page, l.sessions_open), (Page::Work, true));
        assert_eq!(l.language, LanguagePref::System);
        std::fs::write(&file, r#"{"language": "xx", "split_ratio": 0.5}"#).unwrap();
        let l = PcPrefs::load(&base);
        assert_eq!((l.language, l.split_ratio), (LanguagePref::System, 0.5));
        std::fs::write(&file, r#"{"language": "en"}"#).unwrap();
        assert_eq!(PcPrefs::load(&base).language, LanguagePref::Fixed(meninx_i18n::Lang::En));
        // 브라우저 방식: unset (older files) and unknown values are the default; unset is not
        // written, so the default can change later (roadmap stage 8).
        assert_eq!((l.browser_mode, l.browser_windowed()), (None, false));
        assert!(serde_json::to_value(&l).unwrap().get("browser_mode").is_none());
        std::fs::write(&file, r#"{"browser_mode": "sideways"}"#).unwrap();
        assert_eq!(PcPrefs::load(&base).browser_mode, None);
        std::fs::write(&file, r#"{"browser_mode": "offscreen"}"#).unwrap();
        let l2 = PcPrefs::load(&base);
        assert_eq!((l2.browser_mode, l2.browser_windowed()), (Some(BrowserMode::Offscreen), false));

        // Invalid values of the new fields fall back to their defaults only.
        std::fs::write(
            &file,
            r#"{"on_close": "explode", "server": {"kind": "ftp"}, "page": "nowhere", "split_ratio": 0.5}"#,
        )
        .unwrap();
        let l = PcPrefs::load(&base);
        assert_eq!(
            (l.on_close, l.servers.is_empty(), l.page, l.split_ratio),
            (CloseAction::Ask, true, Page::Work, 0.5)
        );
        // A broken window geometry is dropped; the detached / pin flags stay.
        std::fs::write(
            &file,
            r#"{"detail_detached": true, "detail_pinned": true, "detail_window": {"x": "a"}}"#,
        )
        .unwrap();
        let l = PcPrefs::load(&base);
        assert_eq!((l.detail_detached, l.detail_pinned, l.detail_window), (true, true, None));
        std::fs::write(&file, r#"{"on_close": "stop", "server": {"kind": "ssh", "host": "h"}}"#).unwrap();
        let l = PcPrefs::load(&base);
        assert_eq!(l.on_close, CloseAction::Stop);
        assert_eq!((l.servers.len(), l.current_server.as_str()), (1, "h"));

        std::fs::write(&file, "not json").unwrap();
        assert_eq!(PcPrefs::load(&base), PcPrefs::default());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn older_ui_json_is_split() {
        // Before the split `<data>/ui.json` held Local's state and the PC's fields: both new
        // files are read from it while missing, and it is left as it is.
        let base = scratch("legacy");
        std::fs::create_dir_all(&base).unwrap();
        let old = r#"{"selected": "s1", "profile": "dev", "split_ratio": 0.3, "page": "repos",
                      "folded_groups": [":login"], "servers": [{"id": "a", "name": "A", "kind": "ssh", "host": "h"}],
                      "current_server": "a", "bookmarks": [{"url": "u", "title": "t"}]}"#;
        std::fs::write(base.join("ui.json"), old).unwrap();
        let p = PcPrefs::load(&base);
        assert_eq!((p.split_ratio, p.page, p.current_server.as_str()), (0.3, Page::Repos, "a"));
        assert_eq!((p.servers.len(), p.bookmarks.len()), (1, 1));
        let s = ServerUi::load(&base, LOCAL_SERVER);
        assert_eq!((s.selected.as_deref(), s.configuration.as_deref()), (Some("s1"), Some("dev")));
        assert!(s.folded_groups.contains(LOGIN_GROUP));
        // Another server never reads Local's old file.
        assert_eq!(ServerUi::load(&base, "a"), ServerUi::default());
        // Once written, the new files win.
        PcPrefs { split_ratio: 0.7, ..p }.save(&base);
        assert_eq!(PcPrefs::load(&base).split_ratio, 0.7);
        assert_eq!(std::fs::read_to_string(base.join("ui.json")).unwrap(), old);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn accounts_page_reads_as_agents() {
        // The accounts page became the agents page; a saved "accounts" opens it.
        assert_eq!(serde_json::from_str::<Page>("\"accounts\"").unwrap(), Page::Agents);
        assert_eq!(serde_json::to_string(&Page::Agents).unwrap(), "\"agents\"");
    }
}
