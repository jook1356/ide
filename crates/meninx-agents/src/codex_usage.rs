//! Codex's usage (`docs/usage.md`), from the session logs the CLI writes
//! (`sessions/YYYY/MM/DD/rollout-*.jsonl`): every answer logs a `token_count` event with the
//! account's `rate_limits` (primary / secondary window, `plan_type`) as of then. Nothing is
//! asked over the network, so the numbers are as old as the last answer; a window whose reset
//! time has passed counts as empty. Without rate limits (API key) the token counts of the last
//! day are summed.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::usage::{
    TOKEN_HOURS, TokenUsage, Usage, UsageProblem, UsageWindow, f64_of, hours_ago, now_secs,
    parse_rfc3339, recent_jsonl, sort_windows,
};

/// Session logs read at most when looking for the last rate limits.
const MAX_FILES: usize = 30;

/// Usage of the login in `CODEX_HOME` `home`.
pub(crate) fn usage(home: &Path) -> Usage {
    let logs = newest_logs(&home.join("sessions"), MAX_FILES);
    let now = now_secs();
    for f in &logs {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        if let Some(u) = last_rate_limits(&text, now) {
            return u;
        }
    }
    if !home.join("auth.json").is_file() {
        return Usage::problem(UsageProblem::LoggedOut);
    }
    let tokens = recent_tokens(&home.join("sessions"), TOKEN_HOURS);
    if logs.is_empty() || tokens == (TokenUsage { hours: TOKEN_HOURS, ..Default::default() }) {
        return Usage::problem(UsageProblem::NoData);
    }
    Usage {
        tokens: Some(tokens),
        as_of: now,
        ..Default::default()
    }
}

/// Session logs, newest first (by the `YYYY/MM/DD` folders, then the file's change time).
fn newest_logs(sessions: &Path, max: usize) -> Vec<PathBuf> {
    fn dirs_desc(p: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
            .unwrap_or_default();
        v.sort();
        v.reverse();
        v
    }
    let mut out = Vec::new();
    for y in dirs_desc(sessions) {
        for m in dirs_desc(&y) {
            for d in dirs_desc(&m) {
                let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&d)
                    .map(|rd| {
                        rd.flatten()
                            .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
                            .map(|e| {
                                let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                                (t, e.path())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                files.sort();
                for (_, f) in files.into_iter().rev() {
                    out.push(f);
                    if out.len() >= max {
                        return out;
                    }
                }
            }
        }
    }
    out
}

/// The last `token_count` event with rate limits in a session log, as [`Usage`].
pub(crate) fn last_rate_limits(text: &str, now: u64) -> Option<Usage> {
    for line in text.lines().rev().filter(|l| l.contains("\"rate_limits\"")) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let Some(rl) = v.pointer("/payload/rate_limits").filter(|r| r.is_object()) else {
            continue;
        };
        let at = v.get("timestamp").and_then(Value::as_str).and_then(parse_rfc3339).unwrap_or(now);
        let mut windows: Vec<UsageWindow> = ["primary", "secondary"]
            .iter()
            .filter_map(|k| window(rl.get(*k)?, at, now))
            .collect();
        if windows.is_empty() {
            continue;
        }
        sort_windows(&mut windows);
        return Some(Usage {
            plan: rl.get("plan_type").and_then(Value::as_str).map(String::from),
            windows,
            tokens: None,
            as_of: at,
            problem: None,
        });
    }
    None
}

/// `{"used_percent": 24.0, "window_minutes": 300, "resets_at": <Unix s>}` (older CLIs:
/// `resets_in_seconds` from the event's time). A window already reset counts as empty.
fn window(w: &Value, at: u64, now: u64) -> Option<UsageWindow> {
    let used = f64_of(w.get("used_percent")?)?;
    let minutes = w.get("window_minutes").and_then(Value::as_u64)?;
    let resets_at = w
        .get("resets_at")
        .and_then(Value::as_u64)
        .or_else(|| Some(at + w.get("resets_in_seconds").and_then(Value::as_u64)?));
    let reset = resets_at.is_some_and(|r| r <= now);
    Some(UsageWindow {
        minutes: u32::try_from(minutes).ok()?,
        model: None,
        used_percent: if reset { 0.0 } else { used.clamp(0.0, 100.0) as f32 },
        resets_at: resets_at.filter(|_| !reset),
    })
}

/// Tokens of the session logs changed in the last `hours`: each log's last running total.
fn recent_tokens(sessions: &Path, hours: u32) -> TokenUsage {
    let mut t = TokenUsage {
        hours,
        ..Default::default()
    };
    for f in recent_jsonl(sessions, 3, hours_ago(hours)) {
        if let Ok(text) = std::fs::read_to_string(&f) {
            add_last_total(&text, &mut t);
        }
    }
    t
}

pub(crate) fn add_last_total(text: &str, t: &mut TokenUsage) {
    let total = text
        .lines()
        .rev()
        .filter(|l| l.contains("\"total_token_usage\""))
        .find_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            v.pointer("/payload/info/total_token_usage").cloned()
        });
    if let Some(u) = total {
        let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
        let cached = n("cached_input_tokens");
        t.input += n("input_tokens").saturating_sub(cached);
        t.cache_read += cached;
        t.cache_write += n("cache_write_input_tokens");
        t.output += n("output_tokens");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENT: &str = r#"{"timestamp":"2026-11-30T00:00:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":600,"cache_write_input_tokens":0,"output_tokens":50,"total_tokens":1050}},"rate_limits":{"primary":{"used_percent":24.0,"window_minutes":300,"resets_at":1796000000},"secondary":{"used_percent":55.0,"window_minutes":10080,"resets_in_seconds":3600},"plan_type":"plus"}}}"#;
    const T0: u64 = 1_795_996_800;

    #[test]
    fn rate_limits_of_the_last_event() {
        let text = format!(
            "{}\n{EVENT}\n{}",
            r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#,
            r#"{"type":"response_item","payload":{}}"#
        );
        let u = last_rate_limits(&text, T0 + 10).unwrap();
        assert_eq!(u.plan.as_deref(), Some("plus"));
        assert_eq!(u.as_of, T0);
        assert_eq!(u.windows.len(), 2);
        assert_eq!((u.windows[0].minutes, u.windows[0].used_percent), (300, 24.0));
        assert_eq!(u.windows[0].resets_at, Some(1_796_000_000));
        assert_eq!((u.windows[1].minutes, u.windows[1].resets_at), (10080, Some(T0 + 3600)));
    }

    #[test]
    fn a_reset_window_is_empty() {
        let u = last_rate_limits(EVENT, T0 + 3601).unwrap();
        assert_eq!((u.windows[0].used_percent, u.windows[0].resets_at), (0.0, None));
        assert_eq!((u.windows[1].used_percent, u.windows[1].resets_at), (0.0, None));
    }

    #[test]
    fn no_rate_limits() {
        assert!(last_rate_limits(r#"{"payload":{"rate_limits":{"primary":null,"secondary":null}}}"#, T0).is_none());
        let mut t = TokenUsage::default();
        add_last_total(EVENT, &mut t);
        assert_eq!((t.input, t.cache_read, t.output), (400, 600, 50));
    }

    #[test]
    fn logs_newest_first_and_logged_out() {
        let t = meninx_core::TempDir::new("codex-usage");
        let home = t.0.clone();
        assert_eq!(usage(&home).problem, Some(UsageProblem::LoggedOut));
        for (d, name) in [("2026/11/29", "a"), ("2026/11/30", "b"), ("2025/01/01", "c")] {
            let dir = home.join("sessions").join(d);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("rollout-{name}.jsonl")), "").unwrap();
        }
        let names: Vec<String> = newest_logs(&home.join("sessions"), 2)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["rollout-b.jsonl", "rollout-a.jsonl"]);
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        assert_eq!(usage(&home).problem, Some(UsageProblem::NoData));
        std::fs::write(home.join("sessions/2026/11/30/rollout-b.jsonl"), EVENT).unwrap();
        assert_eq!(usage(&home).plan.as_deref(), Some("plus"));
    }
}
