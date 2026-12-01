//! macOS glue for CEF (`docs/platforms.md`, "macOS: to do" → "1. Blockers"). Untested on a Mac.
//!
//! - **Framework loading.** On macOS `libcef` is `Chromium Embedded Framework.framework`, loaded
//!   at run time with cef-rs's [`LibraryLoader`] before any other CEF call: from
//!   `meninx.app/Contents/Frameworks/` in the app (`helper = false`) and from three folders up in a
//!   helper bundle (`Contents/Frameworks/meninx Helper*.app/Contents/MacOS/`, `helper = true`). The
//!   loader is kept in [`LOADER`] until [`unload_framework`] runs after `cef::shutdown()` (its `Drop`
//!   unloads the framework).
//! - **`CrAppProtocol` / `CrAppControlProtocol` / `CefAppProtocol`.** Chromium expects the shared
//!   `NSApplication` to answer `isHandlingSendEvent` / `setHandlingSendEvent:` and to set that flag
//!   around `sendEvent:`. winit (iced's fork, 0.30) keeps the plain `NSApplication` and swizzles
//!   `sendEvent:` on its class, so [`install_app_protocol`] adds the two methods and the protocols
//!   to `NSApp`'s class at run time and wraps `sendEvent:` the same way (before winit, which then
//!   wraps ours).
//! - **Message pump.** `multi_threaded_message_loop` does not exist on macOS: CEF's UI thread is the
//!   main thread (`external_message_pump`). `cef::do_message_loop_work()` runs from blocks on the
//!   main dispatch queue (drained by `[NSApp run]` in every run loop mode), never from iced's
//!   `update()`: when CEF asks for work ([`schedule_work`], from `on_schedule_message_pump_work`,
//!   any thread) and every [`HEARTBEAT`] as CEF recommends.

use std::cell::Cell;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use cef::library_loader::LibraryLoader;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::encode::Encode;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, Imp, ProtocolBuilder, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::NSApplication;

// ---------------------------------------------------------------------------------------------
// Framework loading
// ---------------------------------------------------------------------------------------------

/// The loaded framework; `Some` from a successful [`load_framework`] until [`unload_framework`].
static LOADER: Mutex<Option<LibraryLoader>> = Mutex::new(None);

/// Loads `Chromium Embedded Framework.framework` relative to the running executable. `false` (and
/// a message on stderr: tracing is not set up yet) when it is missing or does not load; no CEF
/// function may be called then.
pub(crate) fn load_framework(helper: bool) -> bool {
    let mut loader = LOADER.lock().unwrap_or_else(|e| e.into_inner());
    if loader.is_some() {
        return true;
    }
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("meninx-web: cannot find the running executable; CEF not loaded");
        return false;
    };
    // `LibraryLoader::new` panics (`canonicalize().unwrap()`) when the framework is missing:
    // check first, the same way it builds the path.
    let framework = exe
        .parent()
        .map(|dir| {
            dir.join(if helper { "../../.." } else { "../Frameworks" }).join(
                "Chromium Embedded Framework.framework/Chromium Embedded Framework",
            )
        });
    if !framework.as_ref().is_some_and(|f| f.exists()) {
        eprintln!(
            "meninx-web: {} not found (run the app from its .app bundle, built by `cargo app`); \
             web views are off",
            framework.map(|f| f.display().to_string()).unwrap_or_default()
        );
        return false;
    }
    let l = LibraryLoader::new(&exe, helper);
    if !l.load() {
        eprintln!("meninx-web: loading the CEF framework failed; web views are off");
        // Not loaded: dropping it would try to unload.
        std::mem::forget(l);
        return false;
    }
    *loader = Some(l);
    true
}

pub(crate) fn framework_loaded() -> bool {
    LOADER.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Unloads the framework (after `cef::shutdown()`).
pub(crate) fn unload_framework() {
    let loader = LOADER.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(loader);
}

// ---------------------------------------------------------------------------------------------
// NSApplication: CrAppProtocol / CrAppControlProtocol / CefAppProtocol
// ---------------------------------------------------------------------------------------------

/// Chromium's "inside `sendEvent:`" flag. Only touched on the main thread (AppKit calls these
/// methods there); an atomic only to make the static simple.
static HANDLING_SEND_EVENT: AtomicBool = AtomicBool::new(false);

type SendEvent = extern "C" fn(&AnyObject, Sel, &AnyObject);

/// AppKit's (or a previous swizzle's) `sendEvent:`.
static ORIGINAL_SEND_EVENT: OnceLock<SendEvent> = OnceLock::new();

extern "C" fn is_handling_send_event(_this: &AnyObject, _sel: Sel) -> Bool {
    Bool::new(HANDLING_SEND_EVENT.load(Ordering::Relaxed))
}

extern "C" fn set_handling_send_event(_this: &AnyObject, _sel: Sel, handling: Bool) {
    HANDLING_SEND_EVENT.store(handling.as_bool(), Ordering::Relaxed);
}

/// `sendEvent:` with Chromium's `ScopedSendingEvent` around the original (cefclient's
/// `ClientApplication` does the same in its subclass).
extern "C" fn send_event(this: &AnyObject, sel: Sel, event: &AnyObject) {
    let was = HANDLING_SEND_EVENT.swap(true, Ordering::Relaxed);
    if let Some(original) = ORIGINAL_SEND_EVENT.get() {
        original(this, sel, event);
    }
    HANDLING_SEND_EVENT.store(was, Ordering::Relaxed);
}

/// The protocol registered under `name`: CEF's own (the framework references it, so the runtime
/// knows it once the framework is loaded), else a new empty one with that name.
fn protocol(name: &std::ffi::CStr) -> Option<&'static AnyProtocol> {
    AnyProtocol::get(name).or_else(|| ProtocolBuilder::new(name).map(ProtocolBuilder::register))
}

/// Makes the shared `NSApplication` conform to CEF's application protocols. Creates `NSApp` if it
/// does not exist yet (winit then reuses it). Main thread, before `cef::initialize`.
pub(crate) fn install_app_protocol() -> anyhow::Result<()> {
    static DONE: OnceLock<()> = OnceLock::new();
    if DONE.get().is_some() {
        return Ok(());
    }
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| anyhow::anyhow!("meninx_web::initialize must run on the main thread on macOS"))?;
    let app = NSApplication::sharedApplication(mtm);
    let class: &AnyClass = app.class();
    let class_ptr = class as *const AnyClass as *mut AnyClass;

    // Type encodings: `BOOL` is `B` on arm64 and `c` on x86_64; `Bool::ENCODING` knows which.
    let getter_types = CString::new(format!("{}@:", Bool::ENCODING))?;
    let setter_types = CString::new(format!("v@:{}", Bool::ENCODING))?;

    // SAFETY: `extern "C" fn(&AnyObject, Sel, ...)` has the ABI of an Objective-C method
    // implementation with these selectors' signatures (`- (BOOL)isHandlingSendEvent`,
    // `- (void)setHandlingSendEvent:(BOOL)`), which the encodings above describe. Converting the
    // function pointers to the untyped `Imp` is how the runtime stores them.
    let (getter, setter) = unsafe {
        (
            std::mem::transmute::<extern "C" fn(&AnyObject, Sel) -> Bool, Imp>(is_handling_send_event),
            std::mem::transmute::<extern "C" fn(&AnyObject, Sel, Bool), Imp>(set_handling_send_event),
        )
    };
    // SAFETY: `class_ptr` is NSApp's live, registered class; `class_addMethod` copies the
    // selector, IMP and encoding (it leaves an existing method of the same name alone and returns
    // NO, which is fine: then the class already answers it). Called on the main thread before
    // anything else uses these selectors.
    unsafe {
        objc2::ffi::class_addMethod(class_ptr, sel!(isHandlingSendEvent), getter, getter_types.as_ptr());
        objc2::ffi::class_addMethod(class_ptr, sel!(setHandlingSendEvent:), setter, setter_types.as_ptr());
    }
    for name in [c"CrAppProtocol", c"CrAppControlProtocol", c"CefAppProtocol"] {
        if let Some(p) = protocol(name) {
            // SAFETY: both pointers are live runtime objects; adding a protocol the class already
            // has is a no-op (returns NO).
            unsafe {
                objc2::ffi::class_addProtocol(class_ptr, p);
            }
        }
    }

    let method = class
        .instance_method(sel!(sendEvent:))
        .ok_or_else(|| anyhow::anyhow!("NSApplication has no sendEvent:"))?;
    // SAFETY: `send_event` has the signature of `- (void)sendEvent:(NSEvent *)`; the returned
    // IMP is the previous implementation of that same method, so converting it back to
    // `SendEvent` restores its real type. The swap happens once (`DONE`), on the main thread,
    // before the event loop runs, so no event can arrive between the swap and storing the
    // original.
    unsafe {
        let ours = std::mem::transmute::<SendEvent, Imp>(send_event);
        let original = method.set_implementation(ours);
        let _ = ORIGINAL_SEND_EVENT.set(std::mem::transmute::<Imp, SendEvent>(original));
    }
    let _ = DONE.set(());
    tracing::info!(class = %class.name().to_string_lossy(), "NSApp conforms to CefAppProtocol");
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// External message pump
// ---------------------------------------------------------------------------------------------

/// Longest gap between two `do_message_loop_work` calls (CEF's docs: about 30 per second).
const HEARTBEAT: Duration = Duration::from_millis(33);

/// `do_message_loop_work` may run (between `initialize` and `shutdown`).
static PUMPING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Guards against re-entering `do_message_loop_work` from a nested run loop inside it.
    static IN_WORK: Cell<bool> = const { Cell::new(false) };
}

/// One `cef::do_message_loop_work()` on the main thread (dispatch blocks and shutdown).
pub(crate) fn pump_once() {
    if !PUMPING.load(Ordering::SeqCst) || IN_WORK.with(Cell::get) {
        return;
    }
    IN_WORK.with(|w| w.set(true));
    cef::do_message_loop_work();
    IN_WORK.with(|w| w.set(false));
}

fn after(delay: Duration, work: impl FnOnce() + Send + 'static) {
    let when = DispatchTime::try_from(delay).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, work);
}

fn heartbeat() {
    pump_once();
    if PUMPING.load(Ordering::SeqCst) {
        after(HEARTBEAT, heartbeat);
    }
}

/// Starts pumping (after a successful `cef::initialize`).
pub(crate) fn start_pump() {
    if !PUMPING.swap(true, Ordering::SeqCst) {
        DispatchQueue::main().exec_async(heartbeat);
    }
}

/// Stops the scheduled work (before `cef::shutdown()`; blocks still queued then do nothing).
pub(crate) fn stop_pump() {
    PUMPING.store(false, Ordering::SeqCst);
}

/// `BrowserProcessHandler::on_schedule_message_pump_work` (any thread): run CEF's work on the
/// main queue after `delay_ms`. Longer delays are left to the heartbeat.
pub(crate) fn schedule_work(delay_ms: i64) {
    if !PUMPING.load(Ordering::SeqCst) {
        return;
    }
    if delay_ms <= 0 {
        DispatchQueue::main().exec_async(pump_once);
    } else if (delay_ms as u128) < HEARTBEAT.as_millis() {
        after(Duration::from_millis(delay_ms as u64), pump_once);
    }
}
