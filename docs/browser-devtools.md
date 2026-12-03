# Browser developer tools

Status: implemented. Every browser tab of the detail area (also a widget's or a preview's) has
개발자 도구 (Chrome DevTools) that open below the page, right of it, or in a window of their own.

Code: `WebView::open_dev_tools_view` (`meninx-web/src/view.rs`; windowed: `show_dev_tools_task`),
`meninx-web/src/inspector.rs` (off screen: the front end's socket and its bridge to the page),
app `meninx-app/src/devtools_ui.rs` (buttons, menu, split, windows), `DevToolsPrefs` in
`ui_state.rs`. Tests: app script `MENINX_APP_SCRIPT_ONLY=browser` (`script_browser.rs`, real CEF,
both kinds; screenshots `browser_02_devtools_bottom`, `browser_03_devtools_right`,
`browser_04_devtools_window`) and, windowed, `MENINX_APP_SCRIPT_ONLY=windowed-devtools`
(`script_windowed.rs`, also part of `windowed`; see below).

## Using them

- `{ }` in a tab's header, or **F12** while the tab is shown: open / close. They open where they
  were used last (`app.json` `devtools.dock`: `bottom` (default), `right`, `window`).
- `▾` beside `{ }`: 아래에 붙이기 / 오른쪽에 붙이기 / 별도 창으로 열기 / 개발자 도구 닫기.
- Docked ones have a strip on top with the same places (⬓ ◨ ⧉) and ✕. The line between page and
  DevTools drags their size; their share of the pane is kept per place (`devtools.bottom`,
  `devtools.right`, 0.15..0.85).
- Moving them (below <-> right <-> window) keeps the same front end: what they show stays.
- A window of their own is an app window titled `개발자 도구 - <tab>`; closing it closes the
  DevTools. Closing the tab closes them wherever they are.
- Links DevTools open (docs, a source's address) become a new tab beside the page.
- The page lets F12 through (`meninx-web` widget) instead of handing it to the page.

## How they work

Two kinds, following the page (`docs/windowed-browser.md`): a windowed page
(`MENINX_BROWSER_WINDOWED=1`) gets CEF's own DevTools in a child window; an off-screen page gets
Chrome's front end in an off-screen view. Both are a `WebView` the app shows with its
`WebViewWidget`, so the app side (buttons, docking, split, windows) is the same.

### Windowed pages: CEF's own DevTools

`open_dev_tools_view` with `ViewOptions::parent_window` makes a windowed view whose browser is
not created with `browser_host_create_browser` but with the page's
`BrowserHost::show_dev_tools(window_info, client, settings)`: the same child-window
`WindowInfo` (`WS_CHILD`, hidden, the view's window as parent) and the view's own client, so
CEF reports the DevTools browser to the view like any of its browsers (`on_after_created`: its
HWND, Chrome runtime style). From there they are a windowed view like a page
(`windowed.rs`): placed over their widget in the render pass, cut out under menus and
tooltips (holes), frozen into a snapshot under a dialog, hidden when not drawn, moved
(`SetParent`) into the window they are drawn in.

- **Docked**: drawn below / right of the page in the app window or the detail window; moving
  the pane into the detail window moves them with it.
- **A window of their own**: the iced DevTools window wraps its content in a `WindowedHost` of
  its own HWND (read when it opens, `DevToolsMsg::Hwnd`); drawn there, the DevTools browser
  window becomes its child. Before such a window closes (moved back docked, their close
  button, the tab closed) its windowed DevTools move to the app window, hidden
  (`release_windowed_pages`, as the detail window does), then the window closes
  (`release_then_close`). Quitting does the same for every DevTools window
  (`release_devtools_windows`, beside the detail window's pages).
- **Threads**: `show_dev_tools` runs on CEF's UI thread (posted, `on_ui`). A page has one CEF
  DevTools at a time: closed and opened again quickly, the old one may still be closing, and
  CEF would only focus it and ignore the new client; the task then tries again every 50 ms
  (5 s at most, `has_dev_tools`).
- **Closing**: closing the view closes the DevTools browser (`close_browser`), like a page.
- **Shown by CEF**: CEF shows its DevTools window by itself (after creating it and later);
  the windowed code hides it again while the app wants it hidden (under a dialog, a hidden
  tab), see `docs/windowed-browser.md` ("CEF shows windows itself").
- **A closing DevTools window draws nothing** (`devtools_closing`) while its DevTools move
  out: it is no longer a DevTools window then, and drawing it as the app window (the
  fallback in `chrome.rs`) placed the app's own pages into it.
- F12 in them is an app shortcut (`set_app_shortcuts`): posted to the window they are in.
- Links they open become a new tab (the view's `on_before_popup`).
- Checked: the GPU-process crash below does not happen with windowed pages (no accelerated
  off-screen view is drawn beside them). The inspector front end still works windowed:
  `MENINX_DEVTOOLS_NATIVE=0` shows it in a windowed view instead (fallback, same checks pass).
- Chrome's own DevTools menu (⋮) has its dock-side items; CEF's DevTools are not docked by
  Chrome, and the app's own `▾` / strip move them. Not checked with real input.

### Closed before created

Opening and closing DevTools quickly (the app script's Dock, Close, Key within 5 ms) closes a
view before CEF made its browser: `close_shared` finds no host and only marks the view
closed. CEF then reports the browser (`on_after_created`) to a closed view, which closes it.
Until 2026-12-03 it closed it right there, inside `OnAfterCreated`: CEF 156 then died with an
access violation in `libcef.dll` (offset `0x2e2d32`, no log line) a moment later, off screen
and windowed alike, whether or not the page's DevTools were opened again meanwhile. Whether
the script's timing hit it changed from build to build. Now `on_after_created` posts the close
to CEF's UI thread (`on_ui_later(0, ..)`, not `on_ui`, which would run it in place), so it
runs after the callback. Windowed DevTools rarely get there: `show_dev_tools_task` sees the
view closed first and creates nothing.

Checked by the `browser` script's step `DevToolsChurn` (open + close 8 times in one step,
then open; twice), 2026-12-03: without the fix every off-screen run crashed there (4 of 4; 2 of
2 more with 2 s between the closes and the next open: opening again is not needed), windowed
runs passed (the view is closed before `show_dev_tools_task` runs). With it 5 of 5 off-screen
and 5 of 5 windowed runs pass (57 checks), and every late browser is closed (`MarkBrowsers` /
`WaitBrowsers`: `meninx_web::live_browsers()` back to the count before).

### Off-screen pages: the inspector front end

CEF's own DevTools are not used here:

- `BrowserHost::show_dev_tools` with a windowless `WindowInfo` (to draw them in the app like a
  page) is refused by CEF 156: "Windowless rendering is not supported for this DevTools window"
  (its DevTools are always Chrome-style native windows).
- The native window it does open (what preview / widget tabs used before) made CEF's GPU process
  crash in a loop next to the app's accelerated off-screen views, until CEF ended the app
  ("GPU process isn't usable. Goodbye.").

Instead the front end Chrome ships (`devtools://devtools/bundled/devtools_app.html`) is loaded in
an ordinary off-screen view and pointed at a WebSocket of this process
(`?ws=127.0.0.1:<port>/<token>`), like a remote-debugging front end. No remote-debugging port is
opened (`RuntimeSettings::remote_debugging_port` stays off):

- The socket listens on 127.0.0.1 on a random port, started on first use.
- Each page gets its own random 128-bit path; the path names the only page it reaches.
- The handshake must come from the front end's origin `devtools://devtools` (a web page's
  `Origin` cannot be that); anything else is refused (403 / 404).

A connection's requests go to the page with `send_dev_tools_message` on CEF's UI thread. Their
ids are renumbered into the id space the agent bridge's `DevTools::call` uses
(`devtools::next_message_id`), so both can talk to the same page at once; a second message
observer of the page (`inspector::Observer`) takes the answers to the front end's ids back to
it (renumbered to the front end's ids) and hands every event to every front end of the page,
leaving the rest to the agent bridge's observer.
