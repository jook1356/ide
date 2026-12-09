//! CEF process bootstrap: the helper-subprocess hook, runtime initialisation and shutdown.
//!
//! CEF runs with `multi_threaded_message_loop`: it owns its own UI thread, so iced's event loop is
//! never re-entered (calling `do_message_loop_work()` from iced's `update()` hangs, see spike 001b).
//! All CEF callbacks therefore arrive on the CEF UI thread and only touch `Mutex`/atomic state.
//! Windowed browsers add native windows on that thread: the app thread never waits for it
//! (their placement is posted there) and callbacks never wait for the app thread or hold an app
//! lock across a call that may (`docs/windowed-browser.md`, Threads). Only shutdown waits, with
//! a time limit.
//!
//! macOS has no `multi_threaded_message_loop`: there CEF's UI thread is the main thread and
//! `crate::mac` pumps it from the main dispatch queue (`external_message_pump`), still outside
//! iced's `update()`. CEF callbacks then run on the main thread between iced's events.

use anyhow::{Context as _, Result, bail};
use cef::{args::Args, rc::Rc as _, *};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::view;

/// Set once [`initialize`] succeeded; cleared by [`WebRuntime::shutdown`].
static INITIALIZED: AtomicBool = AtomicBool::new(false);
/// Number of live CEF browsers (incremented in `on_after_created`, decremented in `on_before_close`).
pub(crate) static LIVE_BROWSERS: AtomicUsize = AtomicUsize::new(0);

/// How many CEF browsers exist now (pages, DevTools, and ones CEF made for views closed before
/// that, until CEF closed them). Tests: nothing is left behind.
pub fn live_browsers() -> usize {
    LIVE_BROWSERS.load(Ordering::SeqCst)
}

#[derive(Clone)]
struct MeninxApp;

wrap_app! {
    struct AppBuilder {
        app: MeninxApp,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&cef::CefStringUtf16>,
            command_line: Option<&mut cef::CommandLine>,
        ) {
            let Some(command_line) = command_line else { return };
            for switch in ["no-startup-window", "noerrdialogs", "hide-crash-restore-bubble", "use-mock-keychain"] {
                command_line.append_switch(Some(&switch.into()));
            }
            // [`RuntimeSettings::paint_when_covered`]: Chromium's native window occlusion
            // tracking marks a windowed browser hidden (no frames) while other windows cover the
            // app; tests capture pages whatever covers the app.
            if PAINT_WHEN_COVERED.load(Ordering::SeqCst) {
                let name: cef::CefString = "disable-features".into();
                let old = cef::CefString::from(&command_line.switch_value(Some(&name))).to_string();
                let value = if old.is_empty() {
                    "CalculateNativeWinOcclusion".to_string()
                } else {
                    format!("{old},CalculateNativeWinOcclusion")
                };
                command_line.append_switch_with_value(Some(&name), Some(&value.as_str().into()));
            }
        }

        fn on_register_custom_schemes(&self, registrar: Option<&mut cef::SchemeRegistrar>) {
            if let Some(r) = registrar {
                crate::scheme::on_register(r);
            }
        }

        fn browser_process_handler(&self) -> Option<cef::BrowserProcessHandler> {
            Some(ProcessHandler::new())
        }
    }
}

wrap_browser_process_handler! {
    struct ProcessHandler;

    impl BrowserProcessHandler {
        // macOS: the external message pump needs CEF's scheduling hints (not called elsewhere).
        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            #[cfg(target_os = "macos")]
            crate::mac::schedule_work(delay_ms);
            #[cfg(not(target_os = "macos"))]
            let _ = delay_ms;
        }

        // Browsers Chrome creates by itself close at once (`view::stray_client`).
        fn default_client(&self) -> Option<cef::Client> {
            Some(view::stray_client())
        }
    }
}

fn new_app() -> cef::App {
    AppBuilder::new(MeninxApp)
}

/// Must be the first call in `main`.
///
/// Returns `Some(exit_code)` when this process is a CEF helper subprocess (renderer, GPU,
/// utility...). The caller must then return that code immediately without creating any window.
/// Returns `None` in the browser (main) process.
pub fn maybe_run_subprocess() -> Option<i32> {
    // macOS: the framework is loaded at run time, before any CEF call. The helpers are separate
    // executables there (`run_mac_helper`), so this is the browser process. Without the
    // framework, `initialize` fails and the app runs without web views.
    #[cfg(target_os = "macos")]
    if !crate::mac::load_framework(false) {
        return None;
    }
    // Pins the CEF API version; must precede any other CEF call.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let is_browser = args
        .as_cmd_line()
        .map(|cmd| cmd.has_switch(Some(&CefString::from("type"))) != 1)
        .unwrap_or(true);
    let mut app = new_app();
    let code = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if is_browser {
        // -1 = "this is the browser process, continue".
        None
    } else {
        Some(code.max(0))
    }
}

/// `main` of the CEF helper executables on macOS (`meninx Helper*.app`, see `docs/platforms.md`):
/// loads the framework from the helper bundle, registers the app's URL schemes (the same list the
/// app passes to [`crate::register_custom_schemes`]) and runs the subprocess. Returns its exit
/// code.
#[cfg(target_os = "macos")]
pub fn run_mac_helper(schemes: &[&str]) -> i32 {
    if !crate::mac::load_framework(true) {
        return 1;
    }
    crate::register_custom_schemes(schemes);
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let mut app = new_app();
    let code = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    // The subprocess is over: CEF is done with the framework.
    crate::mac::unload_framework();
    code.max(0)
}

/// Settings for [`initialize`].
#[derive(Debug, Clone)]
pub struct RuntimeSettings {
    /// App data directory. CEF's root cache goes to `<data_dir>/cef`, the profile cache to
    /// `<data_dir>/cef/default` and the log to `<data_dir>/cef/cef.log`.
    pub data_dir: PathBuf,
    /// Enables Chrome DevTools remote debugging on this port (`http://127.0.0.1:<port>`).
    pub remote_debugging_port: Option<u16>,
    /// Skip the shared-texture (GPU) path and always use CEF's software `on_paint` frames.
    /// Also forced by the env var `MENINX_WEB_FORCE_CPU=1`.
    pub force_cpu: bool,
    /// Windowless frame rate requested from CEF (1..=60).
    pub frame_rate: u32,
    /// CEF log severity (`LogSeverity::WARNING` by default).
    pub log_severity: LogSeverity,
    /// Windowed browsers keep painting while other windows cover the app (Chromium's native
    /// window occlusion tracking off), as off-screen browsers do. Off by default (Chrome's
    /// behaviour); the app turns it on with windowed browsers and in its test script.
    pub paint_when_covered: bool,
}

impl RuntimeSettings {
    /// Defaults with the given data directory.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            remote_debugging_port: None,
            force_cpu: false,
            frame_rate: 60,
            log_severity: LogSeverity::WARNING,
            paint_when_covered: false,
        }
    }
}

/// Runtime-wide options the views read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RuntimeOptions {
    pub force_cpu: bool,
    pub frame_rate: u32,
}

pub(crate) static OPTIONS: std::sync::OnceLock<RuntimeOptions> = std::sync::OnceLock::new();

/// [`RuntimeSettings::paint_when_covered`], for the command line handler.
static PAINT_WHEN_COVERED: AtomicBool = AtomicBool::new(false);

/// The folder of CEF's `cache_path` below the root: this PC's profile
/// (`crate::BrowserContext::local`).
pub(crate) const DEFAULT_PROFILE: &str = "default";

/// CEF's `root_cache_path` (`<data>/cef`); request contexts keep their caches below it.
static CACHE_ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The root cache folder, once [`initialize`] ran.
pub(crate) fn cache_root() -> Option<PathBuf> {
    CACHE_ROOT.get().cloned()
}

/// The initialised CEF runtime (a cheap, clonable handle). Create views with
/// [`crate::WebView::new`]; call [`WebRuntime::shutdown`] after the iced event loop returned
/// (it also runs when the last handle is dropped).
#[derive(Debug, Clone)]
pub struct WebRuntime {
    inner: std::sync::Arc<RuntimeInner>,
}

#[derive(Debug)]
struct RuntimeInner {
    shut_down: AtomicBool,
    /// No CEF behind this handle ([`WebRuntime::unavailable`]): views fail to open.
    unavailable: Option<String>,
}

/// Initialises CEF in the browser process (call after [`maybe_run_subprocess`] returned `None`,
/// on the main thread, before starting iced).
pub fn initialize(settings: RuntimeSettings) -> Result<WebRuntime> {
    #[cfg(target_os = "macos")]
    if !crate::mac::framework_loaded() {
        bail!("the CEF framework is not loaded (see stderr; the app must run from its .app bundle)");
    }
    if INITIALIZED.swap(true, Ordering::SeqCst) {
        bail!("meninx_web::initialize called twice");
    }
    // One separator spelling: CEF compares request contexts' cache paths with this root as
    // strings ("not a child of the root_cache_path" for `C:/x\cef` vs `C:\x\cef\server-1`).
    #[cfg(windows)]
    let root = PathBuf::from(settings.data_dir.to_string_lossy().replace('/', "\\")).join("cef");
    #[cfg(not(windows))]
    let root = settings.data_dir.join("cef");
    let cache = root.join(DEFAULT_PROFILE);
    let _ = CACHE_ROOT.set(root.clone());
    std::fs::create_dir_all(&cache).with_context(|| format!("creating {}", cache.display()))?;
    let path_str = |p: &std::path::Path| CefString::from(p.to_string_lossy().as_ref());

    let force_cpu = settings.force_cpu
        || std::env::var("MENINX_WEB_FORCE_CPU").is_ok_and(|v| !v.is_empty() && v != "0");
    PAINT_WHEN_COVERED.store(settings.paint_when_covered, Ordering::SeqCst);
    let _ = OPTIONS.set(RuntimeOptions {
        force_cpu,
        frame_rate: settings.frame_rate.clamp(1, 60),
    });

    // macOS: NSApp must answer CEF's `CrAppControlProtocol` before `cef::initialize`.
    #[cfg(target_os = "macos")]
    if let Err(e) = crate::mac::install_app_protocol() {
        INITIALIZED.store(false, Ordering::SeqCst);
        return Err(e);
    }

    let cef_settings = Settings {
        windowless_rendering_enabled: true as _,
        // CEF owns its UI thread; iced's loop is never re-entered. macOS has no such mode: CEF
        // runs on the main thread, pumped by `crate::mac` (`external_message_pump`).
        multi_threaded_message_loop: (!cfg!(target_os = "macos")) as _,
        external_message_pump: cfg!(target_os = "macos") as _,
        no_sandbox: true as _,
        root_cache_path: path_str(&root),
        cache_path: path_str(&cache),
        log_file: path_str(&root.join("cef.log")),
        log_severity: settings.log_severity,
        remote_debugging_port: settings.remote_debugging_port.map(i32::from).unwrap_or(0),
        ..Default::default()
    };
    let args = Args::new();
    let mut app = new_app();
    let ok = cef::initialize(
        Some(args.as_main_args()),
        Some(&cef_settings),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if ok != 1 {
        INITIALIZED.store(false, Ordering::SeqCst);
        bail!(
            "cef::initialize failed (code {ok}); is another instance using {}?",
            root.display()
        );
    }
    crate::scheme::install_factories();
    #[cfg(target_os = "macos")]
    crate::mac::start_pump();
    tracing::info!(force_cpu, root = %root.display(), "CEF initialised");
    Ok(WebRuntime {
        inner: std::sync::Arc::new(RuntimeInner {
            shut_down: AtomicBool::new(false),
            unavailable: None,
        }),
    })
}

impl WebRuntime {
    /// A runtime without CEF, for running the app without web views when [`initialize`] failed
    /// (`reason`: why). [`crate::WebView::new`] then returns an error with that reason;
    /// [`WebRuntime::shutdown`] does nothing.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            inner: std::sync::Arc::new(RuntimeInner {
                shut_down: AtomicBool::new(true),
                unavailable: Some(reason.into()),
            }),
        }
    }

    /// Why there are no web views, when this runtime is [`WebRuntime::unavailable`].
    pub fn unavailable_reason(&self) -> Option<&str> {
        self.inner.unavailable.as_deref()
    }

    /// Closes every browser, waits (up to 3 s) for CEF to release them and shuts CEF down.
    /// Must run on the thread that called [`initialize`].
    pub fn shutdown(&self) {
        self.inner.shutdown();
    }
}

impl RuntimeInner {
    fn shutdown(&self) {
        if self.shut_down.swap(true, Ordering::SeqCst) {
            return;
        }
        // Windows: a windowed browser closing on CEF's UI thread waits for the app window's
        // thread (this one) and `cef::shutdown` waits for CEF's UI thread. The loops below answer
        // those waits; should CEF still hang, the process ends instead of hanging at exit.
        #[cfg(windows)]
        let _watchdog = Watchdog::start(Duration::from_secs(15));
        view::close_all();
        let t = Instant::now();
        while LIVE_BROWSERS.load(Ordering::SeqCst) > 0 && t.elapsed() < Duration::from_secs(3) {
            // macOS: this (main) thread is CEF's UI thread and the run loop has stopped with
            // iced, so the browsers close only while this loop runs CEF's work.
            #[cfg(target_os = "macos")]
            crate::mac::pump_once();
            // Windows: a windowed browser's teardown waits for the app window's thread.
            #[cfg(windows)]
            crate::windowed_win::answer_sent_messages();
            std::thread::sleep(Duration::from_millis(20));
        }
        // Give CEF a moment to run the final close tasks on its UI thread.
        #[cfg(target_os = "macos")]
        for _ in 0..5 {
            crate::mac::pump_once();
            std::thread::sleep(Duration::from_millis(20));
        }
        #[cfg(not(target_os = "macos"))]
        for _ in 0..5 {
            #[cfg(windows)]
            crate::windowed_win::answer_sent_messages();
            std::thread::sleep(Duration::from_millis(20));
        }
        #[cfg(target_os = "macos")]
        crate::mac::stop_pump();
        cef::shutdown();
        // macOS: the framework stays loaded until after `cef::shutdown()` (cef-rs's loader).
        #[cfg(target_os = "macos")]
        crate::mac::unload_framework();
        INITIALIZED.store(false, Ordering::SeqCst);
        tracing::info!(left = LIVE_BROWSERS.load(Ordering::SeqCst), "CEF shut down");
    }
}

/// Ends the process when shutdown takes longer than `limit` (Windows: `RuntimeInner::shutdown`).
/// Dropping it disarms it.
#[cfg(windows)]
struct Watchdog(std::sync::Arc<AtomicBool>);

#[cfg(windows)]
impl Watchdog {
    fn start(limit: Duration) -> Self {
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let spawned = std::thread::Builder::new().name("cef-shutdown-watchdog".into()).spawn(move || {
            let t = Instant::now();
            while t.elapsed() < limit {
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            tracing::error!(
                left = LIVE_BROWSERS.load(Ordering::SeqCst),
                "CEF shutdown hung for {limit:?}: ending the process"
            );
            std::process::exit(0);
        });
        if let Err(e) = spawned {
            tracing::warn!("no shutdown watchdog: {e}");
        }
        Self(done)
    }
}

#[cfg(windows)]
impl Drop for Watchdog {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Drop for RuntimeInner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) fn options() -> RuntimeOptions {
    OPTIONS.get().copied().unwrap_or(RuntimeOptions {
        force_cpu: false,
        frame_rate: 60,
    })
}
