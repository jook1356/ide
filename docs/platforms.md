# Platforms

Windows is the platform that is built, run and tested. macOS and Linux code paths exist; this
page lists what each piece does there and what is still open.

| Piece | Windows | macOS | Linux |
|---|---|---|---|
| Server ↔ app socket | named pipe | Unix socket | Unix socket |
| Daemon start (detached) | `CREATE_NO_WINDOW` | own process group | own process group |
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

Checked on this machine: `cargo check --target aarch64-apple-darwin` and
`--target x86_64-unknown-linux-gnu` for `meninx-proto`, `meninx-core`, `meninx-agents`, `meninx-i18n`,
`meninx-term`, `meninx-views`, `meninx-client`. `meninx-server` (`ring`, a C build) needs that OS's toolchain.
`meninx-web`, `meninx-app` and `xtask` type-check for macOS from Windows with cef-rs's `dox` feature,
which skips the CEF wrapper build (nothing is linked, so link errors are not caught):
`cargo clippy -p meninx-app -p meninx-web --all-targets --target aarch64-apple-darwin --features
cef/dox,meninx-app/mac-helper --target-dir <separate dir>` (after `rustup target add aarch64-apple-darwin`).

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
- [ ] **Packaging.** The binaries with `libcef.so` and its resources in one folder.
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
- [ ] **Self-update (빌드 후 재시작).** Windows only (`self_update::available` is false elsewhere;
  `scripts/meninx-update.ps1`). Assumption: a shell script doing the same steps works on Linux / macOS
  (a running binary can be replaced there directly). Check: port the script, show the footer button.
- [ ] **Taskbar attention for agent notices** (`notice_view.rs` `attention`):
  `window::request_user_attention(.., Informational)` while the window is not focused. Assumption:
  winit maps it to the urgency hint on X11 and to `xdg_activation` on Wayland (some compositors
  ignore it). Check: unfocus the app, let an agent finish, and see whether the taskbar entry is
  marked.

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
  starts with a runtime without CEF: browser tabs, widgets, previews and DevTools fail to open with
  that reason (`WebView::new` returns it as an error); the rest works. Windows still exits on that
  error. Check: run `<target>/debug/meninx` outside the bundle: the app starts, sessions and
  terminals work, opening a browser tab shows the error instead of crashing.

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

- [ ] **Widget scheme (`meninx-widget://`).** As on Linux; on macOS CEF's helper processes are a
  separate executable (`meninx-helper`): `mac_helper.rs` registers the same `url_schemes::ALL` list
  as `main.rs` (one file, `meninx-app/src/url_schemes.rs`, included by both). Check:
  `MENINX_APP_SCRIPT_ONLY=widget`.
- [ ] **Preview scheme (`meninx-preview://`).** As the widget scheme (also in `url_schemes::ALL`).
  Check: `MENINX_APP_SCRIPT_ONLY=preview`.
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

### 3. Shipping

- [ ] **Signing and notarisation.** Sign the app, the framework and every helper (hardened
  runtime; the renderer helper needs CEF's JIT entitlements), notarise, staple. Without it
  Gatekeeper blocks a downloaded build.
- [ ] **Architectures.** A universal binary or two builds (`aarch64-apple-darwin`,
  `x86_64-apple-darwin`); CEF ships per-architecture frameworks.
- [ ] **Data dir.** `directories::ProjectDirs::from("dev", "meninx", "meninx")` →
  `~/Library/Application Support/dev.meninx.meninx`: check that `ui.json`, the CEF profile and the
  daemon files land there.
- [ ] **CI.** A macOS runner doing `cargo check -p meninx-server -p meninx-app` would catch compile
  errors in `cfg(target_os = "macos")` code that the Windows machine cannot build.

## Log

Newest first; one line per change that touched another OS's code, so the Mac pass knows what to
look at.

- 2026-12-01: macOS CEF bootstrap (the five blockers): framework loading, `NSApp` protocol methods,
  external message pump on the main dispatch queue (`meninx-web/src/mac.rs`), `meninx-helper` and the
  `meninx.app` bundle in `cargo app` (`xtask/src/mac_bundle.rs`), no web views when CEF fails (macOS
  only); also fixed two macOS compile errors in `meninx-web` (`CursorHandle`, scheme option type).
  Type-checked for `aarch64-apple-darwin` only; never linked or run.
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
