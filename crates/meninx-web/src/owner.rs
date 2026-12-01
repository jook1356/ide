//! Window ownership (FFI glue): the app's detail window "pinned" to the app window.
//!
//! Hermes Desk pins a region window with Electron's `BrowserWindow.setParentWindow`, which on
//! Windows sets the window's *owner* (`GWLP_HWNDPARENT`, not `SetParent`): an owned window stays
//! in front of its owner, is minimised and restored with it, and is destroyed with it. winit only
//! offers an owner at creation time, so the app sets it on the live window here, the same way
//! Electron does (including its hide / show to make the change take effect at once).
//!
//! macOS: the closest match is an `NSWindow` child window (`addChildWindow:ordered:`): it stays
//! above its parent and is minimised with it; unlike a Windows owned window it also moves with
//! the parent. Handles there are the windows' `NSView`s (raw-window-handle's `AppKit` handle).

/// Make window `child` owned by `owner`, or an ordinary top-level window again with `None`.
/// Handles are HWNDs on Windows and `NSView`s on macOS (the window is the view's window); call on
/// the event loop (main) thread. No-op when the owner is already the requested one, and on other
/// systems.
pub fn set_window_owner(child: isize, owner: Option<isize>) {
    #[cfg(windows)]
    imp::set_owner(child, owner.unwrap_or(0));
    #[cfg(target_os = "macos")]
    mac::set_owner(child, owner);
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (child, owner);
}

/// The owner of window `child`, if any: an HWND on Windows, the parent window's content `NSView`
/// on macOS, `None` elsewhere.
pub fn window_owner(child: isize) -> Option<isize> {
    #[cfg(windows)]
    return imp::owner(child);
    #[cfg(target_os = "macos")]
    return mac::owner(child);
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = child;
        None
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    /// `NSWindowAbove` (`NSWindowOrderingMode`).
    const NS_WINDOW_ABOVE: isize = 1;

    /// The `NSWindow` of `view` (null when the view is not in a window).
    ///
    /// SAFETY (caller): `view` is a live `NSView` of this process, used on the main thread.
    unsafe fn window_of(view: isize) -> *mut AnyObject {
        let view = view as *mut AnyObject;
        if view.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: `-[NSView window]` takes no arguments and returns an unretained `NSWindow *`
        // (or nil); the caller guarantees a live view on the main thread.
        unsafe { msg_send![view, window] }
    }

    pub fn set_owner(child: isize, owner: Option<isize>) {
        // SAFETY: `child` / `owner` are the `NSView`s of this process's own live winit windows,
        // taken from raw-window-handle inside `iced::window::run`, which runs on the event loop
        // (main) thread as AppKit requires. Only documented `NSWindow` methods are sent, with
        // the argument types of their signatures (`NSWindow *`, `NSWindowOrderingMode`); every
        // window pointer is checked for nil first. Nothing is retained or released here: AppKit
        // keeps its own references in `childWindows`.
        unsafe {
            let win = window_of(child);
            if win.is_null() {
                tracing::warn!("detail window pin: no NSWindow for view {child:#x}");
                return;
            }
            let current: *mut AnyObject = msg_send![win, parentWindow];
            let wanted = owner.map_or(std::ptr::null_mut(), |o| window_of(o));
            if current == wanted {
                return;
            }
            if !current.is_null() {
                let _: () = msg_send![current, removeChildWindow: win];
            }
            if !wanted.is_null() {
                let _: () = msg_send![wanted, addChildWindow: win, ordered: NS_WINDOW_ABOVE];
            }
        }
        tracing::info!(
            "detail window pin: child window of {}",
            owner.map_or("none".to_owned(), |o| format!("{o:#x}"))
        );
    }

    pub fn owner(child: isize) -> Option<isize> {
        // SAFETY: as in `set_owner`; read-only getters (`parentWindow`, `contentView`), each
        // result checked for nil.
        unsafe {
            let win = window_of(child);
            if win.is_null() {
                return None;
            }
            let parent: *mut AnyObject = msg_send![win, parentWindow];
            if parent.is_null() {
                return None;
            }
            let view: *mut AnyObject = msg_send![parent, contentView];
            (!view.is_null()).then_some(view as isize)
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GW_OWNER, GWLP_HWNDPARENT, GetWindow, GetWindowLongPtrW,
        GetWindowPlacement, IsWindowVisible, SW_HIDE, SetWindowLongPtrW, ShowWindow,
        WINDOWPLACEMENT,
    };

    pub fn set_owner(child: isize, owner: isize) {
        let hwnd = child as HWND;
        // SAFETY: `child` is the handle of one of this process's own live windows (taken from
        // winit inside `window::run` on the event loop thread); these calls only read or write
        // its owner and show state, and the placement struct is a plain C struct we own.
        unsafe {
            if GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) == owner {
                return;
            }
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner);
            // Like Electron: re-show the window so the new owner takes effect immediately.
            if IsWindowVisible(hwnd) != 0 {
                let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
                wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                if GetWindowPlacement(hwnd, &mut wp) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                    ShowWindow(hwnd, wp.showCmd as i32);
                }
                BringWindowToTop(hwnd);
            }
        }
    }

    pub fn owner(child: isize) -> Option<isize> {
        // SAFETY: read-only query on one of this process's own window handles.
        let o = unsafe { GetWindow(child as HWND, GW_OWNER) };
        (!o.is_null()).then_some(o as isize)
    }
}
