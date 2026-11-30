//! Usage of an account: the subscription's rate-limit windows (Claude's 5-hour session and
//! weekly limits, Codex's primary / secondary windows) or, for API keys, the tokens used
//! recently. Providers fill [`Usage`] in [`crate::AgentProvider::usage`]; the helpers here are
//! provider-neutral (time parsing, JSONL scanning, one HTTPS GET). See `docs/usage.md`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What an account has used (best effort; the CLIs keep the numbers, Meninx only reads them).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Plan name as the provider reports it (`"max"`, `"pro"`, `"plus"`, `"free"`, ...).
    pub plan: Option<String>,
    /// Rate-limit windows of a subscription, shortest first (empty for API keys).
    pub windows: Vec<UsageWindow>,
    /// Tokens used in the last [`TokenUsage::hours`] (API keys, or when no window is known).
    pub tokens: Option<TokenUsage>,
    /// When the numbers were true (Unix seconds): now for a live query, the last event the
    /// CLI logged otherwise.
    pub as_of: u64,
    /// Why the numbers are missing or old.
    pub problem: Option<UsageProblem>,
}

/// One rate-limit window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageWindow {
    /// Length of the window in minutes (300 = 5 hours, 10080 = a week).
    pub minutes: u32,
    /// A limit of one model family only (`"Opus"`), `None` = every model.
    pub model: Option<String>,
    /// 0-100.
    pub used_percent: f32,
    /// When the window resets (Unix seconds), if known.
    pub resets_at: Option<u64>,
}

/// Tokens of a time span.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The span: the last this many hours.
    pub hours: u32,
}

/// Why usage is missing or out of date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UsageProblem {
    /// No login in the account.
    LoggedOut,
    /// The login's token has expired: the CLI renews it the next time it runs.
    Expired,
    /// The CLI has not logged any usage yet (Codex writes it with its answers).
    NoData,
    /// Not readable on this OS (e.g. credentials in the macOS keychain).
    Unavailable,
    /// The query failed (detail, untranslated).
    Failed(String),
}

impl Usage {
    /// Only a problem.
    pub fn problem(p: UsageProblem) -> Self {
        Usage {
            as_of: now_secs(),
            problem: Some(p),
            ..Default::default()
        }
    }
}

/// Window length of a 5-hour limit.
pub const FIVE_HOURS: u32 = 5 * 60;
/// Window length of a weekly limit.
pub const WEEK: u32 = 7 * 24 * 60;
/// Span of [`TokenUsage`] read from transcripts.
pub const TOKEN_HOURS: u32 = 24;
/// Timeout of a usage query over HTTPS.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `2026-11-30T12:34:56.789Z` / `...+09:00` -> Unix seconds (UTC). `None` if not that shape.
pub fn parse_rfc3339(s: &str) -> Option<u64> {
    let s = s.trim();
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    if s.get(4..5)? != "-" || s.get(7..8)? != "-" || !matches!(s.get(10..11)?, "T" | "t" | " ") {
        return None;
    }
    let (h, mi, se) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let mut rest = s.get(19..)?;
    if let Some(r) = rest.strip_prefix('.') {
        rest = r.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" | "z" | "" => 0,
        o if o.len() == 6 && matches!(&o[..1], "+" | "-") && &o[3..4] == ":" => {
            let v = o[1..3].parse::<i64>().ok()? * 3600 + o[4..6].parse::<i64>().ok()? * 60;
            if &o[..1] == "+" { v } else { -v }
        }
        _ => return None,
    };
    // Days from civil (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let t = days * 86_400 + h * 3600 + mi * 60 + se - offset;
    u64::try_from(t).ok()
}

/// A number that may be an integer or a float.
pub(crate) fn f64_of(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok())
}

/// GET `url` with `headers`; the status and the JSON body (`Value::Null` if not JSON).
/// `Err` only when no HTTP answer came.
pub(crate) fn http_get_json(url: &str, headers: &[(&str, String)]) -> Result<(u16, Value), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .new_agent();
    let mut b = ureq::http::Request::builder().method("GET").uri(url);
    for (k, v) in headers {
        b = b.header(*k, v);
    }
    let req = b.body(()).map_err(|e| e.to_string())?;
    let mut res = agent.run(req).map_err(|e| e.to_string())?;
    let status = res.status().as_u16();
    let text = res
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_string()
        .unwrap_or_default();
    Ok((status, serde_json::from_str(text.trim()).unwrap_or(Value::Null)))
}

/// `*.jsonl` files under `dir` (recursively, at most `depth` levels) changed since `since`.
pub(crate) fn recent_jsonl(dir: &Path, depth: usize, since: SystemTime) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() {
            if depth > 0 {
                out.extend(recent_jsonl(&p, depth - 1, since));
            }
        } else if p.extension().is_some_and(|x| x == "jsonl")
            && md.modified().is_ok_and(|m| m >= since)
        {
            out.push(p);
        }
    }
    out
}

/// The time `hours` ago.
pub(crate) fn hours_ago(hours: u32) -> SystemTime {
    SystemTime::now() - Duration::from_secs(u64::from(hours) * 3600)
}

/// Windows sorted shortest first, the all-model ones before a model's own.
pub(crate) fn sort_windows(w: &mut [UsageWindow]) {
    w.sort_by(|a, b| a.minutes.cmp(&b.minutes).then(a.model.is_some().cmp(&b.model.is_some())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-11-30T00:00:00Z"), Some(1_795_996_800));
        assert_eq!(parse_rfc3339("2026-11-30T09:00:00.123+09:00"), Some(1_795_996_800));
        assert_eq!(parse_rfc3339("2026-11-30T00:00:00.5-01:30"), Some(1_795_996_800 + 5400));
        assert_eq!(parse_rfc3339("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(parse_rfc3339("nope"), None);
        assert_eq!(parse_rfc3339("2026-11-30T00:00:00X"), None);
    }

    #[test]
    fn windows_sorted() {
        let w = |m, model: Option<&str>| UsageWindow {
            minutes: m,
            model: model.map(String::from),
            used_percent: 0.0,
            resets_at: None,
        };
        let mut v = vec![w(WEEK, Some("Opus")), w(WEEK, None), w(FIVE_HOURS, None)];
        sort_windows(&mut v);
        assert_eq!(v, vec![w(FIVE_HOURS, None), w(WEEK, None), w(WEEK, Some("Opus"))]);
    }
}
