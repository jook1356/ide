//! Where open items are shown (`docs/detail-window.md`): the app window's detail pane
//! ([`Host::Main`]) or one of the detached detail windows ([`Host::Win`]), VSCode-like.
//!
//! - An item belongs to the app window unless a detached window lists it. A window keeps its
//!   own tab order and shown item, and may hold items of several sessions: switching sessions
//!   leaves it as it is (the items are tied to the window, not to the selection).
//! - Items get to a window by dragging them out (`detail_drag.rs`): one row, a group, or the
//!   whole pane. A window whose last item leaves closes; 앱으로 합치기 moves its items back.
//! - Its close button hides it (the items stay); the session header's 상세 영역 toggle and its
//!   menu show it again. The app window's pane folds away while its own list is empty and the
//!   session's items are all in windows.
//! - Windows are this server's: another server shown closes them (their pages go back to the
//!   app window first), coming back opens them again. Their items (files, diffs, commits),
//!   order, place, pin and hidden flag are kept in the server's `ui.json`.

use std::collections::BTreeMap;

use iced::Task;
use serde::{Deserialize, Serialize};

use crate::app::{Message, ServerApp};
use crate::detail::ItemKey;
use crate::pc::Pc;
use crate::ui_state::WindowGeom;

/// A detached window's number (per server, from 1).
pub type WinNo = u32;

/// Where an item is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Host {
    /// The app window's detail pane.
    Main,
    /// Detached window `n`.
    Win(WinNo),
}

/// An open item anywhere: the session whose detail area holds it (the folder owner; `""` for
/// a 공용 item) and its key.
pub type Entry = (String, ItemKey);

/// A detached window of this server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DetachedWin {
    /// Its items in tab order.
    pub items: Vec<Entry>,
    /// The item shown.
    pub active: Option<Entry>,
    /// Closed by its own close button or the 상세 영역 toggle: its items wait for it.
    pub hidden: bool,
    /// Owned by the app window (stays in front of it, minimises with it).
    pub pinned: bool,
    /// Its last place (as `PcPrefs::detail_window` was: physical px with the DPI on Windows).
    pub geom: Option<WindowGeom>,
    /// Where a new window goes: the drop point (physical screen px), used once.
    pub spawn_at: Option<(i32, i32)>,
}

/// A detached window as `ui.json` keeps it (items that survive a restart: files, diffs,
/// commits; a window left with none is dropped).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WinUi {
    /// `(owner session, ItemKey::encode)` in tab order.
    pub items: Vec<(String, String)>,
    pub active: Option<(String, String)>,
    pub hidden: bool,
    pub pinned: bool,
    pub geom: Option<WindowGeom>,
}

impl DetachedWin {
    fn to_ui(&self) -> WinUi {
        let enc = |(o, k): &Entry| encode_entry(k).map(|k| (o.clone(), k));
        WinUi {
            items: self.items.iter().filter_map(enc).collect(),
            active: self.active.as_ref().and_then(enc),
            hidden: self.hidden,
            pinned: self.pinned,
            geom: self.geom,
        }
    }

    fn from_ui(u: &WinUi) -> Self {
        let dec = |(o, k): &(String, String)| decode_entry(k).map(|k| (o.clone(), k));
        Self {
            items: u.items.iter().filter_map(dec).collect(),
            active: u.active.as_ref().and_then(dec),
            hidden: u.hidden,
            pinned: u.pinned,
            geom: u.geom,
            spawn_at: None,
        }
    }

    /// Show `e` (one of its items).
    fn show(&mut self, e: Entry) {
        self.active = Some(e);
    }
}

/// The windows kept in `ui.json`.
pub fn load_wins(saved: &BTreeMap<WinNo, WinUi>) -> BTreeMap<WinNo, DetachedWin> {
    saved
        .iter()
        .map(|(n, u)| (*n, DetachedWin::from_ui(u)))
        .filter(|(_, w)| !w.items.is_empty())
        .collect()
}

impl ServerApp {
    /// The detail area owner of an item opened from session `sid`'s area: `""` for 공용 items.
    pub(crate) fn entry_owner(&self, sid: &str, k: &ItemKey) -> String {
        if self.is_global_item(k) {
            String::new()
        } else {
            self.workspace_owner(sid)
        }
    }

    /// A 공용 item (no session): a server terminal or a 공용 browser tab.
    pub(crate) fn is_global_item(&self, k: &ItemKey) -> bool {
        match k {
            ItemKey::Terminal(id) => id.starts_with("g:"),
            ItemKey::Browser(id) => self.global_browsers.iter().any(|b| b.id == *id),
            _ => false,
        }
    }

    /// Where `k` of `owner`'s area is shown.
    pub(crate) fn host_of(&self, owner: &str, k: &ItemKey) -> Host {
        for (n, w) in &self.dwins {
            if w.items.iter().any(|(o, x)| x == k && (o == owner || unique_id(k))) {
                return Host::Win(*n);
            }
        }
        Host::Main
    }

    /// The item still exists (an item of its area, a browser tab, a terminal).
    pub(crate) fn entry_alive(&self, (owner, k): &Entry) -> bool {
        match k {
            ItemKey::Nothing => false,
            ItemKey::Browser(id) => self.browser_by_id(*id).is_some(),
            ItemKey::Terminal(id) => self.term_by_id(id).is_some() || !self.uterms_listed.contains(owner),
            _ => self.live(owner).is_some_and(|l| l.detail.item(k).is_some()),
        }
    }

    fn term_by_id(&self, id: &str) -> Option<&crate::uterm::UTermView> {
        self.sessions
            .iter()
            .flat_map(|l| l.uterms.iter())
            .chain(self.global_uterms.iter())
            .find(|t| t.info.id == id)
    }

    /// The entry shows while the selected session does: a 이 세션 tab only with its session
    /// (its folder's area), 공용 and 공통 tabs with every session. A window shows only these;
    /// one with none of them stays closed until its session is selected again.
    pub(crate) fn in_scope(&self, e: &Entry) -> bool {
        let owner = self.selected.as_deref().map(|s| self.workspace_owner(s)).unwrap_or_default();
        self.in_scope_of(&owner, e)
    }

    /// The entry shows while the session of folder owner `owner` is selected.
    pub(crate) fn in_scope_of(&self, owner: &str, (o, k): &Entry) -> bool {
        o.is_empty()
            || (!owner.is_empty() && o == owner)
            || self.common.iter().any(|(s, x)| x == k && self.workspace_owner(s) == *o)
    }

    /// Detached window `n` holds something the selected session shows (alive or not yet
    /// known: start-up).
    pub(crate) fn win_in_scope(&self, n: WinNo) -> bool {
        self.dwins.get(&n).is_some_and(|w| w.items.iter().any(|e| self.in_scope(e)))
    }

    /// The detached windows the selected session has (shown or hidden).
    pub(crate) fn scoped_wins(&self) -> Vec<WinNo> {
        self.dwins.keys().copied().filter(|n| self.win_in_scope(*n)).collect()
    }

    /// Detached window `n`'s items that still exist and the selected session shows.
    pub(crate) fn win_entries(&self, n: WinNo) -> Vec<Entry> {
        self.dwins
            .get(&n)
            .map(|w| {
                w.items
                    .iter()
                    .filter(|e| self.in_scope(e) && self.entry_alive(e))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Some detached window holds an item of `owner`'s area.
    pub(crate) fn owner_has_windowed(&self, owner: &str) -> bool {
        self.dwins.values().any(|w| w.items.iter().any(|(o, _)| o == owner))
    }

    /// The app window's pane has nothing of its own to show while the session's items are all
    /// in windows: it folds away (the terminal takes its room).
    pub(crate) fn main_pane_empty(&self) -> bool {
        let Some(live) = self.shown_live() else {
            return false;
        };
        let owner = live.id();
        if !self.owner_has_windowed(owner) {
            return false;
        }
        let d = &live.detail;
        let main = |k: &ItemKey| self.host_of(owner, k) == Host::Main;
        let items = d.items.iter().any(|(k, _)| main(k));
        let tabs = live.browsers.iter().any(|b| main(&ItemKey::Browser(b.id)));
        let terms = self
            .term_live(live)
            .uterms
            .iter()
            .any(|t| self.host_of(owner, &ItemKey::Terminal(t.info.id.clone())) == Host::Main);
        !(items || tabs || terms)
    }

    /// Something of the shown session waits hidden: the app window's pane (collapsed) or a
    /// detached window with items.
    pub(crate) fn detail_anything_hidden(&self, pc: &Pc) -> bool {
        let main_hidden = pc.prefs.detail_collapsed && self.shown_live().is_some();
        main_hidden || self.dwins.iter().any(|(n, w)| w.hidden && self.win_in_scope(*n))
    }

    /// The window `n` shows (not hidden, and it has something of the selected session).
    pub(crate) fn win_visible(&self, n: WinNo) -> bool {
        self.dwins.get(&n).is_some_and(|w| !w.hidden) && self.win_in_scope(n)
    }

    /// The item window `n` shows (an existing one: the shown one, else its first).
    pub(crate) fn win_active(&self, n: WinNo) -> Option<Entry> {
        let w = self.dwins.get(&n)?;
        let shows = |e: &Entry| self.in_scope(e) && self.entry_alive(e);
        w.active
            .clone()
            .filter(|e| w.items.contains(e) && shows(e))
            .or_else(|| w.items.iter().find(|e| shows(e)).cloned())
    }

    /// Remember the windows in `ui.json`.
    pub(crate) fn persist_wins(&mut self) {
        let ui: BTreeMap<WinNo, WinUi> = self
            .dwins
            .iter()
            .map(|(n, w)| (*n, w.to_ui()))
            .filter(|(_, u)| !u.items.is_empty())
            .collect();
        if self.ui.detail_windows != ui {
            self.ui.detail_windows = ui;
            self.ui.save_to(&self.ui_file);
        }
    }

    /// Drop items that no longer exist from the windows (their shown item moves to the
    /// neighbour), close windows left empty, and keep every area's shown item in the app
    /// window one of its own. Run after every update.
    pub(crate) fn tidy_hosts(&mut self) {
        // Until the sessions (and their restored items and terminals) are loaded nothing is
        // known dead (start-up, a reconnect).
        if !self.loaded {
            return;
        }
        let mut changed = false;
        let alive: Vec<(WinNo, Vec<bool>)> = self
            .dwins
            .iter()
            .map(|(n, w)| (*n, w.items.iter().map(|e| self.entry_alive(e)).collect()))
            .collect();
        for (n, flags) in alive {
            if flags.iter().all(|a| *a) {
                continue;
            }
            let Some(w) = self.dwins.get_mut(&n) else { continue };
            let at = w.active.as_ref().and_then(|a| w.items.iter().position(|e| e == a));
            let mut i = 0;
            w.items.retain(|_| {
                let keep = flags[i];
                i += 1;
                keep
            });
            if let Some(at) = at
                && !flags[at]
            {
                w.active = w.items.get(at.min(w.items.len().saturating_sub(1))).cloned();
            }
            changed = true;
        }
        let before = self.dwins.len();
        self.dwins.retain(|_, w| !w.items.is_empty());
        changed |= before != self.dwins.len();
        // The app window's shown item is one of its own.
        let fixes: Vec<(String, ItemKey)> = self
            .sessions
            .iter()
            .filter(|l| self.host_of(l.id(), &l.detail.active) != Host::Main)
            .map(|l| (l.id().to_owned(), self.first_main_item(l)))
            .collect();
        for (sid, k) in fixes {
            if let Some(d) = self.detail_mut(&sid) {
                d.active = k;
            }
        }
        if changed {
            self.persist_wins();
        }
    }

    /// The first item of `live`'s area shown in the app window (`Nothing` if none).
    fn first_main_item(&self, live: &crate::app::Live) -> ItemKey {
        let owner = live.id();
        let main = |k: &ItemKey| self.host_of(owner, k) == Host::Main;
        live.detail
            .items
            .iter()
            .map(|(k, _)| k.clone())
            .chain(live.browsers.iter().map(|b| ItemKey::Browser(b.id)))
            .find(|k| main(k))
            .unwrap_or(ItemKey::Nothing)
    }

    /// Move `entries` to `to` (before `before` when it is in the same list, else at the end).
    /// The first of them is shown there. Items moved into the app window of another session
    /// select that session.
    pub(crate) fn move_entries(
        &mut self,
        pc: &mut Pc,
        entries: Vec<Entry>,
        to: Host,
        before: Option<Entry>,
    ) -> Task<Message> {
        let entries: Vec<Entry> = entries.into_iter().filter(|e| self.entry_alive(e)).collect();
        let Some(first) = entries.first().cloned() else {
            return Task::none();
        };
        crate::script::log(&format!("detail: move {} item(s) to {to:?}", entries.len()));
        for w in self.dwins.values_mut() {
            w.items.retain(|e| !entries.contains(e));
        }
        let mut tasks = Vec::new();
        match to {
            Host::Win(n) => {
                let w = self.dwins.entry(n).or_default();
                let at = before
                    .as_ref()
                    .and_then(|b| w.items.iter().position(|e| e == b))
                    .unwrap_or(w.items.len());
                for (i, e) in entries.iter().enumerate() {
                    w.items.insert(at + i, e.clone());
                }
                w.hidden = false;
                w.show(first.clone());
                // It gets the focus: the window used last (where new tabs open).
                self.ui_host = Host::Win(n);
                let (owner, k) = first;
                tasks.push(self.ensure_loaded(&owner, &k));
                if let Some(id) = pc.dwin(&self.server_id, n).and_then(|d| d.id) {
                    tasks.push(iced::window::gain_focus(id));
                }
            }
            Host::Main => {
                // Reordered within the app window's list (files, diffs, commits).
                if let Some((bo, bk)) = &before
                    && let Some(d) = self.detail_mut(bo)
                {
                    for (o, k) in &entries {
                        if o != bo {
                            continue;
                        }
                        if let Some(from) = d.items.iter().position(|(x, _)| x == k) {
                            let item = d.items.remove(from);
                            let at = d.items.iter().position(|(x, _)| x == bk).unwrap_or(d.items.len());
                            d.items.insert(at, item);
                        }
                    }
                    self.persist_detail(bo);
                }
                let (owner, k) = first;
                pc.prefs.detail_collapsed = false;
                self.ui_host = Host::Main;
                let shown = self.shown_live().map(|l| l.id().to_owned());
                if !owner.is_empty() && shown.as_deref() != Some(owner.as_str()) {
                    self.selected = Some(owner.clone());
                    self.save_ui();
                    tasks.push(self.select_shown(pc));
                }
                let sid = if owner.is_empty() { shown.unwrap_or_default() } else { owner };
                if !sid.is_empty() {
                    tasks.push(self.activate(pc, &sid, k));
                }
                if let Some(id) = pc.win.id {
                    tasks.push(iced::window::gain_focus(id));
                }
            }
        }
        self.tidy_hosts();
        self.persist_wins();
        self.sync_web(pc);
        tasks.push(self.sync_detail(pc));
        Task::batch(tasks)
    }

    /// A new detached window with `entries`, its top-left near `at` (physical screen px).
    pub(crate) fn new_window(&mut self, pc: &mut Pc, entries: Vec<Entry>, at: Option<(i32, i32)>) -> Task<Message> {
        let n = self.dwins.keys().max().map_or(1, |m| m + 1);
        self.dwins.insert(
            n,
            DetachedWin {
                pinned: pc.prefs.detail_pinned,
                spawn_at: at,
                ..Default::default()
            },
        );
        crate::script::log(&format!("detail: new window {n}"));
        self.move_entries(pc, entries, Host::Win(n), None)
    }

    /// The app window's pane hides itself when its last tab is closed while the same session
    /// stays shown and the server is connected (a reconnect empties the terminal list for a
    /// moment). Tabs moved into detached windows fold it already (`main_pane_empty`), without
    /// hiding it. Opening a tab shows it again.
    pub(crate) fn auto_hide_main(&mut self, pc: &mut Pc) {
        let Some(sid) = self.shown_live().map(|l| l.id().to_owned()) else {
            self.main_seen = None;
            return;
        };
        let now = self.main_entries().len();
        let before = self.main_seen.replace((sid.clone(), now));
        if let Some((was, n)) = before
            && was == sid
            && n > 0
            && now == 0
            && self.connected()
            && !self.owner_has_windowed(&sid)
            && !pc.prefs.detail_collapsed
        {
            crate::script::log("detail: the app pane's last tab went: hidden");
            pc.prefs.detail_collapsed = true;
        }
    }

    /// Every tab 열린 항목 lists in the app window's pane: the shown session's own, then the
    /// 공용 and 공통 ones there (the badge, the ⠿ grip, 새 창으로 분리).
    pub(crate) fn main_entries(&self) -> Vec<Entry> {
        let mut out = self.main_own_entries();
        let global = self
            .global_browsers
            .iter()
            .map(|b| ItemKey::Browser(b.id))
            .chain(self.global_uterms.iter().map(|t| ItemKey::Terminal(t.info.id.clone())))
            .filter(|k| self.host_of("", k) == Host::Main)
            .map(|k| (String::new(), k));
        out.extend(global);
        for (s, k) in &self.common {
            let alive = self.live(s).is_some_and(|l| self.common_alive(l, k));
            if alive && self.host_of(s, k) == Host::Main {
                out.push((self.entry_owner(s, k), k.clone()));
            }
        }
        out
    }

    /// The shown session's own tabs in the app window's pane (not 공용 / 공통).
    fn main_own_entries(&self) -> Vec<Entry> {
        let Some(live) = self.shown_live() else {
            return Vec::new();
        };
        let owner = live.id().to_owned();
        let main = |k: &ItemKey| self.host_of(&owner, k) == Host::Main;
        let mut out: Vec<Entry> = live
            .browsers
            .iter()
            .map(|b| ItemKey::Browser(b.id))
            .chain(live.detail.items.iter().map(|(k, _)| k.clone()))
            .filter(|k| main(k) && !self.is_common(&owner, k))
            .map(|k| (owner.clone(), k))
            .collect();
        let terms = &self.term_live(live).uterms;
        out.extend(
            terms
                .iter()
                .map(|t| ItemKey::Terminal(t.info.id.clone()))
                .filter(|k| main(k) && !self.is_common(&owner, k))
                .map(|k| (owner.clone(), k)),
        );
        out
    }

    /// Show / hide window `n` (the 상세 영역 menu, its close button).
    pub(crate) fn set_win_hidden(&mut self, pc: &mut Pc, n: WinNo, hidden: bool) {
        if let Some(w) = self.dwins.get_mut(&n) {
            w.hidden = hidden;
        }
        self.persist_wins();
        self.sync_web(pc);
    }

    /// The 상세 영역 toggle: shows everything of the selected session hidden, else hides it
    /// all (other sessions' windows keep their state).
    pub(crate) fn toggle_all_detail(&mut self, pc: &mut Pc) {
        let hide = !self.detail_anything_hidden(pc);
        pc.prefs.detail_collapsed = hide;
        for n in self.scoped_wins() {
            if let Some(w) = self.dwins.get_mut(&n) {
                w.hidden = hide;
            }
        }
        self.persist_wins();
    }

    /// 앱으로 합치기 of window `n` (`None`: every window).
    pub(crate) fn merge_windows(&mut self, pc: &mut Pc, n: Option<WinNo>) -> Task<Message> {
        let wins: Vec<WinNo> = match n {
            Some(n) => vec![n],
            None => self.scoped_wins(),
        };
        let mut entries = Vec::new();
        for n in &wins {
            entries.extend(self.win_entries(*n));
        }
        // The shown session's items first: the first moved item is shown.
        let shown = self.shown_live().map(|l| l.id().to_owned()).unwrap_or_default();
        entries.sort_by_key(|(o, _)| *o != shown);
        if entries.is_empty() {
            // Nothing left alive there: the selected session's part of them goes (another
            // session's tabs keep their window).
            let gone: Vec<WinNo> = wins
                .into_iter()
                .filter(|n| {
                    let w = &self.dwins[n];
                    w.items.iter().all(|e| self.in_scope(e))
                })
                .collect();
            for n in gone {
                self.dwins.remove(&n);
            }
            self.persist_wins();
            return Task::none();
        }
        self.move_entries(pc, entries, Host::Main, None)
    }

    /// A new item opened from the detached window used last goes there (its + 새로 열기, a
    /// definition opened from a file in it, quick open while it is active).
    pub(crate) fn place_new(&mut self, owner: &str, k: &ItemKey) {
        if let Host::Win(n) = self.ui_host
            && self.win_visible(n)
            && self.host_of(owner, k) == Host::Main
            && let Some(w) = self.dwins.get_mut(&n)
        {
            w.items.push((owner.to_owned(), k.clone()));
            self.persist_wins();
        }
    }

    /// Show `e` in window `n` (a click on its tab, opening an item that is there).
    pub(crate) fn show_in_window(&mut self, pc: &mut Pc, n: WinNo, e: Entry) -> Task<Message> {
        let Some(w) = self.dwins.get_mut(&n) else {
            return Task::none();
        };
        w.hidden = false;
        w.show(e.clone());
        self.ui_host = Host::Win(n);
        self.persist_wins();
        self.sync_web(pc);
        let focus = match pc.dwin(&self.server_id, n).and_then(|d| d.id) {
            Some(id) => iced::window::gain_focus(id),
            None => Task::none(),
        };
        Task::batch([self.ensure_loaded(&e.0, &e.1), self.sync_detail(pc), focus])
    }
}

/// A window's tab in `ui.json`: the item's own encoding, terminals as `term:<id>` (they outlive
/// the app); browser tabs are not kept (not restored after a restart).
fn encode_entry(k: &ItemKey) -> Option<String> {
    match k {
        ItemKey::Terminal(id) => Some(format!("term:{id}")),
        k => k.encode(),
    }
}

fn decode_entry(s: &str) -> Option<ItemKey> {
    match s.strip_prefix("term:") {
        Some(id) => Some(ItemKey::Terminal(id.to_owned())),
        None => ItemKey::decode(s),
    }
}

/// Browser tabs and terminals have ids unique across sessions: they match whatever owner an
/// entry was saved with.
fn unique_id(k: &ItemKey) -> bool {
    matches!(k, ItemKey::Browser(_) | ItemKey::Terminal(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_ui_round_trip_keeps_files_and_drops_tabs() {
        let w = DetachedWin {
            items: vec![
                ("s1".into(), ItemKey::File("r1/a.rs".into())),
                ("s1".into(), ItemKey::Browser(3)),
                ("s2".into(), ItemKey::Commit { repo: "ab".into(), sha: "cd".into(), path: None }),
            ],
            active: Some(("s1".into(), ItemKey::Browser(3))),
            hidden: true,
            pinned: true,
            geom: None,
            spawn_at: Some((1, 2)),
        };
        let back = DetachedWin::from_ui(&w.to_ui());
        assert_eq!(back.items.len(), 2);
        assert_eq!(back.active, None);
        assert!(back.hidden && back.pinned && back.spawn_at.is_none());
        let mut saved = BTreeMap::new();
        saved.insert(4, w.to_ui());
        saved.insert(5, WinUi::default());
        let loaded = load_wins(&saved);
        assert_eq!(loaded.keys().copied().collect::<Vec<_>>(), vec![4]);
    }
}
