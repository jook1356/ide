//! Account usage in the status bar (`docs/usage.md`): the selected session's account (its
//! subscription windows, or its tokens for an API key) as a chip next to the self-update
//! control, and a popup with the windows' details and every account. The server keeps the
//! numbers (`account.usage`, one entry per account); this is the app's copy of what it asked.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iced::widget::{Column, button, column, container, popover, row, space, text};
use iced::{Alignment, Border, Color, Element, Fill, Length, Task, Theme, Widget as _};
use meninx_client::{ProtoError, UsageInfo, UsageProblemInfo, UsageWindowInfo};

use crate::app::{ServerApp, Message};
use crate::i18n::tr;
use crate::style;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// (provider, account slug or `None` = the provider's default login).
pub type UsageKey = (String, Option<String>);

/// How often the shown account is asked again (the server answers from its copy for a minute).
pub const POLL: Duration = Duration::from_secs(60);
const WEEK: u32 = 7 * 24 * 60;
const DAY: u32 = 24 * 60;
const CHIP_BAR_W: f32 = 36.0;
const POPUP_W: f32 = 340.0;

#[derive(Debug, Clone, Default)]
pub struct Entry {
    /// The last answer: `None` inside = not known for this provider.
    pub info: Option<Option<UsageInfo>>,
    pub loading: bool,
    /// The last request failed (untranslated detail).
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct UsageState {
    pub entries: HashMap<UsageKey, Entry>,
    /// The account the status bar shows (follows the selected session).
    pub shown: Option<UsageKey>,
    /// The popup is open.
    pub open: bool,
}

#[derive(Debug, Clone)]
pub enum UsageMsg {
    /// Ask again for the shown account.
    Tick,
    /// Open / close the popup (opening asks for every account).
    Open(bool),
    /// Ask the server to read the shown account now.
    Refresh,
    Done(UsageKey, Result<Option<UsageInfo>, ProtoError>),
}

fn um(m: UsageMsg) -> Message {
    Message::Usage(m)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ------------------------------------------------------------------ formatting (pure)

/// Short window name for the chip (`5h`, `주`, `30d`).
pub fn short_label(minutes: u32) -> String {
    if minutes == WEEK {
        tr::usage_short_week()
    } else if minutes >= DAY && minutes.is_multiple_of(DAY) {
        tr::usage_short_days(&(minutes / DAY).to_string())
    } else {
        tr::usage_short_hours(&minutes.div_ceil(60).to_string())
    }
}

/// Window name in the popup (`5시간 한도`, `주간 한도 · Opus`).
pub fn long_label(w: &UsageWindowInfo) -> String {
    let label = if w.minutes == WEEK {
        tr::usage_window_week()
    } else if w.minutes >= DAY && w.minutes.is_multiple_of(DAY) {
        tr::usage_window_days(&(w.minutes / DAY).to_string())
    } else {
        tr::usage_window_hours(&w.minutes.div_ceil(60).to_string())
    };
    match &w.model {
        Some(m) => tr::usage_window_model(&label, m),
        None => label,
    }
}

/// A duration until a reset (`1시간 12분`, `2일 3시간`, `18분`).
pub fn duration(secs: u64) -> String {
    let m = secs.div_ceil(60);
    let (d, h, m) = (m / 1440, (m / 60) % 24, m % 60);
    if d > 0 {
        tr::usage_dur_days(&d.to_string(), &h.to_string())
    } else if h > 0 {
        tr::usage_dur_hours(&h.to_string(), &m.to_string())
    } else {
        tr::usage_dur_minutes(&m.to_string())
    }
}

/// `1.8M`, `214K`, `950`.
pub fn compact(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 10_000 {
        format!("{}K", n / 1000)
    } else if n >= 1000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

/// Bar colour of a used share: green, yellow from 70 %, red from 90 %.
pub fn level(pct: u8) -> Color {
    match pct {
        90.. => style::RED,
        70.. => style::YELLOW,
        _ => style::GREEN,
    }
}

/// The windows the chip shows: every model's (not one model family's), shortest first.
pub fn chip_windows(u: &UsageInfo) -> Vec<&UsageWindowInfo> {
    u.windows.iter().filter(|w| w.model.is_none()).take(2).collect()
}

fn problem_text(p: &UsageProblemInfo, short: bool) -> String {
    match p {
        UsageProblemInfo::LoggedOut => tr::usage_problem_logged_out(),
        UsageProblemInfo::Expired if short => tr::usage_problem_expired_short(),
        UsageProblemInfo::Expired => tr::usage_problem_expired(),
        UsageProblemInfo::NoData => tr::usage_problem_no_data(),
        UsageProblemInfo::Unavailable => tr::usage_problem_unavailable(),
        UsageProblemInfo::Failed(_) if short => tr::usage_problem_failed_short(),
        UsageProblemInfo::Failed(d) => tr::usage_problem_failed(d),
    }
}

/// `max` -> `Max`.
fn plan_name(p: &str) -> String {
    let mut c = p.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

// ------------------------------------------------------------------ widgets

fn bar<'a>(pct: u8, width: f32, height: f32) -> El<'a> {
    let filled = width * f32::from(pct.min(100)) / 100.0;
    let round = move |c: Color| {
        move |_: &Theme| container::Style {
            background: Some(c.into()),
            border: Border {
                radius: (height / 2.0).into(),
                ..Default::default()
            },
            ..Default::default()
        }
    };
    container(
        container(space().width(Length::Fixed(filled)).height(height)).style(round(level(pct))),
    )
    .width(Length::Fixed(width))
    .height(height)
    .style(round(style::BORDER))
    .boxed()
}

fn dot<'a>(c: Color) -> El<'a> {
    container(space().width(7).height(7)).style(style::dot(c)).boxed()
}

fn small<'a>(s: String, c: Color) -> El<'a> {
    text(s).size(11).color(c).wrapping(text::Wrapping::None).boxed()
}

impl ServerApp {
    /// The account of the selected session, if any.
    fn usage_key(&self) -> Option<UsageKey> {
        let l = self.selected_live()?;
        Some((l.info.provider.clone(), l.info.account.clone()))
    }

    /// Name of an account (or the provider's default login).
    fn usage_name(&self, key: &UsageKey) -> String {
        match &key.1 {
            Some(slug) => self.account_name(&key.0, slug),
            None => tr::usage_default_login(&self.provider_name(&key.0)),
        }
    }

    /// Every account the popup lists: the accounts, then the default logins sessions use.
    fn usage_keys(&self) -> Vec<UsageKey> {
        let mut keys: Vec<UsageKey> = self
            .accounts
            .iter()
            .map(|a| (a.provider.clone(), Some(a.slug.clone())))
            .collect();
        for l in &self.sessions {
            let k = (l.info.provider.clone(), None);
            if l.info.account.is_none() && !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys
    }

    fn usage_fetch(&mut self, key: UsageKey, refresh: bool) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let e = self.usage.entries.entry(key.clone()).or_default();
        if e.loading {
            return Task::none();
        }
        e.loading = true;
        Task::perform(
            {
                let key = key.clone();
                async move { c.account_usage(&key.0, key.1.as_deref(), refresh).await }
            },
            move |r| um(UsageMsg::Done(key.clone(), r)),
        )
    }

    /// After every message: the status bar follows the selected session's account.
    pub(crate) fn usage_follow(&mut self) -> Task<Message> {
        let key = self.usage_key();
        if key == self.usage.shown {
            return Task::none();
        }
        self.usage.shown = key.clone();
        match key {
            Some(k) => self.usage_fetch(k, false),
            None => Task::none(),
        }
    }

    /// Asking again every [`POLL`] while an account is shown.
    pub(crate) fn usage_polling(&self) -> bool {
        self.usage.shown.is_some()
    }

    pub(crate) fn on_usage(&mut self, m: UsageMsg) -> Task<Message> {
        match m {
            UsageMsg::Tick => match self.usage.shown.clone() {
                Some(k) => self.usage_fetch(k, false),
                None => Task::none(),
            },
            UsageMsg::Open(open) => {
                self.usage.open = open;
                if !open {
                    return Task::none();
                }
                let tasks: Vec<_> = self
                    .usage_keys()
                    .into_iter()
                    .map(|k| self.usage_fetch(k, false))
                    .collect();
                Task::batch(tasks)
            }
            UsageMsg::Refresh => match self.usage.shown.clone() {
                Some(k) => self.usage_fetch(k, true),
                None => Task::none(),
            },
            UsageMsg::Done(key, r) => {
                let e = self.usage.entries.entry(key).or_default();
                e.loading = false;
                match r {
                    Ok(u) => {
                        e.info = Some(u);
                        e.error = None;
                    }
                    Err(err) => e.error = Some(crate::i18n::proto_error(&err)),
                }
                Task::none()
            }
        }
    }

    /// The status bar's chip (nothing when the provider has no usage to show).
    pub(crate) fn usage_chip(&self) -> Option<El<'_>> {
        let key = self.usage.shown.as_ref()?;
        let e = self.usage.entries.get(key)?;
        // Not known for this provider (a shell, a declarative CLI).
        if matches!(e.info, Some(None)) {
            return None;
        }
        let (_, color) = crate::view::provider_glyph(self, &key.0);
        let mut r = row![dot(color), small(self.usage_name(key), style::TEXT)]
            .spacing(6)
            .align_y(Alignment::Center);
        match e.info.as_ref().and_then(Option::as_ref) {
            None if e.error.is_some() => r = r.push(small(tr::usage_problem_failed_short(), style::DIM)),
            None => r = r.push(small(tr::usage_loading(), style::DIM)),
            Some(u) => {
                let windows = chip_windows(u);
                if !windows.is_empty() {
                    for (i, w) in windows.into_iter().enumerate() {
                        if i > 0 {
                            r = r.push(small("·".into(), style::FAINT));
                        }
                        r = r
                            .push(small(short_label(w.minutes), style::DIM))
                            .push(bar(w.used_percent, CHIP_BAR_W, 5.0))
                            .push(small(format!("{}%", w.used_percent), style::TEXT));
                    }
                } else if let Some(t) = &u.tokens {
                    let total = t.input + t.output + t.cache_read + t.cache_write;
                    r = r.push(small(
                        tr::usage_tokens_short(&compact(total), &t.hours.to_string()),
                        style::DIM,
                    ));
                } else if let Some(p) = &u.problem {
                    r = r.push(small(problem_text(p, true), style::DIM));
                }
            }
        }
        let open = self.usage.open;
        let b = tip(
            button(r).padding([1, 6]).style(style::icon).on_press(um(UsageMsg::Open(!open))).boxed(),
            tr::usage_tooltip(),
        );
        let popup = open.then(|| self.usage_popup(key));
        Some(
            popover(b, popup)
                .position(popover::Position::Top)
                .gap(6)
                .on_close(um(UsageMsg::Open(false)))
                .boxed(),
        )
    }

    fn usage_popup(&self, key: &UsageKey) -> El<'_> {
        let now = now_secs();
        let e = self.usage.entries.get(key);
        let info = e.and_then(|e| e.info.as_ref()).and_then(Option::as_ref);
        let mut col: Column<El<'_>> = Column::new().spacing(8);
        let mut title = row![text(self.usage_name(key)).size(13).font(style::bold())]
            .spacing(8)
            .align_y(Alignment::Center);
        if let Some(p) = info.and_then(|u| u.plan.as_deref()) {
            title = title.push(small(plan_name(p), style::DIM));
        }
        col = col.push(title.boxed());
        match info {
            None => {
                let t = e
                    .and_then(|e| e.error.clone())
                    .map(|d| tr::usage_problem_failed(&d))
                    .unwrap_or_else(tr::usage_loading);
                col = col.push(small(t, style::DIM));
            }
            Some(u) => {
                for w in &u.windows {
                    let reset = w
                        .resets_at
                        .filter(|r| *r > now)
                        .map(|r| tr::usage_resets_in(&duration(r - now)))
                        .unwrap_or_default();
                    col = col.push(
                        column![
                            row![
                                text(long_label(w)).size(12),
                                text(format!("{}%", w.used_percent)).size(12).font(style::bold()),
                                space().width(Fill),
                                small(reset, style::DIM),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                            bar(w.used_percent, POPUP_W - 24.0, 6.0),
                        ]
                        .spacing(4)
                        .boxed(),
                    );
                }
                if let Some(t) = &u.tokens {
                    let line = |label: String, v: String| -> El<'_> {
                        row![text(label).size(12), space().width(Fill), small(v, style::DIM)].boxed()
                    };
                    col = col
                        .push(small(tr::usage_tokens_title(&t.hours.to_string()), style::DIM))
                        .push(line(tr::usage_tokens_input(), compact(t.input)))
                        .push(line(tr::usage_tokens_output(), compact(t.output)))
                        .push(line(
                            tr::usage_tokens_cache(),
                            format!("{} / {}", compact(t.cache_read), compact(t.cache_write)),
                        ));
                }
                if let Some(p) = &u.problem {
                    col = col.push(text(problem_text(p, false)).size(12).color(style::DIM).boxed());
                }
                // Numbers the CLI logged a while ago (Codex): say how old they are.
                if u.as_of + 120 < u.fetched_at {
                    let when = crate::history::relative_time(u.as_of as i64, now as i64);
                    col = col.push(small(tr::usage_as_of(&when), style::DIM));
                }
            }
        }
        // Every account.
        let others: Vec<(UsageKey, &UsageInfo)> = self
            .usage_keys()
            .into_iter()
            .filter_map(|k| {
                let u = self.usage.entries.get(&k)?.info.as_ref()?.as_ref()?;
                Some((k, u))
            })
            .collect();
        if !others.is_empty() {
            col = col
                .push(container(space().height(1).width(Fill)).style(style::bg(style::BORDER)).boxed())
                .push(small(tr::usage_all_accounts(), style::DIM));
            for (k, u) in others {
                let (_, color) = crate::view::provider_glyph(self, &k.0);
                let mut r = row![
                    dot(color),
                    text(self.usage_name(&k))
                        .size(12)
                        .wrapping(text::Wrapping::None)
                        .ellipsis(text::Ellipsis::End)
                        .width(Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                let windows = chip_windows(u);
                if !windows.is_empty() {
                    for w in windows {
                        r = r
                            .push(small(short_label(w.minutes), style::DIM))
                            .push(bar(w.used_percent, 28.0, 4.0))
                            .push(small(format!("{}%", w.used_percent), style::DIM));
                    }
                } else if let Some(t) = &u.tokens {
                    let total = t.input + t.output + t.cache_read + t.cache_write;
                    r = r.push(small(tr::usage_tokens_short(&compact(total), &t.hours.to_string()), style::DIM));
                } else if let Some(p) = &u.problem {
                    r = r.push(small(problem_text(p, true), style::DIM));
                }
                let here = &k == key;
                col = col.push(
                    container(r)
                        .padding([4, 6])
                        .style(move |_: &Theme| container::Style {
                            background: here.then(|| style::BORDER.into()),
                            border: Border {
                                radius: 5.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        })
                        .boxed(),
                );
            }
        }
        // When the shown numbers were read, and read them now.
        let updated = info
            .map(|u| tr::usage_updated(&crate::history::relative_time(u.fetched_at as i64, now as i64)))
            .unwrap_or_default();
        let loading = e.is_some_and(|e| e.loading);
        col = col.push(
            row![
                small(updated, style::DIM),
                space().width(Fill),
                button(text(tr::usage_refresh()).size(11).color(style::ACCENT_TEXT))
                    .padding([2, 4])
                    .style(style::icon)
                    .on_press_maybe((!loading && self.online().is_some()).then(|| um(UsageMsg::Refresh))),
            ]
            .align_y(Alignment::Center)
            .boxed(),
        );
        container(col.padding(12))
            .width(POPUP_W)
            .style(style::modal_card)
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(minutes: u32, model: Option<&str>) -> UsageWindowInfo {
        UsageWindowInfo {
            minutes,
            model: model.map(String::from),
            used_percent: 10,
            resets_at: None,
        }
    }

    #[test]
    fn labels_and_numbers() {
        // Another test switches the global language: compare with the messages themselves.
        assert_eq!(short_label(300), tr::usage_short_hours("5"));
        assert_eq!(short_label(WEEK), tr::usage_short_week());
        assert_eq!(short_label(43200), tr::usage_short_days("30"));
        assert_eq!(long_label(&w(WEEK, Some("Opus"))), tr::usage_window_model(&tr::usage_window_week(), "Opus"));
        assert_eq!(duration(72 * 60), tr::usage_dur_hours("1", "12"));
        assert_eq!(duration(18 * 60 - 30), tr::usage_dur_minutes("18"));
        assert_eq!(duration(2 * 86400 + 3 * 3600), tr::usage_dur_days("2", "3"));
        assert_eq!(
            [compact(950), compact(1500), compact(214_000), compact(1_820_000)],
            ["950", "1.5K", "214K", "1.8M"]
        );
        assert_eq!((level(10), level(70), level(95)), (style::GREEN, style::YELLOW, style::RED));
        assert_eq!(plan_name("max"), "Max");
    }

    #[test]
    fn chip_shows_every_models_windows() {
        let u = UsageInfo {
            windows: vec![w(300, None), w(WEEK, None), w(WEEK, Some("Opus"))],
            ..Default::default()
        };
        let mins: Vec<u32> = chip_windows(&u).iter().map(|w| w.minutes).collect();
        assert_eq!(mins, [300, WEEK]);
    }
}
