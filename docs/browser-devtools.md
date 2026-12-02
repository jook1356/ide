# Browser developer tools

Status: implemented. Every browser tab of the detail area (also a widget's or a preview's) has
개발자 도구 (Chrome DevTools) that open below the page, right of it, or in a window of their own.

Code: `meninx-web/src/inspector.rs` (the front end's socket and its bridge to the page),
`WebView::open_dev_tools_view` (`meninx-web/src/view.rs`), app `meninx-app/src/devtools_ui.rs`
(buttons, menu, split, windows), `DevToolsPrefs` in `ui_state.rs`. Test: app script
`MENINX_APP_SCRIPT_ONLY=browser` (`script_browser.rs`, real CEF; screenshots
`browser_02_devtools_bottom`, `browser_03_devtools_right`, `browser_04_devtools_window`).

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

CEF's own DevTools are not used:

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
