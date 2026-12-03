//! App script steps for the 브라우저 방식 setting (Settings -> 이 PC, `docs/windowed-browser.md`,
//! "Browser mode setting"): `MENINX_APP_SCRIPT_ONLY=browser-mode`. The mode in effect is the one
//! read at start (the saved setting, or `MENINX_BROWSER_WINDOWED` over it); picking the other one
//! is saved to `app.json` at once and shows the restart note (or, with the variable set, is
//! refused and the section says the variable fixes it); a tab opened afterwards still uses the
//! mode in effect. Run it twice on one data dir without the variable to see the saved setting
//! applied by the next start (`MENINX_APP_TEST_EXPECT_WINDOWED=0|1` checks the second start's
//! mode). A child module of `script.rs`: it uses the script's helpers.

use super::*;
use crate::browser::BrowserMsg;
use crate::pc::Pc;
use crate::ui_state::{BrowserMode, PcPrefs, SettingsTab};

#[derive(Debug, Clone)]
pub(super) enum MStep {
    /// The mode in effect matches `MENINX_BROWSER_WINDOWED` when set, else the setting in
    /// `app.json` (read from the file), and `MENINX_APP_TEST_EXPECT_WINDOWED` when given.
    ExpectBoot,
    /// Pick the mode that is not in effect, as the section's button does.
    PickOther,
    /// `app.json` on disk holds the picked mode (unchanged with the variable set), and the
    /// section's note is the restart note (or the variable's).
    ExpectSaved(u64),
    /// Open a new tab of the selected session on a local page.
    OpenTab,
    /// The new tab's browser exists and uses the mode in effect, not the picked one.
    ExpectNewTab(u64),
}

fn m(x: MStep) -> Step {
    Step::BrowserMode(x)
}

pub(super) fn steps_only() -> Vec<Step> {
    use MStep::*;
    use Step::*;
    vec![
        Log("--- startup (browser mode setting only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        m(ExpectBoot),
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew { repo: Repo::Test, provider: "shell", title: "browser mode" },
        Submit,
        WaitCreated(90_000),
        GoPage(Page::Settings),
        App(Message::SettingsTab(SettingsTab::Pc)),
        Wait(500),
        Shot("bm_01_settings"),
        m(PickOther),
        m(ExpectSaved(5_000)),
        Wait(300),
        Shot("bm_02_picked"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(500),
        Shot("ko_bm_02_picked"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        GoPage(Page::Work),
        m(OpenTab),
        m(ExpectNewTab(20_000)),
        Wait(500),
        Shot("bm_03_new_tab"),
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]
}

fn mode_name(windowed: bool) -> &'static str {
    if windowed { "windowed" } else { "offscreen" }
}

/// `app.json`'s `browser_mode` before [`MStep::PickOther`].
static BEFORE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The setting a saved `browser_mode` string stands for.
fn before_mode(s: Option<&str>) -> Option<BrowserMode> {
    match s {
        Some("windowed") => Some(BrowserMode::Windowed),
        Some("offscreen") => Some(BrowserMode::Offscreen),
        _ => None,
    }
}

/// `browser_mode` as written in `app.json` (`None`: missing, the default).
fn saved_mode(data: &Path) -> Option<String> {
    let bytes = std::fs::read(PcPrefs::file(data)).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v.get("browser_mode")?.as_str().map(str::to_owned)
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: MStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let next = match st {
        MStep::ExpectBoot => {
            let saved = saved_mode(&sc.data);
            log(&format!(
                "browser mode in effect {}, env {:?}, app.json {saved:?}",
                mode_name(pc.boot_windowed),
                pc.env_windowed
            ));
            sc.check(
                pc.boot_windowed == meninx_web::windowed_requested(),
                "the settings page's mode is the run's (meninx_web::windowed_requested)",
            );
            match pc.env_windowed {
                Some(env) => sc.check(
                    pc.boot_windowed == env,
                    &format!("MENINX_BROWSER_WINDOWED wins over app.json ({saved:?}): {}", mode_name(pc.boot_windowed)),
                ),
                None => sc.check(
                    pc.boot_windowed == (saved.as_deref() == Some("windowed")),
                    &format!("the saved setting ({saved:?}) is in effect: {}", mode_name(pc.boot_windowed)),
                ),
            }
            if let Some(want) = std::env::var("MENINX_APP_TEST_EXPECT_WINDOWED").ok().filter(|v| !v.is_empty()) {
                let want = want != "0";
                sc.check(
                    pc.boot_windowed == want,
                    &format!("expected mode {} at this start: {}", mode_name(want), mode_name(pc.boot_windowed)),
                );
            }
            true
        }
        MStep::PickOther => {
            let other = if pc.boot_windowed { BrowserMode::Offscreen } else { BrowserMode::Windowed };
            *BEFORE.lock().unwrap() = saved_mode(&sc.data);
            log(&format!("pick browser mode {other:?}"));
            task = app.update(pc, Message::SetBrowserMode(other));
            true
        }
        MStep::ExpectSaved(ms) => {
            let saved = saved_mode(&sc.data);
            let other = mode_name(!pc.boot_windowed);
            let (ok, what) = match pc.env_windowed {
                // Refused: the variable fixes the mode; the file keeps what it had.
                Some(_) => {
                    let before = BEFORE.lock().unwrap().clone();
                    (
                        saved == before && pc.prefs.browser_mode == before_mode(before.as_deref()),
                        format!("with MENINX_BROWSER_WINDOWED set the pick is ignored (app.json {saved:?}, before {before:?})"),
                    )
                }
                None => (
                    saved.as_deref() == Some(other),
                    format!("app.json holds the picked mode {other}: {saved:?}"),
                ),
            };
            if ok || el > Duration::from_millis(ms) {
                sc.check(ok, &what);
                // Read back as the next start reads it.
                let back = PcPrefs::load(&sc.data);
                sc.check(
                    back.browser_mode == pc.prefs.browser_mode,
                    &format!("app.json reads back as {:?}", back.browser_mode),
                );
                // The section's note: the restart note when the pick differs from the run's mode.
                let note = pc.env_windowed.is_none() && pc.prefs.browser_windowed() != pc.boot_windowed;
                sc.check(
                    note == pc.env_windowed.is_none(),
                    &format!("restart note shown: {note} (env {:?})", pc.env_windowed),
                );
                true
            } else {
                false
            }
        }
        MStep::OpenTab => {
            let path = sc.data.join("browser-mode.html");
            let r = std::fs::write(&path, "<!doctype html><body style='background:#0a7d32'><h1>browser mode</h1>");
            let url = format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'));
            sc.check(r.is_ok(), &format!("page written to {url} ({r:?})"));
            task = app.update(pc, Message::Browser(BrowserMsg::Open { global: false, url }));
            true
        }
        MStep::ExpectNewTab(ms) => {
            let view = app.shown_browser().and_then(|id| app.browser_view_of(id));
            match view {
                Some(v) if v.is_created() => {
                    sc.check(
                        v.is_windowed() == pc.boot_windowed,
                        &format!(
                            "the new tab uses the mode in effect ({}), not the picked one ({:?}): {}",
                            mode_name(pc.boot_windowed),
                            pc.prefs.browser_mode,
                            mode_name(v.is_windowed())
                        ),
                    );
                    true
                }
                _ if el > Duration::from_millis(ms) => {
                    sc.check(false, "timeout: the new tab's browser was not created");
                    true
                }
                _ => false,
            }
        }
    };
    (next, task)
}
