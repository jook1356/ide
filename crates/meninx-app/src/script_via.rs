//! App script steps for 들어가기 (`docs/via.md`, `via_ui.rs`): `MENINX_APP_SCRIPT_ONLY=via`.
//!
//! Against the local scratch daemon, with a prefix that runs on this machine
//! (`MENINX_APP_TEST_VIA`, default `wsl -e`: the default WSL distribution): 설정 → 서버's 들어가기
//! list (add, detect, delete confirm), a session's explorer entering a scratch folder there
//! (list, open, save, a conflicting save, new file, rename, delete), a second root as another user
//! (its badge), the button under a folder that may not be listed (the detection is injected: no
//! container holds a scratch folder) and its dialog, closing a root, and 새 세션 → 원격(SSH)'s
//! 들어가기 chips. Everything in Korean, the dialog once in English. A child module of
//! `script.rs`: it uses the script's helpers.

use std::sync::Mutex;

use meninx_client::{ViaDetection, ViaRuntime, ViaTarget};
use meninx_views::TreeEvent;

use super::*;
use crate::detail::{FileBar, Item, ItemKey, qualify};
use crate::pc::Pc;
use crate::via_ui::ViaMsg;

/// The scratch folder behind the prefix.
const DIR: &str = "/var/tmp/meninx-via-app-script";

#[derive(Debug, Clone)]
pub(super) enum VStep {
    /// The `repo / branch` dropdown opened / closed.
    BranchMenu(bool),
    /// Run a shell script behind the prefix on a helper thread (not on the UI thread).
    Sh(&'static str),
    /// Keep something running behind the prefix while the script runs (a WSL distribution stops
    /// when idle: each prefix run would then start it again, some 10 s), and end it.
    KeepAlive,
    StopKeepAlive,
    /// The helper finished (its output is logged), successfully.
    WaitSh(u64),
    /// The helper's output contains this.
    ExpectSh(&'static str),
    /// The saved entries are this many.
    WaitEntries(usize, u64),
    /// 설정's detection answered.
    WaitSettingsDetected(u64),
    /// Open the 들어가기 dialog of the selected session.
    OpenDialog,
    /// The dialog's detection answered.
    WaitDialogDetected(u64),
    /// Type the test prefix (with these words inserted after its program) and folder.
    Fill(&'static str, &'static str),
    /// The selected session has this many entered roots, and shows the last one.
    WaitRoots(usize, bool, u64),
    /// The dialog refused with this error id's text shown.
    WaitDialogError(u64),
    /// A tree event on the shown root, as the tree's rows and menu send it.
    TreeEv(TreeEvent),
    /// Click the entry's row in the shown tree (a folder: expand it).
    Click(&'static str),
    /// The shown tree has (or no longer has) this entry.
    WaitEntry(&'static str, bool, u64),
    /// The file of the shown root is open and loaded with this text in it.
    WaitOpen(&'static str, &'static str, u64),
    /// Save the open file with this text (checked against the version it was read at).
    WriteFile(&'static str, &'static str),
    /// The save finished: `true` = written, `false` = refused as a conflict (the bar).
    WaitWritten(&'static str, bool, u64),
    /// The folder under the shown root could not be listed (its error row).
    WaitTreeError(&'static str, u64),
    /// A container holds the folder that could not be listed (what the host would answer).
    InjectBlocked(&'static str),
    /// The folder's error row is there; press its 자세히.
    PressBlocked(&'static str),
    /// The popup shows why the folder could not be listed, with this many containers holding it
    /// (0: no way in is offered).
    ExpectDetails(usize),
    /// The same popup is the choice of where to open, the first container picked.
    ExpectBlockedDialog,
    /// Remember these entries of the shown folder as 복사 (or 잘라내기) does.
    Clip(&'static [&'static str], bool),
    /// 붙여넣기 into this folder of the shown one.
    Paste(&'static str),
    /// Show the entered root (`true`) or the session's own folder.
    Show(bool),
    /// The session's own folder holds this entry on disk (or not).
    ExpectLocal(&'static str, bool),
    /// Open the tree's menu on this entry (`None`: close it); it offers 다운로드… (or not).
    Menu(Option<&'static str>, bool),
    /// 다운로드… of these entries of the shown folder into the script's folder (no dialog).
    Download(&'static [&'static str]),
    /// The script's download folder does not hold this.
    NotDownloaded(&'static str),
    /// Open (or close) the 열린 항목 menu of the shown item; the file is on this PC's disk (or not).
    ItemMenu(bool, bool),
    /// 취소 of every download running.
    CancelDownloads,
    /// The script's download folder holds this file with these bytes (`None`: any).
    Downloaded(&'static str, Option<&'static [u8]>),
    /// At least this many notices (the session's toasts) say this.
    WaitNotice(&'static str, usize, u64),
    /// The session's attachments hold a file of this name.
    WaitAttached(&'static str, u64),
    /// The session's provider as the app knows it (the popup's 세션에 맡기기 follows it).
    Provider(&'static str),
    /// The open popup offers 세션에 맡기기 (or not).
    ExpectAsk(bool),
    /// The daemon asks whether the agent may open a folder in the explorer.
    AskApproval,
    /// That question is shown (or gone).
    ExpectApproval(bool),
    /// ✕ on the shown root.
    CloseShown,
    /// 새 세션 → 원격(SSH) shows the host's entry as a chip; pick it.
    PickNewEntry(&'static str),
    /// The new-session form holds this prefix (`None`: SFTP) and folder.
    ExpectNewVia(Option<&'static str>, &'static str),
}

fn v(x: VStep) -> Step {
    Step::Via(x)
}

fn via(m: ViaMsg) -> Step {
    Step::App(Message::Via(m))
}

/// The prefix under test.
fn prefix() -> String {
    std::env::var("MENINX_APP_TEST_VIA").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "wsl -e".into())
}

/// The prefix with `words` after its program (`wsl -e` + `-u root` = `wsl -u root -e`).
fn prefix_with(words: &str) -> String {
    let p = prefix();
    if words.is_empty() {
        return p;
    }
    match p.split_once(' ') {
        Some((prog, rest)) => format!("{prog} {words} {rest}"),
        None => format!("{p} {words}"),
    }
}

pub(super) fn steps_only() -> Vec<Step> {
    use Step::*;
    use VStep::*;
    let ssh_mode = || {
        App(Message::WorkPath(crate::work_path_ui::WpMsg::Mode(meninx_proto::agents::WorkMode::Ssh)))
    };
    vec![
        Log("--- startup (via only)"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        WaitReady(30_000),
        MarkDaemon,
        v(KeepAlive),
        // A scratch folder behind the prefix: a file, a folder, a folder only root may list (the
        // explorer enters as `nobody`, the helper runs as the prefix's own user).
        v(Sh("rm -rf /var/tmp/meninx-via-app-script && mkdir -p /var/tmp/meninx-via-app-script/sub /var/tmp/meninx-via-app-script/locked \
              && printf 'hello via\\n' > /var/tmp/meninx-via-app-script/hello.txt \
              && printf 'inner\\n' > /var/tmp/meninx-via-app-script/sub/inner.txt \
              && chmod -R 777 /var/tmp/meninx-via-app-script && chmod 000 /var/tmp/meninx-via-app-script/locked && id -un")),
        v(WaitSh(60_000)),
        // ---- 설정 → 서버: the 들어가기 list.
        GoPage(Page::Settings),
        App(Message::SettingsTab(crate::ui_state::SettingsTab::Server)),
        Wait(1200),
        SnapTo(crate::app::PAGE_SCROLL_ID, 1.0),
        Wait(300),
        Shot("via_01_settings_empty"),
        via(ViaMsg::SetName("scratch".into())),
        via(ViaMsg::SetPrefix(prefix_with("-u nobody"))),
        via(ViaMsg::SetPath(DIR.into())),
        via(ViaMsg::SetAdd),
        v(WaitEntries(1, 10_000)),
        via(ViaMsg::SetName("gateway".into())),
        via(ViaMsg::SetHost("tester@box.invalid".into())),
        via(ViaMsg::SetPrefix("docker exec -i -u hermes sw-hermes-gateway".into())),
        via(ViaMsg::SetPath("/opt/data".into())),
        via(ViaMsg::SetAdd),
        v(WaitEntries(2, 10_000)),
        // A prefix that is not one is refused, the list stays.
        via(ViaMsg::SetHost(String::new())),
        via(ViaMsg::SetPrefix("docker exec 'unclosed".into())),
        via(ViaMsg::SetAdd),
        Wait(1500),
        v(WaitEntries(2, 5_000)),
        SnapTo(crate::app::PAGE_SCROLL_ID, 1.0),
        Wait(300),
        Shot("via_02_settings_refused"),
        via(ViaMsg::SetPrefix(String::new())),
        // What runs on this machine (docker / podman / WSL, whatever is installed).
        via(ViaMsg::SetDetect),
        v(WaitSettingsDetected(60_000)),
        Wait(300),
        SnapTo(crate::app::PAGE_SCROLL_ID, 1.0),
        Wait(300),
        Shot("via_03_settings_detected"),
        via(ViaMsg::SetDeleteArm(Some(1))),
        Wait(300),
        SnapTo(crate::app::PAGE_SCROLL_ID, 1.0),
        Wait(200),
        Shot("via_04_settings_delete_confirm"),
        via(ViaMsg::SetDeleteArm(None)),
        // ---- a session's explorer.
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew { repo: Repo::Test, provider: "shell", title: "via" },
        Submit,
        WaitCreated(90_000),
        Wait(1500),
        Shot("via_05_explorer_before"),
        v(OpenDialog),
        v(WaitDialogDetected(60_000)),
        Wait(300),
        Shot("via_06_dialog"),
        // A folder that is not there: refused in the dialog.
        v(Fill("", "/var/tmp/meninx-via-app-script/none")),
        via(ViaMsg::Submit),
        v(WaitDialogError(30_000)),
        Wait(300),
        Shot("via_07_dialog_error"),
        // The saved entry: its prefix and default folder.
        via(ViaMsg::Entry(0)),
        Wait(300),
        Shot("via_08_dialog_entry"),
        via(ViaMsg::Submit),
        v(WaitRoots(1, true, 30_000)),
        v(WaitEntry("hello.txt", true, 60_000)),
        Wait(500),
        Shot("via_09_explorer_root"),
        v(Click("sub")),
        v(WaitEntry("sub/inner.txt", true, 60_000)),
        v(TreeEv(TreeEvent::Open("hello.txt".into()))),
        v(WaitOpen("hello.txt", "hello via", 60_000)),
        Wait(500),
        Shot("via_10_file_badge"),
        // Save through the prefix, read back behind it.
        v(WriteFile("hello.txt", "saved from the app\n")),
        v(WaitWritten("hello.txt", true, 60_000)),
        v(Sh("cat /var/tmp/meninx-via-app-script/hello.txt")),
        v(WaitSh(30_000)),
        v(ExpectSh("saved from the app")),
        // Changed behind the app's back: the next save is refused (the conflict bar).
        v(Sh("printf 'changed elsewhere\\n' > /var/tmp/meninx-via-app-script/hello.txt")),
        v(WaitSh(30_000)),
        v(WriteFile("hello.txt", "mine\n")),
        v(WaitWritten("hello.txt", false, 60_000)),
        Wait(400),
        Shot("via_11_save_conflict"),
        v(Sh("cat /var/tmp/meninx-via-app-script/hello.txt")),
        v(WaitSh(30_000)),
        v(ExpectSh("changed elsewhere")),
        // New file, new folder, rename, delete (permanent: no recycle bin there).
        v(TreeEv(TreeEvent::CreateFile { dir: String::new(), name: "new.txt".into() })),
        v(WaitEntry("new.txt", true, 60_000)),
        v(TreeEv(TreeEvent::CreateFolder { dir: "sub".into(), name: "made".into() })),
        v(WaitEntry("sub/made", true, 60_000)),
        v(TreeEv(TreeEvent::Rename { path: "new.txt".into(), new_name: "renamed.txt".into() })),
        v(WaitEntry("renamed.txt", true, 60_000)),
        v(WaitEntry("new.txt", false, 5_000)),
        Wait(400),
        Shot("via_12_created_renamed"),
        v(TreeEv(TreeEvent::Delete(vec!["renamed.txt".into()]))),
        Wait(400),
        Shot("via_13_delete_permanent"),
        App(Message::DeleteEntryConfirm),
        v(WaitEntry("renamed.txt", false, 60_000)),
        v(Sh("ls -1 /var/tmp/meninx-via-app-script /var/tmp/meninx-via-app-script/sub")),
        v(WaitSh(30_000)),
        v(ExpectSh("made")),
        // ---- copy / cut / paste and 입력창에 첨부 behind the prefix and between folders
        // (`explore_actions.rs`; the entries are remembered as 복사 / 잘라내기 does, without
        // the OS clipboard, which a script leaves alone).
        v(Sh("mkdir -p /var/tmp/meninx-via-app-script/ro && printf 'stay\\n' > /var/tmp/meninx-via-app-script/ro/keep.txt \
              && chmod 755 /var/tmp/meninx-via-app-script/ro && chmod 644 /var/tmp/meninx-via-app-script/ro/keep.txt && echo made-ro")),
        v(WaitSh(30_000)),
        v(ExpectSh("made-ro")),
        // Inside the root: a copy, and a second one beside it (` copy`).
        v(Clip(&["hello.txt"], false)),
        v(Paste("sub")),
        v(WaitEntry("sub/hello.txt", true, 60_000)),
        v(Paste("sub")),
        v(WaitEntry("sub/hello copy.txt", true, 60_000)),
        Wait(400),
        Shot("via_13a_paste_in_root"),
        // From the root into the session's own folder: a folder with what is in it.
        v(Clip(&["sub"], false)),
        v(Show(false)),
        Wait(800),
        v(Paste("")),
        v(WaitEntry("sub", true, 60_000)),
        v(WaitNotice("항목 1개를 붙여넣었어요", 3, 60_000)),
        v(ExpectLocal("sub/made", true)),
        v(ExpectLocal("sub/hello copy.txt", true)),
        Wait(400),
        Shot("via_13b_paste_into_session_folder"),
        // A cut in the session's folder pasted behind the prefix: moved there.
        v(TreeEv(TreeEvent::CreateFile { dir: String::new(), name: "moved.txt".into() })),
        v(WaitEntry("moved.txt", true, 30_000)),
        v(Clip(&["moved.txt"], true)),
        v(Show(true)),
        v(WaitEntry("hello.txt", true, 60_000)),
        v(Paste("sub")),
        v(WaitEntry("sub/moved.txt", true, 60_000)),
        v(ExpectLocal("moved.txt", false)),
        Wait(400),
        Shot("via_13c_cut_moved_behind_prefix"),
        // A cut of what the prefix's user may not remove: copied, and the toast says the
        // original is still there.
        v(Clip(&["ro/keep.txt"], true)),
        v(Show(false)),
        Wait(800),
        v(Paste("")),
        v(WaitEntry("keep.txt", true, 60_000)),
        v(WaitNotice("지우지 못했어요", 1, 60_000)),
        Wait(300),
        Shot("via_13d_cut_original_kept"),
        v(Sh("cat /var/tmp/meninx-via-app-script/ro/keep.txt")),
        v(WaitSh(30_000)),
        v(ExpectSh("stay")),
        // 입력창에 첨부 of a file behind the prefix: a copy in the session's attachments.
        v(Show(true)),
        v(WaitEntry("hello.txt", true, 60_000)),
        v(TreeEv(TreeEvent::Attach(vec!["hello.txt".into()]))),
        v(WaitAttached("hello.txt", 60_000)),
        Wait(500),
        Shot("via_13e_attached_from_prefix"),
        // Into another session: what was copied behind the prefix of the first.
        v(Clip(&["sub/inner.txt", "hello.txt"], false)),
        FillNew { repo: Repo::Test, provider: "shell", title: "via 2" },
        Submit,
        WaitCreated(90_000),
        Wait(1500),
        v(Paste("")),
        v(WaitEntry("inner.txt", true, 60_000)),
        v(WaitEntry("hello.txt", true, 60_000)),
        v(WaitNotice("항목 2개를 붙여넣었어요", 1, 60_000)),
        Wait(400),
        Shot("via_13f_paste_into_other_session"),
        Select(0),
        Wait(1500),
        // ---- 다운로드… (`download.rs`): offered where the entries are not on this PC's disk.
        // The session's own folder is: its menu has the file manager instead.
        v(Show(false)),
        Wait(800),
        v(Menu(Some("keep.txt"), false)),
        Wait(400),
        Shot("via_13g_menu_local_no_download"),
        v(Menu(None, false)),
        v(Sh("cd /var/tmp/meninx-via-app-script && mkdir -p dl/deep/er dl/empty && : > dl/zero && printf 'a\\0b\\377' > dl/deep/bin               && printf 'x\n' > dl/deep/er/x.txt && head -c 40000000 /dev/zero > dl/big.bin && echo made-dl")),
        v(WaitSh(60_000)),
        v(ExpectSh("made-dl")),
        v(Show(true)),
        v(WaitEntry("dl", true, 60_000)),
        v(Menu(Some("dl"), true)),
        Wait(400),
        Shot("via_13h_menu_download"),
        v(Menu(None, true)),
        // The open file of the root: its 열린 항목 menu has no file manager either.
        v(ItemMenu(true, false)),
        Wait(400),
        Shot("via_13h2_item_menu_no_reveal"),
        v(ItemMenu(false, false)),
        // A folder (sub-folders, an empty one, a binary and an empty file, a large one) and a
        // file: the notice follows it, then says what came and offers the folder.
        v(Download(&["dl", "hello.txt", "dl/zero"])),
        v(WaitNotice("내려받는 중", 1, 10_000)),
        Wait(2500),
        Shot("via_13i_download_running"),
        v(WaitNotice("개를 내려받았어요", 1, 300_000)),
        Wait(300),
        Shot("via_13j_download_done"),
        v(Downloaded("hello.txt", None)),
        v(Downloaded("dl/zero", Some(b""))),
        v(Downloaded("dl/deep/bin", Some(b"a\0b\xff"))),
        v(Downloaded("dl/deep/er/x.txt", Some(b"x\n"))),
        v(Downloaded("dl/big.bin", None)),
        // Again: nothing is overwritten, the new ones get ` (1)`. One that is not there is
        // said at the end, the rest still comes.
        v(Download(&["hello.txt", "dl/deep", "gone.txt"])),
        v(WaitNotice("실패 1개", 1, 120_000)),
        Wait(300),
        Shot("via_13k_download_one_failed"),
        v(Downloaded("hello (1).txt", None)),
        v(Downloaded("deep/er/x.txt", Some(b"x\n"))),
        // 취소 while the large file comes: it stops, and the piece of a file is not kept.
        v(Download(&["dl/big.bin"])),
        v(CancelDownloads),
        v(WaitNotice("내려받기를 취소했어요", 1, 120_000)),
        v(NotDownloaded("big.bin")),
        Wait(300),
        Shot("via_13l_download_cancelled"),
        v(Sh("rm -rf /var/tmp/meninx-via-app-script/dl && echo gone-dl")),
        v(WaitSh(30_000)),
        v(ExpectSh("gone-dl")),
        // A folder the account may not list: its error row; a container holding it (injected)
        // puts the button under it, which opens the dialog on that folder.
        v(Click("locked")),
        v(WaitTreeError("locked", 60_000)),
        Wait(300),
        Shot("via_14_blocked_row"),
        // 자세히: the popup with the path and why; nothing holds the folder, so no way in.
        v(PressBlocked("locked")),
        Wait(500),
        v(ExpectDetails(0)),
        Shot("via_15_details_plain"),
        CloseModal,
        Wait(300),
        // Containers holding it (what the host would answer, injected): the popup offers
        // 컨테이너 안에서 열기, which turns the same popup into the choice of where to open.
        v(InjectBlocked("locked")),
        Wait(300),
        v(PressBlocked("locked")),
        Wait(500),
        v(ExpectDetails(2)),
        Shot("via_16_details"),
        // 세션에 맡기기 shows only where an agent runs (this session is a shell: the provider
        // is changed in the app's own copy for the shots; nothing is sent to anyone).
        v(ExpectAsk(false)),
        v(Provider("claude")),
        v(ExpectAsk(true)),
        Wait(300),
        Shot("via_16_details_agent"),
        via(ViaMsg::Pick),
        Wait(500),
        v(ExpectBlockedDialog),
        Shot("via_17_pick_agent"),
        v(Provider("shell")),
        v(ExpectAsk(false)),
        Wait(300),
        Shot("via_17_pick"),
        via(ViaMsg::Target(1)),
        Wait(300),
        Shot("via_18_pick_second"),
        via(ViaMsg::Target(0)),
        SetLang(LanguagePref::Fixed(Lang::En)),
        Wait(500),
        Shot("en_via_17_pick"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        Wait(300),
        // The same folder as root (the dialog's 저장 keeps the prefix): a second root with its
        // user badge, and the folder lists.
        v(Fill("-u root", "/var/tmp/meninx-via-app-script/locked")),
        via(ViaMsg::Save(true)),
        Wait(300),
        Shot("via_19_pick_save"),
        via(ViaMsg::Submit),
        v(WaitRoots(2, true, 30_000)),
        v(WaitEntries(3, 10_000)),
        Wait(1500),
        Shot("via_20_two_roots"),
        // The roots dropdown: the session folder and both entered folders (✕ each).
        via(ViaMsg::RootsMenu(true)),
        Wait(400),
        Shot("via_20_roots_dropdown"),
        via(ViaMsg::RootsMenu(false)),
        Wait(200),
        // ✕: the root goes; the session's own folder is shown again.
        v(CloseShown),
        v(WaitRoots(1, false, 60_000)),
        Wait(800),
        Shot("via_21_root_closed"),
        // The repo's `repo / branch` dropdown lists the root left (✕ closes it there too).
        v(BranchMenu(true)),
        Wait(500),
        Shot("via_21_branch_dropdown_roots"),
        v(BranchMenu(false)),
        Wait(200),
        // The agent's meninx_explorer_open_via asks the user (the question as the daemon hands
        // it over; closing it refuses).
        v(AskApproval),
        Wait(400),
        v(ExpectApproval(true)),
        Shot("via_21_approval_explorer"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        Wait(400),
        Shot("en_via_21_approval_explorer"),
        SetLang(LanguagePref::Fixed(Lang::Ko)),
        CloseModal,
        Wait(300),
        v(ExpectApproval(false)),
        // ---- 새 세션 → 원격(SSH): the host's saved entry as a chip.
        App(Message::OpenNew),
        Wait(800),
        ssh_mode(),
        Wait(1500),
        v(ExpectNewVia(None, "")),
        Shot("via_22_new_session_none"),
        v(PickNewEntry("gateway")),
        Wait(400),
        v(ExpectNewVia(Some("docker exec -i -u hermes sw-hermes-gateway"), "/opt/data")),
        Shot("via_23_new_session_entry"),
        via(ViaMsg::NewVia(Some(String::new()))),
        via(ViaMsg::NewVia(Some("sudo -n -u postgres".into()))),
        Wait(400),
        v(ExpectNewVia(Some("sudo -n -u postgres"), "/opt/data")),
        Shot("via_24_new_session_typed"),
        via(ViaMsg::NewVia(None)),
        Wait(200),
        v(ExpectNewVia(None, "/opt/data")),
        CloseModal,
        Wait(400),
        // ---- the list in 설정 after the explorer's 저장.
        GoPage(Page::Settings),
        App(Message::SettingsTab(crate::ui_state::SettingsTab::Server)),
        Wait(1200),
        SnapTo(crate::app::PAGE_SCROLL_ID, 1.0),
        Wait(300),
        Shot("via_25_settings_saved_from_dialog"),
        via(ViaMsg::SetDelete(2)),
        v(WaitEntries(2, 10_000)),
        v(Sh("chmod 700 /var/tmp/meninx-via-app-script/locked; rm -rf /var/tmp/meninx-via-app-script; ls /var/tmp | grep -c meninx-via-app-script; echo done")),
        v(WaitSh(30_000)),
        v(ExpectSh("done")),
        v(StopKeepAlive),
        SetLang(LanguagePref::Fixed(Lang::En)),
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]
}

/// The helper's result: `None` while it runs.
static SH: Mutex<Option<(bool, String)>> = Mutex::new(None);
/// The last finished helper's output.
static LAST: Mutex<String> = Mutex::new(String::new());

/// The process kept running behind the prefix ([`VStep::KeepAlive`]).
static KEEP: Mutex<Option<std::process::Child>> = Mutex::new(None);

/// The prefix's program with its words, without a console window.
/// Where the script downloads to: beside its data folder.
fn download_dir() -> std::path::PathBuf {
    let data = std::env::var("MENINX_DATA_DIR").map(std::path::PathBuf::from).unwrap_or_default();
    data.parent().map(|p| p.join("downloads")).unwrap_or_else(|| data.join("downloads"))
}

fn command(words: &[String]) -> std::process::Command {
    let mut cmd = std::process::Command::new(&words[0]);
    cmd.args(&words[1..]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: no console flashes over the app.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Run `script` with `sh -c` behind the prefix.
fn sh(script: &'static str) {
    *SH.lock().unwrap() = None;
    let words: Vec<String> = prefix().split_whitespace().map(str::to_owned).collect();
    std::thread::spawn(move || {
        let mut cmd = command(&words);
        cmd.args(["sh", "-c", script]);
        let r = match cmd.output() {
            Ok(o) => (
                o.status.success(),
                format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
            ),
            Err(e) => (false, e.to_string()),
        };
        *SH.lock().unwrap() = Some(r);
    });
}

pub(super) fn run(pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: VStep, el: Duration) -> (bool, Task<Message>) {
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
    let next = match st {
        VStep::Sh(script) => {
            log(&format!("via sh: {} sh -c {script:?}", prefix()));
            sh(script);
            true
        }
        VStep::KeepAlive => {
            let words: Vec<String> = prefix().split_whitespace().map(str::to_owned).collect();
            let child = command(&words)
                .args(["sleep", "1800"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            sc.check(child.is_ok(), &format!("something keeps running behind {:?}: {:?}", prefix(), child.as_ref().map(|c| c.id())));
            *KEEP.lock().unwrap() = child.ok();
            true
        }
        VStep::StopKeepAlive => {
            if let Some(mut c) = KEEP.lock().unwrap().take() {
                // Our own child, by its handle.
                let _ = c.kill();
                let _ = c.wait();
            }
            true
        }
        VStep::WaitSh(ms) => {
            let done = SH.lock().unwrap().clone();
            match done {
                Some((ok, out)) => {
                    sc.check(ok, &format!("the helper behind {:?} ran: {}", prefix(), out.trim().replace('\n', " | ")));
                    *LAST.lock().unwrap() = out;
                    true
                }
                None if late(ms) => {
                    sc.check(false, "timeout: the helper behind the prefix did not finish");
                    true
                }
                None => false,
            }
        }
        VStep::ExpectSh(needle) => {
            let out = LAST.lock().unwrap().clone();
            sc.check(out.contains(needle), &format!("behind the prefix: {needle:?} in {:?}", out.trim()));
            true
        }
        VStep::WaitEntries(n, ms) => {
            let list = app.via.list();
            let what = format!(
                "{n} saved entries: {:?} (busy {}, error {:?})",
                list.iter().map(|e| format!("{} · {} · {}", e.name, crate::via_ui::runner_label(&e.runner), e.prefix)).collect::<Vec<_>>(),
                app.via.busy,
                app.via.error
            );
            wait(sc, list.len() == n && !app.via.busy, ms, &what)
        }
        VStep::WaitSettingsDetected(ms) => {
            let what = match &app.via.detect {
                Some(Ok(d)) => format!(
                    "settings detection: runtimes {:?}, targets {:?}",
                    d.runtimes.iter().map(|r| format!("{} {}", r.name, r.state)).collect::<Vec<_>>(),
                    d.targets.iter().map(|t| t.via.clone()).collect::<Vec<_>>()
                ),
                other => format!("settings detection: {:?}", other.as_ref().map(|r| r.as_ref().err())),
            };
            wait(sc, matches!(app.via.detect, Some(Ok(_))), ms, &what)
        }
        VStep::OpenDialog => {
            task = app.update(pc, Message::Via(ViaMsg::Enter(sid)));
            true
        }
        VStep::WaitDialogDetected(ms) => {
            let (ok, what) = match &app.modal {
                Some(Modal::ViaEnter(f)) => (
                    matches!(f.detection, Some(Ok(_))),
                    format!(
                        "the dialog's detection answered (runner {:?}): {:?}",
                        f.runner,
                        f.detection.as_ref().map(|r| r.as_ref().map(|d| d.targets.len()))
                    ),
                ),
                _ => (false, "the 들어가기 dialog is open".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        VStep::Fill(words, path) => {
            let p = prefix_with(words);
            task = Task::batch([
                app.update(pc, Message::Via(ViaMsg::Prefix(p))),
                app.update(pc, Message::Via(ViaMsg::Path(path.to_owned()))),
            ]);
            true
        }
        VStep::WaitDialogError(ms) => {
            let (ok, what) = match &app.modal {
                Some(Modal::ViaEnter(f)) => (
                    !f.busy && f.error.is_some(),
                    format!("a folder that is not there is refused in the dialog: {:?}", f.error),
                ),
                _ => (false, "the dialog stays open on an error".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        VStep::WaitRoots(n, last, ms) => {
            let (ok, what) = match app.live(&sid) {
                Some(l) => {
                    let roots = &l.info.via_roots;
                    let shown = app.detail(&sid).map(|d| d.repo.clone()).unwrap_or_default();
                    (
                        roots.len() == n && roots.last().is_some_and(|r| r.key == shown) == last && !matches!(app.modal, Some(Modal::ViaEnter(_))),
                        format!(
                            "{n} entered roots, the last one shown {last}: {:?}, shown {shown}",
                            roots.iter().map(|r| format!("{} {} user {:?}", r.key, crate::via_ui::root_title(r), r.user)).collect::<Vec<_>>()
                        ),
                    )
                }
                None => (false, "a session is selected".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        VStep::TreeEv(ev) => {
            log(&format!("via tree event: {ev:?}"));
            task = app.on_tree_event(pc, &sid, ev);
            true
        }
        VStep::Click(path) => {
            let i = app.detail(&sid).and_then(|d| d.tree.row_of(path));
            sc.check(i.is_some(), &format!("{path} has a row in the tree: {i:?}"));
            if let Some(i) = i {
                task = app.update(pc, Message::Detail(sid, crate::detail::DetailMsg::Tree(meninx_views::TreeMessage::Click(i))));
            }
            true
        }
        VStep::WaitEntry(path, there, ms) => {
            let shows = app.detail(&sid).is_some_and(|d| d.tree.shows(path));
            wait(sc, shows == there, ms, &format!("the tree {} {path}", if there { "shows" } else { "no longer shows" }))
        }
        VStep::WaitOpen(path, needle, ms) => {
            let (ok, what) = match app.detail(&sid) {
                Some(d) => {
                    let key = ItemKey::File(qualify(&d.repo, path));
                    let text = match d.item(&key) {
                        Some(Item::File(f)) => f.view.as_ref().map(|v| v.text()),
                        _ => None,
                    };
                    let badge = app.live(&sid).is_some_and(|l| crate::via_ui::root_of(l, &d.repo).is_some());
                    (
                        text.as_deref().is_some_and(|t| t.contains(needle)) && d.active == key && badge,
                        format!("{path} is open through the prefix with {needle:?}: {text:?}"),
                    )
                }
                None => (false, "a session is selected".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        VStep::WriteFile(path, text) => {
            let q = app.detail(&sid).map(|d| qualify(&d.repo, path)).unwrap_or_default();
            task = app.save_file(&sid, &q, Some(text.to_owned()), false);
            true
        }
        VStep::WaitWritten(path, written, ms) => {
            let (ok, what) = match app.detail(&sid) {
                Some(d) => match d.item(&ItemKey::File(qualify(&d.repo, path))) {
                    Some(Item::File(f)) => {
                        let conflict = matches!(f.bar, Some(FileBar::Conflict));
                        (
                            !f.saving && conflict != written,
                            format!(
                                "{path}: {} (saving {}, conflict bar {conflict}, version {:?})",
                                if written { "saved" } else { "the save was refused as a conflict" },
                                f.saving,
                                f.version
                            ),
                        )
                    }
                    _ => (false, format!("{path} is open")),
                },
                None => (false, "a session is selected".to_owned()),
            };
            wait(sc, ok, ms, &what)
        }
        VStep::WaitTreeError(dir, ms) => {
            let e = app.detail(&sid).and_then(|d| d.tree.error_of(dir).map(str::to_owned));
            let short = meninx_i18n::tr::fs_error_short_denied();
            wait(sc, e.as_deref() == Some(short.as_str()), ms, &format!("{dir} could not be listed, its row says so in a few words: {e:?}"))
        }
        VStep::InjectBlocked(dir) => {
            let repo = app.detail(&sid).map(|d| d.repo.clone()).unwrap_or_default();
            let abs = format!("{DIR}/{dir}");
            let d = ViaDetection {
                runtimes: vec![ViaRuntime {
                    name: "docker".into(),
                    state: "ok".into(),
                    message: String::new(),
                }],
                targets: vec![
                    ViaTarget {
                        runtime: "docker".into(),
                        name: "sw-hermes-gateway".into(),
                        image: "hermes/gateway:1.4".into(),
                        via: prefix_with("-u root"),
                        path: Some(abs.clone()),
                        rw: true,
                        user: "hermes (10000)".into(),
                    },
                    ViaTarget {
                        runtime: "docker".into(),
                        name: "sw-hermes-dashboard".into(),
                        image: "hermes/dashboard:1.4".into(),
                        via: "docker exec -i sw-hermes-dashboard".into(),
                        path: Some("/data".into()),
                        rw: false,
                        user: "10000:10000".into(),
                    },
                    ViaTarget {
                        runtime: "docker".into(),
                        name: "unrelated".into(),
                        image: "nginx:1.27".into(),
                        via: "docker exec -i unrelated".into(),
                        path: None,
                        rw: true,
                        user: String::new(),
                    },
                ],
                path: Some(abs),
                owner: Some("10000:10000".into()),
            };
            task = app.update(pc, Message::Via(ViaMsg::Blocked(sid, repo, dir.to_owned(), Ok(d))));
            true
        }
        VStep::PressBlocked(dir) => {
            let row = app.detail(&sid).is_some_and(|d| d.tree.error_of(dir).is_some());
            sc.check(row, &format!("{dir} has its error row with 자세히"));
            task = app.on_tree_event(pc, &sid, TreeEvent::ErrorDetails(dir.to_owned()));
            true
        }
        VStep::ExpectDetails(n) => {
            match &app.modal {
                Some(Modal::ViaEnter(f)) => {
                    let found = match &f.detection {
                        Some(Ok(d)) => d.matches().count(),
                        _ => usize::MAX,
                    };
                    sc.check(
                        f.stage == crate::via_ui::Stage::Details && f.blocked.as_deref() == Some(&format!("{DIR}/locked")) && found == n,
                        &format!(
                            "자세히 shows {:?} ({:?}), {found} container(s) hold it (want {n}): stage {:?}",
                            f.blocked,
                            f.fs_error.as_ref().map(|e| e.id.as_str()),
                            f.stage
                        ),
                    );
                }
                _ => sc.check(false, "자세히 opens the popup"),
            }
            true
        }
        VStep::ExpectBlockedDialog => {
            match &app.modal {
                Some(Modal::ViaEnter(f)) => {
                    sc.check(
                        f.stage == crate::via_ui::Stage::Pick && f.blocked.as_deref() == Some(&format!("{DIR}/locked")),
                        &format!("the same popup asks where to open the folder: {:?} {:?}", f.stage, f.blocked),
                    );
                    sc.check(
                        f.target == Some(0) && f.prefix == prefix_with("-u root") && f.path == format!("{DIR}/locked"),
                        &format!("the first container holding it is picked, its prefix filled in: {:?} {:?} {:?}", f.target, f.prefix, f.path),
                    );
                }
                _ => sc.check(false, "the popup stays open for the choice"),
            }
            true
        }
        VStep::Clip(paths, cut) => {
            let repo = app.detail(&sid).map(|d| d.repo.clone()).unwrap_or_default();
            let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
            let abs: Vec<String> = paths.iter().filter_map(|p| app.explore_abs(&sid, &repo, p)).collect();
            sc.check(abs.len() == paths.len(), &format!("remembered (cut {cut}) of {repo}: {abs:?}"));
            app.explore_clip = Some(crate::explore_actions::ExploreClip { session: sid.clone(), repo, paths, abs, cut });
            true
        }
        VStep::Paste(dir) => {
            let repo = app.detail(&sid).map(|d| d.repo.clone()).unwrap_or_default();
            log(&format!("via paste into {repo} {dir:?}"));
            task = app.update(pc, Message::Detail(sid, crate::detail::DetailMsg::ExplorePaste(repo, dir.to_owned(), None)));
            true
        }
        VStep::Show(root) => {
            let key = app.live(&sid).and_then(|l| {
                if root {
                    l.info.via_roots.first().map(|r| r.key.clone())
                } else {
                    l.info.repos.first().map(|r| r.repo.clone())
                }
            });
            sc.check(key.is_some(), &format!("a folder to show (entered root: {root}): {key:?}"));
            if let Some(key) = key {
                task = app.update(pc, Message::Detail(sid, crate::detail::DetailMsg::PickRepo(key)));
            }
            true
        }
        VStep::ExpectLocal(rel, there) => {
            let base = app.live(&sid).and_then(|l| {
                l.info
                    .repos
                    .first()
                    .map(|r| std::path::PathBuf::from(&r.path))
            });
            let is = base.as_ref().is_some_and(|b| b.join(rel).exists());
            sc.check(is == there, &format!("the session's folder {} {rel} ({base:?})", if there { "holds" } else { "no longer holds" }));
            true
        }
        VStep::Menu(path, download) => {
            let m = |t| Message::Detail(sid.clone(), crate::detail::DetailMsg::Tree(t));
            use meninx_views::TreeMessage;
            match path {
                None => {
                    task = app.update(pc, m(TreeMessage::Menu(meninx_views::MenuAction::Close)))
                }
                Some(path) => {
                    let row = app.detail(&sid).and_then(|d| d.tree.row_of(path));
                    sc.check(row.is_some(), &format!("a row for the menu on {path}"));
                    if let Some(row) = row {
                        let t1 = app.update(pc, m(TreeMessage::Context(row)));
                        let t2 = app.update(pc, m(TreeMessage::ContextAt(iced::Point::new(120.0, 200.0))));
                        task = Task::batch([t1, t2]);
                        let offers = app.detail(&sid).is_some_and(|d| d.tree.offers_download());
                        sc.check(offers == download, &format!("the menu on {path} offers 다운로드…: {offers} (want {download})"));
                    }
                }
            }
            true
        }
        VStep::Download(paths) => {
            let repo = app.detail(&sid).map(|d| d.repo.clone()).unwrap_or_default();
            let dir = download_dir();
            let _ = std::fs::create_dir_all(&dir);
            let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
            task = app.update(pc, Message::Download(crate::download::DownloadMsg::Start(sid, repo, paths, dir)));
            true
        }
        VStep::NotDownloaded(rel) => {
            let file = download_dir().join(rel);
            sc.check(!file.exists(), &format!("nothing is kept at {}", file.display()));
            true
        }
        VStep::ItemMenu(open, on_pc) => {
            let key = app.detail(&sid).map(|d| d.active.clone());
            let menu = match (open, key) {
                (true, Some(key)) => {
                    let is = match &key {
                        crate::detail::ItemKey::File(q) => {
                            !app.can_download(&sid, crate::detail::split_q(q).0)
                        }
                        _ => true,
                    };
                    sc.check(is == on_pc, &format!("the shown item {key:?} is on this PC's disk: {is} (want {on_pc})"));
                    Some(crate::item_menu::ItemMenu { session: sid.clone(), key, at: iced::Point::new(700.0, 60.0) })
                }
                _ => None,
            };
            task = app.update(pc, Message::ItemMenu(menu));
            true
        }
        VStep::CancelDownloads => {
            let ids = app.downloads.ids();
            sc.check(!ids.is_empty(), &format!("downloads to cancel: {ids:?}"));
            task = Task::batch(ids.into_iter().map(|id| {
                app.update(
                    pc,
                    Message::Download(crate::download::DownloadMsg::Cancel(id)),
                )
            }));
            true
        }
        VStep::Downloaded(rel, want) => {
            let file = download_dir().join(rel);
            let got = std::fs::read(&file).ok();
            let ok = match want {
                Some(w) => got.as_deref() == Some(w),
                None => got.is_some(),
            };
            sc.check(ok, &format!("downloaded {}: {:?} bytes", file.display(), got.map(|g| g.len())));
            true
        }
        VStep::WaitNotice(needle, n, ms) => {
            let got = pc.notices.iter().filter(|x| x.title.get().contains(needle)).count();
            wait(sc, got >= n, ms, &format!("{got} notice(s) say {needle:?} (want {n})"))
        }
        VStep::WaitAttached(name, ms) => {
            let dir = std::env::var("MENINX_DATA_DIR").map(std::path::PathBuf::from).unwrap_or_default();
            let file = dir.join("sessions").join(&sid).join("attachments").join(name);
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            wait(sc, !text.is_empty(), ms, &format!("the attachment {} is there: {text:?}", file.display()))
        }
        VStep::Provider(p) => {
            if let Some(l) = app.live_mut(&sid) {
                l.info.provider = p.to_owned();
            }
            true
        }
        VStep::ExpectAsk(want) => {
            let open = matches!(&app.modal, Some(Modal::ViaEnter(f)) if f.stage != crate::via_ui::Stage::Enter);
            let agent = app.live(&sid).is_some_and(|l| crate::via_ui::has_agent(&l.info.provider));
            sc.check(open && agent == want, &format!("세션에 맡기기 offered: {agent} (want {want}), popup open: {open}"));
            if let Some(Modal::ViaEnter(f)) = &app.modal {
                crate::script::log(&format!("세션에 맡기기 would send: {}", crate::via_ui::ask_prompt(f)));
            }
            true
        }
        VStep::AskApproval => {
            let prefix = "docker exec -i -u 10000:10000 sw-hermes-gateway";
            let args = serde_json::json!({
                "capability": "explorer.via",
                "requester": sid,
                "requester_title": "via",
                "target": format!("mzcadm@192.168.1.248 · {prefix}"),
                "target_title": format!("mzcadm@192.168.1.248 · {prefix} · /opt/data"),
                "detail": format!("Open the folder\n  /opt/data\nin this session's explorer through the command prefix\n  {prefix}\n(on mzcadm@192.168.1.248). Files there can then be read and changed in the explorer with the permissions of the prefix's user."),
            });
            // The answer goes to an unknown request: ignored by the server.
            task = app.on_agent_request(pc, u64::MAX - 77, sid.clone(), meninx_client::APPROVAL_REQUEST.into(), args.to_string());
            true
        }
        VStep::ExpectApproval(want) => {
            let shown = matches!(&app.modal, Some(Modal::Approval(f)) if f.capability == "explorer.via");
            sc.check(shown == want, &format!("the explorer.via question is shown: {shown} (want {want})"));
            true
        }
        VStep::BranchMenu(open) => {
            let shown = app.detail(&sid).is_some_and(|d| d.acts.branch.open);
            if shown != open {
                task = app.update(pc, Message::Detail(sid, crate::detail::DetailMsg::Acts(crate::changes_actions::ActMsg::BranchToggle)));
            }
            true
        }
        VStep::CloseShown => {
            let key = app.detail(&sid).map(|d| d.repo.clone()).unwrap_or_default();
            sc.check(
                app.live(&sid).is_some_and(|l| crate::via_ui::root_of(l, &key).is_some()),
                &format!("an entered root is shown: {key}"),
            );
            task = app.update(pc, Message::Via(ViaMsg::Remove(sid, key)));
            true
        }
        VStep::PickNewEntry(name) => {
            let i = app.via.list().iter().position(|e| e.name == name);
            sc.check(i.is_some(), &format!("the saved entry {name} is there: {i:?}"));
            if let Some(i) = i {
                task = app.update(pc, Message::Via(ViaMsg::NewEntry(i)));
            }
            true
        }
        VStep::ExpectNewVia(via, path) => {
            match &app.modal {
                Some(Modal::NewSession(f)) => {
                    let last = f.pick.picked.ssh.last();
                    let (v, p) = (last.and_then(|s| s.via.as_deref()), last.map_or("", |s| s.path.as_str()));
                    sc.check(v == via && p == path, &format!("새 세션: 들어가기 {v:?}, folder {p:?} (want {via:?}, {path:?})"))
                }
                _ => sc.check(false, "the 새 세션 dialog is open"),
            }
            true
        }
    };
    (next, task)
}
