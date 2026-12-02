//! App script steps for terminal copies through OSC 52 (`MENINX_APP_SCRIPT_ONLY=osc52`): a
//! program in a terminal of the server (Claude Code's own mouse selection on a remote host,
//! which has no clipboard there) puts text on the app's clipboard with `ESC ] 52 ; c ; <base64>`.
//! A 공용 user terminal of the server prints such a sequence twice: without input from the user
//! (a replay must not overwrite the clipboard: nothing recorded), then right after the user's
//! input (recorded). Script mode records the copy instead of writing the OS clipboard.
//!
//! Run it against a remote server with `MENINX_REMOTE=ssh:<host>` (+ `MENINX_SSH_CONFIG`, and
//! `MENINX_REMOTE_COMMAND` for a test daemon with its own data dir), or against Local.
//! A child module of `script.rs`: it uses the script's helpers.

use crate::pc::Pc;
use super::*;

#[derive(Debug, Clone)]
pub(super) enum OStep {
    /// Open a 공용 terminal of the server's default shell.
    Open,
    /// Wait until it is attached and printed its prompt; keep its id.
    WaitTerm(u64),
    /// Print an OSC 52 copy of this text in it; `true`: as the user's input (keys in the view).
    Print(&'static str, bool),
    /// The app recorded this copy (`Some`) / nothing within the time (`None`).
    Expect(Option<&'static str>, u64),
    /// The terminal view laid out at this size (`Message::TermResize`, as the widget sends it).
    SetSize(u16, u16),
    /// A second client of the same server (the host's own Meninx) resizes the terminal.
    OtherResize(u16, u16),
    /// Wait until the other client's resize was answered.
    WaitOther(u64),
    /// Make the shell print its size as `SIZE=<cols>x<rows>` (typed input).
    PrintSize,
    /// The terminal shows this text.
    ExpectText(&'static str, u64),
    /// Stop and forget the terminal.
    Remove,
}

/// The other client's resize: `None` while running, then its result.
static OTHER: Mutex<Option<Result<(), String>>> = Mutex::new(None);

fn o(x: OStep) -> Step {
    Step::Osc52(x)
}

/// The terminal's id.
static TERM: Mutex<String> = Mutex::new(String::new());

/// `MENINX_APP_SCRIPT_ONLY=osc52`: startup, these steps and the server stop.
pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    // A remote daemon has no pid file here (`MarkDaemon` reads Local's).
    let remote = std::env::var("MENINX_REMOTE").is_ok_and(|v| !v.is_empty());
    let mut s = vec![
        Log("--- startup (osc52 only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(120_000),
    ];
    if !remote {
        s.push(MarkDaemon);
    }
    s.extend([
        Log("--- terminal copy through OSC 52"),
        o(OStep::Open),
        o(OStep::WaitTerm(30_000)),
        Wait(1500),
        o(OStep::Print("osc52-replayed", false)),
        o(OStep::Expect(None, 4000)),
        o(OStep::Print("osc52-copy-ok", true)),
        o(OStep::Expect(Some("osc52-copy-ok"), 15_000)),
        Log("--- another client resized the terminal: the next input restores this one's size"),
        o(OStep::SetSize(100, 30)),
        Wait(500),
        o(OStep::OtherResize(60, 20)),
        o(OStep::WaitOther(30_000)),
        Wait(1500),
        o(OStep::PrintSize),
        o(OStep::ExpectText("SIZE=100x30", 15_000)),
        o(OStep::Remove),
        Wait(500),
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]);
    s
}

/// The command line that makes the shell print an OSC 52 copy of `text` (ASCII): PowerShell on
/// a Windows server, a POSIX shell elsewhere.
fn print_command(app: &ServerApp, text: &str) -> String {
    let windows_shell = app.target.local && cfg!(windows);
    if windows_shell {
        format!(
            "Write-Host -NoNewline (\"$([char]27)]52;c;\" + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('{text}')) + \"$([char]7)\")\r"
        )
    } else {
        format!("printf '\\033]52;c;%s\\007' \"$(printf %s '{text}' | base64)\"\r")
    }
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: OStep, el: Duration) -> (bool, Task<Message>) {
    use crate::uterm::UTermMsg;
    let mut task = Task::none();
    let next = match st {
        OStep::Open => {
            app.osc52_copies.clear();
            task = Task::batch([
                app.update(pc, Message::UTerm(UTermMsg::Scope(true))),
                app.update(pc, Message::UTerm(UTermMsg::Open(String::new(), None, false))),
            ]);
            true
        }
        OStep::WaitTerm(ms) => match app.global_uterms.iter().find(|t| t.attached && t.term.last_offset() > 0) {
            Some(t) => {
                log(&format!("terminal {} ({}) attached", t.info.id, t.info.title));
                *TERM.lock().unwrap() = t.info.id.clone();
                sc.check(true, &format!("공용 terminal {} is attached and printed", t.info.id));
                true
            }
            None if el > Duration::from_millis(ms) => {
                sc.check(false, &format!("timeout: no attached 공용 terminal ({})", app.global_uterms.len()));
                true
            }
            None => false,
        },
        OStep::Print(text, user) => {
            let id = TERM.lock().unwrap().clone();
            let cmd = print_command(app, text);
            if user && let Some(t) = app.global_uterms.iter().find(|t| t.info.id == id) {
                // What the terminal view does for every key it sends.
                t.term.note_input();
            }
            log(&format!("print osc52 {text:?} in {id} (user input {user})"));
            task = app.update(pc, Message::TermInput(id, cmd.into_bytes()));
            true
        }
        OStep::Expect(want, ms) => {
            let got = app.osc52_copies.clone();
            match want {
                Some(w) if got.iter().any(|c| c == w) => {
                    sc.check(true, &format!("the copy {w:?} reached the clipboard ({got:?})"));
                    true
                }
                Some(w) if el > Duration::from_millis(ms) => {
                    sc.check(false, &format!("timeout: no copy {w:?} ({got:?})"));
                    true
                }
                None if !got.is_empty() => {
                    sc.check(false, &format!("a copy without the user's input reached the clipboard: {got:?}"));
                    true
                }
                None if el > Duration::from_millis(ms) => {
                    sc.check(true, "no copy without the user's input");
                    true
                }
                _ => false,
            }
        }
        OStep::SetSize(c, r) => {
            let id = TERM.lock().unwrap().clone();
            log(&format!("view size of {id}: {c}x{r}"));
            task = app.update(pc, Message::TermResize(id, c, r));
            true
        }
        OStep::OtherResize(c, r) => {
            let id = TERM.lock().unwrap().clone();
            *OTHER.lock().unwrap() = None;
            match app.target.transport.clone() {
                Ok(transport) => {
                    log(&format!("another client resizes {id} to {c}x{r}"));
                    task = Task::perform(
                        async move {
                            let opts = meninx_client::ClientOptions {
                                reconnect: false,
                                ..Default::default()
                            };
                            let client = meninx_client::Client::connect(transport, opts).await.map_err(|e| e.to_string())?;
                            client.resize(&id, c, r).await.map_err(|e| e.to_string())
                        },
                        |r| {
                            *OTHER.lock().unwrap() = Some(r);
                            Message::Tick
                        },
                    );
                }
                Err(e) => *OTHER.lock().unwrap() = Some(Err(e)),
            }
            true
        }
        OStep::WaitOther(ms) => match OTHER.lock().unwrap().clone() {
            Some(r) => {
                sc.check(r.is_ok(), &format!("the other client resized the terminal ({r:?})"));
                true
            }
            None if el > Duration::from_millis(ms) => {
                sc.check(false, "timeout: the other client's resize");
                true
            }
            None => false,
        },
        OStep::PrintSize => {
            let id = TERM.lock().unwrap().clone();
            let cmd = if app.target.local && cfg!(windows) {
                "Write-Host (\"SIZE=\" + $Host.UI.RawUI.WindowSize.Width + \"x\" + $Host.UI.RawUI.WindowSize.Height)\r"
            } else {
                "echo SIZE=$(stty size | awk '{print $2 \"x\" $1}')\r"
            };
            if let Some(t) = app.global_uterms.iter().find(|t| t.info.id == id) {
                t.term.note_input();
            }
            task = app.update(pc, Message::TermInput(id, cmd.as_bytes().to_vec()));
            true
        }
        OStep::ExpectText(needle, ms) => {
            let id = TERM.lock().unwrap().clone();
            let text = app
                .global_uterms
                .iter()
                .find(|t| t.info.id == id)
                .map(|t| t.term.visible_text().join("\n"))
                .unwrap_or_default();
            // The typed command line contains "SIZE=" too: look for a line starting with it.
            if text.lines().any(|l| l.trim_start().starts_with(needle)) {
                sc.check(true, &format!("the terminal shows {needle:?}"));
                true
            } else if el > Duration::from_millis(ms) {
                let tail: Vec<&str> = text.lines().filter(|l| l.contains("SIZE")).collect();
                sc.check(false, &format!("timeout: no {needle:?} ({tail:?})"));
                true
            } else {
                false
            }
        }
        OStep::Remove => {
            let id = TERM.lock().unwrap().clone();
            if !id.is_empty() {
                task = app.update(pc, Message::UTerm(UTermMsg::Remove(id)));
            }
            true
        }
    };
    (next, task)
}
