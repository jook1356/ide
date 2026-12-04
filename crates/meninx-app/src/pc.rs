//! The app's own state (`docs/multi-server.md`): what this PC's app has once, whichever server
//! is shown. [`crate::shell::Shell`] owns the one [`Pc`]; every server's [`crate::app::ServerApp`] gets it
//! as context (`ServerApp::update(&mut pc, ..)`, `ServerApp::view(&pc)`), so no server keeps a copy.
//!
//! - [`PcPrefs`]: the remembered part (`<data>/app.json`), saved by the shell after a change.
//! - The rest lives while the app runs: self-update, the servers' summaries for the title bar,
//!   ssh's questions, the fonts in effect.

use std::path::PathBuf;

use iced::{Point, Size, keyboard, window};
use meninx_term::TermConfig;
use meninx_web::WebRuntime;

use crate::shell::ServerBrief;
use crate::ui_state::PcPrefs;

pub struct Pc {
    pub data_dir: PathBuf,
    pub runtime: WebRuntime,
    /// This PC's browser context (`meninx_web::BrowserContext::local`), made on first use:
    /// tabs of Local and of servers without a browser proxy. `Err` once making it failed
    /// (logged; those tabs then use CEF's global context).
    local_web: Option<Result<meninx_web::BrowserContext, ()>>,
    pub prefs: PcPrefs,
    /// `prefs` as last written to `app.json`.
    saved: PcPrefs,
    /// Meninx 빌드 후 재시작 (`self_update.rs`): one run per PC.
    pub update: crate::self_update::SelfUpdate,
    /// Every server for the title bar's menu (the shell refreshes it).
    pub servers: Vec<ServerBrief>,
    /// The shown server's id (the shell keeps it).
    pub shown: String,
    /// `MENINX_REMOTE` replaces the server list: that server (settings -> 이 PC says so).
    pub env_remote: Option<String>,
    /// The rail page button under the pointer (on its own page it shows the list toggle icon).
    pub rail_hover: Option<crate::ui_state::Page>,
    /// The app's dialog (`pc_dialogs.rs`), over whichever server is shown.
    pub modal: Option<crate::pc_dialogs::PcModal>,
    /// The title bar's server menu is open.
    pub server_menu: bool,
    /// The other servers' question badge is in its faded blink step (`server_menu.rs`).
    pub blink_dim: bool,
    /// The notification centre (`notices.rs`, `notice_view.rs`): one for the app, each notice
    /// tagged with the server it is about.
    pub notices: crate::notice_view::AppNotices,
    /// The bell's list is open.
    pub notice_open: bool,
    /// What the self-update notice last showed (`notice_view.rs` `sync_update_notice`).
    pub update_sig: Option<String>,
    /// ssh's questions of every server (`askpass_ui.rs`); the first is shown over the window.
    pub ask: crate::askpass_ui::AskpassUi,
    /// Terminal look (its font from `prefs.fonts.terminal`).
    pub term_config: TermConfig,
    /// Settings page: the font pickers (UI, code, terminal), listing the installed families.
    pub font_pickers: [iced::widget::combo_box::State<String>; 3],
    /// The browser mode in effect (`meninx_web::windowed_requested`, fixed at start: a change
    /// of 브라우저 방식 applies after a restart).
    pub boot_windowed: bool,
    /// `MENINX_BROWSER_WINDOWED` fixes the browser mode (Settings says so).
    pub env_windowed: Option<bool>,
    /// The UI font in effect (read at start; a change applies after a restart).
    pub boot_ui_font: String,
    /// The app window: one, whichever server it shows.
    pub win: AppWindow,
    /// The detached detail windows while open (`detail_window.rs`; the list of them is
    /// `PcPrefs::frames`): whichever server is shown draws them.
    pub detail_wins: Vec<DetailWindow>,
    /// Where a new detached window goes: the drop point (physical screen px), used once.
    pub spawn_at: std::collections::BTreeMap<crate::detail_hosts::WinNo, (i32, i32)>,
    /// Windows dropped onto another (from, into): every server's tabs of the first move into
    /// the second (`Shell::tidy_frames`).
    pub frame_merges: Vec<(crate::detail_hosts::WinNo, crate::detail_hosts::WinNo)>,
    /// Windows that had a tab during this run: one left empty closes; one empty since the
    /// start falls asleep instead (`Frame::dormant`, `Shell::tidy_frames`).
    pub frames_live: std::collections::BTreeSet<crate::detail_hosts::WinNo>,
    /// Detail windows being closed (their pages move back to the app window first): they draw
    /// nothing until they are gone.
    pub detail_closing: Vec<(window::Id, crate::detail_hosts::WinNo)>,
    /// The drag ghost's window (`detail_drag.rs`) and its HWND, while a drag shows one.
    pub ghost: Option<(window::Id, Option<isize>)>,
    /// Edges of the layout being dragged (their sizes are in `prefs`).
    pub drag: Drags,
}

impl Pc {
    /// The app's state from `app.json` (or an older `ui.json`), with the language and fonts
    /// applied.
    pub fn load(data_dir: PathBuf, runtime: WebRuntime) -> Self {
        let mut prefs = PcPrefs::load(&data_dir);
        meninx_i18n::apply(prefs.language);
        meninx_views::theme::set_code_font(&prefs.fonts.code);
        let (fonts, mono_fonts) = crate::app::installed_font_families();
        // A proportional terminal font saved before the picker offered only monospaced ones
        // falls back to the default.
        if !mono_fonts.contains(&prefs.fonts.terminal) {
            prefs.fonts.terminal.clear();
        }
        let font_pickers = [fonts.clone(), fonts, mono_fonts].map(iced::widget::combo_box::State::new);
        let boot_ui_font = prefs.fonts.ui.clone();
        let update = crate::self_update::SelfUpdate::load(&data_dir);
        // Windows still asleep since the last run are forgotten.
        prefs.frames.retain(|_, f| !f.dormant);
        let mut pc = Self {
            data_dir,
            runtime,
            local_web: None,
            saved: prefs.clone(),
            prefs,
            update,
            servers: Vec::new(),
            shown: crate::ui_state::LOCAL_SERVER.to_owned(),
            env_remote: None,
            rail_hover: None,
            modal: None,
            server_menu: false,
            blink_dim: false,
            ask: Default::default(),
            notices: Default::default(),
            notice_open: false,
            update_sig: None,
            term_config: TermConfig::default(),
            font_pickers,
            boot_ui_font,
            boot_windowed: meninx_web::windowed_requested(),
            env_windowed: meninx_web::windowed_env().filter(|_| cfg!(windows)),
            win: AppWindow::default(),
            detail_wins: Vec::new(),
            spawn_at: Default::default(),
            frame_merges: Vec::new(),
            frames_live: Default::default(),
            detail_closing: Vec::new(),
            ghost: None,
            drag: Drags::default(),
        };
        pc.apply_terminal_font();
        pc
    }

    /// This PC's browser context for new views (`None`: CEF's global one, when it could not
    /// be made). Not the global context itself: Chrome's runtime opens that in the profile
    /// `Local State` names last used, a remote server's once one of its tabs was active
    /// (`docs/remote-browser.md`, "Start-up profile").
    pub fn local_web(&mut self) -> Option<meninx_web::BrowserContext> {
        let made = self.local_web.get_or_insert_with(|| {
            meninx_web::BrowserContext::local(&self.runtime).map_err(|e| {
                tracing::warn!(error = %format!("{e:#}"), "this PC's browser context: using the global one");
            })
        });
        made.as_ref().ok().cloned()
    }

    /// Write `app.json` when the prefs changed since the last write.
    pub fn save_if_changed(&mut self) {
        if self.prefs != self.saved {
            self.prefs.save(&self.data_dir);
            self.saved = self.prefs.clone();
        }
    }

    /// The terminal font of `prefs` in [`Pc::term_config`] (blank = the default).
    pub fn apply_terminal_font(&mut self) {
        self.term_config.font_family = if self.prefs.fonts.terminal.is_empty() {
            TermConfig::default().font_family
        } else {
            self.prefs.fonts.terminal.clone()
        };
    }

    /// A connected server other than the shown one asks the user (an approval, a widget's
    /// registration): the title bar's badge blinks.
    pub fn others_asking(&self) -> bool {
        self.servers
            .iter()
            .any(|b| b.id != self.shown && b.state == crate::shell::LinkState::Connected && b.asking > 0)
    }

    /// The shown ssh question, if any (for the test script).
    pub fn askpass(&self) -> Option<crate::askpass_ui::AskBrief> {
        self.ask.brief()
    }
}

/// The app window.
#[derive(Debug)]
pub struct AppWindow {
    pub id: Option<window::Id>,
    pub size: Size,
    /// Maximised: its title bar shows the restore glyph, no resize grips.
    pub maximized: bool,
    /// Minimised; while it is, the pinned detail window's maximised flag is in
    /// [`DetailWindow::remaximize`].
    pub minimized: bool,
    /// It is the active window, also while one of its windowed pages has the keyboard focus
    /// (`ServerApp::window_focus`): the person looks at it (agent notices of the selected session
    /// count as seen, without it they also flash the taskbar).
    pub active: bool,
    /// The keyboard's modifiers (Alt+클릭 = 공용).
    pub modifiers: keyboard::Modifiers,
    /// Its HWND (Windows): the parent of windowed browsers (`MENINX_BROWSER_WINDOWED`).
    pub hwnd: Option<isize>,
}

impl Default for AppWindow {
    fn default() -> Self {
        Self {
            id: None,
            size: Size::new(1400.0, 860.0),
            maximized: false,
            minimized: false,
            hwnd: None,
            active: true,
            modifiers: keyboard::Modifiers::default(),
        }
    }
}

/// A detached detail window while it is open (`detail_window.rs`).
#[derive(Debug)]
pub struct DetailWindow {
    pub id: Option<window::Id>,
    pub size: Size,
    /// Its owner as last set by the pin: (app window, owner) handles.
    pub owner: Option<(Option<isize>, Option<isize>)>,
    /// It was created (its `window::open` finished).
    pub ready: bool,
    /// Its position (logical px) once known.
    pub pos: Option<Point>,
    /// Maximised (its title bar shows the restore glyph, no resize grips).
    pub maximized: bool,
    /// The app window was minimised while this one was maximised: maximise it again.
    pub remaximize: bool,
    /// Its HWND (Windows): the parent of windowed browsers drawn in it.
    pub hwnd: Option<isize>,
    /// Its number (`PcPrefs::frames`).
    pub no: crate::detail_hosts::WinNo,
}

impl Default for DetailWindow {
    fn default() -> Self {
        Self {
            id: None,
            size: Size::new(960.0, 640.0),
            owner: None,
            ready: false,
            pos: None,
            maximized: false,
            remaximize: false,
            hwnd: None,
            no: 0,
        }
    }
}

impl Pc {
    /// Detached window `no`, while open.
    pub fn dwin(&self, no: crate::detail_hosts::WinNo) -> Option<&DetailWindow> {
        self.detail_wins.iter().find(|w| w.no == no)
    }

    pub fn dwin_mut(&mut self, no: crate::detail_hosts::WinNo) -> Option<&mut DetailWindow> {
        self.detail_wins.iter_mut().find(|w| w.no == no)
    }

    /// The first open detached window (or a closed default): the test scripts, which open one
    /// window with "새 창으로 분리".
    pub fn detail_win(&self) -> &DetailWindow {
        static NONE: std::sync::OnceLock<DetailWindow> = std::sync::OnceLock::new();
        self.detail_wins.first().unwrap_or_else(|| NONE.get_or_init(DetailWindow::default))
    }

    /// The detached window with iced id `id`.
    pub fn dwin_by_id(&self, id: window::Id) -> Option<&DetailWindow> {
        self.detail_wins.iter().find(|w| w.id == Some(id))
    }

    pub fn dwin_by_id_mut(&mut self, id: window::Id) -> Option<&mut DetailWindow> {
        self.detail_wins.iter_mut().find(|w| w.id == Some(id))
    }

    /// The size of window `id` (the app window's otherwise).
    pub fn window_size(&self, id: Option<window::Id>) -> Size {
        match id.and_then(|id| self.dwin_by_id(id)) {
            Some(w) => w.size,
            None => self.win.size,
        }
    }
}

/// Layout edges being dragged.
#[derive(Debug, Default)]
pub struct Drags {
    /// The divider between the terminal and the detail area.
    pub split: bool,
    /// The side panel's left edge.
    pub side: bool,
    /// The session / profile list's right edge.
    pub list: bool,
    /// The 스크립트 section's top edge: (pointer y at the first move, height then).
    pub scripts: Option<(Option<f32>, f32)>,
}
