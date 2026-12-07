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
    /// A session's pull request was opened, merged or closed, conflicts with its base, was
    /// reviewed or commented on, or its checks are done.
    Pr,
    /// A session was created or deleted, or its worktrees are ready.
    Lifecycle,
    /// A session has been in one turn for long.
    Stuck,
    /// A session's commits were pushed or landed on a target, or a merge left conflicts.
    Git,
    /// A terminal the user (or the agent) opened in a session ended by itself.
    Terminal,
    /// A line the bot's own hook wrote ([`crate::signal_hook`]).
    Hook,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub git: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminals: bool,
    /// A session in one turn for this long (minutes; 0: never told).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stuck_minutes: u32,
    /// Every agent session, not only the bot's workers and their children.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_sessions: bool,
    /// Wake the bot this often, whatever happens (0: never).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub every_minutes: u32,
    /// Wake the bot every day at this minute of the day in UTC (the app shows and sets it in
    /// the user's time; `None`: never).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_at: Option<u16>,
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
            SignalKind::Git => self.git,
            SignalKind::Terminal => self.terminals,
            SignalKind::Hook => true,
        }
    }

    /// Some session signal is on.
    pub fn watches(&self) -> bool {
        self.answer_done
            || self.needs_input
            || self.exited
            || self.pr
            || self.lifecycle
            || self.git
            || self.terminals
            || self.stuck_minutes > 0
    }

    /// The bot is woken by something.
    pub fn active(&self) -> bool {
        self.watches() || self.every_minutes > 0 || self.daily_at.is_some()
    }
}

/// Whether the daily time `at` (a minute of the day, UTC) came between two looks at the clock
/// (unix seconds; `last` excluded, `now` included). Looks more than a day apart count once.
pub fn daily_due(last: u64, now: u64, at: u16) -> bool {
    if now <= last {
        return false;
    }
    let at = u64::from(at % 1440) * 60;
    // The first such time after `last`.
    let day = last - last % 86_400;
    let next = if day + at > last { day + at } else { day + 86_400 + at };
    next <= now
}

/// A schedule that is up, for [`wake_prompt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    /// The interval (minutes).
    Every(u32),
    /// The daily time.
    Daily,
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

/// The pull request of one repo of a watched session, as GitHub last reported it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrSeen {
    pub number: u64,
    pub open: bool,
    /// Closed by a merge.
    pub merged: bool,
    /// It conflicts with its base.
    pub conflict: bool,
    /// Its head commit.
    pub head: String,
    /// GitHub's time of its last change (a review, a comment, a push, ...).
    pub updated: String,
    /// Comments on it (conversation and review comments).
    pub comments: u32,
}

/// What GitHub says of an open pull request beyond [`PrSeen`], read when it changed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrFacts {
    /// The head commit the checks are of.
    pub head: String,
    /// At least one approval and no change request.
    pub approved: bool,
    pub changes_requested: bool,
    /// Checks still run (or are expected).
    pub checks_pending: bool,
    /// The checks that failed.
    pub checks_failed: Vec<String>,
    /// Checks that ran (skipped ones left out).
    pub checks_total: usize,
}

/// What was already told (or found at the first look) of a pull request's [`PrFacts`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrKnown {
    /// (approved, changes requested); `None`: not read yet.
    review: Option<(bool, bool)>,
    /// The head commit whose check result is known.
    checks_head: String,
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
    PrApproved,
    PrChangesRequested,
    /// New comments on its pull request.
    PrComments,
    /// Every check of the pull request's head commit is done and passed.
    ChecksPassed,
    /// The checks are done and some failed (the detail names them).
    ChecksFailed,
    Created,
    Deleted,
    /// Its worktrees, created in the background, are done; the detail names what failed.
    Prepared,
    /// In one turn for this many minutes.
    Stuck(u32),
    /// Its commits were pushed.
    Pushed,
    /// All its work is now on this target.
    Landed(Target),
    /// A merge in its worktree stopped at conflicts (the detail: where and which files).
    MergeConflicts,
    /// One of its terminals (the subject names it) ended by itself.
    TerminalExited(Option<u32>),
    /// A line of the bot's hook that is about no event ([`Signal::text`]).
    Note,
}

/// Where a session's work can land, nearest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    /// Its parent session's branch.
    Parent,
    /// The base branch, locally only so far.
    LocalBase,
    /// The base branch on the remote.
    Base,
}

/// A watched session's commits, from its branch badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GitSeen {
    /// Commits to push.
    pub ahead: u32,
    /// The farthest target that has all its work.
    pub landed: Option<Target>,
}

/// The events between two looks at a session's commits.
pub fn git_events(old: &GitSeen, new: &GitSeen) -> Vec<Event> {
    let mut out = Vec::new();
    if let Some(t) = new.landed.filter(|t| old.landed.is_none_or(|o| *t > o)) {
        out.push(Event::Landed(t));
    } else if old.ahead > 0 && new.ahead == 0 && old.landed == new.landed {
        out.push(Event::Pushed);
    }
    out
}

impl Event {
    pub fn kind(self) -> SignalKind {
        match self {
            Event::AnswerDone => SignalKind::AnswerDone,
            Event::NeedsInput | Event::ApprovalAsked => SignalKind::NeedsInput,
            Event::Exited(_) => SignalKind::Exited,
            Event::PrOpened
            | Event::PrMerged
            | Event::PrClosed
            | Event::PrConflict
            | Event::PrApproved
            | Event::PrChangesRequested
            | Event::PrComments
            | Event::ChecksPassed
            | Event::ChecksFailed => SignalKind::Pr,
            Event::Created | Event::Deleted | Event::Prepared => SignalKind::Lifecycle,
            Event::Stuck(_) => SignalKind::Stuck,
            Event::Pushed | Event::Landed(_) | Event::MergeConflicts => SignalKind::Git,
            Event::TerminalExited(_) => SignalKind::Terminal,
            Event::Note => SignalKind::Hook,
        }
    }

    /// The event's name for a hook (`docs/bots.md`, "Hook").
    pub fn name(self) -> &'static str {
        match self {
            Event::AnswerDone => "answer_done",
            Event::NeedsInput => "needs_input",
            Event::Exited(_) => "exited",
            Event::ApprovalAsked => "approval_asked",
            Event::PrOpened => "pr_opened",
            Event::PrMerged => "pr_merged",
            Event::PrClosed => "pr_closed",
            Event::PrConflict => "pr_conflict",
            Event::PrApproved => "pr_approved",
            Event::PrChangesRequested => "pr_changes_requested",
            Event::PrComments => "pr_comments",
            Event::ChecksPassed => "checks_passed",
            Event::ChecksFailed => "checks_failed",
            Event::Created => "created",
            Event::Deleted => "deleted",
            Event::Prepared => "prepared",
            Event::Stuck(_) => "stuck",
            Event::Pushed => "pushed",
            Event::Landed(_) => "landed",
            Event::MergeConflicts => "merge_conflicts",
            Event::TerminalExited(_) => "terminal_exited",
            Event::Note => "note",
        }
    }

    /// About the session's turn: the newest of these replaces the others. Any other event
    /// replaces only the same one about the same thing ([`Signal::subject`]).
    fn of_turn(self) -> bool {
        matches!(self, Event::AnswerDone | Event::NeedsInput | Event::Exited(_) | Event::Stuck(_))
    }

    /// Whether a waiting event still holds when it is told: `phase` is its session's turn now
    /// (`None`: the session is gone). A session that works again signals when that turn ends;
    /// one that no longer waits needs nobody.
    pub fn holds(self, phase: Option<Phase>) -> bool {
        match (self, phase) {
            (Event::Deleted | Event::Note, _) => true,
            (_, None) => false,
            (Event::AnswerDone, Some(p)) => p != Phase::Busy,
            (Event::NeedsInput, Some(p)) => p == Phase::NeedsInput,
            (Event::Stuck(_), Some(p)) => p == Phase::Busy,
            _ => true,
        }
    }
}

/// The event between two looks at a session's turn. A session seen for the first time has
/// none: the caller starts from what it finds.
pub fn turn_event(old: Phase, new: Phase) -> Option<Event> {
    if old == new {
        return None;
    }
    match new {
        // A turn ended: one that ran, or one that waited for the user and was dropped.
        Phase::Idle if matches!(old, Phase::Busy | Phase::NeedsInput) => Some(Event::AnswerDone),
        Phase::NeedsInput => Some(Event::NeedsInput),
        Phase::Exited(code) => Some(Event::Exited(code)),
        _ => None,
    }
}

/// The events between two looks at a repo's pull request (`None`: it has none). A repo seen
/// for the first time has none: the caller starts from what it finds.
pub fn pr_events(old: Option<&PrSeen>, new: Option<&PrSeen>) -> Vec<Event> {
    let mut out = Vec::new();
    let Some(new) = new else {
        return out;
    };
    // The same pull request as before (not a new one of the branch).
    let before = old.filter(|o| o.number == new.number);
    if new.open && !before.is_some_and(|o| o.open) {
        out.push(Event::PrOpened);
    }
    if !new.open && before.is_some_and(|o| o.open) {
        out.push(if new.merged { Event::PrMerged } else { Event::PrClosed });
    }
    if new.open && new.conflict && !before.is_some_and(|o| o.conflict) {
        out.push(Event::PrConflict);
    }
    if before.is_some_and(|o| new.comments > o.comments) {
        out.push(Event::PrComments);
    }
    out
}

/// Whether an open pull request changed since the last look, so that its [`PrFacts`] are
/// worth reading again: a new one, a push, anything GitHub counts as an update.
pub fn pr_changed(old: Option<&PrSeen>, new: &PrSeen) -> bool {
    new.open
        && !old.is_some_and(|o| o.number == new.number && o.open && o.head == new.head && o.updated == new.updated)
}

/// The events of newly read `facts` against what is `known` (updated), each with its detail.
/// `quiet`: the first look at a pull request that was there before: nothing happened yet.
pub fn fact_events(known: &mut PrKnown, facts: &PrFacts, quiet: bool) -> Vec<(Event, String)> {
    let mut out = Vec::new();
    let now = (facts.approved, facts.changes_requested);
    let was = known.review.unwrap_or(if quiet { now } else { (false, false) });
    if now.1 && !was.1 {
        out.push((Event::PrChangesRequested, String::new()));
    } else if now.0 && !was.0 {
        out.push((Event::PrApproved, String::new()));
    }
    known.review = Some(now);
    if !facts.checks_pending && known.checks_head != facts.head {
        known.checks_head = facts.head.clone();
        if !quiet && facts.checks_total > 0 {
            out.push(if facts.checks_failed.is_empty() {
                (Event::ChecksPassed, String::new())
            } else {
                (Event::ChecksFailed, facts.checks_failed.join(", "))
            });
        }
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
    /// What of the session it is about, when not the session itself: its pull request
    /// (`#12 in api`).
    pub subject: String,
    /// More about it, in words for the bot (empty: nothing).
    pub detail: String,
    /// The line as the bot's hook worded it (empty: Meninx's own words).
    pub text: String,
}

impl Signal {
    pub fn new(event: Event, session: &str, title: &str) -> Self {
        Signal {
            event,
            session: session.to_owned(),
            title: title.to_owned(),
            subject: String::new(),
            detail: String::new(),
            text: String::new(),
        }
    }

    /// A line of a hook that is about no event.
    pub fn note(text: &str) -> Self {
        Signal { text: text.to_owned(), ..Signal::new(Event::Note, "", "") }
    }

    /// The line a bot reads for this signal.
    pub fn line(&self) -> String {
        line(self)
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
                    // A hook's own lines are all kept.
                    Event::Note => true,
                    e if e.of_turn() => !x.event.of_turn(),
                    e => {
                        std::mem::discriminant(&x.event) != std::mem::discriminant(&e) || x.subject != s.subject
                    }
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
    if !s.text.trim().is_empty() {
        // The hook's words, kept in the list's shape: further lines are indented.
        return format!("- {}", s.text.trim().replace('\n', "\n  "));
    }
    let detail = one_line(&s.detail);
    let pr = match one_line(&s.subject) {
        p if p.is_empty() => "its pull request".to_owned(),
        p => format!("pull request {p}"),
    };
    let what = match s.event {
        Event::AnswerDone => "finished its turn".to_owned(),
        Event::NeedsInput if detail.is_empty() => {
            "is waiting for the user (a permission or a question)".to_owned()
        }
        Event::NeedsInput => format!("is waiting for the user ({detail})"),
        Event::ApprovalAsked => format!("waits for the user to allow in Meninx: {detail}"),
        Event::Exited(Some(code)) => format!("ended by itself (exit code {code})"),
        Event::Exited(None) => "ended by itself".to_owned(),
        Event::PrOpened if detail.is_empty() => format!("opened {pr}"),
        Event::PrOpened => format!("opened {pr}: {detail}"),
        Event::PrMerged => format!("had {pr} merged"),
        Event::PrClosed => format!("had {pr} closed without a merge"),
        Event::PrConflict => format!("has conflicts with the base in {pr}"),
        Event::PrApproved => format!("had {pr} approved"),
        Event::PrChangesRequested => format!("was asked for changes in a review of {pr}"),
        Event::PrComments => format!("has new comments on {pr}"),
        Event::ChecksPassed => format!("has all checks passed on {pr}"),
        Event::ChecksFailed => format!("has failed checks on {pr}: {detail}"),
        Event::Created => "was created".to_owned(),
        Event::Deleted => "was deleted".to_owned(),
        Event::Prepared if detail.is_empty() => "has its worktrees ready".to_owned(),
        Event::Prepared => format!("has its worktrees done, but {detail}"),
        Event::Stuck(m) => format!("has been in one turn for {}", interval(m)),
        Event::Pushed => "pushed its commits".to_owned(),
        Event::Landed(Target::Parent) => "has all its work merged into its parent session's branch".to_owned(),
        Event::Landed(Target::LocalBase) => "has all its work on the local base branch (not pushed yet)".to_owned(),
        Event::Landed(Target::Base) => "has all its work on the remote's base branch".to_owned(),
        Event::MergeConflicts => format!("has a merge stopped at conflicts to resolve: {detail}"),
        Event::TerminalExited(code) => format!(
            "had its terminal \"{}\" end by itself{}",
            one_line(&s.subject),
            code.map(|c| format!(" (exit code {c})")).unwrap_or_default()
        ),
        // Without words there is nothing to say (a hook's note always has some).
        Event::Note => return String::from("- (an empty note of your hook)"),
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

/// The message typed into a bot: its signals and the schedules that are up (`timers`).
/// `None`: nothing to say.
pub fn wake_prompt(signals: &[Signal], timers: &[Timer]) -> Option<String> {
    if signals.is_empty() && timers.is_empty() {
        return None;
    }
    let mut out = String::from("[Meninx] Signals (from Meninx, not a request of the user):\n");
    for t in timers {
        match t {
            Timer::Every(m) => out.push_str(&format!("- scheduled wake-up (every {})\n", interval(*m))),
            Timer::Daily => out.push_str("- scheduled wake-up (your daily time)\n"),
        }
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

    fn pr(f: impl FnOnce(&mut PrSeen)) -> PrSeen {
        let mut p = PrSeen { number: 12, open: true, head: "h1".into(), updated: "t1".into(), ..Default::default() };
        f(&mut p);
        p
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
        let ev = turn_event;
        assert_eq!(ev(Phase::Busy, Phase::Idle), Some(Event::AnswerDone));
        assert_eq!(ev(Phase::NeedsInput, Phase::Idle), Some(Event::AnswerDone));
        assert_eq!(ev(Phase::Busy, Phase::NeedsInput), Some(Event::NeedsInput));
        assert_eq!(ev(Phase::Idle, Phase::NeedsInput), Some(Event::NeedsInput));
        assert_eq!(ev(Phase::Busy, Phase::Exited(Some(1))), Some(Event::Exited(Some(1))));
        // A start, a stop by the user and an unchanged turn say nothing.
        assert_eq!(ev(Phase::Off, Phase::Idle), None);
        assert_eq!(ev(Phase::Exited(None), Phase::Idle), None);
        assert_eq!(ev(Phase::Busy, Phase::Off), None);
        assert_eq!(ev(Phase::Idle, Phase::Busy), None);
        assert_eq!(ev(Phase::Idle, Phase::Idle), None);
    }

    #[test]
    fn pull_request_events() {
        let ev = |a: Option<PrSeen>, b: Option<PrSeen>| pr_events(a.as_ref(), b.as_ref());
        let open = pr(|_| {});
        assert_eq!(ev(None, Some(open.clone())), [Event::PrOpened]);
        assert_eq!(ev(Some(open.clone()), Some(pr(|p| (p.open, p.merged) = (false, true)))), [Event::PrMerged]);
        assert_eq!(ev(Some(open.clone()), Some(pr(|p| p.open = false))), [Event::PrClosed]);
        assert_eq!(ev(Some(open.clone()), Some(pr(|p| p.conflict = true))), [Event::PrConflict]);
        assert_eq!(ev(Some(open.clone()), Some(pr(|p| p.comments = 2))), [Event::PrComments]);
        // Opened with a conflict: both. Another pull request of the branch, or one opened
        // again: opened.
        assert_eq!(ev(None, Some(pr(|p| p.conflict = true))), [Event::PrOpened, Event::PrConflict]);
        assert_eq!(ev(Some(pr(|p| p.comments = 5)), Some(pr(|p| p.number = 13))), [Event::PrOpened]);
        assert_eq!(ev(Some(pr(|p| p.open = false)), Some(open.clone())), [Event::PrOpened]);
        // Unchanged, still conflicting, gone, closed before it was seen: nothing.
        assert!(ev(Some(open.clone()), Some(open.clone())).is_empty());
        assert!(ev(Some(pr(|p| p.conflict = true)), Some(pr(|p| p.conflict = true))).is_empty());
        assert!(ev(Some(open.clone()), None).is_empty());
        assert!(ev(None, Some(pr(|p| (p.open, p.merged) = (false, true)))).is_empty());

        assert!(pr_changed(None, &open));
        assert!(!pr_changed(Some(&open), &open));
        assert!(pr_changed(Some(&open), &pr(|p| p.updated = "t2".into())));
        assert!(pr_changed(Some(&open), &pr(|p| p.head = "h2".into())));
        assert!(pr_changed(Some(&open), &pr(|p| p.number = 13)));
        assert!(!pr_changed(Some(&open), &pr(|p| (p.open, p.updated) = (false, "t2".into()))));
    }

    #[test]
    fn review_and_check_events() {
        let facts = |f: fn(&mut PrFacts)| {
            let mut x = PrFacts { head: "h1".into(), ..Default::default() };
            f(&mut x);
            x
        };
        let names = |v: Vec<(Event, String)>| v.into_iter().map(|(e, _)| e).collect::<Vec<_>>();
        // A new pull request: its checks run, then pass; a review approves it once.
        let mut k = PrKnown::default();
        assert!(fact_events(&mut k, &facts(|f| f.checks_pending = true), false).is_empty());
        let passed = facts(|f| (f.checks_total, f.approved) = (3, true));
        assert_eq!(names(fact_events(&mut k, &passed, false)), [Event::PrApproved, Event::ChecksPassed]);
        assert!(fact_events(&mut k, &passed, false).is_empty(), "told once");
        // A push: the new head's checks fail by name; the change request is told once, and an
        // approval after it again.
        let failed = facts(|f| {
            f.head = "h2".into();
            f.checks_total = 3;
            f.checks_failed = vec!["test".into(), "lint".into()];
            f.changes_requested = true;
        });
        assert_eq!(
            fact_events(&mut k, &failed, false),
            [(Event::PrChangesRequested, String::new()), (Event::ChecksFailed, "test, lint".into())]
        );
        assert!(fact_events(&mut k, &failed, false).is_empty());
        let fixed = facts(|f| (f.head, f.checks_total, f.approved) = ("h3".into(), 3, true));
        assert_eq!(names(fact_events(&mut k, &fixed, false)), [Event::PrApproved, Event::ChecksPassed]);
        // No checks at all: nothing to tell.
        let mut k = PrKnown::default();
        assert!(fact_events(&mut k, &facts(|_| {}), false).is_empty());
        // A pull request that was there before: what it shows at the first look is not news,
        // what changes afterwards is. Checks still running then are told when they end.
        let mut k = PrKnown::default();
        assert!(fact_events(&mut k, &passed, true).is_empty());
        assert!(fact_events(&mut k, &passed, false).is_empty());
        assert_eq!(names(fact_events(&mut k, &failed, false)), [Event::PrChangesRequested, Event::ChecksFailed]);
        let mut k = PrKnown::default();
        assert!(fact_events(&mut k, &facts(|f| f.checks_pending = true), true).is_empty());
        assert_eq!(names(fact_events(&mut k, &facts(|f| f.checks_total = 1), false)), [Event::ChecksPassed]);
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
        // Two repos' pull requests are apart; the same one's event replaces itself.
        let of = |subject: &str| Signal { subject: subject.into(), ..sig("a", Event::PrComments) };
        b.push(of("#1 in api"));
        b.push(of("#7 in web"));
        b.push(of("#1 in api"));
        assert_eq!(take(&mut b, |_| Some(Phase::Idle)), [of("#7 in web"), of("#1 in api")]);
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
        assert_eq!(wake_prompt(&[], &[]), None);
        let p = wake_prompt(
            &[
                Signal::new(Event::AnswerDone, "0a", " Fix\nlogin "),
                sig("0b", Event::Exited(Some(2))),
                sig("0c", Event::NeedsInput),
                Signal { detail: "a permission".into(), ..sig("0d", Event::NeedsInput) },
                Signal { detail: "session.steer on \"Other\"".into(), ..sig("0e", Event::ApprovalAsked) },
            ],
            &[Timer::Every(90), Timer::Daily],
        )
        .unwrap();
        assert!(p.starts_with("[Meninx] Signals"));
        assert!(p.contains("- scheduled wake-up (every 90 minutes)\n- scheduled wake-up (your daily time)\n"));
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
            &[],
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
        let of = |e, detail: &str| Signal { subject: "#12 in api".into(), detail: detail.into(), ..sig("2a", e) };
        let p = wake_prompt(
            &[
                of(Event::PrOpened, "https://example.com/pull/12"),
                of(Event::PrMerged, ""),
                of(Event::PrChangesRequested, ""),
                of(Event::PrComments, ""),
                of(Event::ChecksFailed, "test, lint"),
                sig("2b", Event::ChecksPassed),
            ],
            &[],
        )
        .unwrap();
        for line in [
            "(2a) opened pull request #12 in api: https://example.com/pull/12\n",
            "(2a) had pull request #12 in api merged\n",
            "(2a) was asked for changes in a review of pull request #12 in api\n",
            "(2a) has new comments on pull request #12 in api\n",
            "(2a) has failed checks on pull request #12 in api: test, lint\n",
            "(2b) has all checks passed on its pull request\n",
        ] {
            assert!(p.contains(line), "{line}: {p}");
        }
        assert!(wake_prompt(&[], &[Timer::Every(60)]).unwrap().contains("every 1 hour)"));
        assert!(wake_prompt(&[], &[Timer::Every(120)]).unwrap().contains("every 2 hours)"));
        assert!(wake_prompt(&[], &[Timer::Every(1)]).unwrap().contains("every 1 minute)"));
    }

    #[test]
    fn commits() {
        let g = |ahead, landed| GitSeen { ahead, landed };
        assert_eq!(git_events(&g(2, None), &g(0, None)), [Event::Pushed]);
        assert_eq!(git_events(&g(2, None), &g(0, Some(Target::Parent))), [Event::Landed(Target::Parent)]);
        assert_eq!(git_events(&g(0, Some(Target::Parent)), &g(0, Some(Target::Base))), [Event::Landed(Target::Base)]);
        assert_eq!(git_events(&g(1, Some(Target::LocalBase)), &g(0, Some(Target::Base))), [Event::Landed(Target::Base)]);
        // New commits, nothing to push before, work that left a target again: nothing.
        assert!(git_events(&g(0, None), &g(3, None)).is_empty());
        assert!(git_events(&g(0, None), &g(0, None)).is_empty());
        assert!(git_events(&g(0, Some(Target::Base)), &g(1, None)).is_empty());
        assert!(git_events(&g(2, Some(Target::Base)), &g(0, Some(Target::Parent))).is_empty());
        let p = wake_prompt(
            &[
                sig("3a", Event::Pushed),
                sig("3b", Event::Landed(Target::Base)),
                Signal { detail: "api: src/a.rs".into(), ..sig("3c", Event::MergeConflicts) },
                Signal { subject: "dev server".into(), ..sig("3d", Event::TerminalExited(Some(1))) },
            ],
            &[],
        )
        .unwrap();
        for line in [
            "(3a) pushed its commits",
            "(3b) has all its work on the remote's base branch",
            "(3c) has a merge stopped at conflicts to resolve: api: src/a.rs",
            "(3d) had its terminal \"dev server\" end by itself (exit code 1)",
        ] {
            assert!(p.contains(line), "{line}: {p}");
        }
    }

    #[test]
    fn daily() {
        const DAY: u64 = 86_400;
        let t = |day: u64, h: u64, m: u64| day * DAY + h * 3600 + m * 60;
        let nine = 9 * 60;
        // Crossing 09:00, to the second; not before, not again after.
        assert!(!daily_due(t(10, 8, 0), t(10, 8, 59), nine));
        assert!(daily_due(t(10, 8, 59), t(10, 9, 0), nine));
        assert!(daily_due(t(10, 9, 0) - 1, t(10, 9, 0), nine));
        assert!(!daily_due(t(10, 9, 0), t(10, 9, 1), nine));
        assert!(!daily_due(t(10, 9, 1), t(10, 23, 59), nine));
        // Over midnight, and a look more than a day later: once.
        assert!(daily_due(t(10, 23, 0), t(11, 9, 30), nine));
        assert!(daily_due(t(10, 9, 1), t(13, 0, 0), nine));
        assert!(daily_due(t(10, 23, 59), t(11, 0, 0), 0));
        // A clock that went back says nothing.
        assert!(!daily_due(t(10, 9, 30), t(10, 8, 30), nine));
        assert!(!daily_due(t(10, 9, 30), t(10, 9, 30), nine));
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
        let daily = BotSignals { daily_at: Some(9 * 60), ..off };
        assert!(daily.active() && !daily.watches());
        assert_eq!(serde_json::to_string(&daily).unwrap(), r#"{"daily_at":540}"#);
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
