//! The app's window-wide keyboard shortcuts, in one table ([`SHORTCUTS`]).
//!
//! The table is the only place a window-wide shortcut is defined: the app's key subscription
//! matches pressed keys against it ([`subscription`]), and the same entries are handed to
//! `meninx_web::set_app_shortcuts` ([`register`]) so that a windowed browser page with the
//! keyboard focus (it gets the keys from the OS, not from iced) passes them to the app
//! (`docs/windowed-browser.md`, Keys). A shortcut added here works with a page focused too;
//! there is no second list to forget.
//!
//! Keys that belong to an open piece of UI (Escape closing a menu, arrows in a list) are not
//! window-wide: that UI took the keyboard focus from the page when it opened or was clicked.

use iced::keyboard::{self, Key, key::Named};
use iced::{Event, Subscription, event};

use crate::app::Message;

/// What a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 빠른 열기 (Ctrl+P).
    QuickOpen,
    /// Find in files: Explore with its search input (Ctrl+Shift+F).
    FindInFiles,
    /// The shown browser tab's DevTools (F12).
    DevTools,
}

impl Action {
    fn message(self) -> Message {
        match self {
            Action::QuickOpen => Message::QuickOpen,
            Action::FindInFiles => Message::FindInFiles,
            Action::DevTools => Message::DevTools(crate::devtools_ui::DevToolsMsg::ToggleShown),
        }
    }
}

/// A key of a shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum K {
    /// A Latin letter (`'a'`..=`'z'`), matched by its physical key too, so a shortcut works
    /// with the Korean input mode on.
    Letter(char),
    /// A function key, `F(12)` = F12.
    F(u8),
}

impl K {
    /// The Windows virtual-key code (`'P'`, `VK_F12` = 0x7B).
    fn vk(self) -> u16 {
        match self {
            K::Letter(c) => c.to_ascii_uppercase() as u16,
            K::F(n) => 0x6F + n as u16,
        }
    }

    fn named(self) -> Option<Named> {
        match self {
            K::F(1) => Some(Named::F1),
            K::F(2) => Some(Named::F2),
            K::F(3) => Some(Named::F3),
            K::F(4) => Some(Named::F4),
            K::F(5) => Some(Named::F5),
            K::F(6) => Some(Named::F6),
            K::F(7) => Some(Named::F7),
            K::F(8) => Some(Named::F8),
            K::F(9) => Some(Named::F9),
            K::F(10) => Some(Named::F10),
            K::F(11) => Some(Named::F11),
            K::F(12) => Some(Named::F12),
            _ => None,
        }
    }
}

/// One window-wide shortcut: the key with exactly these modifiers (`ctrl`: Ctrl, ⌘ on macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub key: K,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub action: Action,
}

const fn sc(key: K, ctrl: bool, shift: bool, action: Action) -> Shortcut {
    Shortcut { key, ctrl, shift, alt: false, action }
}

/// Every window-wide shortcut of the app. Add new ones here only (see the module docs).
pub const SHORTCUTS: &[Shortcut] = &[
    sc(K::Letter('p'), true, false, Action::QuickOpen),
    sc(K::Letter('f'), true, true, Action::FindInFiles),
    // A page lets F12 through (`meninx_web`'s widget, and the shortcut list for windowed pages).
    sc(K::F(12), false, false, Action::DevTools),
];

impl Shortcut {
    /// Whether this key press is this shortcut.
    fn matches(&self, key: &Key, physical: keyboard::key::Physical, m: keyboard::Modifiers) -> bool {
        if m.command() != self.ctrl || m.shift() != self.shift || m.alt() != self.alt {
            return false;
        }
        match self.key {
            K::Letter(c) => key.to_latin(physical) == Some(c),
            k => k.named().is_some_and(|n| *key == Key::Named(n)),
        }
    }
}

/// The shortcut a key press is, if any.
pub fn find(key: &Key, physical: keyboard::key::Physical, m: keyboard::Modifiers) -> Option<&'static Shortcut> {
    SHORTCUTS.iter().find(|s| s.matches(key, physical, m))
}

/// The window-wide shortcuts' messages (key presses of every window: a page's shortcut is posted
/// to the window it is in).
pub fn subscription() -> Subscription<Message> {
    event::listen_with(|e, _, _| match e {
        Event::Keyboard(keyboard::Event::KeyPressed { key, physical_key, modifiers, .. }) => {
            find(&key, physical_key, modifiers).map(|s| s.action.message())
        }
        _ => None,
    })
}

/// The table as windowed browser pages need it (`meninx_web::set_app_shortcuts`).
pub fn app_shortcuts() -> Vec<meninx_web::AppShortcut> {
    SHORTCUTS
        .iter()
        .map(|s| meninx_web::AppShortcut { vk: s.key.vk(), ctrl: s.ctrl, shift: s.shift, alt: s.alt })
        .collect()
}

/// Hands the table to the windowed browsers (once, at start).
pub fn register() {
    meninx_web::set_app_shortcuts(app_shortcuts());
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::key::{Code, Physical};

    fn mods(s: &Shortcut) -> keyboard::Modifiers {
        let mut m = keyboard::Modifiers::empty();
        if s.ctrl {
            m |= keyboard::Modifiers::COMMAND;
        }
        if s.shift {
            m |= keyboard::Modifiers::SHIFT;
        }
        if s.alt {
            m |= keyboard::Modifiers::ALT;
        }
        m
    }

    fn press(s: &Shortcut) -> (Key, Physical) {
        match s.key {
            K::Letter(c) => {
                let code = match c {
                    'p' => Code::KeyP,
                    'f' => Code::KeyF,
                    other => panic!("add the physical key of {other:?} to this test"),
                };
                (Key::Character(c.to_string().into()), Physical::Code(code))
            }
            K::F(_) => (Key::Named(s.key.named().expect("a named F key")), Physical::Code(Code::F12)),
        }
    }

    /// Every entry is matched by the key subscription and forwarded from windowed pages, with
    /// the same key and modifiers: the two cannot disagree.
    #[test]
    fn every_shortcut_is_matched_and_forwarded() {
        let forwarded = app_shortcuts();
        assert_eq!(forwarded.len(), SHORTCUTS.len());
        for (s, f) in SHORTCUTS.iter().zip(&forwarded) {
            let (key, physical) = press(s);
            assert_eq!(find(&key, physical, mods(s)).map(|x| x.action), Some(s.action), "{s:?}");
            assert_eq!((f.ctrl, f.shift, f.alt), (s.ctrl, s.shift, s.alt));
            match s.key {
                K::Letter(c) => assert_eq!(f.vk, c.to_ascii_uppercase() as u16),
                K::F(n) => {
                    assert!((1..=12).contains(&n) && s.key.named().is_some());
                    assert_eq!(f.vk, 0x6F + n as u16);
                }
            }
        }
        assert_eq!(K::F(12).vk(), 0x7B);
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let p = &SHORTCUTS[0];
        let (key, physical) = press(p);
        assert!(find(&key, physical, keyboard::Modifiers::empty()).is_none());
        assert!(find(&key, physical, keyboard::Modifiers::COMMAND | keyboard::Modifiers::ALT).is_none());
        // Korean input mode: the character differs, the physical key is P.
        let hangul = Key::Character("ㅔ".into());
        assert_eq!(find(&hangul, physical, keyboard::Modifiers::COMMAND).map(|s| s.action), Some(Action::QuickOpen));
        // Ctrl+Shift+P is not Ctrl+P.
        assert!(find(&key, physical, keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT).is_none());
    }
}
