# wgpu-hal 30.0.2, patched for Meninx

Copied from crates.io `wgpu-hal-30.0.2` (MIT OR Apache-2.0, licences in this folder) and used via
`[patch.crates-io]` in the workspace `Cargo.toml`.

Two changes:

- `src/dx12/instance.rs` (`Instance::init`): the presentation system follows
  `WGPU_DX12_PRESENTATION_SYSTEM` also when the caller's options did not read the environment
  (iced builds them with `InstanceDescriptor::new_with_display_handle`, which does not).
- `src/dx12/dcomp.rs` (`InnerState::init`): the DirectComposition target of a window
surface (`Dx12SwapchainKind::DxgiFromVisual`, `WGPU_DX12_PRESENTATION_SYSTEM=Visual`) is created
with `topmost = true` when `WGPU_DX12_DCOMP_TOPMOST=1` (upstream: always `false`, the visual tree
behind the window's child windows). Meninx composites iced's UI over its windowed browsers (child
windows) this way (`docs/windowed-browser.md`, "Plan ②: composited UI").

Drop this copy once upstream lets a window surface choose this (or once iced lets the app pass its
own `SurfaceTargetUnsafe::CompositionVisual`).
