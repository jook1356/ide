//! IME diagnostics of windowed browsers (FFI glue, Windows; `docs/windowed-browser.md`, "IME").
//!
//! With `MENINX_IME_TRACE=1` the log gets every key, character, IME and focus message the
//! focused page window and the app's own windows receive (with the composition string the IME
//! context holds then), and every key event CEF hands to `KeyboardHandler::on_pre_key_event`.
//! That tells whether a composition goes where it should (the page window, CEF's UI thread)
//! and in which order.
//!
//! [`probe`] (tests): sets a composition in the page window's own IME context
//! (`ImmSetCompositionStringW`) and completes it; never OS input. The Korean IME (TSF) only
//! composes keys typed into the foreground window: from a probe it commits the text without
//! the per-key steps, and neither key messages posted to the page window nor the thread's TSF
//! keystroke manager reach it (tried, 2026-12-03), so per-key composition stays a manual check.

#![cfg(windows)]

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::Ime::{
    CPS_COMPLETE, GCS_COMPSTR, GCS_RESULTSTR, HIMC, IME_COMPOSITION_STRING, ImmGetCompositionStringW, ImmGetContext,
    ImmGetConversionStatus, ImmGetOpenStatus, ImmNotifyIME, ImmReleaseContext, ImmSetCompositionStringW, NI_COMPOSITIONSTR,
    SCS_SETSTR,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyboardLayout};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowThreadProcessId, WM_CHAR, WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
    WM_IME_NOTIFY, WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION, WM_INPUTLANGCHANGE, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_SETFOCUS, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// Subclass id of the trace (any constant unique to this module).
const ID: usize = 0x1e_7ace;

/// `MENINX_IME_TRACE=1`: log the key / IME / focus flow (see the module docs).
pub(crate) fn tracing_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MENINX_IME_TRACE").is_ok_and(|v| v == "1" || v == "2"))
}

/// `MENINX_IME_TRACE=2`: also every other message of the traced windows.
fn verbose() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MENINX_IME_TRACE").is_ok_and(|v| v == "2"))
}

/// Milliseconds since the first traced message (one clock for every thread's lines).
fn ms() -> u128 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis()
}

fn name(msg: u32) -> Option<&'static str> {
    Some(match msg {
        WM_KEYDOWN => "WM_KEYDOWN",
        WM_KEYUP => "WM_KEYUP",
        WM_SYSKEYDOWN => "WM_SYSKEYDOWN",
        WM_SYSKEYUP => "WM_SYSKEYUP",
        WM_CHAR => "WM_CHAR",
        WM_IME_CHAR => "WM_IME_CHAR",
        WM_IME_STARTCOMPOSITION => "WM_IME_STARTCOMPOSITION",
        WM_IME_COMPOSITION => "WM_IME_COMPOSITION",
        WM_IME_ENDCOMPOSITION => "WM_IME_ENDCOMPOSITION",
        WM_IME_NOTIFY => "WM_IME_NOTIFY",
        WM_IME_SETCONTEXT => "WM_IME_SETCONTEXT",
        WM_INPUTLANGCHANGE => "WM_INPUTLANGCHANGE",
        WM_SETFOCUS => "WM_SETFOCUS",
        WM_KILLFOCUS => "WM_KILLFOCUS",
        _ => return None,
    })
}

/// The composition (`GCS_COMPSTR`) or result (`GCS_RESULTSTR`) string of `himc`.
fn comp_string(himc: HIMC, which: IME_COMPOSITION_STRING) -> String {
    // SAFETY: the first call asks for the size in bytes (null buffer); the second writes at most
    // that many bytes into a buffer of that size. `himc` is a context of the calling thread's
    // window, released by the caller.
    unsafe {
        let n = ImmGetCompositionStringW(himc, which, std::ptr::null_mut(), 0);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize / 2];
        let n = ImmGetCompositionStringW(himc, which, buf.as_mut_ptr().cast(), n as u32);
        String::from_utf16_lossy(&buf[..(n.max(0) as usize / 2).min(buf.len())])
    }
}

/// Logs message `msg` of window `hwnd` when it is one of the traced ones (`who`: whose window).
/// Read-only: the IME context's strings are read before the window handles the message.
pub(crate) fn trace_message(who: &str, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) {
    if !tracing_on() {
        return;
    }
    let all = verbose();
    let n = match name(msg) {
        Some(n) => n.to_string(),
        // `MENINX_IME_TRACE=2`: every other message too, but the steady ones (painting, the
        // mouse, timers).
        None if all && !matches!(msg, 0x000F | 0x0014 | 0x0020 | 0x0084 | 0x0113 | 0x0200 | 0x02A1 | 0x02A3 | 0x0085 | 0x0086) => {
            format!("msg {msg:#06x}")
        }
        None => return,
    };
    let mut extra = String::new();
    if msg == WM_IME_COMPOSITION {
        // SAFETY: the context of this thread's own window (the message is handled on its
        // thread), released right after; reading its strings changes nothing.
        unsafe {
            let himc = ImmGetContext(hwnd);
            if !himc.is_null() {
                if lparam as u32 & GCS_COMPSTR != 0 {
                    extra += &format!(" comp={:?}", comp_string(himc, GCS_COMPSTR));
                }
                if lparam as u32 & GCS_RESULTSTR != 0 {
                    extra += &format!(" result={:?}", comp_string(himc, GCS_RESULTSTR));
                }
                ImmReleaseContext(hwnd, himc);
            } else {
                extra += " (no IME context)";
            }
        }
    } else if msg == WM_CHAR || msg == WM_IME_CHAR {
        extra = format!(" ch={:?}", char::from_u32(wparam as u32).unwrap_or('?'));
    }
    tracing::info!(
        target: "meninx_web::ime",
        "ime-trace {:>7}ms {who} hwnd={:#x} {n} w={:#x} l={:#x}{extra}",
        ms(),
        hwnd as isize,
        wparam,
        lparam
    );
}

/// Windows already traced (by handle).
static TRACED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

unsafe extern "system" fn page_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    trace_message("page", hwnd, msg, wparam, lparam);
    // SAFETY: forwards the message unchanged to the next window procedure (Chromium's).
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// `MENINX_IME_TRACE=1`: traces the window that has the keyboard focus now (a page window
/// that just took it). Call on CEF's UI thread (`FocusHandler::on_got_focus`): subclassing
/// needs the window's own thread.
pub(crate) fn trace_focused_window() {
    if !tracing_on() {
        return;
    }
    // SAFETY: GetFocus reads this thread's input state; GetWindowThreadProcessId reads a handle.
    let (focus, own) = unsafe {
        let f = GetFocus();
        (f, !f.is_null() && GetWindowThreadProcessId(f, std::ptr::null_mut()) == windows_sys::Win32::System::Threading::GetCurrentThreadId())
    };
    if !own {
        return;
    }
    let mut traced = TRACED.lock().unwrap();
    traced.retain(|&h| crate::windowed_win::alive(h));
    if traced.contains(&(focus as isize)) {
        return;
    }
    traced.push(focus as isize);
    let mut cls = [0u16; 64];
    // SAFETY: `cls` is a writable buffer of the length passed. The window belongs to this
    // thread, as SetWindowSubclass requires; `page_proc` matches `SUBCLASSPROC`.
    let class = unsafe {
        let n = GetClassNameW(focus, cls.as_mut_ptr(), cls.len() as i32);
        SetWindowSubclass(focus, Some(page_proc), ID, 0);
        String::from_utf16_lossy(&cls[..n.max(0) as usize])
    };
    tracing::info!(target: "meninx_web::ime", "ime-trace {:>7}ms tracing page window {:#x} ({class})", ms(), focus as isize);
}

/// The IME state of the window that has the keyboard focus, as text (tests, diagnostics): its
/// class, keyboard layout, whether it has an IME context, open status and conversion mode.
/// Call on the focused window's thread (CEF's UI thread for a page).
fn state_of_focus() -> (HWND, String) {
    // SAFETY: reads this thread's focus, its window's class and IME context (released right
    // after) and the thread's keyboard layout; changes nothing.
    unsafe {
        let f = GetFocus();
        let mut cls = [0u16; 64];
        let n = GetClassNameW(f, cls.as_mut_ptr(), cls.len() as i32);
        let class = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
        let hkl = GetKeyboardLayout(0) as usize;
        let himc = ImmGetContext(f);
        let ctx = if himc.is_null() {
            "no IME context".to_string()
        } else {
            let (mut conv, mut sent) = (0u32, 0u32);
            ImmGetConversionStatus(himc, &mut conv, &mut sent);
            let s = format!("IME context open={} conversion={conv:#x}", ImmGetOpenStatus(himc));
            ImmReleaseContext(f, himc);
            s
        };
        (f, format!("focus {:#x} ({class}) layout {hkl:#x} {ctx}", f as isize))
    }
}

/// Test: sets `steps` (each the whole composition after one key, as a Korean IME shows it:
/// "ㅎ", "하", "한") as the composition of the focused page window's own IME context, then
/// completes it. CEF's UI thread. Returns what each call did, for the log; `Err` when there is
/// no focus or no IME context.
pub(crate) fn probe(steps: &[String]) -> Result<String, String> {
    let (f, state) = state_of_focus();
    if f.is_null() {
        return Err(format!("no focus ({state})"));
    }
    let mut out = state;
    // SAFETY: the context of a window of this thread, released at the end. Each string is a
    // UTF-16 buffer that outlives the call; its size is passed in bytes.
    unsafe {
        let himc = ImmGetContext(f);
        if himc.is_null() {
            return Err(out);
        }
        for s in steps {
            let w: Vec<u16> = s.encode_utf16().collect();
            let ok = ImmSetCompositionStringW(
                himc,
                SCS_SETSTR,
                w.as_ptr().cast(),
                (w.len() * 2) as u32,
                std::ptr::null(),
                0,
            );
            out += &format!(" | set {s:?}: {ok} comp now {:?}", comp_string(himc, GCS_COMPSTR));
        }
        let ok = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
        out += &format!(" | complete: {ok}");
        ImmReleaseContext(f, himc);
    }
    Ok(out)
}
