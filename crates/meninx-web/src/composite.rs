//! Plan ② prototype (`MENINX_BROWSER_COMPOSITE=1`, windowed browsers only, Windows): iced's
//! whole window is drawn into a DirectComposition visual that sits **on top of** the window's
//! child windows (the browser windows), with per-pixel alpha (`docs/windowed-browser.md`,
//! "Plan ②: composited UI").
//!
//! - wgpu's DX12 surface is made from a DirectComposition visual
//!   (`WGPU_DX12_PRESENTATION_SYSTEM=Visual`), and its target is topmost over the child windows
//!   (`WGPU_DX12_DCOMP_TOPMOST=1`, the patched `third_party/wgpu-hal`). iced picks the
//!   premultiplied alpha mode such a surface offers.
//! - A windowed page's widget writes transparent pixels over its rectangle (`gpu.rs`, the
//!   `clear` pipeline, no blending): the browser window under the visual shows there. Whatever
//!   iced draws later over it (menus, pop-overs, tooltips, their shadows, rounded corners) blends
//!   over the live page in DWM.
//! - The browser window's region (`SetWindowRgn`) only routes the mouse now: the holes are the
//!   opaque inside of the UI over the page ([`input_hole`]), no shadow, so the page keeps the
//!   clicks around a card and the app gets the ones on it. What shows is decided by alpha only.

use std::sync::OnceLock;

use iced::Rectangle;

static COMPOSITE: OnceLock<bool> = OnceLock::new();

/// `MENINX_BROWSER_COMPOSITE` asks for the composited UI (a value other than `0`).
fn requested() -> bool {
    std::env::var("MENINX_BROWSER_COMPOSITE").is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0")
}

/// Fix this run's composition at start, after [`crate::set_windowed`] and before any other
/// thread runs (CEF, iced): with windowed browsers (`windowed`) and `MENINX_BROWSER_COMPOSITE`
/// set, wgpu is told to draw into a topmost DirectComposition visual. Returns whether it is on.
pub fn set_composite(windowed: bool) -> bool {
    *COMPOSITE.get_or_init(|| {
        let on = cfg!(windows) && windowed && requested();
        if on {
            // SAFETY: called once from `main` before CEF, iced or any other thread starts (see
            // the doc above), so nothing reads the environment concurrently.
            unsafe {
                std::env::set_var("WGPU_DX12_PRESENTATION_SYSTEM", "Visual");
                std::env::set_var("WGPU_DX12_DCOMP_TOPMOST", "1");
            }
        }
        on
    })
}

/// The UI is composited over the browser windows this run ([`set_composite`]).
pub fn composite() -> bool {
    COMPOSITE.get().copied().unwrap_or(false)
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
}
