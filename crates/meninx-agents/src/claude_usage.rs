//! Claude Code's usage (`docs/usage.md`): a subscription login asks the same endpoint as the
//! CLI's `/usage` with the login's OAuth token (read only; an expired token is left to the CLI
//! to renew), an API-key login sums the token counts of the transcripts of the last day.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::usage::{
    FIVE_HOURS, TOKEN_HOURS, TokenUsage, Usage, UsageProblem, UsageWindow, WEEK, f64_of,
    hours_ago, http_get_json, now_secs, parse_rfc3339, recent_jsonl, sort_windows,
};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const OAUTH_BETA: &str = "oauth-2025-04-20";

/// Usage of the login in config home `home`.
pub(crate) fn usage(home: &Path) -> Usage {
    let creds = std::fs::read_to_string(home.join(".credentials.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let oauth = creds.as_ref().and_then(|v| v.get("claudeAiOauth"));
    let Some(oauth) = oauth else {
        // No subscription login: an API key keeps its transcripts' token counts.
        if has_api_key(home) {
            return Usage {
                tokens: Some(transcript_tokens(home, TOKEN_HOURS)),
                as_of: now_secs(),
                ..Default::default()
            };
        }
        // macOS keeps the login in the keychain, not in the file.
        return Usage::problem(if cfg!(target_os = "macos") {
            UsageProblem::Unavailable
        } else {
            UsageProblem::LoggedOut
        });
    };
    let plan = oauth
        .get("subscriptionType")
        .and_then(Value::as_str)
        .map(String::from);
    let expired = oauth
        .get("expiresAt")
        .and_then(Value::as_u64)
        .is_some_and(|ms| ms / 1000 <= now_secs());
    let token = oauth.get("accessToken").and_then(Value::as_str).unwrap_or("");
    let mut u = if token.is_empty() {
        Usage::problem(UsageProblem::LoggedOut)
    } else if expired {
        Usage::problem(UsageProblem::Expired)
    } else {
        query(token)
    };
    u.plan = plan;
    u
}

fn query(token: &str) -> Usage {
    let headers = [
        ("Authorization", format!("Bearer {token}")),
        ("anthropic-beta", OAUTH_BETA.to_owned()),
        ("Accept", "application/json".to_owned()),
        ("User-Agent", "meninx".to_owned()),
    ];
    match http_get_json(USAGE_URL, &headers) {
        Ok((200, body)) => Usage {
            windows: parse_windows(&body),
            as_of: now_secs(),
            ..Default::default()
        },
        Ok((401, _)) => Usage::problem(UsageProblem::Expired),
        Ok((status, body)) => {
            let msg = body
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(|m| format!("HTTP {status}: {m}"))
                .unwrap_or_else(|| format!("HTTP {status}"));
            Usage::problem(UsageProblem::Failed(msg))
        }
        Err(e) => Usage::problem(UsageProblem::Failed(e)),
    }
}

/// The endpoint's answer: `{"five_hour": {"utilization": 62.0, "resets_at": "<RFC 3339>"},
/// "seven_day": {..}, "seven_day_opus": {..} | null, ...}`.
pub(crate) fn parse_windows(body: &Value) -> Vec<UsageWindow> {
    const KEYS: [(&str, u32, Option<&str>); 4] = [
        ("five_hour", FIVE_HOURS, None),
        ("seven_day", WEEK, None),
        ("seven_day_opus", WEEK, Some("Opus")),
        ("seven_day_sonnet", WEEK, Some("Sonnet")),
    ];
    let mut out: Vec<UsageWindow> = KEYS
        .iter()
        .filter_map(|(key, minutes, model)| {
            let w = body.get(*key)?;
            let used = f64_of(w.get("utilization")?)?;
            Some(UsageWindow {
                minutes: *minutes,
                model: model.map(String::from),
                used_percent: used.clamp(0.0, 100.0) as f32,
                resets_at: w.get("resets_at").and_then(Value::as_str).and_then(parse_rfc3339),
            })
        })
        .collect();
    sort_windows(&mut out);
    out
}

/// An API key login (`primaryApiKey` in the home's `.claude.json`; only its presence is read).
fn has_api_key(home: &Path) -> bool {
    std::fs::read_to_string(home.join(".claude.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v.get("primaryApiKey").and_then(Value::as_str).is_some_and(|k| !k.is_empty()))
}

/// Token counts of the assistant messages of the last `hours` in the home's transcripts
/// (`projects/<folder>/<id>.jsonl`, sub-agents' files included). A message logged once per
/// content block counts once (by its id).
pub(crate) fn transcript_tokens(home: &Path, hours: u32) -> TokenUsage {
    let since = hours_ago(hours);
    let since_secs = now_secs().saturating_sub(u64::from(hours) * 3600);
    let mut seen = HashSet::new();
    let mut t = TokenUsage {
        hours,
        ..Default::default()
    };
    for f in recent_jsonl(&home.join("projects"), 3, since) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        add_transcript(&text, since_secs, &mut seen, &mut t);
    }
    t
}

pub(crate) fn add_transcript(text: &str, since: u64, seen: &mut HashSet<String>, t: &mut TokenUsage) {
    for line in text.lines().filter(|l| l.contains("\"usage\"")) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let at = v.get("timestamp").and_then(Value::as_str).and_then(parse_rfc3339);
        if at.is_none_or(|a| a < since) {
            continue;
        }
        let Some(m) = v.get("message") else { continue };
        if let Some(id) = m.get("id").and_then(Value::as_str)
            && !seen.insert(id.to_owned())
        {
            continue;
        }
        let Some(u) = m.get("usage") else { continue };
        let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
        t.input += n("input_tokens");
        t.output += n("output_tokens");
        t.cache_read += n("cache_read_input_tokens");
        t.cache_write += n("cache_creation_input_tokens");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_from_the_endpoint() {
        let body = serde_json::json!({
            "seven_day": {"utilization": 31, "resets_at": "2026-12-03T00:00:00Z"},
            "five_hour": {"utilization": 62.5, "resets_at": "2026-11-30T05:00:00.000+00:00"},
            "seven_day_opus": {"utilization": 48.0, "resets_at": null},
            "seven_day_sonnet": null,
            "seven_day_oauth_apps": null,
        });
        let w = parse_windows(&body);
        assert_eq!(w.len(), 3);
        assert_eq!((w[0].minutes, w[0].used_percent), (FIVE_HOURS, 62.5));
        assert_eq!(w[0].resets_at, Some(1_795_996_800 + 5 * 3600));
        assert_eq!((w[1].minutes, w[1].model.as_deref()), (WEEK, None));
        assert_eq!((w[2].model.as_deref(), w[2].resets_at), (Some("Opus"), None));
    }

    #[test]
    fn transcript_tokens_count_each_message_once() {
        let line = |id: &str, at: &str, out: u64| {
            serde_json::json!({
                "type": "assistant", "timestamp": at,
                "message": {"id": id, "usage": {"input_tokens": 10, "output_tokens": out,
                    "cache_read_input_tokens": 100, "cache_creation_input_tokens": 5}}
            })
            .to_string()
        };
        let text = [
            line("a", "2026-11-30T01:00:00Z", 7),
            line("a", "2026-11-30T01:00:01Z", 7),
            line("b", "2026-11-30T02:00:00Z", 3),
            line("old", "2026-11-28T02:00:00Z", 1000),
            r#"{"type":"user","timestamp":"2026-11-30T02:00:00Z","message":{"usage":{}}}"#.into(),
        ]
        .join("\n");
        let mut t = TokenUsage::default();
        add_transcript(&text, 1_795_996_800, &mut HashSet::new(), &mut t);
        assert_eq!((t.input, t.output, t.cache_read, t.cache_write), (20, 10, 200, 10));
    }

    #[test]
    fn no_login_is_logged_out_and_expired_is_not_queried() {
        let t = meninx_core::TempDir::new("claude-usage");
        let dir = t.0.clone();
        let u = usage(&dir);
        if !cfg!(target_os = "macos") {
            assert_eq!(u.problem, Some(UsageProblem::LoggedOut));
        }
        std::fs::write(
            dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"x","expiresAt":1000,"subscriptionType":"max"}}"#,
        )
        .unwrap();
        let u = usage(&dir);
        assert_eq!(u.problem, Some(UsageProblem::Expired));
        assert_eq!(u.plan.as_deref(), Some("max"));
    }
}
