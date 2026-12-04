//! Bot signals (`docs/bots.md`, "Signals"; model: `meninx_core::signal`): the server looks at
//! every agent session on the screen watch's tick, turns what changed (a turn ended, it waits
//! for the user, its process ended, its pull request moved) into events for the bots whose
//! profile asks for them, and types them into each bot as one message when it can take one:
//! running, not in a turn, nothing else queued. Until then they wait in the bot's inbox, where
//! a session's newer event replaces its older one. A bot's schedule wakes it the same way.
//!
//! Two sources: what the tick sees changed since its last look ([`Watch::seen`]), and what the
//! code that did something reports itself ([`UserCtx::signal_push`]: a question of Meninx to
//! the user, ...), told on the next tick.
//!
//! Nothing is watched while no bot profile has a signal on, and nothing is kept for a bot that
//! is not running: a bot started later starts from what it finds.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use meninx_core::signal::{self, BotSignals, Event, Inbox, Phase, PrState, Seen, Signal};
use meninx_core::{Session, SessionKind};
use meninx_proto::{AgentActivity, BranchBadge, Landed, SessionState};

use super::UserCtx;
use super::wait::{Settle, WaitState};

/// The most reported events kept between two ticks.
const PUSHED_MAX: usize = 200;

/// What the signal watch knows (`UserCtx::signals`).
#[derive(Default)]
pub(super) struct Watch {
    /// Some bot profile has a signal on (as of the last tick): reported events are kept.
    active: bool,
    /// Each watched session as it was last seen.
    seen: HashMap<String, Seen>,
    /// How long each session's turn has been over ([`super::wait::SETTLE`], as for
    /// `meninx_wait_session`: a turn can look idle for a moment between steps).
    settle: Settle,
    /// By bot session id.
    bots: HashMap<String, BotBox>,
    /// Reported since the last tick ([`UserCtx::signal_push`]): the session, what, the detail.
    pushed: Vec<(Session, Event, String)>,
    /// Questions of Meninx to the user that are open, by asking session.
    asking: HashMap<String, usize>,
    /// The agent sessions there were at the last tick (`None`: no bot asks for created and
    /// deleted sessions, or the first look).
    known: Option<HashMap<String, Session>>,
    /// Since when each session has been in its turn.
    busy: HashMap<String, Instant>,
}

/// One bot's signals not told yet, and its schedule.
struct BotBox {
    inbox: Inbox,
    /// The last scheduled wake-up (or since when the running bot has a schedule).
    scheduled: Instant,
    /// The sessions it was told are long in their turn (until that turn ends).
    stuck: HashSet<String>,
}

impl BotBox {
    fn new(now: Instant) -> Self {
        BotBox { inbox: Inbox::default(), scheduled: now, stuck: HashSet::new() }
    }
}

impl UserCtx {
    /// Something happened in session `id` that the tick cannot see by itself (`detail`: more
    /// about it, for the bot). Told to the bots that ask for it on the next tick.
    pub(crate) fn signal_push(&self, id: &str, event: Event, detail: String) {
        if !self.signals.lock().unwrap().active {
            return;
        }
        // Resolved without the watch's lock (the tick takes the session store's inside it).
        let Ok(s) = self.resolve_session(id) else {
            return;
        };
        let mut watch = self.signals.lock().unwrap();
        if watch.pushed.len() < PUSHED_MAX {
            watch.pushed.push((s, event, detail));
        }
    }

    /// A question of Meninx to the user for session `id`'s agent opened (`true`) or is over.
    pub(crate) fn signal_asking(&self, id: &str, open: bool) {
        let mut watch = self.signals.lock().unwrap();
        if open {
            *watch.asking.entry(id.to_owned()).or_default() += 1;
        } else if let Some(n) = watch.asking.get_mut(id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                watch.asking.remove(id);
            }
        }
    }

    /// One look at the sessions (called on every screen watch tick).
    pub(crate) fn signal_tick(&self) {
        let all: Vec<Session> = self.sessions.lock().unwrap().list().to_vec();
        let bots: Vec<(&Session, BotSignals)> = all
            .iter()
            .filter(|s| s.is_bot())
            .filter_map(|s| Some((s, self.bot_settings(s)?.signals)))
            .filter(|(_, g)| g.active())
            .collect();
        let mut wakes: Vec<(String, String, usize)> = Vec::new();
        {
            let mut watch = self.signals.lock().unwrap();
            if bots.is_empty() {
                *watch = Watch::default();
                return;
            }
            let Watch { active, seen, settle, bots: boxes, pushed, asking, known, busy } = &mut *watch;
            *active = true;
            let now = Instant::now();
            boxes.retain(|id, _| bots.iter().any(|(b, _)| b.id.as_str() == id));
            // An event of `s`, to the bots that ask for it.
            let mut route = |s: &Session, event: Event, detail: &str| {
                for (bot, g) in &bots {
                    if g.wants(event.kind()) && signal::in_scope(&all, bot, s, g) {
                        let mut sig = Signal::new(event, s.id.as_str(), &s.title);
                        sig.detail = detail.to_owned();
                        boxes.entry(bot.id.to_string()).or_insert_with(|| BotBox::new(now)).inbox.push(sig);
                    }
                }
            };

            if bots.iter().any(|(_, g)| g.watches()) {
                seen.retain(|id, _| all.iter().any(|s| s.id.as_str() == id));
                settle.retain(|id| all.iter().any(|s| s.id.as_str() == id));
                for s in all.iter().filter(|s| !s.is_bot() && s.kind == SessionKind::Agent) {
                    let id = s.id.as_str();
                    let old = seen.get(id).copied();
                    // A turn end that has not held yet, a badge not known: as last seen.
                    let Some(phase) = self.signal_phase(id, settle, now).or(old.map(|o| o.phase)) else {
                        continue;
                    };
                    let pr = self.signal_pr(id).or(old.map(|o| o.pr)).unwrap_or_default();
                    let new = Seen { phase, pr };
                    seen.insert(id.to_owned(), new);
                    if phase == Phase::Busy {
                        busy.entry(id.to_owned()).or_insert(now);
                    } else {
                        busy.remove(id);
                    }
                    // Seen for the first time: nothing happened yet.
                    let Some(old) = old else {
                        continue;
                    };
                    for event in signal::events(&old, &new) {
                        route(s, event, "");
                    }
                }
            } else {
                seen.clear();
            }
            busy.retain(|id, _| seen.contains_key(id));
            // Created and deleted sessions: against the last tick's.
            if bots.iter().any(|(_, g)| g.lifecycle) {
                let now_known: HashMap<String, Session> = all
                    .iter()
                    .filter(|s| !s.is_bot() && s.kind == SessionKind::Agent)
                    .map(|s| (s.id.to_string(), s.clone()))
                    .collect();
                if let Some(before) = known.as_ref() {
                    for (id, s) in &now_known {
                        if !before.contains_key(id) {
                            route(s, Event::Created, "");
                        }
                    }
                    for (id, s) in before {
                        if !now_known.contains_key(id) {
                            route(s, Event::Deleted, "");
                        }
                    }
                }
                *known = Some(now_known);
            } else {
                *known = None;
            }
            for (s, event, detail) in pushed.drain(..) {
                route(&s, event, &detail);
            }
            // Long in one turn: once per turn and bot, by the bot's own limit.
            for (bot, g) in &bots {
                let bx = boxes.entry(bot.id.to_string()).or_insert_with(|| BotBox::new(now));
                bx.stuck.retain(|id| busy.contains_key(id));
                if g.stuck_minutes == 0 {
                    continue;
                }
                let limit = Duration::from_secs(u64::from(g.stuck_minutes) * 60);
                for (id, since) in busy.iter() {
                    if now.duration_since(*since) < limit || bx.stuck.contains(id) {
                        continue;
                    }
                    let Some(s) = all.iter().find(|s| s.id.as_str() == id) else {
                        continue;
                    };
                    if signal::in_scope(&all, bot, s, g) {
                        bx.stuck.insert(id.clone());
                        bx.inbox.push(Signal::new(Event::Stuck(g.stuck_minutes), id, &s.title));
                    }
                }
            }

            for (bot, g) in &bots {
                let id = bot.id.as_str();
                let bx = boxes.entry(id.to_owned()).or_insert_with(|| BotBox::new(now));
                if !self.existing_host(id).is_some_and(|h| h.state() == SessionState::Running) {
                    bx.inbox.clear();
                    bx.stuck.clear();
                    bx.scheduled = now;
                    continue;
                }
                let every = Duration::from_secs(u64::from(g.every_minutes) * 60);
                let due = g.every_minutes > 0 && now.duration_since(bx.scheduled) >= every;
                if bx.inbox.is_empty() && !due {
                    continue;
                }
                // In a turn, or a message waits already: later, in one message.
                if matches!(self.bridge.activity(id), AgentActivity::Working | AgentActivity::NeedsInput)
                    || self.bridge.pending(id) > 0
                    || self.in_handoff(id)
                {
                    continue;
                }
                let mut signals = bx.inbox.take(|s| match s.event {
                    // Answered meanwhile (or timed out): nobody is needed.
                    Event::ApprovalAsked => asking.contains_key(&s.session),
                    // A session not looked at yet (just created) is there all the same.
                    e => e.holds(seen.get(&s.session).map(|x| x.phase).or_else(|| {
                        all.iter().any(|x| x.id.as_str() == s.session).then_some(Phase::Off)
                    })),
                });
                for s in &mut signals {
                    if s.event == Event::NeedsInput {
                        s.detail = match self.bridge.needs(&s.session) {
                            Some(true) => "a permission".to_owned(),
                            Some(false) => "a question".to_owned(),
                            None => String::new(),
                        };
                    }
                }
                if due {
                    bx.scheduled = now;
                }
                if let Some(text) = signal::wake_prompt(&signals, due.then_some(g.every_minutes)) {
                    wakes.push((id.to_owned(), text, signals.len()));
                }
            }
        }
        for (bot, text, n) in wakes {
            self.bridge.enqueue(&bot, None, text);
            self.audit("bot.signal", &format!("{bot} signals={n}"));
            self.deliver_pending(&bot);
        }
    }

    /// The turn of session `id` now (`None`: it just ended and may go on, see [`Settle`]).
    fn signal_phase(&self, id: &str, settle: &mut Settle, now: Instant) -> Option<Phase> {
        let state = self.wait_state(id);
        let held = settle.update(id, state, now);
        Some(match state {
            WaitState::NotRunning => match self.existing_host(id).map(|h| h.state()) {
                Some(SessionState::Exited(code)) => Phase::Exited(code),
                _ => Phase::Off,
            },
            // Starting: its CLI draws its first screen. The input it then shows is no answer.
            WaitState::Unreadable | WaitState::Starting => Phase::Off,
            WaitState::Working | WaitState::PromptPending | WaitState::HandingOff => Phase::Busy,
            WaitState::Idle if held => Phase::Idle,
            WaitState::NeedsInput if held => Phase::NeedsInput,
            WaitState::Idle | WaitState::NeedsInput => return None,
        })
    }

    /// The pull request of session `id` from its branch badge (`None`: not known now).
    fn signal_pr(&self, id: &str) -> Option<PrState> {
        match self.branch_badges.get(id)? {
            BranchBadge::Known(b) => Some(PrState {
                open: Some(b.open_pr?),
                merged: b.pr_merged || b.landed == Some(Landed::Base),
                conflict: b.pr_conflict,
            }),
            BranchBadge::Failed(_) => None,
        }
    }
}
