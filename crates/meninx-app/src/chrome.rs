//! The app's windows as the shell draws them (`docs/multi-server.md`): the frame is the app's
//! ([`Pc`]: title bar with the server tabs, rail, footer, notification centre and toasts, ssh's
//! questions, the app's dialogs), the content is the shown server's ([`ServerApp`]: its page, its
//! dialogs and menus). Every message goes to the shown server's `ServerApp`
//! (`ShellMsg::Server(serial, ..)`); the shell takes the app's own messages first (`shell.rs`).

use iced::widget::{column, row, space, stack};
use iced::{Element, Fill, Widget as _, window};

use crate::app::{ServerApp, Message};
use crate::notice_view::AppNotice;
use crate::shell::{Shell, ShellMsg};

type El<'a> = Element<'a, Message>;

impl Shell {
    pub fn view(&self, window: window::Id) -> Element<'_, ShellMsg> {
        let s = &self.slots[self.cur];
        let serial = s.serial;
        let app = &s.app;
        let mut app_window = false;
        let el: El<'_> = if Some(window) == self.pc.detail_win.closing {
            // Its pages are moving back to the app window: nothing is placed in it again.
            space().boxed()
        } else if Some(window) == self.pc.detail_win.id {
            let d = self.detail_shows();
            let toasts = over_page(self.pc.toast_layer(d.as_ref().map(|(s, id)| (*s, id.as_str())), true));
            let el = app.detail_window_view(&self.pc, toasts);
            // Its own host of windowed browsers: a page drawn here becomes its child.
            match crate::browser::windowed_detail_parent(&self.pc) {
                Some(hwnd) => meninx_web::WindowedHost::new(hwnd, el).into(),
                None => el,
            }
        } else if app.devtools_closing.contains(&window) {
            // Its DevTools are moving to the app window: nothing is placed in it again (it
            // would otherwise fall through to the app window's content and host).
            space().boxed()
        } else if app.devtools_window_tab(window).is_some() {
            let el = app.devtools_window_view(window);
            // Windowed DevTools drawn here become a child of this window.
            match app.devtools_window_hwnd(window) {
                Some(hwnd) => meninx_web::WindowedHost::new(hwnd, el).into(),
                None => el,
            }
        } else {
            app_window = true;
            self.app_window(app)
        };
        let mut el: Element<'_, ShellMsg> = el.map(move |m| ShellMsg::Server(serial, m)).boxed();
        if !app_window {
            return el;
        }
        // ssh's question over the app window (not the detail window).
        if let Some(ask) = self.pc.ask.view(|who| self.server_of(who)) {
            el = stack![el, ask.map(ShellMsg::Ask)].boxed();
        }
        // Windowed browsers (`MENINX_BROWSER_WINDOWED=1`): placed and cut out per frame. The host
        // wraps the ssh question too, so its dialog covers the pages like every other one.
        if let Some(hwnd) = crate::browser::windowed_parent(&self.pc) {
            el = meninx_web::WindowedHost::new(hwnd, el).into();
        }
        // The script's input goes in outside the host, as the OS's would (the host takes the
        // keyboard focus back from a page on a click into the app).
        if app.script.is_some() {
            el = meninx_web::testing::Injector::new(el).into();
        }
        el
    }

    /// The app window: the app's frame around the shown server's content.
    fn app_window<'a>(&'a self, app: &'a ServerApp) -> El<'a> {
        let pc = &self.pc;
        let (server, usage) = app.footer_parts();
        let base = column![
            row![pc.rail(), app.content(pc)].height(Fill),
            pc.footer(server, usage),
        ]
        .height(Fill);
        let names = |n: &AppNotice| self.notice_session(n);
        let d = self.detail_shows();
        // Always a stack so opening / closing a dialog keeps the widget tree (terminal).
        // Layers over the content are `over_page` (windowed browsers leave their cards to the
        // app); dialogs cover pages themselves (`browser::dialog`).
        let mut root = stack![
            base,
            over_page(pc.toast_layer(d.as_ref().map(|(s, id)| (*s, id.as_str())), false)),
            over_page(pc.notice_layer(&names)),
            app.modal_layer(pc, false),
            self.pc_modal_layer(),
        ]
        .boxed();
        // Frameless window (`frame.rs`): the title bar stays usable above dialogs.
        if let Some(id) = pc.win.id {
            let max = pc.win.maximized;
            let bar = crate::frame::title_bar(id, crate::frame::APP_TITLE.into(), pc.server_button(), space().boxed(), max);
            // Menus are placed in window coordinates: layers over the whole window.
            let window = stack![
                column![bar, root],
                over_page(app.item_menu_layer(pc, false)),
                over_page(app.session_menu_layer(pc)),
                // The ghost follows the pointer and takes no clicks: composited, no hole.
                El::from(meninx_web::web_layer_no_input(app.drag_ghost())),
                over_page(app.side_menu_layer(pc)),
                over_page(pc.server_menu_layer()),
            ]
            .width(Fill)
            .height(Fill);
            root = crate::frame::with_grips(id, window.boxed(), max);
        }
        // Windowed browsers: the window's `WindowedHost` is added in `view`, around the ssh
        // question too; the script's input injector goes around that host.
        if app.script.is_some() { crate::script::hover_pin(root) } else { root }
    }

    /// The (server, session) the open detail window shows: its toasts go there.
    fn detail_shows(&self) -> Option<(&str, String)> {
        let app = &self.slots[self.cur].app;
        self.pc.detail_win.id?;
        Some((app.server_id.as_str(), app.shown_detail(&self.pc)?))
    }

    /// The name of the session a notice is about, from its server.
    fn notice_session(&self, n: &AppNotice) -> Option<String> {
        let sid = n.session.as_deref()?;
        let app = match n.server.as_deref() {
            Some(id) => &self.slots[self.index_of(id)?].app,
            None => &self.slots[self.cur].app,
        };
        app.session_name(sid)
    }
}

/// A layer stacked over the app window's content (a menu at a point, toasts, the notification
/// centre, the drag ghost): windowed browsers leave its visible parts to the app
/// (`meninx_web::web_layer`, `docs/windowed-browser.md`). Every such layer goes through here;
/// iced overlays (pop-overs, tooltips, `pick_list`) need nothing, the window's
/// `WindowedHost` takes them all.
fn over_page(layer: El<'_>) -> El<'_> {
    meninx_web::web_layer(layer).into()
}
