//! Where open items are shown (`docs/detail-window.md`): the app window's detail pane
//! ([`Host::Main`]) or one of the detached detail windows ([`Host::Win`]), VSCode-like.
//!
//! - The windows are the PC's (`PcPrefs::frames`, `app.json`: hidden flag, pin, place): they
//!   stay while the selected session or the shown server changes. Each shows the selected
//!   session's tabs that are in it, with the 공용 and 공통 ones; a session with none there sees
//!   it empty (a drop target).
//! - Each server keeps which of its tabs are in which window ([`ServerApp::dwins`], its
//!   `ui.json`: files, diffs, commits, terminals), with the window's tab order and shown tab.
//! - Items get to a window by dragging them out (`detail_drag.rs`): one row, a group, or the
//!   whole pane. A window left with no tab of any session of any server closes
//!   (`Shell::tidy_frames`).
//! - 앱으로 합치기 and its close button close the window: every tab in it, of every session
//!   and server, goes back to the app window (a toast counts the other sessions' ones). The
//!   session header's 상세 영역 toggle and its menu hide and show windows. The app window's
//!   pane folds away while its own list is empty and the session's items are all in windows.

use std::collections::BTreeMap;

use iced::Task;
use serde::{Deserialize, Serialize};

use crate::app::{Message, ServerApp};
use crate::detail::ItemKey;
use crate::pc::Pc;
use crate::ui_state::{Frame, WindowGeom};

/// A detached window's number (the PC's, from 1).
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

/// This server's tabs in a detached window of the PC.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DetachedWin {
    /// Its items in tab order.
    pub items: Vec<Entry>,
    /// The item shown.
    pub active: Option<Entry>,
}

/// A detached window's tabs as `ui.json` keeps them (items that survive a restart: files,
/// diffs, commits, terminals; a window left with none is dropped).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WinUi {
    /// `(owner session, ItemKey::encode)` in tab order.
    pub items: Vec<(String, String)>,
    pub active: Option<(String, String)>,
    /// Written before the windows were the PC's (`PcPrefs::frames`): read once to make the
    /// window a frame of the PC (`ServerApp::adopt_frames`), no longer written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geom: Option<WindowGeom>,
}

impl WinUi {
    /// Kept by a server before the windows were the PC's.
    fn legacy(&self) -> bool {
        self.hidden.is_some() || self.pinned.is_some() || self.geom.is_some()
    }
}

impl DetachedWin {
    fn to_ui(&self) -> WinUi {
        let enc = |(o, k): &Entry| encode_entry(k).map(|k| (o.clone(), k));
        WinUi {
            items: self.items.iter().filter_map(enc).collect(),
            active: self.active.as_ref().and_then(enc),
            ..Default::default()
        }
    }

    fn from_ui(u: &WinUi) -> Self {
        let dec = |(o, k): &(String, String)| decode_entry(k).map(|k| (o.clone(), k));
        Self {
            items: u.items.iter().filter_map(dec).collect(),
            active: u.active.as_ref().and_then(dec),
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

/// The number of a new window: past the PC's.
pub(crate) fn next_frame(pc: &Pc) -> WinNo {
    pc.prefs.frames.keys().max().map_or(1, |m| m + 1)
}

impl ServerApp {
    /// This server's windows from its `ui.json` become the PC's (once, as the server's
    /// `ServerApp` starts): one kept the old way becomes a frame of the PC (another number if
    /// another server's has its number); one whose frame was closed meanwhile is dropped (its
    /// tabs are back in the app window).
    pub(crate) fn adopt_frames(&mut self, pc: &mut Pc) {
        let saved = self.ui.detail_windows.clone();
        let mut wins = BTreeMap::new();
        for (n, w) in std::mem::take(&mut self.dwins) {
            match saved.get(&n).filter(|u| u.legacy()) {
                Some(u) => {
                    let m = if pc.prefs.frames.contains_key(&n) { next_frame(pc) } else { n };
                    let frame = Frame {
                        hidden: u.hidden.unwrap_or(false),
                        pinned: u.pinned.unwrap_or(false),
                        geom: u.geom,
                        dormant: false,
                    };
                    crate::script::log(&format!("detail: window {n} of {} is the PC's window {m}", self.server_id));
                    pc.prefs.frames.insert(m, frame);
                    wins.insert(m, w);
                }
                None if pc.prefs.frames.contains_key(&n) => {
                    wins.insert(n, w);
                }
                None => {}
            }
        }
        self.dwins = wins;
        self.frames = pc.prefs.frames.clone();
        self.persist_wins();
    }

    /// Follow the PC's windows: tabs of a window that closed go back to the app window. The
    /// number of tabs that went.
    pub(crate) fn prune_frames(&mut self, pc: &Pc) -> usize {
        if self.frames != pc.prefs.frames {
            self.frames = pc.prefs.frames.clone();
        }
        let gone: Vec<WinNo> = self.dwins.keys().filter(|n| !self.frames.contains_key(n)).copied().collect();
        if gone.is_empty() {
            return 0;
        }
        let mut back = 0;
        for n in gone {
            if let Some(w) = self.dwins.remove(&n) {
                back += w.items.iter().filter(|e| self.entry_alive(e)).count();
            }
        }
        if let Host::Win(n) = self.ui_host
            && !self.frames.contains_key(&n)
        {
            self.ui_host = Host::Main;
        }
        self.persist_wins();
        back
    }

    /// Window `from` was dropped onto window `into`: this server's tabs there move along.
    pub(crate) fn fold_frame(&mut self, from: WinNo, into: WinNo) {
        let Some(w) = self.dwins.remove(&from) else {
            return;
        };
        let to = self.dwins.entry(into).or_default();
        for e in w.items {
            if !to.items.contains(&e) {
                to.items.push(e);
            }
        }
        if to.active.is_none() {
            to.active = w.active;
        }
        if self.ui_host == Host::Win(from) {
            self.ui_host = Host::Win(into);
        }
        self.persist_wins();
    }

    /// This server has a tab in window `n` (of any session).
    pub(crate) fn has_tabs_in(&self, n: WinNo) -> bool {
        self.dwins.get(&n).is_some_and(|w| !w.items.is_empty())
    }

    /// Write the PC's windows (`f` changes them) and follow them here.
    pub(crate) fn edit_frames(&mut self, pc: &mut Pc, f: impl FnOnce(&mut BTreeMap<WinNo, Frame>)) {
        f(&mut pc.prefs.frames);
        self.frames = pc.prefs.frames.clone();
    }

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

    /// The PC's detached windows (shown or hidden; not asleep).
    pub(crate) fn wins(&self) -> Vec<WinNo> {
        self.frames.iter().filter(|(_, f)| !f.dormant).map(|(n, _)| *n).collect()
    }

    /// The PC's detached windows that are shown.
    pub(crate) fn visible_wins(&self) -> Vec<WinNo> {
        self.frames.iter().filter(|(_, f)| !f.hidden && !f.dormant).map(|(n, _)| *n).collect()
    }

    /// Window `n` shows again (shown if hidden, woken if asleep): a tab was put in it.
    pub(crate) fn wake_frame(&mut self, pc: &mut Pc, n: WinNo) {
        self.edit_frames(pc, |f| {
            if let Some(f) = f.get_mut(&n) {
                f.hidden = false;
                f.dormant = false;
            }
        });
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
    /// Counted like its 열린 항목 list (`main_entries`): the session's own tabs and the 공용 /
    /// 공통 ones there (a 공용 widget alone keeps it).
    pub(crate) fn main_pane_empty(&self) -> bool {
        if self.shown_live().is_none() {
            return false;
        }
        let windowed = self.dwins.values().any(|w| w.items.iter().any(|e| self.in_scope(e)));
        windowed && self.main_entries().is_empty()
    }

    /// Something waits hidden: the app window's pane (collapsed, with a session shown) or a
    /// detached window.
    pub(crate) fn detail_anything_hidden(&self, pc: &Pc) -> bool {
        let main_hidden = pc.prefs.detail_collapsed && self.shown_live().is_some();
        main_hidden || self.frames.values().any(|f| f.hidden && !f.dormant)
    }

    /// Window `n` is shown (it exists and is not hidden).
    pub(crate) fn win_visible(&self, n: WinNo) -> bool {
        self.frames.get(&n).is_some_and(|f| !f.hidden && !f.dormant)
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

    /// Remember which tabs are in which window in `ui.json`.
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
                if !self.frames.contains_key(&n) {
                    return Task::none();
                }
                self.wake_frame(pc, n);
                let w = self.dwins.entry(n).or_default();
                let at = before
                    .as_ref()
                    .and_then(|b| w.items.iter().position(|e| e == b))
                    .unwrap_or(w.items.len());
                for (i, e) in entries.iter().enumerate() {
                    w.items.insert(at + i, e.clone());
                }
                w.show(first.clone());
                // It gets the focus: the window used last (where new tabs open).
                self.ui_host = Host::Win(n);
                let (owner, k) = first;
                tasks.push(self.ensure_loaded(&owner, &k));
                if let Some(id) = pc.dwin(n).and_then(|d| d.id) {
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
        let n = self.add_frame(pc, at);
        self.move_entries(pc, entries, Host::Win(n), None)
    }

    /// A new window of the PC (pinned as the last pin set), its top-left near `at`.
    pub(crate) fn add_frame(&mut self, pc: &mut Pc, at: Option<(i32, i32)>) -> WinNo {
        let n = next_frame(pc);
        let pinned = pc.prefs.detail_pinned;
        self.edit_frames(pc, |f| {
            f.insert(n, Frame { pinned, ..Default::default() });
        });
        if let Some(at) = at {
            pc.spawn_at.insert(n, at);
        }
        crate::script::log(&format!("detail: new window {n}"));
        n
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

    /// The tabs area `host` lists, top to bottom as 열린 항목 draws them: 공용, the 공통 tabs
    /// (other sessions' in a window), then the selected session's own by kind (browser,
    /// changes, history, explore, terminal).
    pub(crate) fn area_order(&self, host: Host) -> Vec<Entry> {
        let shown = self.shown_live().map(|l| l.id().to_owned()).unwrap_or_default();
        let kind = |k: &ItemKey| match k {
            ItemKey::Browser(_) => 0,
            ItemKey::Diff { .. } | ItemKey::Compare(_) => 1,
            ItemKey::Commit { .. } => 2,
            ItemKey::File(_) => 3,
            ItemKey::Terminal(_) => 4,
            ItemKey::Nothing => 5,
        };
        let (mut shared, mut own): (Vec<Entry>, Vec<Entry>) = match host {
            Host::Main => {
                let own = self.main_own_entries();
                let shared = self.main_entries().into_iter().filter(|e| !own.contains(e)).collect();
                (shared, own)
            }
            Host::Win(n) => self.win_entries(n).into_iter().partition(|(o, _)| *o != shown || o.is_empty()),
        };
        shared.sort_by_key(|(o, _)| !o.is_empty());
        own.sort_by_key(|(_, k)| kind(k));
        shared.extend(own);
        shared
    }

    /// The tab area `host` shows (the app window's: the selected session's shown item).
    pub(crate) fn area_active(&self, host: Host) -> Option<Entry> {
        match host {
            Host::Main => {
                if let Some((ol, k)) = self.main_common() {
                    return Some((self.entry_owner(ol.id(), &k), k));
                }
                let live = self.shown_live()?;
                let k = live.detail.active.clone();
                (k != ItemKey::Nothing).then(|| (self.entry_owner(live.id(), &k), k))
            }
            Host::Win(n) => self.dwins.get(&n)?.active.clone(),
        }
    }

    /// The shown tab of an area was closed or moved elsewhere (dragged out, moved to a window):
    /// the area shows the tab that was just above it (else the one below), not nothing or its
    /// first. A tab opened meanwhile (not listed before) stays shown. Run after every update,
    /// before `tidy_hosts`; `note_areas` keeps the lists for the next one.
    pub(crate) fn follow_removed_active(&mut self, pc: &mut Pc) -> Task<Message> {
        let Some((was, prev)) = self.area_seen.take() else {
            return Task::none();
        };
        let shown = self.shown_live().map(|l| l.id().to_owned());
        if shown.as_deref() != Some(was.as_str()) {
            return Task::none();
        }
        let mut tasks = Vec::new();
        for (host, list, active) in prev {
            let Some(a) = active else { continue };
            // In the app window another session's 공통 tab is shown only when clicked there.
            let main_common = self.area_active(Host::Main).filter(|_| self.main_common().is_some());
            let usable =
                |e: &Entry| host != Host::Main || e.0.is_empty() || e.0 == was || main_common.as_ref() == Some(e);
            let now: Vec<Entry> = self.area_order(host).into_iter().filter(|e| usable(e)).collect();
            if now.is_empty() || now.contains(&a) {
                continue;
            }
            let cur = self.area_active(host);
            if cur.as_ref().is_some_and(|c| !list.contains(c)) {
                continue;
            }
            let at = list.iter().position(|e| *e == a).unwrap_or(0);
            let pick = list[..at]
                .iter()
                .rev()
                .find(|e| now.contains(e))
                .or_else(|| list[at..].iter().find(|e| now.contains(e)))
                .or(now.first())
                .cloned();
            let Some(e) = pick.filter(|e| cur.as_ref() != Some(e)) else {
                continue;
            };
            crate::script::log(&format!("detail: {host:?} shows {e:?} (its shown tab left)"));
            match host {
                Host::Main => tasks.push(self.activate(pc, &was, e.1)),
                Host::Win(n) => {
                    if let Some(w) = self.dwins.get_mut(&n) {
                        w.active = Some(e.clone());
                    }
                    self.persist_wins();
                    self.sync_web(pc);
                    tasks.push(self.ensure_loaded(&e.0, &e.1));
                }
            }
        }
        Task::batch(tasks)
    }

    /// Keep every area's tab list and shown tab for `follow_removed_active`.
    pub(crate) fn note_areas(&mut self) {
        let Some(shown) = self.shown_live().map(|l| l.id().to_owned()) else {
            self.area_seen = None;
            return;
        };
        let hosts: Vec<Host> = std::iter::once(Host::Main).chain(self.dwins.keys().map(|n| Host::Win(*n))).collect();
        let areas = hosts
            .into_iter()
            .map(|h| (h, self.area_order(h), self.area_active(h)))
            .collect();
        self.area_seen = Some((shown, areas));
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

    /// Show / hide window `n` (the 상세 영역 menu).
    pub(crate) fn set_win_hidden(&mut self, pc: &mut Pc, n: WinNo, hidden: bool) {
        self.edit_frames(pc, |f| {
            if let Some(f) = f.get_mut(&n) {
                f.hidden = hidden;
            }
        });
        self.sync_web(pc);
    }

    /// The 상세 영역 toggle: shows everything hidden, else hides it all.
    pub(crate) fn toggle_all_detail(&mut self, pc: &mut Pc) {
        let hide = !self.detail_anything_hidden(pc);
        pc.prefs.detail_collapsed = hide;
        self.edit_frames(pc, |f| f.values_mut().for_each(|f| f.hidden = hide));
    }

    /// 앱으로 합치기 of window `n` (`None`: every window), also its close button: the
    /// selected session's tabs there move to the app window (the first one shown) and the
    /// window closes. The other sessions' and servers' tabs in it go back to the app window
    /// too (`prune_frames`).
    pub(crate) fn merge_windows(&mut self, pc: &mut Pc, n: Option<WinNo>) -> Task<Message> {
        let wins: Vec<WinNo> = match n {
            Some(n) => vec![n],
            None => self.wins(),
        };
        let mut entries = Vec::new();
        for n in &wins {
            entries.extend(self.win_entries(*n));
        }
        // The shown session's items first: the first moved item is shown.
        let shown = self.shown_live().map(|l| l.id().to_owned()).unwrap_or_default();
        entries.sort_by_key(|(o, _)| *o != shown);
        let moved = if entries.is_empty() {
            Task::none()
        } else {
            self.move_entries(pc, entries, Host::Main, None)
        };
        crate::script::log(&format!("detail: close window(s) {wins:?}"));
        self.edit_frames(pc, |f| f.retain(|n, _| !wins.contains(n)));
        Task::batch([moved, self.sync_detail_window(pc)])
    }

    /// A new item opened from the detached window used last goes there (its + 새로 열기, a
    /// definition opened from a file in it, quick open while it is active).
    pub(crate) fn place_new(&mut self, owner: &str, k: &ItemKey) {
        if let Host::Win(n) = self.ui_host
            && self.win_visible(n)
            && self.host_of(owner, k) == Host::Main
        {
            self.dwins.entry(n).or_default().items.push((owner.to_owned(), k.clone()));
            self.persist_wins();
        }
    }

    /// Show `e` in window `n` (a click on its tab, opening an item that is there).
    pub(crate) fn show_in_window(&mut self, pc: &mut Pc, n: WinNo, e: Entry) -> Task<Message> {
        let Some(w) = self.dwins.get_mut(&n) else {
            return Task::none();
        };
        w.show(e.clone());
        self.ui_host = Host::Win(n);
        self.persist_wins();
        self.edit_frames(pc, |f| {
            if let Some(f) = f.get_mut(&n) {
                f.hidden = false;
            }
        });
        self.sync_web(pc);
        let focus = match pc.dwin(n).and_then(|d| d.id) {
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
        };
        let ui = w.to_ui();
        assert!(!ui.legacy());
        let back = DetachedWin::from_ui(&ui);
        assert_eq!(back.items.len(), 2);
        assert_eq!(back.active, None);
        // The old form (window state kept by the server) is told apart.
        let old: WinUi = serde_json::from_str(r#"{"items": [], "hidden": false, "pinned": true}"#).unwrap();
        assert!(old.legacy() && old.pinned == Some(true));
        assert!(!serde_json::to_string(&ui).unwrap().contains("hidden"));
        let mut saved = BTreeMap::new();
        saved.insert(4, w.to_ui());
        saved.insert(5, WinUi::default());
        let loaded = load_wins(&saved);
        assert_eq!(loaded.keys().copied().collect::<Vec<_>>(), vec![4]);
    }
}
