//! Plan ②: the composited UI (windowed browsers only, Windows; on by default with windowed
//! browsers, `MENINX_BROWSER_COMPOSITE=0` turns it off). iced's whole window is drawn into a
//! DirectComposition visual that sits **on top of** the window's child windows (the browser
//! windows), with per-pixel alpha (`docs/windowed-browser.md`, "Plan ②: composited UI").
//!
//! - wgpu's DX12 surface is made from a DirectComposition visual
//!   (`WGPU_DX12_PRESENTATION_SYSTEM=Visual`), and its target is topmost over the child windows
//!   (`WGPU_DX12_DCOMP_TOPMOST=1`, the patched `third_party/wgpu-hal`). iced picks the
//!   premultiplied alpha mode such a surface offers.
//! - A windowed page's widget writes transparent pixels over its rectangle (`gpu.rs`, the
//!   `clear` pipeline, no blending): the browser window under the visual shows there. Whatever
//!   iced draws later over it (menus, pop-overs, tooltips, toasts, the drag ghost, a dialog's
//!   backdrop, their shadows, rounded corners) blends over the live page in DWM.
//! - The browser window's region (`SetWindowRgn`) only routes the mouse: the holes are the
//!   opaque inside of the UI that takes clicks over the page ([`input_hole`]), no shadow; UI that
//!   takes no clicks (tooltips, the drag ghost) has none. Under a dialog the page stays live
//!   and its window is disabled (`EnableWindow`), so every click goes to the app window.
//! - Before iced or CEF start, [`set_composite`] checks that this PC can do it ([`probe`]: a
//!   D3D11 device, a premultiplied composition swapchain, a topmost DirectComposition target on
//!   a hidden window). When it cannot (no DirectComposition, a driver or remote session that
//!   refuses it, a backend other than DX12), the run falls back to plan ① (holes that show
//!   iced's pixels, dialogs freeze the page) and says why in the log.

use std::sync::OnceLock;

use iced::Rectangle;

/// This run's decision ([`set_composite`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositeStatus {
    /// The UI is composited over the browser windows (plan ②); `false`: plan ① (holes).
    pub on: bool,
    /// Why (for the log and the tests): what turned it off, or how the check went.
    pub why: String,
}

static STATUS: OnceLock<CompositeStatus> = OnceLock::new();

/// `MENINX_BROWSER_COMPOSITE`: `Some(false)` for `0`, `Some(true)` for any other value, `None`
/// when unset or blank (the default: on with windowed browsers).
fn env_choice(v: Option<&str>) -> Option<bool> {
    match v.map(str::trim) {
        None | Some("") => None,
        Some("0") => Some(false),
        Some(_) => Some(true),
    }
}

/// What to do about `WGPU_BACKEND` (`Ok(true)`: set it to `dx12`, unset before; `Err`: another
/// backend was asked for, composition needs DX12).
fn backend_choice(v: Option<&str>) -> Result<bool, String> {
    match v.map(str::trim) {
        None | Some("") => Ok(true),
        Some(b) if b.to_ascii_lowercase().split(',').any(|p| p.trim() == "dx12") => Ok(false),
        Some(b) => Err(format!("WGPU_BACKEND={b} (needs dx12)")),
    }
}

/// The decision without side effects (unit-tested): `windowed` browsers this run, the two
/// variables, and the start-up check (run only when everything else allows it).
fn decide(
    supported: bool,
    windowed: bool,
    env: Option<&str>,
    backend: Option<&str>,
    probe: impl FnOnce() -> Result<(), String>,
) -> CompositeStatus {
    let off = |why: String| CompositeStatus { on: false, why };
    if !supported {
        return off("not on Windows".into());
    }
    if !windowed {
        return off("off-screen browsers".into());
    }
    if env_choice(env) == Some(false) {
        return off("MENINX_BROWSER_COMPOSITE=0".into());
    }
    if let Err(why) = backend_choice(backend) {
        return off(why);
    }
    match probe() {
        Ok(()) => CompositeStatus { on: true, why: "start-up check passed".into() },
        Err(e) => off(format!("start-up check failed: {e}")),
    }
}

/// Fix this run's composition at start, after [`crate::set_windowed`] and before any other
/// thread runs (CEF, iced): with windowed browsers (`windowed`) it is on unless
/// `MENINX_BROWSER_COMPOSITE=0`, another wgpu backend than DX12 was asked for, or the start-up
/// check ([`probe`]) fails; then wgpu is told to draw into a topmost DirectComposition visual.
/// Logs the decision (`composited UI` line: `on`, `why`). Returns whether it is on.
pub fn set_composite(windowed: bool) -> bool {
    STATUS
        .get_or_init(|| {
            let env = std::env::var("MENINX_BROWSER_COMPOSITE").ok();
            let backend = std::env::var("WGPU_BACKEND").ok();
            let started = std::time::Instant::now();
            let status = decide(cfg!(windows), windowed, env.as_deref(), backend.as_deref(), probe);
            let remote = remote_session();
            if status.on {
                // SAFETY: called once from `main` before CEF, iced or any other thread starts (see
                // the doc above), so nothing reads the environment concurrently.
                unsafe {
                    if backend_choice(backend.as_deref()) == Ok(true) {
                        std::env::set_var("WGPU_BACKEND", "dx12");
                    }
                    std::env::set_var("WGPU_DX12_PRESENTATION_SYSTEM", "Visual");
                    std::env::set_var("WGPU_DX12_DCOMP_TOPMOST", "1");
                }
                tracing::info!(on = true, why = %status.why, remote, ms = started.elapsed().as_millis() as u64, "composited UI over windowed pages (plan ②)");
            } else if windowed {
                tracing::warn!(on = false, why = %status.why, remote, "composited UI off: windowed pages use holes (plan ①), dialogs freeze them");
            } else {
                tracing::info!(on = false, why = %status.why, "composited UI off");
            }
            status
        })
        .on
}

/// The UI is composited over the browser windows this run ([`set_composite`]).
pub fn composite() -> bool {
    STATUS.get().is_some_and(|s| s.on)
}

/// This run's decision and why ([`set_composite`]; `None` before it).
pub fn composite_status() -> Option<CompositeStatus> {
    STATUS.get().cloned()
}

/// The app runs in a remote desktop session (logged; composition is still tried there).
fn remote_session() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
        // SAFETY: GetSystemMetrics takes an index and returns an integer.
        unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
    }
    #[cfg(not(windows))]
    false
}

/// The start-up check: what wgpu will do for iced's window, on a hidden window of our own: a
/// D3D11 device, a composition swapchain with premultiplied alpha, a DirectComposition device
/// and a **topmost** target for the window, the swapchain as its visual's content, committed.
/// Everything is released again. `MENINX_BROWSER_COMPOSITE_TEST_FAIL=1` makes it fail (tests of
/// the fallback).
fn probe() -> Result<(), String> {
    if std::env::var("MENINX_BROWSER_COMPOSITE_TEST_FAIL").is_ok_and(|v| v.trim() == "1") {
        return Err("MENINX_BROWSER_COMPOSITE_TEST_FAIL=1".into());
    }
    #[cfg(windows)]
    return win::probe();
    #[cfg(not(windows))]
    Err("not on Windows".into())
}

#[cfg(windows)]
mod win {
    use windows::Win32::Foundation::{HMODULE, HWND};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    };
    use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
        DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    };
    use windows::core::Interface;

    /// A hidden top-level window for the check, destroyed when dropped.
    struct Hidden(windows_sys::Win32::Foundation::HWND);

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: the window was created by this thread and is destroyed once.
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
        }
    }

    pub(super) fn probe() -> Result<(), String> {
        fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String {
            move |err| format!("{what}: {err}")
        }
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: a plain hidden popup of the system "STATIC" class (no WS_VISIBLE), owned by
        // this thread, destroyed by `Hidden`'s drop; the class name is NUL-terminated.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                16,
                16,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err("no test window".into());
        }
        let window = Hidden(window);
        // SAFETY: plain COM calls on objects created here; every out pointer is a local of the
        // declared type; `window.0` is a live window of this thread for the whole block.
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .map_err(e("D3D11CreateDevice"))?;
            let device = device.ok_or("no D3D11 device")?;
            let dxgi: IDXGIDevice = device.cast().map_err(e("IDXGIDevice"))?;
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(e("CreateDXGIFactory2"))?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 16,
                Height: 16,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swapchain = factory
                .CreateSwapChainForComposition(&device, &desc, None)
                .map_err(e("CreateSwapChainForComposition (premultiplied)"))?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi).map_err(e("DCompositionCreateDevice"))?;
            let target = dcomp
                .CreateTargetForHwnd(HWND(window.0), true)
                .map_err(e("CreateTargetForHwnd (topmost)"))?;
            let visual = dcomp.CreateVisual().map_err(e("CreateVisual"))?;
            visual.SetContent(&swapchain).map_err(e("SetContent"))?;
            target.SetRoot(&visual).map_err(e("SetRoot"))?;
            dcomp.Commit().map_err(e("Commit"))?;
            drop((visual, target, dcomp, swapchain));
        }
        drop(window);
        Ok(())
    }
}

/// How far an input hole stays inside the UI's box (logical px): past the rounded corner of a
/// card (radius 8: the arc is 2.34 px in at 45°) and its anti-aliased edge, so every pixel of
/// the hole is under the card's opaque inside. Clicks on the outermost 3 px go to the page;
/// the cards' padding is wider, so no row loses its edge.
pub const INPUT_INSET: f32 = 3.0;

/// The input hole of a box of UI over a page ([`composite`] runs): its inside, [`INPUT_INSET`]
/// in from each side (less for small boxes).
pub fn input_hole(r: Rectangle) -> Rectangle {
    let d = INPUT_INSET.min(r.width / 4.0).min(r.height / 4.0).max(0.0);
    Rectangle { x: r.x + d, y: r.y + d, width: r.width - 2.0 * d, height: r.height - 2.0 * d }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_hole_is_inside() {
        let r = Rectangle { x: 10.0, y: 20.0, width: 100.0, height: 40.0 };
        assert_eq!(input_hole(r), Rectangle { x: 13.0, y: 23.0, width: 94.0, height: 34.0 });
        let small = Rectangle { x: 0.0, y: 0.0, width: 8.0, height: 4.0 };
        assert_eq!(input_hole(small), Rectangle { x: 1.0, y: 1.0, width: 6.0, height: 2.0 });
    }

    #[test]
    fn on_by_default_with_windowed_browsers() {
        let ok = || Ok(());
        assert!(decide(true, true, None, None, ok).on);
        assert!(decide(true, true, Some(""), Some("dx12"), ok).on);
        assert!(decide(true, true, Some("1"), Some("DX12,vulkan"), ok).on);
        // Off: the variable, off-screen browsers, another OS, another backend.
        assert_eq!(decide(true, true, Some("0"), None, ok).why, "MENINX_BROWSER_COMPOSITE=0");
        assert!(!decide(true, false, None, None, ok).on);
        assert!(!decide(false, true, Some("1"), None, ok).on);
        assert_eq!(decide(true, true, None, Some("vulkan"), ok).why, "WGPU_BACKEND=vulkan (needs dx12)");
        // Falls back when the check fails; the check is not run when something else said no.
        let failed = decide(true, true, None, None, || Err("CreateTargetForHwnd (topmost): E_FAIL".into()));
        assert!(!failed.on);
        assert!(failed.why.contains("start-up check failed"), "{failed:?}");
        assert!(!decide(true, true, Some("0"), None, || panic!("not checked")).on);
    }

    #[test]
    fn backend_choice_sets_dx12_only_when_unset() {
        assert_eq!(backend_choice(None), Ok(true));
        assert_eq!(backend_choice(Some(" ")), Ok(true));
        assert_eq!(backend_choice(Some("dx12")), Ok(false));
        assert!(backend_choice(Some("gl")).is_err());
    }

    /// The real check on this PC (Windows with a GPU): passes, or names what failed.
    #[cfg(windows)]
    #[test]
    fn probe_runs() {
        match win::probe() {
            Ok(()) => {}
            Err(e) => eprintln!("composition start-up check failed here: {e}"),
        }
    }
}
