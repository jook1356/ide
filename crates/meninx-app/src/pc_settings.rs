//! Settings -> 이 PC (`SettingsTab::Pc`): the app's own settings, drawn from [`Pc`] whichever
//! server is shown (language, fonts, the server list, what closing the window does), and the
//! two tabs' header. The server tab is the shown server's (`view.rs`).

use iced::widget::{button, checkbox, column, combo_box, container, pick_list, row, space, text};
use iced::{Alignment, Element, Fill, Length, Widget as _};
use meninx_i18n::LanguagePref;
use meninx_term::TermConfig;

use crate::app::Message;
use crate::i18n::tr;
use crate::old_server::OldServerMsg;
use crate::pc::Pc;
use crate::server_menu::{DOT, state_color};
use crate::shell::LinkState;
use crate::style;
use crate::ui_state::{BrowserMode, CloseAction, FontSlot, LOCAL_SERVER, PlaceKind, PlaceRule, SettingsTab, TabPlaceSet};
use crate::view::label;

type El<'a> = Element<'a, Message>;

impl Pc {
    /// The 이 PC tab's sections, under the tabs' header.
    pub(crate) fn settings_pc_tab(&self) -> Vec<El<'_>> {
        let mut v = vec![
            self.settings_tabs(),
            crate::view::card(self.language_section()),
            crate::view::card(self.font_section()),
        ];
        // Windowed browsers exist only on Windows so far (roadmap stages 9 / 10).
        if cfg!(windows) {
            v.push(crate::view::card(self.browser_mode_section()));
        }
        v.push(crate::view::card(self.server_section()));
        v.push(crate::view::card(self.tab_place_section()));
        v.push(crate::view::card(self.on_close_section()));
        v
    }

    /// Settings page: 새 탭 위치, where tabs that the person did not open go (`tab_place.rs`).
    fn tab_place_section(&self) -> El<'_> {
        let p = self.prefs.tab_place;
        let check = |on: bool, name: String, note: String, set: fn(bool) -> TabPlaceSet| -> El<'_> {
            column![
                checkbox(on)
                    .label(name)
                    .on_toggle(move |v| Message::SetTabPlace(set(v)))
                    .size(14)
                    .text_size(13),
                container(text(note).size(12).color(style::DIM)).padding(iced::Padding::ZERO.left(22)),
            ]
            .spacing(2)
            .boxed()
        };
        let rule = |kind: PlaceKind, name: String| -> El<'_> {
            let mut rules = vec![PlaceRule::KindFocused, PlaceRule::Focused];
            if kind == PlaceKind::Widget {
                rules.extend([PlaceRule::Remember, PlaceRule::Widget]);
            }
            let options: Vec<RuleChoice> = rules.into_iter().map(RuleChoice).collect();
            row![
                text(name).size(13).width(130),
                pick_list(Some(RuleChoice(p.rule(kind))), options, |c: &RuleChoice| c.label())
                    .on_select(move |c: RuleChoice| Message::SetTabPlace(TabPlaceSet::Rule(kind, c.0)))
                    .text_size(13)
                    .padding([5, 8])
                    .width(Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .boxed()
        };
        column![
            label(tr::tab_place_label()),
            text(tr::tab_place_note()).size(12).color(style::DIM),
            check(p.beside_source, tr::tab_place_beside(), tr::tab_place_beside_note(), TabPlaceSet::BesideSource),
            rule(PlaceKind::Browser, tr::tab_place_browser()),
            rule(PlaceKind::Preview, tr::tab_place_preview()),
            rule(PlaceKind::Widget, tr::tab_place_widget()),
            text(tr::tab_place_widget_note()).size(12).color(style::DIM),
            rule(PlaceKind::Terminal, tr::tab_place_terminal()),
            rule(PlaceKind::Changes, tr::tab_place_changes()),
            check(p.no_raise, tr::tab_place_no_raise(), tr::tab_place_no_raise_note(), TabPlaceSet::NoRaise),
            check(p.reveal_hidden, tr::tab_place_reveal(), tr::tab_place_reveal_note(), TabPlaceSet::RevealHidden),
        ]
        .spacing(10)
        .boxed()
    }

    /// Settings page: 브라우저 방식, windowed or off-screen (`docs/windowed-browser.md`). Fixed
    /// for a run: a change applies after a restart; `MENINX_BROWSER_WINDOWED` fixes it.
    fn browser_mode_section(&self) -> El<'_> {
        let picked = match self.env_windowed {
            Some(true) => BrowserMode::Windowed,
            Some(false) => BrowserMode::Offscreen,
            None if self.prefs.browser_windowed() => BrowserMode::Windowed,
            None => BrowserMode::Offscreen,
        };
        let choices = [
            (BrowserMode::Windowed, tr::browser_mode_windowed()),
            (BrowserMode::Offscreen, tr::browser_mode_offscreen()),
        ]
        .into_iter()
        .fold(row![].spacing(6), |r, (m, name)| {
            r.push(
                button(text(name).size(13))
                    .padding([5, 12])
                    .style(style::choice(picked == m))
                    .on_press_maybe(self.env_windowed.is_none().then_some(Message::SetBrowserMode(m)))
                    .boxed(),
            )
        });
        let mut c = column![
            label(tr::browser_mode_label()),
            choices,
            text(tr::browser_mode_note())
                .size(12)
                .color(style::DIM)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(10);
        let in_effect = if self.boot_windowed { BrowserMode::Windowed } else { BrowserMode::Offscreen };
        if let Some(on) = self.env_windowed {
            c = c.push(
                text(tr::browser_mode_env(if on { "1" } else { "0" }))
                    .size(12)
                    .color(style::AMBER)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .boxed(),
            );
        } else if picked != in_effect {
            c = c.push(text(tr::browser_mode_restart_note()).size(12).color(style::AMBER).boxed());
        }
        c.boxed()
    }

    /// The shown server's name (the server tab's label).
    fn shown_name(&self) -> String {
        self.servers.iter().find(|b| b.id == self.shown).map(|b| b.name.clone()).unwrap_or_default()
    }

    /// Settings page: UI language.
    fn language_section(&self) -> El<'_> {
        let languages = LanguagePref::all()
            .into_iter()
            .fold(row![].spacing(6), |r, p| {
                let name = match p {
                    LanguagePref::System => tr::language_system(),
                    LanguagePref::Fixed(l) => l.native_name().to_owned(),
                };
                r.push(
                    button(text(name).size(13))
                        .padding([5, 12])
                        .style(style::choice(self.prefs.language == p))
                        .on_press(Message::SetLanguage(p))
                        .boxed(),
                )
            });
        column![label(tr::language_label()), languages]
            .spacing(10)
            .boxed()
    }

    /// Settings page: UI / code / terminal font. Each picker lists the installed families
    /// (type to filter); 기본값 clears the choice.
    fn font_section(&self) -> El<'_> {
        let rows = [
            (FontSlot::Ui, tr::font_ui(), default_ui_font_name()),
            (FontSlot::Code, tr::font_code(), default_code_font_name()),
            (FontSlot::Terminal, tr::font_terminal(), TermConfig::default().font_family),
        ];
        let mut c = column![label(tr::font_label())].spacing(10);
        for (i, (slot, name, default)) in rows.into_iter().enumerate() {
            let current = match slot {
                FontSlot::Ui => &self.prefs.fonts.ui,
                FontSlot::Code => &self.prefs.fonts.code,
                FontSlot::Terminal => &self.prefs.fonts.terminal,
            };
            let placeholder = if current.is_empty() {
                tr::font_default(&default)
            } else {
                tr::font_placeholder()
            };
            let picker = combo_box(
                &self.font_pickers[i],
                placeholder,
                (!current.is_empty()).then_some(current),
                move |f: String| Message::SetFont(slot, f),
            )
            .size(13.0)
            .padding([5, 8])
            .input_style(style::input)
            // Without a cap the list takes all the room above or below the field (often hundreds of fonts).
            .menu_height(320)
            .width(Fill);
            c = c.push(
                row![
                    text(name).size(13).width(80),
                    picker,
                    button(text(tr::font_reset()).size(13))
                        .padding([5, 12])
                        .style(style::secondary)
                        .on_press_maybe(
                            (!current.is_empty()).then(|| Message::SetFont(slot, String::new())),
                        ),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .boxed(),
            );
        }
        if self.prefs.fonts.ui != self.boot_ui_font {
            c = c.push(
                text(tr::font_restart_note())
                    .size(12)
                    .color(style::AMBER)
                    .boxed(),
            );
        }
        c.boxed()
    }

    /// Settings page: the tabs (the shown server's settings, then this PC's) and a line on
    /// where the shown tab's settings are kept.
    pub(crate) fn settings_tabs(&self) -> El<'_> {
        let tab = |t: SettingsTab, name: String| -> El<'_> {
            let active = self.prefs.settings_tab == t;
            column![
                button(text(name).size(13))
                    .padding([8, 14])
                    .style(style::tab_flat(active))
                    .on_press(Message::SettingsTab(t)),
                container(space())
                    .height(2)
                    .width(Fill)
                    .style(style::bg(if active { style::ACCENT } else { style::BG })),
            ]
            .width(Length::Shrink)
            .boxed()
        };
        let note = match self.prefs.settings_tab {
            SettingsTab::Server => tr::settings_server_note(),
            SettingsTab::Pc => tr::settings_pc_note(),
        };
        column![
            column![
                row![
                    tab(SettingsTab::Server, tr::settings_tab_server(&self.shown_name())),
                    tab(SettingsTab::Pc, tr::settings_tab_pc()),
                ],
                container(space()).height(1).width(Fill).style(style::bg(style::BORDER)),
            ],
            text(note).size(12).color(style::DIM),
        ]
        .spacing(8)
        .boxed()
    }

    /// Settings page: the server list (each with its stop button). The shown server's
    /// connection status is on the server tab.
    fn server_section(&self) -> El<'_> {
        let mut c = column![label(tr::server_label())].spacing(10);
        c = c.push(self.server_list());
        // Each server's row has its own 중지 (or, another build's server, 서버 재시작) button.
        c = c.push(text(tr::server_note()).size(12).color(style::DIM).boxed());
        c.boxed()
    }

    /// Settings page: what closing the window does.
    fn on_close_section(&self) -> El<'_> {
        let on_close = [
            (CloseAction::Ask, tr::on_close_ask()),
            (CloseAction::Keep, tr::on_close_keep()),
            (CloseAction::Stop, tr::on_close_stop()),
        ]
        .into_iter()
        .fold(row![].spacing(6), |r, (a, name)| {
            r.push(
                button(text(name).size(13))
                    .padding([5, 12])
                    .style(style::choice(self.prefs.on_close == a))
                    .on_press(Message::SetOnClose(a))
                    .boxed(),
            )
        });
        column![label(tr::on_close_label()), on_close]
            .spacing(10)
            .boxed()
    }

    /// Settings -> server: Local, then the SSH servers (auto-connect, edit, remove), and the
    /// add / edit form.
    pub(crate) fn server_list(&self) -> El<'_> {
        let state_of = |id: &str| {
            self.servers
                .iter()
                .find(|b| b.id == id)
                .map_or(LinkState::Off, |b| b.state)
        };
        let outdated = |id: &str| self.servers.iter().any(|b| b.id == id && b.outdated);
        let entry_row = |id: &str, name: String, detail: String, actions: El<'static>| -> El<'_> {
            // Another build's server: the row says so (and offers 서버 재시작, `stop`). A stopped
            // one says 중지됨 (and offers 시작).
            let (detail, color) = if outdated(id) {
                (tr::old_server_note(), style::RED)
            } else if state_of(id) == LinkState::Stopped {
                (tr::server_state_stopped(), style::AMBER)
            } else {
                (detail, style::DIM)
            };
            row![
                text(DOT).size(10).color(state_color(state_of(id))),
                column![
                    text(name).size(13).wrapping(text::Wrapping::WordOrGlyph),
                    text(detail)
                        .size(11)
                        .color(color)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(1)
                .width(Fill),
                actions,
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed()
        };
        let small = |label: String, style: fn(&iced::Theme, button::Status) -> button::Style, msg: Message| {
            button(text(label).size(12)).padding([4, 10]).style(style).on_press(msg)
        };
        // 중지 (last in every row, Local's and the SSH servers' alike): only a connected server can be asked to stop. Another build's server cannot be
        // asked at all: 서버 재시작 ends it by its pid file instead (`old_server.rs`).
        let stop = |id: &str| {
            if outdated(id) {
                return button(text(tr::old_server_confirm()).size(12))
                    .padding([4, 10])
                    .style(style::danger)
                    .on_press(Message::OldServer(OldServerMsg::Ask(id.to_owned())));
            }
            // A stopped server: 시작 (connecting starts it again).
            if state_of(id) == LinkState::Stopped {
                return button(text(tr::server_start()).size(12))
                    .padding([4, 10])
                    .style(style::primary)
                    .on_press(Message::ServerRetry(id.to_owned()));
            }
            let on = state_of(id) == LinkState::Connected;
            button(text(tr::stop_server()).size(12))
                .padding([4, 10])
                .style(style::danger)
                .on_press_maybe(on.then(|| Message::AskStopServer(id.to_owned())))
        };
        let mut c = column![
            text(tr::server_list_note())
                .size(12)
                .color(style::DIM)
                .wrapping(text::Wrapping::WordOrGlyph),
            entry_row(LOCAL_SERVER, tr::conn_local(), tr::server_local_detail(), stop(LOCAL_SERVER).boxed()),
        ]
        .spacing(8);
        // `MENINX_REMOTE` replaces the list (its one `ServerApp` is not Local): nothing to edit.
        if let Some(remote) = &self.env_remote {
            return c
                .push(
                    text(tr::server_env_override(remote))
                        .size(12)
                        .color(style::AMBER)
                        .boxed(),
                )
                .boxed();
        }
        for e in &self.prefs.servers {
            let detail = crate::connections::describe(&e.pref);
            let actions = row![
                button(text(tr::server_auto_connect()).size(12))
                    .padding([4, 10])
                    .style(style::choice(e.auto_connect))
                    .on_press(Message::ServerAutoConnect(e.id.clone(), !e.auto_connect)),
                small(tr::server_edit(), style::secondary, Message::ServerEdit(Some(e.id.clone()))),
                small(tr::remove(), style::danger, Message::ServerRemove(e.id.clone())),
                stop(&e.id),
            ]
            .spacing(6)
            .boxed();
            c = c.push(entry_row(&e.id, e.name.clone(), detail, actions));
        }
        c = c.push(
            row![
                space().width(Fill),
                small(tr::server_add(), style::secondary, Message::ServerEdit(Some(String::new()))),
            ]
            .boxed(),
        );
        c.boxed()
    }

}

/// Name shown for the default UI font (iced's sans-serif family on each platform).
/// A 새 탭 위치 choice of the pick list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuleChoice(PlaceRule);

impl RuleChoice {
    fn label(&self) -> String {
        match self.0 {
            PlaceRule::KindFocused => tr::tab_place_kind_focused(),
            PlaceRule::Focused => tr::tab_place_focused(),
            PlaceRule::Remember => tr::tab_place_remember(),
            PlaceRule::Widget => tr::tab_place_widget_default(),
        }
    }
}

fn default_ui_font_name() -> String {
    if cfg!(windows) { "Segoe UI".into() } else { tr::font_system() }
}

/// Name shown for the default code font (`meninx_views::theme`).
fn default_code_font_name() -> String {
    if cfg!(windows) { "Consolas".into() } else { tr::font_system() }
}
