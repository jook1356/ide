//! CEF runtime and an iced widget that shows one off-screen-rendered browser.
//!
//! ```ignore
//! fn main() -> anyhow::Result<()> {
//!     if let Some(code) = meninx_web::maybe_run_subprocess() {
//!         std::process::exit(code); // CEF helper process
//!     }
//!     let runtime = meninx_web::initialize(meninx_web::RuntimeSettings::new(data_dir))?;
//!     // ... create views with WebView::new(&runtime, url, size, scale) inside the iced app,
//!     //     show them with WebViewWidget::new(&view), listen with meninx_web::events() ...
//!     iced::application(..).backend(meninx_web::backend()).run()?;
//!     runtime.shutdown();
//!     Ok(())
//! }
//! ```
//!
//! Frames: CEF accelerated OSR (a D3D11 shared texture on Windows, an IOSurface on macOS, a
//! dmabuf on Linux) is imported with cef-rs's
//! `SharedTextureHandle::import_texture` into iced's own wgpu device (captured from the shader
//! pipeline). iced must run on the matching API for that ([`backend`]: DX12 / Metal / Vulkan); if
//! the import
//! fails three times in a row the view re-creates its browser with software frames (`on_paint`
//! + `queue.write_texture`) and emits [`WebEvent::RenderModeChanged`].
//!
//! Presentation is pixel-exact: the widget snaps its bounds to the physical pixel grid, sizes
//! CEF so the frame has exactly that many pixels at iced's scale factor, and copies texels 1:1
//! (no filtering). During a resize the last frame keeps its size (no stretching) until CEF
//! delivers the new one. [`WebViewWidget::dimmed`] freezes the view as a dimmed snapshot (for
//! modal dialogs).

mod activation;
mod caption;
pub mod composite;
pub mod cdp;
mod context;
mod devtools;
mod drag;
mod events;
mod gpu;
#[cfg(windows)]
mod ime_win;
mod input;
mod inspector;
#[cfg(target_os = "macos")]
mod mac;
mod owner;
mod placement;
mod runtime;
mod scheme;
pub mod testing;
#[cfg(windows)]
mod testing_win;
#[cfg(windows)]
mod testing_wgc;
mod view;
mod widget;
mod windowed;
#[cfg(windows)]
mod windowed_win;

pub use activation::{activation_changes, focus_in_child, watch_activation, window_active};
pub use caption::enable_snap_layout;
pub use composite::{CompositeStatus, composite, composite_status, set_composite};
pub use context::{BrowserContext, Proxy};
pub use devtools::{Awake, ConsoleEntry, DevTools};
pub use drag::{
    PointerState, client_origin, hide_window, make_ghost_window, move_window_to, pointer_state,
    top_window_at,
};
pub use events::{ConsoleLevel, Favicon, RenderMode, ViewId, WebEvent, WebViewEvent, events};
pub use owner::{set_window_owner, window_owner};
pub use placement::{Placement, place_window, window_placement};
pub use scheme::{
    Responder, SchemeHandler, SchemeRequest, SchemeResponse, origin_of, register_custom_schemes,
    set_scheme_handler,
};
pub use runtime::{RuntimeSettings, WebRuntime, initialize, live_browsers, maybe_run_subprocess};
#[cfg(target_os = "macos")]
pub use runtime::run_mac_helper;
pub use view::{FrameDump, RenderStats, ViewOptions, WebView};
pub use widget::{DEFAULT_DIM, WebViewWidget, web_view};
pub use windowed::{
    AppShortcut, AppliedView, ProbeCheck, PxRect, WindowedHost, WindowedState, applied_holes,
    CompositedCheck, check_composited, check_probe, covering_web, grip_over_web, hiding_web, layer_holes, no_input, over_web, overlay_bounds,
    release_windowed_pages, set_app_shortcuts, set_overlay_shadow, set_probe_color, set_windowed,
    web_layer, web_layer_no_input, windowed_env, windowed_requested, windowed_state,
};

/// CEF log severity, for [`RuntimeSettings::log_severity`].
pub use cef::LogSeverity;

/// The iced backend CEF's shared textures can be imported into on this OS: D3D11 textures on
/// a D3D12 device (Windows), IOSurfaces on Metal (macOS), dmabufs on Vulkan (Linux). When the
/// import fails anyway, a view falls back to software frames by itself.
pub fn backend() -> iced::Backend {
    use iced::backend::Api;
    iced::Backend::Hardware(if cfg!(windows) {
        Api::DirectX12
    } else if cfg!(target_os = "macos") {
        Api::Metal
    } else {
        Api::Vulkan
    })
}
