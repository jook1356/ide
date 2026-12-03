//! Win32 glue of the test captures (`testing.rs`, FFI only): where a windowed browser's window
//! really is and which part of it the OS shows (its window region), its picture without the
//! screen (`PrintWindow`), and a plain top-level window the tests put over the app to prove the
//! composite does not depend on what covers the app. Nothing here injects input.

#![cfg(windows)]

use std::sync::mpsc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateRectRgn, CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, ERROR, GetDC, GetDIBits, GetRegionData, GetWindowRgn,
    HGDIOBJ, MapWindowPoints, NULLREGION, RGNDATA, RGNDATAHEADER, ReleaseDC, SelectObject,
};
use windows_sys::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, GetWindowRect,
    IsWindow, IsWindowVisible, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SW_SHOWNOACTIVATE,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

/// `PW_RENDERFULLCONTENT`: also DirectComposition content (Chromium's GPU output).
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = 2;

fn hwnd(h: isize) -> HWND {
    h as HWND
}

/// A rectangle in pixels: `(x, y, width, height)`.
pub(crate) type Px = (i32, i32, u32, u32);

/// Where a child window is and what of it the OS shows.
pub(crate) struct ChildState {
    /// The window's rectangle in its parent's client pixels.
    pub rect: Px,
    pub visible: bool,
    /// The parts of the window (window-relative pixels) its region leaves visible; `None`: no
    /// region, the whole window.
    pub shown: Option<Vec<Px>>,
}

/// The real state of child window `h` of `parent` (not what the app last asked for: placement is
/// asynchronous).
pub(crate) fn child_state(parent: isize, h: isize) -> Option<ChildState> {
    // SAFETY: IsWindow accepts any value.
    if h == 0 || unsafe { IsWindow(hwnd(h)) } == 0 {
        return None;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: `r` is a valid out pointer; MapWindowPoints converts its two points (a RECT is two
    // POINTs) from screen to `parent`'s client coordinates in place.
    unsafe {
        if GetWindowRect(hwnd(h), &mut r) == 0 {
            return None;
        }
        MapWindowPoints(std::ptr::null_mut(), hwnd(parent), (&mut r as *mut RECT).cast::<POINT>(), 2);
    }
    let rect = (r.left, r.top, (r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
    // SAFETY: live window handle.
    let visible = unsafe { IsWindowVisible(hwnd(h)) } != 0;
    // SAFETY: a scratch region receives a copy of the window's region; GetRegionData first
    // reports the size it needs, then fills a buffer of that size (u64-aligned, at least the
    // header). The scratch region is deleted before returning.
    let shown = unsafe {
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if rgn.is_null() {
            return None;
        }
        let kind = GetWindowRgn(hwnd(h), rgn);
        let shown = match kind {
            ERROR => None,
            NULLREGION => Some(Vec::new()),
            _ => {
                let need = GetRegionData(rgn, 0, std::ptr::null_mut()) as usize;
                let mut buf = vec![0u64; need.div_ceil(8).max(std::mem::size_of::<RGNDATAHEADER>().div_ceil(8))];
                let data = buf.as_mut_ptr().cast::<RGNDATA>();
                if GetRegionData(rgn, need as u32, data) == 0 {
                    None
                } else {
                    let n = (*data).rdh.nCount as usize;
                    let rects = std::slice::from_raw_parts((*data).Buffer.as_ptr().cast::<RECT>(), n);
                    Some(
                        rects
                            .iter()
                            .map(|r| (r.left, r.top, (r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32))
                            .collect(),
                    )
                }
            }
        };
        DeleteObject(rgn as HGDIOBJ);
        shown
    };
    Some(ChildState { rect, visible, shown })
}

/// Window `h`'s picture as RGBA (`width` x `height`, its client size), from the window itself
/// (`PrintWindow`, `PW_RENDERFULLCONTENT`), never from the screen: other windows over it do not
/// matter. `Err` when the window gives no picture (all black).
pub(crate) fn print_window(h: isize) -> Result<(u32, u32, Vec<u8>), String> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: IsWindow accepts any value; `r` is a valid out pointer.
    if unsafe { IsWindow(hwnd(h)) == 0 || GetClientRect(hwnd(h), &mut r) == 0 } {
        return Err("no window".into());
    }
    let (w, ht) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || ht <= 0 {
        return Err(format!("empty window {w}x{ht}"));
    }
    let mut out = vec![0u8; w as usize * ht as usize * 4];
    // SAFETY: a memory DC with a bitmap compatible with the window's DC, filled by PrintWindow,
    // read back with GetDIBits into `out`, which holds exactly w*ht*4 bytes for the 32-bit
    // top-down DIB described by `bmi`. Every DC / bitmap obtained is released or deleted.
    let ok = unsafe {
        let wdc = GetDC(hwnd(h));
        if wdc.is_null() {
            return Err("no DC".into());
        }
        let mem = CreateCompatibleDC(wdc);
        let bmp = CreateCompatibleBitmap(wdc, w, ht);
        let old = SelectObject(mem, bmp as HGDIOBJ);
        let printed = PrintWindow(hwnd(h), mem, PW_RENDERFULLCONTENT) != 0;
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
        let read = GetDIBits(mem, bmp, 0, ht as u32, out.as_mut_ptr().cast(), &mut bmi, DIB_RGB_COLORS) == ht;
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(hwnd(h), wdc);
        printed && read
    };
    if !ok {
        return Err("PrintWindow failed".into());
    }
    if !out.as_chunks::<4>().0.iter().any(|p| p[..3] != [0, 0, 0]) {
        return Err("PrintWindow gave an all-black picture".into());
    }
    for px in out.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    Ok((w as u32, ht as u32, out))
}

/// A plain top-level window over the app (topmost, never activated), owned by a thread of its
/// own; closed on drop.
pub(crate) struct Occluder {
    hwnd: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

unsafe extern "system" fn occluder_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: the default window procedure for every message of this plain window; on destroy
    // the thread's message loop ends.
    unsafe {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(h, msg, wp, lp)
    }
}

/// Opens an [`Occluder`] filled with `rgb` over `rect` of `parent`'s client area (pixels).
pub(crate) fn open_occluder(parent: isize, rect: Px, rgb: [u8; 3]) -> Option<Occluder> {
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: `origin` is a valid in/out pointer; an invalid `parent` leaves it unchanged.
    unsafe { ClientToScreen(hwnd(parent), &mut origin) };
    let (tx, rx) = mpsc::channel::<isize>();
    let thread = std::thread::spawn(move || {
        let class: Vec<u16> = "MeninxTestOccluder\0".encode_utf16().collect();
        let title: Vec<u16> = "meninx test occluder\0".encode_utf16().collect();
        // SAFETY: a window class and a window of this thread: the class name and title buffers
        // outlive the calls (registering an already registered class fails harmlessly). The
        // brush becomes the class background (kept for the process). The message loop runs
        // until the window is destroyed (WM_CLOSE -> DefWindowProc -> DestroyWindow ->
        // WM_DESTROY -> PostQuitMessage).
        unsafe {
            let brush = CreateSolidBrush(rgb[0] as u32 | (rgb[1] as u32) << 8 | (rgb[2] as u32) << 16);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(occluder_proc),
                lpszClassName: class.as_ptr(),
                hbrBackground: brush,
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let h = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                origin.x + rect.0,
                origin.y + rect.1,
                rect.2 as i32,
                rect.3 as i32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            let _ = tx.send(h as isize);
            if h.is_null() {
                return;
            }
            ShowWindow(h, SW_SHOWNOACTIVATE);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    let h = rx.recv().ok().filter(|h| *h != 0)?;
    Some(Occluder { hwnd: h, thread: Some(thread) })
}

impl Drop for Occluder {
    fn drop(&mut self) {
        // SAFETY: posts WM_CLOSE (integers only) to the occluder's own thread, which destroys
        // the window and leaves its loop (DestroyWindow is only valid on that thread).
        unsafe {
            PostMessageW(hwnd(self.hwnd), WM_CLOSE, 0, 0);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ------------------------------------------------------------------ window state recorder

/// One state of a browser window as the OS had it, recorded on CEF's UI thread right after a
/// message that changes it reached the window (`WH_CALLWNDPROCRET`), or the app's placement.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WinRec {
    /// Since the recording started.
    pub at: std::time::Duration,
    pub hwnd: isize,
    /// Its parent window (an app window).
    pub parent: isize,
    /// The message (`WM_*`) after which this was read; 0: the app placed it (`placed`).
    pub message: u32,
    /// `Some(rect)`: the app's placement task asked for this rectangle (`windowed_win::place`).
    pub placed: Option<Px>,
    pub visible: bool,
    /// The window's rectangle in its parent's client pixels.
    pub rect: Px,
    /// The parent's client size.
    pub client: (u32, u32),
    /// The window region's bounding box (window-relative); `None`: no region; `Some((0,0,0,0))`:
    /// an empty region.
    pub region: Option<Px>,
}

struct Recorder {
    start: std::time::Instant,
    recs: Vec<WinRec>,
}

static RECORDER: std::sync::Mutex<Option<Recorder>> = std::sync::Mutex::new(None);
static HOOK: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The window's parent when that parent belongs to another thread (an app window: the browser
/// windows of CEF's UI thread are children of iced's windows); else 0. Sends nothing.
fn foreign_parent(h: HWND) -> isize {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_PARENT, GetAncestor, GetDesktopWindow, GetWindowThreadProcessId};
    // SAFETY: these take window handles by value and only read window data.
    unsafe {
        let p = GetAncestor(h, GA_PARENT);
        if p.is_null() || p == GetDesktopWindow() {
            return 0;
        }
        if GetWindowThreadProcessId(p, std::ptr::null_mut()) == GetCurrentThreadId() {
            return 0;
        }
        p as isize
    }
}

/// Reads window `h`'s state (child of `parent`) into a record. Sends nothing.
fn read_state(h: isize, parent: isize, message: u32, placed: Option<Px>, start: std::time::Instant) -> Option<WinRec> {
    use windows_sys::Win32::Graphics::Gdi::GetWindowRgnBox;
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut c = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut rb = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: valid out buffers; MapWindowPoints converts the RECT's two points from screen to
    // `parent`'s client coordinates. GetWindowRect / GetClientRect / GetWindowRgnBox /
    // IsWindowVisible read window data and send nothing.
    unsafe {
        if GetWindowRect(hwnd(h), &mut r) == 0 {
            return None;
        }
        MapWindowPoints(std::ptr::null_mut(), hwnd(parent), (&mut r as *mut RECT).cast::<POINT>(), 2);
        GetClientRect(hwnd(parent), &mut c);
        let kind = GetWindowRgnBox(hwnd(h), &mut rb);
        let px = |r: &RECT| (r.left, r.top, (r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
        Some(WinRec {
            at: start.elapsed(),
            hwnd: h,
            parent,
            message,
            placed,
            visible: IsWindowVisible(hwnd(h)) != 0,
            rect: px(&r),
            client: ((c.right - c.left).max(0) as u32, (c.bottom - c.top).max(0) as u32),
            region: match kind {
                ERROR => None,
                NULLREGION => Some((0, 0, 0, 0)),
                _ => Some(px(&rb)),
            },
        })
    }
}

unsafe extern "system" fn record_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CWPRETSTRUCT, CallNextHookEx, WM_MOVE, WM_SHOWWINDOW, WM_SIZE, WM_WINDOWPOSCHANGED,
    };
    // SAFETY: for `code >= 0` a WH_CALLWNDPROCRET hook gets a valid CWPRETSTRUCT in `lp`; the
    // hook is passed on with CallNextHookEx as the system requires.
    unsafe {
        if code >= 0 {
            let m = &*(lp as *const CWPRETSTRUCT);
            if matches!(m.message, WM_WINDOWPOSCHANGED | WM_SHOWWINDOW | WM_MOVE | WM_SIZE) {
                let parent = foreign_parent(m.hwnd);
                if parent != 0
                    && let Ok(mut g) = RECORDER.lock()
                    && let Some(r) = g.as_mut()
                    && let Some(rec) = read_state(m.hwnd as isize, parent, m.message, None, r.start)
                {
                    r.recs.push(rec);
                }
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
    }
}

/// CEF's UI thread: starts (`true`) or stops recording the states of the browser windows of
/// this thread (every child window of an app window), from now on. Sends nothing.
pub(crate) fn record_states(on: bool) {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROCRET};
    let old = HOOK.swap(0, std::sync::atomic::Ordering::SeqCst);
    if old != 0 {
        // SAFETY: a hook this function installed.
        unsafe { UnhookWindowsHookEx(old as _) };
    }
    if !on {
        return;
    }
    *RECORDER.lock().unwrap() = Some(Recorder { start: std::time::Instant::now(), recs: Vec::new() });
    // SAFETY: a thread-local hook (this thread's windows only) with a procedure of this module;
    // no module handle is needed for a thread of this process.
    let h = unsafe { SetWindowsHookExW(WH_CALLWNDPROCRET, Some(record_proc), std::ptr::null_mut(), GetCurrentThreadId()) };
    HOOK.store(h as isize, std::sync::atomic::Ordering::SeqCst);
}

/// `windowed_win::place` (CEF's UI thread): the app places window `h` at `rect` (parent
/// client px); recorded before the move, while recording.
pub(crate) fn record_placed(h: isize, rect: Px) {
    if HOOK.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        return;
    }
    let parent = foreign_parent(hwnd(h));
    if let Ok(mut g) = RECORDER.lock()
        && let Some(r) = g.as_mut()
        && let Some(rec) = read_state(h, parent, 0, Some(rect), r.start)
    {
        r.recs.push(rec);
    }
}

/// The states recorded so far (the recording goes on).
pub(crate) fn recorded_states() -> Vec<WinRec> {
    RECORDER.lock().unwrap().as_ref().map(|r| r.recs.clone()).unwrap_or_default()
}

