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

## Checked

Automated (`MENINX_APP_SCRIPT_ONLY=windowed MENINX_BROWSER_WINDOWED=1`, real-window captures
`win_*.png`; no OS input), 2026-12-02 on Windows 11, scale 150 %:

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
- **App screenshots**: iced's `window::screenshot` has no child windows; the app script needs
  real-window captures (`meninx_web::testing::capture_window_on_screen`, a screen copy: other
  windows over the app spoil it) or CDP screenshots composited over iced's.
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
