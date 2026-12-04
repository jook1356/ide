//! Where a new tab that the person did not open goes (Settings -> 이 PC -> 새 탭 위치,
//! `docs/detail-window.md`): a browser tab, preview or widget that a session's agent opened,
//! or a tab opened from another tab (a page's new window, a widget's `openBrowser`).
//!
//! - A tab opened from another tab goes into that tab's area (`beside_source`).
//! - Otherwise the kind's rule ([`PlaceRule`]) picks among the areas of the session (the app
//!   window's pane, its detached windows): the area of the kind's most recently focused tab,
//!   the most recently focused area, a widget's last area, or the widget's `placement`.
//!   No answer: the app window's pane.
//! - Such a tab does not bring its window forward nor take the keyboard (`no_raise`). An area
//!   that is hidden (the folded app pane, a hidden window) is skipped, whatever the rule says:
//!   the tab goes to the most recently focused shown area ([`ServerApp::shown_area`]); one
//!   already open in a hidden area moves there. With no area shown, the area shows again
//!   (`reveal_hidden`) or the tab waits there.
//!
//! Focus: the active tab of the window used last (`ui_host`) is stamped whenever it changes
//! ([`ServerApp::note_focus`], after every update).

use iced::Task;

use crate::app::{Message, ServerApp};
use crate::detail::ItemKey;
use crate::detail_hosts::{DetachedWin, Entry, Host};
use crate::pc::Pc;
use crate::ui_state::{PlaceKind, PlaceRule};

/// Who asked for a new tab.
#[derive(Debug, Clone, PartialEq)]
pub enum Opener {
    /// The person (a menu, a button, a shortcut): the window used last.
    Person,
    /// A session's agent, or something of the session that is not a tab (a program in its
    /// terminal opening a URL).
    Agent,
    /// Another tab (a page's new window, a widget's `openBrowser`).
    Tab(Entry),
    /// The person, from outside the tab areas (the side panel's 변경 사항, 히스토리, 스크립트):
    /// the kind's rule, shown and focused like the person's own tab.
    Panel,
}

/// Where the rules put a tab.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    Host(Host),
    NewWindow,
}

/// Stamps kept at most (older ones of gone tabs are dropped first).
const STAMPS: usize = 256;

impl ServerApp {
    /// Stamp the focused tab (the active tab of the window used last) when it changed, and
    /// remember its area for its kind (`PcPrefs::kind_places`).
    pub(crate) fn note_focus(&mut self, pc: &mut Pc) {
        let e = match self.ui_host {
            Host::Main => self
                .shown_live()
                .map(|l| (self.entry_owner(l.id(), &l.detail.active), l.detail.active.clone())),
            Host::Win(n) => self.win_active(n),
        };
        let Some(e) = e.filter(|(_, k)| *k != ItemKey::Nothing) else {
            return;
        };
        if self.focus_last.as_ref() == Some(&e) {
            return;
        }
        self.focus_clock += 1;
        self.focus_stamps.insert(e.clone(), self.focus_clock);
        if let Some(kind) = self.place_kind(&e.1) {
            let n = match self.host_of(&e.0, &e.1) {
                Host::Main => 0,
                Host::Win(n) => n,
            };
            if pc.prefs.kind_places.get(kind.key()) != Some(&n) {
                pc.prefs.kind_places.insert(kind.key().to_owned(), n);
            }
        }
        self.focus_last = Some(e);
        if self.focus_stamps.len() > STAMPS {
            let alive: Vec<Entry> = self
                .focus_stamps
                .keys()
                .filter(|e| self.entry_alive(e))
                .cloned()
                .collect();
            self.focus_stamps.retain(|e, _| alive.contains(e));
        }
    }

    /// The placement kind of tab `k` (`None`: not a browser tab).
    pub(crate) fn place_kind(&self, k: &ItemKey) -> Option<PlaceKind> {
        let id = match k {
            ItemKey::Browser(id) => id,
            ItemKey::Terminal(_) => return Some(PlaceKind::Terminal),
            ItemKey::Diff { .. } | ItemKey::Commit { .. } => return Some(PlaceKind::Changes),
            _ => return None,
        };
        let b = self.browser_by_id(*id)?;
        Some(if b.widget.is_some() {
            PlaceKind::Widget
        } else if b.preview.is_some() {
            PlaceKind::Preview
        } else {
            PlaceKind::Browser
        })
    }

    /// The area of the most recently focused tab that `owner`'s session shows (of `kind`, or
    /// of any kind).
    fn focused_host(&self, owner: &str, kind: Option<PlaceKind>) -> Option<Host> {
        self.focus_stamps
            .iter()
            .filter(|(e, _)| self.in_scope_of(owner, e) && self.entry_alive(e))
            .filter(|(e, _)| kind.is_none() || self.place_kind(&e.1) == kind)
            .max_by_key(|(_, t)| **t)
            .map(|(e, _)| self.host_of(&e.0, &e.1))
    }

    /// Where the rule of `kind` puts a new tab of `owner`'s session (`widget`: the widget's id).
    fn rule_target(&self, pc: &Pc, owner: &str, kind: PlaceKind, widget: Option<&str>) -> Target {
        let focused = |kind| self.focused_host(owner, kind).map_or(Target::Host(Host::Main), Target::Host);
        // No tab of the kind left (after a restart): where one was focused last.
        let remembered = || match pc.prefs.kind_places.get(kind.key()) {
            Some(n) if *n != 0 && self.frames.contains_key(n) => Target::Host(Host::Win(*n)),
            _ => Target::Host(Host::Main),
        };
        let by_widget = || {
            let area = widget
                .and_then(|w| self.widgets.get(w))
                .map(|w| w.placement_area.as_str())
                .unwrap_or_default();
            match area {
                "" => focused(Some(kind)),
                "window" => Target::NewWindow,
                // The app window has one detail pane so far: left / bottom go there too.
                _ => Target::Host(Host::Main),
            }
        };
        match pc.prefs.tab_place.rule(kind) {
            PlaceRule::KindFocused => match self.focused_host(owner, Some(kind)) {
                Some(h) => Target::Host(h),
                None => remembered(),
            },
            PlaceRule::Focused => focused(None),
            PlaceRule::Remember => match widget.and_then(|w| self.ui.widget_places.get(w)) {
                Some(0) => Target::Host(Host::Main),
                Some(n) if self.frames.contains_key(n) => Target::Host(Host::Win(*n)),
                _ => by_widget(),
            },
            PlaceRule::Widget => by_widget(),
        }
    }

    /// Put new tab `e` (of `kind`, `widget`'s for a widget) where `opener` and the settings
    /// say, before it is shown. A person's tab goes into the window used last (shown again if
    /// hidden).
    pub(crate) fn place_opened(
        &mut self,
        pc: &mut Pc,
        opener: &Opener,
        e: Entry,
        kind: PlaceKind,
        widget: Option<&str>,
    ) {
        let prefs = pc.prefs.tab_place;
        let owner = match &e.0 {
            o if o.is_empty() => self.selected.as_deref().map(|s| self.workspace_owner(s)).unwrap_or_default(),
            o => o.clone(),
        };
        let target = match opener {
            Opener::Person => {
                pc.prefs.detail_collapsed = false;
                self.place_new(&e.0, &e.1);
                return;
            }
            Opener::Tab(src) if prefs.beside_source && self.entry_alive(src) => {
                Target::Host(self.host_of(&src.0, &src.1))
            }
            _ => self.rule_target(pc, &owner, kind, widget),
        };
        // A hidden area is skipped: the most recently focused shown one instead.
        let target = match target {
            Target::Host(h) if !self.area_shown(pc, h) => self.shown_area(pc, &owner).map_or(target, Target::Host),
            t => t,
        };
        crate::script::log(&format!("new tab {e:?} ({kind:?}, {opener:?}): {target:?}"));
        match target {
            Target::Host(Host::Main) => {
                if prefs.reveal_hidden || *opener == Opener::Panel {
                    pc.prefs.detail_collapsed = false;
                }
            }
            Target::Host(Host::Win(n)) if self.frames.contains_key(&n) => {
                let w = self.dwins.entry(n).or_default();
                w.items.push(e.clone());
                w.active = Some(e);
                // An asleep window wakes; a hidden one shows when the setting says so.
                let hidden = self.frames.get(&n).is_some_and(|f| f.hidden);
                let reveal = prefs.reveal_hidden || *opener == Opener::Panel;
                self.edit_frames(pc, |f| {
                    if let Some(f) = f.get_mut(&n) {
                        f.dormant = false;
                        f.hidden = hidden && !reveal;
                    }
                });
                self.persist_wins();
            }
            Target::Host(Host::Win(_)) => {}
            Target::NewWindow => {
                let n = self.add_frame(pc, None);
                self.dwins.insert(
                    n,
                    DetachedWin {
                        items: vec![e.clone()],
                        active: Some(e),
                    },
                );
                self.persist_wins();
            }
        }
    }

    /// Show new tab `k` of `sid`'s area where it was put: as the person's (the window comes
    /// forward and takes the keyboard), else quietly unless `no_raise` is off.
    /// Open `key` of `sid` from the side panel (a diff of 변경 사항, a commit of 히스토리): a new
    /// tab goes where its kind's rule says, one already open shows where it is.
    pub(crate) fn open_from_panel(&mut self, pc: &mut Pc, sid: &str, key: ItemKey) -> Task<Message> {
        let new = self.detail(sid).is_some_and(|d| d.item(&key).is_none());
        if new && let Some(kind) = self.place_kind(&key) {
            let owner = self.entry_owner(sid, &key);
            self.place_opened(pc, &Opener::Panel, (owner, key.clone()), kind, None);
        }
        self.activate_placed(pc, sid, key)
    }

    /// Area `h` is shown (an asleep window counts: a tab wakes it).
    fn area_shown(&self, pc: &Pc, h: Host) -> bool {
        match h {
            Host::Main => !pc.prefs.detail_collapsed,
            Host::Win(n) => self.frames.get(&n).is_some_and(|f| !f.hidden),
        }
    }

    /// The shown area for a tab of `owner`'s session whose area is hidden: the one of its
    /// most recently focused tab, else the app pane, else the first shown window.
    pub(crate) fn shown_area(&self, pc: &Pc, owner: &str) -> Option<Host> {
        self.focus_stamps
            .iter()
            .filter(|(e, _)| self.in_scope_of(owner, e) && self.entry_alive(e))
            .map(|(e, t)| (self.host_of(&e.0, &e.1), *t))
            .filter(|(h, _)| self.area_shown(pc, *h))
            .max_by_key(|(_, t)| *t)
            .map(|(h, _)| h)
            .or_else(|| (!pc.prefs.detail_collapsed).then_some(Host::Main))
            .or_else(|| self.visible_wins().first().map(|n| Host::Win(*n)))
    }

    /// Tab `(owner, k)` already open in a hidden area moves to a shown one (an agent showing
    /// its preview again, a widget opened again).
    fn rehome_hidden(&mut self, pc: &Pc, owner: &str, k: &ItemKey) {
        let from = self.host_of(owner, k);
        if self.area_shown(pc, from) {
            return;
        }
        let scope = if owner.is_empty() {
            self.selected.as_deref().map(|s| self.workspace_owner(s)).unwrap_or_default()
        } else {
            owner.to_owned()
        };
        let Some(to) = self.shown_area(pc, &scope) else {
            return;
        };
        crate::script::log(&format!("detail: {k:?} is in hidden {from:?}: moved to {to:?}"));
        let e = (owner.to_owned(), k.clone());
        for w in self.dwins.values_mut() {
            w.items.retain(|x| *x != e);
            if w.active.as_ref() == Some(&e) {
                w.active = None;
            }
        }
        if let Host::Win(n) = to {
            let w = self.dwins.entry(n).or_default();
            w.items.push(e.clone());
            w.active = Some(e);
        }
        self.persist_wins();
    }

    pub(crate) fn show_opened(&mut self, pc: &mut Pc, opener: &Opener, sid: &str, k: ItemKey) -> Task<Message> {
        if *opener != Opener::Person {
            let owner = self.entry_owner(sid, &k);
            self.rehome_hidden(pc, &owner, &k);
            // No area shown: its own shows again when the setting says so.
            let h = self.host_of(&owner, &k);
            if !self.area_shown(pc, h) && pc.prefs.tab_place.reveal_hidden {
                match h {
                    Host::Main => pc.prefs.detail_collapsed = false,
                    Host::Win(n) => self.wake_frame(pc, n),
                }
            }
        }
        if matches!(opener, Opener::Person | Opener::Panel) || !pc.prefs.tab_place.no_raise {
            return self.activate(pc, sid, k);
        }
        let owner = self.entry_owner(sid, &k);
        match self.host_of(&owner, &k) {
            Host::Win(n) => {
                if let Some(w) = self.dwins.get_mut(&n) {
                    w.active = Some((owner, k));
                }
                self.persist_wins();
            }
            Host::Main => {
                if let Some(d) = self.detail_mut(sid) {
                    d.active = k;
                }
            }
        }
        self.sync_web(pc);
        Task::none()
    }

    /// Remember where each widget's tab is (마지막 위치 기억): its window, 0 for the app
    /// window. A window that closed takes its widgets' places with it.
    pub(crate) fn track_widget_places(&mut self) {
        if !self.loaded {
            return;
        }
        let mut places = self.ui.widget_places.clone();
        places.retain(|_, n| *n == 0 || self.frames.contains_key(n));
        let tabs: Vec<(String, Entry)> = self
            .sessions
            .iter()
            .flat_map(|l| l.browsers.iter().map(move |b| (l.id().to_owned(), b)))
            .chain(self.global_browsers.iter().map(|b| (String::new(), b)))
            .filter_map(|(o, b)| b.widget.as_ref().map(|w| (w.id.clone(), (o, ItemKey::Browser(b.id)))))
            .collect();
        for (widget, (o, k)) in tabs {
            let n = match self.host_of(&o, &k) {
                Host::Main => 0,
                Host::Win(n) => n,
            };
            places.insert(widget, n);
        }
        if places != self.ui.widget_places {
            self.ui.widget_places = places;
            self.ui.save_to(&self.ui_file);
        }
    }
}
