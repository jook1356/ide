//! Whether an app window is the active window, its windowed browsers included (FFI glue on
//! Windows, `docs/windowed-browser.md` "Focus").
//!
//! iced (winit) reports a window `Focused` only while it is active *and* holds the keyboard
//! focus itself. A windowed browser is a child window with its own keyboard focus: while a page
//! has it, iced sees the app window `Unfocused` although it is still the window the person
//! works in, and the app deactivating meanwhile reaches iced as nothing at all. So whether a
//! window is active is read from the OS ([`window_active`]), and [`watch_activation`] hooks the
//! window so that every activation change is reported ([`activation_changes`]).
//!
//! The hook also gives a page its keyboard focus back: Windows hands the focus of a window
//! activated from the keyboard (Alt+Tab, the taskbar) to the window itself, so a page that had
//! it would lose it to the app on every return (in Chrome, and with off-screen pages, it stays
//! in the page). A click that activates the window leaves the focus to what was clicked.

use iced::Subscription;
use iced::futures::channel::mpsc;
use iced::futures::stream::{self, StreamExt as _};
use std::sync::Mutex;

/// Windows watched by [`watch_activation`]: the app's own top-level windows.
static WATCHED: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// Listeners of [`activation_changes`].
static LISTENERS: Mutex<Vec<mpsc::UnboundedSender<isize>>> = Mutex::new(Vec::new());

/// Hooks the app's top-level window `hwnd` (Windows; a no-op elsewhere): its activation changes
/// are reported by [`activation_changes`], and a page of it that had the keyboard focus gets it
/// back when the window is activated from the keyboard. Call on the window's own thread (iced's,
/// `window::run`); calling it again changes nothing.
pub fn watch_activation(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    {
        let mut w = WATCHED.lock().unwrap();
        w.retain(|&h| alive(h));
        if !w.contains(&hwnd) {
            w.push(hwnd);
        }
    }
    #[cfg(windows)]
    imp::hook(hwnd);
}

/// The windows ([`watch_activation`]) whose activation changed: ask [`window_active`] then.
pub fn activation_changes() -> Subscription<isize> {
    Subscription::run(|| {
        stream::once(async {
            let (tx, rx) = mpsc::unbounded();
            LISTENERS.lock().unwrap().push(tx);
            rx
        })
        .flatten()
    })
}

fn notify(hwnd: isize) {
    let mut l = LISTENERS.lock().unwrap();
    l.retain(|tx| tx.unbounded_send(hwnd).is_ok());
}

/// Whether window `hwnd` is the active window: the foreground window is it, or a window it
/// owns that is not another of the app's windows (a page's file chooser, a pop-up). A page of
/// it holding the keyboard focus does not change that. `None` where the OS is not asked (not
/// Windows): use iced's `Focused` / `Unfocused` there. Any thread; sends nothing.
pub fn window_active(hwnd: isize) -> Option<bool> {
    #[cfg(windows)]
    {
        let watched = WATCHED.lock().unwrap().clone();
        Some(active_in(imp::foreground(), hwnd, imp::owner, &watched))
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// Whether the keyboard focus is in a window inside `hwnd` (a windowed page), not `hwnd`
/// itself. With [`window_active`] it tells "a page of this window took the keys" from "the person
/// left the window". `false` off Windows. Any thread of the app; sends nothing.
pub fn focus_in_child(hwnd: isize) -> bool {
    #[cfg(windows)]
    return imp::focus_in_child(hwnd);
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// [`window_active`] without the OS: `fg` is the foreground window, `owner` a window's owner
/// (0: none), `watched` the app's own top-level windows.
fn active_in(fg: isize, hwnd: isize, owner: impl Fn(isize) -> isize, watched: &[isize]) -> bool {
    let mut w = fg;
    // Owner chains are short; the bound only guards against a cycle while windows change.
    for _ in 0..16 {
        if w == 0 {
            return false;
        }
        if w == hwnd {
            return true;
        }
        // Another app window (the pinned detail window is owned by the app window): that one
        // is active, not `hwnd`.
        if watched.contains(&w) {
            return false;
        }
        w = owner(w);
    }
    false
}

fn alive(h: isize) -> bool {
    #[cfg(windows)]
    {
        crate::windowed_win::alive(h)
    }
    #[cfg(not(windows))]
    {
        h != 0
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GW_OWNER, GetForegroundWindow, GetWindow, IsChild, WA_ACTIVE, WA_INACTIVE, WM_ACTIVATE, WM_KILLFOCUS,
    };

    /// Subclass id (any constant unique to this module).
    const ID: usize = 0xac_7173;

    /// Per watched window: the page (child window) that had the keyboard focus when it was
    /// deactivated (0: none).
    static LAST_FOCUS: Mutex<Vec<(isize, isize)>> = Mutex::new(Vec::new());

    pub fn hook(hwnd: isize) {
        // SAFETY: `hwnd` is one of this process's live top-level windows, hooked on the thread
        // that owns it (iced's, from `window::run`), as subclassing requires; `proc_` matches
        // `SUBCLASSPROC`. Setting the same subclass again only replaces its data.
        unsafe {
            SetWindowSubclass(hwnd as HWND, Some(proc_), ID, 0);
        }
    }

    pub fn focus_in_child(h: isize) -> bool {
        // SAFETY: GetFocus reads the input state the app's windows share (a child window of
        // another thread shares its parent's); IsChild compares two handles by value.
        unsafe {
            let f = GetFocus();
            !f.is_null() && f as isize != h && IsChild(h as HWND, f) != 0
        }
    }

    pub fn foreground() -> isize {
        // SAFETY: takes nothing, reads the system's foreground window.
        unsafe { GetForegroundWindow() as isize }
    }

    pub fn owner(h: isize) -> isize {
        // SAFETY: GetWindow takes a handle by value (an invalid one yields null) and only reads
        // the window's owner link.
        unsafe { GetWindow(h as HWND, GW_OWNER) as isize }
    }

    fn set_last(hwnd: isize, page: isize) {
        let mut l = LAST_FOCUS.lock().unwrap();
        l.retain(|(w, _)| *w != hwnd && crate::windowed_win::alive(*w));
        if page != 0 {
            l.push((hwnd, page));
        }
    }

    fn take_last(hwnd: isize) -> isize {
        let mut l = LAST_FOCUS.lock().unwrap();
        let page = l.iter().find(|(w, _)| *w == hwnd).map_or(0, |(_, p)| *p);
        l.retain(|(w, _)| *w != hwnd);
        page
    }

    unsafe extern "system" fn proc_(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        crate::ime_win::trace_message("app", hwnd, msg, wparam, lparam);
        if msg == WM_KILLFOCUS {
            // SAFETY: forwards the message unchanged to the next window procedure (winit's).
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            // The keys went to a window inside this one: a windowed page took them (a click into
            // it, `WebView::set_focus`), whether or not this window is the active one (iced
            // reports nothing for an inactive window, CEF not always). The app hears it as a
            // change: its widgets give up their focus (`focus_in_child`).
            // SAFETY: IsChild compares two handles by value.
            if wparam != 0 && unsafe { IsChild(hwnd, wparam as HWND) } != 0 {
                super::notify(hwnd as isize);
            }
            return r;
        }
        if msg != WM_ACTIVATE {
            // SAFETY: forwards the message unchanged to the next window procedure (winit's).
            return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        }
        let h = hwnd as isize;
        let state = (wparam & 0xffff) as u32;
        let minimized = (wparam >> 16) & 0xffff != 0;
        if state == WA_INACTIVE {
            // The focus is still where it was: a page's window keeps it until the activation
            // moved on (`WM_KILLFOCUS` comes after this message).
            // SAFETY: GetFocus reads the thread's input state; IsChild compares two handles.
            let focus = unsafe { GetFocus() } as isize;
            let page = if focus != 0 && focus != h && unsafe { IsChild(hwnd, focus as HWND) } != 0 { focus } else { 0 };
            set_last(h, page);
        }
        // SAFETY: as above; Windows activates the window (and focuses it) here.
        let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        if state == WA_ACTIVE && !minimized {
            // Activated from the keyboard (not by a click, `WA_CLICKACTIVE`): the focus goes back
            // to the page that had it. Its window belongs to CEF's UI thread: set there (posted,
            // this thread never waits for it).
            let page = take_last(h);
            if page != 0 {
                crate::devtools::on_ui(move || crate::windowed_win::refocus_page(h, page));
            }
        } else if state != WA_INACTIVE {
            take_last(h);
        }
        super::notify(h);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::active_in;

    #[test]
    fn active_follows_owners_but_not_other_app_windows() {
        // 10: the app window, 20: the detail window (owned by 10 when pinned), 30: a page's
        // file chooser owned by 10, 40: a pop-up owned by the detail window, 50: another program.
        let owner = |h: isize| match h {
            20 | 30 => 10,
            40 => 20,
            _ => 0,
        };
        let watched = [10, 20];
        assert!(active_in(10, 10, owner, &watched));
        assert!(active_in(30, 10, owner, &watched));
        assert!(!active_in(20, 10, owner, &watched));
        assert!(active_in(20, 20, owner, &watched));
        assert!(!active_in(40, 10, owner, &watched));
        assert!(active_in(40, 20, owner, &watched));
        assert!(!active_in(50, 10, owner, &watched));
        assert!(!active_in(0, 10, owner, &watched));
    }
}
