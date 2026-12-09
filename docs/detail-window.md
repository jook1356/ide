# Detail windows (상세 탭을 여러 창으로)

Detail tabs (files, diffs, commits, browser tabs, terminals) can live in OS windows of their own,
like VSCode's editor tabs: each tab is shown either in the app window's detail pane or in one of
any number of detached windows. It started as Hermes Desk's single region window for `detail`
(the table below); the several windows and the drags are Meninx's own.
Code: `crates/meninx-app/src/detail_hosts.rs` (which tab is where, moves, persistence),
`detail_drag.rs` (drags between windows), `detail_window.rs` (opening / closing the windows,
their view), `detail_rail.rs` (a window's tab list), `detail_view.rs` (the pane, the app pane's
열린 항목 pop-over), `view.rs` (the 상세 영역 toggle and its menu), `ui_state.rs` (persisted
state), `crates/meninx-views/src/drop_zone.rs` (where drop targets are drawn),
`crates/meninx-web/src/drag.rs` (OS pointer and ghost window, Windows),
`crates/meninx-web/src/owner.rs` (pin: Win32 owner, macOS child window), script steps in
`script_detail_window.rs`.

## Model

- **The windows are the PC's** (`PcPrefs::frames` in `app.json`, numbered 1, 2, …: hidden and
  pinned flags and the place). They stay open while the selected session or the shown server
  changes: the window is how the person splits the screen, its content is the selected
  session's.
- **Where a tab is** (`detail_hosts.rs`): every server's `ServerApp` keeps which of its tabs are
  in which window (`dwins`): an ordered list of `(owner session, ItemKey)` (`""` for 공용 items)
  and its active tab, per window. A tab in no window is in the app window's pane
  (`Host::Main`). The items themselves (loaded files, diffs, browser views) stay in their
  session's detail area: a window only says where they show. Saved in `servers/<id>/ui.json`
  `detail_windows` (windows kept there by older versions become the PC's once,
  `adopt_frames`, renumbered if another server's has the number); tabs that no longer exist
  leave their window.
- **A 이 세션 tab shows only with its session** (`in_scope`): a window shows the selected
  session's tabs (its folder's area) plus 공용 and 공통 tabs. With none of them it stays open
  and shows the pane as with no tab shown (its tab list with + 새로 열기, which opens tabs in
  this window; tabs can be dropped on it), its title naming the selected session; the same with
  another server shown. The tab menu's window list offers every window. The app
  pane shows the selected session's tabs that are in no window.
- **A window closes** when no session of any server has a tab left in it (`Shell::tidy_frames`,
  after every message: the last tab dragged out or closed), and by 앱으로 합치기, its close
  button, dragging it onto the app window, or 분리 창 모두 앱으로 합치기: every tab in it, of every
  session and server, goes back to the app window; a toast counts those of other sessions
  (`detail-window-closed-others`). A window dragged onto another window takes every tab with
  it (`Pc::frame_merges`, `fold_frame` in every server) and closes.
- **A window asleep** (`Frame::dormant`): a window that has had no tab since the start (its
  tabs were browser, canvas or widget tabs, which a restart does not bring back) is not closed
  but kept asleep: not shown, not listed, its number, place and pin kept. A tab that remembers
  it wakes it at its place: a restored widget tab in its widget's last window
  (`restore_widget_tabs`), a widget's 마지막 위치 기억, a kind's last focused area (below).
  Several tabs remembering the same window go into it, others wake their own, so an A / B
  layout comes back. One still asleep at the next start is forgotten (`Pc::load`); a window
  the person closed is forgotten at once (its tabs then go to their default).
- **The shown tab leaves** (closed, dragged elsewhere, moved to a window): its area shows the
  tab that was just above it in 열린 항목 (else the one below), not nothing
  (`follow_removed_active`, after every update; `area_order` is the list's order). A tab
  opened in the same step stays shown.
- **The app pane folds away** while it has nothing to show (every tab of the session is in a
  window); the terminal takes the room. When its last tab is closed (no window holds the
  session's tabs) it hides itself (`auto_hide_main`); opening a tab or the 상세 영역 toggle shows
  it again. The 열린 항목 badge counts every tab its list shows (terminals, 공용 and 공통 ones
  too: `main_entries`), and the ⠿ grip moves them all.
- **Where new tabs open**: a tab the person opens goes into the window used last
  (`ServerApp::ui_host`, set by the window's activation and by every message of its view,
  `Message::In`) if that is a visible detached window, else the app pane. Opening a tab that is
  already in a window shows it there and focuses that window. Menus and dialogs draw in
  `ui_host`'s window.
- **Tabs not opened from a tab area** (`tab_place.rs`, Settings -> 이 PC -> 새 탭 위치,
  `PcPrefs::tab_place`; kinds: browser, canvas, widget, terminal, 변경 사항/히스토리 = diffs and
  commits):
  - Opened by the person from the side panel (`Opener::Panel`: a diff of 변경 사항, a commit of
    히스토리 via `open_from_panel`, a 스크립트 run's terminal): the kind's rule; it shows and
    takes focus, a hidden area shows again. One already open shows where it is.
  - A terminal that appears in a session's list without this client asking (a widget's
    `term.open`; `uterms_opening` is 0): the terminal rule, like an agent's tab.
  - Opened from another tab (a page's new window, a link in its DevTools, a widget's
    `openBrowser`): into that tab's area (연 탭과 같은 영역에 열기, on by default).
  - Opened by the session's agent (`meninx_browser_open`, `meninx_canvas`, `meninx_widget
    open`) or by a program in its terminal (`$BROWSER`): the kind's rule, among the areas of that
    session (the app pane, its windows): 같은 종류의 탭이 최근에 포커스된 영역 (browser / canvas
    default), 최근에 포커스된 영역, and for widgets 마지막 위치 기억 (default: its window or the app
    pane, kept per widget in `ui.json` `widget_places`; a window that goes takes its entries) or
    위젯 설정값을 따름 (`widget.json` `placement.area`: `window` = a new window, `right` /
    `left` / `bottom` = the app pane for now, none = the first rule). No answer: the app pane.
  - A hidden area (the folded app pane, a hidden window; not an asleep one) is skipped,
    whatever the rule says: the tab goes to the area of the session's most recently focused
    tab that is shown, else the app pane, else the first shown window (`shown_area`). A tab
    shown again (an agent's preview reloaded, a widget opened again) that sits in a hidden
    area moves there (`rehome_hidden`). Only with no area shown does 보이는 영역이 없으면 다시
    보이기 (`reveal_hidden`) show its area again; off, the tab waits there.
  - Focus: whenever the active tab of the window used last changes it is stamped
    (`note_focus`, after every update); the rules take the newest stamp of a live tab. The
    area is also kept per kind (`app.json` `kind_places`): with no live tab of the kind
    (after a restart) 같은 종류의 탭이 최근에 포커스된 영역 uses it (an asleep window wakes).
  - Tabs the person opens in a tab area (its + 새로 열기, its menus, a link in a tab) go into
    that area (the window used last); they have no setting.
  - 창을 앞으로 가져오지 않기 (on): such a tab shows in its area without focusing its window.
    숨긴 영역이면 다시 보이기 (off): a folded pane or hidden window stays so; the tab waits there.
  - Terminals and files are opened by the person only, so they have no setting.
- **Showing things again**: the 상세 영역 toggle in the session header shows everything hidden
  (the app pane and every hidden window), or hides everything when nothing is hidden. Its ▾ menu
  (shown while there are windows) lists the app pane and every window with its tab count and
  shows / hides each, 모두 보이기, and 분리 창 모두 앱으로 합치기. Hiding is the PC's: a hidden window
  stays hidden for every session and server; opening one of its tabs shows it again. A window's
  own close button closes it (above).

## Moving tabs

- **새 창으로 분리**: dragging the dotted grip at the left end of the app pane's header takes
  the app pane's tabs of the selected session along and drops them where it is let go (a new
  window outside the app). The header's window button is gone (`WinMsg::Popout` is still what
  the app script sends).
- **Drag a tab** (a row of 열린 항목 or of a window's list) or a **group heading** (the group's
  tabs; in a window also a session heading): onto another window's area -> it joins that window;
  onto the app window's pane, its 열린 항목 button (it springs the pop-over open after 450 ms), or
  when the pane is folded, near the edge where it would be (a 48 px band between the terminal
  and the side panel, drawn as an accent line only while the pointer is in it) -> it goes back
  to the app pane; onto the desktop -> a new window there; within its own list -> a reorder (as before).
  While dragging, a ghost label follows the pointer and the target shows an accent frame with
  what a drop does.
- **Drag a window by its title bar** onto another window, or onto the app window's pane (its
  folded edge line, its 열린 항목 button): it merges into that one (it has to have moved, so a
  click on the bar never merges). The rest of the app window takes nothing. The merge waits
  250 ms after the drop: the OS ends its move loop after the button comes up, and closing the
  window inside that loop took the app down. Its ⇤ button merges it into the
  app window. While the OS moves it, the pointer is read off the UI thread and the app gets a
  message only when the window under the pointer, the app window's drop zone under it or the
  button changes: a message at every poll
  rebuilt every window's view and made the moving window stutter, most of all across monitors
  of different DPI (the same cause as the old `Moved` subscription).
- **Item menu** (every OS): 새 창으로 옮기기, 앱 창으로 옮기기, N번 창으로 옮기기.
- **How the drag finds its target** (`detail_drag.rs`): on Windows it reads the OS pointer every
  16 ms (`meninx_web::pointer_state`), finds the top window under it (`top_window_at`, skipping
  the ghost and the dragged window), converts the point into that window (`client_origin`) and asks
  that window's drop zones (`meninx_views::zone_at`, recorded where they were last drawn). The
  ghost is an iced window made click-through and topmost (`make_ghost_window`). Esc cancels.
  Elsewhere only in-window pointer events: a drop outside the window it started in makes a new
  window, nothing else crosses windows (`docs/platforms.md`).

## Hermes Desk -> Meninx

| Hermes Desk (powered_ide) | Meninx |
| --- | --- |
| `DetailHeader` "새 창으로 분리" (`IconWindowMaximize`, right end of the header; absent inside the window) | No button (removed, with the pane's hide `»`: the session header's 상세 영역 toggle hides it); the drag grip moves the pane's tabs to a new window (Model above). |
| `openRegion('detail', '상세 · <label>')` | `WinMsg::Popout`: the pane's tabs go into a new window (`new_window`); `sync_detail_window` opens every window that has tabs and is not hidden. |
| Region window = `window.open` drawn by the app renderer, always the selected session's region | One iced window per detached window (`iced::daemon`, `window::open`; `Pc::detail_wins`, each with its number of `PcPrefs::frames`); the shell (`chrome.rs`) draws in it the shown server's `ServerApp::detail_window_view`: `pane(live, Host::Win(n))`, the window's active tab with its tab list. |
| Window title `상세 · <session> — Hermes Desk` (`상세 보기` when idle) | `상세 · <session of its active tab> — Meninx` / `상세 보기 — Meninx` (`ServerApp::title(id)`, i18n `detail-window-title*`). |
| `RegionPortal` title bar: `PinButton` (`IconPin` / `IconPinFilled`, tooltips `앱 창 위에 항상 같이 띄우기` / `고정 해제 (앱 위에 같이 뜨지 않음)`, violet "light" when on) + `앱으로 합치기` button (`IconArrowBarToLeft` 14, tooltip `앱 창으로 합치기`) | A 36 px bar at the top of the window: pin (28 px, 15 px Tabler pin / pin-filled, `style::icon_toggle` (selected ground, accent icon) when on) and `앱으로 합치기` (14 px arrow-bar-to-left + label), same tooltips. |
| `DetailRail` (`lib/detailRail.ts` settings `{ mode: 'tabs', side: 'left', pinned: false }` in localStorage): in the detached window 열린 항목 is a vertical tab list under the pane's header (the header's 열린 항목 button hides). Pinned: 240 px list beside the content; unpinned: 44 px icon rail (group lines in the group colour, unsaved dot) that widens to 240 px over the content after 120 ms of hover and narrows when the pointer leaves. Top: 열린 항목 설정 menu (세로 탭 / 팝오버, 탭 위치 왼쪽 / 오른쪽, 작업 중 아닌 항목 닫기) and the list's pin. The popover in the window has "세로 탭으로 보기". The app window's pane always uses the popover. | `detail_rail.rs`, settings `app.json` `detail_rail` (`RailPrefs`, same defaults). Same layout, widths, delay, groups (Browser orange, Changes yellow, History teal, Explore accent, terminals: `style` tokens), menu and pin; rows are the popover's (icon, name, unsaved dot, ✕). A window always shows the list (no 팝오버 choice: its tabs are its own, not a session's); with tabs of several sessions a session heading leads each. Its menu's close entries close that window's tabs. The hover list opens only in the window used last. |
| Frameless region window (`frame: false`, title bar drawn by the page, OS caption buttons on the right) | `frame.rs`, shared with the app window (bar label `meninx`, no actions; its × runs the close dialog; the bar stays above modals). `decorations: false` (DWM shadow and rounded corners kept via `undecorated_shadow` / `CornerPreference::Round`). The bar shows `상세 · <session>` on the left and drags the window (`window::drag`, Aero snap included; double click toggles maximise); Windows 11-style caption buttons (46 px, drawn 10 px glyphs, red close hover): minimise, maximise / restore (from `window::is_maximized` after each resize), close (= the old native ×: closes the window, its tabs go back to the app window). 5 px invisible grips along the edges resize it (`window::drag_resize`), absent while maximised. |
| `closeRegion` (앱으로 합치기): detached cleared, window closes, the pane shows again in the app | `WinMsg::Merge(Some(n))` (the window's ⇤): its tabs go back to the app pane, the window closes. `Merge(None)`: every window (the toggle menu's 분리 창 모두 앱으로 합치기). |
| `hideRegion` / window's own ×: closes the window, stays detached (`detailHidden`) | The window's close button (`WindowCloseRequest`) closes the window like 앱으로 합치기: every session's and server's tabs in it go back to the app window. A window that disappears by itself (`WindowClosed`) counts the same. Hiding is the 상세 영역 toggle and its ▾ menu. |
| `toggleDetail` with a detached region: hides / shows the window | `ToggleDetail` (Desk's `DetailToggle` at the right end of the session header): shows everything hidden, else hides the app pane and every window. The ▾ beside it (Model above) shows / hides one window at a time. |
| Opening an item while detached and hidden re-opens the window | Opening a tab that is in a hidden window shows that window; one in the app pane unfolds the pane. |
| Detached remembered across restarts (`localStorage region-detached:detail`) | `app.json` `frames` (hidden, pinned, place) and each server's `servers/<id>/ui.json` `detail_windows` (its tabs there, active tab); the windows reopen on start. `app.json` `detail_detached` / `detail_window` of older versions are ignored. |
| Pin remembered (`region-pinned:detail`), applied on open | Per window (`detail_windows` `pinned`), applied after `window::open` completes and on toggle; `app.json` `detail_pinned` is the pin of new windows. |
| `region:pin` = `win.setParentWindow(pinned ? mainWindow : null)` (Electron on Windows: owner via `GWLP_HWNDPARENT`, then hide/show + `BringWindowToTop`) | `meninx_web::set_window_owner(child, owner)`: the same Win32 calls on the HWNDs from `window::run` (raw-window-handle). Owned window: in front of the app window, minimises / restores with it, destroyed with it. macOS: an `NSWindow` child window (`addChildWindow:ordered:` on the `NSView`s' windows; it also moves with the app window); Linux: always on top (`docs/platforms.md`). |
| What the main window shows while detached: the conversation takes the room | The terminal takes the detail pane's width (`detail_in_app()` false -> `centre()` fills, the divider is a 1 px line). |
| Closing the app closes region windows | `exit_app` (also the update swap) reads the detail window's place, moves its windowed browsers back to the app window (see below), then `iced::exit()` closes both; the main window's close button still runs the existing close dialog. `close_for_reopen` (script restart) closes the detail window; a server switch keeps it open and the shown server's `ServerApp` draws its tabs in it (`docs/multi-server.md`). |
| Window size 960 x 640, min 420 x 240 | Same defaults; each window's place is kept with it (`frames` `geom`) and reused; a window made by a drop opens at the drop point. Windows: the restored rectangle in physical px with the monitor's DPI and the maximised flag (`meninx_web::window_placement`, read when the window loses focus, hides, closes for a reopen or the app quits; no `Moved` subscription, so a drag does not rebuild the views at every step). The window opens hidden, is placed by `meninx_web::place_window` (clamped into the nearest monitor's work area, size scaled if that monitor's DPI changed; moved first, then sized, so a DPI change on the way does not leave winit's rescaled size), then shown and maximised if it was. A logical place saved by an older version is ignored. Elsewhere: logical px from `Moved` / resize events, not while maximised. |

The side panel (Changes / History / Explore with its footer) stays in the app window: in Desk the
Changes panel is not part of the detail region (it has its own toggle, `mod+b`). In Meninx it is
shown whenever a session is selected: hiding the detail pane or the windows (the toggle, the
pane hiding itself) leaves it. Files opened from it show where new tabs open.

Monitors of different DPI: the app window and the detached windows place themselves where
Windows suggests on `WM_DPICHANGED` (`meninx_web::enable_snap_layout`'s subclass, after winit has
taken the new scale). winit keeps the logical size and only the pointer's horizontal place, so a
window dragged across monitors stacked one above the other grew back onto the old monitor and
flipped between the two DPIs for a second or two.

## Windowed browsers in the detail window (`MENINX_BROWSER_WINDOWED=1`, `docs/windowed-browser.md`)

A windowed browser tab is a native child window. The detail window wraps its content in a
`meninx_web::WindowedHost` of its own HWND (`chrome.rs`, `browser::windowed_detail_parent`; the
HWND comes with `WinMsg::Hwnd` once the window opened, a page drawn there before stays hidden),
so the page follows the pane:

- **Pop-out / merge / session switch**: a page drawn in the detail window becomes its child
  (`SetParent` on CEF's UI thread, inside the posted placement task: the app thread never waits),
  and goes back to the app window when it is drawn there again. Holes (the item menu, toasts, the
  rail's hover list: `meninx_web::web_layer`; iced overlays through the host), the freeze under the
  detail window's dialogs (unsaved-file close, definition picker) and the focus reclaim are per
  window: a dialog of the app window does not freeze the page in the detail window.
- **App shortcuts** pressed in the page (the table in `shortcuts.rs`: Ctrl+P, Ctrl+Shift+F, F12)
  are posted to the window the page is in; the app's shortcut subscription takes keys of every
  window. The detail window's activation is read from the OS like the app window's
  (`docs/windowed-browser.md`, Focus): a page taking the keys does not count as leaving it.
- **Closing the detail window** (toggle, its close button, 앱으로 합치기, the script's reopen):
  `detail_window::close_detail` first moves the browser windows that are its children back to the
  app window, hidden (`meninx_web::release_windowed_pages`, posted; its future ends when CEF's UI
  thread moved them, at most 2 s), then saves the place and closes the window. Meanwhile the
  closing window draws nothing (`pc.detail_closing`) so no page is placed in it again. The
  browsers survive: showing the window again shows the same page.
- **Quitting with the detail window open** (`exit_app`, the update swap): the place is read, the
  pages move back the same way, then `iced::exit()`; the runtime's shutdown (3 s wait, 15 s
  watchdog) then closes every browser from the app window. A window closed by the OS itself (not
  through the app) still takes its pages with it.
- **DevTools** of a windowed page are windowed too (CEF's own, `docs/browser-devtools.md`):
  docked ones follow the page into the detail window and back, wait hidden in the app window
  while it is closed; a DevTools window of their own has a host of its own and hands its
  DevTools to the app window before it closes or the app quits.

Checked by `MENINX_APP_SCRIPT_ONLY=windowed` (also `windowed-detail` and `windowed-devtools`
alone), see
`docs/windowed-browser.md` (Checked).

## Spike findings (iced master 98bd48fe, CEF 156, DX12, this host: one 2x display)

- `iced::application` -> `iced::daemon`: `view(&self, window::Id)`, `title(&self, Id)`,
  `theme(&self, Id)`; the app window is opened in `boot` (`window::open`, `exit_on_close_request:
  false`); `.settings(Settings { backend: meninx_web::backend(), .. })` replaces `.backend()`.
  `window::events()` must not be subscribed (it also carries `RedrawRequested`); use
  `resize_events`, `close_requests`, `close_events` and an `event::listen_with` for `Moved`.
- One wgpu device serves every window (iced's compositor), so the CEF OSR texture import works
  unchanged in the second window: browser tabs render crisp (1:1) there; the script checks the
  page's colours in the window's `window::screenshot` (`ExpectWebDrawn`) and a read-only OS capture
  showed the page and the URL input value.
- The widget's per-window state re-registers CEF's waker when the view moves windows (state is new
  in the other window's tree), so frames keep arriving; no change in `meninx-web` was needed.
- `meninx-views` code editor and diff render in the second window (OS capture of the editor; in-app
  screenshot of the diff).
- Scale: each window's renderer has its own scale factor; CEF is sized from it. Only one monitor
  (2x) is attached here, so mixed-DPI moves were not tested.
- Input, IME and cursor are per window in iced_winit (each window has its own user interface and
  `InputMethod` requests); widget operations (`operation::focus`) run on every window, so focusing
  the terminal (session switch) unfocuses inputs in the detail window, as clicking the app would.
  Real Korean IME in the detail window's inputs / browser tabs was not typed (no OS input from
  tests): manual check.
- The script's in-app event injector (`meninx_web::testing::Injector`) wraps the app window only.

## Deviations from Desk

- The caption buttons are drawn by the app (Electron overlays the native ones). The snap layout
  flyout comes from a window subclass (`meninx_web::enable_snap_layout`) that answers `HTMAXBUTTON`
  over the maximise button; Windows then handles that button's click, so it shows no hover tint.
- 열린 항목 (tab list and popover): right-click menu at the pointer (`item_menu.rs`: 입력창에 첨부 (file path / commit
  reference / page address, not terminals; while the session runs), copy paths,
  Explore / file manager / VS Code (local server only), commit SHA / subject, web reload / copy /
  external browser, terminal command / stop, 닫기 / 다른 항목 닫기 / 작업 중 아닌 항목 닫기 /
  탭 모두 닫기, each on only when it would close a tab of that list: `close_some_keys`; the menu
  stays in the window it was opened in and is drawn above the 열린 항목 pop-over, which stays open
  under it: `side_popover::on_top` / `inert`), drag within a group (`meninx_views::Reorder`; the order is the session's item order,
  kept in `servers/<id>/ui.json`), one 저장하지 않은 변경 question for all unsaved files, user terminals and
  "+ 새로 열기" (the "+" joined to 열린 항목 in the header, its menu below and right-aligned; in tabs mode the
  tab list's last row, its menu to the right; `uterm.rs`: 이 세션 | 공용 (Alt+click / Alt+Enter: 공용), the server's shells with
  the default ☆ (`servers/<id>/ui.json` `default_shell`), the start folder (a repo / the session folder; 공용:
  home, recent folders, 폴더 선택… with the server folder picker), 실행 중인 서버 (ports listening in
  the scope's terminal process trees, asked every 3 s while the menu is open), a terminal per repo / the session folder / the home
  folder, 즐겨찾기 with rename / delete, the address field), browser tabs (`browser.rs`: the page's favicon as the tab icon via `WebEvent::FaviconChanged`, the globe until then; Desk's
  `addressToUrl`, a page's new window opens a tab, ☆ in the header), 공용 items (no session; server
  terminals `g:t<n>` in the home folder) and 공통 tabs (pinned from the item menu, grouped by
  their session at the top; clicking one of another session shows it in place, the main screen
  stays on its session: the app window's pane shows it from that session (`main_common`) until
  one of the shown session's own tabs is shown, and a detached window just shows it). Not ported:
  agent processes,
  persisting browser tabs and 공통 tabs across restarts, the drag's dimming
  of other groups.
- Opening on hover uses iced's enter / exit events (Desk polls the OS cursor because its web pages
  are native views; Meninx's are drawn by iced).
- Desk's `Ctrl+J` detail toggle does not exist in Meninx (not added: Ctrl+J is a newline in agent
  CLIs).
- The pinned detail window is maximised again after the app window comes back from minimised
  (Desk's 50 ms re-maximise), detected from the app window's resize events.
- The unsaved-file close and definition picker dialogs draw in the window they were asked from
  (`ui_host`; other dialogs belong to the app window's content and stay there).
