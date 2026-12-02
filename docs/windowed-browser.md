# Windowed browsers (spike, Windows)

Status: spike behind `MENINX_BROWSER_WINDOWED=1`. Without it the browser stays the off-screen
(OSR) texture of `meninx-web` (`docs/architecture.md`), unchanged.

## Why

The OSR browser is composited as an iced texture, so everything Chrome does with the OS the app
has to do itself, and some of it was missing: HTML5 drag and drop (no `start_dragging`, CEF
cancels every drag: a page's field items could not be dragged), `<select>` and other pop-ups
(`PaintElementType::POPUP` dropped), context menus, file choosers and JavaScript dialogs (no
handlers). A windowed browser is a native child window of the app window: Chromium handles all of
that itself, like Chrome. OS web views (WebView2 / WKWebView) were ruled out: they differ from
Chrome on macOS and Linux.

## How it works (`meninx-web/src/windowed.rs`, `windowed_win.rs`)

- `ViewOptions::parent_window = Some(hwnd)` creates the browser with `WindowInfo { parent_window,
  style: WS_CHILD | ... }` (no `WS_VISIBLE`); CEF picks the Chrome runtime style for it. The
  app passes its main window's HWND (`ShellMsg::AppHwnd`; tabs wait for it).
- **Placement**: the web widget still draws (iced primitive); its render pass (`gpu.rs`
  `prepare`) places the browser window over the widget's physical pixel rectangle
  (`SetWindowPos`, `SWP_ASYNCWINDOWPOS`) and shows it. `meninx_web::WindowedHost` wraps the
  window's whole content: it starts a frame, and after the content was drawn hides the windowed
  views that were not drawn (another page, collapsed pane, session switch).
- **Airspace, plan ①: holes**. The child window covers whatever iced draws over it. UI drawn
  above web views is marked with `meninx_web::over_web` (app: `crate::browser::over_web`): every
  item / session / server / side menu, the pop-overs (`side_popover`, the Changes and Explore
  pop-overs, the rail and footer menus), the notification centre and toasts. Their layout
  rectangles of the frame are removed from the browser window's region (`SetWindowRgn`): iced's
  pixels show through and the OS sends their clicks to the app window.
- **Translucent backdrops** (dialogs) cannot be holes: `meninx_web::covering_web` marks them
  (app dialog, PC dialog, ssh question). Under one, and when the widget is `dimmed` (another page
  over the work page), the view freezes: the window's picture is captured (`PrintWindow`,
  `PW_RENDERFULLCONTENT`; screen copy as fallback) into the view's CPU frame, the iced texture
  shows it (dimmed as before) and the window hides.
- **Hidden tabs and agents**: a hidden view hides its window (`ShowWindowAsync`). While an agent
  keeps it awake (`DevTools::awake`, CDP screenshots of a hidden tab) it stays shown with an
  empty region instead, so Chromium keeps painting (`document.visibilityState` stays
  `visible`).
- **Keys**: a focused page gets keys from the OS. `meninx_web::set_app_shortcuts` lists the app's
  window-wide shortcuts (Ctrl+P, Ctrl+Shift+F, F12, `main.rs`); `KeyboardHandler::on_pre_key_event`
  matches them, moves the focus to the app window and posts the key message there. A click on the
  app's UI moves the keyboard focus back from a page (`WindowedHost::update` ->
  `reclaim_focus`). The OSR input forwarding (mouse, keys, IME) is skipped for windowed views.
- **Shutdown**: closing a windowed browser waits for its parent window's thread; the shutdown
  wait answers sent messages (`answer_sent_messages`), else the app hung at exit.

## Testing

iced's `window::screenshot` has only iced's pixels: a browser window is a child window, not
part of iced's surface. A copy of the screen (`meninx_web::testing::capture_window_on_screen`)
has it, but also whatever other window covers the app (in a test run on the maintainer's PC the
app window was completely behind the person's own windows). So the app script composites:

- **Composite capture** (`meninx_web::testing::composite_windowed_pages`, Win32 part in
  `testing_win.rs`): on top of iced's screenshot, each *shown* browser window of the app window
  is captured from itself (`PrintWindow`, `PW_RENDERFULLCONTENT`; never the screen) and copied
  in where the OS really has it (`GetWindowRect`, not what the app last asked for: placement is
  asynchronous) and only where its window region shows it (`GetWindowRgn`): the holes, the app's
  UI drawn over the page, keep iced's pixels. A hidden window (another tab, a frozen view under
  a dialog: iced draws its snapshot itself) is left out. Each page is reported
  (`ComposedPage`: rectangle, visible, pixels taken, the region's parts, an error).
- The app script's `Shot` steps (`script.rs` `save_shot`) composite when
  `MENINX_BROWSER_WINDOWED=1`, so every screenshot and pixel check of the script (`ExpectDarker`,
  the English and `ko_*` passes) sees the page as with off-screen browsers; the log lists each
  composited page under the screenshot line, and a page that could not be captured fails a check.
  Detail-window shots are not composited (windowed browsers are children of the main window
  only, see Open).
- **Covered windows paint**: Chromium's native window occlusion tracking marks a browser whose
  top-level window is covered as hidden and stops painting it (the first composite of a covered
  app showed a blank page). The app script starts CEF with `RuntimeSettings::paint_when_covered`
  (`--disable-features=CalculateNativeWinOcclusion`; `main.rs` when `MENINX_APP_SCRIPT` is set).
  Off in normal use, like Chrome.
- `MENINX_APP_SCRIPT_ONLY=windowed MENINX_BROWSER_WINDOWED=1` (`script_windowed.rs`) checks on
  composites (`w_*.png`): the page fills its widget's rectangle (±1 px), fixture colours at
  known points, the item menu / open-items pop-over / toast are holes showing the app's pixels,
  the dialog freezes it (no shown page, the pane darker), the second tab, a resize, DevTools. It
  also proves independence: `meninx_web::testing::cover_window_for_test` opens a plain topmost
  window (another "program", magenta, never activated, no input) over the page and the UI left
  of it; the screen copy (`win_01b_covered_screen.png`) shows it, the composite is equal to the
  one before (no pixel of the page differs); then the app window is moved partly off screen
  (`window::move_to`) and the composite is again equal. Before its first capture it waits until
  the page's window itself shows the fixture (the page text can be read over CDP a moment before
  its first frame reaches the window).
- **Robust runs**: a run that starts minimized (seen once while the person was away) restores its
  own window (`window::minimize(id, false)`, no input), else every screenshot is 237x39; the
  app script's checks of things the shell applies (`app.json`, the language, the close dialog)
  save / wait as the shell would (script steps call `ServerApp::update` directly).
- **Running it**: give the test repos to the script (`MENINX_APP_TEST_REPO` / `_REPO2` naming
  folders that do not exist yet: `ensure_repo` adds the phase 2 fixtures only to a repo it
  creates), and pass `MENINX_GH` etc. without mangling non-ASCII paths (a UTF-8 `.ps1` without a
  BOM read by Windows PowerShell 5.1 does: resolve paths from `$PSScriptRoot`).
- **Manual checks** stay manual: `MENINX_APP_SCRIPT_ONLY=windowed-manual MENINX_BROWSER_WINDOWED=1`
  opens `script_windowed_manual.html` in a windowed tab and waits up to 30 minutes. A person
  does what the page lists with the real mouse and keyboard (drag and drop between elements and
  from Explorer, `<select>`, the context menu, the file chooser, alert / confirm / prompt, Korean
  IME, Ctrl+P in the page), then presses Done; the script logs the page's event log
  (`browser call 2 answer: ...` in `script.log`). Run it after a stage that touches input,
  focus, placement or the window tree, and compare the log with the list under Checked.

## Checked

Automated (`MENINX_APP_SCRIPT_ONLY=windowed MENINX_BROWSER_WINDOWED=1`, composite captures
`w_*.png` since stage 2, real-window captures `win_*.png` before; no OS input), 2026-12-02 on
Windows 11, scale 150 %, the app window behind the person's own windows:

- the windowed script: 56 checks, three runs in a row, all pass (composite equal with a window
  over the app and with the app partly off screen);
- the whole app script (English + `ko_*`) with `MENINX_BROWSER_WINDOWED=1`: 538 passed, 11
  failed; every one of the 11 also fails off-screen in the same build (a browser tab is not
  restored after the app reopens and not drawn in the detail window: 4 + 2; the footer hidden
  on History / Changes: 2; one file-open timeout; the Markdown preview's inline script blocked
  by its CSP; the repos page base refs). The widget re-open race (Open) failed 7 checks in one
  of the two complete full windowed runs;
- `osc52`, `servers`, `secrets`, `newrepos`, `browser` (49) with `MENINX_BROWSER_WINDOWED=1`:
  all pass;

- the page sits exactly over its pane; follows a window resize;
- the item menu, the open-items pop-over (an iced overlay) and a toast over the page are visible
  (cut out of the browser window);
- the quick-open dialog freezes the page into a dimmed snapshot; closing it shows the live page;
- a second tab hides the first; a CDP screenshot and `evaluate` of the hidden tab work;
- F12 posted to the page's own input window (`Chrome_WidgetWin_1`) reaches the app: the tab's
  DevTools open (docked DevTools stay OSR views beside the windowed page);
- CDP `type` (Korean text), `screenshot` on the shown page;
- the whole `MENINX_APP_SCRIPT_ONLY=browser` script (49 checks: tools, hidden-tab capture,
  DevTools docking) passes windowed and off-screen;
- the app exits cleanly (it hung before the shutdown fix).

Manual (`MENINX_APP_SCRIPT_ONLY=windowed-manual`: the page `script_windowed_manual.html` logs
every event; a person uses the real mouse and keyboard, then presses Done), 2026-12-02, same PC:

- HTML5 drag and drop between elements (`dragstart` / `drop` / `dragend`, `dropEffect=copy`)
  and reordering a list;
- a file dragged from Explorer: the drop zone highlights on `dragover`, `drop` gets the file
  (name and size);
- `<select>` pop-up, file chooser, `alert` / `confirm` / `prompt`, the context menu (the
  person's report; the page logs only the event);
- Korean IME: composition per syllable, value `한글 입력 완료`; the candidate window in place
  (the person's report);
- Ctrl+P with the page focused: the page saw only the Ctrl key down, not P (the app took it).

## Open (before moving everything over)

- **Detail window** (`docs/detail-window.md`): a windowed browser is a child of the app window.
  Showing it in the detail window needs `SetParent` to that window's HWND when the pane moves
  (and a `WindowedHost` around the detail window's content), and back.
- **DevTools**: still OSR views (docked) or iced windows; with windowed pages CEF's own DevTools
  window (`show_dev_tools`) could come back (it crashed next to accelerated OSR, not tested
  windowed).
- **Covered app, paused pages**: with occlusion tracking on (normal use), a page stops painting
  while other windows cover the app, like a covered Chrome window (seen in the app script before
  `paint_when_covered`). Off-screen browsers never did that: check what it means for agents that
  read or capture a tab while the person works in another program.
- **Widget API after a reopen**: when an agent opens a widget whose tab is already open
  (`MENINX_APP_SCRIPT_ONLY=widget`, "agent open / close"), the reloaded page's first API call
  sometimes reaches the scheme handler with an empty frame URL and the widget API refuses it
  (403, the frame-origin check in `widgets_ui.rs`; the script log names the refusal); seen in two
  of three windowed runs of that step, never off-screen. Not fixed (the check is a security rule).
- **Marking**: anything iced draws over the page but is not marked covers nothing and is
  covered: tooltips (iced overlays), the drag ghost, new menus. Every new overlay must use
  `over_web` / `covering_web`. Menu card shadows outside the card's bounds are cut off.
- **Focus**: while the page has the focus, iced sees its window as unfocused (`Unfocused`
  event); check effects on the terminal cursor and notices (`pc.win.focused`).
- **Threads**: `SetWindowRgn` / `PrintWindow` wait for CEF's UI thread (sent messages). No
  deadlock was seen; a CEF callback that blocks on an app lock while the app waits for it would
  deadlock.
- **Plan ②** (an extra transparent top window drawing only iced's overlays) only if holes are not
  enough (e.g. translucent or animated overlays over the page).

## Other systems (not started)

- **macOS**: the child is an `NSView` (`WindowInfo.parent_view`), placed with `setFrame:` in the
  window's flipped coordinates; holes would need a mask layer (`CALayer.mask`) or plan ②; CEF's
  UI thread is the main thread there (no cross-thread placement). Unbuilt.
- **Linux**: X11 child windows (`XReparentWindow`, `XShapeCombineRectangles` for holes); under
  Wayland only through XWayland (CEF windowed has no Wayland sub-surfaces), so the app window
  would have to be an X11 window too. Unbuilt.
