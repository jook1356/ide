# Account usage

The status bar (`app_footer`, `meninx-app/src/self_update.rs`) shows what the selected session's
account has used: its subscription windows (Claude's 5-hour session limit and weekly limit, Codex's
primary / secondary windows) or, for an API key, its tokens of the last 24 hours. Clicking the chip
opens a popup with every window (also a model family's own, e.g. Opus), its reset time, and every
account; 새로고침 reads the shown account again.

## Layers

| Layer | Where | What |
|---|---|---|
| Provider | `meninx-agents`: `AgentProvider::usage(acct, env) -> Option<Usage>` (`usage.rs` types and helpers, `claude_usage.rs`, `codex_usage.rs`) | Reads one login's usage, blocking. `acct` `None` = the CLI's default home (sessions without an account). `None` = not known for the provider (shell, declarative CLIs). |
| Server | `meninx-server` `account.usage {provider, slug?, refresh}` (`UserCtx::account_usage`) | The one place usage is kept: one entry per (provider, account), answered from it for 60 s; `refresh` reads again (at most every 5 s). |
| App | `meninx-app/src/usage_ui.rs` | Follows the selected session's account (asks on every change and every 60 s), keeps the answers it got, draws the chip and the popup. Opening the popup asks for every account. |

## Claude Code

- Subscription login (`<config home>/.credentials.json`, `claudeAiOauth`): `GET
  https://api.anthropic.com/api/oauth/usage` with the login's access token (header `anthropic-beta:
  oauth-2025-04-20`), the endpoint behind the CLI's `/usage`. The answer's `five_hour`, `seven_day`,
  `seven_day_opus`, `seven_day_sonnet` (`utilization` 0-100, `resets_at` RFC 3339) become windows, and
  so does each `weekly_scoped` entry of the newer `limits` list (a model family's weekly limit, e.g.
  `Fable`: `percent`, `resets_at`, `scope.model.display_name`) whose model no key above gave. A plan
  without a 5-hour limit (Ultra) answers `five_hour: null`: the chip then shows the weekly limit only.
  The plan is the account profile's `oauthAccount.planDisplayName` in `.claude.json` (`Ultra`); the
  credentials' `subscriptionType` (`max` for Max and Ultra alike) only when there is none. The token is only read: an expired one (`expiresAt`) is left to the CLI
  to renew (the account is never written), and the status bar says so.
- API key (`primaryApiKey` in the login's `.claude.json`: `<account dir>/.claude.json`, for the default login
  `$CLAUDE_CONFIG_DIR/.claude.json` or `~/.claude.json`; only its presence is read): the token counts
  of the assistant messages of the last 24 h in `projects/**/*.jsonl` (each message id once).
- macOS keeps the login in the keychain: without the file, `security find-generic-password -s <item> -w`
  (item `Claude Code-credentials`, plus `-<first 8 hex digits of sha256(CLAUDE_CONFIG_DIR)>` for an
  account dir; 5 s timeout); unreadable stays "not readable on this system" (`docs/platforms.md`).

## Codex

Nothing over the network: every answer logs a `token_count` event with `rate_limits` (`primary` /
`secondary`: `used_percent`, `window_minutes`, `resets_at` or older `resets_in_seconds`; `plan_type`) in
`<CODEX_HOME>/sessions/YYYY/MM/DD/rollout-*.jsonl`. The newest event with limits counts (at most the 30
newest logs are read); a window whose reset time has passed counts as empty, and the popup says how old
the numbers are. Without limits (API key) the last running total of each log changed in the last 24 h is
summed; no `auth.json` = logged out.

## Tests

`meninx-agents` (`usage::tests`, `claude_usage::tests`, `codex_usage::tests`: parsing, time, reset
windows), `meninx-server/tests/agents_e2e.rs` `account_usage_from_the_cli_files` (local files only),
`meninx-app` `usage_ui::tests` (labels, numbers). No test calls the Claude endpoint.
