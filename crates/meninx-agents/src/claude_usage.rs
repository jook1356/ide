//! Claude Code's usage (`docs/usage.md`): a subscription login asks the same endpoint as the
//! CLI's `/usage` with the login's OAuth token (read only; an expired token is left to the CLI
//! to renew), an API-key login sums the token counts of the transcripts of the last day.
//!
//! The plan's name is the account profile's `planDisplayName` the CLI keeps in `.claude.json`
//! (`Ultra`); the credentials' `subscriptionType` (`max` for Max and Ultra alike) only stands in
//! when there is none. Plans without a 5-hour limit (Ultra) answer `five_hour: null`.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::usage::{
    FIVE_HOURS, TOKEN_HOURS, TokenUsage, Usage, UsageProblem, UsageWindow, WEEK, f64_of,
    hours_ago, http_get_json, now_secs, parse_rfc3339, recent_jsonl, sort_windows,
};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const OAUTH_BETA: &str = "oauth-2025-04-20";

/// Usage of the login in config home `home`, whose `.claude.json` is `config_file` (beside, not
/// inside, the default `~/.claude`); `config_dir` is the `CLAUDE_CONFIG_DIR` the CLI runs with
/// (`None`: the default `~/.claude`), which names its macOS keychain item.
pub(crate) fn usage(home: &Path, config_file: &Path, config_dir: Option<&str>) -> Usage {
    let account = std::fs::read_to_string(config_file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let file = std::fs::read_to_string(home.join(".credentials.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|v| v.get("claudeAiOauth").is_some());
    // macOS keeps the login in the keychain, not in the file.
    let creds = file.or_else(|| {
        cfg!(target_os = "macos")
            .then(|| keychain_credentials(&keychain_service(config_dir)))
            .flatten()
    });
    let oauth = creds.as_ref().and_then(|v| v.get("claudeAiOauth"));
    let Some(oauth) = oauth else {
        // No subscription login: an API key keeps its transcripts' token counts.
        if account.as_ref().is_some_and(has_api_key) {
            return Usage {
                tokens: Some(transcript_tokens(home, TOKEN_HOURS)),
                as_of: now_secs(),
                ..Default::default()
            };
        }
        // On macOS a keychain item that could not be read may still be a login.
        return Usage::problem(if cfg!(target_os = "macos") {
            UsageProblem::Unavailable
        } else {
            UsageProblem::LoggedOut
        });
    };
    let plan = account
        .as_ref()
        .and_then(plan_display_name)
        .or_else(|| oauth.get("subscriptionType").and_then(Value::as_str))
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

/// Claude Code's keychain item (macOS): `Claude Code-credentials`, and for a `CLAUDE_CONFIG_DIR`
/// that name plus `-` and the first 8 hex digits of the dir's SHA-256 (assumed from the CLI's
/// code, unchecked on a Mac: `docs/platforms.md`).
pub(crate) fn keychain_service(config_dir: Option<&str>) -> String {
    use sha2::Digest as _;
    const BASE: &str = "Claude Code-credentials";
    match config_dir.filter(|d| !d.is_empty()) {
        None => BASE.to_owned(),
        Some(dir) => {
            let hash = sha2::Sha256::digest(dir.as_bytes());
            let hex: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
            format!("{BASE}-{hex}")
        }
    }
}

/// The credentials JSON of keychain item `service` (`security find-generic-password -s .. -w`),
/// `None` when it is missing or unreadable (logged; the secret never is).
fn keychain_credentials(service: &str) -> Option<Value> {
    let args = ["find-generic-password", "-s", service, "-w"].map(String::from);
    let out = crate::detect::run_capture(
        Path::new("/usr/bin/security"),
        &args,
        &[],
        &meninx_core::LaunchEnv::default(),
        std::time::Duration::from_secs(5),
    );
    match out {
        Ok(c) if c.status == Some(0) => {
            let v = parse_keychain_secret(c.stdout.trim());
            if v.is_none() {
                tracing::warn!("claude usage: keychain item {service:?} is not credentials JSON");
            }
            v
        }
        Ok(c) => {
            tracing::info!(
                "claude usage: keychain item {service:?} not read (security exit {:?}: {})",
                c.status,
                c.stderr.trim()
            );
            None
        }
        Err(e) => {
            tracing::warn!("claude usage: keychain item {service:?}: {e}");
            None
        }
    }
}

/// `security -w` prints the secret as text, or as hex when it is not printable.
pub(crate) fn parse_keychain_secret(s: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return Some(v);
    }
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes: Vec<u8> = (0..s.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect();
    serde_json::from_slice(&bytes).ok()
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
    // A model family's own weekly limit in the newer `limits` list (`{"kind": "weekly_scoped",
    // "percent": 1, "resets_at": .., "scope": {"model": {"display_name": "Fable"}}}`), unless
    // a key above already gave it.
    for l in body.get("limits").and_then(Value::as_array).into_iter().flatten() {
        if l.get("kind").and_then(Value::as_str) != Some("weekly_scoped") {
            continue;
        }
        let Some(model) = l.pointer("/scope/model/display_name").and_then(Value::as_str) else {
            continue;
        };
        let Some(used) = l.get("percent").and_then(f64_of) else { continue };
        if out.iter().any(|w| w.model.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(model))) {
            continue;
        }
        out.push(UsageWindow {
            minutes: WEEK,
            model: Some(model.to_owned()),
            used_percent: used.clamp(0.0, 100.0) as f32,
            resets_at: l.get("resets_at").and_then(Value::as_str).and_then(parse_rfc3339),
        });
    }
    sort_windows(&mut out);
    out
}

/// An API key login (`primaryApiKey` in `.claude.json`; only its presence is read).
fn has_api_key(account: &Value) -> bool {
    account.get("primaryApiKey").and_then(Value::as_str).is_some_and(|k| !k.is_empty())
}

/// The plan's name in the account profile the CLI keeps (`oauthAccount.planDisplayName`:
/// `Ultra`, `Max`, ...).
pub(crate) fn plan_display_name(account: &Value) -> Option<&str> {
    account
        .pointer("/oauthAccount/planDisplayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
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
    fn keychain_item_names() {
        assert_eq!(keychain_service(None), "Claude Code-credentials");
        assert_eq!(keychain_service(Some("")), "Claude Code-credentials");
        // sha256("/Users/me/.claude-work") starts with these 8 hex digits.
        let named = keychain_service(Some("/Users/me/.claude-work"));
        assert!(named.starts_with("Claude Code-credentials-"), "{named}");
        assert_eq!(named.len(), "Claude Code-credentials-".len() + 8);
        assert_ne!(named, keychain_service(Some("/Users/me/.claude-home")));
        // Known value: sha256("abc") = ba7816bf...
        assert_eq!(keychain_service(Some("abc")), "Claude Code-credentials-ba7816bf");
    }

    #[test]
    fn keychain_secret_as_text_or_hex() {
        let json = r#"{"claudeAiOauth":{"accessToken":"t"}}"#;
        let v = parse_keychain_secret(json).unwrap();
        assert_eq!(v.pointer("/claudeAiOauth/accessToken"), Some(&Value::from("t")));
        let hex: String = json.bytes().map(|b| format!("{b:02x}")).collect();
        assert_eq!(parse_keychain_secret(&hex), Some(v));
        assert_eq!(parse_keychain_secret("not json"), None);
        assert_eq!(parse_keychain_secret("abc"), None);
    }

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
    fn ultra_has_no_five_hour_window_and_a_models_weekly_one() {
        // An Ultra login's answer (trimmed): no 5-hour limit, a model's weekly limit in `limits`.
        let body = serde_json::json!({
            "five_hour": null,
            "seven_day": {"utilization": 6, "resets_at": "2026-12-03T13:59:59.543439+00:00"},
            "seven_day_opus": null,
            "limits": [
                {"kind": "weekly_all", "group": "weekly", "percent": 6, "scope": null,
                 "resets_at": "2026-12-03T13:59:59.543439+00:00"},
                {"kind": "weekly_scoped", "group": "weekly", "percent": 1,
                 "resets_at": "2026-12-03T13:59:59.543576+00:00",
                 "scope": {"model": {"id": null, "display_name": "Fable"}, "surface": null}},
            ],
        });
        let w = parse_windows(&body);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!((w[0].minutes, w[0].model.as_deref(), w[0].used_percent), (WEEK, None, 6.0));
        assert_eq!((w[1].model.as_deref(), w[1].used_percent), (Some("Fable"), 1.0));
        assert!(w[1].resets_at.is_some());
        // A model the old keys already gave is not listed twice.
        let both = serde_json::json!({
            "seven_day_opus": {"utilization": 48.0, "resets_at": null},
            "limits": [{"kind": "weekly_scoped", "percent": 48,
                        "scope": {"model": {"display_name": "Opus"}}}],
        });
        assert_eq!(parse_windows(&both).len(), 1);
    }

    #[test]
    fn plan_name_from_the_account_profile() {
        let ultra = serde_json::json!({"oauthAccount": {"planDisplayName": "Ultra"}});
        assert_eq!(plan_display_name(&ultra), Some("Ultra"));
        assert_eq!(plan_display_name(&serde_json::json!({"oauthAccount": {"planDisplayName": " "}})), None);
        assert_eq!(plan_display_name(&serde_json::json!({})), None);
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
        // A scratch `CLAUDE_CONFIG_DIR`: on macOS its keychain item does not exist (never the
        // user's real login).
        let cfg = dir.display().to_string();
        let file = dir.join(".claude.json");
        let u = usage(&dir, &file, Some(&cfg));
        if !cfg!(target_os = "macos") {
            assert_eq!(u.problem, Some(UsageProblem::LoggedOut));
        }
        std::fs::write(
            dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"x","expiresAt":1000,"subscriptionType":"max"}}"#,
        )
        .unwrap();
        let u = usage(&dir, &file, Some(&cfg));
        assert_eq!(u.problem, Some(UsageProblem::Expired));
        assert_eq!(u.plan.as_deref(), Some("max"));
        // The profile's plan name wins over `subscriptionType` (`max` for Ultra too).
        std::fs::write(&file, r#"{"oauthAccount":{"planDisplayName":"Ultra"}}"#).unwrap();
        let u = usage(&dir, &file, Some(&cfg));
        assert_eq!(u.plan.as_deref(), Some("Ultra"));
    }
}
