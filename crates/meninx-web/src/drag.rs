//! Cross-window tab drag (FFI glue): read the OS pointer, find the window under it, and move a
//! click-through ghost window along.
//!
//! While a detail tab is dragged the app polls [`pointer_state`] (~every 16 ms), finds the
//! top-level window under the pointer with [`top_window_at`] (skipping its own ghost) and converts
//! the point into that window's client coordinates with [`client_origin`]. Nothing here drives
//! input (no SetCursorPos / SendInput): it only reads where the pointer is.
//!
//! Windows only; on other systems every query returns `None` and the window calls do nothing
//! (`docs/platforms.md`).

/// The pointer in physical screen pixels and whether the primary (left, honouring swapped
/// buttons) button is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerState {
    pub x: i32,
    pub y: i32,
    pub primary_down: bool,
}

/// Where the pointer is and whether the primary button is held. `None` off Windows or when the
/// desktop cannot be asked (e.g. a locked workstation).
pub fn pointer_state() -> Option<PointerState> {
    #[cfg(windows)]
    return imp::pointer_state();
    #[cfg(not(windows))]
    None
}

/// The topmost visible, non-minimised top-level window containing screen point `(x, y)`
/// (physical px), in z order, skipping every HWND in `skip`, cloaked windows (other virtual
/// desktops, suspended UWP apps) and click-through (`WS_EX_TRANSPARENT`) windows. Any window
/// counts, also other apps', so the caller can tell "over another app" from "over the desktop"
/// (`None`, or the shell's desktop window).
pub fn top_window_at(x: i32, y: i32, skip: &[isize]) -> Option<isize> {
    #[cfg(windows)]
    return imp::top_window_at(x, y, skip);
    #[cfg(not(windows))]
    {
        let _ = (x, y, skip);
        None
    }
}

/// The screen position (physical px) of window `hwnd`'s client-area origin and its scale factor
/// (DPI / 96). `None` off Windows or for an invalid window.
pub fn client_origin(hwnd: isize) -> Option<(i32, i32, f64)> {
    #[cfg(windows)]
    return imp::client_origin(hwnd);
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// Make `hwnd` a drag ghost: always on top, never activated, click-through, no taskbar button,
/// slightly translucent; then show it without activating it. No-op off Windows.
pub fn make_ghost_window(hwnd: isize) {
    #[cfg(windows)]
    imp::make_ghost_window(hwnd);
    #[cfg(not(windows))]
    let _ = hwnd;
}

/// Move window `hwnd` so its outer top-left is at `(x, y)` physical screen px; keeps its size and
/// z order, never activates. No-op off Windows.
pub fn move_window_to(hwnd: isize, x: i32, y: i32) {
    #[cfg(windows)]
    imp::move_window_to(hwnd, x, y);
    #[cfg(not(windows))]
    let _ = (hwnd, x, y);
}

/// Hide window `hwnd` without activating anything. No-op off Windows.
pub fn hide_window(hwnd: isize) {
    #[cfg(windows)]
    imp::hide_window(hwnd);
    #[cfg(not(windows))]
    let _ = hwnd;
}

/// Alpha of the ghost window (255 = opaque).
#[cfg_attr(not(windows), allow(dead_code))]
const GHOST_ALPHA: u8 = 230;

#[cfg(windows)]
mod imp {
    use super::{GHOST_ALPHA, PointerState};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
        IsIconic, IsWindow, IsWindowVisible, LWA_ALPHA, SM_SWAPBUTTON, SW_HIDE, SW_SHOWNOACTIVATE,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_APPWINDOW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, HWND_TOPMOST,
    };

    pub fn pointer_state() -> Option<PointerState> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: GetCursorPos writes into a POINT we own; GetSystemMetrics / GetAsyncKeyState
        // are plain reads of global input state (no input is sent).
        unsafe {
            if GetCursorPos(&mut p) == 0 {
                return None;
            }
            let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
            let primary_down = (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0;
            Some(PointerState { x: p.x, y: p.y, primary_down })
        }
    }

    struct Search<'a> {
        x: i32,
        y: i32,
        skip: &'a [isize],
        found: Option<isize>,
    }

    /// Whether DWM cloaks `hwnd` (another virtual desktop, a suspended UWP app, ...).
    fn cloaked(hwnd: HWND) -> bool {
        let mut v: u32 = 0;
        // SAFETY: `hwnd` comes from EnumWindows; DWM writes one u32 into a local of that size.
        let hr = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&mut v as *mut u32).cast(),
                size_of::<u32>() as u32,
            )
        };
        hr == 0 && v != 0
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` is the `&mut Search` `top_window_at` passes to EnumWindows, alive and
        // not otherwise borrowed for the whole (synchronous) enumeration.
        let s = unsafe { &mut *(lparam as *mut Search) };
        if s.skip.contains(&(hwnd as isize)) {
            return 1;
        }
        let mut r: RECT = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: read-only queries of a window handle EnumWindows just gave us; the RECT is ours.
        // A window that went away in between only makes them fail.
        let hit = unsafe {
            IsWindowVisible(hwnd) != 0
                && IsIconic(hwnd) == 0
                && (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT) == 0
                && GetWindowRect(hwnd, &mut r) != 0
        };
        if !hit || s.x < r.left || s.x >= r.right || s.y < r.top || s.y >= r.bottom || cloaked(hwnd)
        {
            return 1;
        }
        s.found = Some(hwnd as isize);
        0
    }

    pub fn top_window_at(x: i32, y: i32, skip: &[isize]) -> Option<isize> {
        let mut s = Search { x, y, skip, found: None };
        // SAFETY: EnumWindows calls `visit` synchronously, top to bottom in z order, with a
        // pointer to `s`, which outlives the call. Its FALSE return value when `visit` stops the
        // enumeration early is expected, so it is ignored.
        unsafe {
            EnumWindows(Some(visit), &mut s as *mut Search as LPARAM);
        }
        s.found
    }

    pub fn client_origin(hwnd: isize) -> Option<(i32, i32, f64)> {
        let hwnd = hwnd as HWND;
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: IsWindow validates the handle first; ClientToScreen writes into our POINT and
        // GetDpiForWindow only reads (it returns 0 for an invalid window).
        unsafe {
            if hwnd.is_null() || IsWindow(hwnd) == 0 || ClientToScreen(hwnd, &mut p) == 0 {
                return None;
            }
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
            Some((p.x, p.y, scale))
        }
    }

    pub fn make_ghost_window(hwnd: isize) {
        let hwnd = hwnd as HWND;
        // SAFETY: `hwnd` is one of this process's own windows (the app's ghost window, on the event
        // loop thread). Only its extended style, layered alpha, z order and show state change.
        unsafe {
            if hwnd.is_null() || IsWindow(hwnd) == 0 {
                return;
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let ex = (ex & !WS_EX_APPWINDOW)
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT
                | WS_EX_LAYERED
                | WS_EX_TOOLWINDOW;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
            SetLayeredWindowAttributes(hwnd, 0, GHOST_ALPHA, LWA_ALPHA);
            // WS_EX_TOPMOST takes effect only through SetWindowPos; FRAMECHANGED applies the style.
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }

    pub fn move_window_to(hwnd: isize, x: i32, y: i32) {
        let hwnd = hwnd as HWND;
        // SAFETY: `hwnd` is one of this process's own windows; SetWindowPos only moves it (an
        // invalid handle makes it fail harmlessly).
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }

    pub fn hide_window(hwnd: isize) {
        // SAFETY: `hwnd` is one of this process's own windows; SW_HIDE activates nothing (an
        // invalid handle makes it fail harmlessly).
        unsafe {
            ShowWindow(hwnd as HWND, SW_HIDE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_pointer_state_reads() {
        // On Windows the desktop answers (unless locked); elsewhere nothing is known.
        if cfg!(windows) {
            assert!(pointer_state().is_some());
        } else {
            assert_eq!(pointer_state(), None);
        }
    }

    #[test]
    fn drag_top_window_far_off_screen_is_none() {
        assert_eq!(top_window_at(-1_000_000, -1_000_000, &[]), None);
    }

    #[test]
    fn drag_client_origin_of_null_is_none() {
        assert_eq!(client_origin(0), None);
    }

    #[test]
    fn drag_window_calls_on_null_do_nothing() {
        make_ghost_window(0);
        move_window_to(0, 10, 10);
        hide_window(0);
    }

    #[cfg(windows)]
    #[test]
    fn drag_top_window_skips_listed() {
        // Whatever window is under the pointer (if any), skipping it must not return it again.
        let Some(p) = pointer_state() else { return };
        if let Some(w) = top_window_at(p.x, p.y, &[]) {
            assert_ne!(top_window_at(p.x, p.y, &[w]), Some(w));
            assert!(client_origin(w).is_some());
        }
    }
}
