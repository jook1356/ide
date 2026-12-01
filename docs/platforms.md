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
| Title bar (`frame.rs`) | frameless, drawn caption buttons, snap layout | native traffic lights over a transparent, full-size title bar; the app leaves 78 px for them and draws no caption buttons or grips | frameless, drawn caption buttons, grips |
| Detail window pin | owned window (`set_window_owner`) | always on top | always on top |
| Detail window place (`ui.json`) | restored rectangle in physical px + DPI + maximised (`meninx_web::window_placement` / `place_window`), clamped onto a monitor | logical px from `Moved` / resize | same as macOS |
| Web key codes (`native_key_code`) | scan code (`MapVirtualKeyW`) | `kVK_*` from the physical key | X11 keycode (evdev + 8) |
| Shortcuts in web views | Ctrl | Ctrl or Cmd | Ctrl |
| Windowing (iced features) | — | — | X11 + Wayland (`wayland-dlopen`) |
| Self-update script (`self_update.rs`) | `scripts/meninx-update.ps1` | `scripts/meninx-update.sh` (`/bin/sh`, own process group) | same as macOS |
| Packaging (`cargo package-app`, `crates/xtask/src/package.rs`) | folder next to `libcef.dll` | refused: needs an app bundle | folder; `libcef.so` found through the `$ORIGIN` rpath (`meninx-app/build.rs`) |
| Data dir (`ProjectDirs::from("dev", "meninx", "meninx")`) | `%APPDATA%\meninx\meninx\data` | `~/Library/Application Support/dev.meninx.meninx` | `$XDG_DATA_HOME/meninx` (`~/.local/share/meninx`) |

Checked on this machine: `cargo check --target aarch64-apple-darwin` and
`--target x86_64-unknown-linux-gnu` for `meninx-proto`, `meninx-core`, `meninx-agents`, `meninx-i18n`,
`meninx-term`, `meninx-views`, `meninx-client`, `xtask` (2026-12-01, with `--all-targets` for `meninx-core` and `xtask`). `meninx-server` (`ring`, a C build) and `meninx-web` / `meninx-app`
(the CEF wrapper, CMake + CEF binaries of the target) need that OS's toolchain: the CI workflow
`.github/workflows/unix-check.yml` builds them on macOS and Linux runners (see "CI" below).

## Linux: to do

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
- [ ] **Terminal font.** `meninx-term` defaults to `Consolas` (`config.rs`); pick a Linux default
  (`DejaVu Sans Mono` / `monospace`).
- [ ] **Session menu "작업 폴더 열기".** `session_menu::open_folder` runs `xdg-open <folder>`.
  Check: right-click a session, open its folder in the desktop's file manager.
- [ ] **Widget scheme (`meninx-widget://`, `meninx-web/src/scheme.rs`).** Not OS-specific code, but
  custom schemes must be registered in every CEF process: `register_custom_schemes` runs before
  `maybe_run_subprocess`, which assumes the helper processes run the app's own executable (as on
  Windows). Check: `MENINX_APP_SCRIPT_ONLY=widget` passes (`docs/widgets.md`).
- [ ] **Preview scheme (`meninx-preview://`, `previews_ui.rs`).** Same as the widget scheme: one more
  name in the same `register_custom_schemes` list. Check: `MENINX_APP_SCRIPT_ONLY=preview` passes
  (`docs/previews.md`).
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
- [ ] **Scrollback after a server restart** (`meninx-server/tests/restart_scrollback_e2e.rs`). The
  output log is OS-neutral; the test's Unix branch prints with an `sh` `while` loop (assumption:
  the shell provider's `sh` runs it as typed through the PTY). Check: `cargo test -p meninx-server
  --test restart_scrollback_e2e` on Linux / macOS.

## macOS: to do

The maintainer has no Mac, so nothing here has been built or run. This list is the hand-off for
whoever gets one: keep it current. Any change that adds or touches macOS-specific code (or a
`cfg(windows)` branch whose other side is a guess) adds or updates an item here, with the file,
what is assumed and how to check it. Tick an item only after checking it on a Mac.

### 1. Blockers (the app does not start)

- [ ] **CEF framework loading.** `cef::library_loader::LibraryLoader::new(&current_exe, helper)`
  and `.load()` before any CEF call, in the main process (`helper = false`, path
  `../Frameworks/...`) and in every helper (`helper = true`, path `../../..`). Keep the loader
  alive until after `cef::shutdown()` (its `Drop` unloads the framework). Where:
  `meninx-web/src/runtime.rs` (`maybe_run_subprocess`, `initialize`).
- [ ] **App bundle layout.** CEF needs `meninx.app/Contents/{MacOS/meninx, Frameworks/Chromium Embedded
  Framework.framework, Frameworks/meninx Helper.app, Meninx Helper (GPU).app, (Renderer), (Plugin),
  (Alerts)}` plus `Info.plist`s. cef-rs's `bundle-cef-app` (and `build_util::mac`) builds that
  layout; helpers are separate executables, so the helper path of `maybe_run_subprocess` needs its
  own small `main` (or the same binary copied and renamed per helper). `meninx-server` must sit next
  to `meninx` (`Contents/MacOS/`): the app starts it from its own folder
  (`meninx-client/src/transport.rs`).
- [ ] **`NSApplication` and `CefAppProtocol`.** CEF requires the shared `NSApplication` to answer
  `isHandlingSendEvent` / `setHandlingSendEvent:` (cef-rs `application_mac.rs` defines the
  protocol). winit creates its own `NSApplication` subclass in `EventLoop::new`, so the methods
  have to be added to winit's class at run time (objc2 `class_addMethod`) before CEF starts, or
  winit has to use a CEF-aware subclass. Check: no "NSApp does not conform" assert; menus and
  key events still reach iced.
- [ ] **Message loop.** `multi_threaded_message_loop` is not supported on macOS
  (`meninx-web/src/runtime.rs` sets it unconditionally). Use `external_message_pump = true` and call
  `cef::do_message_loop_work()` on the main thread, scheduled from
  `BrowserProcessHandler::on_schedule_message_pump_work`. Calling it from iced's `update()` hung
  on Windows (spike 001b, comment at the top of `runtime.rs`): find a main-thread hook outside
  `update()` (a `CFRunLoopTimer`, or a winit user event).
- [ ] **Running without web views.** Optional but useful first: when `meninx_web::initialize` fails,
  start the app without browser tabs instead of exiting (`meninx-app/src/main.rs`), so everything
  else can be tested on a Mac before CEF works.

### 2. Needs checking on a Mac (code exists, untested)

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

- [ ] **Widget scheme (`meninx-widget://`).** As on Linux; on macOS CEF's helper processes are
  separate app bundles (`bundle-cef-app`): they must call `meninx_web::register_custom_schemes` with
  the same list too, or widget pages do not get their own origin. Check: `MENINX_APP_SCRIPT_ONLY=widget`.
- [ ] **Preview scheme (`meninx-preview://`).** As the widget scheme: the helper bundles need
  `previews_ui::SCHEME` in their list too. Check: `MENINX_APP_SCRIPT_ONLY=preview`.
- [ ] **Login-shell `PATH`.** An app started from Finder / Dock gets
  `/usr/bin:/bin:/usr/sbin:/sbin`, so `claude`, `codex`, `gh`, Homebrew `git` and `node` are not
  found. The server should read the login shell's environment once (`$SHELL -lc env` or similar)
  and use it for agents, git and `gh` (`meninx-core/src/launch.rs` `LaunchEnv`;
  `meninx-server/src/pr.rs` `resolve_gh` already looks in `/opt/homebrew/bin`).
- [ ] **Unix socket path length.** `sun_path` is 104 bytes on macOS. The socket is
  `<data>/meninx-server.sock` (`meninx-server/src/user.rs` `socket_name`); the default data dir fits, a
  deep `MENINX_DATA_DIR` may not. If it does not fit, fall back to `$TMPDIR/meninx-<hash>.sock`.
- [ ] **Title bar** (`meninx-app/src/frame.rs`): transparent, full-size title bar with the native
  traffic lights. Check that the 78 px left gap (`TRAFFIC_LIGHTS_W`) clears them; that they sit
  vertically centred in the 36 px bar (`BAR_H`; the native bar is about 28 px, so their position
  may need moving); that dragging the bar moves the window (`window::drag`); and what a
  double-click does (macOS has a setting: zoom or minimise; the app always toggles maximise).
  Resize grips are off on macOS (the native frame resizes).
- [ ] **Full screen.** The green button enters native full screen: check the layout and that the
  traffic-light gap does not look odd there.
- [ ] **Detail window pin** (`meninx-app/src/detail_window.rs` `apply_pin`): `AlwaysOnTop` instead
  of an owned window, so it floats over every app, not just Meninx. A closer match is an `NSWindow`
  child window (`addChildWindow:ordered:`) through `raw_window_handle`.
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
- [ ] **Fonts.** The terminal defaults to `Consolas` (`meninx-term/src/config.rs`): use `Menlo` /
  `SF Mono` on macOS. The symbols chosen for Segoe UI Symbol (`meninx-app/src/view.rs`) need a check
  with Apple's fallback fonts; Korean falls back to Apple SD Gothic Neo.
- [ ] **Shells** (`meninx-server/src/service.rs` `shells`): `$SHELL` (zsh by default) and
  `/etc/shells`, run with `-lc`. Check the names shown and that a login shell starts.
- [ ] **Ports** (`meninx-server/src/ports.rs`): `listeners` uses libproc on macOS; check that a dev
  server started in a terminal shows up under 실행 중인 서버.
- [ ] **Reveal / open** (`meninx-app/src/item_menu.rs`): `open -R`, `open <url>`. VS Code's `code` is
  on `PATH` only after "Install 'code' command in PATH": fall back to
  `open -a "Visual Studio Code" <path>`.
- [ ] **Daemon detach** (`meninx-server/src/daemon.rs`): own process group. Check that the daemon
  survives quitting the app and that the 10 min idle exit works.
- [ ] **Retina.** Scale factor 2: pixel-exact web frames, 1 px borders, editor scrollbar.
- [ ] **Claude usage** (`meninx-agents/src/claude_usage.rs`, `docs/usage.md`): Claude Code keeps its
  login in the keychain on macOS, not in `<config home>/.credentials.json`, so the status bar shows
  "not readable on this system" (`UsageProblem::Unavailable`). Assumption: the keychain item is
  `Claude Code-credentials` (plus a suffix for a `CLAUDE_CONFIG_DIR`). Check with `security
  find-generic-password -s "Claude Code-credentials" -w` and read it from there if so. Codex's
  usage (session logs) is not OS-specific. Linux: the file exists like on Windows (unchecked).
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

- [ ] **Signing and notarisation.** Sign the app, the framework and every helper (hardened
  runtime; the renderer helper needs CEF's JIT entitlements), notarise, staple. Without it
  Gatekeeper blocks a downloaded build. `scripts/macos-sign.sh` is an unrun skeleton of these
  steps (inside-out `codesign`, `notarytool`, `stapler`) for a bundle laid out as in "App bundle
  layout"; it needs a Developer ID certificate and a notarytool keychain profile.
- [ ] **Architectures.** A universal binary or two builds (`aarch64-apple-darwin`,
  `x86_64-apple-darwin`); CEF ships per-architecture frameworks.
- [ ] **Data dir.** `directories::ProjectDirs::from("dev", "meninx", "meninx")` →
  `~/Library/Application Support/dev.meninx.meninx`. Checked in code (2026-12-01): the app's
  `main.rs` `data_dir` (`ui.json`, `servers/<id>/ui.json`, the CEF profile `web/cef/` with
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
  Check: the first run on a pull request; fix what it finds, then make clippy blocking.

## Log

Newest first; one line per change that touched another OS's code, so the Mac pass knows what to
look at.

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
