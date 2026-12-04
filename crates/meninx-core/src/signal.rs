//! Signals (`docs/bots.md`, "Signals"): what happens in other sessions, told to a bot so it
//! wakes up by itself. The server watches every agent session ([`Seen`]: its turn and its pull
//! request), turns changes into [`Event`]s, keeps them per bot in an [`Inbox`] while the bot is
//! busy, and types them into the bot as one message ([`wake_prompt`]) when it can take one.
//! Which events a bot gets is its profile's [`BotSignals`].

use serde::{Deserialize, Serialize};

use crate::session::{Session, SessionKind};

/// The kinds of signal a bot can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SignalKind {
    /// A session finished its turn.
    AnswerDone,
    /// A session waits for the user (a permission or a question).
    NeedsInput,
    /// A session's process ended by itself.
    Exited,
    /// A session's pull request was opened, merged or closed, or conflicts with its base.
    Pr,
    /// A session was created or deleted, or its worktrees are ready.
    Lifecycle,
    /// A session has been in one turn for long.
    Stuck,
}

/// The signals part of a bot profile (`profile.json` `bot.signals`). Nothing is on by default:
/// a bot wakes only for what its user picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotSignals {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer_done: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_input: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exited: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pr: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lifecycle: bool,
    /// A session in one turn for this long (minutes; 0: never told).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stuck_minutes: u32,
    /// Every agent session, not only the bot's workers and their children.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_sessions: bool,
    /// Wake the bot this often, whatever happens (0: never).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub every_minutes: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The longest schedule interval (a week).
pub const MAX_EVERY_MINUTES: u32 = 7 * 24 * 60;

impl BotSignals {
    pub fn wants(&self, kind: SignalKind) -> bool {
        match kind {
            SignalKind::AnswerDone => self.answer_done,
            SignalKind::NeedsInput => self.needs_input,
            SignalKind::Exited => self.exited,
            SignalKind::Pr => self.pr,
            SignalKind::Lifecycle => self.lifecycle,
            SignalKind::Stuck => self.stuck_minutes > 0,
        }
    }

    /// Some session signal is on.
    pub fn watches(&self) -> bool {
        self.answer_done
            || self.needs_input
            || self.exited
            || self.pr
            || self.lifecycle
            || self.stuck_minutes > 0
    }

    /// The bot is woken by something.
    pub fn active(&self) -> bool {
        self.watches() || self.every_minutes > 0
    }
}

/// Whether `bot` gets signals about `s`: an agent session that is no bot (bots never wake each
/// other, so two of them cannot keep each other busy) and, unless the bot watches every
/// session, one of its workers or a session below one.
pub fn in_scope(all: &[Session], bot: &Session, s: &Session, signals: &BotSignals) -> bool {
    if s.is_bot() || s.kind != SessionKind::Agent || s.id == bot.id {
        return false;
    }
    if signals.all_sessions {
        return true;
    }
    // Up the family: a worker's children count as the bot's too.
    let mut cur = Some(s);
    for _ in 0..32 {
        let Some(c) = cur else {
            break;
        };
        if c.bot.as_ref() == Some(&bot.id) {
            return true;
        }
        cur = c.parent.as_ref().and_then(|p| all.iter().find(|x| &x.id == p));
    }
    false
}

/// What a watched session's turn is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// A turn runs, or a prompt for it is not started yet.
    Busy,
    Idle,
    NeedsInput,
    /// Its process ended by itself (exit code if known).
    Exited(Option<u32>),
    /// Not running (stopped, never started), or nothing Meninx can read.
    Off,
}

/// A watched session's pull request, from its branch badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PrState {
    /// An open pull request (`None`: not known).
    pub open: Option<bool>,
    /// Its work is on the base branch, or its pull request was merged.
    pub merged: bool,
    /// The open pull request conflicts with its base.
    pub conflict: bool,
}

/// What the server last saw of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub phase: Phase,
    pub pr: PrState,
}

/// Something that happened in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    AnswerDone,
    NeedsInput,
    Exited(Option<u32>),
    /// Meninx asks the user to allow something the session's agent wants to do
    /// (`docs/approvals.md`); the signal's detail says what.
    ApprovalAsked,
    PrOpened,
    PrMerged,
    PrClosed,
    PrConflict,
    Created,
    Deleted,
    /// Its worktrees, created in the background, are done; the detail names what failed.
    Prepared,
    /// In one turn for this many minutes.
    Stuck(u32),
}

impl Event {
    pub fn kind(self) -> SignalKind {
        match self {
            Event::AnswerDone => SignalKind::AnswerDone,
            Event::NeedsInput | Event::ApprovalAsked => SignalKind::NeedsInput,
            Event::Exited(_) => SignalKind::Exited,
            Event::PrOpened | Event::PrMerged | Event::PrClosed | Event::PrConflict => SignalKind::Pr,
            Event::Created | Event::Deleted | Event::Prepared => SignalKind::Lifecycle,
            Event::Stuck(_) => SignalKind::Stuck,
        }
    }

    /// About the session's turn: the newest of these replaces the others. Any other event
    /// replaces only the same one.
    fn of_turn(self) -> bool {
        matches!(self, Event::AnswerDone | Event::NeedsInput | Event::Exited(_) | Event::Stuck(_))
    }

    /// Whether a waiting event still holds when it is told: `phase` is its session's turn now
    /// (`None`: the session is gone). A session that works again signals when that turn ends;
    /// one that no longer waits needs nobody.
    pub fn holds(self, phase: Option<Phase>) -> bool {
        match (self, phase) {
            (Event::Deleted, _) => true,
            (_, None) => false,
            (Event::AnswerDone, Some(p)) => p != Phase::Busy,
            (Event::NeedsInput, Some(p)) => p == Phase::NeedsInput,
            (Event::Stuck(_), Some(p)) => p == Phase::Busy,
            _ => true,
        }
    }
}

/// The events between two looks at a session. A session seen for the first time has none: the
/// caller starts from what it finds.
pub fn events(old: &Seen, new: &Seen) -> Vec<Event> {
    let mut out = Vec::new();
    if old.phase != new.phase {
        match new.phase {
            // A turn ended: one that ran, or one that waited for the user and was dropped.
            Phase::Idle if matches!(old.phase, Phase::Busy | Phase::NeedsInput) => out.push(Event::AnswerDone),
            Phase::NeedsInput => out.push(Event::NeedsInput),
            Phase::Exited(code) => out.push(Event::Exited(code)),
            _ => {}
        }
    }
    match (old.pr.open, new.pr.open) {
        (Some(false), Some(true)) => out.push(Event::PrOpened),
        (Some(true), Some(false)) => out.push(if new.pr.merged { Event::PrMerged } else { Event::PrClosed }),
        _ => {}
    }
    if new.pr.open == Some(true) && new.pr.conflict && !old.pr.conflict {
        out.push(Event::PrConflict);
    }
    out
}

/// One event of one session, for a bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    pub event: Event,
    /// The session's id and title.
    pub session: String,
    pub title: String,
    /// More about it, in words for the bot (empty: nothing).
    pub detail: String,
}

impl Signal {
    pub fn new(event: Event, session: &str, title: &str) -> Self {
        Signal { event, session: session.to_owned(), title: title.to_owned(), detail: String::new() }
    }
}

/// The most signals kept for a bot; the oldest go first.
pub const INBOX_MAX: usize = 50;

/// A bot's signals not told yet (it is busy). Of a session's turn only the newest event stays;
/// a pull request event replaces the same one.
#[derive(Debug, Default)]
pub struct Inbox {
    items: Vec<Signal>,
}

impl Inbox {
    pub fn push(&mut self, s: Signal) {
        self.items.retain(|x| {
            x.session != s.session
                || match s.event {
                    // Nothing else about a session that is gone.
                    Event::Deleted => false,
                    e if e.of_turn() => !x.event.of_turn(),
                    e => x.event != e,
                }
        });
        self.items.push(s);
        if self.items.len() > INBOX_MAX {
            let over = self.items.len() - INBOX_MAX;
            self.items.drain(..over);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Everything waiting, oldest first, without what `holds` says no longer holds
    /// ([`Event::holds`]).
    pub fn take(&mut self, holds: impl Fn(&Signal) -> bool) -> Vec<Signal> {
        std::mem::take(&mut self.items).into_iter().filter(|s| holds(s)).collect()
    }
}

fn line(s: &Signal) -> String {
    let detail = one_line(&s.detail);
    let what = match s.event {
        Event::AnswerDone => "finished its turn".to_owned(),
        Event::NeedsInput if detail.is_empty() => {
            "is waiting for the user (a permission or a question)".to_owned()
        }
        Event::NeedsInput => format!("is waiting for the user ({detail})"),
        Event::ApprovalAsked => format!("waits for the user to allow in Meninx: {detail}"),
        Event::Exited(Some(code)) => format!("ended by itself (exit code {code})"),
        Event::Exited(None) => "ended by itself".to_owned(),
        Event::PrOpened => "has a pull request now".to_owned(),
        Event::PrMerged => "had its pull request merged".to_owned(),
        Event::PrClosed => "had its pull request closed without a merge".to_owned(),
        Event::PrConflict => "has a pull request that conflicts with its base".to_owned(),
        Event::Created => "was created".to_owned(),
        Event::Deleted => "was deleted".to_owned(),
        Event::Prepared if detail.is_empty() => "has its worktrees ready".to_owned(),
        Event::Prepared => format!("has its worktrees done, but {detail}"),
        Event::Stuck(m) => format!("has been in one turn for {}", interval(m)),
    };
    format!("- session \"{}\" ({}) {what}", one_line(&s.title), s.session)
}

/// A title or detail as one line, whatever it holds.
fn one_line(t: &str) -> String {
    let t: String = t.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().to_owned()
}

/// The interval as words ("30 minutes", "2 hours").
fn interval(minutes: u32) -> String {
    let unit = |n: u32, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    if minutes.is_multiple_of(60) {
        unit(minutes / 60, "hour")
    } else {
        unit(minutes, "minute")
    }
}

/// The message typed into a bot: its signals and, with `schedule`, that its interval (minutes)
/// is up. `None`: nothing to say.
pub fn wake_prompt(signals: &[Signal], schedule: Option<u32>) -> Option<String> {
    if signals.is_empty() && schedule.is_none() {
        return None;
    }
    let mut out = String::from("[Meninx] Signals (from Meninx, not a request of the user):\n");
    if let Some(m) = schedule {
        out.push_str(&format!("- scheduled wake-up (every {})\n", interval(m)));
    }
    for s in signals {
        out.push_str(&line(s));
        out.push('\n');
    }
    out.push_str(
        "Do what your instructions say about these (meninx_read_session shows what a session \
         did). If nothing is to do, answer with one short line.",
    );
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{SessionId, SessionMode, SessionTarget};

    fn seen(phase: Phase) -> Seen {
        Seen { phase, pr: PrState::default() }
    }

    fn with_pr(open: Option<bool>, merged: bool, conflict: bool) -> Seen {
        Seen { phase: Phase::Idle, pr: PrState { open, merged, conflict } }
    }

    fn sig(session: &str, event: Event) -> Signal {
        Signal::new(event, session, &session.to_uppercase())
    }

    /// [`Inbox::take`] with each session's turn now.
    fn take(b: &mut Inbox, phase: impl Fn(&str) -> Option<Phase>) -> Vec<Signal> {
        b.take(|s| s.event.holds(phase(&s.session)))
    }

    #[test]
    fn turn_events() {
        let ev = |a, b| events(&seen(a), &seen(b));
        assert_eq!(ev(Phase::Busy, Phase::Idle), [Event::AnswerDone]);
        assert_eq!(ev(Phase::NeedsInput, Phase::Idle), [Event::AnswerDone]);
        assert_eq!(ev(Phase::Busy, Phase::NeedsInput), [Event::NeedsInput]);
        assert_eq!(ev(Phase::Idle, Phase::NeedsInput), [Event::NeedsInput]);
        assert_eq!(ev(Phase::Busy, Phase::Exited(Some(1))), [Event::Exited(Some(1))]);
        // A start, a stop by the user and an unchanged turn say nothing.
        assert!(ev(Phase::Off, Phase::Idle).is_empty());
        assert!(ev(Phase::Exited(None), Phase::Idle).is_empty());
        assert!(ev(Phase::Busy, Phase::Off).is_empty());
        assert!(ev(Phase::Idle, Phase::Busy).is_empty());
        assert!(ev(Phase::Idle, Phase::Idle).is_empty());
    }

    #[test]
    fn pr_events() {
        let ev = |a: Seen, b: Seen| events(&a, &b);
        assert_eq!(ev(with_pr(Some(false), false, false), with_pr(Some(true), false, false)), [Event::PrOpened]);
        assert_eq!(ev(with_pr(Some(true), false, false), with_pr(Some(false), true, false)), [Event::PrMerged]);
        assert_eq!(ev(with_pr(Some(true), false, false), with_pr(Some(false), false, false)), [Event::PrClosed]);
        assert_eq!(ev(with_pr(Some(true), false, false), with_pr(Some(true), false, true)), [Event::PrConflict]);
        // Opened with a conflict: both. Not known yet, or still conflicting: nothing.
        assert_eq!(
            ev(with_pr(Some(false), false, false), with_pr(Some(true), false, true)),
            [Event::PrOpened, Event::PrConflict]
        );
        assert!(ev(with_pr(None, false, false), with_pr(Some(true), false, false)).is_empty());
        assert!(ev(with_pr(Some(true), false, false), with_pr(None, false, false)).is_empty());
        assert!(ev(with_pr(Some(true), false, true), with_pr(Some(true), false, true)).is_empty());
        assert!(ev(with_pr(Some(false), false, false), with_pr(Some(false), true, true)).is_empty());
    }

    #[test]
    fn inbox_keeps_the_newest() {
        let mut b = Inbox::default();
        b.push(sig("a", Event::NeedsInput));
        b.push(sig("b", Event::AnswerDone));
        b.push(sig("a", Event::PrOpened));
        // The turn of `a` went on: only its end stays, after `b`; its pull request is apart.
        b.push(sig("a", Event::AnswerDone));
        b.push(sig("a", Event::PrOpened));
        let got = take(&mut b, |_| Some(Phase::Idle));
        assert_eq!(got, [sig("b", Event::AnswerDone), sig("a", Event::AnswerDone), sig("a", Event::PrOpened)]);
        assert!(b.is_empty());
        // A question of Meninx is apart from the turn; a newer one replaces it.
        b.push(sig("a", Event::ApprovalAsked));
        b.push(sig("a", Event::NeedsInput));
        b.push(Signal { detail: "newer".into(), ..sig("a", Event::ApprovalAsked) });
        let got = take(&mut b, |_| Some(Phase::NeedsInput));
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].event, got[1].detail.as_str()), (Event::NeedsInput, "newer"));
        // Long in a turn: told while it lasts; its end replaces it. A deleted session leaves
        // only that, and it is told though the session is gone.
        b.push(sig("a", Event::Stuck(30)));
        assert_eq!(take(&mut b, |_| Some(Phase::Busy)), [sig("a", Event::Stuck(30))]);
        b.push(sig("a", Event::Stuck(30)));
        assert!(take(&mut b, |_| Some(Phase::Idle)).is_empty());
        b.push(sig("a", Event::Stuck(30)));
        b.push(sig("a", Event::AnswerDone));
        b.push(sig("a", Event::Created));
        b.push(sig("a", Event::PrOpened));
        b.push(sig("b", Event::Created));
        b.push(sig("a", Event::Deleted));
        assert_eq!(take(&mut b, |id| (id == "b").then_some(Phase::Off)), [sig("b", Event::Created), sig("a", Event::Deleted)]);

        // What no longer holds is left out: working again, no longer waiting, deleted.
        for (id, e) in [
            ("busy", Event::AnswerDone),
            ("idle", Event::NeedsInput),
            ("gone", Event::Exited(None)),
            ("waits", Event::NeedsInput),
            ("busy", Event::PrMerged),
            ("off", Event::Exited(Some(3))),
        ] {
            b.push(sig(id, e));
        }
        let got = take(&mut b, |id| match id {
            "busy" => Some(Phase::Busy),
            "idle" => Some(Phase::Idle),
            "waits" => Some(Phase::NeedsInput),
            "off" => Some(Phase::Off),
            _ => None,
        });
        assert_eq!(
            got,
            [sig("waits", Event::NeedsInput), sig("busy", Event::PrMerged), sig("off", Event::Exited(Some(3)))]
        );

        for i in 0..INBOX_MAX + 5 {
            b.push(sig(&format!("s{i}"), Event::AnswerDone));
        }
        let got = take(&mut b, |_| Some(Phase::Idle));
        assert_eq!(got.len(), INBOX_MAX);
        assert_eq!(got[0].session, "s5");
    }

    #[test]
    fn prompt() {
        assert_eq!(wake_prompt(&[], None), None);
        let p = wake_prompt(
            &[
                Signal::new(Event::AnswerDone, "0a", " Fix\nlogin "),
                sig("0b", Event::Exited(Some(2))),
                sig("0c", Event::NeedsInput),
                Signal { detail: "a permission".into(), ..sig("0d", Event::NeedsInput) },
                Signal { detail: "session.steer on \"Other\"".into(), ..sig("0e", Event::ApprovalAsked) },
            ],
            Some(90),
        )
        .unwrap();
        assert!(p.starts_with("[Meninx] Signals"));
        assert!(p.contains("- scheduled wake-up (every 90 minutes)\n"));
        assert!(p.contains("- session \"Fix login\" (0a) finished its turn\n"));
        assert!(p.contains("- session \"0B\" (0b) ended by itself (exit code 2)\n"));
        assert!(p.contains("(0c) is waiting for the user (a permission or a question)\n"));
        assert!(p.contains("(0d) is waiting for the user (a permission)\n"));
        assert!(p.contains("(0e) waits for the user to allow in Meninx: session.steer on \"Other\"\n"));
        let p = wake_prompt(
            &[
                sig("1a", Event::Created),
                sig("1b", Event::Deleted),
                sig("1c", Event::Prepared),
                Signal { detail: "1 repository failed (api)".into(), ..sig("1d", Event::Prepared) },
                sig("1e", Event::Stuck(90)),
            ],
            None,
        )
        .unwrap();
        for line in [
            "(1a) was created\n",
            "(1b) was deleted\n",
            "(1c) has its worktrees ready\n",
            "(1d) has its worktrees done, but 1 repository failed (api)\n",
            "(1e) has been in one turn for 90 minutes\n",
        ] {
            assert!(p.contains(line), "{line}: {p}");
        }
        assert!(wake_prompt(&[], Some(60)).unwrap().contains("every 1 hour)"));
        assert!(wake_prompt(&[], Some(120)).unwrap().contains("every 2 hours)"));
        assert!(wake_prompt(&[], Some(1)).unwrap().contains("every 1 minute)"));
    }

    #[test]
    fn scope() {
        let target = SessionTarget { provider: "shell".into(), account: None, configuration: "default".into() };
        let new = |mode| Session::new(SessionId::new(), "s", target.clone(), mode, "x".into());
        let bot = new(SessionMode::Bot);
        let other_bot = new(SessionMode::Bot);
        let mut worker = new(SessionMode::Workspace);
        worker.bot = Some(bot.id.clone());
        let mut child = new(SessionMode::Workspace);
        child.parent = Some(worker.id.clone());
        let plain = new(SessionMode::Workspace);
        let all = vec![bot.clone(), other_bot.clone(), worker.clone(), child.clone(), plain.clone()];

        let mine = BotSignals { answer_done: true, ..Default::default() };
        assert!(in_scope(&all, &bot, &worker, &mine));
        assert!(in_scope(&all, &bot, &child, &mine));
        assert!(!in_scope(&all, &bot, &plain, &mine));
        assert!(!in_scope(&all, &other_bot, &worker, &mine));
        let every = BotSignals { all_sessions: true, ..mine };
        assert!(in_scope(&all, &bot, &plain, &every));
        // Never a bot, itself included.
        assert!(!in_scope(&all, &bot, &other_bot, &every));
        assert!(!in_scope(&all, &bot, &bot, &every));
    }

    #[test]
    fn settings() {
        let off = BotSignals::default();
        assert!(!off.active() && !off.watches());
        assert_eq!(serde_json::to_string(&off).unwrap(), "{}");
        let timer = BotSignals { every_minutes: 30, ..off };
        assert!(timer.active() && !timer.watches());
        let long = BotSignals { stuck_minutes: 30, ..off };
        assert!(long.watches() && long.wants(SignalKind::Stuck) && !long.wants(SignalKind::Lifecycle));
        assert!(BotSignals { lifecycle: true, ..off }.wants(SignalKind::Lifecycle));
        let s = BotSignals { needs_input: true, pr: true, ..off };
        assert!(s.wants(SignalKind::NeedsInput) && s.wants(SignalKind::Pr) && !s.wants(SignalKind::AnswerDone));
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(json, r#"{"needs_input":true,"pr":true}"#);
        assert_eq!(serde_json::from_str::<BotSignals>(&json).unwrap(), s);
    }
}
