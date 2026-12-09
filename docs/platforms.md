# Platforms

Windows is the platform that is built, run and tested. macOS and Linux code paths exist; this
page lists what each piece does there and what is still open.

| Piece | Windows | macOS | Linux |
|---|---|---|---|
| Server ↔ app socket | named pipe | Unix socket | Unix socket |
| Daemon start (detached) | `CREATE_NO_WINDOW` | own process group | own process group |
| Daemon start from SSH into the desktop (`desktop.rs`) | explorer `ShellWindows` COM (from session 0) | LaunchAgent + `launchctl kickstart gui/<uid>` | `systemd-run --user` |
| Shells (`uterm.shells`) | pwsh, powershell, cmd, Git Bash, WSL | `$SHELL`, `/etc/shells` | same |
| Admin terminals (`uterm.open` `admin`) | gsudo, else Windows sudo in inline mode (`reg query ...\Sudo`) | not offered (`Elevation::Unsupported`) | same |
| Ports (`uterm.ports`) | `listeners` + `sysinfo` | same | same |
| Browse roots | drive letters + home | `/` + home | same |
| Reveal / open URL | `explorer.exe` | `open -R` / `open` | `xdg-open` |
| iced backend (`meninx_web::backend`) | DX12 | Metal | Vulkan |
| CEF frames (GPU) | D3D11 shared texture | IOSurface | dmabuf |
| CEF frames (fallback) | software `on_paint` | same | same |
| Windowed browser (trial: Settings 브라우저 방식 or `MENINX_BROWSER_WINDOWED=1`, `docs/windowed-browser.md`) | child HWND; the app's UI composited on top through DirectComposition (plan ②, patched `wgpu-hal`), input-only holes with `SetWindowRgn`; plan ① (holes + `PrintWindow` freeze) as fallback | not built (off-screen only) | not built (off-screen only) |
| Title bar (`frame.rs`) | frameless, drawn caption buttons, snap layout | native traffic lights over a transparent, full-size title bar; the app leaves 78 px for them and draws no caption buttons or grips | frameless, drawn caption buttons, grips |
| Detail window pin | owned window (`set_window_owner`) | child window (`set_window_owner`, `addChildWindow:ordered:`) | always on top |
| Detail window place (`app.json`) | restored rectangle in physical px + DPI + maximised (`meninx_web::window_placement` / `place_window`), clamped onto a monitor | logical px from `Moved` / resize | same as macOS |
| Cross-window tab drag (`meninx_web` `drag.rs`: pointer, window under it, ghost window) | `GetCursorPos` + `GetAsyncKeyState`, `EnumWindows` (skips cloaked / click-through), layered click-through topmost ghost | not built (`None` / no-op) | not built (`None` / no-op) |
| Web key codes (`native_key_code`) | scan code (`MapVirtualKeyW`) | `kVK_*` from the physical key | X11 keycode (evdev + 8) |
| Shortcuts in web views | Ctrl | Ctrl or Cmd | Ctrl |
| App icon (`frame::with_icon`, `build.rs`) | window icon from `assets/meninx.png` + `meninx.ico` embedded in the exe (`winresource`) | window icon ignored by winit; needs `.icns` in the bundle | window icon on X11 only (Wayland: `.desktop` file + icon theme) |
| Windowing (iced features) | — | — | X11 + Wayland (`wayland-dlopen`) |
| Self-update script (`self_update.rs`) | `scripts/meninx-update.ps1` | `scripts/meninx-update.sh` (`/bin/sh`, own process group) | same as macOS |
| Packaging (`cargo package-app`, `crates/xtask/src/package.rs`) | folder next to `libcef.dll` | refused: needs an app bundle | folder; `libcef.so` found through the `$ORIGIN` rpath (`meninx-app/build.rs`) |
| Data dir (`ProjectDirs::from("dev", "meninx", "meninx")`) | `%APPDATA%\meninx\meninx\data` | `~/Library/Application Support/dev.meninx.meninx` | `$XDG_DATA_HOME/meninx` (`~/.local/share/meninx`) |

Checked on this machine: `cargo check --target aarch64-apple-darwin` and
`--target x86_64-unknown-linux-gnu` for `meninx-proto`, `meninx-core`, `meninx-agents`, `meninx-i18n`,
`meninx-term`, `meninx-views`, `meninx-client`, `xtask` (2026-12-01, with `--all-targets` for `meninx-core` and `xtask`).
`meninx-server` (`ring`, a C build) needs that OS's toolchain. `meninx-web` and `meninx-app` type-check
for macOS from Windows with cef-rs's `dox` feature, which skips the CEF wrapper build (nothing is
linked, so link errors are not caught): `cargo clippy -p meninx-app -p meninx-web --all-targets
--target aarch64-apple-darwin --features cef/dox,meninx-app/mac-helper --target-dir <separate dir>`
(after `rustup target add aarch64-apple-darwin`). The CI workflow `.github/workflows/unix-check.yml`
builds the app and the server on macOS and Linux runners (see "CI" below).

## Browser embedding: direction for macOS / Linux

Notes from the 2026-12-03 review (after plan ② landed on Windows), for roadmap stages 9-11 of
`docs/windowed-browser.md`.

- **One engine everywhere: CEF (Chromium).** Off-screen (OSR) and windowed are two ways of
  showing the same CEF browser; the engine does not change. OS web views (Tauri / wry: WebView2,
  WKWebView, WebKitGTK) are not an option: browser control and the agent bridge are CDP
  (`docs/browser-control.md`), which WebKit lacks; DevTools would differ per OS; WebKitGTK is
  weak; and wry cannot embed a child web view on Wayland either.
- **Why windowed by default, not OSR.** With OSR the app has to redo what Chromium does with the
  OS, per OS: input forwarding, IME composition and candidate window, drag and drop (OS drag loop
  in both directions; not built, so drag did not work), select pop-ups, cursors, tooltips,
  touchpad gestures (momentum, pinch, overscroll). Some never match Chrome: frame pacing / latency
  (an extra hop through iced; scroll measurement: Chromium DrawFrame p95 ~18 ms with plan ② vs
  ~30 ms with plan ①), screen readers (practically none in OSR), and OS paths that expect a real
  window (some hardware video, fullscreen, pen). A full "Chrome-equivalent" OSR layer
  (cefclient's OSR code is the reference: drag, IME, accessibility per OS) would rebuild what the
  windowed mode gets for free, and would need upkeep on every CEF update. CEF's Chrome style
  (more Chrome features) is windowed only, too (to check on CEF 156).
- **macOS (stage 9): windowed, likely easier than Windows.** The page is an `NSView`; iced's
  Metal view goes on top as a transparent sibling and Core Animation composites it (plan ② without
  a wgpu patch). Input passes to the page by overriding `hitTest:`. Risk: running CEF's message
  loop with winit's.
- **Linux (stage 10): the hard one.** X11: child window works, but composited transparency over it
  depends on the compositor, ARGB visuals and the Shape extension. Wayland: CEF cannot embed into a
  foreign window; run CEF as X11 (XWayland, losing e.g. sharp fractional scaling) or keep OSR. If
  OSR stays there, show its frames as an OS layer (dmabuf + Wayland subsurface) instead of drawing
  them through iced, and build only input, IME, drag and that display path.
- **Stage 11: keep OSR as the fallback,** not removed: Linux Wayland and PCs where the windowed
  start-up check fails.
- **Other approaches considered:**
  - Overlays as separate transparent top-level windows (how Chrome's own menus work): a
    replacement for plan ② where OS composition is missing (Linux); every overlay becomes a window.
  - UI rules so overlays never cross a page: cheapest, limits the UI.
  - A real external Chrome (`--remote-debugging`) driven over CDP, placed beside Meninx: exactly
    Chrome (extensions, logins, passwords), easy on every OS, but not inside the panel; worth an
    optional mode.
  - The whole app UI as web (Electron / VS Code style): no overlap problem at all, but a rewrite of
    the iced app; a product decision, not a fix.


Shape today: `meninx-web/src/drag.rs` is one OS-neutral set of functions (`pointer_state`,
`top_window_at`, `client_origin`, `make_ghost_window`, `move_window_to`, `hide_window`) over a
`#[cfg(windows)] mod imp`; off Windows they return `None` / do nothing. The app
(`meninx-app` `detail_drag.rs`) has no OS branches: when `pointer_state()` gives a value it runs
the cross-window drag, otherwise the in-window fallback. A port adds an `imp` per OS and does not
touch the app's drag code, after two preparations:

- [ ] **An OS-neutral window handle.** The functions take and return `isize` HWNDs and the app
  fills `hwnd: Option<isize>` (`AppWindow`, `DetailWindow`, `Pc::ghost`) on Windows only. Replace
  it with an opaque handle filled per OS from winit's raw-window-handle (HWND; `NSWindow` pointer
  or `CGWindowID` on macOS; X11 `Window` id), so `top_window_at` can tell the app's own windows on
  every system.
- [ ] **A capability query** (e.g. `drag_capability() -> CrossWindow | InWindowOnly`) instead of
  guessing from `pointer_state()` being `None`, so the UI can drop what cannot work (the drop
  hints over other windows, the title-bar merge) where the OS does not allow it.
- [ ] Then one `imp` per OS: macOS and X11 can do all of it (see each OS's list below). Wayland
  cannot, by design (no global pointer, no other windows' places, no placing its own windows):
  it stays `InWindowOnly` for good, and the fallback (a drop outside the window makes a new
  window, the item menu's 옮기기 entries, the window's ⇤ button) is its final form.
- Checking: from Windows only type-checking (`--target aarch64-apple-darwin` /
  `x86_64-unknown-linux-gnu`, see above); running needs that OS.

## Linux: to do

- [ ] **원격(SSH) work folders** (`meninx-server/src/remote/`, `docs/ssh-workspace.md`): unchecked
  on Linux. Assumptions: `ssh` is on `PATH`; the askpass helper is the daemon's own
  `meninx-server` (`current_exe`), with `DISPLAY=:0` added when unset (OpenSSH before 8.4); the
  terminal runs `ssh -t` in a PTY like on Windows; the unit tests find `sftp-server` at
  `/usr/lib/openssh/sftp-server` (Debian / Ubuntu) or `/usr/libexec/...`. Check: `cargo test -p
  meninx-server --lib remote` on Linux (not skipped), then an SSH session against a host: browse,
  open / save a file, a terminal, `meninx_remote_exec`.
- [ ] **Command prefixes (via)** (`meninx-server/src/via/`, `docs/via.md`): the local runner starts
  the prefix's program directly (`Command::new`, no shell); its tests use the prefix `env` off
  Windows (WSL on Windows). Assumption: a POSIX `sh` on `PATH` for `env sh`. Check: `cargo test
  -p meninx-server --lib via` on Linux runs `local_runner_does_every_operation` through `env`
  (not skipped).
- [ ] **들어가기, local detection** (`meninx-server/src/via/detect.rs` `local`, `docs/via.md`
  "Explorer"): docker / podman are run directly (`ps`, `inspect`); WSL distributions
  (`wsl -l -q`, UTF-16LE output) and the Windows-path mapping (`C:\x` → `/mnt/c/x`, Docker
  Desktop's `/run/desktop/mnt/host/c/x` and `/host_mnt/c/x` mount sources) are Windows only.
  Assumption: on Linux / macOS a mount source is the host path as is. Check: 설정 → 서버 →
  들어가기 → 컨테이너 찾기 with a container running, then enter a folder of it;
  `cargo test -p meninx-server --test via_e2e` (the prefix `env` off Windows;
  `MENINX_VIA_TEST_PREFIX` picks another).

- [ ] **Cross-window tab drag** (`meninx-web/src/drag.rs`): Windows
  only; `pointer_state` / `top_window_at` / `client_origin` return `None` and the ghost calls do
  nothing, so a tab cannot be dragged out of / into another window. Assumption for a port: on X11
  `XQueryPointer` on the root window (position + `Button1Mask`), the window under it from
  `_NET_CLIENT_LIST_STACKING` (or `XTranslateCoordinates`), the ghost an override-redirect window
  with an empty input shape (`XShapeCombineRectangles` `ShapeInput`). Wayland cannot read the
  global pointer or other windows' places: only in-window pointer events (drag inside one window,
  or a real `wl_data_device` drag and drop). Until then (`meninx-app` `detail_drag.rs`): a tab
  released outside the window it was dragged in opens a new window there (in-window events), any
  other move goes through the item menu (새 창으로 옮기기 / 앱 창으로 옮기기 / N번 창으로 옮기기),
  and a window dragged by its title bar does not merge (its ⇤ button does). Check: drag a detail tab
  between two Meninx windows and onto the desktop under X11, and see Wayland fall back to
  in-window drags.

- [ ] **Background priority of the branch badge's checks** (`meninx-core/src/background.rs`,
  `docs/branch-badge.md`). Windows starts their git / gh processes with
  `BELOW_NORMAL_PRIORITY_CLASS`; other systems start them at normal priority (nothing lowers it
  yet). Assumption: harmless, only slower to yield to builds. Check / do: lower it with `nice`
  (e.g. a `pre_exec` `setpriority`, or `nice -n 10` around the command) and see a build with a
  dozen sessions stay as fast. The badges' worktree and `refs/` watchers (`notify`) count against
  `fs.inotify.max_user_watches` on Linux: check with many large worktrees on a remote server.
- [ ] **Remote server on a real Linux host** (`docs/remote-install.md`). The static musl builds of
  `meninx-server` (x86_64, aarch64) were run only in WSL Ubuntu 22.04 (x86_64): `--version`, install
  over SSH, a connection from the app. Assumption: the daemon (Unix socket, `$XDG_DATA_HOME`) and
  sessions work on other distributions; aarch64 never ran. Check: install from the server dialog on
  a Debian / Fedora and an arm64 host, create a session there.
- [ ] **Detail window place** (`meninx-app/src/detail_window.rs` `remember_detail_geometry`): logical
  position / size from `Moved` and resize events, not saved while maximised or at x / y below
  -10000 (assumed: a minimised window may report a parking spot like Windows' -32000). Not
  clamped onto a monitor when reopened. Check: move it to a second monitor of another scale,
  restart, and see where it opens; minimise, quit, restart.
- [ ] **Windowed browser** (`meninx-web/src/windowed.rs`, spike, `docs/windowed-browser.md`):
  Windows only; `ViewOptions::parent_window` is ignored here (`cfg!(windows)`), so the variable
  changes nothing. Assumption for a port: an X11 child window (`XReparentWindow`, holes with
  `XShapeCombineRectangles`), Wayland only through XWayland, else OSR (see "Browser embedding"). Check: nothing to check until it is
  built; `MENINX_BROWSER_WINDOWED=1` must still show the off-screen browser, and Settings -> 이 PC
  must not show 브라우저 방식 (`pc_settings.rs`, `cfg!(windows)`; `meninx_web::set_windowed`
  refuses windowed off Windows, an `app.json` from Windows with `browser_mode: windowed` included).
- [ ] **CEF.** Should work with `multi_threaded_message_loop` and `libcef.so` next to the
  executable (`CEF_PATH` of the Linux build); never run. The dmabuf import needs the Vulkan device
  feature `VULKAN_EXTERNAL_MEMORY_DMA_BUF`; without it a view falls back to software frames.
- [ ] **Packaging** (`cargo package-app [--tar] [--no-build] [--out <dir>]`, `crates/xtask/src/package.rs`).
  `cargo app`, then `meninx`, `meninx-server`, CEF's runtime files (`lib*.so*`, `*.pak`, `icudtl.dat`,
  `*.bin`, `vk_swiftshader_icd.json`, `locales/`, `CREDITS.html`; not `chrome-sandbox`: no sandbox)
  and `remote/` into `<target>/package/meninx-linux-<arch>/`, plus `.tar.gz` with `--tar` (`tar` on
  `PATH`). CEF's files come from `CEF_PATH` or the copy cef-dll-sys downloaded under
  `<target>/<profile>/build/` (it has an `archive.json`). Checked on Windows only (2026-12-01:
  folder + tar.gz of the release build; the packaged `meninx.exe` started without CEF on `PATH`).
  Assumption: the Linux CEF download has the same file names, and the binary finds `libcef.so`
  through its `$ORIGIN` rpath (next item). Check: `cargo package-app --tar`, unpack on another
  Linux machine (no `CEF_PATH`, no Rust), start `./meninx`.
- [ ] **`$ORIGIN` rpath** (`meninx-app/build.rs`: `-Wl,-rpath,$ORIGIN` for the `meninx` binary on
  Linux). Assumption: the linker gets `$ORIGIN` unexpanded (cargo passes link args without a
  shell) and `ld.so` then looks next to the binary. Check: `readelf -d target/release/meninx | grep
  -i path` shows `$ORIGIN`; `ldd ./meninx` in a packaged folder resolves `libcef.so` there.
- [ ] **Terminal font** (`meninx-term/src/config.rs` `DEFAULT_FONT_FAMILY`): `DejaVu Sans Mono`; the
  name `monospace` in Settings → fonts means fontconfig's generic monospaced family (`font_family`).
  Assumption: DejaVu is installed on common desktops; when missing, cosmic-text falls back (maybe to a
  proportional face). Check: open a terminal, see aligned box drawing and Hangul in two cells; on a
  system without DejaVu, set the terminal font to `monospace`.
- [ ] **Session menu "작업 폴더 열기".** `session_menu::open_folder` runs `xdg-open <folder>`.
  Check: right-click a session, open its folder in the desktop's file manager.
- [ ] **Widget scheme (`meninx-widget://`, `meninx-web/src/scheme.rs`).** Not OS-specific code, but
  custom schemes must be registered in every CEF process: `register_custom_schemes` runs before
  `maybe_run_subprocess`, which assumes the helper processes run the app's own executable (as on
  Windows). Check: `MENINX_APP_SCRIPT_ONLY=widget` passes (`docs/widgets.md`).
- [ ] **Canvas scheme (`meninx-canvas://`, `canvas_ui.rs`).** Same as the widget scheme: one more
  name in the same `register_custom_schemes` list. Check: `MENINX_APP_SCRIPT_ONLY=canvas` passes
  (`docs/canvas.md`).
- [ ] **Self-update (빌드 후 재시작)** (`self_update.rs`, `scripts/meninx-update.sh`,
  `docs/self-update.md`). The `.ps1`'s steps in POSIX sh, started with `/bin/sh` in its own process
  group; the footer shows the hammer when the app runs from `<target>/release` of a checkout.
  Run on Linux: `scripts/meninx-update-test.sh` (fake repository, build and app: update + restart,
  rollback, failed build, closed before restart, origin ahead, leftovers) passed in WSL Ubuntu
  26.04 with dash and with `bash --posix` (2026-12-01). Not run: the app side (footer, spawn,
  `confirm_started`) and a real `cargo app` build. Assumptions: `$SHELL -lc` gives the `PATH` /
  `CEF_PATH` / `WGPU_BACKEND` of a fresh login (Bourne-style shells only; fish is skipped, then
  `~/.cargo/bin` is added); `ps -o stat= -p` tells a zombie apart (busybox `ps` falls back to
  `kill -0`). Check: release build from a checkout, footer hammer, update, restart; break the
  build once (`failed`) and make the new app crash once (`rolledBack`).
- [ ] **Taskbar attention for agent notices** (`notice_view.rs` `attention`):
  `window::request_user_attention(.., Informational)` while the window is not focused. Assumption:
  winit maps it to the urgency hint on X11 and to `xdg_activation` on Wayland (some compositors
  ignore it). Check: unfocus the app, let an agent finish, and see whether the taskbar entry is
  marked.

- [ ] **Daemon start from SSH into the desktop** (`meninx-server/src/desktop.rs`, Linux branch):
  a relay without `DISPLAY` / `WAYLAND_DISPLAY` whose `systemctl --user show-environment` has one
  starts the daemon with `systemd-run --user --collect` (else detached as before). Assumptions: the
  desktop imported its display into the user manager (GNOME / KDE do; some window managers do not),
  and a transient user service keeps the daemon's PTYs and agents alive. Check: log in on the desktop,
  connect from another machine over SSH with no daemon running, open a terminal in Meninx and run
  `xdg-open https://example.com`: the browser opens on the desktop; `systemctl --user status` shows
  a `run-*.service`. Headless host: the daemon starts as before.

- [ ] **Detail window pin** (`detail_window.rs` `apply_pin`): still `AlwaysOnTop` (X11 / Wayland
  offer no owner for a live window through winit), so it floats over every app. Check: pin, switch
  to another app.

- [ ] **Restart an incompatible server.** `old_server::kill_tree` ends the daemon's process
  group with `kill -TERM -<pid>` (assumes `spawn_daemon` made it a group leader). Check: run an
  old daemon, start a newer-protocol app, press 서버 재시작 in the connection status.
- [ ] **Codex resume without the hook** (`meninx-agents/src/codex.rs` `started_rollout`): a
  rollout's age is its creation time, else its last write (file systems without a birth
  time). Assumption: Codex's rollouts and `session_meta.cwd` look the same as on Windows.
  Check: start a Codex session, send one prompt, restart the server, open the session: it
  shows `codex resume <uuid>` with the conversation.
- [ ] **ssh questions (askpass)** (`meninx-client/src/askpass.rs` `prepare`, `docs/ssh-askpass.md`):
  `SSH_ASKPASS` + `SSH_ASKPASS_REQUIRE=force`, and `DISPLAY=:0` when unset (assumption: OpenSSH before
  8.4 then uses askpass without a terminal; with 8.4+ `force` alone does). The app is started from a
  desktop, so ssh has no terminal. Check: an SSH server whose key has a passphrase asks in the app;
  with an X server, ssh does not start an X11 askpass of its own.
- [ ] **Secrets key** (`meninx-core/src/secret_crypt.rs`, `docs/profile-editing.md` "Encryption"):
  no OS credential store is used on Linux (no D-Bus Secret Service in the static remote builds,
  none on headless hosts); the key of `<data>/secrets/` is `<data>/secrets/.key`, created `0600`.
  Assumption: that file mode is what protects it. Check: save a secret on a Linux server; `.key`
  is `-rw-------`, the `.env` holds `v2:` values only, a restart still reads them.
- [ ] **Unix socket path length** (`user.rs` `unix_socket_path`, see the macOS item): limit 107
  bytes, fallback in `$XDG_RUNTIME_DIR` (per user, `0700`). Check: a `MENINX_DATA_DIR` of ~110
  characters; the daemon listens in `/run/user/<uid>`.
- [ ] **Login-shell environment** (`meninx-core/src/login_env.rs`, see the macOS item): also on
  Linux, where a desktop launcher's environment usually already has the profile's `PATH` (then
  few or no variables differ). Assumption: `bash -i` without a terminal only warns about job
  control. Check: `cargo test -p meninx-core login_env`; the daemon log's `login shell
  environment:` line after a start from the desktop menu.
- [ ] **Scrollback after a server restart** (`meninx-server/tests/restart_scrollback_e2e.rs`). The
  output log is OS-neutral; the test's Unix branch prints with an `sh` `while` loop (assumption:
  the shell provider's `sh` runs it as typed through the PTY). Check: `cargo test -p meninx-server
  --test restart_scrollback_e2e` on Linux / macOS.

- [ ] **App icon** (`meninx-app/src/frame.rs` `with_icon`): winit's window icon is used on X11 and
  ignored on Wayland. Assumption: a `.desktop` file with `Icon=meninx` and the PNG in the icon theme
  is needed there (packaging). Check: taskbar / dock icon under GNOME on X11 and Wayland.
- [ ] **Browser contexts** (`meninx-web/src/context.rs`, `docs/remote-browser.md`): a request
  context with its own cache below the root cache, `fixed_servers` + `<-loopback>`, scheme
  factories on it. Checked on Windows only. Assumption: the same on Linux. Check: `cargo run -p
  meninx-web --example proxy_spike` (from a folder with CEF's files) prints only PASS lines.

## macOS: to do

The maintainer has no Mac, so nothing here has been built or run. This list is the hand-off for
whoever gets one: keep it current. Any change that adds or touches macOS-specific code (or a
`cfg(windows)` branch whose other side is a guess) adds or updates an item here, with the file,
what is assumed and how to check it. Tick an item only after checking it on a Mac.

### 1. Blockers (the app does not start)

All five are implemented (2026-12-01) but were only type-checked for `aarch64-apple-darwin` from
Windows (see above): never linked, bundled or run. Tick each only after checking it on a Mac. Start
with `cargo app-debug` and run `<target>/debug/meninx.app/Contents/MacOS/meninx` from a terminal
(stderr shows the CEF messages), then `open <target>/debug/meninx.app`.

- [ ] **CEF framework loading** (`meninx-web/src/mac.rs` `load_framework`, called from
  `runtime.rs` `maybe_run_subprocess` and `run_mac_helper`). cef-rs's `LibraryLoader` loads
  `Chromium Embedded Framework.framework` before any CEF call: `../Frameworks/...` from the app
  (`helper = false`), `../../..` from a helper (`helper = true`). The loader stays in a static until
  `WebRuntime::shutdown` drops it after `cef::shutdown()`. A missing framework (e.g. the bare
  `<target>/debug/meninx` run outside the bundle) is detected before `LibraryLoader::new` (which
  would panic): stderr says so, no CEF function is called, and `initialize` fails (then the app runs
  without web views, below). Assumed: `load_library` needs nothing else (cef-rs's demo does the
  same). Check: the bundle starts without "not found" / "loading the CEF framework failed" on
  stderr, the log says `CEF initialised`, and quitting does not crash (unload after shutdown).
- [ ] **App bundle layout** (`crates/xtask/src/mac_bundle.rs`; `cargo app` / `cargo app-debug` on
  macOS). Builds `meninx-app` with `--features mac-helper`, which adds the `meninx-helper` binary
  (`meninx-app/src/mac_helper.rs`: loads the framework from the helper bundle, registers
  `url_schemes::ALL`, runs `execute_process`), and writes `<target>/<profile>/meninx.app`:
  `Contents/MacOS/{meninx, meninx-server, remote/}`, `Contents/Frameworks/Chromium Embedded
  Framework.framework` (copied with `ditto` from `CEF_PATH` itself or `<CEF_PATH>/<version>/cef_macos_<arch>`,
  else from cef-dll-sys's download under `<target>/<profile>/build/`), `Contents/Frameworks/meninx
  Helper.app`, `meninx Helper (GPU).app`, `(Renderer)`, `(Plugin)`, `(Alerts)` (each a copy of
  `meninx-helper` named like its bundle) and `Info.plist`s modelled on cef-rs's `build_util::mac`
  (helpers have `LSUIElement`; ids `dev.meninx.meninx[.helper.*]`). Assumed: CEF finds the helpers
  by the `<exe> Helper*` names; the linker's ad-hoc signature of each copied binary is enough to run
  locally (no `codesign` step; if macOS kills the app with `Killed: 9`, add `codesign --force
  --deep -s - meninx.app`); `remote/` in `Contents/MacOS` is found by `server_menu.rs` (it looks
  next to the executable). Check: `ls -R meninx.app/Contents`, `plutil -lint` on the plists, and
  `ps` shows `meninx Helper (Renderer)` / `(GPU)` processes while a page is open.
- [ ] **`NSApplication` and `CefAppProtocol`** (`meninx-web/src/mac.rs` `install_app_protocol`,
  called by `initialize`). This iced winit fork (0.30.13) no longer subclasses `NSApplication`: it
  uses the plain shared app and swizzles `sendEvent:` on its class. So before `cef::initialize` the
  app creates `NSApp` (`NSApplication::sharedApplication`; winit reuses it), adds
  `isHandlingSendEvent` / `setHandlingSendEvent:` to its class (`class_addMethod`, objc2), adds the
  `CrAppProtocol`, `CrAppControlProtocol` and `CefAppProtocol` protocols (the framework's own when
  the runtime knows them, else new empty ones with that name) and wraps `sendEvent:` to set the flag
  around it (like cefclient's `CefScopedSendingEvent`). winit swizzles afterwards and calls ours.
  Assumed: Chromium checks the protocols by name (`conformsToProtocol:`) and calls the two methods;
  objc2 gives the right `BOOL` encoding. Check: no "does not conform" / `CrAppProtocol` assert on
  start; the log line `NSApp conforms to CefAppProtocol`; menus, keys (Cmd+Q, Cmd+C in a terminal)
  and the mouse still reach iced; a `<select>` popup in a page opens and closes.
- [ ] **Message loop** (`meninx-web/src/mac.rs` pump, `runtime.rs`). On macOS `initialize` sets
  `multi_threaded_message_loop = false`, `external_message_pump = true`; the app's browser process
  handler forwards `on_schedule_message_pump_work(delay)` to `schedule_work`, which queues
  `cef::do_message_loop_work()` on the main dispatch queue (`dispatch2`, now or after `delay`; longer
  delays are left to a 33 ms heartbeat that runs as long as CEF does). `[NSApp run]` drains the
  main queue in every run loop mode (also during a window resize), never inside iced's `update()`;
  a thread-local guard skips re-entrant calls from a nested run loop. Shutdown pumps while it waits
  for the browsers to close (the run loop has stopped by then), stops the pump, then calls
  `cef::shutdown()`. Assumed: iced's `run()` returns on macOS when the app quits (so `shutdown`
  runs); CEF callbacks now run on the main thread between iced events, so no code may hold a `Mutex`
  across a CEF call whose callback takes the same lock (harmless on Windows' separate UI thread;
  `view.rs` looked fine, not proven). Check: pages load and animate; typing in a page; resizing
  the window while a video plays; idle CPU with a static page (the heartbeat wakes the main thread
  about 30 times a second); quitting with pages open exits within about 3 s without a hang or crash;
  `MENINX_APP_SCRIPT_ONLY=browser`.
- [ ] **Running without web views** (`meninx-app/src/main.rs`, `meninx-web` `WebRuntime::unavailable`).
  On macOS, when `meninx_web::initialize` fails, the app logs `web views are off: <reason>` and
  starts with a runtime without CEF: browser tabs, widgets, canvases and DevTools fail to open with
  that reason (`WebView::new` returns it as an error); the rest works. Windows still exits on that
  error. Check: run `<target>/debug/meninx` outside the bundle: the app starts, sessions and
  terminals work, opening a browser tab shows the error instead of crashing.

### 2. Needs checking on a Mac (code exists, untested)

- [ ] **Secrets key in the Keychain** (`meninx-core/src/secret_crypt.rs` `os_store`, `keyring`
  `apple-native`): service `meninx`, account `secrets-key:<hash of the folder>`. Assumption: the
  daemon (started detached, no window) may use the login Keychain without a prompt each time; a
  failure falls back to `<data>/secrets/.key` only while no value is sealed yet. Check: save a
  secret, restart the daemon, the value still reaches a session; Keychain Access lists the entry.
- [ ] **원격(SSH) work folders** (`meninx-server/src/remote/`, `docs/ssh-workspace.md`): as on
  Linux (see there); macOS's `sftp-server` is `/usr/libexec/sftp-server`, and the system `ssh`
  honours `SSH_ASKPASS_REQUIRE` (OpenSSH 8.4+). Check: the same as on Linux.
- [ ] **Command prefixes (via)** (`meninx-server/src/via/`, `docs/via.md`): as on Linux; macOS's
  own tools are BSD (`stat -c` is missing and BSD `date -r` takes seconds, so mtimes read as 0;
  `wc -c` pads with blanks, which the script strips; no `sha256sum`: revs come from `cksum`). Check: `cargo test -p meninx-server --lib via` on a Mac.

- [ ] **Cross-window tab drag** (`meninx-web/src/drag.rs`): not built on macOS; every query returns
  `None` and the ghost calls do nothing. Assumption for a port: `NSEvent.mouseLocation` (points,
  bottom-left origin: flip with the main screen's height and multiply by the backing scale) and
  `NSEvent.pressedMouseButtons & 1`; the window under the pointer from
  `CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly)` (front to back, `kCGWindowBounds`,
  layer 0; needs no screen-recording permission for bounds); the ghost an `NSWindow` with
  `ignoresMouseEvents = YES`, a floating level and `orderFront` without `makeKey`. Until then the
  same fallback as on Linux (a drop outside the window makes a new window, the item menu moves
  tabs, ⇤ merges a window). Check: drag a detail tab between two windows and onto the desktop, and
  over another app's window.

- [ ] **Background priority of the branch badge's checks**: as on Linux (see there); the
  processes start at normal priority on macOS.
- [ ] **Windowed browser** (`meninx-web/src/windowed.rs`, spike, `docs/windowed-browser.md`):
  Windows only; `ViewOptions::parent_window` is ignored on macOS (`cfg!(windows)`), so
  `MENINX_BROWSER_WINDOWED=1` changes nothing. Assumption for a port: an `NSView` child
  (`parent_view`) with iced's view composited on top as a transparent sibling, input passed through
  with `hitTest:` (see "Browser embedding"). Check: with the variable set the
  off-screen browser still shows, and Settings -> 이 PC has no 브라우저 방식 section (`cfg!(windows)`).
- [ ] **Detail window place** (`meninx-app/src/detail_window.rs` `remember_detail_geometry`): logical
  position / size from `Moved` and resize events, not saved while maximised or at x / y below
  -10000 (assumed: a minimised window may report a parking spot like Windows' -32000). Not
  clamped onto a monitor when reopened. Check: move it to a second monitor of another scale,
  restart, and see where it opens; minimise, quit, restart.
- [ ] **Browser control (`meninx-web/src/devtools.rs`, `docs/browser-control.md`).** Assumption:
  CEF's DevTools messages, `post_task(UI)` and `Input.dispatch*Event` behave as on Windows, and
  `Page.captureScreenshot` of a hidden OSR view works after `was_hidden(false)`. Check:
  `MENINX_APP_SCRIPT_ONLY=browser` (all `browser call` lines pass; also on Linux).
- [ ] **Browser developer tools (`meninx-web/src/inspector.rs`, `docs/browser-devtools.md`).**
  Assumption: the CEF build ships the DevTools front end (`devtools://devtools/bundled/devtools_app.html`)
  and lets an off-screen view load it, a loopback WebSocket works, and a second iced window can show
  a web view, as on Windows. Check: `MENINX_APP_SCRIPT_ONLY=browser` (all `devtools` lines pass).

- [ ] **Dock attention for agent notices** (`meninx-app/src/notice_view.rs` `attention`):
  `window::request_user_attention(.., Informational)`. Assumption: winit makes it one Dock icon
  bounce (`NSInformationalRequest`). Check: switch to another app, let an agent finish, and watch
  the Dock icon.

- [ ] **Widget scheme (`meninx-widget://`).** As on Linux; on macOS CEF's helper processes are a
  separate executable (`meninx-helper`): `mac_helper.rs` registers the same `url_schemes::ALL` list
  as `main.rs` (one file, `meninx-app/src/url_schemes.rs`, included by both). Check:
  `MENINX_APP_SCRIPT_ONLY=widget`.
- [ ] **Canvas scheme (`meninx-canvas://`).** As the widget scheme (also in `url_schemes::ALL`).
  Check: `MENINX_APP_SCRIPT_ONLY=canvas`.
- [ ] **Browser contexts** (`meninx-web/src/context.rs`): as on Linux; the profile folder rule
  (directly below the root cache) and the string comparison of paths are assumed the same. Check:
  the `proxy_spike` example run inside the app bundle layout.
- [ ] **`$BROWSER` of terminals on a Mac server** (`meninx-server/src/bridge.rs` `browser_env`,
  `open_helper_script`; `docs/remote-browser.md` §4). Checked on Linux (WSL). Assumption: macOS
  CLIs that use `BROWSER` (gh, Python) take it; those that call `open` directly do not, and the
  helper's desktop fallback is `xdg-open` (absent on macOS: it exits 1, the CLI prints the URL).
  Check: `"$BROWSER" https://example.com` in a terminal of a Mac server opens a Meninx tab.
- [ ] **Login-shell `PATH`** (`meninx-core/src/login_env.rs`). An app started from Finder / Dock
  gets `/usr/bin:/bin:/usr/sbin:/sbin`, so `claude`, `codex`, `gh`, Homebrew `git` and `node` would
  not be found. The daemon (and `--stdio --no-daemon`) runs `$SHELL -i -l -c 'printf MARK; command
  env -0 || command env; printf MARK'` once on a background thread (own process group, no stdin,
  killed after 10 s) and keeps the variables that differ from its own (not `PWD`, `SHLVL`, `TERM*`,
  `PS*`, `MENINX_*`). `LaunchEnv::from_process` takes `PATH` / `SHELL` from it (program lookup for
  agents and `resolve_gh`); `login_env::command` (git in `repo.rs`, `git_actions.rs`, `pr.rs`,
  `pr/github.rs`, `gh`, version probes in `detect.rs`, widget host programs) and the PTY runner
  (`runner.rs`) set them on the child. `MENINX_LOGIN_ENV=0` turns it off. Assumptions: macOS's
  `env` knows `-0` (else the line parser handles `NAME=value` lines); `zsh -i` without a terminal
  does not wait for input; the first program start may wait for the shell (up to 10 s). Check:
  quit Meninx and its daemon, start it from the Dock, look for `login shell environment: N
  variables differ` with Homebrew's `PATH` in `<data>/logs/meninx-server.log`, and start a Claude
  session and a PR from the footer; with a shell rc that prints a banner the parse still works.
  Unit test `reads_real_login_shell` runs the real shell (`cargo test -p meninx-core login_env`).
- [ ] **Unix socket path length** (`meninx-server/src/user.rs` `unix_socket_path`). `sun_path` is 104
  bytes on macOS (108 on Linux). The socket is `<data>/meninx-server.sock`; when that is longer than
  103 bytes (107 on Linux) it moves to `meninx-<user>-<fnv hash of the data dir>.sock` in the first of
  `$XDG_RUNTIME_DIR`, `$TMPDIR` (per user on macOS), `/tmp` where it fits (daemon log: `socket path
  ... is longer than ...`). The app's `--stdio` relay computes the same name (same function).
  Assumption: the default data dir (`~/Library/Application Support/dev.meninx.meninx`) fits; `/tmp`
  is shared, so another user could squat the name there (only reached when neither variable is
  set). Check: `MENINX_DATA_DIR=<a path of ~100 characters>` starts the app and its daemon, which
  listens in `$TMPDIR`; a second long data dir gets its own daemon.
- [ ] **Title bar** (`meninx-app/src/frame.rs`): transparent, full-size title bar with the native
  traffic lights. Check that the 78 px left gap (`TRAFFIC_LIGHTS_W`) clears them; that they sit
  vertically centred in the 36 px bar (`BAR_H`; the native bar is about 28 px, so their position
  may need moving); that dragging the bar moves the window (`window::drag`); and what a
  double-click does (macOS has a setting: zoom or minimise; the app always toggles maximise).
  Resize grips are off on macOS (the native frame resizes).
- [ ] **Full screen.** The green button enters native full screen: check the layout and that the
  traffic-light gap does not look odd there.
- [ ] **Detail window pin** (`meninx-app/src/detail_window.rs` `apply_pin`, `frame.rs`
  `owner_handle_of`, `meninx-web/src/owner.rs` `mac`): pinned = the detail window becomes a child
  window of the app window (`[appWindow addChildWindow:detailWindow ordered:NSWindowAbove]` on the
  `NSView`s' windows from raw-window-handle, via `objc2::msg_send!`); unpinned =
  `removeChildWindow:`. Log: `detail window pin: child window of ...` in the app log.
  Assumptions: winit's `ns_view` is the window's `contentView` (`window_owner` compares the parent's
  `contentView` with the app's view: the `MENINX_APP_SCRIPT_ONLY=pop` owner check); a child window
  moves with its parent (unlike Windows), is minimised with it, and stays hidden when the detail
  area is hidden (AppKit may re-show ordered-out child windows when the parent comes forward:
  watch for that); full screen of the app window may need the child removed first. Check:
  `MENINX_APP_SCRIPT_ONLY=pop` (owner lines pass), pin, switch to another app (the detail window
  must not float over it), minimise the app window, move it, hide / show the area, enter full
  screen.
- [ ] **GPU frames** (`meninx-web/src/gpu.rs`, `lib.rs` `backend`): IOSurface import on Metal. Check
  that pages render, resizing is clean, and `MENINX_WEB_FORCE_CPU=1` (software frames) works as the
  fallback.
- [ ] **Web view keys** (`meninx-web/src/input.rs`): `native_key_code` uses the `kVK_*` table
  (`mac_key_code`; only its values are unit-tested). Check `KeyboardEvent.code` in a page, Cmd+C /
  V / A / Z in inputs (Cmd is treated like Ctrl: no CHAR event), and whether CEF wants
  `EF_COMMAND` shortcuts with `is_system_key = 0`.
- [ ] **Korean IME.** Composition in the iced text inputs, the code editor, the terminal and the
  web views (CEF's composition path is Windows-tested only).
- [ ] **Terminal keys** (`meninx-term/src/keys.rs`): Option as Meta (`ESC` prefix) versus Option for
  typing characters; Cmd+C / Cmd+V copy and paste; Cmd+K.
- [ ] **App shortcuts.** iced's `Modifiers::command()` is Cmd on macOS (`app.rs`, `editor.rs`,
  `code.rs`); `meninx-views/src/tree.rs` checks `control()` directly: check that this is meant.
- [ ] **Fonts.** The terminal defaults to `Menlo` on macOS (`meninx-term/src/config.rs`
  `DEFAULT_FONT_FAMILY`; assumption: SF Mono is not available to other apps on every macOS version,
  users can pick it in Settings). Check: a terminal shows Menlo, aligned box drawing, Hangul in two
  cells (fallback Apple SD Gothic Neo). The symbols chosen for Segoe UI Symbol (`meninx-app/src/view.rs`) need a check
  with Apple's fallback fonts; Korean falls back to Apple SD Gothic Neo.
- [ ] **Shells** (`meninx-server/src/service.rs` `shells`): `$SHELL` (zsh by default) and
  `/etc/shells`, run with `-lc`. Check the names shown and that a login shell starts.
- [ ] **Ports** (`meninx-server/src/ports.rs`): `listeners` uses libproc on macOS; check that a dev
  server started in a terminal shows up under 실행 중인 서버.
- [ ] **Reveal / open** (`meninx-app/src/item_menu.rs`): `open -R`, `open <url>`. VS Code: `code
  <path>`, and when `code` is not found (not installed in `PATH`, or the Dock's `PATH` lacks
  `/usr/local/bin`) `open -a "Visual Studio Code" <path>` (`open_vscode_app`; its exit status is
  awaited on a helper thread and only logged: `vscode: open -a ... failed`, no message in the app).
  Assumption: the app bundle is named `Visual Studio Code` (Insiders is not tried). Check: with and
  without the `code` command, right-click a file → VS Code opens it.
- [ ] **Daemon detach** (`meninx-server/src/daemon.rs`): own process group. Check that the daemon
  survives quitting the app and that the 10 min idle exit works.
- [ ] **Retina.** Scale factor 2: pixel-exact web frames, 1 px borders, editor scrollbar.
- [ ] **Claude usage** (`meninx-agents/src/claude_usage.rs` `keychain_service` /
  `keychain_credentials`, `docs/usage.md`): Claude Code keeps its login in the keychain on macOS,
  not in `<config home>/.credentials.json`. Without the file the server runs `/usr/bin/security
  find-generic-password -s <item> -w` (5 s timeout) and reads the same `claudeAiOauth` JSON (also
  accepted hex-encoded). Assumptions: the item is `Claude Code-credentials` for the default
  `~/.claude` and `Claude Code-credentials-<first 8 hex digits of sha256 of the CLAUDE_CONFIG_DIR
  string>` for an account dir (Meninx passes the account dir as `CLAUDE_CONFIG_DIR`); the CLI writes
  the item with `security`, so reading it with `security` shows no keychain prompt. On failure the
  status bar still shows "not readable on this system" (`UsageProblem::Unavailable`); the server log
  says why (`claude usage: keychain item ...`). Check: `security dump-keychain | grep "Claude Code"`
  lists the item names; a Meninx account logged in shows its 5-hour / weekly bars without a
  prompt. Codex's usage (session logs) is not OS-specific. Linux: the file exists like on Windows
  (unchecked).
- [ ] **Attachments in the input box** (`meninx-app/src/composer.rs`): file drops (winit
  `FileDropped`), files copied in Finder (`clipboard::read_files`) and clipboard images
  (`read_image`, arboard) as chips; Cmd+V is the paste key there. Check that Finder copies
  arrive as paths, that a screenshot (Cmd+Ctrl+Shift+4) pastes as an image, and that Claude
  Code turns the pasted image path into `[Image #n]`.
- [ ] **App end-to-end script** (`MENINX_APP_SCRIPT=1`, see `AGENTS.md`): run it on a Mac. The footer
  pass needs a shell-script twin of `crates/meninx-app/tests/fake-gh/gh.cmd`.
- [ ] **Explore cut / copy / paste with the OS clipboard.** `explore_actions.rs` writes the
  entries as `clipboard::Content::Files` and pastes `read_files()` results (files copied in
  Finder). Assumption: iced's winit clipboard supports file lists on macOS like on Windows.
  Check: copy a file in Explore, paste in Finder; copy in Finder, paste in Explore (Cmd+C / Cmd+V).
- [ ] **Explore delete to the Trash.** `fsops::trash` uses the `trash` crate (Finder's Trash on
  macOS). Check: delete a file in Explore, find it in the Trash with "Put Back".
- [ ] **Explore "Finder에서 보기" label and reveal.** `tree.rs::reveal_os_label` and
  `item_menu::reveal_in_file_manager` (`open -R`). Check the label and that Finder selects the entry.
- [ ] **Session menu "작업 폴더 열기".** `session_menu::open_folder` runs `open <folder>`.
  Assumption: `open` on a directory opens it in Finder. Check: right-click a session, open its folder.
- [ ] **Self-update (빌드 후 재시작)** (`self_update.rs`, `scripts/meninx-update.sh`): enabled on
  macOS with the same script as Linux (see there). Assumptions: macOS' `/bin/sh` (bash in POSIX
  mode) runs it like `bash --posix` did in WSL; BSD `sed` / `date` / `ps` / `mktemp` / `sleep 0.5`
  behave as used (no `sed -i`, no `\t` in `sed`, `date +%s`). The footer only shows when the app
  runs as `<target>/release/meninx`; once the app runs from a bundle (`meninx.app/Contents/MacOS/`,
  "App bundle layout") `app_dir()` no longer matches and the button hides: the bundle step then
  needs a `-BuildCommand` that builds the bundle and an `-AppDir` / `-AppExe` that swap the whole
  `meninx.app`. Check: `sh scripts/meninx-update-test.sh` on a Mac (CI runs it), then a real
  update.

- [ ] **Daemon start from SSH into the desktop** (`meninx-server/src/desktop.rs`, macOS branch):
  with `SSH_CONNECTION` set and a `gui/<uid>` launchd domain, the relay writes
  `~/Library/LaunchAgents/dev.meninx.server.<hash>.plist` (the command line incl. `--env`; no
  `RunAtLoad`), `launchctl bootstrap`s it and `kickstart`s it (else detached as before). Assumptions:
  an SSH login of the same user may bootstrap / kickstart in its own `gui/<uid>` domain (Homebrew
  reports "125: Domain does not support specified action" for `bootstrap` over SSH on some versions:
  then the fallback runs; a plist already loaded at login can still be kickstarted). Plists of old
  command lines stay in `~/Library/LaunchAgents`. Check: log in on the Mac, ssh in with no daemon
  running, open a terminal in Meninx, run `open https://example.com` and `pbcopy`; `launchctl print
  gui/$(id -u)/dev.meninx.server.<hash>` shows the job.

### 3. Shipping

- [ ] **App icon.** winit ignores the window icon on macOS; the Dock icon comes from the bundle's
  `Info.plist` `CFBundleIconFile` (an `.icns` built from `assets/meninx.png`, e.g. `iconutil`). Check:
  the Dock and Finder show the icon once the bundle exists.
- [ ] **Signing and notarisation.** Sign the app, the framework and every helper (hardened
  runtime; the renderer helper needs CEF's JIT entitlements), notarise, staple. Without it
  Gatekeeper blocks a downloaded build. `scripts/macos-sign.sh` is an unrun skeleton of these
  steps (inside-out `codesign`, `notarytool`, `stapler`) for a bundle laid out as in "App bundle
  layout"; it needs a Developer ID certificate and a notarytool keychain profile.
- [ ] **Architectures.** A universal binary or two builds (`aarch64-apple-darwin`,
  `x86_64-apple-darwin`); CEF ships per-architecture frameworks.
- [ ] **Data dir.** `directories::ProjectDirs::from("dev", "meninx", "meninx")` →
  `~/Library/Application Support/dev.meninx.meninx`. Checked in code (2026-12-01): the app's
  `main.rs` `data_dir` (`app.json`, `servers/<id>/ui.json`, the CEF profile `web/cef/` with
  `cef.log`, `self-update/`, `connections/`) and the server's `meninx_core::Paths::from_env`
  (`meninx-server.pid`, `meninx-server.sock`, `logs/`, sessions, accounts) use the same names; the
  app reaches the daemon only through `meninx-server --stdio` (which resolves the same dir) and
  reads `<data>/meninx-server.pid` for 서버 재시작. No straggler found. Outside it on purpose:
  `~/.meninx` (installed server pointer and copies, `install.rs`, the same on every OS) and the
  agents' own config dirs. Test: `meninx-core` `paths::tests::platform_root_per_os` (runs in CI on
  macOS). Assumption: CEF writes nothing else outside `root_cache_path` (no crash reporter is
  configured, so no `~/Library/Application Support/CEF`). Check on a Mac: start the app, then
  `ls ~/Library/Application\ Support/dev.meninx.meninx` and that `~/Library/Application Support/CEF`
  and `~/Library/Caches` have no new Meninx / CEF folder.
- [ ] **CI** (`.github/workflows/unix-check.yml`): `ubuntu-latest` and `macos-latest` runners run
  `cargo check -p meninx-server -p meninx-app --all-targets`, `cargo clippy --workspace --all-targets
  -- -D warnings` (not blocking until green once: `continue-on-error`), `cargo test -p meninx-core
  paths` and `-p xtask`, and `scripts/meninx-update-test.sh`. CEF comes from cef-dll-sys' own
  download into `CEF_PATH` (cached). Never run yet (written 2026-12-01; nothing pushed to GitHub
  from here). Assumptions: the macOS runner has CMake for the CEF wrapper; the Linux runner needs
  no system libraries beyond the installed `pkg-config`, `libwayland-dev`, `libxkbcommon-dev`.
  Manual only (`workflow_dispatch`: Actions tab -> unix-check -> Run workflow, or `gh workflow run
  unix-check.yml --ref <branch>`); not on pushes or pull requests until macOS / Linux are worked on.
  Check: run it once; fix what it finds, then make clippy blocking.

## Log
- 2026-12-09: 들어가기 (`docs/via.md` "Explorer"): local detection (docker / podman directly, WSL
  distributions and Windows drive paths on Windows only); the app part has no OS-specific code.
  Checked on Windows (WSL Ubuntu, Docker Desktop); Linux / macOS unchecked (to-do item in both
  lists' via entry).
- 2026-12-09: command prefixes (`docs/via.md`): a local runner (`Command::new` of the prefix's first
  word, `CREATE_NO_WINDOW` on Windows) and the SSH one; checked on Windows through WSL (GNU and
  busybox) and against a Linux host over SSH. macOS / Linux local runner assumed (to do in both
  lists).
- 2026-12-09: secrets sealed at rest (`secret_crypt.rs`): the key in the Windows Credential
  Manager / macOS Keychain (`keyring`), else `<data>/secrets/.key` (`0600` on Unix; always on
  Linux). Checked on Windows only.
- 2026-12-09: 원격(SSH) work folders (`docs/ssh-workspace.md`): the daemon runs the system `ssh`
  (`-s sftp`, `-t` terminals, commands) and answers its askpass itself; checked on Windows against
  the local `sftp-server.exe` only. macOS / Linux assumed (to do in both lists).
- 2026-12-03: porting plan for the cross-window tab drag recorded ("Cross-window tab drag:
  porting plan"): an OS-neutral window handle and a capability query first, then one `imp` per
  OS; Wayland stays in-window for good.
- 2026-12-03: detail tabs in several windows (`detail_hosts.rs`, `detail_drag.rs`): off Windows a
  tab dropped outside its window opens a new one, the item menu moves tabs between windows, no
  title-bar merge (to do with the drag helpers above).
- 2026-12-03: cross-window tab drag helpers (`meninx-web` `drag.rs`: OS pointer reads, the window
  under the pointer, a click-through ghost window) are Windows-only; `None` / no-op on macOS and
  Linux (to do in both lists). Never drives input.
- 2026-12-03: direction for browsers off Windows recorded ("Browser embedding"): CEF everywhere,
  windowed by default, OSR kept as the fallback (Linux Wayland). Nothing built yet.
- 2026-12-03: the branch badge's git / gh processes start at a lower priority on Windows only
  (`meninx_core::background`); normal priority on macOS / Linux (to do). Its watchers of every
  listed worktree and of each repository's `refs/` (`branch_badges/schedule.rs`) are unchecked on
  macOS / Linux.
- 2026-12-03: 브라우저 방식 setting (`pc_settings.rs` `browser_mode_section`, `app.json`
  `browser_mode`): shown on Windows only; `meninx_web::set_windowed` keeps every other OS off-screen
  whatever the setting or `MENINX_BROWSER_WINDOWED` says. Assumed, unbuilt on macOS / Linux;
  check: the to-do items "Windowed browser" above.
- 2026-12-02: composite test captures of windowed browsers (`meninx-web/src/testing_win.rs`,
  `testing::composite_windowed_pages`, `cover_window_for_test`): Windows only; elsewhere they
  return nothing (no windowed browsers there yet). macOS / Linux windowed browsers (stages 9 / 10)
  need their own capture of the child view (assumption: `NSView` cacheDisplay / X11 `XGetImage`
  of the child window; check: the windowed app script on that system).
- 2026-12-01: Unix daemons give terminals and agents `BROWSER=<data>/bin/meninx-open`
  (`bridge.rs` `browser_env`; Windows: nothing); checked on Linux (WSL), unbuilt on macOS.
- 2026-12-01: `meninx_web::BrowserContext` (a request context per remote server with a SOCKS5
  proxy preference; `docs/remote-browser.md`): spike passed on Windows; unbuilt on macOS / Linux.
- 2026-12-01: app icon: window icon from `assets/meninx.png` on every window (`frame::with_icon`),
  exe icon `assets/meninx.ico` via `winresource` on Windows only; unchecked on macOS / Linux.

Newest first; one line per change that touched another OS's code, so the Mac pass knows what to
look at.

- 2026-12-02: windowed browser holes collected for every iced overlay and window layer
  (`meninx_web::web_layer`, `overlay_bounds`, `layer_holes`; app dialogs through
  `browser::dialog`): plain iced code that runs on every OS but only matters with windowed views
  (Windows); unrun on macOS / Linux.
- 2026-12-02: windowed browser spike (`meninx-web/src/windowed.rs`, `windowed_win.rs`,
  `MENINX_BROWSER_WINDOWED=1`): Windows only, checked there; macOS / Linux keep the off-screen
  browser (the option is ignored), unbuilt.
- 2026-12-01: daemon start from SSH into the desktop (`desktop.rs`): Windows via explorer `ShellWindows`
  (checked: session 0 relay -> daemon in session 1); Linux `systemd-run --user`, macOS LaunchAgent +
  `launchctl kickstart`: unbuilt and unrun there.
- 2026-12-01: self-update on Linux / macOS (`self_update.rs` `available` / `spawn_script` with
  `/bin/sh`; `scripts/meninx-update.sh`, scenario test `scripts/meninx-update-test.sh` passed in WSL
  Ubuntu); app side unrun off Windows. Logs `self-update started` with the script and app folder.
- 2026-12-01: `cargo package-app` (`crates/xtask/src/package.rs`): app + server + CEF runtime in one
  folder, `--tar`; Linux binary gets an `$ORIGIN` rpath (`meninx-app/build.rs`). Checked on Windows
  only; refused on macOS (bundle).
- 2026-12-01: CI workflow `unix-check.yml` (macOS + Linux check / clippy / a few tests); never run.
- 2026-12-01: data dir checked in code (one `ProjectDirs` for app, CEF profile, daemon); test
  `platform_root_per_os`. `scripts/macos-sign.sh` skeleton (unrun).
- 2026-12-01: macOS CEF bootstrap (the five blockers): framework loading, `NSApp` protocol methods,
  external message pump on the main dispatch queue (`meninx-web/src/mac.rs`), `meninx-helper` and the
  `meninx.app` bundle in `cargo app` (`xtask/src/mac_bundle.rs`), no web views when CEF fails (macOS
  only); also fixed two macOS compile errors in `meninx-web` (`CursorHandle`, scheme option type).
  Type-checked for `aarch64-apple-darwin` only; never linked or run.
- 2026-12-01: detail window pin on macOS as an `NSWindow` child window (`owner.rs` `mac`, `objc2`);
  cross-checked with `cargo check --target aarch64-apple-darwin` (`--features cef/dox`), unrun.
- 2026-12-01: VS Code on macOS falls back to `open -a "Visual Studio Code"` when `code` is missing
  (`item_menu.rs` `open_vscode_app`); cross-checked with `cargo check --target aarch64-apple-darwin`, unrun.
- 2026-12-01: terminal default font per OS (`meninx-term` `DEFAULT_FONT_FAMILY`: Consolas / Menlo /
  DejaVu Sans Mono; `monospace` = the generic family); unrun on macOS / Linux.
- 2026-12-01: Claude usage on macOS read from the keychain (`claude_usage.rs`, `security
  find-generic-password`, item name per `CLAUDE_CONFIG_DIR` assumed); unrun on macOS.
- 2026-12-01: Unix socket moves to `$XDG_RUNTIME_DIR` / `$TMPDIR` / `/tmp` when `<data>/meninx-server.sock`
  exceeds `sun_path` (`user.rs` `unix_socket_path`); unit-tested on Windows only, unrun on macOS / Linux.
- 2026-12-01: login-shell environment off Windows (`login_env.rs`: `$SHELL -i -l -c env` once, 10 s
  timeout; used for program lookup, git, `gh`, agents and terminals); unrun on macOS / Linux, Windows
  unchanged (off).
- 2026-11-30: account usage (`docs/usage.md`): Claude's login read from `.credentials.json`; on macOS
  reported as unavailable (keychain, unread). Unbuilt on macOS / Linux.
- 2026-11-30: ssh asks through the app (`askpass.rs`: `SSH_ASKPASS`, `DISPLAY=:0` when unset off Windows);
  checked on Windows only.
- 2026-11-30: admin terminals (`service.rs` `elevator`): Windows only; elsewhere `uterm.shells` reports
  `Elevation::Unsupported` and the popover shows no shield (no `sudo` wrapping off Windows by design).
- 2026-11-29: connections (`connections.rs`): the built-in WSL connection only on Windows; Tailscale SSH
  and Docker built in everywhere, run as `tailscale` / `docker` from `PATH`; unchecked on macOS / Linux.
- 2026-11-28: static Linux builds of `meninx-server` (musl, `cargo zigbuild`, profile `remote`) shipped
  in `<app>/remote/linux-<arch>/` and installed over SSH (`remote_install.rs`); x86_64 checked in WSL.
- 2026-11-25: detail window place off Windows: not saved while maximised or at a parking
  spot (`detail_window.rs` `remember_detail_geometry`); unbuilt on macOS / Linux.
- 2026-11-25: `restart_scrollback_e2e` Unix branch (`sh` loop printing the old lines); unrun on
  macOS / Linux.
- 2026-11-24: Codex resumes after a server restart (`codex.rs` rollout lookup by creation /
  write time and cwd); checked on Windows only.
- 2026-11-24: a child's first prompt on the agent's command line (`meninx_agents::assemble`,
  `first_prompt_args`): left out on Windows when the CLI is a batch file run through `cmd.exe`;
  elsewhere always passed as one argv entry (assumed safe: no shell in between). Unchecked on
  macOS / Linux.
- 2026-11-26: browser developer tools (`inspector.rs`: Chrome's bundled front end in an off-screen view, CDP over a 127.0.0.1 WebSocket; DevTools windows are iced windows): no OS-specific code, checked on Windows only.
- 2026-11-24: previews: CEF custom scheme `meninx-preview://` next to `meninx-widget://` (same list in
  `main`); checked on Windows only.
- 2026-11-24: browser control by agents (`meninx-web` `devtools.rs`: CDP through `send_dev_tools_message`, `post_task` to CEF's UI thread; `browser_agent.rs`): no OS-specific code, checked on Windows only.
- 2026-11-23: `old_server.rs` ends an incompatible daemon by pid; `kill -TERM -<pid>` off Windows (unbuilt).
- 2026-11-23: widgets: CEF custom scheme `meninx-widget://` (`scheme.rs`), registered in every
  process; checked on Windows only.
- 2026-11-23: notification centre flashes the taskbar / Dock while unfocused
  (`notice_view.rs` `attention`, iced `request_user_attention`); unchecked on macOS / Linux.
- 2026-11-23: footer self-update (`self_update.rs`) is Windows-only; off on Linux / macOS.
- 2026-11-23: session right-click menu opens the working folder with `open` (macOS) /
  `xdg-open` (Linux) (`session_menu.rs`); unbuilt on macOS / Linux.
- 2026-11-23: Explore cut / copy / paste via the OS file clipboard, delete to the Trash
  (`trash` crate), reveal label per OS (`explore_actions.rs`, `fsops.rs`, `tree.rs`); unbuilt on
  macOS / Linux.
- 2026-11-23: input-box attachments: Cmd+V pastes files / images as chips (`composer.rs`);
  unbuilt on macOS.
- 2026-11-22: `frame.rs` macOS title bar (traffic lights, no grips); `detail_window.rs` pin =
  always on top off Windows; `meninx-web` `backend()` per OS, `native_key_code` per OS, Cmd as Ctrl
  in web views; iced `x11` / `wayland` features. All unbuilt on macOS / Linux.
