# wgpu-hal 30.0.2, patched for Meninx

Copied unchanged from crates.io `wgpu-hal-30.0.2` (MIT OR Apache-2.0, licences in this folder;
`Cargo.toml` is the crates.io-normalised one, `Cargo.toml.orig` the original) and used through
`[patch.crates-io]` in the workspace `Cargo.toml`. Every change is marked `MENINX PATCH` in the
source; nothing else differs from the published crate (compare with
`~/.cargo/registry/src/*/wgpu-hal-30.0.2`).

Why: Meninx's windowed browsers are CEF child windows of the app window. With plan ② of
`docs/windowed-browser.md` ("Plan ②: composited UI", the default for windowed browsers on
Windows) iced's whole window is drawn into a DirectComposition visual that DWM composes **above**
the window's child windows, with premultiplied alpha, so menus, tooltips, toasts, the drag ghost
and dialogs blend over the live pages. wgpu can already present through a DirectComposition
visual made from the window (`Dx12SwapchainKind::DxgiFromVisual`), but always puts it **below**
the child windows, and iced builds its wgpu instance in a way that ignores the variable that
selects it. Both variables are set by `meninx_web::set_composite` (`crates/meninx-web/src/
composite.rs`) before iced starts, only after a start-up check passed; without them nothing in
this copy behaves differently from upstream.

## The changes

1. `src/dx12/instance.rs` (`Instance::init`): the presentation system follows
   `WGPU_DX12_PRESENTATION_SYSTEM` also when the caller built its options without reading the
   environment.
   - Upstream: `presentation_system: desc.backend_options.dx12.presentation_system`.
   - Patched: `... .presentation_system.with_env()`.
   - Why: iced creates its instance with `wgpu::InstanceDescriptor::new_with_display_handle`
     (`iced_wgpu::window::compositor`), whose backend options are the defaults, not
     `from_env_or_default()`; so `WGPU_DX12_PRESENTATION_SYSTEM=Visual` never reached wgpu-hal
     and the surface stayed a plain HWND swapchain (alpha modes `[Opaque]` only). Found by the
     prototype's first run (`docs/windowed-browser.md`, "Results").
   - Effect when the variable is unset: none (`with_env` keeps the given value).

2. `src/dx12/dcomp.rs` (`InnerState::init`): the DirectComposition target of a window surface
   (`SurfaceTarget::VisualFromWndHandle`) is created with `topmost = true` when
   `WGPU_DX12_DCOMP_TOPMOST=1`.
   - Upstream: `CreateTargetForHwnd(hwnd, false)`: the visual tree is composed behind the
     window's child windows.
   - Why: Meninx needs it in front of them (the browser windows), else every browser window
     covers iced's UI as before (plan ①'s airspace problem).
   - Effect when the variable is unset or not `1`: none (`false`, as upstream).

## Keeping it

- Updating wgpu: copy the new `wgpu-hal-<version>` from the registry over this folder, re-apply
  the two `MENINX PATCH` hunks, update this file and the version in the workspace `Cargo.toml`
  comment. `cargo tree -i wgpu-hal` must show this path.
- Checked by `MENINX_APP_SCRIPT_ONLY=composite` (Windows.Graphics.Capture of the composed window)
  and the `overlays` / `windowed` scripts (`docs/windowed-browser.md`, Testing).
- Drop this copy once upstream lets a window surface choose a topmost target and iced reads
  wgpu's environment (or lets the app pass its own `SurfaceTargetUnsafe::CompositionVisual`).
  The proposed upstream changes (not sent) are in `docs/windowed-browser.md`, "Upstream".
