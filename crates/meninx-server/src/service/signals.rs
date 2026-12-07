//! Bot signals (`docs/bots.md`, "Signals"; model: `meninx_core::signal`): the server looks at
//! every agent session on the screen watch's tick, turns what changed (a turn ended, it waits
//! for the user, its process ended, its pull request moved) into events for the bots whose
//! profile asks for them, and types them into each bot as one message when it can take one:
//! running, not in a turn, nothing else queued. Until then they wait in the bot's inbox, where
//! a session's newer event replaces its older one. A bot's schedule wakes it the same way.
//!
//! Three sources: what the tick sees changed since its last look (a session's turn, the
//! session list, each repo's pull request as the branch badges know it), what the code that
//! did something reports itself ([`UserCtx::signal_push`]: a question of Meninx to the user,
//! worktrees made in the background), and what GitHub says of a pull request that changed
//! (its review and its checks, read in the background: [`UserCtx::signal_pr_read`]).
//!
//! Nothing is watched while no bot profile has a signal on, and nothing is kept for a bot that
//! is not running: a bot started later starts from what it finds.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use meninx_core::signal::{
    self, BotSignals, Event, GitSeen, Inbox, Phase, PrFacts, PrKnown, PrSeen, Signal, Target, Timer,
};
use meninx_core::signal_hook::{self, BotHook};
use meninx_core::{Session, SessionKind};
use meninx_proto::{
    AgentActivity, BranchBadge, Landed, PrCheckState, PrState, PrStatus, ProtoError, SessionState,
};

use super::UserCtx;
use super::signal_hook::{HookLast, HookOutcome, HookRun};
use super::wait::{Settle, WaitState};

/// The most reported events kept between two ticks.
const PUSHED_MAX: usize = 200;
/// How long after a pull request changed its review and checks are read (GitHub needs a
/// moment to start the checks of a push).
const PR_READ_DELAY: Duration = Duration::from_secs(10);
/// How often they are read again while checks run.
const CHECKS_EVERY: Duration = Duration::from_secs(60);
/// How long after a pull request's last change its running checks are followed.
const CHECKS_FOR: Duration = Duration::from_secs(2 * 60 * 60);
/// When a failed read is tried again.
const PR_READ_RETRY: Duration = Duration::from_secs(5 * 60);

/// What the signal watch knows (`UserCtx::signals`).
#[derive(Default)]
pub(super) struct Watch {
    /// Some bot profile has a signal on (as of the last tick): reported events are kept.
    active: bool,
    /// Each watched session's turn as it was last seen.
    seen: HashMap<String, Phase>,
    /// How long each session's turn has been over ([`super::wait::SETTLE`], as for
    /// `meninx_wait_session`: a turn can look idle for a moment between steps).
    settle: Settle,
    /// By bot session id.
    bots: HashMap<String, BotBox>,
    /// Reported since the last tick ([`UserCtx::signal_push`]).
    pushed: Vec<Pushed>,
    /// Questions of Meninx to the user that are open, by asking session.
    asking: HashMap<String, usize>,
    /// The agent sessions there were at the last tick (`None`: no bot asks for created and
    /// deleted sessions, or the first look).
    known: Option<HashMap<String, Session>>,
    /// Since when each session has been in its turn.
    busy: HashMap<String, Instant>,
    /// The pull request of each (session, repo) ([`pr_key`]).
    prs: HashMap<String, PrTrack>,
    /// Each session's commits as its branch badge last had them.
    git: HashMap<String, GitSeen>,
    /// Whether each user terminal ran at the last look.
    terms: HashMap<String, bool>,
    /// How each bot profile's hook last ran, by profile.
    hook_last: HashMap<String, HookLast>,
}

impl Watch {
    pub(super) fn hook_last(&self, slug: &str) -> Option<HookLast> {
        self.hook_last.get(slug).cloned()
    }

    /// The hook of profile `slug` was allowed anew: what its last run said is over.
    pub(super) fn hook_forget(&mut self, slug: &str) {
        self.hook_last.remove(slug);
    }
}

/// An event reported by the code that did it.
struct Pushed {
    session: Session,
    event: Event,
    subject: String,
    detail: String,
}

/// One bot's signals not told yet, and its schedule.
struct BotBox {
    inbox: Inbox,
    /// The last scheduled wake-up (or since when the running bot has a schedule).
    scheduled: Instant,
    /// The sessions it was told are long in their turn (until that turn ends).
    stuck: HashSet<String>,
    /// The clock (unix seconds) at the last look, for the daily time; and that time came
    /// while the bot could not be told.
    daily_seen: u64,
    daily_due: bool,
    /// What its hook has not decided about yet, whether the hook runs now, and the minute
    /// (of the clock) of its last tick.
    hook_queue: Vec<Signal>,
    hook_running: bool,
    hook_ticked: u64,
}

impl BotBox {
    /// A signal for the bot: to its hook first when it has one.
    fn put(&mut self, sig: Signal, hooked: bool) {
        if !hooked {
            self.inbox.push(sig);
        } else if self.hook_queue.len() < PUSHED_MAX {
            self.hook_queue.push(sig);
        }
    }

    fn new(now: Instant) -> Self {
        BotBox {
            inbox: Inbox::default(),
            scheduled: now,
            stuck: HashSet::new(),
            hook_queue: Vec::new(),
            hook_running: false,
            hook_ticked: meninx_core::now_unix() / 60,
            daily_seen: meninx_core::now_unix(),
            daily_due: false,
        }
    }
}

/// What the watch knows of one repo's pull request.
struct PrTrack {
    /// As the branch badges last had it (`None`: no pull request).
    seen: Option<PrSeen>,
    /// What was told of its review and checks.
    known: PrKnown,
    /// It was there at the first look: what it shows then is not news.
    quiet: bool,
    /// When its review and checks are read next.
    read_at: Option<Instant>,
    reading: bool,
    /// Its running checks are followed until then.
    follow_until: Instant,
}

/// A read of a pull request's review and checks to start.
struct PrRead {
    key: String,
    root: PathBuf,
    number: u64,
}

fn pr_key(session: &str, repo: &str) -> String {
    format!("{session} {repo}")
}

fn pr_seen(p: &PrStatus) -> PrSeen {
    PrSeen {
        number: p.number,
        open: p.state == PrState::Open,
        merged: p.state == PrState::Merged,
        conflict: p.mergeable == Some(false) || p.mergeable_state == "dirty",
        head: p.head_sha.clone(),
        updated: p.updated_at.clone(),
        comments: p.comments,
    }
}

/// A pull request as a signal names it: `#12 in api`.
fn pr_subject(s: &Session, repo: &str, number: u64) -> String {
    let name = s.worktrees.iter().find(|w| w.repo.as_str() == repo).map_or(repo, |w| w.name.as_str());
    format!("#{number} in {name}")
}

impl UserCtx {
    /// Something happened in session `id` that the tick cannot see by itself (`detail`: more
    /// about it, for the bot). Told to the bots that ask for it on the next tick.
    pub(crate) fn signal_push(&self, id: &str, event: Event, detail: String) {
        if !self.signals.lock().unwrap().active {
            return;
        }
        // Resolved without the watch's lock (the tick takes the session store's inside it).
        let Ok(session) = self.resolve_session(id) else {
            return;
        };
        let mut watch = self.signals.lock().unwrap();
        if watch.pushed.len() < PUSHED_MAX {
            watch.pushed.push(Pushed { session, event, subject: String::new(), detail });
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
        // The bots with a hook: their profile and the hook.
        let mut hooks: HashMap<String, (String, BotHook)> = HashMap::new();
        let bots: Vec<(&Session, BotSignals)> = all
            .iter()
            .filter(|s| s.is_bot())
            .filter_map(|s| {
                let b = self.bot_settings(s)?;
                (b.signals.active() || b.hook.wakes()).then(|| {
                    if b.hook.command().is_some() {
                        hooks.insert(s.id.to_string(), (s.configuration.clone(), b.hook));
                    }
                    (s, b.signals)
                })
            })
            .collect();
        let watched = |s: &&Session| !s.is_bot() && s.kind == SessionKind::Agent;
        let mut wakes: Vec<(String, String, usize)> = Vec::new();
        let mut reads: Vec<PrRead> = Vec::new();
        let mut hook_runs: Vec<HookRun> = Vec::new();
        let running = |id: &str| self.existing_host(id).is_some_and(|h| h.state() == SessionState::Running);
        {
            let mut watch = self.signals.lock().unwrap();
            if bots.is_empty() {
                *watch = Watch::default();
                return;
            }
            let Watch { active, seen, settle, bots: boxes, pushed, asking, known, busy, prs, git, terms, hook_last } =
                &mut *watch;
            hook_last.retain(|slug, _| hooks.values().any(|(s, _)| s == slug));
            *active = true;
            let now = Instant::now();
            boxes.retain(|id, _| bots.iter().any(|(b, _)| b.id.as_str() == id));
            // An event of `s`, to the bots that ask for it.
            let mut route = |s: &Session, event: Event, subject: &str, detail: &str| {
                for (bot, g) in &bots {
                    if g.wants(event.kind()) && signal::in_scope(&all, bot, s, g) {
                        let mut sig = Signal::new(event, s.id.as_str(), &s.title);
                        sig.subject = subject.to_owned();
                        sig.detail = detail.to_owned();
                        boxes
                            .entry(bot.id.to_string())
                            .or_insert_with(|| BotBox::new(now))
                            .put(sig, hooks.contains_key(bot.id.as_str()));
                    }
                }
            };

            // Turns.
            if bots.iter().any(|(_, g)| g.watches()) {
                seen.retain(|id, _| all.iter().any(|s| s.id.as_str() == id));
                settle.retain(|id| all.iter().any(|s| s.id.as_str() == id));
                for s in all.iter().filter(watched) {
                    let id = s.id.as_str();
                    let old = seen.get(id).copied();
                    // A turn end that has not held yet: as last seen.
                    let Some(phase) = self.signal_phase(id, settle, now).or(old) else {
                        continue;
                    };
                    seen.insert(id.to_owned(), phase);
                    if phase == Phase::Busy {
                        busy.entry(id.to_owned()).or_insert(now);
                    } else {
                        busy.remove(id);
                    }
                    // Seen for the first time: nothing happened yet.
                    if let Some(event) = old.and_then(|old| signal::turn_event(old, phase)) {
                        route(s, event, "", "");
                    }
                }
            } else {
                seen.clear();
            }
            busy.retain(|id, _| seen.contains_key(id));

            // Pull requests, as the branch badges have them.
            if bots.iter().any(|(_, g)| g.pr) {
                let listed = self.branch_badges.prs();
                prs.retain(|k, _| listed.iter().any(|(s, r, ..)| &pr_key(s, r) == k));
                for (sid, repo, root, pr) in listed {
                    let Some(s) = all.iter().filter(watched).find(|s| s.id.as_str() == sid) else {
                        continue;
                    };
                    let new = pr.as_ref().map(pr_seen);
                    let open = new.as_ref().filter(|p| p.open);
                    let key = pr_key(&sid, &repo);
                    let first = !prs.contains_key(&key);
                    // The first look: nothing happened yet; what an open one shows now is read
                    // once so that later changes can be told.
                    let t = prs.entry(key.clone()).or_insert_with(|| PrTrack {
                        read_at: open.map(|_| now),
                        seen: new.clone(),
                        known: PrKnown::default(),
                        quiet: true,
                        reading: false,
                        follow_until: now + CHECKS_FOR,
                    });
                    if !first {
                        let subject = new.as_ref().map(|p| pr_subject(s, &repo, p.number)).unwrap_or_default();
                        for event in signal::pr_events(t.seen.as_ref(), new.as_ref()) {
                            let url = pr.as_ref().filter(|_| event == Event::PrOpened).map_or("", |p| p.url.as_str());
                            route(s, event, &subject, url);
                        }
                        if let Some(p) = open
                            && signal::pr_changed(t.seen.as_ref(), p)
                        {
                            // Another pull request: nothing is known of it.
                            if t.seen.as_ref().is_none_or(|o| o.number != p.number) {
                                t.known = PrKnown::default();
                                t.quiet = false;
                            }
                            t.read_at = Some(now + PR_READ_DELAY);
                            t.follow_until = now + CHECKS_FOR;
                        }
                        t.seen = new;
                    }
                    match t.seen.as_ref().filter(|p| p.open) {
                        Some(p) if !t.reading && t.read_at.is_some_and(|at| at <= now) => {
                            t.reading = true;
                            t.read_at = None;
                            reads.push(PrRead { key, root, number: p.number });
                        }
                        Some(_) => {}
                        None => t.read_at = None,
                    }
                }
            } else {
                prs.clear();
            }

            // Commits, as the branch badges have them.
            if bots.iter().any(|(_, g)| g.git) {
                git.retain(|id, _| all.iter().any(|s| s.id.as_str() == id));
                for s in all.iter().filter(watched) {
                    let Some(BranchBadge::Known(b)) = self.branch_badges.get(s.id.as_str()) else {
                        continue;
                    };
                    let new = GitSeen {
                        ahead: b.ahead,
                        landed: b.landed.map(|l| match l {
                            Landed::Parent => Target::Parent,
                            Landed::LocalBase => Target::LocalBase,
                            Landed::Base => Target::Base,
                        }),
                    };
                    if let Some(old) = git.insert(s.id.to_string(), new) {
                        for event in signal::git_events(&old, &new) {
                            route(s, event, "", "");
                        }
                    }
                }
            } else {
                git.clear();
            }

            // The sessions' terminals: one that ran and ended by itself.
            if bots.iter().any(|(_, g)| g.terminals) {
                let list: Vec<(String, String, String, SessionState)> = self
                    .uterms
                    .lock()
                    .unwrap()
                    .list
                    .iter()
                    .map(|t| (t.id.clone(), t.session.clone(), t.title.clone(), t.host.state()))
                    .collect();
                terms.retain(|id, _| list.iter().any(|(t, ..)| t == id));
                for (id, session, title, state) in list {
                    let ran = terms.insert(id, state == SessionState::Running);
                    if let (Some(true), SessionState::Exited(code)) = (ran, state)
                        && let Some(s) = all.iter().filter(watched).find(|s| s.id.as_str() == session)
                    {
                        route(s, Event::TerminalExited(code), &title, "");
                    }
                }
            } else {
                terms.clear();
            }

            // Created and deleted sessions: against the last tick's.
            if bots.iter().any(|(_, g)| g.lifecycle) {
                let now_known: HashMap<String, Session> =
                    all.iter().filter(watched).map(|s| (s.id.to_string(), s.clone())).collect();
                if let Some(before) = known.as_ref() {
                    for (id, s) in &now_known {
                        if !before.contains_key(id) {
                            route(s, Event::Created, "", "");
                        }
                    }
                    for (id, s) in before {
                        if !now_known.contains_key(id) {
                            route(s, Event::Deleted, "", "");
                        }
                    }
                }
                *known = Some(now_known);
            } else {
                *known = None;
            }
            for p in pushed.drain(..) {
                route(&p.session, p.event, &p.subject, &p.detail);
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
                        bx.put(
                            Signal::new(Event::Stuck(g.stuck_minutes), id, &s.title),
                            hooks.contains_key(bot.id.as_str()),
                        );
                    }
                }
            }

            let unix = meninx_core::now_unix();
            // What each bot's hook decides about next: one run at a time.
            for (bot, g) in &bots {
                let id = bot.id.as_str();
                let bx = boxes.entry(id.to_owned()).or_insert_with(|| BotBox::new(now));
                let Some((slug, hook)) = hooks.get(id) else {
                    // The hook is gone: what waited for it is told as it is.
                    for s in bx.hook_queue.drain(..) {
                        bx.inbox.push(s);
                    }
                    continue;
                };
                if !running(id) {
                    bx.hook_queue.clear();
                    bx.hook_ticked = unix / 60;
                    continue;
                }
                let tick = hook.tick && unix / 60 != bx.hook_ticked;
                if bx.hook_running || (bx.hook_queue.is_empty() && !tick) {
                    continue;
                }
                bx.hook_ticked = unix / 60;
                bx.hook_running = true;
                let mut events = std::mem::take(&mut bx.hook_queue);
                for s in &mut events {
                    if s.event == Event::NeedsInput {
                        s.detail = self.signal_needs(&s.session);
                    }
                }
                let sessions: Vec<(&Session, Option<Phase>)> = all
                    .iter()
                    .filter(watched)
                    .filter(|s| signal::in_scope(&all, bot, s, g))
                    .map(|s| (s, seen.get(s.id.as_str()).copied()))
                    .collect();
                let input = signal_hook::input(bot, slug, &sessions, &events, events.is_empty(), unix).to_string();
                hook_runs.push(HookRun {
                    bot: id.to_owned(),
                    slug: slug.clone(),
                    command: hook.command().unwrap_or_default().to_owned(),
                    events,
                    input,
                });
            }

            // What each bot can be told now.
            for (bot, g) in &bots {
                let id = bot.id.as_str();
                let bx = boxes.entry(id.to_owned()).or_insert_with(|| BotBox::new(now));
                if !running(id) {
                    bx.inbox.clear();
                    bx.stuck.clear();
                    bx.scheduled = now;
                    bx.daily_seen = unix;
                    bx.daily_due = false;
                    continue;
                }
                bx.daily_due = match g.daily_at {
                    Some(at) => bx.daily_due || signal::daily_due(bx.daily_seen, unix, at),
                    None => false,
                };
                bx.daily_seen = unix;
                let every = Duration::from_secs(u64::from(g.every_minutes) * 60);
                let due = g.every_minutes > 0 && now.duration_since(bx.scheduled) >= every;
                if bx.inbox.is_empty() && !due && !bx.daily_due {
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
                    e => e.holds(seen.get(&s.session).copied().or_else(|| {
                        all.iter().any(|x| x.id.as_str() == s.session).then_some(Phase::Off)
                    })),
                });
                for s in &mut signals {
                    if s.event == Event::NeedsInput {
                        s.detail = self.signal_needs(&s.session);
                    }
                }
                let mut timers = Vec::new();
                if due {
                    bx.scheduled = now;
                    timers.push(Timer::Every(g.every_minutes));
                }
                if std::mem::take(&mut bx.daily_due) {
                    timers.push(Timer::Daily);
                }
                if let Some(text) = signal::wake_prompt(&signals, &timers) {
                    wakes.push((id.to_owned(), text, signals.len()));
                }
            }
        }
        for r in reads {
            self.signal_pr_read(r);
        }
        for r in hook_runs {
            self.signal_hook_run(r);
        }
        for (bot, text, n) in wakes {
            self.bridge.enqueue(&bot, None, text);
            self.audit("bot.signal", &format!("{bot} signals={n}"));
            self.deliver_pending(&bot);
        }
    }

    /// What session `id` waits for, in words for a bot (empty: not known).
    fn signal_needs(&self, id: &str) -> String {
        match self.bridge.needs(id) {
            Some(true) => "a permission".to_owned(),
            Some(false) => "a question".to_owned(),
            None => String::new(),
        }
    }

    /// A bot's hook answered (or did not) about the `run`'s events: what it picked waits for
    /// the bot now. A hook that failed or is not allowed decides nothing: the bot is told
    /// every event, so that a broken hook does not hide what happened.
    pub(super) fn signal_hook_done(&self, run: HookRun, outcome: HookOutcome) {
        let (told, error) = match outcome {
            HookOutcome::Answered(out) => match signal_hook::decide(&run.events, &out) {
                Ok(told) => (told, String::new()),
                Err(e) => (run.events, e),
            },
            HookOutcome::Untrusted => (run.events, "it is not as you allowed it: it was not run".to_owned()),
            HookOutcome::Failed(e) => (run.events, e),
        };
        if !error.is_empty() {
            tracing::warn!("signal hook of {}: {error}", run.slug);
        }
        let changed = {
            let mut watch = self.signals.lock().unwrap();
            if let Some(bx) = watch.bots.get_mut(&run.bot) {
                bx.hook_running = false;
                for s in told {
                    bx.inbox.push(s);
                }
            }
            let was = watch.hook_last.get(&run.slug).map(|l| l.error.clone());
            let changed = was.as_deref() != Some(error.as_str());
            watch.hook_last.insert(run.slug.clone(), HookLast { error, ran_at: meninx_core::now_unix() });
            changed
        };
        // The profiles page shows how the hook does.
        if changed {
            self.notify(meninx_proto::Notify::ConfigurationsChanged);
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

    /// Read a pull request's review and checks from GitHub in the background; the result goes
    /// to [`Self::signal_pr_facts`]. Without a runtime (or this context's own handle) nothing
    /// is read and the pull request counts as read without news.
    fn signal_pr_read(&self, r: PrRead) {
        let (Some(me), Ok(rt)) = (self.this.get().cloned(), tokio::runtime::Handle::try_current()) else {
            if let Some(t) = self.signals.lock().unwrap().prs.get_mut(&r.key) {
                t.reading = false;
            }
            return;
        };
        rt.spawn_blocking(move || {
            let Some(c) = me.upgrade() else {
                return;
            };
            let gh = c.github();
            let facts = pr_facts(&r, Ok(&gh));
            c.signal_pr_facts(&r, facts);
        });
    }

    /// What GitHub said of a pull request's review and checks: told to the bots when it is
    /// news, and read again later while checks run.
    fn signal_pr_facts(&self, r: &PrRead, facts: Result<PrFacts, ProtoError>) {
        let Some((session, repo)) = r.key.split_once(' ') else {
            return;
        };
        let session = self.resolve_session(session).ok();
        let mut watch = self.signals.lock().unwrap();
        let Watch { prs, pushed, .. } = &mut *watch;
        let Some(t) = prs.get_mut(&r.key) else {
            return;
        };
        t.reading = false;
        let now = Instant::now();
        // Another pull request by now: this answer is not about it.
        if t.seen.as_ref().is_none_or(|p| p.number != r.number || !p.open) {
            return;
        }
        let facts = match facts {
            Ok(f) => f,
            Err(e) => {
                tracing::debug!("signals: pull request {} not read: {e:?}", r.key);
                if t.read_at.is_none() && now < t.follow_until {
                    t.read_at = Some(now + PR_READ_RETRY);
                }
                return;
            }
        };
        let events = signal::fact_events(&mut t.known, &facts, t.quiet);
        t.quiet = false;
        if facts.checks_pending && t.read_at.is_none() && now < t.follow_until {
            t.read_at = Some(now + CHECKS_EVERY);
        }
        let Some(session) = session else {
            return;
        };
        let subject = pr_subject(&session, repo, r.number);
        for (event, detail) in events {
            if pushed.len() < PUSHED_MAX {
                pushed.push(Pushed { session: session.clone(), event, subject: subject.clone(), detail });
            }
        }
    }
}

/// The review and the checks of an open pull request (blocking: two or three GitHub calls).
fn pr_facts(r: &PrRead, gh: crate::pr::Gh<'_>) -> Result<PrFacts, ProtoError> {
    let gate = crate::pr::gate(&r.root, gh.clone(), r.number)?;
    // The review as the app shows it (latest review per reviewer), of this pull request.
    let status = crate::pr::status(&r.root, gh)?.filter(|p| p.number == r.number);
    let checks: Vec<_> = gate.checks.iter().filter(|c| c.state != PrCheckState::Skipped).collect();
    Ok(PrFacts {
        head: gate.head_sha,
        approved: status.as_ref().is_some_and(|p| p.approved),
        changes_requested: status.as_ref().is_some_and(|p| p.changes_requested),
        checks_pending: checks.iter().any(|c| c.state == PrCheckState::Pending),
        checks_failed: checks
            .iter()
            .filter(|c| c.state == PrCheckState::Failed)
            .map(|c| c.name.clone())
            .collect(),
        checks_total: checks.len(),
    })
}
