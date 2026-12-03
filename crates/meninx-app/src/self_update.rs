//! Meninx self-update from the app footer (`docs/self-update.md`; Hermes Desk's footer "Desk 빌드 후
//! 재시작", `DeskUpdateControl` / `selfUpdate.ts`): the update script (`scripts/meninx-update.ps1`
//! on Windows, its POSIX twin `scripts/meninx-update.sh` on Linux / macOS) pulls the repository (a pull that cannot fast-forward is skipped), builds, waits for the
//! user's restart, swaps and starts the new app, and rolls back when it does not come up. The
//! server (daemon) and its sessions stay; a changed protocol needs a server restart by the user.
//!
//! This manages the app's own binary, so it is the one place the app starts a build (the app
//! otherwise leaves processes, git and files to the server).

use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Fill, Widget as _};
use serde::{Deserialize, Serialize};

use crate::app::{ServerApp, Message};
use crate::pc::Pc;
use crate::i18n::tr;
use crate::icons::{Icon, icon};
use crate::style;
use crate::view::tip;

type El<'a> = Element<'a, Message>;

/// How often a run's status file is read.
pub const POLL: Duration = Duration::from_secs(1);
/// Height of the footer bar.
pub const FOOTER_H: f32 = 22.0;

/// The update script's status file (`docs/self-update.md`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Status {
    pub run_id: String,
    pub phase: String,
    pub at: u64,
    pub from: String,
    pub to: String,
    pub message: String,
    pub script_pid: u32,
}

impl Status {
    /// The script is working (or waiting for the restart).
    pub fn running(&self) -> bool {
        matches!(self.phase.as_str(), "pulling" | "building" | "ready" | "swapping")
    }
    fn finished(&self) -> bool {
        matches!(self.phase.as_str(), "done" | "failed" | "rolledBack")
    }
}

#[derive(Debug, Clone)]
pub enum UpdateMsg {
    /// Ask first (the confirm dialog).
    Ask,
    Start,
    /// The build is ready: restart into it.
    Apply,
}

/// The update script of this OS (in `scripts/`, copied to `<data>/self-update/` for a run).
const SCRIPT: &str = if cfg!(windows) { "meninx-update.ps1" } else { "meninx-update.sh" };

/// The repository this app was built from (`crates/meninx-app/../..`), or, when that checkout is
/// gone (a worktree: the update's own `<target>-src`, a session's), the original repository it
/// belonged to (`MENINX_REPO_ORIGIN`, `build.rs`). The first one that has this OS's script.
fn repo_root() -> PathBuf {
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let origin = env!("MENINX_REPO_ORIGIN");
    let usable = |p: &Path| {
        p.join(".git").exists() && p.join("Cargo.toml").is_file() && p.join("scripts").join(SCRIPT).is_file()
    };
    if usable(&built) || origin.is_empty() {
        return built;
    }
    let origin = PathBuf::from(origin);
    if usable(&origin) { origin } else { built }
}

/// Where the app runs from: `<target>/release` with `meninx[.exe]` (and `meninx-server[.exe]`).
/// On macOS that is the plain binary; an app bundle (`.../Contents/MacOS/meninx`) does not
/// qualify yet (docs/platforms.md "Self-update").
fn app_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    (dir.file_name()? == "release").then_some(dir)
}

/// Self-update works here: Windows, Linux or macOS, run from a release build of a repository
/// checkout that has this OS's script.
pub fn available() -> bool {
    let root = repo_root();
    cfg!(any(windows, target_os = "linux", target_os = "macos"))
        && app_dir().is_some()
        && root.join(".git").exists()
        && root.join("Cargo.toml").is_file()
        && root.join("scripts").join(SCRIPT).is_file()
}

fn files(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let d = data_dir.join("self-update");
    (
        d.join("status.json"),
        d.join("update.log"),
        d.join("apply-request"),
        d.join(SCRIPT),
    )
}

/// Read the status file (a BOM is skipped).
pub fn read_status(data_dir: &Path) -> Option<Status> {
    let (status, ..) = files(data_dir);
    let text = std::fs::read_to_string(status).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// At startup: a run waiting for this app to come up (`swapping`) is confirmed (`done`).
pub fn confirm_started(data_dir: &Path) {
    let Some(mut s) = read_status(data_dir) else {
        return;
    };
    if s.phase == "swapping" {
        s.phase = "done".into();
        s.message.clear();
        let (status, ..) = files(data_dir);
        if let Ok(json) = serde_json::to_string(&s) {
            let _ = write_atomic(&status, &json);
        }
    }
}

/// Start a run: copy the script, start it detached; returns its run id.
fn start(data_dir: &Path) -> Result<String, String> {
    let root = repo_root();
    let src = root.join("scripts").join(SCRIPT);
    if !src.is_file() {
        return Err(format!("update script not found: {}", src.display()));
    }
    let dir = app_dir().ok_or("not a release build")?;
    let target = dir.parent().ok_or("no target dir")?.to_path_buf();
    let (status, log, apply, script) = files(data_dir);
    std::fs::create_dir_all(status.parent().expect("dir")).map_err(|e| e.to_string())?;
    std::fs::copy(&src, &script).map_err(|e| format!("{}: {e}", src.display()))?;
    let _ = std::fs::remove_file(&apply);
    let _ = std::fs::write(&log, "");
    let run = format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    );
    let first = Status {
        run_id: run.clone(),
        phase: "pulling".into(),
        ..Default::default()
    };
    write_atomic(&status, &serde_json::to_string(&first).expect("json"))
        .map_err(|e| e.to_string())?;
    spawn_script(&script, &[
        ("-RepoRoot", root.as_os_str()),
        ("-AppDir", dir.as_os_str()),
        ("-TargetDir", target.as_os_str()),
        ("-StatusFile", status.as_os_str()),
        ("-LogFile", log.as_os_str()),
        ("-ApplyFile", apply.as_os_str()),
        ("-AppPid", std::ffi::OsStr::new(&std::process::id().to_string())),
        ("-RunId", std::ffi::OsStr::new(&run)),
    ])
    .map_err(|e| e.to_string())?;
    tracing::info!(run, script = %script.display(), app_dir = %dir.display(), "self-update started");
    Ok(run)
}

/// Start the script detached from the app: its own process group, outside the app's job when
/// allowed, with a hidden console (Windows PowerShell 5.1 exits at once without one).
#[cfg(windows)]
fn spawn_script(script: &Path, args: &[(&str, &std::ffi::OsStr)]) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in args {
        cmd.arg(k).arg(v);
    }
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
    if cmd.spawn().is_ok() {
        return Ok(());
    }
    // The job does not allow breakaway: start inside it.
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    cmd.spawn().map(drop)
}

/// Start the script with `/bin/sh` in its own process group (like the daemon, `spawn_daemon`), so
/// it outlives the app and a signal to the app's group does not reach it. Same arguments as the
/// `.ps1` (`scripts/meninx-update.sh` reads `-RepoRoot <dir>` and so on).
#[cfg(unix)]
fn spawn_script(script: &Path, args: &[(&str, &std::ffi::OsStr)]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("/bin/sh");
    cmd.arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    for (k, v) in args {
        cmd.arg(k).arg(v);
    }
    cmd.spawn().map(drop)
}

#[cfg(not(any(windows, unix)))]
fn spawn_script(_script: &Path, _args: &[(&str, &std::ffi::OsStr)]) -> std::io::Result<()> {
    Err(std::io::Error::other("self-update is not supported on this OS"))
}

/// The PC's self-update ([`crate::pc::Pc::update`]): one run at a time for the whole app,
/// whichever server is shown.
#[derive(Debug, Default)]
pub struct SelfUpdate {
    /// Possible here ([`available`]).
    pub available: bool,
    /// The last run's status as read from its file.
    pub status: Option<Status>,
    /// The run this app started or applied: it quits when that run swaps.
    pub run: Option<String>,
}

impl SelfUpdate {
    pub fn load(data_dir: &Path) -> Self {
        Self {
            available: available(),
            status: read_status(data_dir),
            run: None,
        }
    }

    /// A run works (or waits for the restart): no other may start.
    pub fn running(&self) -> bool {
        self.status.as_ref().is_some_and(Status::running)
    }

    /// Poll the status file while a run is going.
    pub fn polling(&self) -> bool {
        self.available && self.running()
    }

    /// Start a run (unless one is going).
    fn start(&mut self, data_dir: &Path) -> Result<(), String> {
        self.status = read_status(data_dir);
        if self.running() {
            return Ok(());
        }
        let run = start(data_dir)?;
        crate::script::log(&format!("self-update run {run}"));
        self.run = Some(run);
        self.status = read_status(data_dir);
        Ok(())
    }

    /// Read the status file; `true` when this app's run swaps (the app quits, the server and
    /// its sessions stay).
    pub fn tick(&mut self, data_dir: &Path) -> bool {
        let s = read_status(data_dir);
        let ours = s
            .as_ref()
            .is_some_and(|s| s.phase == "swapping" && self.run.as_deref() == Some(s.run_id.as_str()));
        self.status = s;
        ours
    }

    /// The build is ready: ask the script to restart into it.
    fn apply(&mut self, data_dir: &Path) -> Result<(), String> {
        let Some(s) = &self.status else {
            return Ok(());
        };
        if s.phase != "ready" {
            return Ok(());
        }
        let (_, _, apply, _) = files(data_dir);
        // Only the app that applied quits on `swapping`.
        self.run = Some(s.run_id.clone());
        write_atomic(&apply, &s.run_id).map_err(|e| e.to_string())
    }
}

impl Pc {
    /// Ask / start / apply, from the footer or the notice (the app's one run; the shell polls
    /// it, `shell.rs`).
    pub(crate) fn on_update(&mut self, m: UpdateMsg) {
        let r = match m {
            UpdateMsg::Ask => {
                self.modal = Some(crate::pc_dialogs::PcModal::SelfUpdate);
                Ok(())
            }
            UpdateMsg::Start => {
                self.modal = None;
                self.update.start(&self.data_dir)
            }
            UpdateMsg::Apply => self.update.apply(&self.data_dir),
        };
        if let Err(e) = r {
            self.update_start_failed(e);
        }
    }

    /// A run that could not start (or be applied): an error toast in the notification centre.
    fn update_start_failed(&mut self, e: String) {
        use crate::notices::{Notice, NoticeKey, Text};
        self.notices.push(
            Notice::error(Text::tr(move || tr::update_start_failed(&e)))
                .key(NoticeKey::Update)
                .toast(),
        );
    }

    /// The update run as a notice (one per run, key [`NoticeKey::Update`]): its steps as a running
    /// notice that the next step replaces, then "ready" with the restart button, then the
    /// result. (signature, notice, the run whose result this is: remembered as seen, so a result
    /// is shown once).
    ///
    /// [`NoticeKey::Update`]: crate::notices::NoticeKey::Update
    pub(crate) fn update_notice(pc: &Pc) -> Option<(String, crate::notice_view::AppNotice, Option<String>)> {
        use crate::notices::{ActionStyle, Notice, TaskState, Text};
        let s = pc.update.status.as_ref()?;
        let sig = format!("{}:{}", s.run_id, s.phase);
        let step = match s.phase.as_str() {
            "pulling" => Some(Text::tr(tr::update_step_pulling)),
            "building" => Some(Text::tr(tr::update_step_building)),
            "swapping" => Some(Text::tr(tr::update_step_swapping)),
            _ => None,
        };
        if let Some(step) = step {
            // The first step pops up; later ones only change the line in the list.
            let n = Notice::info(Text::tr(tr::update_button)).body(step).task(TaskState::Running).quiet();
            let n = if s.phase == "pulling" { n.toast() } else { n };
            return Some((sig, n, None));
        }
        if s.phase == "ready" {
            return Some((
                sig,
                Notice::info(Text::tr(tr::update_ready))
                    .task(TaskState::Done)
                    .action(Text::tr(tr::notice_restart), Message::Update(UpdateMsg::Apply), ActionStyle::Primary)
                    .toast(),
                None,
            ));
        }
        if !s.finished() || pc.prefs.update_seen.as_deref() == Some(s.run_id.as_str()) {
            return None;
        }
        let n = match s.phase.as_str() {
            "done" if s.message == "closed-before-restart" => Notice::success(Text::tr(tr::update_done_later)),
            "done" if !s.from.is_empty() && s.from != s.to => {
                let (from, to) = (s.from.clone(), s.to.clone());
                Notice::success(Text::tr(move || tr::update_done(&from, &to)))
            }
            "done" => Notice::success(Text::tr(tr::update_done_same)),
            "rolledBack" => Notice::error(Text::tr(tr::update_rolled_back)).task(TaskState::Failed),
            _ => {
                let m = last_line(&s.message).to_owned();
                Notice::error(Text::tr(move || tr::update_failed(&m))).task(TaskState::Failed)
            }
        };
        Some((sig, n.toast(), Some(s.run_id.clone())))
    }

}

impl ServerApp {
    /// This server's part of the footer: its indicator (Desk's process dot + dim label; it
    /// opens the settings page) and the selected session's account usage (`usage_ui.rs`).
    pub(crate) fn footer_parts(&self) -> (El<'_>, Option<El<'_>>) {
        let server = button(
            row![
                container(space().width(8).height(8)).style(style::dot(self.conn_color())),
                text(self.server_tooltip()).size(11).color(style::DIM),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([0, 4])
        .style(style::icon)
        .on_press(Message::SettingsTab(crate::ui_state::SettingsTab::Server));
        (server.boxed(), self.usage_chip())
    }
}

impl Pc {
    /// The footer: Desk's thin status bar under everything: the shown server's indicator and
    /// usage ([`ServerApp::footer_parts`]), and the app's self-update control.
    pub(crate) fn footer<'a>(&'a self, server: El<'a>, usage: Option<El<'a>>) -> El<'a> {
        let mut r = row![server, space().width(Fill)]
            .spacing(8)
            .align_y(Alignment::Center);
        if let Some(chip) = usage {
            r = r.push(chip);
        }
        let s = self.update.status.as_ref();
        if self.update.available {
            let small = |i: Icon, c, msg: Option<Message>, label: String| {
                tip(
                    button(icon(i, 12.0, c))
                        .padding(3)
                        .style(style::icon)
                        .on_press_maybe(msg)
                        .boxed(),
                    label,
                )
            };
            match s.map(|s| s.phase.as_str()) {
                Some("ready") => {
                    r = r.push(small(
                        Icon::Refresh,
                        style::PURPLE,
                        Some(Message::Update(UpdateMsg::Apply)),
                        tr::update_ready(),
                    ));
                }
                // Running: the steps are in the notification centre; here only a turning loader.
                Some(p @ ("pulling" | "building" | "swapping")) => {
                    let step = match p {
                        "pulling" => tr::update_step_pulling(),
                        "building" => tr::update_step_building(),
                        _ => tr::update_step_swapping(),
                    };
                    r = r.push(tip(
                        container(crate::icons::spinner(12.0, style::DIM)).padding(3).boxed(),
                        step,
                    ));
                }
                _ => {
                    r = r.push(small(
                        Icon::Hammer,
                        style::DIM,
                        Some(Message::Update(UpdateMsg::Ask)),
                        tr::update_button(),
                    ));
                }
            }
        }
        // A top border separates the bar from the rail / session list (same ground).
        let bar = container(r.padding([0, 8]))
            .height(FOOTER_H)
            .width(Fill)
            .align_y(Alignment::Center)
            .style(style::bg(style::SIDEBAR));
        column![
            container(space().height(1).width(Fill)).style(style::bg(style::BORDER)),
            bar,
        ]
        .boxed()
    }

    pub(crate) fn update_card(&self) -> El<'_> {
        column![
            text(tr::update_confirm_title()).size(18).font(style::bold()),
            text(tr::update_confirm_body()).size(13).color(style::DIM),
            row![
                space().width(Fill),
                button(text(tr::cancel()).size(13))
                    .padding([6, 14])
                    .style(style::secondary)
                    .on_press(Message::CloseModal),
                button(text(tr::update_start()).size(13))
                    .padding([6, 14])
                    .style(style::primary)
                    .on_press(Message::Update(UpdateMsg::Start)),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .width(480)
        .boxed()
    }
}

/// The first line of a script message (its detail; the log tail follows).
fn last_line(message: &str) -> &str {
    message.lines().next().unwrap_or("").trim()
}
