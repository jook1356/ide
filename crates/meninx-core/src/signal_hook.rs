//! A bot's signal hook (`docs/bots.md`, "Hook"): a command of the user's own, in any language,
//! that decides which signals its bot is told and in which words. Meninx starts it with what
//! happened as JSON on its standard input ([`input`]) and reads its decision as JSON from its
//! standard output ([`decide`]). It is an ordinary process: it may read files and use the
//! network.
//!
//! Because it runs outside every agent's permissions, it runs only as the user allowed it:
//! the command and every file of the profile's `hooks/` folder are compared with what the
//! user last allowed ([`Trust`]); anything else is not run until the user allows it again.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Session;
use crate::signal::{Event, Phase, Signal, Target};

/// The folder of a profile that holds its hook's files; the hook runs in it.
pub const HOOKS_DIR: &str = "hooks";
/// The version of the hook's input and output.
pub const VERSION: u32 = 1;
/// The longest line a hook can word (characters).
pub const MAX_TEXT: usize = 4000;
/// The most lines of its own a hook can add in one run.
pub const MAX_NOTES: usize = 20;

/// The hook part of a bot profile (`profile.json` `bot.hook`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotHook {
    /// The command line, run by the system's shell in the profile's `hooks/` folder (empty:
    /// no hook).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// Run it every minute as well, with no events (`tick`): for schedules of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tick: bool,
}

impl BotHook {
    /// The command to run, if there is one.
    pub fn command(&self) -> Option<&str> {
        Some(self.command.trim()).filter(|c| !c.is_empty())
    }

    /// The hook runs by itself, whatever happens.
    pub fn wakes(&self) -> bool {
        self.tick && self.command().is_some()
    }
}

/// What the user allowed to run: the command and each file of the hooks folder (its path with
/// `/`, its content's hash).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Trust {
    pub command: String,
    #[serde(default)]
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Changed,
    Added,
    Removed,
}

/// A file that is not as the user allowed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
}

impl Trust {
    /// What differs from what was allowed: whether the command does, and the files.
    pub fn changes(&self, command: &str, files: &BTreeMap<String, String>) -> (bool, Vec<Change>) {
        let mut out = Vec::new();
        for (path, hash) in files {
            match self.files.get(path) {
                Some(h) if h == hash => {}
                Some(_) => out.push(Change { path: path.clone(), kind: ChangeKind::Changed }),
                None => out.push(Change { path: path.clone(), kind: ChangeKind::Added }),
            }
        }
        for path in self.files.keys().filter(|p| !files.contains_key(*p)) {
            out.push(Change { path: path.clone(), kind: ChangeKind::Removed });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        (self.command.trim() != command.trim(), out)
    }

    pub fn allows(&self, command: &str, files: &BTreeMap<String, String>) -> bool {
        let (cmd, files) = self.changes(command, files);
        !cmd && files.is_empty()
    }
}

/// A command line that runs the hook file `name` (in the hooks folder), by its extension:
/// what a profile's empty hook command becomes when its first file is added.
pub fn suggested_command(name: &str) -> String {
    let file = if name.contains(' ') { format!("\"{name}\"") } else { name.to_owned() };
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let runner = match ext.as_str() {
        "py" => "python",
        "js" | "mjs" | "cjs" => "node",
        "ts" => "npx tsx",
        "sh" => "sh",
        "rb" => "ruby",
        "php" => "php",
        "pl" => "perl",
        "lua" => "lua",
        "ps1" => "powershell -NoProfile -ExecutionPolicy Bypass -File",
        _ => return file,
    };
    format!("{runner} {file}")
}

fn phase_name(p: Option<Phase>) -> &'static str {
    match p {
        Some(Phase::Busy) => "busy",
        Some(Phase::Idle) => "idle",
        Some(Phase::NeedsInput) => "needs_input",
        Some(Phase::Exited(_)) => "exited",
        Some(Phase::Off) => "off",
        None => "unknown",
    }
}

/// What a hook reads: the bot, the sessions it may hear of with their turn as last seen, and
/// the `events` to decide about (none on a `tick`). `now`: Unix seconds.
pub fn input(
    bot: &Session,
    profile: &str,
    sessions: &[(&Session, Option<Phase>)],
    events: &[Signal],
    tick: bool,
    now: u64,
) -> Value {
    let sessions: Vec<Value> = sessions
        .iter()
        .map(|(s, phase)| {
            json!({
                "id": s.id.as_str(),
                "title": s.title,
                "parent": s.parent.as_ref().map(|p| p.as_str()),
                "worker": s.bot.as_ref() == Some(&bot.id),
                "state": phase_name(*phase),
                "folder": s.root.to_string_lossy(),
                "repos": s.worktrees.iter().map(|w| json!({
                    "name": w.name,
                    "path": w.path.to_string_lossy(),
                    "branch": w.branch,
                    "base": w.base,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let events: Vec<Value> = events
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let (code, minutes, target) = match s.event {
                Event::Exited(c) | Event::TerminalExited(c) => (c, None, None),
                Event::Stuck(m) => (None, Some(m), None),
                Event::Landed(t) => (
                    None,
                    None,
                    Some(match t {
                        Target::Parent => "parent",
                        Target::LocalBase => "local_base",
                        Target::Base => "base",
                    }),
                ),
                _ => (None, None, None),
            };
            json!({
                "index": i,
                "type": s.event.name(),
                "session": s.session,
                "title": s.title,
                "subject": s.subject,
                "detail": s.detail,
                "code": code,
                "minutes": minutes,
                "target": target,
                // What the bot is told when the hook words nothing itself.
                "text": s.line().trim_start_matches("- "),
            })
        })
        .collect();
    json!({
        "version": VERSION,
        "time": now,
        "tick": tick,
        "bot": { "session": bot.id.as_str(), "title": bot.title, "profile": profile },
        "sessions": sessions,
        "events": events,
    })
}

fn worded(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.chars().count() > MAX_TEXT {
        return Err(format!("a text is longer than {MAX_TEXT} characters"));
    }
    // Nothing that could act as a key press in the bot's terminal.
    Ok(t.chars().filter(|c| *c == '\n' || !c.is_control()).collect())
}

/// What the bot is told, from what its hook wrote (`stdout`) about `events`:
///
/// ```json
/// {"deliver": [0, {"event": 2, "text": "…"}, "a line of my own"]}
/// ```
///
/// A number or `{"event": n}` tells that event in Meninx's words, with `text` in the hook's;
/// a string or `{"text": …}` alone adds a line. `"deliver": true` (or `"all"`) tells every
/// event; no output, or no `deliver`, tells nothing. An event named twice is told once.
pub fn decide(events: &[Signal], stdout: &str) -> Result<Vec<Signal>, String> {
    let out = stdout.trim().trim_start_matches('\u{feff}');
    if out.is_empty() {
        return Ok(Vec::new());
    }
    let v: Value = serde_json::from_str(out).map_err(|e| format!("its output is not JSON: {e}"))?;
    let Some(obj) = v.as_object() else {
        return Err("its output is not a JSON object".to_owned());
    };
    let items = match obj.get("deliver") {
        None | Some(Value::Null | Value::Bool(false)) => return Ok(Vec::new()),
        Some(Value::Bool(true)) => return Ok(events.to_vec()),
        Some(Value::String(s)) if s == "all" => return Ok(events.to_vec()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err("`deliver` is not a list, true, false or \"all\"".to_owned()),
    };
    let event = |n: &Value| -> Result<usize, String> {
        n.as_u64()
            .map(|i| i as usize)
            .filter(|i| *i < events.len())
            .ok_or_else(|| format!("`deliver` names event {n}, but there are {}", events.len()))
    };
    let mut told = vec![false; events.len()];
    let mut notes = 0;
    let mut result = Vec::new();
    let mut note = |text: &str, result: &mut Vec<Signal>| -> Result<(), String> {
        let text = worded(text)?;
        if text.is_empty() {
            return Ok(());
        }
        notes += 1;
        if notes > MAX_NOTES {
            return Err(format!("more than {MAX_NOTES} lines of its own"));
        }
        result.push(Signal::note(&text));
        Ok(())
    };
    for item in items {
        match item {
            Value::Number(_) => {
                let i = event(item)?;
                if !std::mem::replace(&mut told[i], true) {
                    result.push(events[i].clone());
                }
            }
            Value::String(s) => note(s, &mut result)?,
            Value::Object(o) => {
                let text = match o.get("text") {
                    None | Some(Value::Null) => "",
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => return Err("a `text` is not a string".to_owned()),
                };
                match o.get("event") {
                    None | Some(Value::Null) => note(text, &mut result)?,
                    Some(n) => {
                        let i = event(n)?;
                        if !std::mem::replace(&mut told[i], true) {
                            result.push(Signal { text: worded(text)?, ..events[i].clone() });
                        }
                    }
                }
            }
            _ => return Err("an item of `deliver` is not a number, a string or an object".to_owned()),
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events() -> Vec<Signal> {
        vec![
            Signal::new(Event::AnswerDone, "s1", "API"),
            Signal { subject: "dev".into(), ..Signal::new(Event::TerminalExited(Some(3)), "s2", "Web") },
            Signal::new(Event::Stuck(30), "s1", "API"),
        ]
    }

    #[test]
    fn settings() {
        assert_eq!(serde_json::to_string(&BotHook::default()).unwrap(), "{}");
        let h = BotHook { command: "  python on_signal.py ".into(), tick: true };
        assert_eq!(h.command(), Some("python on_signal.py"));
        assert!(h.wakes());
        assert!(!BotHook { command: " ".into(), tick: true }.wakes());
        assert_eq!(BotHook { command: " ".into(), tick: false }.command(), None);
    }

    #[test]
    fn suggestions() {
        assert_eq!(suggested_command("on_signal.py"), "python on_signal.py");
        assert_eq!(suggested_command("Hook.MJS"), "node Hook.MJS");
        assert_eq!(suggested_command("my hook.ps1"), "powershell -NoProfile -ExecutionPolicy Bypass -File \"my hook.ps1\"");
        assert_eq!(suggested_command("hook.exe"), "hook.exe");
        assert_eq!(suggested_command("run"), "run");
    }

    #[test]
    fn trust() {
        let files = |list: &[(&str, &str)]| -> BTreeMap<String, String> {
            list.iter().map(|(p, h)| ((*p).to_owned(), (*h).to_owned())).collect()
        };
        let t = Trust { command: "node hook.js".into(), files: files(&[("hook.js", "a"), ("lib/x.js", "b")]) };
        assert!(t.allows(" node hook.js ", &files(&[("hook.js", "a"), ("lib/x.js", "b")])));
        let (cmd, changed) = t.changes("node other.js", &files(&[("hook.js", "A"), ("new.js", "c")]));
        assert!(cmd);
        let changed: Vec<(&str, ChangeKind)> = changed.iter().map(|c| (c.path.as_str(), c.kind)).collect();
        assert_eq!(
            changed,
            [("hook.js", ChangeKind::Changed), ("lib/x.js", ChangeKind::Removed), ("new.js", ChangeKind::Added)]
        );
        // Nothing was ever allowed: everything is new.
        assert!(!Trust::default().allows("x", &BTreeMap::new()));
        assert!(!Trust::default().allows("", &files(&[("a", "1")])));
    }

    #[test]
    fn decisions() {
        let e = events();
        let lines = |out: &str| -> Vec<String> { decide(&e, out).unwrap().iter().map(Signal::line).collect() };
        // Nothing said: nothing told.
        assert!(lines("").is_empty());
        assert!(lines("{}").is_empty());
        assert!(lines(r#"{"deliver": false}"#).is_empty());
        assert!(lines(r#"{"deliver": []}"#).is_empty());
        assert_eq!(lines(r#"{"deliver": true}"#).len(), 3);
        assert_eq!(lines("\u{feff}{\"deliver\": \"all\"}\r\n").len(), 3);
        // Picked, worded, added; an event once.
        assert_eq!(
            lines(r#"{"deliver": [0, {"event": 1, "text": "dev server died\nrestart it"}, "hello", {"text": " x "}, 0, {"event": 0, "text": "again"}]}"#),
            [
                "- session \"API\" (s1) finished its turn",
                "- dev server died\n  restart it",
                "- hello",
                "- x",
            ]
        );
        // The picked event stays what it was (it is dropped later like any other).
        let d = decide(&e, r#"{"deliver": [{"event": 2, "text": "slow"}]}"#).unwrap();
        assert_eq!((d[0].event, d[0].session.as_str()), (Event::Stuck(30), "s1"));
        // Control characters do not reach the bot's terminal; empty lines are no lines.
        assert_eq!(lines("{\"deliver\": [\"a\\u001bb\\rc\", \"  \"]}"), ["- abc"]);
        for bad in [
            "not json",
            "[0]",
            r#"{"deliver": 3}"#,
            r#"{"deliver": [3]}"#,
            r#"{"deliver": [-1]}"#,
            r#"{"deliver": [{"event": "0"}]}"#,
            r#"{"deliver": [{"text": 1}]}"#,
            r#"{"deliver": [null]}"#,
        ] {
            assert!(decide(&e, bad).is_err(), "{bad}");
        }
        let long = format!(r#"{{"deliver": ["{}"]}}"#, "x".repeat(MAX_TEXT + 1));
        assert!(decide(&e, &long).is_err());
        let many = format!(r#"{{"deliver": [{}]}}"#, vec!["\"n\""; MAX_NOTES + 1].join(","));
        assert!(decide(&e, &many).is_err());
    }

    #[test]
    fn what_a_hook_reads() {
        use crate::session::{SessionId, SessionMode, SessionTarget};
        let target = SessionTarget { provider: "shell".into(), account: None, configuration: "default".into() };
        let session = |title: &str, mode| Session::new(SessionId::new(), title, target.clone(), mode, "x".into());
        let bot = session("Bot", SessionMode::Bot);
        let mut w = session("API", SessionMode::Workspace);
        w.bot = Some(bot.id.clone());
        let other = session("Web", SessionMode::Workspace);
        let v = input(&bot, "helper", &[(&w, Some(Phase::Idle)), (&other, None)], &events(), false, 99);
        assert_eq!(v["version"], 1);
        assert_eq!((v["time"].as_u64(), v["tick"].as_bool()), (Some(99), Some(false)));
        assert_eq!(v["bot"], json!({"session": bot.id.as_str(), "title": "Bot", "profile": "helper"}));
        assert_eq!(v["sessions"][0]["id"], w.id.as_str());
        assert_eq!((v["sessions"][0]["worker"].as_bool(), v["sessions"][0]["state"].as_str()), (Some(true), Some("idle")));
        assert_eq!((v["sessions"][1]["worker"].as_bool(), v["sessions"][1]["state"].as_str()), (Some(false), Some("unknown")));
        let e = &v["events"];
        assert_eq!((e[0]["index"].as_u64(), e[0]["type"].as_str()), (Some(0), Some("answer_done")));
        assert_eq!(e[0]["text"], "session \"API\" (s1) finished its turn");
        assert_eq!((e[1]["type"].as_str(), e[1]["subject"].as_str(), e[1]["code"].as_u64()), (Some("terminal_exited"), Some("dev"), Some(3)));
        assert_eq!((e[2]["type"].as_str(), e[2]["minutes"].as_u64()), (Some("stuck"), Some(30)));
        assert!(e[0]["code"].is_null() && e[0]["target"].is_null());
        // A tick has no events.
        let t = input(&bot, "helper", &[], &[], true, 1);
        assert_eq!((t["tick"].as_bool(), t["events"].as_array().map(Vec::len)), (Some(true), Some(0)));
    }
}
