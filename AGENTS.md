# AGENTS.md

Rules for humans and coding agents working in this repo. Read docs/architecture.md first.

## Build environment (Windows)
- Rust stable (edition 2024), MSVC build tools (vcvars64), Ninja and **CMake 4.x**. The VS-bundled
  CMake 3.31 crashes (0xc0000409) on non-ASCII paths when building the CEF wrapper.
- CEF binaries: set `CEF_PATH` to an exported CEF 156 directory
  (`cargo run -p export-cef-dir -- --force <dir>` from tauri-apps/cef-rs) and put it on `PATH`
  so `libcef.dll` loads at run time.
- Keep `CARGO_TARGET_DIR` short (e.g. `D:/t/meninx`); deep target paths overflow the Windows path limit
  in the CEF wrapper build (`cl.exe C1083`).
- Force DX12 for CEF texture sharing: `WGPU_BACKEND=dx12`.
- Build: **always build the app and the server together** (`meninx.exe` starts `meninx-server.exe` from
  its own folder): `cargo app` (debug: `cargo app-debug`; `crates/xtask`): `meninx-app` + `meninx-server`, then the
  static Linux servers the app installs on SSH hosts in `<target>/<profile>/remote/` (needs zig + `cargo install
  cargo-zigbuild`; without them a warning, the app build still counts; `cargo app --no-remote` skips them;
  `docs/remote-install.md`). `MENINX_SERVER_BIN` points the app at another server binary. That server binary is also
  the app's `SSH_ASKPASS` helper: with `MENINX_ASKPASS` set (only on the `ssh` processes the app starts) it asks the
  app instead of serving (`docs/ssh-askpass.md`).
- Check: `cargo clippy --workspace --all-targets`, `cargo test --workspace` with
  `MENINX_TEST_TMP=<scratch dir outside any git repository>` (e.g. `D:/t/test-tmp`; server e2e tests
  spawn real `meninx-server` daemons there). Not inside this repo: tests that need a plain, non-git
  folder (`register_unregister`, `files_e2e`, `repos_e2e`) fail when the folder is in a git work tree.
- Run: `WGPU_BACKEND=dx12 <target>/release/meninx.exe`. `MENINX_DATA_DIR` overrides the data dir of the app
  *and* the server (each data dir gets its own daemon, pipe `\\.\pipe\meninx-server-<user>-<hash>`).
  The app attaches to a running daemon or starts one (detached, no console window); closing the
  window keeps sessions running unless the user chooses otherwise (close dialog / Settings). The
  daemon exits after 10 min without clients and running sessions (`MENINX_SERVER_IDLE_EXIT_SECS`, 0 =
  never). The settings page (rail -> 설정 / Settings) lists Local and SSH servers, the title bar picks the shown one (`docs/multi-server.md`); `MENINX_REMOTE=ssh:<host>` (or `<connection>:<target>`, e.g. `wsl:Ubuntu`) replaces the list.
- Test daemons: kill only your own, by PID (`<data>/meninx-server.pid`), or end a script run with the
  app's stop-server action; never `taskkill /IM meninx-server.exe` (it hits other data dirs' daemons).
- App end-to-end test (in-app, no OS input): `MENINX_APP_SCRIPT=1 MENINX_DATA_DIR=<scratch>
  MENINX_APP_TEST_REPO=<scratch repo> MENINX_APP_TEST_REPO2=<second scratch repo> MENINX_APP_EVIDENCE=<dir>` (+ `MENINX_APP_SCRIPT_CLAUDE=1` to also open a
  Claude first-run screen, `MENINX_APP_SCRIPT_PAUSE=1` to hold key screens for an external capture, or a comma-separated list of
  pause-name prefixes such as `ko_rail` to hold only those);
  results in `<evidence>/script.log` (`MENINX_APP_SCRIPT_PAUSE_MS` lengthens the pauses;
  `MENINX_APP_SCRIPT_ONLY=p2` runs only startup + the phase 2 file/changes/search checks + server
  stop; `MENINX_APP_SCRIPT_ONLY=pop` runs only startup + the detail window (pop-out) checks + server
  stop; `MENINX_APP_SCRIPT_ONLY=osc52` runs only startup + the terminal OSC 52 copy checks in a 공用 terminal + server stop (also against a remote: `MENINX_REMOTE=ssh:<host>`, `MENINX_SSH_CONFIG`, and `MENINX_REMOTE_COMMAND="sh -c 'MENINX_DATA_DIR=$HOME/<dir>/data exec $HOME/<dir>/meninx-server --stdio'"` for a test daemon of its own, `docs/multi-server.md`); `MENINX_APP_SCRIPT_ONLY=rbrowser` runs only startup + the remote browser checks (`docs/remote-browser.md`: this PC and the server serve different pages on one port, the server's tab must show the server's; the server needs `python3`) + server stop, against `MENINX_REMOTE=<connection>:<target>` (`wsl:Ubuntu`, `ssh:<host>`) with `MENINX_REMOTE_COMMAND` for a test daemon of its own; `MENINX_APP_SCRIPT_ONLY=servers` runs only startup + the server list checks + server stop; with `MENINX_APP_TEST_REMOTE=<connection>:<target>` (`wsl:Ubuntu`, or `ssh:<host>` with `MENINX_SSH_CONFIG=<ssh config>` for its key) it also installs the server there from `<app>/remote` and updates it (`MENINX_APP_TEST_REMOTE_WINDOWS=1` for a Windows host over SSH: no daemon restart, its data is left) (`docs/remote-install.md`, `docs/connections.md`); with `MENINX_APP_TEST_ASKPASS=<ssh host>` + `MENINX_APP_TEST_ASKPASS_PASS=<its key's passphrase>` (an unknown host key, same account as `MENINX_APP_TEST_REMOTE`) it also answers ssh's questions in the app: host key, passphrase, a background reconnect (`docs/ssh-askpass.md`); `MENINX_APP_SCRIPT_ONLY=secrets` runs only startup + the profile secrets section (set, refused name, delete, Korean) + server stop; `MENINX_APP_SCRIPT_ONLY=common` runs only startup + the common profile (공용) page in Korean, the server dialog's password saved on this PC and the SSH 비밀번호 list, then 새 세션 → 원격(SSH)'s host chips with their accounts (set `MENINX_SSH_CONFIG` to a scratch config for known chips) (set `MENINX_SECRETS_KEY_FILE=1` so the scratch daemon keeps its key in the data dir, not the Credential Manager) + server stop; `MENINX_APP_SCRIPT_ONLY=bots` runs only startup + a bot profile in Korean (add dialog, page, face popup) + server stop; `MENINX_APP_SCRIPT_ONLY=via` runs only startup + 들어가기 (`docs/via.md` "Tests": 설정's list, a session's explorer entering a scratch folder behind `MENINX_APP_TEST_VIA`, default `wsl -e`, 새 세션's chips) + server stop; `MENINX_APP_SCRIPT_ONLY=openfile` runs only startup + `meninx_open_file`, the explorer following the tab in use and `meninx_session`'s `ui` (`docs/open-file.md` "Tests": real tool calls through `meninx-server mcp` typed into a shell session's terminal; the entered-folder part needs `MENINX_APP_TEST_VIA`, default `wsl -e`) + server stop; `MENINX_APP_SCRIPT_ONLY=newrepos` registers twelve scratch repos and checks the new-session
  dialog with many repos (search, chips, recent order, a short window) + server
  stop; `MENINX_APP_SCRIPT_ONLY=group` creates eight shell sessions over two scratch repos (one on another base
  branch) and checks the 부모 세션으로 묶기 dialog with many sessions (card, base branches, search, chips, the
  session that cannot join) + server stop; `MENINX_APP_SCRIPT_ONLY=targets` registers two scratch repos and checks the new-session dialog's targets tree (a repository as 원본, a double click opening a repository, 고른 것만, a typed folder path opened and chosen, its sub-folders locked), a session of a worktree, an original repository and a folder, the new-host box (a first connection's fingerprints), the side panel's target dropdown, the session settings' add mode and a profile's 기본 작업 대상 (picked, saved, the new-session dialog starting with them) (`docs/work-targets.md`) + server stop; with `MENINX_APP_TEST_SSH_HOST=<host>` and `MENINX_SSH_CONFIG` naming a scratch `UserKnownHostsFile` (`MENINX_APP_TEST_SSH_PASS` when it takes no key) it also adds that host for real (trust, list, its first container) and `MENINX_TEST_SSH_HOST` runs `cargo test -p meninx-server --lib hostkey -- --include-ignored` against it; `MENINX_APP_SCRIPT_ONLY=windowed` with `MENINX_BROWSER_WINDOWED=1` runs the windowed browser
  spike checks on composite captures (iced's screenshot + each browser window captured from itself, also with another
  window over the app), `windowed-manual` opens its manual check page and waits for a person, `windowed-detail` and
  `windowed-devtools` (also run by `windowed`) check a windowed page in the detail window and
  its windowed DevTools (docked, their own window, the detail window, quitting),
  `windowed-canvas` checks canvases the agent shows quietly (`no_raise`) in the detail window while the person works in the app window (its pane used last): each new one (and the same id again) shows there at once, painted, without a click on its tab, also with no script tick redrawing the windows meanwhile (`script::quiet_for`), with the detail window maximised on another monitor and on one of another DPI,
  `overlays` (also run by `windowed`) checks every menu, pop-over, tooltip, toast and the drag ghost over a windowed page against the holes of its browser window (plan ②, the default: opaque UI that takes clicks is in an input hole, every hole is opaque UI, tooltips and the ghost have none; plan ①: everything is cut out),
  `windowed-create` (also run by `windowed`) records every browser window's state from the OS while tabs, DevTools and detail-window pages are created and checks none was ever on screen before its placement,
  `scroll` measures scrolling a long page (windowed or off-screen by `MENINX_BROWSER_WINDOWED`; results only in `script.log`),
  `composite` captures every overlay kind over a windowed page as DWM composes the window (Windows.Graphics.Capture: tooltips, menus, pop-overs, toasts, the notification centre, the drag ghost, a dialog over the live page, docked DevTools, the DevTools window, the detail window and its dialog) and checks that the page shows around each card, the clicks go where they should and the page stays live under a dialog (plan ②, iced's UI composited over the browser windows: the default with windowed browsers; `MENINX_BROWSER_COMPOSITE=0` gives plan ①, the "before" pictures, whose page checks fail; `MENINX_BROWSER_COMPOSITE_TEST_FAIL=1` makes the start-up check fail, the fallback; the app log says which plan runs and why: `composited UI`), plus the detail window's resize grips,
  `windowed-input` (also run by `windowed`) checks focus, activation, mouse buttons, Ctrl+wheel and drag and drop in a windowed page without OS input,
  `browser-mode` checks the Settings 브라우저 방식 choice (saved to `app.json`, applied at the next start, `MENINX_BROWSER_WINDOWED` wins),
  `docs/windowed-browser.md` "Testing"). With `MENINX_BROWSER_WINDOWED=1` every script `Shot` composites the windowed
  pages in, so the whole script and its `ko_*` pass run windowed too (the app starts CEF with
  `paint_when_covered` there: covered pages keep painting). Windowed, the app's UI is composited over the pages by default
  (plan ②, `docs/windowed-browser.md` "Plan ②: composited UI"; the log line `composited UI` says which plan runs and why);
  UI over a page that takes no clicks is wrapped in `meninx_web::no_input` / `web_layer_no_input`, an opaque page over the work page in `hiding_web`. The phase 2 part creates its fixtures in the test repo on first use (TS import, Korean
  file name, binary file) and registers the repo on the repos page; a multi-repo pass (in Korean)
  registers the second repo, makes both a configuration's default repos, creates a two-worktree
  session, switches Changes/Explore between repos, detaches/attaches, and checks delete cleanup. A base-branch pass (Korean) gives the test repo a local bare `origin` (`<data>/script-origin.git`), saves a fixed base and a `release/*` rule on the repos page, creates a session with 기준 브랜치 최신화 from the rule's pick, changes the session's base, and checks that an unreachable origin fails that repo with 최신화 and works without it; registering the plain folder `<data>/not-a-repo` shows Desk's git init question (English: cancelled, Korean: initialised). Other script sessions turn 최신화 off (their fixture commits are local only). The footer pass (commit / sync / PR footer) needs a fake `gh` and no real credentials: `MENINX_GH=crates/meninx-app/tests/fake-gh/gh.cmd` (Node; PRs kept in `state.json` + `calls.log` under `MENINX_FAKE_GH_STATE`, head / base commits read from and merges written to the bare origin `MENINX_FAKE_GH_ORIGIN=<data>/script-origin.git`), `MENINX_GITHUB_API=http://127.0.0.1:9`, `GIT_CONFIG_GLOBAL=<scratch config with user.name/email and credential.helper answering quit=1>`, `GIT_CONFIG_NOSYSTEM=1`, empty `GH_TOKEN`/`GITHUB_TOKEN`. Unset an inherited `MENINX_APP_SCRIPT_CLAUDE` unless a Claude first-run check is wanted. Inside a Meninx session the inherited `MENINX_SERVER_SOCKET` is the agent bridge's (the user's real daemon): `socket_name` ignores it while `MENINX_SESSION_ID` is set, so apps, daemons and server tests started there use their own `MENINX_DATA_DIR`'s daemon (before 2026-11-25 they reached the real one: test sessions and scratch repos landed in the user's lists, and a script's server stop ended the user's sessions). Never set `MENINX_SERVER_SOCKET` yourself in a test inside a session. The script
  runs against a real local daemon (started from the data dir, stopped at the end through the close
  dialog), in English with one Korean pass (`ko_*` screenshots). iced's `window::screenshot` (this
  iced rev) leaves `text_input` values blank; capture the real window to check those. Do not block
  the UI thread in script steps (slow `tasklist` calls once ended in a wgpu `Surface::configure`
  panic): run external probes on a helper thread.

## Conventions
- `meninx-core` stays UI-free and unit-tested; put logic there, not in widgets. Only `meninx-server` uses
  it: the app (`meninx-app`) is a client and never spawns agents, runs git or touches project files;
  everything goes through `meninx_client::Client`. One exception: the footer's 빌드 후 재시작
  (`self_update.rs`, `docs/self-update.md`) starts the update script that pulls and rebuilds Meninx itself.
- Never enable the `cef` crate's default `sandbox` feature.
- No `unsafe` outside `meninx-web`'s texture import and FFI glue; comment every `unsafe` block.
- Tests and test scripts must inject input inside the app (iced events, writing to the PTY). Never
  drive the real mouse/keyboard (SetCursorPos, SendInput, SendKeys, ...): it hits whatever window the
  user is using.
- Never send prompts to `claude`/`codex` from tests: they run on paid subscriptions. Opening the TUI,
  screenshots and exiting are fine. Opt-in real-CLI checks of the generated provider flags (scratch
  account dirs, nothing typed, no login): `MENINX_REAL_CLI=1 cargo test -p meninx-agents real_cli --
  --ignored` and `MENINX_REAL_CLI=1 cargo test -p meninx-server --test real_cli -- --ignored`.
- OS-specific code: keep `docs/platforms.md` current. The maintainer has no Mac, so every change
  that adds or touches macOS / Linux code (or guesses what another OS needs) adds or updates an
  item in its to-do lists (file, assumption, how to check) and a line in its log.
- Provider-specific code (flags, env vars, files of an agent CLI) lives only in `meninx-agents`; never
  `match` on a provider id elsewhere (see `docs/agent-providers.md`).
- Commit messages: imperative, one topic per commit.

## UI text and languages
- No hard-coded user-visible strings in UI code: labels, buttons, tooltips, placeholders, dialog
  text, status words and error messages go through `meninx_i18n::tr::*` (or `crate::i18n` helpers in
  `meninx-app`). Not translated: the window title / brand `meninx`, icon glyphs, user data (session and
  profile names, paths), terminal and web content, log lines and `Display` of errors.
- Add a string: add the message to `crates/meninx-i18n/locales/en/meninx.ftl` **and every other locale**
  with the same variables, then call the generated `tr::<snake_case_id>(...)`. The build lists missing
  or extra keys and variable mismatches; `cargo test -p meninx-i18n` flags messages no code uses (remove
  them from every locale).
- Variables: plural counts use a selector (`{ $count -> [one] ... *[other] ... }`) or `NUMBER($n)` in
  English and become `i64`; everything else is `&str`. No message references (`{ other-message }`).
- Korean: short nouns for buttons/labels (`새 세션`, `취소`, `저장`), polite 해요체 for messages
  (`세션이 아직 없어요.`). Never put a particle right after a variable (`{ $name }을(를)`): rephrase
  (`“{ $name }” 프로필을 ...`) so the particle follows a fixed word.
- Server/core errors reach the app as `ProtoError` (stable id + named args). A new id needs an
  `err-*` message in every locale and an arm in `meninx-app/src/i18n.rs::proto_error` (unknown ids
  fall back to `err-unknown` with the id and args); for `meninx-core` errors also add the variant to
  `ErrorMessage` and its args in `meninx-server/src/service.rs::core_error`.
- Add a language: create `crates/meninx-i18n/locales/<code>/meninx.ftl` (copy `en`, translate every message,
  set `language-name` to the language's own name). `Lang`, the settings picker and OS-locale
  negotiation pick it up automatically.
