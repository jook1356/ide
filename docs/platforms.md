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
| Detail window pin | owned window (`set_window_owner`) | child window (`set_window_owner`, `addChildWindow:ordered:`) | always on top |
| Detail window place (`ui.json`) | restored rectangle in physical px + DPI + maximised (`meninx_web::window_placement` / `place_window`), clamped onto a monitor | logical px from `Moved` / resize | same as macOS |
| Web key codes (`native_key_code`) | scan code (`MapVirtualKeyW`) | `kVK_*` from the physical key | X11 keycode (evdev + 8) |
| Shortcuts in web views | Ctrl | Ctrl or Cmd | Ctrl |
| Windowing (iced features) | — | — | X11 + Wayland (`wayland-dlopen`) |

Checked on this machine: `cargo check --target aarch64-apple-darwin` and
`--target x86_64-unknown-linux-gnu` for `meninx-proto`, `meninx-core`, `meninx-agents`, `meninx-i18n`,
`meninx-term`, `meninx-views`, `meninx-client`. `meninx-server` (`ring`, a C build) and `meninx-web` / `meninx-app`
(the CEF wrapper, CMake + CEF binaries of the target) need that OS's toolchain.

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
