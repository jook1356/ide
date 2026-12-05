//! The app's own URL schemes, registered with CEF in every process. Shared by `main.rs` and the
//! macOS CEF helper executable (`mac_helper.rs`), which must register the same list.

/// Widget pages (`widgets_ui.rs`).
pub const WIDGET: &str = "meninx-widget";
/// Canvas pages (`canvas_ui.rs`).
pub const CANVAS: &str = "meninx-canvas";
/// Every scheme, for `meninx_web::register_custom_schemes`.
pub const ALL: [&str; 2] = [WIDGET, CANVAS];
