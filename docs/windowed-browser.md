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
  `prepare`) asks for the browser window over the widget's physical pixel rectangle, and CEF's
  UI thread places and shows it (see Threads). `meninx_web::WindowedHost` wraps the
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
  over the work page), the view freezes, one step per frame (`Windowed::freeze`): CEF's UI
  thread captures the window's picture (`PrintWindow`, `PW_RENDERFULLCONTENT`; screen copy as
  fallback) into the view's CPU frame while the window stays shown; the next frame draws it as
  the iced texture (dimmed as before); the frame after that hides the window. So the pane never
  shows a blank or stale picture; the cost is that the dialog shows over the page two or three
  frames later than over the rest of the window. When the layer goes, the window shows again
  over the snapshot (no blank frame either).
- **Hidden tabs and agents**: a hidden view hides its window. While an agent
  keeps it awake (`DevTools::awake`, CDP screenshots of a hidden tab) it stays shown with an
  empty region instead, so Chromium keeps painting (`document.visibilityState` stays
  `visible`).
- **Keys**: a focused page gets keys from the OS. `meninx_web::set_app_shortcuts` lists the app's
  window-wide shortcuts (Ctrl+P, Ctrl+Shift+F, F12, `main.rs`); `KeyboardHandler::on_pre_key_event`
  matches them, moves the focus to the app window and posts the key message there. A click on the
  app's UI moves the keyboard focus back from a page (`WindowedHost::update` ->
  `reclaim_focus`). The OSR input forwarding (mouse, keys, IME) is skipped for windowed views.
- **Shutdown**: closing a windowed browser waits for its parent window's thread; the shutdown
  wait answers sent messages (`answer_sent_messages`), else the app hung at exit. See Threads.

## Threads

Two threads own windows: iced's (the app window, the render pass, `update`) and CEF's UI thread
(`multi_threaded_message_loop`: every browser window and its Chromium children). A Win32 call
that sends a message to a window of another thread (`SetWindowPos` without
`SWP_ASYNCWINDOWPOS`, `ShowWindow`, `SetWindowRgn`, `PrintWindow`, `SetFocus` moving the focus
between them, `DestroyWindow`, `SendMessage`) waits until that thread answers. Two threads that
send to each other do not deadlock (a thread waiting in a send answers incoming sends); a thread
that waits on anything else (a `Mutex`, a channel, `join`, `sleep`) while the other sends to it
does.

Rules:

- **App thread → browser window: post, never send.** The render pass, `WebView::set_hidden` and
  `DevTools::awake` (any thread) only record the state they want in `Windowed` (`asked` /
  `pending`) and post one task with `devtools::on_ui` (`cef::post_task(ThreadId::UI, …)`). The
  task applies the newest state on CEF's UI thread, where every call on the browser window is a
  call on its own thread. A state asked before the task ran is replaced, never queued: an old
  region, rectangle or visibility cannot land after a newer one. One task is posted at a time
  (`posted`); a frame that asks for what was already asked posts nothing.
- **What runs where** (`windowed_win.rs`):
  - CEF's UI thread: `place` (`SetWindowPos`), `show` (`ShowWindow`), `set_region`
    (`SetWindowRgn`), `capture` (`PrintWindow`, screen copy), `reclaim_focus` (`SetFocus` to the
    app window), `forward_key` (`SetFocus` + `PostMessage` to the app window).
  - App thread: `alive` (`IsWindow`), `page_has_focus` (`GetFocus`, `IsChild`), and for tests and
    diagnostics `window_state` (`IsWindowVisible`, `GetWindowRect`, `GetWindowRgnBox`),
    `capture_client_on_screen` (screen copy) and `post_key_to_page` (`PostMessage`): none of them
    sends.
  - CEF API calls from the app thread (`close_browser`, `set_focus`, `was_hidden`, …) are posted by
    CEF itself.
- **CEF's UI thread may wait for the app thread** (it sends: `SetFocus` to the app window, a focus
  change when the browser window takes the focus, the OS's own messages to a parent), because the
  app thread never waits for CEF's: it pumps. Forbidden on CEF's UI thread and in every CEF
  callback: holding a lock the app also takes across such a call (read what is needed, drop the
  guard, then call: `on_after_created` reads `input.focused` before `set_focus`), and waiting for
  the app thread or a future it drives (channels, `block_on`, `join`). Callbacks hold locks only
  to copy values in or out (`emit`, frames, title, URL).
- **Forbidden on the app thread**: any of the sending calls above on a browser window, and
  waiting for CEF's UI thread (a channel, a condvar, a busy loop) outside shutdown. Do not hold
  a lock that a CEF callback takes while doing anything slow.
- **Shutdown is the one wait**: `WebRuntime::shutdown` closes every browser and waits for them
  (≤ 3 s) while answering sent messages (`answer_sent_messages`); browser windows are created with
  `WS_EX_NOPARENTNOTIFY` so their teardown sends less to the app window; a watchdog thread ends
  the process if the whole shutdown (`cef::shutdown` included) takes more than 15 s.
- The OS also sends to child windows on its own while the app thread works on the app window
  (a DPI change, destroying the app window): safe under the rules above, since CEF's UI thread
  never waits for the app thread except through sends.
- macOS (not built): CEF's UI thread is the main thread there; the posted task runs on it too, so
  the same code keeps working, but the rules about two threads do not apply.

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
- threads (2026-12-02, after the posted placement): 160 quick changes, one per script tick or in
  bursts in one tick (quick-open open / close, switching between two windowed tabs, the item
  menu over the page, window resizes 1100 x 720 ↔ 1440 x 880): no app tick took longer than
  78 ms; then the first tab's window is visible exactly at the rectangle the frame asked, with
  no region left, the second tab's hidden (`meninx_web::windowed_state`, read from the OS), and
  the capture shows the live page; under a dialog the window is hidden and the capture shows
  the dimmed snapshot (no blank pane); closing it shows the live page again
  (`12_stress_settled` … `14_stress_modal_closed` in `script.log`).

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
- **Threads**: done (see Threads). Holes now land a moment after iced drew the frame (posted,
  not waited for): a menu opened over the page can show under it for a few milliseconds; not
  seen in the captures. CEF's GPU process exits (`exit_code=-2147483645`) about three times per
  windowed run, as in the spike's runs before this change; Chromium restarts it.
- **Plan ②** (an extra transparent top window drawing only iced's overlays) only if holes are not
  enough (e.g. translucent or animated overlays over the page).

## Other systems (not started)

- **macOS**: the child is an `NSView` (`WindowInfo.parent_view`), placed with `setFrame:` in the
  window's flipped coordinates; holes would need a mask layer (`CALayer.mask`) or plan ②; CEF's
  UI thread is the main thread there (no cross-thread placement). Unbuilt.
- **Linux**: X11 child windows (`XReparentWindow`, `XShapeCombineRectangles` for holes); under
  Wayland only through XWayland (CEF windowed has no Wayland sub-surfaces), so the app window
  would have to be an X11 window too. Unbuilt.
