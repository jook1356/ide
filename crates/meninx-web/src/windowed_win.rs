//! Win32 glue of windowed browsers (`windowed.rs`, FFI only): CEF's browser window as a child of
//! the app window, placed, cut and hidden from the app's render pass; its picture for frozen
//! snapshots; the keyboard focus between the two windows.
//!
//! Threads (`docs/windowed-browser.md`, Threads): CEF's browser window belongs to CEF's UI
//! thread (`multi_threaded_message_loop`), the app window to iced's. A call that changes or
//! reads a window through a message (`SetWindowPos`, `ShowWindow`, `SetWindowRgn`,
//! `PrintWindow`, `SetFocus` away from it) waits for that window's thread. So the functions
//! that touch the browser window ([`place`], [`show`], [`set_region`], [`set_parent`],
//! [`capture`], [`reclaim_focus`]) run on CEF's UI thread (`windowed.rs` posts them) and never
//! wait for another thread; the app thread only uses the calls that send nothing ([`alive`],
//! [`parent_of`], [`page_has_focus`], the screen copy of tests). CEF's UI thread may wait for the app window
//! (focus moves, a closing child), which iced's thread answers while it pumps. Nothing here
//! injects input: the key forwarding posts the key message CEF got to the app's own window.

#![cfg(windows)]

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CombineRgn, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateRectRgn, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
    HGDIOBJ, RGN_DIFF, ReleaseDC, SRCCOPY, SelectObject, SetWindowRgn,
};
use windows_sys::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsChild, IsWindow, PostMessageW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    ShowWindow,
};

use crate::gpu::PhysRect;

/// `PW_RENDERFULLCONTENT`: also DirectComposition content (Chromium's GPU output).
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = 2;

fn hwnd(h: isize) -> HWND {
    h as HWND
}

/// Diagnostics (`testing::windowed_counters`): calls of [`place`], [`set_region`], [`show`].
pub(crate) static CALLS: [std::sync::atomic::AtomicU64; 3] =
    [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

fn count(i: usize) {
    CALLS[i].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// `true` while `h` names a live window.
pub(crate) fn alive(h: isize) -> bool {
    // SAFETY: `IsWindow` accepts any value and only reports whether it is a window handle.
    h != 0 && unsafe { IsWindow(hwnd(h)) } != 0
}

/// Moves / sizes the browser window to `rect` (parent client pixels); shows it when `show`.
/// CEF's UI thread (the window's own).
pub(crate) fn place(h: isize, rect: PhysRect, show: bool) {
    if !alive(h) {
        return;
    }
    count(0);
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
    if show {
        hold(h, false);
        flags |= windows_sys::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW;
    }
    // Tests: the creation flash check (`testing::record_windowed_states`) compares every state
    // the OS reports with the placements asked for.
    crate::testing_win::record_placed(h, (rect.x, rect.y, rect.width, rect.height));
    // SAFETY: `h` is a live window of this process (checked above) owned by the calling thread;
    // SetWindowPos only reads the integer arguments.
    unsafe {
        SetWindowPos(hwnd(h), std::ptr::null_mut(), rect.x, rect.y, rect.width as i32, rect.height as i32, flags);
    }
}

/// Makes the browser window `h` a child of window `parent` (the app window or the detail
/// window); it keeps its client-relative position, so the caller places it next. `true` when
/// it moved. CEF's UI thread (the browser window's own): `SetParent` sends the child its
/// position changes there; both parents belong to iced's thread, which pumps, so the input
/// state the windows share does not change.
pub(crate) fn set_parent(h: isize, parent: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetParent;
    if !alive(h) || !alive(parent) {
        return false;
    }
    // SAFETY: both are live windows of this process (checked above); SetParent takes the two
    // handles by value and returns the old parent (null on failure).
    unsafe { !SetParent(hwnd(h), hwnd(parent)).is_null() }
}

/// The window `h` is a child of (0: none or not a window). Any thread: `GetParent` reads the
/// window's links and sends nothing.
pub(crate) fn parent_of(h: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetParent;
    if !alive(h) {
        return 0;
    }
    // SAFETY: GetParent takes a window handle by value and only reads the window's parent link.
    unsafe { GetParent(hwnd(h)) as isize }
}

/// Whether the window is shown (`IsWindowVisible`: reads a style bit, sends nothing).
pub(crate) fn visible(h: isize) -> bool {
    // SAFETY: `IsWindowVisible` accepts any value and only reads the window's state.
    alive(h) && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd(h)) } != 0
}

/// Whether the window takes input (`IsWindowEnabled`: reads a style bit, sends nothing).
pub(crate) fn enabled(h: isize) -> bool {
    // SAFETY: `IsWindowEnabled` accepts any value and only reads the window's state.
    alive(h) && unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(hwnd(h)) } != 0
}

/// Lets the browser window (and its Chromium children, implicitly) take the mouse and keys
/// again, or not (a dialog over a live page, plan ②). A disabled child window is skipped by the
/// OS's hit test: its clicks go to `parent` (the app window: iced's dialog gets them). Before
/// disabling, the keyboard focus moves from the page to `parent` ([`reclaim_focus`]). CEF's UI
/// thread (`EnableWindow` sends `WM_ENABLE` / `WM_CANCELMODE` to the window).
pub(crate) fn set_enabled(h: isize, parent: isize, on: bool) {
    if !alive(h) {
        return;
    }
    if !on {
        reclaim_focus(parent);
    }
    // SAFETY: live window of this process owned by the calling thread; EnableWindow takes it and
    // a flag by value.
    unsafe {
        windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow(hwnd(h), on as i32);
    }
}

/// Shows (without activating) or hides the browser window. CEF's UI thread.
pub(crate) fn show(h: isize, visible: bool) {
    if !alive(h) {
        return;
    }
    count(2);
    // Hidden by the app: held so (CEF shows its DevTools window again on its own); shown:
    // released first.
    if visible {
        hold(h, false);
    }
    // SAFETY: live window of this process owned by the calling thread; ShowWindow takes it and
    // a show command by value.
    unsafe {
        ShowWindow(hwnd(h), if visible { SW_SHOWNA } else { SW_HIDE });
    }
    if !visible {
        hold(h, true);
    }
}

/// Clips the browser window to its `width` x `height` client minus `holes` (window-relative
/// pixels): the app's UI drawn there shows through and gets the mouse. `None` removes the
/// clip; `Some(&[])` with `empty` set leaves nothing visible (the window keeps painting).
/// CEF's UI thread.
pub(crate) fn set_region(h: isize, width: u32, height: u32, holes: Option<&[PhysRect]>, empty: bool) {
    if !alive(h) {
        return;
    }
    count(1);
    // SAFETY: GDI regions are created and combined here; `SetWindowRgn` takes ownership of the
    // region it is given (it must not be deleted after a successful call), every other region is
    // deleted. `h` is a live window of this process.
    unsafe {
        let Some(holes) = holes else {
            SetWindowRgn(hwnd(h), std::ptr::null_mut(), 1);
            return;
        };
        let rgn = if empty {
            CreateRectRgn(0, 0, 0, 0)
        } else {
            CreateRectRgn(0, 0, width as i32, height as i32)
        };
        if rgn.is_null() {
            return;
        }
        for r in holes {
            let hole = CreateRectRgn(r.x, r.y, r.x + r.width as i32, r.y + r.height as i32);
            if !hole.is_null() {
                CombineRgn(rgn, rgn, hole, RGN_DIFF);
                DeleteObject(hole as HGDIOBJ);
            }
        }
        if SetWindowRgn(hwnd(h), rgn, 1) == 0 {
            DeleteObject(rgn as HGDIOBJ);
        }
    }
}

/// The browser window's picture, `width` x `height` pixels as opaque BGRA (top-down): what a
/// frozen view shows instead of the hidden window. Tries `PrintWindow` (also GPU content), then
/// a copy of the screen where the window is. CEF's UI thread (`PrintWindow` sends `WM_PRINT`
/// to the window: answered at once on its own thread).
pub(crate) fn capture(h: isize, width: u32, height: u32) -> Option<Vec<u8>> {
    if !alive(h) || width == 0 || height == 0 {
        return None;
    }
    let (w, ht) = (width as i32, height as i32);
    let mut out = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: standard GDI capture: a memory DC with a bitmap compatible with the window's DC,
    // filled by PrintWindow (or BitBlt from the screen DC), read back with GetDIBits into `out`,
    // which holds exactly width*height*4 bytes for the 32-bit top-down DIB described by `bmi`.
    // Every DC / bitmap obtained is released or deleted before returning.
    let ok = unsafe {
        let wdc = GetDC(hwnd(h));
        if wdc.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(wdc);
        let bmp = CreateCompatibleBitmap(wdc, w, ht);
        let old = SelectObject(mem, bmp as HGDIOBJ);
        let mut ok = PrintWindow(hwnd(h), mem, PW_RENDERFULLCONTENT) != 0;
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -ht,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let read = |out: &mut [u8], bmi: &mut BITMAPINFO| {
            GetDIBits(mem, bmp, 0, height, out.as_mut_ptr().cast(), bmi, DIB_RGB_COLORS) == ht
        };
        ok = ok && read(&mut out, &mut bmi) && out.as_chunks::<4>().0.iter().any(|p| p[..3] != [0, 0, 0]);
        if !ok {
            // Fallback: the pixels on screen where the window is.
            let mut origin = POINT { x: 0, y: 0 };
            ClientToScreen(hwnd(h), &mut origin);
            let sdc = GetDC(std::ptr::null_mut());
            ok = BitBlt(mem, 0, 0, w, ht, sdc, origin.x, origin.y, SRCCOPY) != 0
                && read(&mut out, &mut bmi);
            ReleaseDC(std::ptr::null_mut(), sdc);
        }
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(hwnd(h), wdc);
        ok
    };
    if !ok {
        return None;
    }
    // GDI leaves alpha at 0: the frame is opaque.
    for px in out.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    Some(out)
}

/// App thread: the keyboard focus is in one of `parent`'s child windows (a page). Sends
/// nothing: `GetFocus` reads the input state the app window shares with its child windows.
pub(crate) fn page_has_focus(parent: isize) -> bool {
    // SAFETY: GetFocus takes nothing; IsChild compares two handles by value.
    unsafe {
        let f = GetFocus();
        !f.is_null() && f != hwnd(parent) && IsChild(hwnd(parent), f) != 0
    }
}

/// The app's UI was clicked: the keyboard focus leaves the browser window for the app window
/// (`parent`). Without this the page kept the keys after a click on the terminal. CEF's UI
/// thread: the old focus window (a page) is answered at once; the app window's `WM_SETFOCUS`
/// waits for iced's thread, which pumps.
pub(crate) fn reclaim_focus(parent: isize) {
    // SAFETY: GetFocus / IsChild / SetFocus take window handles by value; the browser window is a
    // child of `parent`, so the two threads share their input state and SetFocus to `parent` is
    // allowed from CEF's UI thread.
    unsafe {
        let f = GetFocus();
        if !f.is_null() && f != hwnd(parent) && IsChild(hwnd(parent), f) != 0 {
            SetFocus(hwnd(parent));
        }
    }
}

/// Window `parent` was activated from the keyboard after page window `page` (a descendant)
/// had the focus: the page takes it back, unless the focus moved on meanwhile (a click on the
/// app, a dialog) or the page is gone or hidden. CEF's UI thread (`activation.rs` posts it),
/// like [`reclaim_focus`]: the app window's `WM_KILLFOCUS` waits for iced's thread, which pumps.
pub(crate) fn refocus_page(parent: isize, page: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    // SAFETY: GetFocus / IsChild / IsWindowVisible / SetFocus take window handles by value; the
    // page is a descendant of `parent`, so both threads share their input state and SetFocus
    // from CEF's UI thread is allowed.
    unsafe {
        if alive(page) && IsChild(hwnd(parent), hwnd(page)) != 0 && IsWindowVisible(hwnd(page)) != 0 && GetFocus() == hwnd(parent) {
            SetFocus(hwnd(page));
        }
    }
}

/// An app shortcut pressed in the page: the app window takes the focus and gets the same key
/// message (posted, so iced reads it as its own key press with the current modifiers). CEF's
/// UI thread, holding no lock (SetFocus waits for the app window's thread).
pub(crate) fn forward_key(parent: isize, message: u32, wparam: WPARAM, lparam: LPARAM) {
    tracing::info!(parent, message, key = wparam as u64, "app shortcut from a page");
    if !alive(parent) {
        return;
    }
    // SAFETY: called on CEF's UI thread, whose input state is shared with the app window's
    // thread (child window), so SetFocus may move the focus to `parent`. PostMessageW queues a
    // copy of the plain key message (integers only) to the app's own window.
    unsafe {
        SetFocus(hwnd(parent));
        PostMessageW(hwnd(parent), message, wparam, lparam);
    }
}


/// Test / diagnostics: the app window's client area as the user sees it (the browser windows
/// included), copied from the screen: `(width, height, RGBA)`. A read-only screen copy, no input.
pub(crate) fn capture_client_on_screen(parent: isize) -> Option<(u32, u32, Vec<u8>)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    if !alive(parent) {
        return None;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: `r` is a valid out pointer for a live window of this process.
    if unsafe { GetClientRect(hwnd(parent), &mut r) } == 0 {
        return None;
    }
    let (w, h) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
    if w == 0 || h == 0 {
        return None;
    }
    let mut bgra = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: a memory DC + bitmap filled by BitBlt from the screen DC at the window's client
    // origin, read back with GetDIBits into `bgra` (exactly w*h*4 bytes for the 32-bit
    // top-down DIB in `bmi`); every DC and bitmap is released or deleted before returning.
    let ok = unsafe {
        let mut origin = POINT { x: 0, y: 0 };
        ClientToScreen(hwnd(parent), &mut origin);
        let sdc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(sdc);
        let bmp = CreateCompatibleBitmap(sdc, w as i32, h as i32);
        let old = SelectObject(mem, bmp as HGDIOBJ);
        let mut ok = BitBlt(mem, 0, 0, w as i32, h as i32, sdc, origin.x, origin.y, SRCCOPY) != 0;
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        ok = ok && GetDIBits(mem, bmp, 0, h, bgra.as_mut_ptr().cast(), &mut bmi, DIB_RGB_COLORS) == h as i32;
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), sdc);
        ok
    };
    if !ok {
        return None;
    }
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    Some((w, h, bgra))
}

/// Test / diagnostics, app thread: the browser window `h` as the OS has it: visible, its
/// rectangle in `parent`'s client pixels and the bounding box of its region (window-relative;
/// `None`: no region). Sends nothing (reads window state only).
pub(crate) fn window_state(parent: isize, h: isize) -> Option<(bool, PhysRect, Option<PhysRect>)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{GetWindowRgnBox, MapWindowPoints, NULLREGION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};
    if !alive(h) || !alive(parent) {
        return None;
    }
    let rect = |r: &RECT| PhysRect {
        x: r.left,
        y: r.top,
        width: (r.right - r.left).max(0) as u32,
        height: (r.bottom - r.top).max(0) as u32,
    };
    // SAFETY: `r` and `rb` are valid out buffers; MapWindowPoints converts the two points of `r`
    // (a RECT is two POINTs) from screen to `parent`'s client coordinates. None of these calls
    // sends a message to the window's thread.
    unsafe {
        let visible = IsWindowVisible(hwnd(h)) != 0;
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetWindowRect(hwnd(h), &mut r) == 0 {
            return None;
        }
        MapWindowPoints(std::ptr::null_mut(), hwnd(parent), (&mut r as *mut RECT).cast(), 2);
        let mut rb = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let kind = GetWindowRgnBox(hwnd(h), &mut rb);
        let region = (kind >= NULLREGION).then(|| rect(&rb));
        Some((visible, rect(&r), region))
    }
}

/// Test only: posts a key press (down + up) of virtual key `vk` to Chromium's input window
/// inside the browser window `h` (`Chrome_WidgetWin_*`), as if the OS delivered it there. A
/// message to the app's own window: nothing reaches other windows or the OS input queue.
pub(crate) fn post_key_to_page(h: isize, vk: u16) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC, MapVirtualKeyW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_KEYUP};
    let target = input_window(h);
    if target == 0 {
        tracing::warn!(h, "post_key_to_page: no Chrome_WidgetWin child");
        return false;
    }
    // SAFETY: MapVirtualKeyW takes integers; PostMessageW queues plain integers to a window of
    // this process.
    unsafe {
        let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC);
        let down = 1 | (scan << 16) as isize;
        let up = down | (1 << 30) | (1 << 31);
        PostMessageW(hwnd(target), WM_KEYDOWN, vk as WPARAM, down);
        PostMessageW(hwnd(target), WM_KEYUP, vk as WPARAM, up);
    }
    true
}

/// Answers messages other threads sent to this thread's windows (no posted message is taken):
/// CEF's UI thread closing a windowed browser waits for its parent window, the app window, whose
/// thread is then waiting for the browsers to close (`runtime.rs` shutdown).
pub(crate) fn answer_sent_messages() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_NOREMOVE, PeekMessageW};
    // SAFETY: `msg` is a valid out buffer; PeekMessageW with PM_NOREMOVE dispatches pending sent
    // messages to their window procedures and leaves the posted ones queued.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
}

/// Test / diagnostics: the active window and the keyboard focus window of the calling thread's
/// input state (shared with the browser windows' thread), as HWNDs (0: none). Sends nothing.
pub(crate) fn focus_state() -> (isize, isize) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    // SAFETY: GetActiveWindow and GetFocus take nothing and only read the thread's input state.
    unsafe { (GetActiveWindow() as isize, GetFocus() as isize) }
}

/// Chromium's input window of browser window `h` (`Chrome_WidgetWin_*`: `h` itself in the Chrome
/// runtime style, else a child), 0 when there is none. Sends nothing (`GetClassName`,
/// `EnumChildWindows` read window data).
fn input_window(h: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW};
    unsafe extern "system" fn find(child: HWND, out: LPARAM) -> i32 {
        let mut name = [0u16; 64];
        // SAFETY: `name` is a writable buffer of the length passed; `out` points at the `isize`
        // of `input_window` for the duration of the enumeration.
        unsafe {
            let n = GetClassNameW(child, name.as_mut_ptr(), name.len() as i32);
            if String::from_utf16_lossy(&name[..n.max(0) as usize]).starts_with("Chrome_WidgetWin") {
                *(out as *mut isize) = child as isize;
                return 0;
            }
        }
        1
    }
    if !alive(h) {
        return 0;
    }
    let mut target: isize = 0;
    // SAFETY: the callback only writes the found handle through the pointer to `target`, which
    // outlives the synchronous enumeration.
    unsafe {
        if find(hwnd(h), &mut target as *mut isize as LPARAM) == 1 {
            EnumChildWindows(hwnd(h), Some(find), &mut target as *mut isize as LPARAM);
        }
    }
    target
}

/// Test only: the keyboard focus is in browser window `h` (it or a window inside it). Sends
/// nothing.
pub(crate) fn focus_in(h: isize) -> bool {
    // SAFETY: GetFocus takes nothing; IsChild compares two handles by value.
    unsafe {
        let f = GetFocus();
        alive(h) && !f.is_null() && (f == hwnd(h) || IsChild(hwnd(h), f) != 0)
    }
}

/// Test only: posts a press of the mouse's back (`true`) or forward button (`XBUTTON1` /
/// `XBUTTON2`, down + up) at the middle of the page to its input window, as if the OS delivered
/// it there. A message to the app's own window: no OS input, the real mouse is not involved.
pub(crate) fn post_xbutton_to_page(h: isize, back: bool) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, WM_XBUTTONDOWN, WM_XBUTTONUP};
    let target = input_window(h);
    if target == 0 {
        return false;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: `r` is a valid out buffer; PostMessageW queues plain integers to a window of this
    // process.
    unsafe {
        GetClientRect(hwnd(target), &mut r);
        let pos = ((r.right / 2) & 0xffff) as isize | (((r.bottom / 2) & 0xffff) as isize) << 16;
        let button: usize = if back { 1 } else { 2 };
        // MK_XBUTTON1 = 0x20, MK_XBUTTON2 = 0x40 in the low word while it is down.
        let down = (button << 16) | (0x10 << button);
        PostMessageW(hwnd(target), WM_XBUTTONDOWN, down, pos);
        PostMessageW(hwnd(target), WM_XBUTTONUP, button << 16, pos);
    }
    true
}

/// Test only: browser window `h` or a window inside it is registered as an OLE drop target
/// (`RegisterDragDrop` sets the `OleDropTargetInterface` property): files and text dragged from
/// other programs (Explorer) can be dropped on the page. Reads window properties only.
pub(crate) fn is_drop_target(h: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetPropW};
    unsafe extern "system" fn check(child: HWND, out: LPARAM) -> i32 {
        let name: Vec<u16> = "OleDropTargetInterface\0".encode_utf16().collect();
        // SAFETY: `name` is a NUL-terminated UTF-16 string; `out` points at the `bool` of
        // `is_drop_target` for the duration of the enumeration.
        unsafe {
            if !GetPropW(child, name.as_ptr()).is_null() {
                *(out as *mut bool) = true;
                return 0;
            }
        }
        1
    }
    if !alive(h) {
        return false;
    }
    let mut found = false;
    // SAFETY: the callback only writes through the pointer to `found`, which outlives the
    // synchronous enumeration.
    unsafe {
        if check(hwnd(h), &mut found as *mut bool as LPARAM) == 1 {
            EnumChildWindows(hwnd(h), Some(check), &mut found as *mut bool as LPARAM);
        }
    }
    found
}

/// Test only: sends window `parent` (the app's own window, this thread's) a `WM_ACTIVATE` with
/// `state` (`WA_INACTIVE` 0, `WA_ACTIVE` 1, `WA_CLICKACTIVE` 2), as the OS does when the
/// activation changes; the real activation does not change. Same thread: no wait for another.
pub(crate) fn send_activate(parent: isize, state: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_ACTIVATE};
    if !alive(parent) {
        return;
    }
    // SAFETY: a plain message with integer arguments to a live window of this process, owned
    // by the calling thread (its window procedure runs directly).
    unsafe {
        SendMessageW(hwnd(parent), WM_ACTIVATE, state as WPARAM, 0);
    }
}

/// Test only: posts a turn of the mouse wheel (`delta`: 120 = one notch away from the user) with
/// Ctrl held (`MK_CONTROL` in the message, which Chromium reads) at the middle of the page to its
/// input window, as if the OS delivered it there. Only when the page's own window is what the OS
/// shows at that point (Chromium hands a wheel message on to the window under its point, and
/// drops it when that is another program's): `Err` says what is there instead. A message to the
/// app's own window, no OS input.
pub(crate) fn post_ctrl_wheel_to_page(h: isize, delta: i16) -> Result<(), String> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, WM_MOUSEWHEEL, WindowFromPoint};
    let target = input_window(h);
    if target == 0 {
        return Err("no input window".into());
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: `r` / `pt` are valid buffers; WindowFromPoint and IsChild read window data;
    // PostMessageW queues plain integers to a window of this process.
    unsafe {
        GetClientRect(hwnd(target), &mut r);
        let mut pt = POINT { x: r.right / 2, y: r.bottom / 2 };
        ClientToScreen(hwnd(target), &mut pt);
        let under = WindowFromPoint(pt);
        if under != hwnd(target) && IsChild(hwnd(target), under) == 0 {
            return Err(format!("another window {:?} is at the page's middle", under as isize));
        }
        const MK_CONTROL: usize = 0x0008;
        let wparam = ((delta as u16 as usize) << 16) | MK_CONTROL;
        let lparam = (pt.x & 0xffff) as isize | ((pt.y & 0xffff) as isize) << 16;
        PostMessageW(hwnd(target), WM_MOUSEWHEEL, wparam, lparam);
    }
    Ok(())
}

// ------------------------------------------------------------------ held hidden

/// Browser windows about to be created per parent window (`expect_browser_window`): the next
/// child windows CEF's UI thread creates in that parent are theirs.
static EXPECTED: std::sync::Mutex<Vec<(isize, u32)>> = std::sync::Mutex::new(Vec::new());
/// The `WH_CBT` hook on CEF's UI thread (0: not installed yet).
static CBT_HOOK: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
/// Window property of a browser window the app wants hidden: the OS may not show it.
const HELD: &str = "MeninxWindowedHeld\0";

fn held_name() -> Vec<u16> {
    HELD.encode_utf16().collect()
}

/// A windowed browser is about to be created as a child of `parent` (any thread, before
/// `browser_host_create_browser` / `show_dev_tools`). CEF moves its window to (0, 0) of the
/// parent and shows it itself while creating it, before the app can place it: the page flashed
/// at the window's top-left corner for ~50 ms. So the window is held hidden from its creation
/// on: a hook on CEF's UI thread ([`cbt_proc`]) marks the next child window CEF creates in
/// `parent` and subclasses it ([`held_proc`]), and while it is marked, every attempt to show it
/// is turned into nothing. [`place`] (shown) and [`show`] release it, [`show`]`(false)` holds
/// it again. The hook is installed (once) by a task posted to CEF's UI thread first, so it runs
/// before CEF's own creation task.
pub(crate) fn expect_browser_window(parent: isize) {
    {
        let mut e = EXPECTED.lock().unwrap();
        match e.iter_mut().find(|(p, _)| *p == parent) {
            Some((_, n)) => *n += 1,
            None => e.push((parent, 1)),
        }
    }
    if CBT_HOOK.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        crate::devtools::on_ui(install_cbt_hook);
    }
}

/// CEF's UI thread: installs [`cbt_proc`] for this thread's windows (once).
fn install_cbt_hook() {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowsHookExW, WH_CBT};
    if CBT_HOOK.load(std::sync::atomic::Ordering::SeqCst) != 0 {
        return;
    }
    // SAFETY: a thread-local hook (windows of CEF's UI thread only) with a procedure of this
    // module; a hook of a thread of this process needs no module handle. Kept for the process.
    let h = unsafe { SetWindowsHookExW(WH_CBT, Some(cbt_proc), std::ptr::null_mut(), GetCurrentThreadId()) };
    if h.is_null() {
        tracing::warn!("windowed: no creation hook, new browser windows may flash at (0, 0)");
        return;
    }
    CBT_HOOK.store(h as isize, std::sync::atomic::Ordering::SeqCst);
}

/// `WH_CBT` on CEF's UI thread: a child window created in a parent that expects a browser
/// window ([`expect_browser_window`]) is that browser's: held hidden and subclassed. Sends
/// nothing (properties and the subclass are set on the new window of this thread).
unsafe extern "system" fn cbt_proc(code: i32, wp: WPARAM, lp: LPARAM) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CBT_CREATEWNDW, CallNextHookEx, HCBT_CREATEWND, SetPropW, WS_CHILD};
    // SAFETY: for HCBT_CREATEWND, `wp` is the new window and `lp` a valid CBT_CREATEWNDW whose
    // `lpcs` points at its CREATESTRUCTW for the duration of the call. SetPropW / SetWindowSubclass
    // act on that window of this thread. The hook is passed on with CallNextHookEx.
    unsafe {
        if code == HCBT_CREATEWND as i32 {
            let cs = &*(*(lp as *const CBT_CREATEWNDW)).lpcs;
            let parent = cs.hwndParent as isize;
            if parent != 0 && (cs.style as u32 & WS_CHILD) != 0 && take_expected(parent) {
                let h = wp as HWND;
                SetPropW(h, held_name().as_ptr(), 1 as _);
                SetWindowSubclass(h, Some(held_proc), 1, 0);
                tracing::debug!(hwnd = h as isize, parent, "windowed browser window held hidden until placed");
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
    }
}

/// One browser window less expected in `parent`; `true` when one was.
fn take_expected(parent: isize) -> bool {
    let mut e = EXPECTED.lock().unwrap();
    let Some(i) = e.iter().position(|(p, n)| *p == parent && *n > 0) else { return false };
    e[i].1 -= 1;
    if e[i].1 == 0 {
        e.swap_remove(i);
    }
    true
}

/// The subclass of a browser window: while it is held ([`HELD`]), a move / size that would show
/// it does not (`SWP_SHOWWINDOW` removed: `ShowWindow` and `SetWindowPos` both show a window
/// through it). CEF's UI thread (the window's own).
unsafe extern "system" fn held_proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _data: usize,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetPropW, RemovePropW, SWP_SHOWWINDOW, WINDOWPOS, WM_NCDESTROY, WM_WINDOWPOSCHANGING,
    };
    // SAFETY: for WM_WINDOWPOSCHANGING `lp` is the WINDOWPOS the window procedure may change
    // (that is its purpose); GetPropW / RemovePropW / RemoveWindowSubclass act on this window
    // of this thread; DefSubclassProc passes every message on.
    unsafe {
        if msg == WM_WINDOWPOSCHANGING && !GetPropW(h, held_name().as_ptr()).is_null() {
            let pos = &mut *(lp as *mut WINDOWPOS);
            if pos.flags & SWP_SHOWWINDOW != 0 {
                pos.flags &= !SWP_SHOWWINDOW;
                HELD_SHOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if msg == WM_NCDESTROY {
            RemovePropW(h, held_name().as_ptr());
            RemoveWindowSubclass(h, Some(held_proc), id);
        }
        DefSubclassProc(h, msg, wp, lp)
    }
}

/// Diagnostics: shows of held windows turned into nothing.
pub(crate) static HELD_SHOWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Holds the browser window hidden (`true`: nothing but [`hold`]`(h, false)` shows it again) or
/// releases it. CEF's UI thread (the window's own: its properties).
fn hold(h: isize, held: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{RemovePropW, SetPropW};
    // SAFETY: a live window of this process (callers check); the property is a plain marker.
    unsafe {
        if held {
            SetPropW(hwnd(h), held_name().as_ptr(), 1 as _);
        } else {
            RemovePropW(hwnd(h), held_name().as_ptr());
        }
    }
}
