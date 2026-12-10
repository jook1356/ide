//! App script steps for `meninx_open_file`, the explorer following the tab in use and
//! `meninx_session`'s `ui` (`docs/open-file.md`, `follow.rs`): `MENINX_APP_SCRIPT_ONLY=openfile`.
//!
//! Against the local scratch daemon, in Korean. The tool calls are real ones: the session is
//! a shell (`cmd.exe`), whose process has the agent bridge's environment; the script types a
//! command into its terminal that runs the bridge's own MCP server (`meninx-server mcp`) with
//! a `tools/call` on its stdin and its answers in a file (no agent CLI, no prompt). Checked:
//! the tool opens a file in the editor at a line and the explorer expands to it and selects
//! it; switching tabs moves the selection, also while 변경 사항 is the side tab and while
//! Explore shows search results (which stay); the errors (a missing file, a folder, a prefix
//! with no folder open); what `meninx_session` answers (the tab, the cursor, the explorer's
//! selection); a tab in a detached window; and, when a prefix runs here
//! (`MENINX_APP_TEST_VIA`, default `wsl -e`), a file of an entered folder: opened, not
//! followed while the explorer shows the repository, followed once its root is picked.
//! Screenshots `openfile_*`. A child module of `script.rs`: it uses the script's helpers.

use std::sync::Mutex;

use super::*;
use crate::detail::{DetailMsg, Item, ItemKey, SideTab, qualify};
use crate::detail_hosts::Host;
use crate::pc::Pc;

/// The scratch folder behind the prefix.
const VIA_DIR: &str = "/var/tmp/meninx-open-file-app-script";

#[derive(Debug, Clone)]
pub(super) enum OStep {
    /// A file `deep/er/target.txt` (30 lines) in the session's worktree, committed or not.
    WriteDeep,
    /// Call a bridge tool as the session's agent would: `(tool, arguments as JSON)`;
    /// `{VIA}` in the arguments is the prefix under test.
    Mcp(&'static str, &'static str),
    /// The call answered; its text is kept.
    WaitMcp(u64),
    /// The kept answer is an error (or not) and contains this.
    ExpectMcp(bool, &'static str),
    /// The file (root-relative, of the shown root) is the shown tab, loaded, with the cursor
    /// on this line (0: any).
    WaitTab(&'static str, usize, u64),
    /// The explorer's tree selects this entry, shows its row and has its folders expanded.
    WaitSelected(&'static str, u64),
    /// The explorer's selection is (still) this, `None`: nothing.
    ExpectSel(Option<&'static str>),
    /// Show the open file's tab, as a click on it in 열린 항목 does.
    Activate(&'static str),
    /// Click the entry's row in the tree.
    Click(&'static str),
    /// The side panel's tab.
    Side(SideTab),
    ExpectSide(SideTab),
    /// Explore's search input.
    Search(&'static str),
    ExpectSearch(&'static str),
    /// Collapse the folder in the tree (a click on its expanded row).
    Collapse(&'static str),
    /// Move the open file's tab to a new detached window.
    Detach(&'static str),
    /// Show the tab in the detached window (a click on its tab there).
    WinShow(&'static str),
    /// The app window is the one in use again.
    UseMain,
    /// Every detached window back into the app window.
    Merge,
    /// The scratch folder behind the prefix (on a helper thread).
    ViaSetup,
    WaitViaSetup(u64),
    /// Enter it as a root of the session's explorer (as the user's dialog does).
    ViaAdd,
    /// The session has the entered root; the explorer still shows the repository.
    WaitViaRoot(u64),
    /// The explorer shows the entered root (picked from the dropdown) / the repository again.
    PickVia(bool),
    /// The file of the entered root is open (a tab), loaded.
    WaitViaTab(&'static str, u64),
    ViaCleanup,
}

fn o(x: OStep) -> Step {
    Step::OpenFile(x)
}

/// The prefix under test.
fn prefix() -> String {
    std::env::var("MENINX_APP_TEST_VIA").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "wsl -e".into())
}

/// The running call's answer file, and the last answer (is an error, text).
static OUT: Mutex<Option<PathBuf>> = Mutex::new(None);
static LAST: Mutex<(bool, String)> = Mutex::new((false, String::new()));
static CALLS: Mutex<u32> = Mutex::new(0);
/// The detached window of [`OStep::Detach`].
static WIN: Mutex<Option<u32>> = Mutex::new(None);
/// The prefix helper: `None` while it runs, then whether a shell ran behind the prefix.
static VIA: Mutex<Option<bool>> = Mutex::new(None);

fn via_ok() -> bool {
    *VIA.lock().unwrap() == Some(true)
}

/// Run `script` behind the prefix on a helper thread; `VIA` gets whether it ran.
fn via_sh(script: String) {
    *VIA.lock().unwrap() = None;
    let words: Vec<String> = prefix().split_whitespace().map(str::to_owned).collect();
    std::thread::spawn(move || {
        let ok = match words.split_first() {
            Some((prog, rest)) => command(prog)
                .args(rest)
                .args(["sh", "-c", &script])
                .output()
                .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ok")),
            None => false,
        };
        *VIA.lock().unwrap() = Some(ok);
    });
}

pub(super) fn steps_only() -> Vec<Step> {
    use OStep::*;
    use Step::*;
    const DEEP: &str = "deep/er/target.txt";
    vec![
        Log("--- startup (open file only)"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        WaitReady(30_000),
        MarkDaemon,
        o(ViaSetup),
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew { repo: Repo::Test, provider: "shell", title: "open file" },
        Submit,
        WaitCreated(90_000),
        WaitText(0, ">", 30_000),
        o(WriteDeep),
        Wait(1500),
        o(ExpectSel(None)),
        Shot("openfile_01_before"),
        // ---- the agent's tool opens a file at a line: the tab, the cursor, the explorer.
        Log("--- meninx_open_file"),
        o(Mcp("meninx_open_file", r#"{"path":"deep/er/target.txt","line":12,"column":3}"#)),
        o(WaitMcp(60_000)),
        o(ExpectMcp(false, "\"tab\": \"opened\"")),
        o(ExpectMcp(false, "target.txt")),
        o(WaitTab(DEEP, 12, 30_000)),
        o(WaitSelected(DEEP, 30_000)),
        Wait(600),
        Shot("openfile_02_agent_opened_revealed"),
        // The same file again: its tab is shown, not a second one; another line.
        o(Mcp("meninx_open_file", r#"{"path":"deep/er/target.txt","line":25}"#)),
        o(WaitMcp(60_000)),
        o(ExpectMcp(false, "\"tab\": \"shown\"")),
        o(WaitTab(DEEP, 25, 30_000)),
        // A second file, by its absolute-free path relative to the repository's folder.
        o(Mcp("meninx_open_file", r#"{"path":"src/util.ts"}"#)),
        o(WaitMcp(60_000)),
        o(ExpectMcp(false, "\"tab\": \"opened\"")),
        o(WaitTab("src/util.ts", 0, 30_000)),
        o(WaitSelected("src/util.ts", 30_000)),
        Wait(400),
        Shot("openfile_03_second_file"),
        // ---- switching tabs moves the selection.
        Log("--- the explorer follows the tab in use"),
        o(Activate(DEEP)),
        o(WaitSelected(DEEP, 10_000)),
        Wait(400),
        Shot("openfile_04_tab_switch_follows"),
        // A folder folded by the user is unfolded again for the tab shown next.
        o(Activate("src/util.ts")),
        o(WaitSelected("src/util.ts", 10_000)),
        o(Collapse("deep")),
        o(Activate(DEEP)),
        o(WaitSelected(DEEP, 10_000)),
        // While 변경 사항 is the side tab: the selection is kept right, the tab stays.
        o(Side(SideTab::Changes)),
        o(Activate("src/util.ts")),
        o(WaitSelected("src/util.ts", 10_000)),
        o(ExpectSide(SideTab::Changes)),
        Wait(400),
        Shot("openfile_05_changes_tab_stays"),
        o(Side(SideTab::Explore)),
        Wait(400),
        Shot("openfile_06_explore_selection_kept"),
        // While Explore shows search results: they stay, the tree's selection follows.
        o(Search("greet")),
        Wait(1500),
        o(Activate(DEEP)),
        o(WaitSelected(DEEP, 10_000)),
        o(ExpectSearch("greet")),
        Wait(300),
        Shot("openfile_07_search_stays"),
        o(Search("")),
        Wait(500),
        // ---- errors.
        Log("--- errors"),
        o(Mcp("meninx_open_file", r#"{"path":"deep/er/none.txt"}"#)),
        o(WaitMcp(60_000)),
        o(ExpectMcp(true, "does not exist")),
        o(Mcp("meninx_open_file", r#"{"path":"deep/er"}"#)),
        o(WaitMcp(60_000)),
        o(ExpectMcp(true, "is a folder")),
        o(Mcp("meninx_open_file", r#"{"path":"/opt/x","via":"docker exec -i no-such-box"}"#)),
        o(WaitMcp(60_000)),
        o(ExpectMcp(true, "no folder is open")),
        o(ExpectMcp(true, "meninx_explorer_open_via")),
        // Nothing was opened or moved by them.
        o(WaitTab(DEEP, 0, 5_000)),
        o(ExpectSel(Some(DEEP))),
        // ---- meninx_session: the tab in use, the cursor, the explorer's selection.
        Log("--- meninx_session ui"),
        o(Click("src")),
        Wait(1500),
        o(Mcp("meninx_session", "{}")),
        o(WaitMcp(60_000)),
        o(ExpectMcp(false, "\"active_tab\"")),
        o(ExpectMcp(false, "\"kind\": \"file\"")),
        o(ExpectMcp(false, "\"relative_path\": \"deep/er/target.txt\"")),
        o(ExpectMcp(false, "\"line\": 25")),
        o(ExpectMcp(false, "\"relative_path\": \"src\"")),
        o(ExpectMcp(false, "\"kind\": \"folder\"")),
        o(ExpectMcp(false, "\"reported_secs_ago\"")),
        // ---- a detached window: its tab is the tab in use while that window is.
        Log("--- detached window"),
        o(Detach("src/util.ts")),
        Wait(1500),
        o(WinShow("src/util.ts")),
        o(WaitSelected("src/util.ts", 10_000)),
        Wait(600),
        Shot("openfile_08_detached_tab_followed"),
        Wait(1200),
        o(Mcp("meninx_session", "{}")),
        o(WaitMcp(60_000)),
        o(ExpectMcp(false, "\"relative_path\": \"src/util.ts\"")),
        // Back in the app window: its shown tab is the one in use again.
        o(UseMain),
        o(Activate(DEEP)),
        o(WaitSelected(DEEP, 10_000)),
        // The agent shows the file that is in the window while the app window is in use: the
        // window's tab is shown and the explorer reveals it all the same.
        o(Mcp("meninx_open_file", r#"{"path":"src/util.ts","line":2}"#)),
        o(WaitMcp(60_000)),
        o(ExpectMcp(false, "\"tab\": \"shown\"")),
        o(WaitSelected("src/util.ts", 10_000)),
        o(Merge),
        Wait(1000),
        // ---- a folder entered through a prefix.
        Log("--- entered folder"),
        o(WaitViaSetup(120_000)),
        o(ViaAdd),
        o(WaitViaRoot(120_000)),
        o(Activate(DEEP)),
        o(WaitSelected(DEEP, 10_000)),
        // Not entered through that prefix's other folder: outside.
        o(Mcp("meninx_open_file", r#"{"path":"/etc/hostname","via":"{VIA}"}"#)),
        o(WaitMcp(120_000)),
        o(ExpectMcp(true, "outside the folder(s) open through")),
        o(Mcp("meninx_open_file", r#"{"path":"/var/tmp/meninx-open-file-app-script/sub/inner.txt","via":"{VIA}","line":2}"#)),
        o(WaitMcp(120_000)),
        o(ExpectMcp(false, "\"tab\": \"opened\"")),
        o(ExpectMcp(false, "\"via\"")),
        o(WaitViaTab("sub/inner.txt", 120_000)),
        // The explorer shows the repository: it stays, with its selection (the root is the one
        // of 변경 사항 and the commit footer too).
        o(PickVia(false)),
        o(ExpectSel(Some(DEEP))),
        Wait(500),
        Shot("openfile_09_via_tab_root_not_switched"),
        // Picked by the user: the file is revealed there.
        o(PickVia(true)),
        o(WaitSelected("sub/inner.txt", 120_000)),
        Wait(600),
        Shot("openfile_10_via_root_picked_revealed"),
        Wait(1200),
        o(Mcp("meninx_session", "{}")),
        o(WaitMcp(60_000)),
        o(ExpectMcp(false, "\"path\": \"/var/tmp/meninx-open-file-app-script/sub/inner.txt\"")),
        o(ExpectMcp(false, "\"via\"")),
        o(PickVia(false)),
        o(ViaCleanup),
        o(WaitViaSetup(60_000)),
        SetLang(LanguagePref::Fixed(Lang::En)),
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]
}

/// The shown root's key of the selected session.
fn shown_root(app: &ServerApp, sid: &str) -> String {
    app.detail(sid).map(|d| d.repo.clone()).unwrap_or_default()
}

/// The session's repository (its first repo), where the script's files are.
fn repo_key(app: &ServerApp, sid: &str) -> String {
    app.live(sid).and_then(|l| l.info.repos.first().map(|r| r.repo.clone())).unwrap_or_default()
}

fn via_key(app: &ServerApp, sid: &str) -> Option<String> {
    app.live(sid).and_then(|l| l.info.via_roots.first().map(|r| r.key.clone()))
}

/// The line of the answer file with JSON-RPC id 1: (is an error, text).
fn answer(file: &Path) -> Option<(bool, String)> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).find_map(|v| {
        if v.get("id").and_then(|i| i.as_u64()) != Some(1) {
            return None;
        }
        if let Some(e) = v.get("error") {
            return Some((true, e.to_string()));
        }
        let r = v.get("result")?;
        let text = r.pointer("/content/0/text").and_then(|t| t.as_str()).unwrap_or_default().to_owned();
        Some((r.get("isError").and_then(|b| b.as_bool()).unwrap_or(false), text))
    })
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: OStep, el: Duration) -> (bool, Task<Message>) {
    let mut task = Task::none();
    let late = |ms: u64| el > Duration::from_millis(ms);
    let sid = app.selected.clone().unwrap_or_default();
    // Wait for `ok`; a timeout fails with `what`.
    let wait = |sc: &mut Script, ok: bool, ms: u64, what: &str| {
        if ok || late(ms) {
            sc.check(ok, what);
            true
        } else {
            false
        }
    };
    // The steps about the entered folder are skipped where no prefix runs.
    let needs_via = matches!(
        st,
        OStep::ViaAdd | OStep::WaitViaRoot(_) | OStep::PickVia(_) | OStep::WaitViaTab(..) | OStep::ViaCleanup
    ) || matches!(&st, OStep::Mcp(_, a) if a.contains("{VIA}"));
    if needs_via && !via_ok() {
        log(&format!("SKIP (no shell behind {:?}): {st:?}", prefix()));
        // The calls that follow keep their last answer: skipped below by its marker.
        if matches!(st, OStep::Mcp(..)) {
            *OUT.lock().unwrap() = None;
            *LAST.lock().unwrap() = (false, "SKIPPED".into());
        }
        return (true, task);
    }
    let next = match st {
        OStep::WriteDeep => {
            let dir = app.live(&sid).and_then(|l| l.info.repos.first().map(|r| PathBuf::from(&r.path))).filter(|d| d.join("README.md").is_file());
            // The worktree is made after the session is listed.
            if dir.is_none() && !late(30_000) {
                return (false, task);
            }
            let r = dir.ok_or_else(|| "no worktree".to_owned()).and_then(|d| {
                let f = d.join("deep").join("er");
                std::fs::create_dir_all(&f).map_err(|e| e.to_string())?;
                let text: String = (1..=30).map(|i| format!("line {i} of the target\n")).collect();
                std::fs::write(f.join("target.txt"), text).map_err(|e| e.to_string())
            });
            sc.check(r.is_ok(), &format!("deep/er/target.txt written in the session's worktree: {r:?}"));
            true
        }
        OStep::Mcp(tool, args) => {
            let n = {
                let mut c = CALLS.lock().unwrap();
                *c += 1;
                *c
            };
            let args: serde_json::Value = serde_json::from_str(&args.replace("{VIA}", &prefix())).expect("the step's JSON");
            let native = |p: PathBuf| p.display().to_string().replace('/', "\\");
            let req = sc.evidence.join(format!("mcp-{n}-request.jsonl"));
            let out = sc.evidence.join(format!("mcp-{n}-answer.jsonl"));
            let _ = std::fs::remove_file(&out);
            let lines = [
                serde_json::json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "meninx-app-script", "version": "0"}}}),
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
            ];
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            let wrote = std::fs::write(&req, text);
            let exe = std::env::var_os(meninx_client::transport::SERVER_BIN_ENV)
                .map(PathBuf::from)
                .or_else(|| std::env::current_exe().ok().map(|e| e.with_file_name(if cfg!(windows) { "meninx-server.exe" } else { "meninx-server" })));
            let (Some(exe), Some(c), Ok(())) = (exe, app.online(), wrote) else {
                sc.check(false, &format!("{tool}: no server program, no connection or the request file could not be written"));
                return (true, task);
            };
            // The bridge's MCP server as the session's own process would start it (its
            // environment names the session); stdin stays open a few seconds so the call is
            // answered before the server sees its client leave.
            let line = if cfg!(windows) {
                format!(
                    "(type \"{}\" & ping -n 4 127.0.0.1 >nul) | \"{}\" mcp > \"{}\"\r",
                    native(req),
                    native(exe),
                    native(out.clone())
                )
            } else {
                format!("(cat '{}'; sleep 3) | '{}' mcp > '{}'\r", req.display(), exe.display(), out.display())
            };
            log(&format!("mcp call {n}: {tool} {args}"));
            *OUT.lock().unwrap() = Some(out);
            let s = sid.clone();
            task = Task::perform(async move { c.write(&s, line.into_bytes()).await }, |_| ()).discard();
            true
        }
        OStep::WaitMcp(ms) => {
            let out = OUT.lock().unwrap().clone();
            match out {
                // Skipped with its call.
                None => true,
                Some(f) => match answer(&f) {
                    Some((is_error, text)) => {
                        log(&format!("mcp answer (error {is_error}): {}", text.replace('\n', " ")));
                        *LAST.lock().unwrap() = (is_error, text);
                        true
                    }
                    None if late(ms) => {
                        sc.check(false, &format!("timeout: no answer in {}", f.display()));
                        *LAST.lock().unwrap() = (true, String::new());
                        true
                    }
                    None => false,
                },
            }
        }
        OStep::ExpectMcp(is_error, needle) => {
            let (e, text) = LAST.lock().unwrap().clone();
            if text == "SKIPPED" {
                return (true, task);
            }
            sc.check(
                e == is_error && text.contains(needle),
                &format!("the tool answered (error {is_error}) with {needle:?}: error {e}, {:?}", text.replace('\n', " ")),
            );
            true
        }
        OStep::WaitTab(path, line, ms) => {
            let key = ItemKey::File(qualify(&repo_key(app, &sid), path));
            let (ok, what) = match app.detail(&sid) {
                Some(d) => {
                    let cursor = match d.item(&key) {
                        Some(Item::File(f)) => f.view.as_ref().map(|v| v.cursor()),
                        _ => None,
                    };
                    let shown = app.area_active(Host::Main).map(|(_, k)| k);
                    let tabs = d.items.iter().filter(|(k, _)| *k == key).count();
                    (
                        shown.as_ref() == Some(&key) && tabs == 1 && cursor.is_some_and(|(l, _)| line == 0 || l == line),
                        format!("{path} is the shown tab (one tab: {tabs}) at line {line}: shown {shown:?}, cursor {cursor:?}"),
                    )
                }
                None => (false, "a session is selected".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        OStep::WaitSelected(path, ms) => {
            let (ok, what) = match app.detail(&sid) {
                Some(d) => {
                    let folders: Vec<&str> = path.match_indices('/').map(|(i, _)| &path[..i]).collect();
                    let expanded = folders.iter().all(|f| d.tree.is_expanded(f));
                    let row = d.tree.row_of(path);
                    (
                        d.tree.selected() == Some(path) && d.tree.selected_paths() == [path.to_owned()] && row.is_some() && expanded,
                        format!(
                            "the explorer selects {path}, expanded to it: selected {:?}, row {row:?}, folders expanded {expanded}, root {}",
                            d.tree.selected(),
                            d.repo
                        ),
                    )
                }
                None => (false, "a session is selected".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        OStep::ExpectSel(path) => {
            let sel = app.detail(&sid).and_then(|d| d.tree.selected().map(str::to_owned));
            sc.check(sel.as_deref() == path, &format!("the explorer's selection is {path:?}: {sel:?}"));
            true
        }
        OStep::Activate(path) => {
            let key = ItemKey::File(qualify(&repo_key(app, &sid), path));
            let open = app.detail(&sid).is_some_and(|d| d.item(&key).is_some());
            sc.check(open, &format!("{path} is an open tab"));
            task = app.update(pc, Message::Detail(sid, DetailMsg::Activate(key)));
            true
        }
        OStep::Click(path) => {
            let i = app.detail(&sid).and_then(|d| d.tree.row_of(path));
            sc.check(i.is_some(), &format!("{path} has a row in the tree: {i:?}"));
            if let Some(i) = i {
                task = app.update(pc, Message::Detail(sid, DetailMsg::Tree(meninx_views::TreeMessage::Click(i))));
            }
            true
        }
        OStep::Collapse(dir) => {
            let i = app.detail(&sid).filter(|d| d.tree.is_expanded(dir)).and_then(|d| d.tree.row_of(dir));
            if let Some(i) = i {
                task = app.update(pc, Message::Detail(sid.clone(), DetailMsg::Tree(meninx_views::TreeMessage::Click(i))));
            }
            let folded = app.detail(&sid).is_some_and(|d| !d.tree.is_expanded(dir));
            sc.check(folded, &format!("{dir} is folded by a click on its row ({i:?})"));
            true
        }
        OStep::Side(tab) => {
            task = app.update(pc, Message::Detail(sid, DetailMsg::Side(tab)));
            true
        }
        OStep::ExpectSide(tab) => {
            let side = app.detail(&sid).map(|d| d.side);
            sc.check(side == Some(tab), &format!("the side panel still shows {tab:?}: {side:?}"));
            true
        }
        OStep::Search(q) => {
            task = app.update(pc, Message::Detail(sid, DetailMsg::SearchInput(q.to_owned())));
            true
        }
        OStep::ExpectSearch(q) => {
            let query = app.detail(&sid).map(|d| d.search.query.clone());
            sc.check(query.as_deref() == Some(q), &format!("Explore's search is still {q:?}: {query:?}"));
            true
        }
        OStep::Detach(path) => {
            let key = ItemKey::File(qualify(&repo_key(app, &sid), path));
            let owner = app.workspace_owner(&sid);
            let n = app.add_frame(pc, None);
            *WIN.lock().unwrap() = Some(n);
            task = app.move_entries(pc, vec![(owner.clone(), key.clone())], Host::Win(n), None);
            let there = app.host_of(&owner, &key) == Host::Win(n);
            sc.check(there, &format!("{path} is in detached window {n}"));
            true
        }
        OStep::WinShow(path) => {
            let key = ItemKey::File(qualify(&repo_key(app, &sid), path));
            let owner = app.workspace_owner(&sid);
            let n = WIN.lock().unwrap().unwrap_or_default();
            task = app.show_in_window(pc, n, (owner, key.clone()));
            let shown = app.win_active(n).map(|(_, k)| k);
            sc.check(
                shown.as_ref() == Some(&key) && app.ui_host == Host::Win(n),
                &format!("window {n} shows {path} and is the window in use: {shown:?}, {:?}", app.ui_host),
            );
            true
        }
        OStep::UseMain => {
            // What the app window becoming active does (`window_focus`); no OS focus is moved.
            app.ui_host = Host::Main;
            true
        }
        OStep::Merge => {
            task = app.merge_windows(pc, None);
            true
        }
        OStep::ViaSetup => {
            via_sh(format!(
                "rm -rf {VIA_DIR} && mkdir -p {VIA_DIR}/sub && printf 'one\\ntwo\\nthree\\n' > {VIA_DIR}/sub/inner.txt && printf 'top\\n' > {VIA_DIR}/top.txt && echo ok"
            ));
            true
        }
        OStep::WaitViaSetup(ms) => {
            let done = *VIA.lock().unwrap();
            match done {
                Some(ok) => {
                    log(&format!("behind {:?}: a shell ran: {ok}", prefix()));
                    true
                }
                None if late(ms) => {
                    *VIA.lock().unwrap() = Some(false);
                    log(&format!("behind {:?}: the helper did not finish", prefix()));
                    true
                }
                None => false,
            }
        }
        OStep::ViaAdd => {
            if let Some(c) = app.online() {
                let (s, p) = (sid.clone(), prefix());
                task = Task::perform(
                    async move {
                        let r = c.via_root_add(&s, meninx_client::ViaRunner::Local, &p, VIA_DIR, Some("scratch"), false).await;
                        log(&format!("via.root_add: {:?}", r.map(|v| v.key)));
                    },
                    |_| (),
                )
                .discard();
            }
            true
        }
        OStep::WaitViaRoot(ms) => {
            let key = via_key(app, &sid);
            let shown = shown_root(app, &sid);
            wait(
                sc,
                key.is_some() && shown == repo_key(app, &sid),
                ms,
                &format!("the session has the entered root {key:?}; the explorer shows the repository ({shown})"),
            )
        }
        OStep::PickVia(on) => {
            let want = if on { via_key(app, &sid).unwrap_or_default() } else { repo_key(app, &sid) };
            if shown_root(app, &sid) != want {
                task = app.update(pc, Message::Detail(sid.clone(), DetailMsg::PickRepo(want.clone())));
            }
            let shown = shown_root(app, &sid);
            sc.check(shown == want, &format!("the explorer shows {} ({shown})", if on { "the entered root" } else { "the repository" }));
            true
        }
        OStep::WaitViaTab(path, ms) => {
            let key = ItemKey::File(qualify(&via_key(app, &sid).unwrap_or_default(), path));
            let (ok, what) = match app.detail(&sid) {
                Some(d) => {
                    let loaded = matches!(d.item(&key), Some(Item::File(f)) if f.view.is_some());
                    let shown = app.area_active(Host::Main).map(|(_, k)| k);
                    (
                        loaded && shown.as_ref() == Some(&key),
                        format!("{path} of the entered root is the shown tab, loaded {loaded}: {shown:?}"),
                    )
                }
                None => (false, "a session is selected".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        OStep::ViaCleanup => {
            via_sh(format!("rm -rf {VIA_DIR}; echo ok"));
            true
        }
    };
    (next, task)
}
