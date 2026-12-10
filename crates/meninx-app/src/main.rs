//! `meninx`: sessions of coding agents (Claude Code / Codex / shell), each in its own git worktree
//! and terminal, with a per-session web detail area.
//!
//! The app is a client of `meninx-server` (see `docs/server-architecture.md`): it starts
//! `meninx-server --stdio` from its own folder (or `MENINX_SERVER_BIN`), which connects to the per-user
//! daemon (starting it if needed). Sessions keep running in the daemon when the app closes.
//!
//! Run: `WGPU_BACKEND=dx12 Meninx` (CEF's `libcef.dll` must be on `PATH`). The data dir is
//! `MENINX_DATA_DIR` or the platform data dir (also passed to the server). Settings -> Server
//! chooses local or SSH (`ssh <host> meninx-server --stdio`); `MENINX_REMOTE=ssh:<host>` overrides it.
//! `MENINX_APP_SCRIPT=1` runs the in-app test script (see `script.rs`).

// No console window for release builds (logs still reach redirected stdout/stderr).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod chrome;
mod askpass_ui;
mod bot_profile_ui;
mod branch_badge;
mod browser;
mod browser_agent;
mod changes_actions;
mod changes_view;
mod composer;
mod detail;
mod detail_drag;
mod detail_hosts;
mod tab_place;
mod detail_rail;
mod detail_view;
mod detail_window;
mod devtools_ui;
mod download;
mod explore_actions;
mod footer;
mod footer_view;
mod frame;
mod history;
mod i18n;
mod icons;
mod agent_bridge;
mod follow;
mod family_ui;
mod handoff_ui;
mod self_update;
mod old_server;
mod pc;
mod pc_dialogs;
mod pc_settings;
mod approvals_ui;
mod auto_answers_ui;
mod widgets_page;
mod agents_page;
mod widgets_ui;
mod canvas_ui;
mod item_menu;
mod notice_view;
mod notices;
mod usage_ui;
mod uterm;
mod remote_browser;
mod script;
mod scripts_view;
mod session_edit;
mod list_edit;
mod group_pick;
mod new_session_repos;
mod connections;
mod session_menu;
mod server_menu;
mod shell;
mod shortcuts;
mod session_sort;
mod side_popover;
mod profiles_view;
mod profile_history_ui;
mod profile_secrets_ui;
mod skills_ui;
mod renderers_ui;
mod repo_cache;
mod style;
mod ui_state;
mod url_schemes;
mod via_ui;
mod view;
mod target_bar;
mod target_pick;
mod work_path_ui;

use std::path::PathBuf;

use anyhow::Context as _;

/// Environment variable overriding the data dir (shared with `meninx-server`).
const DATA_DIR_ENV: &str = "MENINX_DATA_DIR";
/// `ssh:<host>`: use a remote server over SSH instead of the local one.
const REMOTE_ENV: &str = "MENINX_REMOTE";

/// The app's own data dir (`ui.json`, CEF profile): `MENINX_DATA_DIR` or the platform data dir.
/// Same `ProjectDirs` names as the server's (`meninx_core::Paths::from_env`), so both use one
/// folder (macOS: `~/Library/Application Support/dev.meninx.meninx`).
fn data_dir() -> anyhow::Result<PathBuf> {
    if let Some(dir) = std::env::var_os(DATA_DIR_ENV).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let dirs = directories::ProjectDirs::from("dev", "meninx", "meninx")
        .context("cannot determine the app data directory (set MENINX_DATA_DIR)")?;
    Ok(dirs.data_dir().to_path_buf())
}

fn main() -> anyhow::Result<()> {
    // Every process (CEF helpers too, `mac_helper.rs` on macOS) must know the app's URL schemes.
    meninx_web::register_custom_schemes(&url_schemes::ALL);
    // CEF helper processes re-run this executable (not on macOS: `mac_helper.rs`): they must exit here.
    if let Some(code) = meninx_web::maybe_run_subprocess() {
        std::process::exit(code);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,wgpu_core=warn,wgpu_hal=warn,naga=warn".into()),
        )
        .init();

    let data = data_dir()?;
    std::fs::create_dir_all(&data).with_context(|| format!("creating {}", data.display()))?;
    tracing::info!(data = %data.display(), "starting");
    // The server setting lives in ui.json (Settings -> Server); `MENINX_REMOTE` overrides it.
    let remote = std::env::var(REMOTE_ENV).ok().filter(|v| !v.is_empty());
    let prefs = ui_state::PcPrefs::load(&data);
    // 브라우저 방식 (Settings -> 이 PC; `MENINX_BROWSER_WINDOWED` overrides it): fixed for the
    // run, before CEF starts (its command line below depends on it). Windowed and off-screen
    // browsers are never mixed in one run (`docs/windowed-browser.md`, "Browser mode setting").
    let windowed = meninx_web::set_windowed(prefs.browser_windowed());
    tracing::info!(windowed, setting = ?prefs.browser_mode, env = ?meninx_web::windowed_env(), "browser mode");
    // Plan ②: iced's UI composited over the windowed pages with per-pixel alpha, unless
    // `MENINX_BROWSER_COMPOSITE=0` or this PC cannot (then plan ①, holes; it logs why;
    // `docs/windowed-browser.md`). Before CEF and iced start threads (it sets wgpu's variables).
    meninx_web::set_composite(windowed);
    let mut web = meninx_web::RuntimeSettings::new(data.join("web"));
    // Windowed pages keep painting while other windows cover the app, as off-screen pages always
    // did: agents read, drive and capture tabs while the person works in another program, and
    // the app script captures them whatever covers the app (`docs/windowed-browser.md`,
    // Testing, "Covered windows paint"). `MENINX_BROWSER_OCCLUSION=1` keeps Chromium's occlusion tracking (a
    // covered page stops painting, like a covered Chrome window), to compare.
    let flag = |name: &str| std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0");
    web.paint_when_covered = (windowed || flag("MENINX_APP_SCRIPT")) && !flag("MENINX_BROWSER_OCCLUSION");
    let runtime = match meninx_web::initialize(web) {
        Ok(runtime) => runtime,
        // macOS: run without web views (browser tabs, widgets, canvases fail to open with this
        // reason) so the rest can be used and tested before CEF works there (docs/platforms.md).
        #[cfg(target_os = "macos")]
        Err(e) => {
            tracing::error!("web views are off: {e:#}");
            meninx_web::WebRuntime::unavailable(format!("{e:#}"))
        }
        #[cfg(not(target_os = "macos"))]
        Err(e) => return Err(e),
    };

    // Windowed browsers (spike, 브라우저 방식 / `MENINX_BROWSER_WINDOWED=1`) get the keys from the OS: the
    // window-wide shortcuts (`shortcuts.rs`, one table) go to the app window from a page too.
    shortcuts::register();
    // Their holes for menus, pop-overs and tooltips include the floating cards' shadow.
    meninx_web::set_overlay_shadow(style::modal_card(&iced::Theme::Dark).shadow);

    // The UI font (Settings) is iced's default font, fixed for the run.
    meninx_views::theme::init_ui_font(&prefs.fonts.ui);
    let rt = runtime.clone();
    let boot_data = data.clone();
    // A daemon (several windows): the app window is opened by `ServerApp::boot`, the detail area's
    // own window by `detail_window.rs`. Closing the app window ends the daemon (`ServerApp::exit_app`).
    let result = iced::daemon(
        move || shell::Shell::boot(boot_data.clone(), rt.clone(), remote.clone()),
        shell::Shell::update,
        shell::Shell::view,
    )
    .title(shell::Shell::title)
    .theme(shell::Shell::theme)
    .subscription(shell::Shell::subscription)
    .settings(iced::Settings {
        backend: meninx_web::backend(),
        font: meninx_views::theme::ui(),
        ..iced::Settings::default()
    })
    .run();
    runtime.shutdown();
    result.context("iced")?;
    Ok(())
}
