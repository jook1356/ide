# Windowed browsers (spike, Windows)

Status: trial, Windows only. Off by default: Settings -> 이 PC -> 브라우저 방식 (창 모드 / 기존
방식(오프스크린)) turns it on from the next start, `MENINX_BROWSER_WINDOWED=1` / `0` overrides the
setting (see "Browser mode setting"). Off, the browser stays the off-screen (OSR) texture of
`meninx-web` (`docs/architecture.md`), unchanged. Windowed, the app's UI is composited over the
pages by default (plan ②, "Plan ②: composited UI"; `MENINX_BROWSER_COMPOSITE=0`, or a PC that
cannot, falls back to plan ①'s holes).

## Browser mode setting

- **Where**: Settings -> 이 PC -> 브라우저 방식, two choices, saved in `app.json` as
  `browser_mode` (`windowed` / `offscreen`; missing = the default, off-screen until roadmap
  stage 8 flips it, which is why an untouched setting is not written). Shown on Windows only
  (`pc_settings.rs`, `cfg!(windows)`); off Windows windowed browsers do not exist yet (stages
  9 / 10) and the mode is always off-screen (`meninx_web::set_windowed` refuses it there).
- **When it applies: after a restart.** `main.rs` reads the setting before CEF starts and fixes
  the run's mode once (`meninx_web::set_windowed`; `windowed_requested` reads it). Picking the
  other choice saves it at once and shows "다시 시작하면 적용돼요" until the app restarts; tabs
  opened meanwhile keep the mode in effect.
- **Why not from the next tab**: windowed and off-screen browsers would then live in one app,
  which no run has done so far, and that is unsafe or costly:
  - CEF native browser windows beside the app's accelerated off-screen views crashed CEF's GPU
    process in a loop until CEF ended the app ("GPU process isn't usable. Goodbye.",
    `docs/browser-devtools.md`, "Off-screen pages"). A windowed page (and its CEF DevTools) next
    to off-screen tabs is exactly that mix; it was not retried.
  - CEF's command line is fixed at start: windowed runs need `paint_when_covered`
    (`--disable-features=CalculateNativeWinOcclusion`, else a covered page stops painting and
    agents' CDP screenshots take ~30 s).
  - DevTools follow their page's kind (CEF's own windowed DevTools vs the inspector front end in
    an off-screen view), the detail window and DevTools windows decide from the one mode whether
    they host windowed pages and move them out before closing (`windowed_parent`,
    `release_windowed_pages`), and dialogs freeze windowed pages but simply dim off-screen ones.
    Mixed, every one of these would need a per-view decision and every check (holes, freezing,
    moving to the detail window, DevTools, shortcuts and focus, agent and remote browser tabs)
    would need a mixed run, for a setting changed once.
  - A restart is cheap: sessions keep running in the daemon; only browser tabs are not kept
    across a restart (they are not today either).
- **`MENINX_BROWSER_WINDOWED`**: set (`1` or any value but `0`: windowed, `0`: off-screen) it
  wins over the setting (the test scripts set it); the section then shows both choices disabled
  with "MENINX_BROWSER_WINDOWED=… 환경 변수로 고정되어 있어요" and a pick is ignored. Unset or
  blank, the setting decides. `meninx_web::windowed_env` / `set_windowed` (unit-tested in
  `windowed.rs`).
- **Checked by** `MENINX_APP_SCRIPT_ONLY=browser-mode` (`script_browser_mode.rs`): the mode in
  effect is the env's or the setting read from `app.json`; picking the other choice writes
  `app.json` (read back as the next start reads it) and shows the restart note (with the env,
  the pick is ignored and the file unchanged); a new tab still uses the mode in effect. Run it
  twice on one data dir without the variable (the second with `MENINX_APP_TEST_EXPECT_WINDOWED`
  set to the first run's picked mode) to check the restart applies it.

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
- **Windows: one host each.** Every app window that can show a page wraps its content in its own
  `WindowedHost` (the app window, the detail window: `chrome.rs`, `browser::windowed_parent` /
  `windowed_detail_parent`). A view belongs to the host that last drew it (`Windowed::parent`;
  the host of the current draw pass is `CURRENT`, reset when that host's content is done, so a
  window drawn without a host marks nothing). When a page is drawn in another window than its
  browser window's parent (the pane moved into the detail window or back), the placement
  task first hides the window and moves it there (`SetParent`), then places it as usual. Holes,
  freezing under a dialog, hiding views that were not drawn and the focus reclaim are per host:
  a dialog of the app window does not freeze a page in the detail window.
- **Closing a window with pages** (the detail window, also when the app quits or reopens):
  `meninx_web::release_windowed_pages(from, to)` moves the browser windows that are children of
  the closing window to the app window, hidden, and marks the closing window so nothing moves
  into it any more (a page drawn there meanwhile stays hidden); the closing window draws
  nothing until it is gone (`pc.detail_win.closing`). Its future completes once CEF's UI thread
  moved them (or after 2 s without CEF); the app closes the window, or quits, only then
  (`detail_window.rs` `close_detail`, `SavedThenExit`). Without it the OS destroys the browser
  windows with their parent and the tabs break.
- **Placement**: the web widget still draws (iced primitive); its render pass (`gpu.rs`
  `prepare`) asks for the browser window over the widget's physical pixel rectangle, and CEF's
  UI thread places and shows it (see Threads). `meninx_web::WindowedHost` wraps the
  window's whole content: it starts a frame, and after the content was drawn hides the windowed
  views that were not drawn (another page, collapsed pane, session switch).
- **Airspace.** A child window covers whatever its parent draws. Two answers, chosen once at
  start (`meninx_web::set_composite`, `composite.rs`):
  - **plan ② (default): composited UI.** iced's window is drawn into a DirectComposition visual
    composed *above* the child windows; the page widget's pixels are transparent, so the page
    shows there and everything iced draws over it (cards, shadows, rounded corners, tooltips,
    the drag ghost, a dialog's backdrop) blends over the live page per pixel. The browser
    window's region only routes the mouse ("input holes"). See "Plan ②: composited UI".
  - **plan ① (fallback, `MENINX_BROWSER_COMPOSITE=0` or a failed start-up check): holes.** The
    rectangles of UI drawn above web views are removed from the browser window's region
    (`SetWindowRgn`): iced's pixels show through and the OS sends their clicks to the app
    window.
  Either way the holes are collected where the UI is put together, not per widget (see "UI
  over pages" below):
  - **iced overlays** (every pop-over, tooltip, `pick_list` / `combo_box` menu, nested ones):
    `WindowedHost::overlay` wraps each overlay of the window's content; when it draws, its
    rectangles become holes. iced's `Overlay` has no layout, so the rectangles come from an
    `Operation` run over the overlay's widgets (`overlay_bounds`: the outermost bounds reported,
    a pop-over's card, a tooltip's box, a menu's rows).
  - **window layers** (`chrome.rs` `over_page` -> `meninx_web::web_layer`): the item, session,
    Changes and server menus placed at a point, toasts, the notification centre, the file drag
    ghost. A layer covers the whole window with a transparent backdrop, so its holes come from
    the shape of its layout (`layer_holes`): boxes of half the layer or more and boxes with
    several children (rows, columns, stacks) are looked into, a box much larger than its only
    child (32 px on a side: `center`, `align_*`, a `pin`'s area) is looked through, the rest (a
    card, a toast, a chip) is a hole.
  - **plan ①: shadows**: every hole grows by the reach of the floating cards' shadow
    (`set_overlay_shadow(style::modal_card(..).shadow)`, `main.rs`: 24 px blur, 8 px down, so
    24 px left / top / right and 32 px below). Around a card the hole shows the shadow on the
    app's background (the pane colour), not on the page: the price of plan ①. The drag ghost
    got the same shadow, so its hole is not larger than what is drawn.
  - **plan ②: input holes**: a hole is the inside of UI that takes clicks, `INPUT_INSET` (3
    logical px) in from its box, no shadow (`composite::input_hole`): every pixel of it is under
    opaque UI, so the window's own surface under the visual never shows, and the page keeps the
    clicks on the shadow and right beside the card. UI that takes no clicks gets no hole:
    tooltips (their body is wrapped in `meninx_web::no_input`) and the drag ghost
    (`web_layer_no_input`); a click there goes to the page under it, as in Chrome. Toasts, the
    notification centre and every menu or pop-over take clicks: inset holes.
  - the resize grips of frameless windows are holes of their exact rectangle
    (`grip_over_web`), so a page at the window's edge does not take the press.
  - `meninx_web::over_web` still marks one widget by hand (UI over a page that is neither an
    overlay nor in a layer; nothing uses it now).
- **Dialogs, plan ②: over the live page.** Every dialog is made by `crate::browser::dialog`
  (card, backdrop, click-outside), which applies `meninx_web::covering_web` (app dialogs, PC
  dialogs, ssh's question: the app window's `WindowedHost` wraps that one too, `chrome.rs`;
  before, it was stacked outside the host and covered nothing). Under one, and when the widget is `dimmed` (another page over the work page), the
  page stays shown and live; the widget writes premultiplied black with alpha `1 - dim` (the
  page at 45 %, as an off-screen page's dimmed frame) and the dialog's backdrop and card blend
  over it. The page must not take input meanwhile: its browser window is **disabled**
  (`EnableWindow(false)`, `Target::Visible { input: false }`, on CEF's UI thread; the keyboard
  focus first moves from the page to the app window). The OS's hit test skips a disabled child
  window (and its Chromium children with it, though they stay enabled themselves): checked with
  a test window, a disabled child with an enabled grandchild, `WindowFromPoint` returned the
  parent. So every click over the page goes to the app window, where iced's dialog answers it
  (its card, the click-outside). An emptied region was not an option: with plan ② the region
  also decides what of the page DWM shows, so the page would vanish. When the dialog goes the
  window is enabled again. Checked by `composite` (a page painted green over CDP while the dialog
  is up shows green under the backdrop) and `windowed` (`ExpectBlocked`, `CheckFrozen`).
- **Dialogs, plan ①: freeze.** Translucent backdrops cannot be holes. Under a dialog, and when the
  widget is `dimmed`, the view freezes, one step per frame
  (`Windowed::freeze`): CEF's UI thread captures the window's picture (`PrintWindow`,
  `PW_RENDERFULLCONTENT`; screen copy as fallback) into the view's CPU frame while the window stays shown; the next frame draws it as
  the iced texture (dimmed as before); the frame after that hides the window. So the pane never
  shows a blank or stale picture; the cost is that the dialog shows over the page two or three
  frames later than over the rest of the window. When the layer goes, the window shows again
  over the snapshot (no blank frame either).
- **Chrome restores windows**: with the Chrome runtime style every windowed browser is a Chrome
  `Browser` whose tab the profile's session service records (`<data>/cef/<profile>/Sessions`).
  When the first browser of a run was created for a profile, Chrome restored the previous run's
  windows (2026-12-09, `cef.log`: 15 times "Creating a chrome browser without a client" within
  a second, at the moment a remote server's first tab opened): native "Chromium" windows of
  their own that no view owns. A canvas or widget page in one answered "not a canvas tab of
  Meninx" (the app serves those only to their own tab), and the tab just opened stayed empty
  until it was clicked again. Two guards: every context sets Chrome's `session.restore_on_startup`
  to the new tab page (`context.rs::no_session_restore`; the app restores its tabs itself), and
  a browser Chrome creates by itself gets `view::stray_client`
  (`BrowserProcessHandler::default_client`), which closes it at once and logs
  `a browser no view asked for: closed` with its URL. Not checked by a script (it needs two
  runs on one data dir); after a change here, open canvases, restart the app, open a tab and
  look for that log line and for "without a client" in `cef.log` (neither should appear).
- **CEF shows windows itself**: it moves a new browser window to (0, 0) of its parent (the
  `WindowInfo` position is ignored) and shows it while creating it (every one, also created
  hidden), and shows its own DevTools window again later. Before 2026-12-03 a new tab, DevTools
  or a page in the detail window therefore sat at the window's top-left corner for ~50 ms
  (3 frames) before the app hid it again and placed it ("the page flashes in the top-left
  corner"). Now a window the app wants hidden cannot be shown at all
  (`windowed_win::expect_browser_window`): `windowed_info` announces the browser window, a
  `WH_CBT` hook on CEF's UI thread (installed once, by a task posted before CEF's creation task)
  marks the next child window CEF creates in that parent and subclasses it, and while it is
  marked (`MeninxWindowedHeld` property) its `WM_WINDOWPOSCHANGING` loses `SWP_SHOWWINDOW`
  (`ShowWindow` and `SetWindowPos` both show a window through it). The app's own `place` (shown)
  and `show(true)` release it; `show(false)` marks it again, so CEF re-showing a hidden
  DevTools window does nothing either. The older re-hide (`Windowed::settle_created`, and every
  hide asked while the OS has it shown, `IsWindowVisible`) stays as a fallback. Checked by
  `windowed-create` (Testing).
- **Hidden tabs and agents**: a hidden view hides its window. While an agent
  keeps it awake (`DevTools::awake`, CDP screenshots of a hidden tab) it stays shown with an
  empty region instead, so Chromium keeps painting (`document.visibilityState` stays
  `visible`).
- **Keys**: a focused page gets keys from the OS. The app's window-wide shortcuts are one table,
  `meninx-app/src/shortcuts.rs` `SHORTCUTS` (Ctrl+P, Ctrl+Shift+F, F12): iced's key subscription
  matches key presses against it (`shortcuts::subscription`, every window) and the same entries go
  to `meninx_web::set_app_shortcuts` at start (`shortcuts::register`), so a shortcut added there
  works with a page focused too (a unit test checks each entry is matched and forwarded alike).
  `KeyboardHandler::on_pre_key_event` matches them, moves the focus to the window the page is in
  (the app window or the detail window: the browser window's parent as the OS has it,
  `Windowed::os_parent`) and posts the key message there. Keys that belong to an open piece of UI
  (Escape in a menu) are not in the table: that UI took the focus from the page. The OSR input
  forwarding (mouse, keys, IME) is skipped for windowed views.
- **Focus** (`meninx-web/src/activation.rs`): a page holding the keys makes iced see its window
  as unfocused (`Unfocused`), so "is the app window the active one" is read from the OS instead:
  `meninx_web::window_active` (the foreground window is it, or a window it owns that is not
  another app window: a page's file chooser or pop-up). Both app windows are watched
  (`watch_activation`, a subclass for `WM_ACTIVATE` / `WM_KILLFOCUS`; `activation_changes` tells
  the app). `pc.win.active` (notices read when looking at the session, the attention request, the
  client size) follows it; the detail window saves its placement when it becomes inactive, not
  when one of its pages takes the keys. The terminal shows its focused cursor and reports focus
  (mode 1004) from its own focus and the window's (`meninx-term` `sync_focus`), so a page with
  the keys gives the terminal the hollow cursor and `ESC[O`, as a click on an off-screen page did.
  When a page takes the keys (a click, `WebView::set_focus`; the window's `WM_KILLFOCUS` to a
  child, also while another program is active, and CEF's `on_got_focus` as
  `WebEvent::PageFocused`) the app's widgets give theirs up (`focusable::unfocus`). A click on the
  app's UI moves the keys back from a page (`WindowedHost::update` -> `reclaim_focus`, to the
  host's own window). Coming back to the app from the keyboard (Alt+Tab, `WA_ACTIVE`) gives the
  keys back to the page that had them (`refocus_page`, posted to CEF's UI thread; Windows itself
  would focus the app window); coming back by a click leaves it to the click. A windowed browser
  asking for the focus on its own when it is created or navigates (`FocusHandler::on_set_focus`,
  `NAVIGATION`) is refused unless the app gave the view the focus: an agent opening a tab does
  not take the keys from the terminal (an off-screen page never did). Off Windows the app uses
  iced's `Focused` / `Unfocused` as before.
- **IME** (`meninx-web/src/ime_win.rs`): the OS's IME composes in the page's own window
  (CEF's UI thread, its own input context); the app forwards nothing (the off-screen IME path,
  `ime_set_composition` and the caret probe, is skipped for windowed views). The app window
  keeps iced's IME for the app's inputs; winit turning it off (`ImmAssociateContextEx(...,
  IACE_CHILDREN)`) does not reach a page window, which belongs to another thread (checked with a
  two-thread test program). `on_pre_key_event` passes composition keys (`VK_PROCESSKEY`, the
  committed character) through: only the app's shortcuts are matched. `MENINX_IME_TRACE=1` logs
  every key, character, IME (`WM_IME_*` with the composition / result string) and focus message
  of the focused page window and of the app's windows, and every key event `on_pre_key_event`
  sees (`meninx_web::ime` target, `ime-trace` lines with a millisecond clock); `=2` also the
  other messages of those windows, except painting, the mouse and timers.
- **Mouse**: the mouse's back / forward buttons navigate the page's history (Chromium's own
  handling; off-screen pages ignore them), Ctrl+wheel zooms the page.
- **DevTools** (`docs/browser-devtools.md`): a windowed page's DevTools are CEF's own
  (`BrowserHost::show_dev_tools` with the same child `WindowInfo` and the view's client), a
  windowed view like a page: docked ones are placed, cut out, frozen and moved like it; a
  DevTools window of their own (an iced window) has its own `WindowedHost`, and its DevTools
  move to the app window before it closes (`release_windowed_pages`), also when the app quits.
  No off-screen view is left in windowed mode.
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
  - CEF's UI thread: the `WH_CBT` creation hook and the held windows' subclass
    (`expect_browser_window`, see "CEF shows windows itself"), `show_dev_tools` (a windowed page's DevTools, retried every 50 ms while
    the page's previous DevTools still close), `place` (`SetWindowPos`), `show` (`ShowWindow`), `set_region`
    (`SetWindowRgn`), `capture` (`PrintWindow`, screen copy), `set_parent` (`SetParent`, inside
    the placement task when the page moved to another window, and in
    `release_windowed_pages`' task), `reclaim_focus` (`SetFocus` to the host's window),
    `forward_key` (`SetFocus` + `PostMessage` to the page's window).
  - App thread: `alive` (`IsWindow`), `parent_of` (`GetParent`), `page_has_focus` (`GetFocus`,
    `IsChild`), and for tests and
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
- **Closing the detail window or a DevTools window does not wait either**: `release_windowed_pages` posts its move
  and returns a future; the app runs `window::close` (or `iced::exit`) as the next task once it
  completed, so the app thread keeps pumping meanwhile (`SetParent` sends to both windows). If
  CEF's UI thread does not run the task within 2 s the future ends anyway and the window closes
  (its pages then die with it, as before).
- **Shutdown is the one wait**: `WebRuntime::shutdown` closes every browser and waits for them
  (≤ 3 s) while answering sent messages (`answer_sent_messages`); browser windows are created with
  `WS_EX_NOPARENTNOTIFY` so their teardown sends less to the app window; a watchdog thread ends
  the process if the whole shutdown (`cef::shutdown` included) takes more than 15 s.
- The OS also sends to child windows on its own while the app thread works on the app window
  (a DPI change, destroying the app window): safe under the rules above, since CEF's UI thread
  never waits for the app thread except through sends.
- macOS (not built): CEF's UI thread is the main thread there; the posted task runs on it too, so
  the same code keeps working, but the rules about two threads do not apply.

## UI over pages: rules

- A pop-over, tooltip, dropdown or any other **iced overlay** needs nothing: the host takes it.
  Keep its visible part inside the widgets it lays out (a card drawn outside its own bounds,
  other than the shared shadow, is not found).
- UI that **takes no clicks** (a tooltip's body) is wrapped in `meninx_web::no_input`; a layer
  that takes none (the drag ghost) goes through `meninx_web::web_layer_no_input`. Composited
  (plan ②) they get no hole, so the page under them keeps its clicks; with plan ① they still
  get one (to be seen). `view::tip` / `tip_el`, the rail's and the notification centre's
  tooltips do it; a new `tooltip(..)` must too (the overlay check reports a tooltip with a
  hole).
- A **layer over the whole window** (a menu at a point, a panel, a ghost) goes into the stacks
  of `chrome.rs` through `over_page`. Its visible parts must be boxes of their own (a styled
  `container`, a `button`): a background drawn by a box much larger than its only child, or by a
  row / column / stack, is not seen as visible.
- A **dialog** (anything with the dimmed backdrop) is made with `crate::browser::dialog`; do not
  build a backdrop by hand (`style::backdrop` is used only there).
- A floating card uses `style::modal_card` (or its shadow): plan ①'s holes grow by that
  shadow only; plan ②'s input holes stay `INPUT_INSET` inside the card, so a card needs an
  opaque inside at least that far in (every card has padding of 4 px or more).
- New overlays and layers get a line in `script_overlays.rs` (`Ov`, opened over the page); the
  tooltip sweep there covers new buttons above the page by itself.
- An invisible input area that may lie over a page (a frameless window's resize grip) is
  `meninx_web::grip_over_web`: its exact rectangle becomes a hole (no shadow), so the press
  reaches the app window.

## Overlay check (`MENINX_APP_SCRIPT_ONLY=overlays`, also at the end of `windowed`)

With the composited UI (plan ②, the default) the check needs no probe colour: iced's screenshot
is compared with the applied holes and the passive rectangles (`meninx_web::check_composited`):
every hole lies under opaque UI, every opaque pixel of UI that takes clicks over the page lies in
a hole (within `INPUT_INSET` + 1 px), tooltips and the drag ghost have no hole but a passive
rectangle. The rest of this section is plan ①'s check (`MENINX_BROWSER_COMPOSITE=0`).

With `MENINX_BROWSER_WINDOWED=1` and a windowed page shown, `script_overlays.rs` turns on the
probe colour (`meninx_web::set_probe_color`: the page's widget paints magenta in iced, under the
browser window, drawn in a layer of its own: iced draws a shader, here a stale snapshot, over
quads of the same layer), closes the tab's docked DevTools, opens each menu layer, pop-over
(open items, DevTools `▾`, the Changes branch picker, the session sort), the drag ghost, a
toast, the notification
centre and the server menu (the last two with the session list hidden and the page widened to
the left, so they reach it), and pins the cursor (inside the app, `hover_pin`; no OS input) on
50 points along the rows above the page for their tooltips. After each it takes iced's screenshot
and compares it with the holes applied to the browser window (`meninx_web::applied_holes`,
`check_probe`): every non-magenta pixel over the page is UI and must lie in a hole (else the
browser window hides it), no hole may reach more than 16 px past the UI in it, and the steps that
must reach the page did. iced's screenshot needs no screen capture, so other windows do not
matter.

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
  Detail-window shots (`script_detail_window.rs` `PStep::Shot`) composite the detail window's
  own browser windows.
- **Covered windows paint**: Chromium's native window occlusion tracking marks a browser whose
  top-level window is covered as hidden and stops painting it (the first composite of a covered
  app showed a blank page). With windowed browsers (and in the app script) the app starts CEF
  with `RuntimeSettings::paint_when_covered` (`--disable-features=CalculateNativeWinOcclusion`,
  `main.rs`): pages keep painting while the person works in another program, as off-screen pages
  always did. That matters in normal use: agents read, drive and capture tabs then, and with
  occlusion tracking a covered page is `document.visibilityState == "hidden"`, gets no animation
  frames and a CDP screenshot of it took about 30 s (`windowed-input` with
  `MENINX_BROWSER_OCCLUSION=1`, which keeps Chromium's tracking, to compare).
- `MENINX_APP_SCRIPT_ONLY=windowed MENINX_BROWSER_WINDOWED=1` (`script_windowed.rs`) checks on
  composites (`w_*.png`): the page fills its widget's rectangle (±1 px), fixture colours at
  known points, the item menu / open-items pop-over / toast are holes showing the app's pixels,
  a dialog freezes it (plan ①: no shown page, the pane darker) or leaves it live, shown and
  disabled (plan ②, `ExpectBlocked`), another page hides it, the second tab, a resize, DevTools. It
  also proves independence: `meninx_web::testing::cover_window_for_test` opens a plain topmost
  window (another "program", magenta, never activated, no input) over the page and the UI left
  of it; the screen copy (`win_01b_covered_screen.png`) shows it, the composite is equal to the
  one before (no pixel of the page differs); then the app window is moved partly off screen
  (`window::move_to`) and the composite is again equal. Before its first capture it waits until
  the page's window itself shows the fixture (the page text can be read over CDP a moment before
  its first frame reaches the window).
- **Detail window** (`script_windowed.rs` `detail_steps`, in `windowed` after its own checks and
  alone as `MENINX_APP_SCRIPT_ONLY=windowed-detail`): 새 창으로 분리 makes the first tab's browser
  window a child of the detail window (`WindowedState::parent`, read from the OS), placed over its
  widget, fixture colours in the detail window's composite, none in the app window's; F12 posted
  to the page reaches the app through the detail window (its docked DevTools close); the item
  menu in the detail window is a hole there; the definition picker (a dialog of the detail
  window) freezes it into its dimmed snapshot; the detail toggle closes the window and the page
  is back in the app window, hidden, its browser alive (`N page(s) moved to the app window` in
  `script.log`), shown again in the reopened window; 앱으로 합치기 puts it back into the app
  window. The script ends by quitting with the page in the detail window (`QuitApp`, the app's
  own `ExitApp`); the run script reports how long the process took to end after `DONE`.
- **Input** (`script_windowed_input.rs`, in `windowed` after its own checks and alone as
  `MENINX_APP_SCRIPT_ONLY=windowed-input`; no OS input): the page takes the keys
  (`WebView::set_focus`): the terminal loses its focus, `pc.win.active` stays what the OS says; a
  keyboard activation (`WM_ACTIVATE` `WA_ACTIVE` sent to the app window, the activation itself
  does not change) gives the keys back to the page, a click activation (`WA_CLICKACTIVE`) does
  not; right after the terminal had the keys, a composition set in the page window's own IME
  context (`ImmSetCompositionStringW`, then completed) reaches the page's input once
  (`input insertText 한`); an injected click on the terminal takes the keys back from the page
  (the app window has the OS focus, the terminal iced's); F12 in the page opens and closes its
  DevTools (the page takes the focus back from the DevTools just opened before the second F12:
  Chromium drops a key posted to a page window that lost the focus); the mouse's back
  / forward buttons (`WM_XBUTTONDOWN` / `UP` posted to the page's input window) go back and
  forward through `location.hash`; Ctrl+wheel (`WM_MOUSEWHEEL` with `MK_CONTROL` posted there)
  zooms in and back (`devicePixelRatio`; skipped, logged, when another program's window is over
  the page's middle: Chromium hands a wheel message to the window under its point); a file
  dropped on the page, HTML5 drag and drop between two elements and a selection drag, through
  DevTools (`Input.setInterceptDrags`, `Input.dispatchMouseEvent` for the drag start in the page,
  `Input.dispatchDragEvent` for enter / over / drop: no OS drag); the page's window is an OLE drop
  target (`OleDropTargetInterface`, drags from other programs); with a test window over the whole
  app the page is `visible` and gets animation frames, and a CDP screenshot answers.
- **Robust runs**: a run that starts minimized (seen once while the person was away) restores its
  own window (`window::minimize(id, false)`, no input), else every screenshot is 237x39; the
  app script's checks of things the shell applies (`app.json`, the language, the close dialog)
  save / wait as the shell would (script steps call `ServerApp::update` directly).
- **Running it**: give the test repos to the script (`MENINX_APP_TEST_REPO` / `_REPO2` naming
  folders that do not exist yet: `ensure_repo` adds the phase 2 fixtures only to a repo it
  creates), and pass `MENINX_GH` etc. without mangling non-ASCII paths (a UTF-8 `.ps1` without a
  BOM read by Windows PowerShell 5.1 does: resolve paths from `$PSScriptRoot`).
- **DevTools** (`script_windowed.rs` `devtools_steps`, in `windowed` after the detail window
  checks and alone as `MENINX_APP_SCRIPT_ONLY=windowed-devtools`): the first tab's DevTools
  opened and closed three times, then below, right, in a window of their own (kept 3 s: no
  GPU-process crash), back below, closed with their window's close button; with the page in
  the detail window: docked there, into their own window and back, the detail window closed
  (page and DevTools hidden in the app window) and reopened, merged. Each step waits until
  the DevTools' browser window is a child of the expected window as the OS has it (`WStep::
  DevToolsIn`: the app window, the detail window, the DevTools window), shown or hidden, the
  page's browser alive, and, when shown, painted (many colours in a `PrintWindow` of their
  own window, `meninx_web::testing::capture_windowed_view`); composites show the page beside
  them (`ExpectPages` counts pages, not DevTools: the log names each composited window
  `page` or `DevTools`). The run ends by quitting with the page in the detail window and the
  DevTools in their own window (both move to the app window first).
- **Creation flash** (`MENINX_APP_SCRIPT_ONLY=windowed-create`, also in `windowed`; no OS input,
  no capture): `meninx_web::testing::record_windowed_states` puts a `WH_CALLWNDPROCRET` hook on
  CEF's UI thread that reads every browser window's state from the OS (`IsWindowVisible`, its
  rectangle in the parent, its region) right after each `WM_WINDOWPOSCHANGED` / `WM_SHOWWINDOW`
  / `WM_MOVE` / `WM_SIZE`, and records each placement the app asks for (`windowed_win::place`).
  Steps: two new tabs, a new tab under a dialog, DevTools docked and in their own window, the
  page in the detail window with a new tab and DevTools there, back. `windowed_flash_report`
  then counts the states where a window was on screen (visible, a non-empty region, inside the
  parent's client area) anywhere the app had not placed it, and at (0, 0) in particular: both
  must be 0. A one-frame flash a composite capture could miss is a recorded state here.
- **Scrolling** (`MENINX_APP_SCRIPT_ONLY=scroll`, windowed or off-screen by
  `MENINX_BROWSER_WINDOWED`; `script_scroll.rs`): a long page (400 sections, tables, shadows, a
  sticky header) scrolled by CDP wheel events (one every 16 ms, 100 px) and by `scrollBy` in
  every animation frame, 3 s each, also with the app window redrawing every frame (`+redraw`,
  `testing::force_redraws`); logs `requestAnimationFrame` intervals and missed frames,
  Chromium's frame trace (`Tracing`: `PipelineReporter` states, `DroppedFrame`), CDP
  `Performance.getMetrics` deltas and the app's work meanwhile (`testing::windowed_counters`:
  page widget draws, placement tasks, `SetWindowPos` / `SetWindowRgn` / `ShowWindow`). Results
  in "Checked", "Scrolling".
- **Manual checks** stay manual: `MENINX_APP_SCRIPT_ONLY=windowed-manual MENINX_BROWSER_WINDOWED=1`
  opens `script_windowed_manual.html` in a windowed tab and waits up to 30 minutes. A person
  does what the page lists with the real mouse and keyboard (drag and drop between elements and
  from Explorer, `<select>`, the context menu, the file chooser, alert / confirm / prompt, Korean
  IME, Ctrl+P in the page), then presses Done; the script logs the page's event log
  (`browser call 2 answer: ...` in `script.log`). Run it after a stage that touches input,
  focus, placement or the window tree, and compare the log with the list under Checked. Since
  stage 7 the page also covers DevTools (their ⋮ dock-side items, typing in their console, the
  element picker), the app's menus / pop-overs / dialogs over the page, selection, clipboard,
  scrolling and Ctrl+wheel, the mouse's back / forward buttons, `target=_blank` and
  `window.open`, focus with Alt+Tab, a drag out of the page, and the detail window; what the page
  cannot see is reported with its worked / problem buttons (`check <name>: ok|PROBLEM`).

## Trial use checklist (시범 사용 확인 목록)

Stage 7: use the windowed mode for real work for one to two weeks (Settings -> 이 PC -> 브라우저
방식 -> 창 모드, restart) and collect problems. Everything here needs the real mouse and keyboard
(no script can check it: the scripts never send OS input). Note for each problem: what was done,
the page, the window (app / detail / DevTools window), whether a dialog or menu was open, and
`meninx.log` lines around it; then check whether it also happens with 기존 방식 (off-screen).

- **Daily pages**
  - ITSM pages: log in, lists, forms, field item drag (the reason for the mode), `<select>`,
    date pickers, file attachments (file chooser and a file dragged from Explorer), downloads.
  - A dev server (`localhost`): hot reload, its error overlay, `alert` / `confirm`, the page's
    own context menu, a new window or `target=_blank` link (a new tab beside it).
  - Agent browser control (`meninx_browser_open` / `act` / `read` / `screenshot`): while the page
    is shown, hidden behind another tab, with the app behind another program, and while you type
    in the page yourself; the agent does not take the keys from the terminal.
- **Input**
  - Drag and drop inside a page, between pages, from Explorer into a page, from a page out to
    another program.
  - Korean IME in page inputs: composition, the candidate window's place, switching 한/영, then
    typing in the app's own inputs (terminal, composer, search) right after. A lag: run with
    `MENINX_IME_TRACE=1` and keep the `ime-trace` lines around it (Open, Korean IME lag).
  - Clipboard: copy / paste both ways between the page, the app and other programs.
  - Mouse back / forward buttons, wheel and Ctrl+wheel zoom, text selection by dragging.
- **Focus and shortcuts**
  - Ctrl+P, Ctrl+Shift+F, F12 with the page focused (go to the app, not the page).
  - Click page -> terminal -> page; Alt+Tab away and back (the keys return to where they were);
    the terminal's cursor (hollow while the page has the keys).
- **UI over the page**
  - Every menu, pop-over, tooltip, toast and the notification centre over the page: fully
    visible, nothing behind the page; a card's shadow shows the app's background (known, see
    Open).
  - Dialogs (quick open, new session, settings dialogs): the page freezes into a dimmed picture,
    comes back live when the dialog closes; no flicker, no blank pane.
- **Windows**
  - 새 창으로 분리 / 앱으로 합치기 with pages open; closing and reopening the detail window;
    quitting with a page in the detail window.
  - Window resize, maximize, minimize and restore, moving between monitors with different
    scaling: the page stays exactly over its pane.
- **DevTools**
  - Docked below / right, in their own window, in the detail window; the DevTools' own ⋮ menu
    dock-side items (does the app ignore or follow them without breaking?); typing in their
    console; the element picker; closing them with F12 and with their window's close button.
- **Stability**
  - Long sessions with many tabs; CEF GPU-process exits (`exit_code=` in the log), a crash or a
    hang at quit.
- **Settings**: switching 브라우저 방식 back to 기존 방식 and restarting gives the off-screen
  browser again; with `MENINX_BROWSER_WINDOWED` set the section says it is fixed.

`MENINX_APP_SCRIPT_ONLY=windowed-manual MENINX_BROWSER_WINDOWED=1` opens a page with most of
these as numbered steps (the event log answers what happened).

## Checked

Automated (`MENINX_APP_SCRIPT_ONLY=windowed MENINX_BROWSER_WINDOWED=1`, composite captures
`w_*.png` since stage 2, real-window captures `win_*.png` before; no OS input), 2026-12-02 on
Windows 11, scale 150 %, the app window behind the person's own windows:

- the windowed script: 56 checks, three runs in a row, all pass (composite equal with a window
  over the app and with the app partly off screen); after stages 1 and 3 were merged in (the
  overlay check and the stress checks run in it): 214 checks, three runs in a row, all pass;
- the whole app script (English + `ko_*`) with `MENINX_BROWSER_WINDOWED=1`: 538 passed, 11
  failed; every one of the 11 also fails off-screen in the same build (a browser tab is not
  restored after the app reopens and not drawn in the detail window: 4 + 2; the footer hidden
  on History / Changes: 2; one file-open timeout; the Markdown preview's inline script blocked
  by its CSP; the repos page base refs). The widget re-open race (Open) failed 7 checks in one
  of the two complete full windowed runs. After merging stages 1 and 3: windowed 536 / 13,
  off-screen 538 / 11, the same 11 plus `settings error shown` and one stash timeout, which also
  failed off-screen in an earlier run (timing, not the windowed browser);
- `osc52`, `servers`, `secrets`, `newrepos`, `browser` (49) with `MENINX_BROWSER_WINDOWED=1`:
  all pass;
- stage 4 (detail window), 2026-12-02, same PC, the screen locked during the runs:
  `windowed-detail` 65 checks pass; `windowed` (its checks, the detail window checks, the overlay
  check, quitting with the page in the detail window) three runs in a row, 266 pass and 1 fails
  each time: the screen copy `win_01b_covered_screen` (`ExpectRealCover`) showed the lock screen,
  not the app (a screen copy, not the composites the other checks read); the app ended within
  0.5 s of `DONE` with the page in the detail window. The whole app script: 544 passed, 5 failed
  both windowed and off-screen; the 6 failures of a browser tab missing after the reopen and in
  the detail window are gone (the script now opens the page again: tabs are not kept across a
  restart), the 5 left are of the 11 above (the footer on History / Changes: 2, the file-open
  timeout, the Markdown preview's CSP, the repos page base refs);
- stage 6 (DevTools), 2026-12-02, same PC: `windowed-devtools` 97 checks pass (three runs
  before the last change, two after); the inspector front end in a windowed view
  (`MENINX_DEVTOOLS_NATIVE=0`, fallback) passes the same 96 checks of that time; CEF's GPU
  process exits only the usual ~3 times per run at start, no crash loop with CEF's DevTools
  open (kept 3 s in their own window); quitting with the page in the detail window and the
  DevTools in their own window: both move to the app window, the app ends within 0.4 s of
  `DONE`, `CEF shut down left=0`. `windowed` 349 pass, 1 fails (the screen copy
  `win_01b_covered_screen`, as before); `windowed-detail` 65 pass; `browser` 49 pass windowed
  and off-screen; the whole app script 544 passed / 5 failed both windowed and off-screen
  (the same 5 as stage 4). Found on the way and fixed: a DevTools window still drawing while its
  DevTools moved out drew the app window's content and host (the app's page vanished); CEF
  showing its DevTools window over a dialog; the script's Korean pass leaving the
  stop-server question open for the rest of the run (`CloseModal` now also closes the app's
  own dialog), under which windowed pages froze. One off-screen `browser` run ended right
  after F12 (no log, not reproduced in five more runs);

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
  (`12_stress_settled` … `14_stress_modal_closed` in `script.log`). Since stage 2 the capture
  is the composite of a `Shot` (`w_12_stress_settled.png` …), taken with the test window over
  the app: the screen copies it used before showed the person's own window in front of the app
  (three failed checks on the maintainer's PC).

Stage 5 (focus and input), 2026-12-02, same PC, the app window behind the person's own windows
(never the foreground window: no `Focused` / `Unfocused` from iced in these runs):

- `windowed-input`: 65 checks pass (Ctrl+wheel posted and checked in one run, skipped in the
  others: another program's window was over the page's middle); `windowed` (with it): 322 pass,
  1 fails (the screen copy `ExpectRealCover`, as in stage 4); `windowed-detail`: 65 pass;
- `widget` windowed: 46 checks pass in each of 3 runs (before the `Origin` fix 4 of 4 runs failed
  7 checks with the 403);
- the whole app script: windowed 544 passed, 5 failed (the 5 of stage 4), off-screen 545 / 4
  (the same minus the repos page base refs, a timing check);
- with `MENINX_BROWSER_OCCLUSION=1` (Chromium's occlusion tracking kept) the covered-app check
  fails: the page is `hidden` with 0 animation frames;
- `browser`: see Open, "DevTools crash" (fixed).

Stage 7 (browser mode setting), 2026-12-03, same PC:

- `browser-mode`: 16 checks with `MENINX_BROWSER_WINDOWED=1` on a fresh data dir, 17 in each run
  of two sequences on one data dir: no variable (off-screen by default, 창 모드 picked: saved,
  restart note, a new tab still off-screen) -> no variable again (windowed in effect, as saved)
  -> `=1` over a saved 기존 방식 (windowed, pick ignored); and a saved 창 모드 under `=0`
  (off-screen). All pass;
- `browser` 57 / 57 windowed and off-screen; `windowed` 405 / 1 (the screen copy, as before);
  the whole app script 552 / 5 windowed and off-screen (the same 5 as stage 4); clippy clean.

Trial fixes, 2026-12-03, same PC (scale 150 %, 59.9 Hz display):

- **Creation flash**: `windowed-create` before the fix: 63 recorded states with a browser window
  visible at (0, 0) before its placement (each new tab, DevTools window and detail-window page,
  ~50 ms each: CEF moves it to (0, 0) and shows it while creating it; creating it outside the
  client area did not help, CEF ignores the position). After (the held windows, "CEF shows
  windows itself"): 0 of 195 states in 9 windows, 24 shows by CEF turned into nothing;
  `windowed` 437 / 1 (the screen copy, as before; 438 / 0 in the run before), `browser` 57 / 57
  windowed and off-screen.
- **Scrolling** (`scroll`, three rounds each; 3 s per measurement, 180 frames expected):

  | | rAF missed (wheel / scrollBy) | trace `STATE_DROPPED` (wheel / scrollBy) |
  |---|---|---|
  | windowed | 0–3 / 0–2 | 1–5 / 1–4 |
  | windowed, app redrawing ~50/s | 0–1 / 0–3 | 1–2 / 1–4 |
  | off-screen | 0–1 / 0 | 1–2 / 0 |
  | Edge 158, same page, no app (`analysis/edge-scroll.ps1` of the session) | 0 / 0 | 0–1 / 0–1 |

  While scrolling, the app made no `SetWindowPos` / `SetWindowRgn` / `ShowWindow` and posted
  no placement task (a frame that asks what was already asked posts nothing); iced drawing
  the window ~50 times per second instead of ~19 changed nothing. CEF's
  `windowless_rendering_enabled` off for windowed runs changed nothing either (tried, not
  kept). The page's main thread is as smooth in every mode; Chromium's compositor drops about
  1 % more frames in a windowed CEF page than off-screen or in Edge, within the run-to-run
  spread on this PC (other builds were running). No cause in the app was found; a visible
  stutter that remains would come from Chromium's own windowed presentation (display vsync
  and DirectComposition) rather than from placement, regions or app redraws.

Overlay check, 2026-12-02, same PC (iced screenshots, no OS input):

- `MENINX_APP_SCRIPT_ONLY=overlays`: 152 checks pass: item, session, Changes and server menus,
  the drag ghost, a toast, the notification centre, the open items / DevTools `▾` / branch / sort
  pop-overs, 50 hover points (11 of them showed a tooltip over the page); no UI pixel over the
  page outside a hole, no hole more than 16 px past its UI;
- with the overlay wrapping (`WindowedHost::overlay`) and the layer marking (`over_page`) taken
  out for a run, 20 checks fail: every menu, pop-over and layer that reaches the page and the 11
  tooltips;
- `MENINX_APP_SCRIPT_ONLY=windowed` (its checks, then the overlay check): 163 pass.

Manual (`MENINX_APP_SCRIPT_ONLY=windowed-manual`: the page `script_windowed_manual.html` logs
every event; a person uses the real mouse and keyboard, then presses Done), 2026-12-02, same PC:

- HTML5 drag and drop between elements (`dragstart` / `drop` / `dragend`, `dropEffect=copy`)
  and reordering a list;
- a file dragged from Explorer: the drop zone highlights on `dragover`, `drop` gets the file
  (name and size);
- `<select>` pop-up, file chooser, `alert` / `confirm` / `prompt`, the context menu (the
  person's report; the page logs only the event);
- Korean IME: composition per syllable, value `한글 입력 완료`; the candidate window in place
  (the person's report). Since 2026-12-03 step 5 also logs every key and composition event of
  its box with a time (button `ime events`): typing slowly, right after the terminal, and with
  한/영 switches;
- Ctrl+P with the page focused: the page saw only the Ctrl key down, not P (the app took it).

## Plan ②: composited UI (default with windowed browsers; `MENINX_BROWSER_COMPOSITE=0`: plan ①)

Goal: everything iced draws over a page (menus, pop-overs, tooltips, toasts, the drag ghost, a
dialog's backdrop, their shadows and rounded corners) blends over the live page per pixel, as
in Chrome. Plan ①'s holes (`SetWindowRgn`) only switch pixels on or off, so they cannot.

### How powered_ide does it (Electron, read only)

`D:\repository\powered_ide`, `src/main/nativeOverlays.ts`: pages are `WebContentsView`s; a
second, transparent `WebContentsView` (a same-origin `about:blank` popup document the main
renderer opened) is added above them (`addChildView` again after every layout). The app's portals
(Mantine menus, tooltips, popovers, modals, notifications) render into that document while React
state stays in the main renderer. Main clips the overlay view to the bounding box of the visible
surfaces (a `View` named `clip`, the inner view offset by minus the box), and a
`before-mouse-event` hook forwards a click inside the box but off every surface to the view
underneath (`sendInputEvent`). Limits written there: in those gaps only clicks are forwarded
(no drag selection, arrow cursor), a false `mouseLeave` on the host had to be suppressed, outside
clicks on pages are synthesised for the overlay. The resize border is the OS's (`thickFrame`),
outside the client area, so pages at the client edge never block it. Its idea in our terms:
a transparent surface with the overlays, kept above the pages, input split by geometry.

### Candidates

| | (a) a transparent window with the overlays | (b) all of iced on a transparent surface, pages under it as separate windows | (c) one DirectComposition visual over the child windows (prototype) |
|---|---|---|---|
| What | a layered / DComp popup window owned by the app window, drawing only iced's overlay layer | iced's window transparent (DComp, premultiplied), browsers in another window beneath (iced's window owned by it) | iced keeps its window; its swapchain is a DComp visual whose target is **topmost**, i.e. above the window's own child windows (the browser windows); the page widget writes transparent pixels |
| Build cost | large: iced has one surface per window, so the overlays must be drawn by a second iced window with a widget tree split from the first (state, events, focus, layout per overlay), or iced patched to render its overlay layer elsewhere | large: two top-level windows per app window (main, detail), kept in step on move / resize / maximise / snap / minimise / DPI change, z-order, taskbar, Alt+Tab | small: wgpu-hal one line (`third_party/wgpu-hal`, `CreateTargetForHwnd(hwnd, topmost)`), wgpu chooses the visual (`WGPU_DX12_PRESENTATION_SYSTEM=Visual`), iced picks premultiplied alpha itself, a clear pipeline in `gpu.rs`, holes become input-only |
| Risk | a window's events and focus in two places; overlay position lags the main window by a frame while moving | moving two windows lags (one paints after the other); click-through needs `WS_EX_TRANSPARENT` toggling or `HTTRANSPARENT` (same thread only: CEF's windows run on CEF's UI thread) | a patched dependency until upstream (or iced) lets the app choose the target; RenderDoc does not see DComp swapchains; the GDI surface under a hole is never shown only while the holes stay inside opaque UI (see below) |
| Input | the overlay window takes clicks on its surfaces; gaps need forwarding (as powered_ide) or a per-frame region | region / transparency of the top window; gaps fall through only with a layered window or a region | unchanged: the OS routes by the browser windows' regions; holes are now only where the UI is opaque (card minus 3 px), so a click beside a card, on its shadow, goes to the page |
| Focus, IME | the overlay window activates or must refuse activation (`WS_EX_NOACTIVATE`), typing in an overlay's input (address field of "+ 새로 열기") needs the focus moved there | as today for the pages; iced's window is a separate top-level: activation ping-pong between the two | unchanged (same windows, same focus code) |
| DPI | second window per monitor, same scale | two windows, may straddle monitors | unchanged |
| Move, resize, maximise, snap | overlay window follows (one frame late) | both windows follow; snap / maximise apply to one of them | unchanged: one window, DWM composes visual and children together |
| Detail window | a second overlay window | a second pair | the same, per window (each window has its own surface) |
| Performance | one more swapchain, partial redraws | one more top-level surface | the same swapchain; DWM composes one more visual (no copies); per-frame region changes as today |
| Dialogs | backdrop in the overlay window: page live under it | page live under it | page could stay live under the backdrop (input: the page's region emptied or the window disabled); the prototype keeps the freeze |

Others looked at: `Windows.UI.Composition` with CEF's own visual (CEF's windowed browser is an
HWND; hosting it in a visual tree is the same airspace problem); DComp visuals for both (CEF
off-screen rendering into a shared texture is what the off-screen mode already is; plan ② only
matters for windowed browsers); a layered window over the whole app (`UpdateLayeredWindow` needs
a CPU copy of every frame).

**Recommended: (c).** It changes neither the window structure nor input, focus, DPI, moving or
the detail window; everything iced draws over a page gets real per-pixel alpha.

### How it works

- **Start** (`meninx_web::set_composite`, `composite.rs`, called in `main.rs` right after
  `set_windowed`, before CEF or iced start a thread): with windowed browsers on Windows it is on
  unless `MENINX_BROWSER_COMPOSITE=0`, `WGPU_BACKEND` names another backend than DX12, or the
  start-up check fails. The check (`win::probe`; 0.3 s on the test PC, on the main thread
  before CEF and the window start) builds what wgpu will build, on a hidden popup window of its
  own: a D3D11 device, `CreateSwapChainForComposition` with
  `DXGI_ALPHA_MODE_PREMULTIPLIED`, `DCompositionCreateDevice`, `CreateTargetForHwnd(hwnd,
  topmost)`, a visual with the swapchain as content, `Commit`. Those are the calls that fail on a
  PC that cannot (no DirectComposition, a driver without composition swapchains); the surface's
  alpha modes would not tell (wgpu offers `PreMultiplied` for every visual surface, the failure
  comes at `configure`, too late to choose). On success it sets `WGPU_BACKEND=dx12` (when unset),
  `WGPU_DX12_PRESENTATION_SYSTEM=Visual` and `WGPU_DX12_DCOMP_TOPMOST=1`; wgpu then makes the
  swapchain from a DirectComposition visual and the patched wgpu-hal
  (`third_party/wgpu-hal/MENINX_PATCHES.md`) creates its target topmost: the visual is composed
  above the window's child windows. iced chooses `CompositeAlphaMode::PreMultiplied` itself.
- **Log** (`meninx.log`): `composited UI over windowed pages (plan ②)` with `why`, `remote`
  (a remote desktop session: composition works there too, the line says so for reports) and the
  check's `ms`; or the warning `composited UI off: windowed pages use holes (plan ①), dialogs
  freeze them` with `why` (`MENINX_BROWSER_COMPOSITE=0`, `WGPU_BACKEND=...`, or the failed call
  and its error). `MENINX_BROWSER_COMPOSITE_TEST_FAIL=1` makes the check fail (tests of the
  fallback). `meninx_web::composite()` / `composite_status()` answer at run time.
- **Pixels** (`gpu.rs`): a live windowed page's widget draws the `clear` pipeline over its
  rectangle: colour 0 and the alpha of the blend constant, no blending. Live: alpha 0, the
  browser window shows; iced draws overlays in later layers, blending over the transparent pixels,
  so the visual holds premultiplied colour and DWM blends the card, its shadow and its
  anti-aliased corners over the page. Under a dialog or `dimmed`: alpha `1 - dim` (dim 0.45:
  the page at 45 %, as an off-screen page's dimmed frame), the dialog's backdrop blends over it.
- **Input holes** (`windowed.rs`, `composite::input_hole`): see "UI over pages". Tooltips
  (`no_input`) and the drag ghost (`web_layer_no_input`) get none; their rectangles are kept as
  `passive` (`AppliedView::passive`) for the checks. The resize grips keep their exact
  rectangle (input only, `grip_over_web`).
- **Dialogs** (`gpu.rs` `prepare`, `windowed.rs` `Target::Visible { input }`): under a dialog the
  page stays shown, its window disabled (`EnableWindow(false)` on CEF's UI thread, focus moved to
  the app window first); enabled again when the dialog goes. See "How it works", Dialogs.
- **Other pages** (Settings, Profiles, ... drawn opaque over the work page, which stays
  mounted and `dimmed`): not a dialog. The page view (`view.rs`) is wrapped in
  `meninx_web::hiding_web`; a windowed view it covers whole hides (`Target::Hidden`, or the
  empty-region ghost while an agent uses it) instead of staying live and disabled under opaque
  UI, where nobody sees it. Found by the full script: without it the page kept painting under
  the profiles page and the app's answers there came 2-3 s later (a profile save took 5.3 s
  instead of 2.5 s, past the script's 5 s). Checked by `windowed` (`w_06b_other_page`: no page
  shown). Plan ①: unchanged (the dimmed widget freezes and hides it).
- **Windows**: the same in every window iced draws (the app window, the detail window, a
  DevTools window: each has its own surface and `WindowedHost`); docked DevTools are windowed
  browsers like pages.
- **Plan ①** stays whole for the fallback: shadow-sized holes, the freeze under dialogs, the
  probe-colour overlay check.

### Checking it

iced's screenshot has no browser windows, and a screen copy shows whatever is on top of the app.
`meninx_web::testing::capture_composed` takes a window as DWM composes it through
Windows.Graphics.Capture (`testing_wgc.rs`): the browser windows and the visual over them, also
while another window covers the app, nothing of other windows, no capture border. (`PrintWindow`
with `PW_RENDERFULLCONTENT` of a browser window also returns DWM's composition of its rectangle,
the app's visual over it included: the script's composites use it as it is where the page
shows, `composite_windowed_pages`.)

- `MENINX_APP_SCRIPT_ONLY=composite` (`script_overlays.rs` `steps_composite_only`) captures the
  page alone, then every kind of UI over it: the tooltips of the buttons above the page, the
  open-items pop-over and "+ 새로 열기", the item / session / side menus, the drag ghost, a toast,
  the Changes branch picker, the DevTools `▾` menu, the notification centre and the server menu
  (page widened), a dialog (QuickOpen) over the live page, docked DevTools with the item menu
  over them, the DevTools window, and in the detail window the grips, the item menu and a dialog.
  For each card (input hole): in a band 2-8 px outside, where the page alone is bright, at least
  90 % of the pixels keep 40 % or more of the page's brightness (a shadow darkens, the app's
  background would replace); the card's middle is the card; a click on it goes to the app, one 5
  px beside it to the page (`testing::page_takes_click`: window rectangle, region and enabled
  state, as the OS routes it). For UI without input (tooltips, the ghost): the same band, and a
  click on it goes to the page under it. Dialogs: the page's window shown and disabled, five
  points over the page go to the app, the page shows dimmed (8-45 % of its brightness) under the
  backdrop, and a page painted green over CDP while the dialog is up shows green (live). The
  DevTools window: its composed capture equals the DevTools' own picture. Run once more with
  `MENINX_BROWSER_COMPOSITE=0` for the "before" pictures (`cmp_*.png`).
- `overlays` (also in `windowed`) checks iced's screenshot against the applied holes without the
  probe colour (`check_composited`): every hole lies under opaque UI (else the window's own
  surface would show), every opaque UI pixel over the page that takes clicks is in a hole within
  `INPUT_INSET` + 1 px, tooltips and the ghost have no hole. With plan ① the probe-colour check.
- `windowed`: `ExpectBlocked` (under a dialog: the pages shown and disabled; plan ①: none shown),
  `CheckFrozen` (plan ②: shown, disabled, not frozen, dimmed in the composite), DevTools under
  a dialog shown and disabled.

Results of the prototype (2026-12-03, release build, 150 % scale, Windows 11): 39 checks passed
with composition, 15 failed without it (the page did not show beside any card); the surface
offers `[Auto, Inherit, Opaque, PreMultiplied]`; before the instance patch it stayed `Opaque`;
without `grip_over_web` the detail window's grips went to the page.

Results as the default (2026-12-03, same PC):

- `composite`: 86 passed, 0 failed (21 captures `cmp_*.png`: three tooltips, 11 menus and
  pop-overs, the drag ghost, a dialog over the page and over the page painted green meanwhile,
  the dialog closed, the item menu over docked DevTools, the DevTools window, the detail
  window's item menu and dialog). With `MENINX_BROWSER_COMPOSITE=0` (plan ①, "before"): 46
  passed, 35 failed (no page beside any card, under tooltips or the ghost, a frozen page under
  the dialog).
- `overlays` 164 / 0, `windowed` 467 / 0, `browser` 57 / 0 with plan ②; `windowed` with
  `MENINX_BROWSER_COMPOSITE=0` 456 / 0; `overlays` with `MENINX_BROWSER_COMPOSITE_TEST_FAIL=1`
  152 / 0 and the warning with the reason in the log.
- The start-up check took 0.3 s (`ms=302` in the log line).
- The full script: plan ② and plan ① share the failures of this PC's environment (git stash,
  footer, a Markdown preview, a file view; off-screen 7 of them too). The first plan ② runs
  also failed the profile save (5 s limit) because pages stayed live under the other pages
  ("Other pages" above); with `hiding_web` the save took 2.8 s again. A last full run with the
  fix was stopped at 430 s by the PC running out of memory (4 failures there, all of the shared
  kind).
- Scrolling (`scroll`, one run each, 60 Hz): `requestAnimationFrame` missed 0 frames in every
  mode with plan ②, 0-2 of 180 with plan ①; Chromium's `DrawFrame` intervals p95 17.6-18.4 ms
  with plan ② against 30-31 ms with plan ① (16-27 late frames per 3 s); the app's work the same
  (page widget draws, no placement calls while scrolling). Composition costs the page nothing
  measurable; the difference may be the region-less window (plan ① has none here either) or
  run-to-run noise: repeat before relying on it.

### Upstream

Proposed, not sent (no issue or PR was filed): two changes would let `third_party/wgpu-hal` go.

- wgpu: `Dx12BackendOptions::composition_target` (`BelowChildWindows` default,
  `AboveChildWindows`), also from `WGPU_DX12_COMPOSITION_TARGET`, passed to
  `CreateTargetForHwnd`'s `topmost` for `DxgiFromVisual` surfaces (wgpu-types, wgpu-hal
  `instance.rs` / `mod.rs` / `dcomp.rs`).
- iced: build the wgpu instance with `BackendOptions::from_env_or_default()` (`iced_wgpu`
  `window/compositor.rs`), so `WGPU_DX12_*` variables work in iced apps.

Meninx would then set `WGPU_DX12_COMPOSITION_TARGET=above` instead of its own
`WGPU_DX12_DCOMP_TOPMOST=1`. The diffs and issue texts are kept outside the repository (the
session's `analysis/wgpu-upstream-draft.md`).

## Open

- **DevTools**: done in stage 6 (CEF's own, windowed; see above and `docs/browser-devtools.md`).
  Not checked with real input: Chrome's dock-side items in the DevTools' own ⋮ menu, typing
  in their console.
- **Covered app**: done, pages keep painting (Testing, "Covered windows paint"). The cost is
  Chromium's saving for a covered window (no frames while nobody sees it), which off-screen
  browsers never had either.
- **Widget API after a reopen**: fixed. When an agent opened a widget whose tab was already open
  (`MENINX_APP_SCRIPT_ONLY=widget`, "agent open / close"), the reloaded page's API calls reached
  the scheme handler from a new main frame whose URL CEF did not report yet (`frame.url()` and
  the browser's main frame URL empty, no referrer), and the frame-origin check refused them (403;
  4 of 4 windowed runs, 7 failed checks each). The check now takes the request's `Origin` header
  when the frame has no URL yet (`SchemeRequest::requester_origin`; the browser sets that header,
  a page cannot; an opaque `null` origin is refused); 3 of 3 runs then passed (46 checks).
- **DevTools crash**: fixed 2026-12-03 (`docs/browser-devtools.md`, "Closed before created").
  The `browser` script ended without `DONE` right after toggling the docked DevTools (`devtools
  Key`): an access violation in `libcef.dll` at offset `0x2e2d32`, windowed and off screen, from
  stage 4 on, in some builds only. Cause: the script's Dock, Close, Key ran within 5 ms, so the
  first DevTools view was closed before CEF made its browser; `on_after_created` then closed that
  browser inside the callback, which CEF 156 does not survive. Stage 4's diff touches no
  off-screen code (read, not bisected): it most likely only moved the timing. The close now
  runs after the callback (posted). The script's `DevToolsChurn` step (open + close 8 times at
  once) crashed every off-screen run of the unfixed source (6 of 6) and passes with the fix (5
  of 5 windowed, 5 of 5 off-screen).
- **Holes, limits** (plan ①, the fallback): a hole shows iced's pixels, so a card's shadow and
  a translucent overlay (the drag ghost's chip) sit on the app's background, not on the page.
  Layers are read from their layout's shape (see the rules above), which a widget drawing a
  background on a large or many-child box would defeat; the overlay check finds that for the
  overlays it opens.
- **Korean IME lag** (trial use, 2026-12-03: "한글 입력이 한 글자씩 밀림", composition shown or
  committed one key late, windowed mode): not reproduced and no cause found in the app's code.
  Ruled out (How it works, IME): `on_pre_key_event` (composition keys pass), winit's IME switch
  on the app window, the off-screen IME path, focus moves (no message reaches the focused page
  window while it is idle; `reclaim_focus` / `refocus_page` act on clicks and activations only).
  No script can type into the Korean IME: it composes only keys typed into the foreground
  window, and neither key messages posted to the page window nor the thread's TSF keystroke
  manager (`ITfKeystrokeMgr::KeyDown`) reach it (tried; the test runs keep the app behind the
  person's windows); `ImmSetCompositionStringW` gives only the committed text. Next: the person
  runs `windowed-manual` step 5 with `MENINX_IME_TRACE=1` (or the app itself with it) and
  compares the event log (a `compositionupdate` one key behind its `keydown`) and the
  `ime-trace` lines with the same typing in Chrome and with 기존 방식; on Windows 11 also with
  the Microsoft IME's compatibility option (이전 버전의 Microsoft IME 사용), a known cause of
  late Korean composition in other programs.
- **Focus**: done (How it works, Focus). Off-screen pages still ignore the mouse's back /
  forward buttons (windowed ones navigate). The IME keeps working per page (the OS's, in the
  page's window); the app's own IME state is iced's and only matters for the app's inputs.
- **Threads**: done (see Threads). Holes now land a moment after iced drew the frame (posted,
  not waited for): a menu opened over the page can show under it for a few milliseconds; not
  seen in the captures. CEF's GPU process exits (`exit_code=-2147483645`) about three times per
  windowed run, as in the spike's runs before this change; Chromium restarts it.
- **Plan ②** (default): left to do or watch.
  - wgpu-hal stays patched (`third_party/wgpu-hal/MENINX_PATCHES.md`) until wgpu has a topmost
    option and iced reads wgpu's environment; the proposed changes are drafted, not sent.
  - The start-up check costs 0.3 s before the window opens.
  - RenderDoc does not see DirectComposition swapchains (debugging the UI's GPU frames: start
    with `MENINX_BROWSER_COMPOSITE=0`).
  - Remote desktop: logged (`remote=true`), not tested; the check decides as anywhere.
  - Input holes stay `INPUT_INSET` inside a card: a card with less padding than that, or a
    translucent inside, would show the window's own surface (the overlay check reports it).
  - A page under a dialog stays live and keeps painting (by design, as in Chrome).
  - Not checked with real input yet: clicks beside cards and on tooltips reaching the page,
    dialogs over a page, DevTools under a dialog (the trial use list).
- **Resize grips over a page**: fixed. A page reaching an edge of a frameless window (the
  detail window, the app window) took the presses on the 5 px resize grip there (`frame.rs`
  `with_grips`, a plain stack layer, not an overlay nor a `web_layer`): its browser window covers
  the grip. The grips are now `meninx_web::grip_over_web`: their exact rectangle (no shadow) is
  a hole, so the press reaches the app window. That 5 px strip shows the app's pixels, not the
  page (plan ① and ②). Checked by `OStep::Grips` (`overlays`; `composite` in the detail
  window, whose page reaches its right and bottom edges: without the fix both presses went to
  the page).

## Other systems (not started)

- **macOS**: the child is an `NSView` (`WindowInfo.parent_view`), placed with `setFrame:` in the
  window's flipped coordinates; holes would need a mask layer (`CALayer.mask`) or plan ②; CEF's
  UI thread is the main thread there (no cross-thread placement). Unbuilt.
- **Linux**: X11 child windows (`XReparentWindow`, `XShapeCombineRectangles` for holes); under
  Wayland only through XWayland (CEF windowed has no Wayland sub-surfaces), so the app window
  would have to be an X11 window too. Unbuilt.
