//! One server's state ([`ServerApp`]: its connection, sessions, pages and dialogs), the
//! messages and their update logic. The app's own state is [`crate::pc::Pc`]; the shell
//! (`shell.rs`) owns one `Pc` and one `ServerApp` per server.
//!
//! The app is a client o `meninx-server`: providers, accounts, configurations, sessions,
//! worktrees and terminals live on the
//! server and are reached through [`meninx_client::Client`] (RPC + notifications + terminal
//! streams). Only UI state (`servers/<id>/ui.json`: this server's selection, folds, browser
//! routes, ...; the app's own is `app.json`, `pc.rs`) and the CEF web views are local.

use crate::notices::{Notice, NoticeKey, TaskState, Text};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iced::widget::{operation, text_editor};
use iced::{Event, Point, Size, Subscription, Task, event, keyboard, mouse, window};
use meninx_client::{
    AccountInfo, AccountState, AgentActivity, BrowseListing, Client, ClientEvent, ClientOptions,
    ConfigurationInfo, DefTarget, FileMatch, LocalChild, McpServerInfo, NewSession, Notify,
    ProtoError, ProviderInfo, RepoFailureInfo, RepoInfo, SessionInfo, SessionKind, SessionState,
    Switchable, Transport, Welcome, WorkMode,
};
use meninx_i18n::LanguagePref;
use meninx_term::{TermConfig, TermModel, ViewEvent};
use meninx_web::{WebView, WebViewEvent};
use tokio::sync::mpsc;

use crate::detail::{Detail, DetailMsg, ItemKey};
use crate::i18n::{self, tr};
use crate::script::Script;
use crate::session_sort::{SortCriterion, SortDir, SortKey};
use crate::ui_state::{CloseAction, DetailUi, FontSlot, Page, SPLIT_RANGE, ServerPref, SettingsTab, ServerUi};
use crate::pc::Pc;

/// Width of the navigation rail in logical pixels, its right border included.
pub const RAIL_W: f32 = 64.0;
/// Default width of the session / profile list column in logical pixels.
pub const SIDEBAR_W: f32 = 264.0;
/// Narrowest and widest session / profile list.
const LIST_MIN: f32 = 200.0;
const LIST_MAX: f32 = 600.0;
/// Width of the draggable divider between centre and detail.
pub const DIVIDER_W: f32 = 5.0;
/// Narrowest side panel (Desk's `MIN_PANEL`), and what it leaves at least to the terminal and
/// the detail pane when widened.
const SIDE_MIN: f32 = 220.0;
const CENTRE_MIN: f32 = 320.0;
const DETAIL_MIN: f32 = 240.0;
/// URL of a browser tab without an address.
pub const DEFAULT_URL: &str = "about:blank";
/// Configuration slug a fresh server has (used before the configuration list arrived).
pub const DEFAULT_CONFIGURATION: &str = "default";
/// Grid of a terminal before its widget was laid out.
const INITIAL_GRID: (u16, u16) = (120, 30);
/// Another client (the host's own Meninx, a second PC) may have resized a terminal since this
/// one did ("the most recent caller wins"): before input, this client's size is sent again once
/// it is older than this, so clicks and the layout match this window's grid.
const SIZE_REASSERT: Duration = Duration::from_secs(1);

pub const TERM_ID: &str = "meninx-term";
pub const NEW_TITLE_ID: &str = "meninx-new-title";
pub const URL_ID: &str = "meninx-url";
pub const CONFIG_NAME_ID: &str = "meninx-config-name";
pub const SSH_HOST_ID: &str = "meninx-ssh-host";
pub const PICK_PATH_ID: &str = "meninx-pick-path";
/// The folder list of the repos page's folder picker.
pub const PICK_LIST_ID: &str = "meninx-pick-list";
/// The profiles page's scrollable (script scrolls).
pub const PROFILE_PAGE_ID: &str = "meninx-profile-page";
/// The scroll of the pages drawn by `page_view` (settings).
pub const PAGE_SCROLL_ID: &str = "meninx-page-scroll";

/// Process state of a session as shown in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// No process (never started since the server started, or stopped).
    Stopped,
    /// A start request is in flight.
    Starting,
    /// Process running (on the server).
    Running,
    /// The process exited by itself.
    Exited(Option<u32>),
    /// Starting failed (see `Live::error`).
    Failed,
}

impl RunState {
    pub fn is_alive(self) -> bool {
        matches!(self, RunState::Starting | RunState::Running)
    }
}

impl From<SessionState> for RunState {
    fn from(s: SessionState) -> Self {
        match s {
            SessionState::Stopped => RunState::Stopped,
            SessionState::Running => RunState::Running,
            SessionState::Exited(c) => RunState::Exited(c),
        }
    }
}

/// Connection to the server as shown by the rail's server indicator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conn {
    /// First connect in progress.
    Connecting,
    /// Connected and handshaken.
    Connected(Box<Welcome>),
    /// The connection dropped; the client reconnects in the background.
    Reconnecting,
    /// Connecting failed (the client keeps retrying while a client exists) or there is no
    /// client (auto-connect off, no server binary). Localized reason.
    Disconnected(String),
    /// The server is known to be off: it was stopped from this app (no client). Nothing
    /// connects to it again (showing it, auto-connect) until the user starts it (`Retry`):
    /// connecting would start a new daemon. A server that went away otherwise is `Reconnecting`
    /// or `Disconnected` and reconnects as before.
    Stopped,
}

impl Conn {
    pub fn is_connected(&self) -> bool {
        matches!(self, Conn::Connected(_))
    }
}

/// One session: the server's view of it plus the local terminal model and browser tabs.
pub struct Live {
    pub info: SessionInfo,
    pub state: RunState,
    /// Terminal state fed by the server's output stream (survives reconnects).
    pub term: TermModel,
    /// `term.attach` was requested on the current client.
    pub attached: bool,
    /// Last grid size reported by the widget.
    pub size: Option<(u16, u16)>,
    pub error: Option<String>,
    /// The session's user terminals (`uterm.rs`).
    pub uterms: Vec<crate::uterm::UTermView>,
    /// Browser tabs (`browser.rs`).
    pub browsers: Vec<crate::browser::Browser>,
    /// The input box under the terminal: draft and sent history (`composer.rs`).
    pub composer: crate::composer::Composer,
    /// Files, diffs, tree, changes and search of the session.
    pub detail: Detail,
}

impl Live {
    fn new(info: SessionInfo, config: &TermConfig, detail: Option<&DetailUi>) -> Self {
        Self {
            detail: Detail::new(detail, info.repos.first().map(|r| r.repo.as_str())),
            state: info.state.into(),
            info,
            term: TermModel::new(INITIAL_GRID.0, INITIAL_GRID.1, config),
            attached: false,
            size: None,
            error: None,
            uterms: Vec::new(),
            browsers: Vec::new(),
            composer: Default::default(),
        }
    }

    pub fn id(&self) -> &str {
        &self.info.id
    }
}

/// The new-session dialog (Hermes Desk's `NewSessionModal`).
pub struct NewForm {
    /// Provider id.
    pub provider: String,
    /// Account slug (`None` = the CLI's default login).
    pub account: Option<String>,
    /// Configuration slug.
    pub configuration: String,
    pub title: String,
    /// 작업 방식 (워크트리 / 원본 레포 / 지정 경로; first the profile's default): one worktree
    /// per checked repo, the checked repos worked on in their own checkouts, or no repo and a
    /// work folder. Each gets a session folder as the agent's cwd.
    pub mode: WorkMode,
    /// 지정 경로's folder (on the server); `None` = this PC (every drive).
    pub work_path: Option<String>,
    /// 원격(SSH)'s host (a `~/.ssh/config` Host or `user@host`) and folder there.
    pub ssh_host: String,
    pub ssh_path: String,
    /// 원격(SSH)'s 들어가기: the command prefix the folder is behind (`None` = SFTP).
    pub ssh_via: Option<String>,
    /// 원격(SSH)'s optional password, given to the server before it connects
    /// (`ssh_secret.set` with 저장, else `ssh_secret.keep`); never logged.
    pub ssh_password: String,
    pub ssh_save_password: bool,
    /// Checked repos (ids; pre-checked: the configuration's default repos).
    pub repos: Vec<String>,
    /// Desk's "기준 브랜치 최신화" (on each time the dialog opens).
    pub refresh_base: bool,
    /// Base branch picked per repo id (origin's branch); missing = the repo's default.
    pub bases: std::collections::BTreeMap<String, String>,
    /// The repo list's search box (shown from `new_session_repos::SEARCH_MIN_REPOS` repos).
    pub repo_filter: String,
    /// Repos listed first, above a divider: the ones checked when the dialog opened, the
    /// profile changed or the search text last changed (`new_session_repos::split_pinned`).
    pub pinned: Vec<String>,
    pub error: Option<String>,
    pub busy: bool,
    /// 부모 세션으로 묶기 (`family_ui.rs`): the dialog makes the new parent of these sessions
    /// (any 작업 방식, as a new session) instead of a plain new session.
    pub group: Option<crate::family_ui::GroupPart>,
}

/// The repos page's folder picker: any folder the server's OS user can read
/// What a folder picked with [`PickRootForm`] is for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PickPurpose {
    /// A repository to register (the repos page).
    #[default]
    Repo,
    /// The start folder of a 공용 terminal.
    Terminal,
    /// A skill folder to copy into profile `.0`.
    Skill(String),
    /// The new-session dialog's 지정 경로 (the dialog waits in [`PickRootForm::back`]).
    NewWorkPath,
    /// The profile page's 기본 작업 경로.
    ProfileWorkPath,
    /// The new-session dialog's 원격(SSH) folder on host `.0` (listed over SFTP by the
    /// server, `remote.browse`).
    NewSshPath(String),
    /// The profile page's 원격(SSH) folder on host `.0`.
    ProfileSshPath(String),
    /// A canvas renderer to install (`renderers_ui.rs`): its folder, or (`true`) its `.zip`.
    Renderer(bool),
    /// A file to copy into the hooks folder of bot profile `.0`.
    HookFile(String),
}

impl PickPurpose {
    /// A whole drive (`C:\`, `/`) may be picked: a work folder, never a repository.
    pub fn takes_roots(&self) -> bool {
        matches!(
            self,
            PickPurpose::NewWorkPath | PickPurpose::ProfileWorkPath | PickPurpose::NewSshPath(_) | PickPurpose::ProfileSshPath(_)
        )
    }

    /// The SSH host whose folders are listed (`remote.browse`), if any.
    pub fn ssh_host(&self) -> Option<&str> {
        match self {
            PickPurpose::NewSshPath(h) | PickPurpose::ProfileSshPath(h) => Some(h),
            _ => None,
        }
    }

    /// Files with these extensions are listed (and only such a file may be picked); `*`:
    /// every file.
    pub fn files(&self) -> Vec<String> {
        match self {
            PickPurpose::Renderer(true) => vec!["zip".into()],
            PickPurpose::HookFile(_) => vec!["*".into()],
            _ => Vec::new(),
        }
    }
}

/// (`browse.pick_list`), to register as a repository. Server-side, so it works over SSH too.
#[derive(Default)]
pub struct PickRootForm {
    pub listing: Option<BrowseListing>,
    pub loading: bool,
    pub error: Option<String>,
    /// Incremented per request; older answers are dropped.
    pub seq: u64,
    /// The folder last asked for (`None` = the start list: drives / `/` and the home dir).
    pub dir: Option<String>,
    /// Highlighted entry of the listing (click, arrow keys).
    pub selected: Option<usize>,
    /// What the picked folder is for.
    pub purpose: PickPurpose,
    /// The path input above the list: the listed folder, or what the user typed / pasted
    /// (Enter opens it).
    pub path: String,
    /// The dialog the picker was opened from, shown again when it closes (the new-session
    /// dialog for [`PickPurpose::NewWorkPath`]).
    pub back: Option<Box<Modal>>,
}

impl PickRootForm {
    /// The folder "Select this folder" registers: the highlighted entry, else the listed
    /// folder. `None` for the start list without a highlight and for filesystem roots (unless
    /// the purpose [`PickPurpose::takes_roots`]).
    pub fn target(&self) -> Option<&str> {
        let roots = self.purpose.takes_roots();
        let l = self.listing.as_ref()?;
        // Picking a file: only a highlighted file.
        if !self.purpose.files().is_empty() {
            return self.selected.and_then(|i| l.entries.get(i)).filter(|e| e.is_file).map(|e| e.path.as_str());
        }
        let p = match self.selected.and_then(|i| l.entries.get(i)) {
            Some(e) => e.path.as_str(),
            None if l.path.is_empty() || (l.parent.is_none() && !roots) => return None,
            None => l.path.as_str(),
        };
        (roots || !is_fs_root(p)).then_some(p)
    }
}

/// `C:\`, `C:`, `/`, `\\server\share` (a whole drive or share; never a repository).
pub fn is_fs_root(p: &str) -> bool {
    let t = p.trim_end_matches(['\\', '/']);
    if t.is_empty() {
        return true;
    }
    let b = t.as_bytes();
    if b.len() == 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return true;
    }
    // `\\server\share`: two parts after the leading separators.
    if let Some(rest) = t.strip_prefix(r"\\").or_else(|| t.strip_prefix("//")) {
        return rest.split(['\\', '/']).filter(|s| !s.is_empty()).count() <= 2;
    }
    false
}

/// Desk's `defaultReposFor`: `saved` ids still in `registered` (registry order), or every
/// registered repo when nothing was saved.
pub fn default_repos_for(saved: Option<&Vec<String>>, registered: &[String]) -> Vec<String> {
    match saved {
        None => registered.to_vec(),
        Some(s) => registered.iter().filter(|r| s.contains(r)).cloned().collect(),
    }
}

/// Scroll the folder picker's list to a relative position (0 = top, 1 = bottom).
fn pick_scroll(y: f32) -> Task<Message> {
    iced::widget::operation::scrollable::snap_to(
        PICK_LIST_ID,
        iced::widget::operation::scrollable::RelativeOffset {
            x: None,
            y: Some(y),
        },
        iced::widget::operation::Animation::Instant,
    )
}

/// Breadcrumb of a server path: `(label, path)` per level, the drive / `/` first.
/// `C:\Users\me` -> `C:`, `Users`, `me`; `/home/me` -> `/`, `home`, `me`.
pub fn crumbs(path: &str) -> Vec<(String, String)> {
    if path.is_empty() {
        return Vec::new();
    }
    // Server OS syntax: Windows paths use `\`, Unix ones start with `/`.
    let unix = path.starts_with('/') && !path.contains('\\');
    let sep = if unix { '/' } else { '\\' };
    let (root, rest): (String, &str) = if unix {
        ("/".into(), &path[1..])
    } else if let Some(r) = path.strip_prefix(r"\\") {
        // UNC: `\\server\share\` is one level.
        let mut it = r.splitn(3, '\\');
        let server = it.next().unwrap_or_default();
        let share = it.next().unwrap_or_default();
        (
            format!(r"\\{server}\{share}\"),
            it.next().unwrap_or_default(),
        )
    } else {
        match path.split_once('\\') {
            Some((d, r)) => (format!("{d}\\"), r),
            None => (format!("{path}\\"), ""),
        }
    };
    let label = if unix {
        "/".to_owned()
    } else {
        root.trim_end_matches('\\').to_owned()
    };
    let mut out = vec![(label, root.clone())];
    let mut acc = root;
    for part in rest.split(sep).filter(|s| !s.is_empty()) {
        if !acc.ends_with(sep) {
            acc.push(sep);
        }
        acc.push_str(part);
        out.push((part.to_owned(), acc.clone()));
    }
    out
}

/// Ctrl+P: files of the session by fuzzy name.
#[derive(Default)]
pub struct QuickForm {
    pub query: String,
    pub results: Vec<FileMatch>,
    pub selected: usize,
    pub seq: u64,
    pub error: Option<String>,
}

/// Several go-to-definition candidates.
pub struct DefPickerForm {
    pub session: String,
    /// Repo the targets' paths are relative to.
    pub repo: String,
    pub name: String,
    pub targets: Vec<DefTarget>,
}

/// Confirm deleting a file / folder from the tree.
pub struct DeleteEntryForm {
    pub session: String,
    pub repo: String,
    pub path: String,
    /// The other selected entries (Explore's multi-selection).
    pub more: Vec<String>,
    pub is_dir: bool,
    pub error: Option<String>,
    pub busy: bool,
}

/// Closing a file with unsaved edits.
/// Desk's "세션 설정" repo part: the session's repos, repos to add (attach on save) and
/// detaching one (Meninx addition; Desk cannot remove a worktree mid-session).
pub struct SessionReposForm {
    pub session: String,
    /// The session name being edited (Desk's 세션 설정 "세션 이름"); renamed on save when changed.
    pub title: String,
    /// Registered repos checked to be attached on save.
    pub add: Vec<String>,
    /// The search box of the repos to add (shown from `new_session_repos::SEARCH_MIN_REPOS`).
    pub filter: String,
    /// Repos to add listed first, above a divider: the ones checked when the search text last
    /// changed (`new_session_repos::split_pinned`).
    pub pinned: Vec<String>,
    /// Base branch chosen per repo id (attached: the session's base, saved with
    /// `session.set_base` when changed; added: the new worktree's base).
    pub bases: std::collections::BTreeMap<String, String>,
    pub error: Option<String>,
    pub busy: bool,
}

/// Closing items of which some are files with unsaved edits.
pub struct CloseDirtyForm {
    pub session: String,
    /// The unsaved files (qualified paths).
    pub dirty: Vec<String>,
    /// Every item to close (the unsaved files included).
    pub keys: Vec<ItemKey>,
}

pub struct DeleteForm {
    pub id: String,
    pub remove_worktree: bool,
    /// Also delete the worktrees' branches (only with `remove_worktree`).
    pub delete_branch: bool,
}

/// A login of an agent: (provider, account slug), slug `None` = the CLI's default login.
pub type LoginKey = (String, Option<String>);

/// State of the agents, configurations, repos and settings pages.
#[derive(Default)]
pub struct SettingsForm {
    /// Agents page: the agent picked in the list beside the rail (`None` = the first); new
    /// accounts are added to it.
    pub agent_sel: Option<String>,
    pub acct_name: String,
    /// Account being renamed: (provider, slug, new name).
    pub acct_renaming: Option<(String, String, String)>,
    /// Last status check per login (`None` while checking).
    pub acct_status: Vec<(LoginKey, Option<AccountState>)>,
    /// Integrations per login (providers that have one), and after an install how to approve
    /// it in the CLI (`None` while checking).
    pub acct_integration: Vec<(LoginKey, Option<meninx_client::IntegrationInfo>)>,
    /// Agents page: the detection is being checked again (`provider.list {refresh}`).
    pub agents_checking: bool,
    pub cfg_name: String,
    /// The add dialog makes a bot profile (`docs/bots.md`).
    pub cfg_bot: bool,
    /// The bot face popup of the profile page (`bot_profile_ui.rs`).
    pub face: crate::bot_profile_ui::FacePicker,
    /// The profile page's hook command is shown as a field to type in (직접 고치기), not only
    /// as the picked file's command.
    pub hook_typing: bool,
    /// Profiles page (Desk's agents page): the profile picked in the list beside the rail
    /// (`None` = the first) and the armed delete of the title row.
    pub profile_sel: Option<String>,
    pub profile_delete_armed: bool,
    /// The shown profile's change history (`profile_history_ui.rs`).
    pub history: crate::profile_history_ui::HistoryState,
    /// The shown profile's secret names and the section's fields (`profile_secrets_ui.rs`).
    pub secrets: crate::profile_secrets_ui::SecretsState,
    /// The shown profile's canvas renderers section (`renderers_ui.rs`).
    pub renderers: crate::renderers_ui::RenderersState,
    /// The shown profile's editor (follows `profile_sel`; `sync_profile_edit`).
    pub cfg_edit: Option<Box<ConfigEdit>>,
    pub error: Option<String>,
    pub busy: bool,
    /// Repos page: path typed to register.
    pub repo_input: String,
    /// Repos page: the repo shown right of the list (Desk's selected repo).
    pub repo_selected: Option<String>,
    /// Repos page: "unregister" was clicked once (Desk's confirm step).
    pub repo_confirm: bool,
    pub repos_error: Option<String>,
    pub repos_busy: bool,
    /// Repos page: the selected repo's base branch editor (Desk `RepoBaseSettings`).
    pub base: Option<BaseEdit>,
}

/// Desk's 레포 page "기준 브랜치" card: a fixed branch (`FixedBaseSettings`) or a rule
/// (`BaseBranchRuleSettings`).
#[derive(Default)]
pub struct BaseEdit {
    pub repo: String,
    /// "규칙으로 자동 선택" shown (else "고정 브랜치").
    pub rule_mode: bool,
    /// Local and remote-tracking refs (`repo.branches`); `None` while loading.
    pub refs: Option<Vec<String>>,
    /// Fixed branch being edited (`None` = automatic).
    pub fixed: Option<String>,
    pub remote: String,
    pub pattern: String,
    pub matches: String,
    pub preview: Option<meninx_client::BaseRulePreview>,
    pub preview_loading: bool,
    pub preview_error: Option<String>,
    pub saved: bool,
    pub busy: bool,
}

impl BaseEdit {
    /// The editor for `r` as saved (Desk's default rule: origin, release/*).
    pub fn new(r: &RepoInfo) -> Self {
        let rule = r.base_rule.clone().unwrap_or_else(|| meninx_client::BaseRuleInfo {
            remote: "origin".into(),
            pattern: "release/*".into(),
            matches: None,
        });
        BaseEdit {
            repo: r.id.clone(),
            rule_mode: r.base_rule.is_some(),
            fixed: r.base_branch.clone(),
            remote: rule.remote,
            pattern: rule.pattern,
            matches: rule.matches.unwrap_or_default(),
            ..Default::default()
        }
    }

    /// The rule as edited.
    pub fn rule(&self) -> meninx_client::BaseRuleInfo {
        meninx_client::BaseRuleInfo {
            remote: self.remote.trim().to_owned(),
            pattern: self.pattern.clone(),
            matches: (!self.matches.is_empty()).then(|| self.matches.clone()),
        }
    }
}

/// Desk's "Git 저장소가 아니에요" question when a plain folder is registered.
pub struct InitRepoForm {
    pub path: String,
    pub error: Option<String>,
    pub busy: bool,
}

/// "Close the window while sessions run" dialog.
#[derive(Default)]
pub struct CloseForm {
    /// "Don't ask again".
    pub remember: bool,
    pub error: Option<String>,
    pub busy: bool,
}

/// How long the stop dialog waits for the server's answer before it offers 강제 종료.
pub const STOP_SLOW_AFTER: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct StopServerForm {
    pub error: Option<String>,
    pub busy: bool,
    /// No answer for [`STOP_SLOW_AFTER`]: the dialog offers 강제 종료.
    pub slow: bool,
    /// The number of this stop attempt (a late "slow" timer of an earlier one is ignored).
    pub attempt: u64,
    /// The server to stop (settings -> servers: any connected one) and its name.
    pub server: String,
    pub name: String,
}

pub enum Modal {
    NewSession(NewForm),
    Delete(DeleteForm),
    /// End an incompatible local server and start this app's (`old_server.rs`).
    RestartOldServer(StopServerForm),
    QuickOpen(QuickForm),
    DefPicker(DefPickerForm),
    DeleteEntry(DeleteEntryForm),
    CloseDirty(CloseDirtyForm),
    /// Repos page: choose a folder on the server to register as a repository.
    PickRoot(PickRootForm),
    /// The session's repos (attach / detach).
    SessionRepos(SessionReposForm),
    /// Register a plain folder: `git init` it first?
    InitRepo(InitRepoForm),
    /// Changes / History action dialogs (discard, stash drop, commit action, branch switch /
    /// create; `changes_actions.rs`).
    Changes(crate::changes_actions::ChangesModal),
    /// Changes / History footer dialogs (PR, merge, close, sync confirm, branch continue;
    /// `footer.rs`).
    Footer(Box<crate::footer::FooterModal>),
    /// A profile skill's `SKILL.md` (`skills_ui.rs`).
    SkillEdit(crate::skills_ui::SkillEditForm),
    /// Profiles page: "프로필 추가" (the name).
    AddProfile,
    /// 하위 세션 만들기 (`family_ui.rs`).
    NewChild(crate::family_ui::ChildForm),
    /// 세션 인수인계 (`handoff_ui.rs`).
    Handoff(crate::handoff_ui::HandoffForm),
    /// The session list's edit mode: delete the checked sessions (`session_edit.rs`).
    BulkDelete(crate::session_edit::BulkDeleteForm),
    /// The profiles / repos / widgets list's edit mode: delete the checked items (`list_edit.rs`).
    ListDelete(crate::list_edit::ListDeleteForm),
    /// An agent asks to register a widget (`widgets_ui.rs`).
    WidgetRegister(crate::widgets_ui::RegisterForm),
    /// The daemon asks the user to approve something (`approvals_ui.rs`).
    Approval(crate::approvals_ui::ApprovalForm),
    /// Profiles page: 렌더러 설치 (`renderers_ui.rs`).
    RendererInstall(Box<crate::renderers_ui::InstallForm>),
    /// Profiles page: what a bot's hook reads and writes (`bot_profile_ui.rs`).
    HookHelp,
    /// 들어가기: enter a folder through a command prefix (`via_ui.rs`).
    ViaEnter(crate::via_ui::ViaEnterForm),
}

/// The configuration editor of the configurations page (plain fields; the user will redesign it).
pub struct ConfigEdit {
    pub base: ConfigurationInfo,
    pub name: String,
    pub instructions: text_editor::Content,
    /// The skills part (its changes apply at once; the list is `base.skills`).
    pub skills: crate::skills_ui::SkillsEdit,
    pub mcp: Vec<McpRow>,
    /// Desk's "기본 레포" (`None` = every registered repo).
    pub default_repos: Option<Vec<String>>,
    /// 기본 작업 방식.
    pub default_mode: WorkMode,
    /// 기본 작업 경로 (`None` = this PC).
    pub default_path: Option<String>,
    /// 원격(SSH)'s default host and folder.
    pub default_ssh_host: String,
    pub default_ssh_path: String,
    /// A bot profile's settings (`docs/bots.md`).
    pub bot: Option<meninx_client::BotInfo>,
    /// The saved profile changed elsewhere (e.g. a session's `meninx_profile_edit`) while this
    /// editor had unsaved edits: saving would overwrite that change.
    pub outdated: bool,
}

impl ConfigEdit {
    fn new(c: &ConfigurationInfo) -> Self {
        ConfigEdit {
            outdated: false,
            base: c.clone(),
            name: c.name.clone(),
            instructions: text_editor::Content::with_text(&c.instructions),
            skills: Default::default(),
            bot: c.bot.clone(),
            default_repos: c.default_repos.clone(),
            default_mode: c.default_mode,
            default_path: c.default_path.clone(),
            default_ssh_host: c.default_ssh_host.clone().unwrap_or_default(),
            default_ssh_path: c.default_ssh_path.clone().unwrap_or_default(),
            mcp: c
                .mcp_servers
                .iter()
                .map(|m| McpRow {
                    name: m.name.clone(),
                    command: m.command.clone(),
                    args: m.args.join(" "),
                    env: m
                        .env
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                })
                .collect(),
        }
    }

    /// The edited configuration (`args` and `env` are split on whitespace; `env` items are
    /// `KEY=VALUE`).
    pub fn to_info(&self) -> ConfigurationInfo {
        let text = self.instructions.text();
        ConfigurationInfo {
            name: self.name.trim().to_owned(),
            instructions: text.trim_end_matches('\n').to_owned(),
            skills: Vec::new(),
            mcp_servers: self
                .mcp
                .iter()
                .filter(|m| !(m.name.trim().is_empty() && m.command.trim().is_empty()))
                .map(|m| McpServerInfo {
                    name: m.name.trim().to_owned(),
                    command: m.command.trim().to_owned(),
                    args: m.args.split_whitespace().map(str::to_owned).collect(),
                    env: m
                        .env
                        .split_whitespace()
                        .map(|kv| match kv.split_once('=') {
                            Some((k, v)) => (k.to_owned(), v.to_owned()),
                            None => (kv.to_owned(), String::new()),
                        })
                        .collect(),
                })
                .collect(),
            bot: self.bot.clone(),
            default_repos: self.default_repos.clone(),
            default_mode: self.default_mode,
            default_path: self
                .default_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned),
            default_ssh_host: Some(self.default_ssh_host.trim().to_owned()).filter(|p| !p.is_empty()),
            default_ssh_path: Some(self.default_ssh_path.trim().to_owned()).filter(|p| !p.is_empty()),
            ..self.base.clone()
        }
    }

    /// Edits not saved yet (name, instructions, MCP servers, default work mode and repos).
    pub fn dirty(&self) -> bool {
        let i = self.to_info();
        let b = &self.base;
        i.name != b.name
            || i.instructions != b.instructions
            || i.mcp_servers != b.mcp_servers
            || i.default_repos != b.default_repos
            || i.default_mode != b.default_mode
            || i.default_path != b.default_path
            || i.default_ssh_host != b.default_ssh_host
            || i.default_ssh_path != b.default_ssh_path
            || !crate::bot_profile_ui::same_bot(i.bot.as_ref(), b.bot.as_ref())
    }
}

/// One MCP server row of the configuration editor.
#[derive(Debug, Clone, Default)]
pub struct McpRow {
    pub name: String,
    pub command: String,
    pub args: String,
    pub env: String,
}

/// Which field of an MCP row changed.
#[derive(Debug, Clone, Copy)]
pub enum McpField {
    Name,
    Command,
    Args,
    Env,
}

/// An entry of a pick list: a key (slug / id) and its label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub key: String,
    pub label: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// Key of the session list picker's "every configuration" entry (not a valid slug).
pub const ALL_CONFIGURATIONS: &str = ":all";

/// A change made in the session list's sort menu.
#[derive(Debug, Clone, Copy)]
pub enum SortChange {
    Add(SortKey),
    Remove(SortKey),
    /// Ascending <-> descending.
    Flip(SortKey),
    /// One place up (-1) or down (+1).
    Move(SortKey, i32),
    /// Back to the server order.
    Reset,
}

/// An account / configuration change requested from the accounts / configurations page.
#[derive(Debug, Clone)]
pub enum SettingsOp {
    AccountRenamed,
    AccountDeleted,
    ConfigSaved,
    ConfigDeleted(String),
}

/// The lists of [`ServerApp::refresh`]: the session list, and the others as they came (a
/// failed one keeps what the app had, so it never holds the session list back).
type Lists = (
    Result<Vec<ProviderInfo>, ProtoError>,
    Result<Vec<AccountInfo>, ProtoError>,
    Result<Vec<ConfigurationInfo>, ProtoError>,
    Vec<SessionInfo>,
);

#[derive(Debug, Clone)]
pub enum Message {
    /// Client event of link generation `.0`.
    Client(u64, ClientEvent),
    /// Lists of link generation `.0`, request `.1` of [`ServerApp::refresh`].
    Lists(u64, u64, Result<Lists, ProtoError>),
    Attached(u64, String, Result<(), ProtoError>),
    TermInput(String, Vec<u8>),
    TermResize(String, u16, u16),
    TermView(ViewEvent),
    Web(WebViewEvent),

    Select(String),
    Start(String),
    Stop(String),
    /// Stop and start the session's process again (session list menu); an agent resumes its
    /// conversation.
    Restart(String),
    SessionOp(String, Result<SessionInfo, ProtoError>),
    /// Pin / unpin (`.1`) and archive / unarchive (`.2`) a session (`None` = unchanged).
    SetSessionFlags(String, Option<bool>, Option<bool>),
    SessionFlagsSet(Result<SessionInfo, ProtoError>),

    AskDelete(String),
    DeleteWorktree(bool),
    DeleteBranch(bool),
    DeleteConfirm,
    /// Background deletion over (`ServerApp::start_delete`): its notice key and per session
    /// (id, name, result).
    DeleteDone(String, Vec<(String, String, Result<(), ProtoError>)>),

    OpenNew,
    /// The session kind: 워크트리 (true) / 원본 레포 (false).
    /// 작업 방식 and 지정 경로 of the new-session dialog and the profile page
    /// (`work_path_ui.rs`).
    WorkPath(crate::work_path_ui::WpMsg),
    /// Check / uncheck a repo for the session folder.
    NewRepoChecked(String, bool),
    /// The repo list's search box.
    NewRepoFilter(String),
    NewProvider(String),
    /// Account slug; `""` = the CLI's default login.
    NewAccount(String),
    NewConfiguration(String),
    NewTitle(String),
    NewSubmit,
    NewCreated(Result<(SessionInfo, Vec<RepoFailureInfo>, Vec<String>), ProtoError>),
    CloseModal,

    /// Sidebar: show the sessions of this configuration.
    ConfigurationPicked(String),
    /// Navigation rail click: show the page (clicking the active work page toggles the
    /// session list).
    Page(Page),
    /// Show a tab of the settings page (opening the page).
    SettingsTab(SettingsTab),
    /// The pointer entered (`true`) or left (`false`) a rail page button.
    RailHover(Page, bool),
    /// The pointer entered (`true`) or left (`false`) a session row.
    SessionHover(String, bool),
    /// Agents page: pick an agent in the list.
    AgentSelect(String),
    /// Agents page: detect the agent CLIs again (installed since, updated).
    AgentsRecheck,
    AgentsDetected(Result<Vec<ProviderInfo>, ProtoError>),
    AcctName(String),
    /// Create an account of the picked agent and open its login command in a terminal.
    AcctAdd,
    AcctCreated(Result<AccountInfo, ProtoError>),
    /// Open the login command of a login (slug `None`: the CLI's default login).
    AcctLogin(String, Option<String>),
    LoginOpened(Result<SessionInfo, ProtoError>),
    AcctStatus(String, Option<String>),
    /// A login's integration: check, install or uninstall.
    AcctIntegration(String, Option<String>, meninx_client::IntegrationAction),
    AcctIntegrationDone(LoginKey, Result<meninx_client::IntegrationInfo, ProtoError>),
    AcctStatusDone(LoginKey, Result<AccountState, ProtoError>),
    AcctStartRename(String, String),
    AcctRenameInput(String),
    AcctRenameCommit,
    AcctDelete(String, String),
    CfgName(String),
    CfgAdd,
    CfgEdit(String),
    CfgEditName(String),
    CfgInstructions(text_editor::Action),
    /// The profile's own skills (`skills_ui.rs`).
    Skill(crate::skills_ui::SkillMsg),
    /// Canvas renderers: install, turn on per profile, update, remove (`renderers_ui.rs`).
    Renderer(crate::renderers_ui::RendererMsg),
    /// Bot profiles (`bot_profile_ui.rs`).
    Bot(crate::bot_profile_ui::BotMsg),
    ProfileHistory(crate::profile_history_ui::HistoryMsg),
    ProfileSecrets(crate::profile_secrets_ui::SecretsMsg),
    /// 들어가기 (`via_ui.rs`).
    Via(crate::via_ui::ViaMsg),
    /// Explore's 다운로드… (`download.rs`).
    Download(crate::download::DownloadMsg),
    CfgMcp(usize, McpField, String),
    CfgMcpAdd,
    CfgMcpRemove(usize),
    /// Check / uncheck a default repo of the edited configuration.
    CfgDefaultRepo(String, bool),
    CfgSave,
    CfgCancel,
    CfgDelete(String),
    /// Profiles page: the "프로필 추가" dialog, a created profile, the delete confirm.
    ProfileAdding(bool),
    ProfileCreated(Result<ConfigurationInfo, ProtoError>),
    ProfileDeleteArm(bool),
    /// Profiles page, 캔버스 렌더러: block / allow a tool for a renderer (profile, renderer,
    /// tool, blocked), and its answer (`docs/canvas.md` "Renderer tools").
    RendererBlock(String, String, String, bool),
    RendererBlocked(Result<(), ProtoError>),
    SettingsDone(SettingsOp, Result<(), ProtoError>),
    SetLanguage(LanguagePref),

    /// Settings -> servers: the stop dialog for this server id (the shown server's or another's).
    AskStopServer(String),
    StopServerConfirm,
    /// Stop this server: the shell hands it to that server's `ServerApp`, which asks its daemon.
    ShutdownServer(String),
    /// The stop dialog's attempt `.1` for server `.0` still has no answer ([`STOP_SLOW_AFTER`]).
    StopServerSlow(String, u64),
    /// 강제 종료: end server `.0`'s daemon by its pid (its `ServerApp`); the reply is
    /// `ServerStopped`.
    ForceStopServer(String),
    /// The stop dialog's 강제 종료 button.
    StopServerForce,
    /// Server `id` was stopped (or not): its `ServerApp` disconnects; the shell also tells the shown
    /// `ServerApp`, whose dialog waits for it.
    ServerStopped(String, Result<(), ProtoError>),
    /// Reconnect now (or start a new client after the server was stopped).
    Retry,
    /// The title bar's server menu opened / closed.
    ServerMenu(bool),
    /// Show server `id` (the shell switches; `shell.rs`).
    PickServer(String),
    /// Show server `id` from inside the `ServerApp` (a notice's button, which `update` runs in place):
    /// sent on as a `PickServer` task so the shell sees it.
    GoServer(String),
    /// A blink step of the other servers' question badge (only while one asks and this
    /// server is shown).
    Blink,
    /// Reconnect server `id` from the server menu (the shell routes it to that server).
    ServerRetry(String),
    /// The server menu's 서버 관리: the settings page.
    ServerManage,
    /// Settings -> servers: the server dialog for a new server (`Some("")`) or entry `id`;
    /// `None` closes it.
    ServerEdit(Option<String>),
    /// The server dialog's 연결 방식 (a `connections.rs` id).
    ServerFormVia(String),
    /// The server dialog's 고급 (server command) unfolded / folded.
    ServerFormAdvanced,
    ServerFormAuto(bool),
    /// The server dialog's SSH password (optional; used for this connection's password
    /// questions) and whether to save it on this PC (`docs/profile-editing.md` "SSH passwords").
    ServerFormPassword(String),
    ServerFormSavePassword(bool),
    /// The server dialog's 브라우저 경로 section (`docs/remote-browser.md` D): unfolded /
    /// folded, the add field, add, remove one, 모든 주소를 서버로.
    ServerFormBrowser,
    ServerFormRouteInput(String),
    ServerFormRouteAdd,
    ServerFormRouteRemove(usize),
    ServerFormRouteAll(bool),
    /// Apply browser routes to server `id`'s `ServerApp` (the shell hands it to that `ServerApp`).
    SetBrowserRoutes(String, crate::ui_state::BrowserRoutes),
    /// The server dialog's 연결 테스트, 설치 / 업데이트, and the result of check `n`.
    ServerTest,
    /// ssh's question dialog (`askpass_ui.rs`): handled by the shell, which owns it.
    Askpass(crate::askpass_ui::AskMsg),
    ServerInstall,
    ServerTested(u64, crate::server_menu::ServerTest, Option<bool>),
    SettingsSshName(String),
    SettingsSshHost(String),
    SettingsSshCommand(String),
    SettingsApplyServer,
    ServerRemove(String),
    ServerAutoConnect(String, bool),
    SetOnClose(CloseAction),
    /// Settings page: 새 탭 위치 changed (`tab_place.rs`).
    SetTabPlace(crate::ui_state::TabPlaceSet),
    /// Settings page: a font picked (blank = the default).
    SetFont(FontSlot, String),
    /// Settings page: 브라우저 방식 picked (applies after a restart).
    SetBrowserMode(crate::ui_state::BrowserMode),
    CloseRemember(bool),
    /// Close dialog: exit, sessions keep running in the daemon.
    CloseKeep,
    /// Close dialog: stop every session and the daemon, then exit.
    CloseStop,

    UrlInput(String),
    UrlSubmit,
    WebBack,
    WebForward,
    WebReload,
    /// A remote server's browser proxy started (`remote_browser.rs`).
    RemoteNet(Result<std::sync::Arc<meninx_client::browser_proxy::BrowserProxy>, String>),

    ToggleDetail,
    /// The 상세 영역 toggle's menu opens / closes.
    DetailMenu(bool),
    /// Show / hide the app window's detail pane (the 상세 영역 menu).
    SetMainDetail(bool),
    /// Show / hide the side panel (Changes / History / Explore).
    SetSide(bool),
    /// 탭 모두 닫기 (`false`) / 작업 중 아닌 항목 닫기 (`true`) of detached window `n`.
    CloseWindowItems(crate::detail_hosts::WinNo, bool),
    DividerPressed,
    /// The side panel's left edge is pressed (width drag).
    SideResizePressed,
    /// The session / profile list's right edge is pressed (width drag).
    ListResizePressed,
    DragMoved(Point),
    /// The pointer moved in a window while the divider is dragged.
    WindowDrag(window::Id, Point),
    DragEnd,

    /// Detail area of a session.
    Detail(String, DetailMsg),
    /// Changes / History footer of a session (`footer.rs`; `""` = its timer).
    Footer(String, crate::footer::FooterMsg),
    ToggleOpenItems,
    CloseOpenItems,
    /// The session list's refresh: the server checks every branch badge now.
    BranchRefresh,
    /// The answer of `branch.refresh` / `branch.focus` (the badges follow as notices).
    BranchAsked(Result<(), ProtoError>),
    /// Session list sort menu (header button).
    ToggleSortMenu,
    CloseSortMenu,
    Sort(SortChange),
    /// Fold / unfold a session list group (configuration slug or `LOGIN_GROUP`).
    ToggleGroupFold(String),
    /// Fold / unfold a session list group's 보관함.
    ToggleArchiveOpen(String),
    QuickOpen,
    QuickInput(String),
    QuickResults(u64, Result<Vec<FileMatch>, ProtoError>),
    QuickMove(i32),
    QuickSubmit,
    QuickPick(String),
    FindInFiles,
    DefPick(usize),
    DeleteEntryConfirm,
    CloseDirtySave,
    CloseDirtyDiscard,
    /// The notification centre (`notice_view.rs`): the shell handles it (the centre is the app's).
    Notice(crate::notice_view::NoticeMsg),
    /// Show the work page with this session selected (a notice was opened).
    GoSession(String),
    ReposLoaded(Result<Vec<RepoInfo>, ProtoError>),
    RepoInput(String),
    /// Register the typed path.
    RepoAdd,
    RepoRegistered(Result<RepoInfo, ProtoError>),
    /// Repos page: show a repo.
    RepoSelect(String),
    /// Repos page: the first / cancelled click of "unregister".
    RepoConfirm(bool),
    RepoUnregister(String),
    RepoUnregistered(String, Result<(), ProtoError>),
    /// "초기화하고 추가": register the plain folder with `git init`.
    RepoInitConfirm,
    /// origin's branches of a repo (base pickers).
    OriginBranches(String, Result<Vec<String>, ProtoError>),
    /// New-session dialog: 기준 브랜치 최신화.
    NewRefreshBase(bool),
    /// New-session dialog: base branch of a repo.
    NewBase(String, String),
    /// Session repos dialog: base branch of a repo.
    SessionRepoBase(String, String),
    /// Repos page base editor.
    BaseRefs(String, Result<(Option<String>, Vec<String>), ProtoError>),
    BaseMode(bool),
    /// Fixed base picked (`None` = automatic).
    BaseFixed(Option<String>),
    BaseCancel,
    BaseFixedSave,
    BaseRuleRemote(String),
    BaseRulePattern(String),
    BaseRuleMatch(String),
    BaseRuleCheck,
    BaseRulePreviewed(String, Result<meninx_client::BaseRulePreview, ProtoError>),
    BaseRuleSave,
    BaseRuleClear,
    BaseSaved(Result<RepoInfo, ProtoError>),
    /// Open the session's repos dialog.
    SessionRepos(String),
    SessionReposTitle(String),
    /// The search box of the 세션 설정 dialog's repos to add.
    SessionRepoFilter(String),
    SessionRepoAdd(String, bool),
    SessionReposSave,
    SessionRepoDetach(String),
    /// Attach (`true`: closes the dialog) / detach finished.
    SessionReposDone(bool, Result<SessionInfo, ProtoError>),
    /// Open the repos page's folder picker.
    PickOpen,
    /// List a folder in the picker (`None` = the start list).
    PickGo(Option<String>),
    /// The picker's path input changed.
    PickPath(String),
    /// Enter in the picker's path input: open the typed folder.
    PickPathGo,
    PickListed(u64, Result<BrowseListing, ProtoError>),
    /// Highlight an entry of the picker.
    PickHighlight(usize),
    /// Arrow keys in the picker.
    PickMove(i32),
    /// Enter in the picker: open the highlighted folder.
    PickEnter,
    /// "Select this folder": register it.
    PickConfirm,

    WindowOpened(Option<window::Id>),
    /// A window (the app window or the detail window) changed size.
    WindowResized(window::Id, Size),
    WindowMoved(window::Id, Point),
    /// A window got (`true`) or lost the keyboard focus.
    WindowFocus(window::Id, bool),
    /// The OS changed the activation of a watched window (its HWND, `meninx_web::watch_activation`).
    WindowActivation(isize),
    /// A window's close button (routed: the app window asks / exits, the detail window hides).
    WindowCloseRequest(window::Id),
    WindowClosed(window::Id),
    /// The app window's close button (the shell asks about Local's sessions: `pc_dialogs.rs`).
    CloseRequested,
    /// Quit: save and close the windows (the shell decided, `pc_dialogs.rs`).
    ExitApp,
    /// The detached detail windows (`detail_window.rs`).
    DetailWindow(crate::detail_window::WinMsg),
    /// Dragging items or a window between windows (`detail_drag.rs`).
    XDrag(crate::detail_drag::XMsg),
    /// A message from the view of a host's window (`chrome.rs`): that detail area is the one
    /// used last.
    In(crate::detail_hosts::Host, Box<Message>),
    /// A title bar or resize grip action on a window (`frame.rs`).
    Frame(window::Id, crate::frame::FrameMsg),
    /// The detail window's 열린 항목 tab list (`detail_rail.rs`).
    Rail(crate::detail_rail::RailMsg),
    /// An open item's right-click menu opened (at the pointer) or closed (`item_menu.rs`).
    ItemMenu(Option<crate::item_menu::ItemMenu>),
    ItemAct(crate::item_menu::ItemAct),
    /// Open (`Some`) or close a session row's right-click menu.
    SessionMenu(Option<crate::session_menu::SessionMenu>),
    SessionAct(crate::session_menu::SessionAct),
    /// Session families (`family_ui.rs`).
    Family(crate::family_ui::FamilyMsg),
    /// Session handoff (`handoff_ui.rs`).
    Handoff(crate::handoff_ui::HandoffMsg),
    /// The session list's edit mode (`session_edit.rs`).
    SessionEdit(crate::session_edit::EditMsg),
    /// The profiles / repos / widgets list's edit mode (`list_edit.rs`).
    ListEdit(crate::list_edit::ListEditMsg),
    /// An incompatible local server (`old_server.rs`).
    OldServer(crate::old_server::OldServerMsg),
    /// Self-update from the footer (`self_update.rs`).
    Update(crate::self_update::UpdateMsg),
    /// Account usage in the status bar (`usage_ui.rs`).
    Usage(crate::usage_ui::UsageMsg),
    /// Close the session menu, then handle the message (세션 설정, 삭제).
    SessionMenuThen(Box<Message>),
    ItemDrag(crate::item_menu::DragMsg),
    /// User terminals of the detail area (`uterm.rs`).
    UTerm(crate::uterm::UTermMsg),
    /// Browser tabs and 즐겨찾기 (`browser.rs`).
    Browser(crate::browser::BrowserMsg),
    Widget(crate::widgets_ui::WidgetMsg),
    Canvas(crate::canvas_ui::CanvasMsg),
    /// The explorer following the tab in use, and the report of what is shown (`follow.rs`).
    Follow(crate::follow::FollowMsg),
    /// 개발자 도구 of browser tabs (`devtools_ui.rs`).
    DevTools(crate::devtools_ui::DevToolsMsg),
    Approval(crate::approvals_ui::ApprovalMsg),
    AutoAnswer(crate::auto_answers_ui::AutoAnswerMsg),
    /// The input box under an agent terminal.
    Composer(crate::composer::ComposerMsg),
    /// An in-app file drag: the pointer entered (`Some`) or left a drop target, and moved.
    DropHover(crate::composer::Dest, bool),
    DragPointer(iced::Point),
    /// A file dropped on a window (`composer.rs`); in-app scripts send it directly.
    FileDropped(std::path::PathBuf),
    /// A file dropped on a window by the OS: `FileDropped` and the main window brought to the
    /// front (`composer.rs`).
    OsFileDropped(std::path::PathBuf),
    /// The keyboard's modifiers changed.
    Modifiers(keyboard::Modifiers),
    /// "+ 새로 열기" → 폴더 선택… (the server folder picker, for a 공용 terminal).
    PickTermFolder,
    /// Where a Changes row or commit was right-clicked (window coordinates).
    SideMenuAt(Point),
    /// Explore's 파일 찾기 설정 popover, and its gitignore setting.
    ExploreSettings(bool),
    ExploreHideIgnored(bool),

    Tick,
    Shot(String, window::Screenshot),
}

/// Terminal input for the server, sent in order by one task per client.
enum Input {
    Write(String, Vec<u8>),
    Resize(String, u16, u16),
}

/// One client plus its ordered input pump. Dropping it disconnects (sessions keep running).
pub struct Link {
    pub client: Client,
    /// The transport's on/off switch (tests simulate an outage with it).
    pub switch: Switchable<Arc<dyn Transport>>,
    input: mpsc::UnboundedSender<Input>,
}

/// Writes keys/resizes in order and coalesces queued writes of one session into one request.
fn spawn_input_pump(client: Client) -> mpsc::UnboundedSender<Input> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Input>();
    tokio::spawn(async move {
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            while let Ok(more) = rx.try_recv() {
                batch.push(more);
            }
            let mut merged: Vec<Input> = Vec::with_capacity(batch.len());
            for i in batch {
                match (merged.last_mut(), i) {
                    (Some(Input::Write(s, b)), Input::Write(s2, b2)) if *s == s2 => b.extend(b2),
                    (_, i) => merged.push(i),
                }
            }
            for i in merged {
                let r = match i {
                    Input::Write(s, b) => client.write(&s, b).await,
                    Input::Resize(s, c, r) => client.resize(&s, c, r).await,
                };
                if let Err(e) = r {
                    tracing::debug!("terminal input: {e}");
                }
            }
        }
    });
    tx
}

/// How to reach the server.
#[derive(Clone)]
pub struct Target {
    /// The transport, or why there is none (untranslated detail).
    pub transport: Result<Arc<dyn Transport>, String>,
    /// A local server (closing the window may stop it).
    pub local: bool,
    /// `ssh <host>` for remote servers (empty for local).
    pub remote: String,
    /// How 강제 종료 of the stop dialog ends this server's daemon without asking it.
    pub force: ForceStop,
}

/// Ending a daemon that does not answer `server.shutdown` (the stop dialog's 강제 종료).
#[derive(Clone, Default)]
pub enum ForceStop {
    /// Unknown connection: nothing to do.
    #[default]
    None,
    /// Local: the daemon named in the data dir's pid file, with its process tree.
    Local,
    /// A remote host: the daemon named in its pid file (`remote_install::restart`).
    Remote { remote: meninx_client::Remote, windows: bool },
}

/// `MENINX_REMOTE=ssh:<host>` (tests, scripts) overrides the server setting.
pub fn build_target(pref: &ServerPref, remote_override: Option<&str>) -> Target {
    let reach = |pref: &ServerPref| match crate::connections::remote_for(pref) {
        Ok(r) => Target {
            remote: r.describe(),
            force: ForceStop::Remote {
                remote: r.clone(),
                windows: matches!(
                    pref,
                    ServerPref::Ssh { windows: true, .. } | ServerPref::Exec { windows: true, .. }
                ),
            },
            transport: Ok(Arc::new(r) as Arc<dyn Transport>),
            local: false,
        },
        Err(e) => Target {
            remote: crate::connections::describe(pref),
            transport: Err(e),
            local: false,
            force: ForceStop::None,
        },
    };
    if let Some(remote) = remote_override {
        // `MENINX_REMOTE_COMMAND`: the server command there (tests: a daemon with its own
        // data dir, beside the host's normal one).
        let command = std::env::var("MENINX_REMOTE_COMMAND").unwrap_or_default();
        return match remote.split_once(':') {
            Some(("ssh", host)) if !host.is_empty() => reach(&ServerPref::Ssh {
                host: host.to_owned(),
                command,
                windows: false,
            }),
            // Another connection (`wsl:Ubuntu`, `docker:<container>`; `connections.rs`).
            Some((via, host)) if !via.is_empty() && !host.is_empty() => reach(&ServerPref::Exec {
                via: via.to_owned(),
                host: host.to_owned(),
                command,
                windows: false,
            }),
            _ => Target {
                transport: Err(format!("MENINX_REMOTE={remote:?} (expected ssh:<host> or <connection>:<target>)")),
                local: false,
                remote: remote.to_owned(),
                force: ForceStop::None,
            },
        };
    }
    match pref {
        ServerPref::Ssh { .. } | ServerPref::Exec { .. } => reach(pref),
        ServerPref::Local => {
            let transport = LocalChild::find()
                .map(|mut l| {
                    // The server uses the same data dir (and so the same daemon).
                    if let Some(dir) = std::env::var("MENINX_DATA_DIR").ok().filter(|v| !v.is_empty())
                    {
                        l = l.env("MENINX_DATA_DIR", dir);
                    }
                    tracing::info!(server = %l.program.display(), "local server");
                    Arc::new(l) as Arc<dyn Transport>
                })
                .map_err(|e| e.to_string());
            Target {
                transport,
                local: true,
                remote: String::new(),
                force: ForceStop::Local,
            }
        }
    }
}

/// One server as the app shows it: its connection, sessions, pages, menus and dialogs, and its UI
/// state (`ServerUi`). Everything it shows or does gets the app's state ([`Pc`]) as a parameter.
pub struct ServerApp {
    /// This server's id in the list (`ui_state::LOCAL_SERVER` for Local) and its name.
    pub server_id: String,
    pub server_name: String,
    /// This server's UI state file (`ServerUi::file`).
    pub ui_file: PathBuf,
    /// The browser network of a remote server (`remote_browser.rs`).
    pub(crate) remote_net: crate::remote_browser::RemoteNet,
    /// The route badge's popover is open for this browser tab.
    pub(crate) route_menu: Option<u32>,
    /// This server is the shown one (another server's `ServerApp` keeps no detail window).
    pub shown: bool,
    pub target: Target,
    pub link: Option<Link>,
    /// Incremented per new [`Link`]; results of older links are ignored.
    pub link_gen: u64,
    /// The last list request sent ([`ServerApp::refresh`]) and the newest one applied: refreshes
    /// overlap (each `SessionsChanged` starts one) and their answers may arrive out of order,
    /// so an older answer must not replace a newer list (a just-created session would vanish
    /// from the list until the next change).
    pub lists_asked: std::cell::Cell<u64>,
    pub lists_applied: u64,
    pub conn: Conn,
    /// Provider, account, configuration and session lists arrived at least once.
    pub loaded: bool,
    pub providers: Vec<ProviderInfo>,
    pub accounts: Vec<AccountInfo>,
    pub configs: Vec<ConfigurationInfo>,
    /// The common profile (공용, `docs/profile-editing.md` "Common profile"); `None` from a
    /// server without one (protocol before 37).
    pub common_config: Option<ConfigurationInfo>,
    /// Registered repositories (Hermes Desk's `ws.repos`).
    pub repos: Vec<RepoInfo>,
    /// origin's branches per repo id, as of the last fetch (base pickers).
    pub origin_branches: std::collections::HashMap<String, Vec<String>>,
    /// The server's home folder and drives (`browse.pick_list` start list): the 지정 경로
    /// chips (`work_path_ui.rs`).
    pub pc_starts: Option<Vec<meninx_client::BrowseEntry>>,
    /// The `Host` names of the server's `~/.ssh/config` (원격(SSH) host suggestions).
    pub ssh_hosts: Option<Vec<meninx_proto::rpc::SshHost>>,
    /// The server's saved 들어가기 entries and 설정 → 서버's section (`via_ui.rs`).
    pub via: crate::via_ui::ViaState,
    pub sessions: Vec<Live>,
    pub selected: Option<String>,
    pub ui: ServerUi,
    /// The split between this browser tab's page and its docked DevTools is dragged.
    pub devtools_drag: Option<u32>,
    /// The browser tab whose DevTools place menu (`▾`) is open.
    pub devtools_menu: Option<u32>,
    /// Windows of browser tabs' DevTools: window and tab (`devtools_ui.rs`).
    pub devtools_windows: Vec<(window::Id, u32)>,
    /// Their HWNDs (Windows), once known: the parent of windowed DevTools drawn in them.
    pub devtools_hwnds: Vec<(window::Id, isize)>,
    /// DevTools windows closing (their windowed DevTools moving out first): they draw nothing.
    pub devtools_closing: Vec<window::Id>,
    pub modal: Option<Modal>,
    /// Accounts, configurations, repos and settings pages.
    pub settings: SettingsForm,
    /// The session row under the pointer (shows its pin / delete buttons).
    pub session_hover: Option<String>,
    /// The local server speaks another protocol (`old_server.rs`).
    pub server_outdated: bool,
    /// Account usage shown in the status bar (`usage_ui.rs`).
    pub usage: crate::usage_ui::UsageState,
    /// Sessions whose agent finished a turn while another session was shown (Desk's 새 답변);
    /// cleared when the session is selected.
    pub new_answers: std::collections::HashSet<String>,
    /// Sessions this app asked the server to resume on open (`SessionInfo::resume_on_open`)
    /// and that have not run since: asked once, so a failing start is not repeated.
    pub resumed: std::collections::HashSet<String>,
    /// What notices that mirror other state (PR jobs, self-update) last showed, by key: they
    /// change only when this does (`notice_view.rs` `sync_state_notices`).
    pub notice_sigs: std::collections::HashMap<NoticeKey, String>,
    /// Sessions being deleted in the background: hidden from the list until the server is
    /// done (they come back when it fails).
    pub deleting: std::collections::HashSet<String>,
    /// Numbers the deletion notices.
    pub delete_seq: u64,
    pub script: Option<Script>,
    /// Texts terminals put on the clipboard with OSC 52 (script mode records them instead of
    /// writing the OS clipboard, which is the user's).
    pub osc52_copies: Vec<String>,
    /// The size this client last gave each terminal (sessions and user terminals) and when it
    /// last told the server: re-sent before input after `SIZE_REASSERT` (`reassert_size`).
    pub term_sizes: std::collections::HashMap<String, ((u16, u16), std::time::Instant)>,
    /// Test hook: keep drawing the web view under modals (reproduces the z-order bug).
    pub modal_web_unsafe: bool,
    /// `Welcome::server_instance` of the last connection: terminal offsets are only valid
    /// within one server process.
    pub server_instance: Option<String>,
    /// The "open items" list of the detail header is open.
    pub open_items: bool,
    /// The detail window's icon rail is widened (hovered; `detail_rail.rs`).
    pub rail_open: bool,
    /// The tab list's settings menu is open.
    pub rail_menu: bool,
    /// Count of hovers of the icon rail: a pending open only applies to the latest.
    pub rail_arm: u64,
    /// The open item menu (right-click on an item of the tab list or the popover).
    pub item_menu: Option<crate::item_menu::ItemMenu>,
    /// The window the item menu was opened in: it stays there while the pointer goes to
    /// another window (which may become the window used last, `ui_host`).
    pub item_menu_host: crate::detail_hosts::Host,
    pub session_menu: Option<crate::session_menu::SessionMenu>,
    /// An open item dragged within its group.
    pub item_drag: Option<crate::item_menu::ItemDrag>,
    /// This server's tabs in the PC's detached windows (`detail_hosts.rs`).
    pub dwins: std::collections::BTreeMap<crate::detail_hosts::WinNo, crate::detail_hosts::DetachedWin>,
    /// Every area's tab list and shown tab after the last update, with the session shown then
    /// (`detail_hosts.rs` `follow_removed_active`).
    pub area_seen: Option<(String, Vec<(crate::detail_hosts::Host, Vec<crate::detail_hosts::Entry>, Option<crate::detail_hosts::Entry>)>)>,
    /// The PC's detached windows (`PcPrefs::frames`) as last seen: followed at every update
    /// and changed through `edit_frames`.
    pub frames: std::collections::BTreeMap<crate::detail_hosts::WinNo, crate::ui_state::Frame>,
    /// Items or a window dragged between windows (`detail_drag.rs`), and the app window's drop
    /// zone under the pointer.
    pub xdrag: Option<crate::detail_drag::XDrag>,
    pub drag_zone: Option<&'static str>,
    /// Sessions (`""`: 공용) whose terminal list arrived: a window's terminal tab of another one
    /// is not dead yet (`detail_hosts.rs` `entry_alive`).
    pub uterms_listed: std::collections::HashSet<String>,
    /// Terminals this client asked for and not answered yet: a new terminal in a list is
    /// someone else's (a widget's) only while none is.
    pub uterms_opening: usize,
    /// The shown session and how many tabs the app window's pane had after the last update: the
    /// pane hides itself when its last tab goes (`auto_hide_main`).
    pub main_seen: Option<(String, usize)>,
    /// Focus stamps of tabs (`tab_place.rs`): when each was last the focused tab.
    pub focus_stamps: std::collections::HashMap<crate::detail_hosts::Entry, u64>,
    pub focus_clock: u64,
    pub focus_last: Option<crate::detail_hosts::Entry>,
    /// The tab in use and the explorer's root the explorer followed last (`follow.rs`).
    pub follow_last: Option<(crate::detail_hosts::Entry, String)>,
    /// What the server was told this app shows (`follow.rs`).
    pub ui_report: crate::follow::UiReport,
    /// The detail area used last (the window a message came from): its menus show there and
    /// new items open there.
    pub ui_host: crate::detail_hosts::Host,
    /// The 상세 영역 toggle's menu (with detached windows) is open.
    pub detail_menu: bool,
    /// The "+ 새로 열기" menu is open.
    pub new_menu: bool,
    /// Registered widgets and their open tabs, page and launcher state (`widgets_ui.rs`).
    pub widgets: crate::widgets_ui::WidgetsState,
    /// Approval questions waiting and the kept grants (`approvals_ui.rs`).
    pub approvals: crate::approvals_ui::ApprovalsState,
    /// Settings -> 에이전트 자동 응답: the last error (`auto_answers_ui.rs`).
    pub auto_answer_error: Option<String>,
    /// "+ 새로 열기" opens 공용 items (no session) instead of the session's.
    pub new_global: bool,
    /// Its address field, and the bookmark being renamed (url, name).
    pub new_address: String,
    pub bookmark_edit: Option<(String, String)>,
    /// 공용 browser tabs (no session), and the last browser tab id given.
    pub global_browsers: Vec<crate::browser::Browser>,
    /// 공용 user terminals (no session).
    pub global_uterms: Vec<crate::uterm::UTermView>,
    /// 공통 tabs (Desk's common items): (owner session, item), shown at the top of every
    /// session's 열린 항목; kept while the app runs.
    pub common: Vec<(String, crate::detail::ItemKey)>,
    /// Another session's 공통 tab clicked in the app window's pane: (the shown session then,
    /// (its session, item)). The pane shows it while that session stays shown and keeps the
    /// session selected (`main_common`).
    pub main_common: Option<(String, crate::detail_hosts::Entry)>,
    /// "+ 새로 열기": the server's shells (asked once), the picked start folder (session: a
    /// repo or the session folder, `None` = the Changes panel's repo; 공용: `None` = home),
    /// the servers listening in its terminals, and the keyboard's modifiers (Alt+클릭 = 공용).
    /// A file dragged inside the app (from the Explore tree): (session, server path), where
    /// it would drop (the pointer is over the input box / the terminal), and the pointer
    /// (for the label following it).
    pub file_drag: Option<(String, Vec<String>)>,
    /// That drag is of a folder behind a command prefix: its repo (the root's key) and the
    /// root-relative paths (attached as copies, `explore_actions.rs`).
    pub file_drag_via: Option<(String, Vec<String>)>,
    /// The downloads running (`download.rs`).
    pub downloads: crate::download::Downloads,
    /// Entries cut or copied in Explore (`explore_actions.rs`).
    pub explore_clip: Option<crate::explore_actions::ExploreClip>,
    pub drop_target: Option<crate::composer::Dest>,
    pub drag_pointer: Option<iced::Point>,
    pub shells: Option<Vec<meninx_client::ShellInfo>>,
    pub new_dir_repo: Option<Option<String>>,
    pub new_dir_global: Option<String>,
    pub ports: Vec<meninx_client::PortInfo>,
    pub next_browser: u32,
    /// Where the side panel's open menu was asked for.
    pub side_menu_at: Option<Point>,
    pub explore_settings: bool,
    /// The explorer's roots dropdown (session folder / entered folders) is open.
    pub via_roots_open: bool,
    /// The session list's sort menu is open.
    pub sort_open: bool,
    /// The session list's edit mode (`session_edit.rs`).
    pub session_edit: crate::session_edit::SessionEdit,
    /// The profiles / repos / widgets list's edit mode (`list_edit.rs`).
    pub list_edit: crate::list_edit::ListEdit,
}

impl ServerApp {
    /// The `ServerApp` of one server (`shell.rs` keeps one per server): Local's runs the test script
    /// (`MENINX_APP_SCRIPT`); connected now unless `connect` is false.
    pub fn start(pc: &Pc, server: (String, String), target: Target, connect: bool) -> Self {
        let mut app = Self::load(pc, server, target);
        if app.server_id == crate::ui_state::LOCAL_SERVER {
            app.script = Script::from_env(&pc.data_dir);
        }
        if connect {
            app.connect();
        } else if app.target.transport.is_ok() {
            app.conn = Conn::Disconnected(tr::conn_off());
        }
        app
    }

    /// The state of server `(id, name)` from its UI state file (no connection yet).
    pub fn load(pc: &Pc, server: (String, String), target: Target) -> Self {
        let (server_id, server_name) = server;
        let ui_file = ServerUi::file(&pc.data_dir, &server_id);
        let ui = ServerUi::load(&pc.data_dir, &server_id);
        let dwins = crate::detail_hosts::load_wins(&ui.detail_windows);
        let settings = SettingsForm::default();
        let conn = match &target.transport {
            Ok(_) => Conn::Connecting,
            Err(e) => Conn::Disconnected(tr::err_server_missing(e)),
        };
        Self {
            server_id,
            server_name,
            ui_file,
            remote_net: crate::remote_browser::RemoteNet::Off,
            route_menu: None,
            shown: true,
            target,
            link: None,
            link_gen: 0,
            lists_asked: std::cell::Cell::new(0),
            lists_applied: 0,
            conn,
            loaded: false,
            providers: Vec::new(),
            accounts: Vec::new(),
            configs: Vec::new(),
            common_config: None,
            repos: Vec::new(),
            origin_branches: Default::default(),
            pc_starts: None,
            ssh_hosts: None,
            via: Default::default(),
            sessions: Vec::new(),
            selected: None,
            ui,
            devtools_drag: None,
            devtools_menu: None,
            devtools_windows: Vec::new(),
            devtools_hwnds: Vec::new(),
            devtools_closing: Vec::new(),
            modal: None,
            settings,
            session_hover: None,
            new_answers: Default::default(),
            resumed: Default::default(),
            server_outdated: false,
            usage: Default::default(),
            notice_sigs: Default::default(),
            deleting: Default::default(),
            delete_seq: 0,
            script: None,
            osc52_copies: Vec::new(),
            term_sizes: Default::default(),
            modal_web_unsafe: false,
            server_instance: None,
            open_items: false,
            rail_open: false,
            rail_menu: false,
            rail_arm: 0,
            item_menu: None,
            item_menu_host: crate::detail_hosts::Host::Main,
            session_menu: None,
            item_drag: None,
            dwins,
            frames: pc.prefs.frames.clone(),
            area_seen: None,
            xdrag: None,
            drag_zone: None,
            uterms_listed: Default::default(),
            uterms_opening: 0,
            main_seen: None,
            focus_stamps: Default::default(),
            focus_clock: 0,
            focus_last: None,
            follow_last: None,
            ui_report: Default::default(),
            ui_host: crate::detail_hosts::Host::Main,
            detail_menu: false,
            new_menu: false,
            widgets: Default::default(),
            approvals: Default::default(),
            auto_answer_error: None,
            new_global: false,
            new_address: String::new(),
            bookmark_edit: None,
            global_browsers: Vec::new(),
            global_uterms: Vec::new(),
            common: Vec::new(),
            main_common: None,
            shells: None,
            file_drag: None,
            file_drag_via: None,
            downloads: Default::default(),
            explore_clip: None,
            drop_target: None,
            drag_pointer: None,
            new_dir_repo: None,
            new_dir_global: None,
            ports: Vec::new(),
            next_browser: 0,
            side_menu_at: None,
            explore_settings: false,
            via_roots_open: false,
            sort_open: false,
            session_edit: Default::default(),
            list_edit: Default::default(),
        }
    }

    /// Start a new client (the previous one, if any, is dropped).
    pub fn connect(&mut self) {
        let transport = match &self.target.transport {
            Ok(t) => t.clone(),
            Err(e) => {
                self.conn = Conn::Disconnected(tr::err_server_missing(e));
                return;
            }
        };
        self.link = None;
        meninx_client::askpass::unmute(&self.target.remote);
        let switch = Switchable::new(transport);
        let client = Client::new(
            switch.clone(),
            ClientOptions {
                client_version: env!("CARGO_PKG_VERSION").to_owned(),
                ..ClientOptions::default()
            },
        );
        crate::script::log(&format!(
            "client {} connecting ({})",
            client.id(),
            switch.describe()
        ));
        let input = spawn_input_pump(client.clone());
        self.link_gen += 1;
        self.link = Some(Link {
            client,
            switch,
            input,
        });
        self.conn = Conn::Connecting;
        for t in &mut self.global_uterms {
            t.attached = false;
        }
        for l in &mut self.sessions {
            l.attached = false;
            for t in &mut l.uterms {
                t.attached = false;
            }
            l.detail.watched.clear();
            l.detail.stale = true;
        }
    }

    /// The server was stopped: drop the client and stay [`Conn::Stopped`] (no reconnect).
    pub fn stopped(&mut self) {
        self.link = None;
        self.conn = Conn::Stopped;
        for t in &mut self.global_uterms {
            t.attached = false;
        }
        for l in &mut self.sessions {
            l.attached = false;
            for t in &mut l.uterms {
                t.attached = false;
            }
            l.detail.watched.clear();
            l.detail.stale = true;
        }
    }

    pub fn theme(&self, _window: window::Id) -> iced::Theme {
        crate::style::theme()
    }

    pub fn title(&self, pc: &Pc, window: window::Id) -> String {
        if pc.dwin_by_id(window).is_some() {
            return self.detail_window_title(pc, window);
        }
        if self.devtools_window_tab(window).is_some() {
            return self.devtools_window_title(window);
        }
        "Meninx".into()
    }

    // ------------------------------------------------------------------ lookups

    pub fn client(&self) -> Option<Client> {
        self.link.as_ref().map(|l| l.client.clone())
    }

    /// The client, if connected (actions are disabled otherwise).
    pub(crate) fn online(&self) -> Option<Client> {
        self.conn.is_connected().then(|| self.client()).flatten()
    }

    /// Width left of the terminal: the rail and, when open, the session list and its handle.
    pub fn left_w(&self, pc: &Pc) -> f32 {
        if pc.prefs.sessions_open {
            RAIL_W + self.list_w(pc) + DIVIDER_W
        } else {
            RAIL_W
        }
    }

    /// The session / profile list's width: the dragged one, leaving the terminal its minimum.
    pub fn list_w(&self, pc: &Pc) -> f32 {
        let max = (pc.win.size.width - RAIL_W - DIVIDER_W - CENTRE_MIN).min(LIST_MAX);
        pc.prefs.list_width.clamp(LIST_MIN, max.max(LIST_MIN))
    }

    /// Width shared by the terminal and the detail pane (the divider's range): the window
    /// minus the rail, the session list, the divider and the side panel.
    pub fn split_avail(&self, pc: &Pc) -> f32 {
        // The side panel stays while the detail pane is hidden (they are not one area).
        let side = if self.selected.is_none() || pc.prefs.side_hidden {
            0.0
        } else {
            self.side_w(pc) + DIVIDER_W
        };
        (pc.win.size.width - self.left_w(pc) - DIVIDER_W - side).max(1.0)
    }

    /// Shows / hides the side panel; the terminal and the detail pane share the room it leaves.
    pub fn set_side(&mut self, pc: &mut Pc, on: bool) {
        if pc.prefs.side_hidden != on {
            return;
        }
        pc.prefs.side_hidden = !on;
        pc.drag.side = false;
        self.save_ui();
        self.sync_web(pc);
    }

    /// The side panel's width: the dragged one, kept within what the window leaves it.
    pub fn side_w(&self, pc: &Pc) -> f32 {
        let detail = if self.detail_in_app(pc) {
            DIVIDER_W + DETAIL_MIN
        } else {
            0.0
        };
        let max = pc.win.size.width - self.left_w(pc) - DIVIDER_W - CENTRE_MIN - detail;
        pc.prefs.side_width.clamp(SIDE_MIN, max.max(SIDE_MIN))
    }

    /// The work page (sessions, terminal, detail) is shown.
    pub fn on_work_page(&self, pc: &Pc) -> bool {
        pc.prefs.page == Page::Work
    }

    pub fn connected(&self) -> bool {
        self.conn.is_connected() && self.link.is_some()
    }

    pub fn live(&self, id: &str) -> Option<&Live> {
        self.sessions.iter().find(|l| l.id() == id)
    }


    /// Drops a deleted session from the app: its row, web view, saved detail state and the
    /// selection (which moves to the first listed session). The caller saves the UI state.
    pub(crate) fn forget_session(&mut self, pc: &mut Pc, id: &str) {
        pc.notices.forget_session(Some(&self.server_id), id);
        self.new_answers.remove(id);
        if let Some(idx) = self.sessions.iter().position(|l| l.id() == id) {
            let live = self.sessions.remove(idx);
            for b in live.browsers {
                if let Some(v) = b.view {
                    v.close();
                }
            }
        }
        self.ui.detail.remove(id);
        self.session_edit.checked.remove(id);
        if self.selected.as_deref() == Some(id) {
            self.selected = self
                .sessions
                .iter()
                .find(|l| self.in_filter(pc, &l.info))
                .map(|l| l.info.id.clone());
        }
    }
    /// Deletes `ids` (in this order, one at a time) in the background: the dialog is already
    /// closed, the sessions leave the list now and a running notice follows the work (the
    /// server stops each process, waits for it and removes its worktrees and branches, which
    /// can take a while).
    pub(crate) fn start_delete(
        &mut self,
        pc: &mut Pc,
        ids: Vec<String>,
        remove: bool,
        branch: bool,
    ) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let ids: Vec<(String, String)> = ids
            .into_iter()
            .filter(|id| !self.deleting.contains(id))
            .map(|id| {
                let name = self.session_name(&id).unwrap_or_else(|| id.clone());
                (id, name)
            })
            .collect();
        if ids.is_empty() {
            return Task::none();
        }
        self.delete_seq += 1;
        let key = format!("delete:{}", self.delete_seq);
        for (id, _) in &ids {
            self.deleting.insert(id.clone());
            self.session_edit.checked.remove(id);
        }
        if self.selected.as_ref().is_some_and(|s| self.deleting.contains(s)) {
            self.selected = self
                .sessions
                .iter()
                .find(|l| self.in_filter(pc, &l.info))
                .map(|l| l.info.id.clone());
        }
        let n = ids.len() as i64;
        let names: Vec<&str> = ids.iter().map(|(_, name)| name.as_str()).collect();
        self.notify(pc, 
            Notice::info(Text::tr(move || tr::notice_session_deleting(n)))
                .body(names.join(", "))
                .key(NoticeKey::Other(key.clone()))
                .task(TaskState::Running)
                .quiet(),
        );
        crate::script::log(&format!(
            "deleting sessions {:?} in the background (remove_worktree={remove} delete_branch={branch})",
            ids.iter().map(|(id, _)| id).collect::<Vec<_>>()
        ));
        let work = Task::perform(
            async move {
                let mut out = Vec::with_capacity(ids.len());
                for (id, name) in ids {
                    let r = c.delete_session(&id, remove, branch).await;
                    out.push((id, name, r));
                }
                out
            },
            move |r| Message::DeleteDone(key.clone(), r),
        );
        Task::batch([self.after_select(pc), work])
    }

    /// A background deletion is over: deleted sessions go, failed ones come back to the list
    /// and the notice says which failed and why.
    fn delete_done(
        &mut self,
        pc: &mut Pc,
        key: String,
        results: Vec<(String, String, Result<(), ProtoError>)>,
    ) -> Task<Message> {
        let mut deleted = Vec::new();
        let mut failed = Vec::new();
        for (id, name, r) in results {
            self.deleting.remove(&id);
            match r {
                Ok(()) => {
                    crate::script::log(&format!("deleted session {id}"));
                    self.forget_session(pc, &id);
                    deleted.push(name);
                }
                Err(e) => {
                    crate::script::log(&format!("deleting session {id} failed: {e:?}"));
                    failed.push(format!("{name}: {}", i18n::proto_error(&e)));
                }
            }
        }
        self.save_ui();
        let rehome = self.rehome_global_widgets();
        let key = NoticeKey::Other(key);
        let n = if failed.is_empty() {
            let count = deleted.len() as i64;
            Notice::success(Text::tr(move || tr::notice_session_deleted(count)))
                .body(deleted.join(", "))
                .task(TaskState::Done)
                .toast()
                .quiet()
        } else {
            Notice::error(Text::tr(tr::notice_session_delete_failed))
                .body(failed.join("\n"))
                .task(TaskState::Failed)
                .toast()
        };
        self.notify(pc, n.key(key));
        Task::batch([self.after_select(pc), rehome])
    }

    pub(crate) fn live_mut(&mut self, id: &str) -> Option<&mut Live> {
        self.sessions.iter_mut().find(|l| l.id() == id)
    }

    pub fn selected_live(&self) -> Option<&Live> {
        self.selected.as_deref().and_then(|id| self.live(id))
    }

    /// The session whose folder `sid` works in: a shared child's owner (up its parents),
    /// else `sid` itself. Sessions of one folder share one detail area (open items, browser
    /// tabs, side panel); terminals stay each session's (`docs/session-family.md`).
    pub fn workspace_owner(&self, sid: &str) -> String {
        let mut cur = sid.to_owned();
        for _ in 0..=crate::family_ui::MAX_DEPTH {
            match self.live(&cur) {
                Some(l) if l.info.shared => match &l.info.parent {
                    Some(p) if self.live(p).is_some() => cur = p.clone(),
                    _ => break,
                },
                _ => break,
            }
        }
        cur
    }

    /// The session whose detail area is shown: the selected session's folder owner.
    pub fn shown_live(&self) -> Option<&Live> {
        let id = self.workspace_owner(self.selected.as_deref()?);
        self.live(&id)
    }

    /// Whose terminals a detail area of `owner` shows: the selected session when it works in
    /// that folder, else the owner.
    pub(crate) fn term_live<'a>(&'a self, owner: &'a Live) -> &'a Live {
        match self.selected_live() {
            Some(s) if self.workspace_owner(s.id()) == owner.id() => s,
            _ => owner,
        }
    }

    /// The session a terminal opened from `sid`'s detail area belongs to: the selected
    /// session when it works in that folder (terminals are each session's), else `sid`.
    pub(crate) fn term_session(&self, sid: &str) -> String {
        match self.selected.as_deref() {
            Some(s) if self.workspace_owner(s) == self.workspace_owner(sid) => s.to_owned(),
            _ => sid.to_owned(),
        }
    }

    /// Is this item shown in the detail area now? Terminals: only the shown session's (and
    /// the 공용 ones).
    pub(crate) fn item_shown(&self, owner: &Live, k: &ItemKey) -> bool {
        match k {
            ItemKey::Terminal(id) => {
                id.starts_with("g:") || id.starts_with(&format!("{}:", self.term_live(owner).id()))
            }
            _ => true,
        }
    }

    /// The shown 공용 item (a 공용 browser / widget tab or terminal), if the shown session's
    /// detail area has one active.
    fn shown_global_item(&self) -> Option<ItemKey> {
        let k = &self.shown_live()?.detail.active;
        let global = match k {
            ItemKey::Browser(id) => self.global_browsers.iter().any(|b| b.id == *id),
            ItemKey::Terminal(id) => self.global_uterms.iter().any(|t| t.info.id == *id),
            _ => false,
        };
        global.then(|| k.clone())
    }

    /// Select another session. A 공용 item shown before stays shown: it belongs to no session,
    /// so switching sessions must not swap it for the new session's own active tab.
    fn select_session(&mut self, id: String) {
        let keep = self.shown_global_item();
        self.selected = Some(id.clone());
        if let Some(k) = keep {
            let owner = self.workspace_owner(&id);
            if let Some(d) = self.detail_mut(&owner) {
                d.active = k;
            }
        }
    }

    /// Configuration whose sessions the sidebar shows.
    pub fn current_configuration(&self) -> String {
        self.ui
            .configuration
            .clone()
            .filter(|p| self.configs.is_empty() || self.configs.iter().any(|x| &x.slug == p && x.bot.is_none()))
            .or_else(|| self.configs.iter().find(|x| x.bot.is_none()).map(|p| p.slug.clone()))
            .unwrap_or_else(|| DEFAULT_CONFIGURATION.to_owned())
    }

    /// Whether the sidebar lists a session: every session under 전체, else sessions of the
    /// current configuration, and login terminals, sessions without a profile (프로필 없음)
    /// and bots (with their workers) always.
    pub fn in_filter(&self, pc: &Pc, info: &SessionInfo) -> bool {
        !self.deleting.contains(&info.id)
            && (pc.prefs.sessions_all
                || self.bot_owner(info).is_some()
                || info.kind == SessionKind::Login
                || info.configuration.is_empty()
                || info.configuration == self.current_configuration())
    }

    /// Sessions using a configuration: (total, running).
    pub fn sessions_in_configuration(&self, slug: &str) -> (usize, usize) {
        let of = || {
            self.sessions
                .iter()
                .filter(move |l| l.info.kind == SessionKind::Agent && l.info.configuration == slug)
        };
        (of().count(), of().filter(|l| l.state.is_alive()).count())
    }

    /// Name of a registered repo (falls back to a session's attached repo, then the id).
    pub fn repo_name(&self, id: &str) -> String {
        self.repos
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.name.clone())
            .or_else(|| {
                self.sessions
                    .iter()
                    .flat_map(|l| l.info.repos.iter())
                    .find(|r| r.repo == id)
                    .map(|r| r.name.clone())
            })
            .unwrap_or_else(|| id.to_owned())
    }

    /// A provider by id.
    pub fn provider(&self, id: &str) -> Option<&ProviderInfo> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Display name of a provider (the id until the list arrived).
    pub fn provider_name(&self, id: &str) -> String {
        self.provider(id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| id.to_owned())
    }

    /// Display name of an account.
    pub fn account_name(&self, provider: &str, slug: &str) -> String {
        self.accounts
            .iter()
            .find(|a| a.provider == provider && a.slug == slug)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| slug.to_owned())
    }

    /// The default account for a new session of `provider`: its first account.
    pub(crate) fn default_account(&self, provider: &str) -> Option<String> {
        self.provider(provider)
            .filter(|p| p.caps.accounts)
            .and_then(|_| self.accounts.iter().find(|a| a.provider == provider))
            .map(|a| a.slug.clone())
    }

    pub(crate) fn save_ui(&mut self) {
        self.ui.selected = self.selected.clone();
        self.ui.save_to(&self.ui_file);
    }

    // ------------------------------------------------------------------ server state

    pub(crate) fn refresh(&self) -> Task<Message> {
        let Some(c) = self.client() else {
            return Task::none();
        };
        let generation = self.link_gen;
        let seq = self.lists_asked.get() + 1;
        self.lists_asked.set(seq);
        let lists = Task::perform(
            async move {
                // At once, not one after the other: a slow or failing list (providers run
                // detection on the server) must not keep the session list from showing.
                let (p, a, k, s, common) = futures::join!(
                    c.providers(false),
                    c.accounts(),
                    c.configurations(),
                    c.sessions(),
                    c.common_configuration(),
                );
                // The common profile rides along at the end (an older server has none).
                let k = k.map(|mut v| {
                    v.extend(common.ok());
                    v
                });
                Ok((p, a, k, s?))
            },
            move |r| Message::Lists(generation, seq, r),
        );
        Task::batch([lists, self.load_ssh_secrets(), self.load_via_entries()])
    }

    /// Every login of the agents whose provider has `pick`: each provider's default login
    /// (slug `None`), then its accounts.
    fn logins(&self, pick: impl Fn(&ProviderInfo) -> bool) -> Vec<LoginKey> {
        let mut keys = Vec::new();
        for p in self.providers.iter().filter(|p| pick(p)) {
            keys.push((p.id.clone(), None));
            keys.extend(
                self.accounts
                    .iter()
                    .filter(|a| a.provider == p.id)
                    .map(|a| (p.id.clone(), Some(a.slug.clone()))),
            );
        }
        keys
    }

    /// Check the integration of logins whose provider has one and that are not known yet.
    fn integration_checks(&mut self, pc: &mut Pc) -> Task<Message> {
        let todo: Vec<LoginKey> = self
            .logins(|p| p.caps.integration)
            .into_iter()
            .filter(|k| !self.settings.acct_integration.iter().any(|(x, _)| x == k))
            .collect();
        Task::batch(todo.into_iter().map(|(p, s)| {
            self.update_inner(pc, Message::AcctIntegration(p, s, meninx_client::IntegrationAction::Status))
        }))
    }

    /// Agents page: ask whether the logins of installed agents are logged in (not known yet;
    /// runs each CLI on the server).
    pub(crate) fn login_checks(&mut self, pc: &mut Pc) -> Task<Message> {
        let todo: Vec<LoginKey> = self
            .logins(|p| p.caps.login && p.detection.usable)
            .into_iter()
            .filter(|k| !self.settings.acct_status.iter().any(|(x, _)| x == k))
            .collect();
        Task::batch(todo.into_iter().map(|(p, s)| self.update_inner(pc, Message::AcctStatus(p, s))))
    }

    /// Merge the server's session list: keep terminal models and web views of known sessions.
    fn apply_lists(&mut self, pc: &mut Pc, lists: Lists) -> Task<Message> {
        let (providers, accounts, configs, list) = lists;
        let mut failed = None;
        match providers {
            Ok(v) => self.providers = v,
            Err(e) => failed = Some(e),
        }
        match accounts {
            Ok(v) => self.accounts = v,
            Err(e) => failed = Some(e),
        }
        match configs {
            Ok(v) => {
                let (common, ordinary): (Vec<_>, Vec<_>) = v.into_iter().partition(|c| c.common);
                self.configs = ordinary;
                self.common_config = common.into_iter().next();
            }
            Err(e) => failed = Some(e),
        }
        if let Some(e) = failed.filter(|e| e.id != "disconnected") {
            self.notify(
                pc,
                Notice::error(Text::tr(tr::err_lists_failed))
                    .body(i18n::proto_error(&e))
                    .key(NoticeKey::Other("lists".into()))
                    .toast(),
            );
        }
        self.sync_profile_edit();
        let mut next = Vec::with_capacity(list.len());
        let mut old: Vec<Live> = std::mem::take(&mut self.sessions);
        for info in list {
            match old.iter().position(|l| l.info.id == info.id) {
                Some(i) => {
                    let mut l = old.remove(i);
                    // A start in flight stays "starting" until its reply arrives.
                    if l.state != RunState::Starting || info.state != SessionState::Stopped {
                        l.state = info.state.into();
                    }
                    l.info = info;
                    next.push(l);
                }
                None => {
                    let saved = self.ui.detail.get(&info.id).cloned();
                    next.push(Live::new(info, &pc.term_config, saved.as_ref()));
                }
            }
        }
        for gone in old {
            for b in gone.browsers {
                if let Some(v) = b.view {
                    v.close();
                }
            }
        }
        self.sessions = next;
        if !self.loaded {
            self.loaded = true;
            self.selected = self
                .ui
                .selected
                .clone()
                .filter(|id| self.live(id).is_some());
            crate::script::log(&format!(
                "lists loaded: {} provider(s), {} account(s), {} configuration(s), {} session(s)",
                self.providers.len(),
                self.accounts.len(),
                self.configs.len(),
                self.sessions.len()
            ));
        }
        if self
            .selected
            .as_deref()
            .is_some_and(|id| self.live(id).is_none())
        {
            self.selected = self
                .sessions
                .iter()
                .find(|l| self.in_filter(pc, &l.info))
                .map(|l| l.info.id.clone());
        }
        // Widgets: their open tabs are restored once the sessions are known.
        // The shown session continues where it was when the server went away.
        let resume = match self.selected.clone() {
            Some(id) => self.resume_on_open(pc, &id),
            None => Task::none(),
        };
        Task::batch([self.after_select(pc), resume, self.load_widgets()])
    }

    /// Resume a session that was running when the server last went away, now that it is
    /// opened: the server does not restart every session by itself when it starts (each agent
    /// CLI costs memory and CPU), so only the sessions the user opens run again.
    fn resume_on_open(&mut self, pc: &mut Pc, id: &str) -> Task<Message> {
        let due = self
            .live(id)
            .is_some_and(|l| l.info.resume_on_open && l.state == RunState::Stopped);
        if !due || !self.resumed.insert(id.to_owned()) {
            return Task::none();
        }
        crate::script::log(&format!("session {id} resumed on open"));
        self.update_inner(pc, Message::Start(id.to_owned()))
    }

    /// Attach the terminal of every shown or running session, and of sessions with output
    /// (once per client). Attachments survive reconnects inside the client, so background
    /// sessions stay current and switching is instant.
    fn ensure_attached(&mut self) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let generation = self.link_gen;
        let selected = self.selected.clone();
        let mut tasks = Vec::new();
        for l in &mut self.sessions {
            let shown = selected.as_deref() == Some(l.id());
            if l.attached || !(shown || l.state.is_alive() || l.info.term_end > 0) {
                continue;
            }
            l.attached = true;
            let off = l.term.last_offset();
            let from = (off > 0).then_some(off);
            let (c, id) = (c.clone(), l.info.id.clone());
            crate::script::log(&format!("attach {id} from {from:?}"));
            tasks.push(Task::perform(
                {
                    let id = id.clone();
                    async move { c.attach(&id, from).await.map(drop) }
                },
                move |r| Message::Attached(generation, id.clone(), r),
            ));
        }
        Task::batch(tasks)
    }

    /// Send this client's size of terminal `id` again now (the user came back to it): the
    /// session's size follows the client in use (`docs/server-architecture.md`, size markers).
    fn take_size(&mut self, id: &str) {
        let Some((size, at)) = self.term_sizes.get_mut(id) else {
            return;
        };
        *at = std::time::Instant::now();
        let (c, r) = *size;
        crate::script::log(&format!("take size {id}: {c}x{r}"));
        self.send_input(Input::Resize(id.to_owned(), c, r));
    }

    /// Before input to terminal `id`: send this client's size again if it was sent more than
    /// [`SIZE_REASSERT`] ago (another client may have resized it since; the server ignores a
    /// resize to the size it has). Ordered before the input by the same pump.
    fn reassert_size(&mut self, id: &str) {
        let Some((size, at)) = self.term_sizes.get_mut(id) else {
            return;
        };
        if at.elapsed() < SIZE_REASSERT {
            return;
        }
        *at = std::time::Instant::now();
        let (c, r) = *size;
        crate::script::log(&format!("reassert size {id}: {c}x{r}"));
        self.send_input(Input::Resize(id.to_owned(), c, r));
    }

    fn send_input(&self, input: Input) {
        if let Some(l) = &self.link {
            let _ = l.input.send(input);
        }
    }

    fn on_client(&mut self, pc: &mut Pc, ev: ClientEvent) -> Task<Message> {
        match ev {
            ClientEvent::Connected(w) => {
                // Another server (or the same, restarted): its drives are asked again.
                self.pc_starts = None;
                self.ssh_hosts = None;
                self.server_outdated = false;
                crate::script::log(&format!(
                    "connected: server {} (instance {}, resumed {})",
                    w.server_version, w.server_instance, w.resumed
                ));
                // A different server process (e.g. after "stop server"): its terminal offsets
                // start over and the old scrollback is gone, so start every model afresh.
                if self
                    .server_instance
                    .replace(w.server_instance.clone())
                    .is_some_and(|prev| prev != w.server_instance)
                {
                    for l in &mut self.sessions {
                        l.term.reset();
                        l.uterms.clear();
                        l.attached = false;
                    }
                    self.global_uterms.clear();
                }
                self.conn = Conn::Connected(Box::new(w));
                self.conn_notice(pc);
                // Watches and listings start over on the new connection (the gap is not
                // replayed): refresh the shown detail area.
                for l in &mut self.sessions {
                    l.detail.watched.clear();
                    l.detail.stale = true;
                }
                // The PTY size follows the most recent client: re-send ours.
                if let Some(l) = self.selected_live()
                    && let Some((c, r)) = l.size
                {
                    self.send_input(Input::Resize(l.info.id.clone(), c, r));
                }
                Task::batch([
                    self.refresh(),
                    self.ensure_attached(),
                    self.sync_detail(pc),
                    self.load_repos(),
                    self.start_remote_net(),
                ])
            }
            ClientEvent::Disconnected { error } => {
                crate::script::log(&format!("disconnected: {error:?}"));
                // A late event of the stopped server's dropped client: it stays stopped.
                if self.conn == Conn::Stopped {
                    return Task::none();
                }
                self.server_outdated = self.target.local
                    && error.as_ref().is_some_and(|e| e.id == "proto-version");
                self.conn = match error {
                    None => Conn::Reconnecting,
                    Some(e) => Conn::Disconnected(i18n::proto_error(&e)),
                };
                self.conn_notice(pc);
                Task::none()
            }
            ClientEvent::Notify(n) => self.on_notify(pc, n),
            ClientEvent::Term(chunk) => {
                let copied = if let Some(copied) = self.uterm_chunk(&chunk) {
                    copied
                } else if let Some(l) = self.live_mut(&chunk.session) {
                    if chunk.reset {
                        l.term.reset();
                    }
                    if !chunk.bytes.is_empty() {
                        l.term.feed(chunk.offset, &chunk.bytes);
                    }
                    l.term.take_clipboard()
                } else {
                    None
                };
                // OSC 52 from the program (Claude Code's own selection on a remote server, where
                // it has no clipboard): the app's clipboard is the user's.
                match copied {
                    Some(text) if crate::script::enabled() => {
                        crate::script::log(&format!("terminal osc52 copy (recorded): {text:?}"));
                        self.osc52_copies.push(text);
                        Task::none()
                    }
                    Some(text) => {
                        tracing::debug!(chars = text.chars().count(), "terminal osc52 copy");
                        iced::clipboard::write(text).discard()
                    }
                    None => Task::none(),
                }
            }
            ClientEvent::AttachFailed { session, error } => {
                crate::script::log(&format!("attach {session} failed: {error}"));
                if let Some(l) = self.live_mut(&session) {
                    l.attached = false;
                }
                if self.live(&session).is_some() {
                    self.notify(pc, 
                        Notice::warning(Text::tr(tr::notice_attach_failed))
                            .body(error.to_string())
                            .session(session.clone())
                            .open(Message::GoSession(session))
                            .quiet(),
                    );
                }
                Task::none()
            }
        }
    }

    fn on_notify(&mut self, pc: &mut Pc, n: Notify) -> Task<Message> {
        match n {
            Notify::State { session, state } => {
                if self.uterm_notify(&session, Some(state), None) {
                    return Task::none();
                }
                crate::script::log(&format!("session {session} state {state:?}"));
                let mut was = None;
                if let Some(l) = self.live_mut(&session) {
                    was = Some(l.state);
                    l.state = state.into();
                    if state == SessionState::Running {
                        l.error = None;
                        l.info.resume_on_open = false;
                    }
                }
                if state == SessionState::Running {
                    self.resumed.remove(&session);
                }
                // The process ended by itself (not stopped from Meninx).
                let flash = match (was, state) {
                    (Some(RunState::Running), SessionState::Exited(code)) => {
                        self.exit_notice(pc, &session, code)
                    }
                    _ => Task::none(),
                };
                Task::batch([flash, self.ensure_attached()])
            }
            Notify::Activity { session, activity } => {
                let shown = self.selected.as_deref() == Some(session.as_str());
                let mut was = None;
                if let Some(l) = self.live_mut(&session) {
                    was = Some(l.info.activity);
                    l.info.activity = activity;
                }
                if was == Some(AgentActivity::Working) && activity == AgentActivity::Idle && !shown {
                    self.new_answers.insert(session.clone());
                }
                match was {
                    Some(w) => self.activity_notice(pc, &session, w, activity),
                    None => Task::none(),
                }
            }
            Notify::AgentRequest {
                request,
                session,
                tool,
                args,
            } => self.on_agent_request(pc, request, session, tool, args),
            Notify::AgentRequestEnded { request, timed_out } => self.agent_request_ended(pc, request, timed_out),
            Notify::Title { session, title } => {
                if self.uterm_notify(&session, None, Some(title.clone())) {
                    return Task::none();
                }
                if let Some(l) = self.live_mut(&session) {
                    l.info.term_title = title;
                }
                Task::none()
            }
            Notify::Bell { session } => self.bell_notice(pc, &session),
            Notify::Branch { session, badge } => {
                if let Some(l) = self.live_mut(&session) {
                    l.info.branch = Some(badge);
                }
                Task::none()
            }
            Notify::SessionsChanged | Notify::AccountsChanged | Notify::ConfigurationsChanged => {
                self.refresh()
            }
            Notify::ConfigurationEdited {
                name,
                session_title,
                summary,
                files,
                ..
            } => self.profile_edited_notice(pc, name, session_title, summary, &files),
            Notify::SessionPrepared {
                session,
                failures,
                base_changes,
            } => {
                crate::script::log(&format!("session {session} worktrees ready"));
                self.worktree_notices(pc, &session, &failures, &base_changes);
                self.refresh()
            }
            Notify::ReposChanged => self.load_repos(),
            Notify::WidgetsChanged => self.load_widgets(),
            Notify::UTermsChanged { session } => self.load_uterms(&session),
            Notify::FsChanged {
                session,
                repo,
                paths,
                rescan,
            } => self.on_fs_notify(&session, &repo, Some((paths, rescan))),
            Notify::GitChanged { session, repo } => self.on_fs_notify(&session, &repo, None),
            Notify::Handoff { session, result } => self.handoff_ended(pc, session, result),
            // Routed to the `SearchStream`s by the client; late ones are dropped.
            Notify::SearchHits { .. } | Notify::SearchDone { .. } => Task::none(),
        }
    }

    // ------------------------------------------------------------------ web views

    /// Create the shown browser tabs' views if needed (the app window pane's and each shown
    /// detached window's) and hide every other one.
    pub(crate) fn sync_web(&mut self, pc: &mut Pc) {
        let shown = self.shown_browsers(self.detail_in_app(pc));
        self.sync_browsers(pc, shown);
    }

    /// [`Self::after_select`] for other modules.
    pub(crate) fn select_shown(&mut self, pc: &mut Pc) -> Task<Message> {
        self.after_select(pc)
    }

    pub(crate) fn after_select(&mut self, pc: &mut Pc) -> Task<Message> {
        self.sync_web(pc);
        self.open_items = false;
        let uterms = match self.selected.clone() {
            Some(s) => self.load_uterms(&s),
            None => Task::none(),
        };
        let uterms = Task::batch([uterms, self.load_uterms("")]);
        let attach = Task::batch([self.ensure_attached(), self.sync_detail(pc), uterms]);
        if let Some(live) = self.selected_live()
            && self.modal.is_none()
            && self.on_work_page(pc)
        {
            // The input box, when the session shows one, takes the keys; else the terminal.
            let target = if self.composer_shown(live) && live.state.is_alive() {
                crate::composer::COMPOSER_ID
            } else {
                TERM_ID
            };
            Task::batch([attach, operation::focus(target)])
        } else {
            attach
        }
    }

    // ------------------------------------------------------------------ update

    pub fn update(&mut self, pc: &mut Pc, message: Message) -> Task<Message> {
        if self.frames != pc.prefs.frames {
            self.frames = pc.prefs.frames.clone();
        }
        let task = self.update_inner(pc, message);
        // An approval question waits for the dialog in front of it to close.
        self.next_approval();
        // Toasts the detail panes asked for go to the notification centre.
        self.take_detail_toasts(pc);
        self.sync_state_notices(pc);
        // The status bar's usage follows the selected session's account.
        let usage = self.usage_follow();
        // A shown tab that was closed or moved away leaves the one above it shown; items closed
        // or gone leave the windows; the detail windows follow the state, and so do the
        // DevTools windows.
        let follow = self.follow_removed_active(pc);
        self.tidy_hosts();
        self.auto_hide_main(pc);
        self.note_focus(pc);
        self.track_widget_places();
        self.note_areas();
        // The explorer follows the tab in use; the server hears what is shown (`follow.rs`).
        let reveal = self.follow_active(pc);
        let report = self.report_ui();
        Task::batch([task, usage, follow, reveal, report, self.sync_detail_window(pc), self.sync_devtools_windows(pc)])
    }

    fn update_inner(&mut self, pc: &mut Pc, message: Message) -> Task<Message> {
        match message {
            Message::Client(generation, ev) => {
                if generation != self.link_gen || self.link.is_none() {
                    return Task::none();
                }
                self.on_client(pc, ev)
            }
            Message::Lists(generation, seq, r) => {
                if generation != self.link_gen {
                    return Task::none();
                }
                match r {
                    // A newer list was applied already.
                    Ok(_) if seq < self.lists_applied => Task::none(),
                    Ok(lists) => {
                        self.lists_applied = seq;
                        let t = self.apply_lists(pc, lists);
                        let logins = if pc.prefs.page == Page::Agents {
                            self.login_checks(pc)
                        } else {
                            Task::none()
                        };
                        Task::batch([t, self.integration_checks(pc), logins, self.load_profile_history(pc)])
                    }
                    Err(e) => {
                        if e.id != "disconnected" {
                            self.notify(pc, 
                                Notice::error(Text::tr(tr::err_lists_failed))
                                    .body(i18n::proto_error(&e))
                                    .key(NoticeKey::Other("lists".into()))
                                    .toast(),
                            );
                        }
                        Task::none()
                    }
                }
            }
            Message::Attached(generation, id, r) => {
                if generation == self.link_gen
                    && let Err(e) = r
                {
                    crate::script::log(&format!("attach {id}: {e}"));
                    // `disconnected`: the client attaches on the next connect by itself.
                    if e.id != "disconnected"
                        && let Some(l) = self.live_mut(&id)
                    {
                        l.attached = false;
                    }
                }
                Task::none()
            }
            Message::TermInput(id, bytes) => {
                if self.connected() {
                    self.reassert_size(&id);
                    self.send_input(Input::Write(id, bytes));
                }
                Task::none()
            }
            Message::TermResize(id, cols, rows) => {
                if let Some(l) = self.live_mut(&id) {
                    l.size = Some((cols, rows));
                }
                self.term_sizes.insert(id.clone(), ((cols, rows), std::time::Instant::now()));
                if self.connected() {
                    self.send_input(Input::Resize(id, cols, rows));
                }
                Task::none()
            }
            Message::TermView(ev) => {
                match ev {
                    ViewEvent::Copied(text) => {
                        tracing::debug!(chars = text.chars().count(), "terminal copy");
                        Task::none()
                    }
                    // The shown terminal is the selected session's: files / an image on the
                    // clipboard go in as paths (`composer.rs`).
                    ViewEvent::PasteNotText => match self.selected.clone() {
                        Some(sid) => self.terminal_paste_not_text(&sid),
                        None => Task::none(),
                    },
                    // Using this client's terminal: the session takes its size again.
                    ViewEvent::Focused => {
                        if let Some(sid) = self.selected.clone() {
                            self.take_size(&sid);
                        }
                        Task::none()
                    }
                    _ => Task::none(),
                }
            }
            Message::Web(ev) => {
                let focused = ev.event == meninx_web::WebEvent::PageFocused;
                self.on_web(pc, ev);
                if focused {
                    // A windowed page took the keyboard focus from the OS: the app's widgets
                    // (terminal, inputs, editors) give theirs up, as a click on an off-screen
                    // page makes them (`docs/windowed-browser.md`, Focus).
                    crate::script::log("a windowed page took the keyboard focus");
                    return iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus());
                }
                Task::none()
            }

            Message::Select(id) => {
                if self.live(&id).is_none() {
                    return Task::none();
                }
                self.new_answers.remove(&id);
                self.notices_seen(pc, &id);
                self.select_session(id.clone());
                self.save_ui();
                Task::batch([self.after_select(pc), self.resume_on_open(pc, &id)])
            }
            Message::Start(id) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                if let Some(l) = self.live_mut(&id) {
                    l.state = RunState::Starting;
                    l.error = None;
                }
                self.select_session(id.clone());
                self.save_ui();
                let task = Task::perform(
                    {
                        let id = id.clone();
                        async move { c.start_session(&id).await }
                    },
                    move |r| Message::SessionOp(id.clone(), r),
                );
                Task::batch([task, self.after_select(pc)])
            }
            Message::Stop(id) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                Task::perform(
                    {
                        let id = id.clone();
                        async move { c.stop_session(&id).await }
                    },
                    move |r| Message::SessionOp(id.clone(), r),
                )
            }
            Message::Restart(id) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                crate::script::log(&format!("restart session {id}"));
                if let Some(l) = self.live_mut(&id) {
                    l.state = RunState::Starting;
                    l.error = None;
                }
                Task::perform(
                    {
                        let id = id.clone();
                        async move { c.restart_session(&id).await }
                    },
                    move |r| Message::SessionOp(id.clone(), r),
                )
            }
            Message::SessionOp(id, r) => {
                match r {
                    Ok(info) => {
                        crate::script::log(&format!("session {id} now {:?}", info.state));
                        if let Some(l) = self.live_mut(&id) {
                            l.state = info.state.into();
                            l.info = info;
                        }
                    }
                    Err(e) => {
                        let msg = i18n::proto_error(&e);
                        crate::script::log(&format!("session {id} op failed: {e}"));
                        if let Some(l) = self.live_mut(&id) {
                            l.state = RunState::Failed;
                            l.error = Some(msg);
                        }
                    }
                }
                self.ensure_attached()
            }
            Message::SetSessionFlags(id, pinned, archived) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                Task::perform(
                    async move { c.set_session_flags(&id, pinned, archived).await },
                    Message::SessionFlagsSet,
                )
            }
            Message::SessionFlagsSet(r) => {
                match r {
                    Ok(info) => {
                        let id = info.id.clone();
                        if let Some(l) = self.live_mut(&id) {
                            l.info = info;
                        }
                    }
                    Err(e) => {
                        self.notify(pc, 
                            Notice::error(Text::tr(tr::err_session_flags_failed))
                                .body(i18n::proto_error(&e))
                                .toast(),
                        );
                    }
                }
                Task::none()
            }

            Message::AskDelete(id) => {
                if !self.connected() || self.deleting.contains(&id) {
                    return Task::none();
                }
                // Nothing is removed unless asked: the worktree and the branch are kept.
                self.modal = Some(Modal::Delete(DeleteForm {
                    id,
                    remove_worktree: false,
                    delete_branch: false,
                }));
                Task::none()
            }
            Message::DeleteWorktree(v) => {
                if let Some(Modal::Delete(f)) = &mut self.modal {
                    f.remove_worktree = v;
                    f.delete_branch &= v;
                }
                Task::none()
            }
            Message::DeleteBranch(v) => {
                if let Some(Modal::Delete(f)) = &mut self.modal {
                    f.delete_branch = v && f.remove_worktree;
                }
                Task::none()
            }
            Message::DeleteConfirm => {
                let Some(Modal::Delete(f)) = &self.modal else {
                    return Task::none();
                };
                let (ids, remove, branch) =
                    (vec![f.id.clone()], f.remove_worktree, f.delete_branch);
                self.modal = None;
                self.start_delete(pc, ids, remove, branch)
            }
            Message::DeleteDone(key, results) => self.delete_done(pc, key, results),

            Message::OpenNew => {
                if !self.connected() {
                    return Task::none();
                }
                let provider = self
                    .providers
                    .iter()
                    .find(|p| p.detection.usable)
                    .map(|p| p.id.clone())
                    .unwrap_or_default();
                let account = self.default_account(&provider);
                let configuration = self.current_configuration();
                self.open_new_form(provider, account, configuration, None)
            }
            Message::WorkPath(m) => self.on_work_path(m),
            Message::NewRepoChecked(id, on) => {
                let order: Vec<String> = self.repos.iter().map(|r| r.id.clone()).collect();
                self.with_new(|f| {
                    f.repos.retain(|r| *r != id);
                    if on {
                        f.repos.push(id);
                    }
                    // Keep the registry order (worktree folders are made in this order).
                    f.repos
                        .sort_by_key(|r| order.iter().position(|o| o == r).unwrap_or(usize::MAX));
                })
            }
            Message::NewRepoFilter(v) => self.with_new(|f| {
                f.repo_filter = v;
                f.pinned = f.repos.clone();
            }),
            Message::NewRefreshBase(v) => self.with_new(|f| f.refresh_base = v),
            Message::NewBase(repo, b) => self.with_new(|f| {
                f.bases.insert(repo, b);
            }),
            Message::OriginBranches(repo, r) => {
                match r {
                    Ok(list) => {
                        self.origin_branches.insert(repo, list);
                    }
                    Err(e) => crate::script::log(&format!("origin branches {repo}: {e}")),
                }
                Task::none()
            }
            Message::SessionRepoBase(repo, b) => {
                if let Some(Modal::SessionRepos(f)) = &mut self.modal {
                    f.bases.insert(repo, b);
                }
                Task::none()
            }
            Message::RepoInitConfirm => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(Modal::InitRepo(f)) = &mut self.modal else {
                    return Task::none();
                };
                if f.busy {
                    return Task::none();
                }
                f.busy = true;
                f.error = None;
                let path = f.path.clone();
                crate::script::log(&format!("repo init+register {path:?}"));
                Task::perform(
                    async move { c.register_repo_init(&path, true).await },
                    Message::RepoRegistered,
                )
            }
            Message::BaseRefs(repo, r) => {
                if let Some(b) = self.settings.base.as_mut().filter(|b| b.repo == repo) {
                    match r {
                        Ok((_, refs)) => b.refs = Some(refs),
                        Err(e) => {
                            b.refs = Some(Vec::new());
                            self.settings.repos_error = Some(i18n::proto_error(&e));
                        }
                    }
                }
                Task::none()
            }
            Message::BaseMode(rule) => {
                let Some(b) = self.settings.base.as_mut() else {
                    return Task::none();
                };
                b.rule_mode = rule;
                b.saved = false;
                if rule && b.preview.is_none() && !b.preview_loading {
                    return self.update(pc, Message::BaseRuleCheck);
                }
                Task::none()
            }
            Message::BaseFixed(v) => {
                if let Some(b) = self.settings.base.as_mut() {
                    b.fixed = v;
                    b.saved = false;
                }
                Task::none()
            }
            Message::BaseCancel => {
                self.settings.repos_error = None;
                self.open_base_edit(pc, true)
            }
            Message::BaseRuleRemote(v) => self.with_base(|b| b.remote = v),
            Message::BaseRulePattern(v) => self.with_base(|b| b.pattern = v),
            Message::BaseRuleMatch(v) => self.with_base(|b| b.matches = v),
            Message::BaseRuleCheck => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(b) = self.settings.base.as_mut() else {
                    return Task::none();
                };
                b.preview_loading = true;
                b.preview_error = None;
                let (repo, rule) = (b.repo.clone(), b.rule());
                Task::perform(
                    {
                        let repo = repo.clone();
                        async move { c.preview_repo_base_rule(&repo, rule).await }
                    },
                    move |r| Message::BaseRulePreviewed(repo.clone(), r),
                )
            }
            Message::BaseRulePreviewed(repo, r) => {
                if let Some(b) = self.settings.base.as_mut().filter(|b| b.repo == repo) {
                    b.preview_loading = false;
                    match r {
                        Ok(p) => {
                            crate::script::log(&format!(
                                "base rule preview {repo}: pick={:?} matched={:?} excluded={:?}",
                                p.pick, p.matched, p.excluded
                            ));
                            b.preview = Some(p);
                        }
                        Err(e) => {
                            b.preview = None;
                            b.preview_error = Some(i18n::proto_error(&e));
                        }
                    }
                }
                Task::none()
            }
            Message::BaseFixedSave | Message::BaseRuleSave | Message::BaseRuleClear => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(b) = self.settings.base.as_mut() else {
                    return Task::none();
                };
                if b.busy {
                    return Task::none();
                }
                b.busy = true;
                b.saved = false;
                self.settings.repos_error = None;
                let repo = b.repo.clone();
                crate::script::log(&format!(
                    "base save {repo}: fixed={:?} rule={:?} clear={}",
                    b.fixed,
                    matches!(message, Message::BaseRuleSave).then(|| b.rule()),
                    matches!(message, Message::BaseRuleClear)
                ));
                match message {
                    Message::BaseFixedSave => {
                        let fixed = b.fixed.clone();
                        Task::perform(
                            async move { c.set_repo_base_branch(&repo, fixed.as_deref()).await },
                            Message::BaseSaved,
                        )
                    }
                    Message::BaseRuleSave => {
                        let rule = b.rule();
                        Task::perform(
                            async move { c.set_repo_base_rule(&repo, Some(rule)).await },
                            Message::BaseSaved,
                        )
                    }
                    _ => Task::perform(
                        async move { c.set_repo_base_rule(&repo, None).await },
                        Message::BaseSaved,
                    ),
                }
            }
            Message::BaseSaved(r) => {
                if let Some(b) = self.settings.base.as_mut() {
                    b.busy = false;
                }
                match r {
                    Ok(info) => {
                        crate::script::log(&format!(
                            "base saved {}: base={} fixed={:?} rule={:?}",
                            info.name, info.base, info.base_branch, info.base_rule
                        ));
                        if let Some(x) = self.repos.iter_mut().find(|x| x.id == info.id) {
                            *x = info.clone();
                        }
                        if let Some(b) = self.settings.base.as_mut().filter(|b| b.repo == info.id) {
                            // Desk: the mode follows whether a rule is saved.
                            let (refs, preview) = (b.refs.take(), b.preview.take());
                            *b = BaseEdit::new(&info);
                            b.refs = refs;
                            b.preview = preview;
                            b.saved = true;
                        }
                    }
                    Err(e) => {
                        crate::script::log(&format!("base save refused: {e}"));
                        self.settings.repos_error = Some(i18n::proto_error(&e));
                    }
                }
                Task::none()
            }
            Message::NewProvider(p) => {
                let account = self.default_account(&p);
                self.with_new(|f| {
                    f.provider = p;
                    f.account = account;
                })
            }
            Message::NewAccount(a) => self.with_new(|f| f.account = (!a.is_empty()).then_some(a)),
            Message::NewConfiguration(v) => {
                // 프로필 없음 has no defaults: what is picked stays.
                if v.is_empty() {
                    return self.with_new(|f| f.configuration = v);
                }
                // Desk: the agent's default repos are the first selection.
                let repos = self.default_repos_for(&v);
                let (mode, work_path) = self.default_work_for(&v);
                let (ssh_host, ssh_path) = self.default_ssh_for(&v);
                let check = self.check_new_work_path(work_path.clone());
                let t = self.with_new(|f| {
                    f.configuration = v;
                    f.pinned = repos.clone();
                    f.repos = repos;
                    f.mode = mode;
                    f.work_path = work_path;
                    f.ssh_host = ssh_host;
                    f.ssh_path = ssh_path;
                });
                Task::batch([t, check])
            }
            Message::NewTitle(v) => self.with_new(|f| f.title = v),
            Message::NewSubmit => self.submit_new(),
            Message::NewCreated(result) => self.on_created(pc, result),
            Message::CloseModal => {
                let busy = match &self.modal {
                    Some(Modal::DeleteEntry(f)) => f.busy,
                    Some(Modal::SessionRepos(f)) => f.busy,
                    Some(Modal::NewChild(f)) => f.busy,
                    Some(Modal::Handoff(f)) => f.busy,
                    Some(Modal::ViaEnter(f)) => f.busy,
                    Some(Modal::ListDelete(f)) => f.busy,
                    Some(Modal::Changes(f)) => f.busy,
                    Some(Modal::Footer(f)) => f.busy(),
                    _ => false,
                };
                if busy {
                    return Task::none();
                }
                // A widget registration closed without 허용 is refused (the agent is told).
                let refused = Task::batch([self.widget_register_closed(), self.approval_closed()]);
                // A folder picker opened from a dialog returns to it.
                if let Some(Modal::PickRoot(f)) = &mut self.modal
                    && let Some(back) = f.back.take()
                {
                    self.modal = Some(*back);
                    return refused;
                }
                self.modal = None;
                // The next waiting question, if any.
                self.next_approval();
                Task::batch([refused, self.after_select(pc)])
            }

            Message::ConfigurationPicked(p) => {
                let all = p == ALL_CONFIGURATIONS;
                if all || self.configs.iter().any(|x| x.slug == p) {
                    pc.prefs.sessions_all = all;
                    if !all {
                        self.ui.configuration = Some(p.clone());
                    }
                    let shown = self
                        .selected_live()
                        .is_some_and(|l| self.in_filter(pc, &l.info));
                    if !shown {
                        self.selected = self
                            .sessions
                            .iter()
                            .find(|l| self.in_filter(pc, &l.info))
                            .map(|l| l.info.id.clone());
                    }
                    self.save_ui();
                }
                self.after_select(pc)
            }
            Message::Page(page) => {
                if page == pc.prefs.page {
                    // The profiles / repos page's button shows / hides its list (Desk).
                    if matches!(page, Page::Agents | Page::Configurations | Page::Repos | Page::Widgets) {
                        pc.prefs.sessions_open = !pc.prefs.sessions_open;
                        self.save_ui();
                    }
                    // Like Hermes Desk: the active work button shows / hides the session list.
                    if page == Page::Work {
                        pc.prefs.sessions_open = !pc.prefs.sessions_open;
                        crate::script::log(&format!(
                            "session list open: {}",
                            pc.prefs.sessions_open
                        ));
                        self.save_ui();
                    }
                    return Task::none();
                }
                crate::script::log(&format!("page {page:?}"));
                pc.prefs.page = page;
                self.list_edit = Default::default();
                self.open_items = false;
                pc.rail_hover = None;
                self.settings.error = None;
                self.save_ui();
                if page == Page::Configurations {
                    self.sync_profile_edit();
                }
                match page {
                    Page::Work => self.after_select(pc),
                    // The work page stays in the widget tree under the page (terminal and
                    // editors keep their state): take the keyboard focus away from it.
                    _ => {
                        let unfocus = iced::advanced::widget::operate(
                            iced::advanced::widget::operation::focusable::unfocus(),
                        );
                        let load = match page {
                            Page::Repos => self.load_repos(),
                            Page::Widgets => self.load_widgets(),
                            Page::Configurations => Task::batch([self.load_profile_history(pc), self.load_pc_starts()]),
                            // Logged in since (a login terminal)? Ask again.
                            Page::Agents => {
                                self.settings.acct_status.clear();
                                self.login_checks(pc)
                            }
                            Page::Settings => {
                                self.load_approvals()
                            }
                            _ => Task::none(),
                        };
                        Task::batch([unfocus, load])
                    }
                }
            }
            Message::RailHover(page, entered) => {
                if entered {
                    pc.rail_hover = Some(page);
                } else if pc.rail_hover == Some(page) {
                    pc.rail_hover = None;
                }
                Task::none()
            }
            Message::SessionHover(id, entered) => {
                if entered {
                    self.session_hover = Some(id);
                } else if self.session_hover.as_deref() == Some(id.as_str()) {
                    // Leaving a row only clears it if the pointer has not entered another one yet.
                    self.session_hover = None;
                }
                Task::none()
            }
            Message::ReposLoaded(r) => {
                match r {
                    Ok(list) => {
                        crate::script::log(&format!(
                            "repos: {:?}",
                            list.iter().map(|r| r.name.as_str()).collect::<Vec<_>>()
                        ));
                        let f = &mut self.settings;
                        if f
                            .repo_selected
                            .as_ref()
                            .is_none_or(|s| !list.iter().any(|r| &r.id == s))
                        {
                            f.repo_selected = list.first().map(|r| r.id.clone());
                            f.repo_confirm = false;
                        }
                        self.repos = list;
                        let mut tasks = vec![self.open_base_edit(pc, false)];
                        if matches!(self.modal, Some(Modal::NewSession(_) | Modal::SessionRepos(_))) {
                            tasks.push(self.load_origin_branches());
                        }
                        return Task::batch(tasks);
                    }
                    Err(e) => {
                        if e.id != "disconnected" {
                            self.settings.repos_error = Some(i18n::proto_error(&e));
                        }
                    }
                }
                Task::none()
            }
            Message::RepoInput(v) => self.with_settings(|f| f.repo_input = v),
            Message::RepoAdd => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let f = &mut self.settings;
                let path = f.repo_input.trim().trim_matches('"').to_owned();
                if path.is_empty() || f.repos_busy {
                    return Task::none();
                }
                f.repos_busy = true;
                f.repos_error = None;
                Task::perform(
                    async move { c.register_repo(&path).await },
                    Message::RepoRegistered,
                )
            }
            Message::RepoRegistered(r) => {
                let f = &mut self.settings;
                f.repos_busy = false;
                let init_open = matches!(self.modal, Some(Modal::InitRepo(_)));
                match r {
                    Err(e) if init_open => {
                        crate::script::log(&format!("repo init refused: {e}"));
                        if let Some(Modal::InitRepo(m)) = &mut self.modal {
                            m.busy = false;
                            m.error = Some(i18n::proto_error(&e));
                        }
                        Task::none()
                    }
                    Err(e) if e.id == "not-a-git-folder" => {
                        // Desk: a plain folder -> "Git 저장소가 아니에요 ... 초기화해서 추가할까요?"
                        let path = e.get("path").map_or_else(|| f.repo_input.clone(), str::to_owned);
                        crate::script::log(&format!("repo register: plain folder {path:?}, asking to init"));
                        self.modal = Some(Modal::InitRepo(InitRepoForm {
                            path,
                            error: None,
                            busy: false,
                        }));
                        Task::none()
                    }
                    Ok(repo) => {
                        if init_open {
                            self.modal = None;
                        }
                        crate::script::log(&format!(
                            "repo registered: {} {} (base {:?})",
                            repo.name, repo.path, repo.base
                        ));
                        f.repo_input.clear();
                        f.repo_selected = Some(repo.id.clone());
                        f.repo_confirm = false;
                        if !self.repos.iter().any(|x| x.id == repo.id) {
                            self.repos.push(repo);
                        }
                        self.load_repos()
                    }
                    Err(e) => {
                        crate::script::log(&format!("repo register refused: {e}"));
                        f.repos_error = Some(i18n::proto_error(&e));
                        Task::none()
                    }
                }
            }
            Message::RepoSelect(id) => {
                let f = &mut self.settings;
                f.repo_selected = Some(id);
                f.repo_confirm = false;
                f.repos_error = None;
                self.open_base_edit(pc, false)
            }
            Message::RepoConfirm(v) => self.with_settings(|f| f.repo_confirm = v),
            Message::RepoUnregister(id) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                self.settings.repos_busy = true;
                self.settings.repos_error = None;
                Task::perform(
                    {
                        let id = id.clone();
                        async move { c.unregister_repo(&id).await }
                    },
                    move |r| Message::RepoUnregistered(id.clone(), r),
                )
            }
            Message::RepoUnregistered(id, r) => {
                let f = &mut self.settings;
                f.repos_busy = false;
                f.repo_confirm = false;
                crate::script::log(&format!("repo unregister {id}: {r:?}"));
                match r {
                    Ok(()) => {
                        self.repos.retain(|x| x.id != id);
                        f.repo_selected = self.repos.first().map(|r| r.id.clone());
                        self.load_repos()
                    }
                    Err(e) => {
                        f.repos_error = Some(i18n::proto_error(&e));
                        Task::none()
                    }
                }
            }
            Message::SessionRepos(sid) => {
                if !self.connected() || self.live(&sid).is_none() {
                    return Task::none();
                }
                self.open_items = false;
                let title = self.live(&sid).map(|l| l.info.title.clone()).unwrap_or_default();
                self.modal = Some(Modal::SessionRepos(SessionReposForm {
                    session: sid,
                    title,
                    add: Vec::new(),
                    filter: String::new(),
                    pinned: Vec::new(),
                    bases: Default::default(),
                    error: None,
                    busy: false,
                }));
                Task::batch([self.load_repos(), self.load_origin_branches()])
            }
            Message::SessionReposTitle(t) => {
                if let Some(Modal::SessionRepos(f)) = &mut self.modal {
                    f.title = t;
                }
                Task::none()
            }
            Message::SessionRepoFilter(q) => {
                if let Some(Modal::SessionRepos(f)) = &mut self.modal {
                    f.filter = q;
                    f.pinned = f.add.clone();
                }
                Task::none()
            }
            Message::SessionRepoAdd(id, on) => {
                if let Some(Modal::SessionRepos(f)) = &mut self.modal {
                    f.add.retain(|r| *r != id);
                    if on {
                        f.add.push(id);
                    }
                }
                Task::none()
            }
            Message::SessionReposSave | Message::SessionRepoDetach(_) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                // The session's current title, to rename only when changed (and not emptied).
                let old_title = match &self.modal {
                    Some(Modal::SessionRepos(f)) => {
                        self.live(&f.session).map(|l| l.info.title.clone()).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                // The attached repos' current (session) bases, to save only changed ones.
                let current: Vec<(String, String)> = match &self.modal {
                    Some(Modal::SessionRepos(f)) => self
                        .live(&f.session)
                        .map(|l| {
                            l.info
                                .repos
                                .iter()
                                .map(|r| (r.repo.clone(), r.base.clone()))
                                .collect()
                        })
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                let Some(Modal::SessionRepos(f)) = &mut self.modal else {
                    return Task::none();
                };
                if f.busy {
                    return Task::none();
                }
                let sid = f.session.clone();
                let new_title = f.title.trim().to_owned();
                let rename = (!new_title.is_empty() && new_title != old_title).then_some(new_title);
                let changes: Vec<(String, String)> = current
                    .iter()
                    .filter_map(|(r, cur)| {
                        f.bases
                            .get(r)
                            .filter(|b| *b != cur)
                            .map(|b| (r.clone(), b.clone()))
                    })
                    .collect();
                match message {
                    Message::SessionRepoDetach(repo) => {
                        f.busy = true;
                        f.error = None;
                        crate::script::log(&format!("detach {repo} from {sid}"));
                        Task::perform(async move { c.detach_repo(&sid, &repo).await }, |r| {
                            Message::SessionReposDone(false, r)
                        })
                    }
                    _ if f.add.is_empty() && changes.is_empty() && rename.is_none() => {
                        self.modal = None;
                        self.after_select(pc)
                    }
                    _ => {
                        f.busy = true;
                        f.error = None;
                        let add: Vec<(String, Option<String>)> = std::mem::take(&mut f.add)
                            .into_iter()
                            .map(|r| {
                                let b = f.bases.get(&r).cloned();
                                (r, b)
                            })
                            .collect();
                        crate::script::log(&format!(
                            "session settings save {sid}: rename {rename:?}, bases {changes:?}, attach {add:?}"
                        ));
                        // Desk: `wsSetSessionBase` for changed bases, then the added repos
                        // (`wsAddRepoToSessions` with the picked base). Their worktrees are made in
                        // the background: the dialog closes at once and the session list shows
                        // 워크트리 생성 중 (failures come with `SessionPrepared`).
                        Task::perform(
                            async move {
                                let mut last = None;
                                if let Some(t) = rename {
                                    last = Some(c.rename_session(&sid, &t).await?);
                                }
                                for (r, b) in changes {
                                    last = Some(c.set_session_base(&sid, &r, Some(&b)).await?);
                                }
                                for (r, b) in add {
                                    last = Some(c.attach_repo_background(&sid, &r, b.as_deref()).await?);
                                }
                                Ok(last.expect("something to save"))
                            },
                            |r| Message::SessionReposDone(true, r),
                        )
                    }
                }
            }
            Message::SessionReposDone(close, r) => {
                let Some(Modal::SessionRepos(f)) = &mut self.modal else {
                    return self.refresh();
                };
                f.busy = false;
                match r {
                    Ok(info) => {
                        crate::script::log(&format!(
                            "session {} repos: {:?}",
                            info.id,
                            info.repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>()
                        ));
                        let id = info.id.clone();
                        // Save closes the dialog (Desk); a detach keeps it open.
                        if close {
                            self.modal = None;
                        }
                        if let Some(l) = self.live_mut(&id) {
                            l.info = info;
                        }
                        Task::batch([self.sync_detail(pc), self.load_repos()])
                    }
                    Err(e) => {
                        f.error = Some(i18n::proto_error(&e));
                        Task::batch([self.refresh(), self.load_repos()])
                    }
                }
            }
            Message::PickOpen => {
                if self.online().is_none() {
                    return Task::none();
                }
                self.modal = Some(Modal::PickRoot(PickRootForm::default()));
                self.pick_go(None)
            }
            Message::PickGo(dir) => self.pick_go(dir),
            Message::PickPath(v) => {
                if let Some(Modal::PickRoot(f)) = &mut self.modal {
                    f.path = v;
                }
                Task::none()
            }
            Message::PickPathGo => {
                let Some(Modal::PickRoot(f)) = &self.modal else {
                    return Task::none();
                };
                let typed = f.path.trim().trim_matches('"').trim().to_owned();
                self.pick_go((!typed.is_empty()).then_some(typed))
            }
            Message::PickListed(seq, r) => {
                let Some(Modal::PickRoot(f)) = &mut self.modal else {
                    return Task::none();
                };
                if seq != f.seq {
                    return Task::none();
                }
                f.loading = false;
                match r {
                    Ok(l) => {
                        crate::script::log(&format!(
                            "pick {:?} (git repo {}, {} folder(s), truncated {})",
                            l.path,
                            l.is_git_repo,
                            l.entries.len(),
                            l.truncated
                        ));
                        f.error = None;
                        f.selected = None;
                        f.path = l.path.clone();
                        f.listing = Some(l);
                        pick_scroll(0.0)
                    }
                    // A typed path that cannot be listed: show the start list instead.
                    Err(_) if f.listing.is_none() && f.dir.is_some() => self.pick_go(None),
                    Err(e) => {
                        f.error = Some(i18n::proto_error(&e));
                        Task::none()
                    }
                }
            }
            Message::PickHighlight(i) => {
                if let Some(Modal::PickRoot(f)) = &mut self.modal
                    && f.listing.as_ref().is_some_and(|l| i < l.entries.len())
                {
                    f.selected = Some(i);
                }
                Task::none()
            }
            Message::PickMove(d) => {
                if let Some(Modal::PickRoot(f)) = &mut self.modal
                    && let Some(l) = &f.listing
                    && !l.entries.is_empty()
                {
                    let n = l.entries.len() as i64;
                    let i = match f.selected {
                        Some(i) => (i as i64 + i64::from(d)).clamp(0, n - 1),
                        None if d < 0 => n - 1,
                        None => 0,
                    };
                    f.selected = Some(i as usize);
                    // Keep the highlighted row in view (row i of n at the relative offset
                    // i / (n - 1) is always inside the viewport).
                    return pick_scroll(if n > 1 {
                        i as f32 / (n - 1) as f32
                    } else {
                        0.0
                    });
                }
                Task::none()
            }
            Message::PickEnter => {
                let entry = match &self.modal {
                    Some(Modal::PickRoot(f)) => f
                        .selected
                        .and_then(|i| f.listing.as_ref()?.entries.get(i))
                        .map(|e| (e.path.clone(), e.is_file)),
                    _ => None,
                };
                // A file is picked, a folder opened.
                if entry.as_ref().is_some_and(|e| e.1) {
                    return self.update(pc, Message::PickConfirm);
                }
                match entry.map(|e| e.0) {
                    Some(d) => self.pick_go(Some(d)),
                    None => Task::none(),
                }
            }
            Message::PickConfirm => {
                let (target, purpose) = match &self.modal {
                    Some(Modal::PickRoot(f)) => (f.target().map(str::to_owned), f.purpose.clone()),
                    _ => (None, PickPurpose::Repo),
                };
                let Some(path) = target else {
                    return Task::none();
                };
                if purpose.takes_roots() {
                    return self.work_path_picked(purpose, path);
                }
                if purpose == PickPurpose::Terminal {
                    self.modal = None;
                    return self.on_uterm(pc, crate::uterm::UTermMsg::PickedDir(path));
                }
                if let PickPurpose::Skill(_) = purpose {
                    self.modal = None;
                    return self.on_skill(crate::skills_ui::SkillMsg::Picked(path));
                }
                if let PickPurpose::Renderer(_) = purpose {
                    // Back to the install dialog.
                    let back = match &mut self.modal {
                        Some(Modal::PickRoot(f)) => f.back.take(),
                        _ => None,
                    };
                    self.modal = back.map(|b| *b);
                    return self.on_renderer(crate::renderers_ui::RendererMsg::Picked(path));
                }
                if let PickPurpose::HookFile(slug) = purpose {
                    self.modal = None;
                    return self.on_bot(pc, crate::bot_profile_ui::BotMsg::HookPicked(slug, path));
                }
                crate::script::log(&format!("pick: register {path:?}"));
                self.modal = None;
                self.settings.repo_input = path;
                self.update(pc, Message::RepoAdd)
            }
            Message::AgentSelect(id) => self.with_settings(|f| {
                if f.agent_sel.as_deref() != Some(id.as_str()) {
                    f.agent_sel = Some(id);
                    f.acct_name.clear();
                    f.acct_renaming = None;
                    f.error = None;
                }
            }),
            Message::AgentsRecheck => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                self.settings.agents_checking = true;
                Task::perform(async move { c.providers(true).await }, Message::AgentsDetected)
            }
            Message::AgentsDetected(r) => {
                self.settings.agents_checking = false;
                match r {
                    Ok(p) => {
                        crate::script::log(&format!("agents detected: {}", p.len()));
                        self.providers = p;
                        // Logins are asked again: a CLI may have been installed or logged in.
                        self.settings.acct_status.clear();
                        self.settings.acct_integration.clear();
                        Task::batch([self.login_checks(pc), self.integration_checks(pc)])
                    }
                    Err(e) => self.with_settings(|f| f.error = Some(i18n::proto_error(&e))),
                }
            }
            Message::AcctName(v) => self.with_settings(|f| f.acct_name = v),
            Message::AcctAdd => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some(provider) = self.agent_shown().filter(|p| p.caps.accounts).map(|p| p.id.clone())
                else {
                    return Task::none();
                };
                let f = &mut self.settings;
                if f.busy {
                    return Task::none();
                }
                f.busy = true;
                f.error = None;
                let name = f.acct_name.trim().to_owned();
                Task::perform(
                    async move { c.create_account(&provider, &name).await },
                    Message::AcctCreated,
                )
            }
            Message::AcctCreated(r) => {
                crate::script::log(&format!("account created: {r:?}"));
                match r {
                    Ok(a) => {
                        self.settings.acct_name.clear();
                        let login = self.provider(&a.provider).is_some_and(|p| p.caps.login);
                        let refresh = self.refresh();
                        if login {
                            Task::batch([
                                refresh,
                                self.update(pc, Message::AcctLogin(a.provider, Some(a.slug))),
                            ])
                        } else {
                            let _ = self.with_settings(|f| f.busy = false);
                            refresh
                        }
                    }
                    Err(e) => self.with_settings(|f| {
                        f.busy = false;
                        f.error = Some(i18n::proto_error(&e));
                    }),
                }
            }
            Message::AcctLogin(provider, slug) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let (cols, rows) = self
                    .selected_live()
                    .and_then(|l| l.size)
                    .unwrap_or(INITIAL_GRID);
                let _ = self.with_settings(|f| f.busy = true);
                Task::perform(
                    async move { c.login_account(&provider, slug.as_deref(), cols, rows).await },
                    Message::LoginOpened,
                )
            }
            Message::LoginOpened(r) => match r {
                Ok(info) => {
                    crate::script::log(&format!(
                        "login session {} {:?} for {}/{}",
                        info.id,
                        info.title,
                        info.provider,
                        info.account.as_deref().unwrap_or("-")
                    ));
                    // Shown like a new session, on the work page.
                    self.settings.busy = false;
                    self.on_created(pc, Ok((info, Vec::new(), Vec::new())))
                }
                Err(e) => {
                    crate::script::log(&format!("login error: {e}"));
                    self.with_settings(|f| {
                        f.busy = false;
                        f.error = Some(i18n::proto_error(&e));
                    })
                }
            },
            Message::AcctStatus(provider, slug) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let key = (provider.clone(), slug.clone());
                let _ = self.with_settings(|f| {
                    f.acct_status.retain(|(k, _)| k != &key);
                    f.acct_status.push((key, None));
                });
                Task::perform(
                    {
                        let (p, s) = (provider.clone(), slug.clone());
                        async move { c.account_status(&p, s.as_deref()).await }
                    },
                    move |r| Message::AcctStatusDone((provider.clone(), slug.clone()), r),
                )
            }
            Message::AcctIntegration(provider, slug, action) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let key = (provider.clone(), slug.clone());
                let _ = self.with_settings(|f| {
                    f.acct_integration.retain(|(k, _)| k != &key);
                    f.acct_integration.push((key, None));
                });
                Task::perform(
                    {
                        let (p, s) = (provider.clone(), slug.clone());
                        async move { c.account_integration(&p, s.as_deref(), action).await }
                    },
                    move |r| Message::AcctIntegrationDone((provider.clone(), slug.clone()), r),
                )
            }
            Message::AcctIntegrationDone(key, r) => {
                crate::script::log(&format!("account integration {key:?}: {r:?}"));
                self.with_settings(|f| {
                    f.acct_integration.retain(|(k, _)| k != &key);
                    match r {
                        Ok(i) => f.acct_integration.push((key, Some(i))),
                        Err(e) => f.error = Some(i18n::proto_error(&e)),
                    }
                })
            }
            Message::AcctStatusDone(key, r) => {
                crate::script::log(&format!("account status {key:?}: {r:?}"));
                self.with_settings(|f| {
                    f.acct_status.retain(|(k, _)| k != &key);
                    f.acct_status
                        .push((key, Some(r.unwrap_or(AccountState::Unknown))));
                })
            }
            Message::AcctStartRename(provider, slug) => {
                let name = self.account_name(&provider, &slug);
                self.with_settings(|f| {
                    f.acct_renaming = Some((provider, slug, name));
                    f.error = None;
                })
            }
            Message::AcctRenameInput(v) => self.with_settings(|f| {
                if let Some((_, _, n)) = &mut f.acct_renaming {
                    *n = v;
                }
            }),
            Message::AcctRenameCommit => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let Some((provider, slug, name)) = self.settings.acct_renaming.clone() else {
                    return Task::none();
                };
                Task::perform(
                    async move { c.rename_account(&provider, &slug, &name).await.map(drop) },
                    |r| Message::SettingsDone(SettingsOp::AccountRenamed, r),
                )
            }
            Message::AcctDelete(provider, slug) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                Task::perform(
                    async move { c.delete_account(&provider, &slug, true).await },
                    |r| Message::SettingsDone(SettingsOp::AccountDeleted, r),
                )
            }
            Message::CfgName(v) => self.with_settings(|f| f.cfg_name = v),
            Message::CfgAdd => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let f = &mut self.settings;
                let name = f.cfg_name.trim().to_owned();
                let bot = f.cfg_bot;
                f.busy = true;
                Task::perform(
                    async move { c.create_configuration_kind(&name, bot).await },
                    Message::ProfileCreated,
                )
            }
            Message::ProfileCreated(r) => {
                crate::script::log(&format!("profile created: {:?}", r.as_ref().map(|c| &c.slug)));
                self.settings.busy = false;
                match r {
                    Ok(c) => {
                        if matches!(self.modal, Some(Modal::AddProfile)) {
                            self.modal = None;
                        }
                        let f = &mut self.settings;
                        f.cfg_name.clear();
                        f.error = None;
                        f.profile_delete_armed = false;
                        // Like Desk: the new profile is shown right away.
                        f.profile_sel = Some(c.slug.clone());
                        f.cfg_edit = None;
                        if !self.configs.iter().any(|x| x.slug == c.slug) {
                            self.configs.push(c);
                        }
                        self.sync_profile_edit();
                    }
                    Err(e) => self.settings.error = Some(i18n::proto_error(&e)),
                }
                self.refresh()
            }
            Message::ProfileAdding(open) => {
                self.modal = open.then_some(Modal::AddProfile);
                let f = &mut self.settings;
                f.cfg_name.clear();
                f.cfg_bot = false;
                f.error = None;
                if open {
                    operation::focus(CONFIG_NAME_ID)
                } else {
                    Task::none()
                }
            }
            Message::ProfileDeleteArm(on) => self.with_settings(|f| f.profile_delete_armed = on),
            Message::RendererBlock(profile, id, tool, blocked) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                // The daemon's key (`meninx_core::renderer::policy_key`).
                let key = format!("renderer:{profile}/{id}");
                Task::perform(
                    async move { c.widget_set_blocked(&key, &tool, blocked).await },
                    Message::RendererBlocked,
                )
            }
            Message::RendererBlocked(r) => {
                // The list follows `ConfigurationsChanged`.
                self.settings.error = r.err().map(|e| i18n::proto_error(&e));
                Task::none()
            }
            Message::CfgEdit(slug) => {
                // Picks the profile shown on the profiles page (its editor follows).
                let f = &mut self.settings;
                if f.profile_sel.as_deref() != Some(slug.as_str()) {
                    f.profile_delete_armed = false;
                    f.error = None;
                }
                f.profile_sel = Some(slug);
                if f.cfg_edit.as_ref().is_some_and(|e| Some(&e.base.slug) != f.profile_sel.as_ref()) {
                    f.cfg_edit = None;
                }
                self.sync_profile_edit();
                self.load_profile_history(pc)
            }
            Message::CfgEditName(v) => self.with_cfg(|e| e.name = v),
            Message::CfgInstructions(a) => self.with_cfg(|e| e.instructions.perform(a)),
            Message::Skill(m) => self.on_skill(m),
            Message::Renderer(m) => self.on_renderer(m),
            Message::Bot(m) => self.on_bot(pc, m),
            Message::ProfileHistory(m) => self.on_profile_history(pc, m),
            Message::ProfileSecrets(m) => self.on_profile_secrets(pc, m),
            Message::Via(m) => self.on_via(pc, m),
            Message::Download(m) => self.on_download(pc, m),
            Message::CfgMcp(i, field, v) => self.with_cfg(|e| {
                if let Some(m) = e.mcp.get_mut(i) {
                    match field {
                        McpField::Name => m.name = v,
                        McpField::Command => m.command = v,
                        McpField::Args => m.args = v,
                        McpField::Env => m.env = v,
                    }
                }
            }),
            Message::CfgMcpAdd => self.with_cfg(|e| e.mcp.push(McpRow::default())),
            Message::CfgMcpRemove(i) => self.with_cfg(|e| {
                if i < e.mcp.len() {
                    e.mcp.remove(i);
                }
            }),
            Message::CfgDefaultRepo(id, on) => {
                let registered: Vec<String> = self.repos.iter().map(|r| r.id.clone()).collect();
                self.with_cfg(|e| {
                    // `None` (every repo) becomes an explicit list on the first change.
                    let mut list = crate::app::default_repos_for(e.default_repos.as_ref(), &registered);
                    list.retain(|r| *r != id);
                    if on {
                        list.push(id);
                    }
                    list.sort_by_key(|r| registered.iter().position(|o| o == r));
                    e.default_repos = Some(list);
                })
            }
            Message::CfgCancel => {
                // 되돌리기: the editor starts again from the saved profile.
                self.settings.cfg_edit = None;
                self.sync_profile_edit();
                Task::none()
            }
            Message::CfgSave => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let f = &mut self.settings;
                let Some(e) = &f.cfg_edit else {
                    return Task::none();
                };
                let info = e.to_info();
                f.busy = true;
                Task::perform(
                    async move { c.update_configuration(info).await.map(drop) },
                    |r| Message::SettingsDone(SettingsOp::ConfigSaved, r),
                )
            }
            Message::CfgDelete(slug) => {
                let Some(c) = self.online() else {
                    return Task::none();
                };
                let op = SettingsOp::ConfigDeleted(slug.clone());
                Task::perform(
                    async move { c.delete_configuration(&slug).await },
                    move |r| Message::SettingsDone(op.clone(), r),
                )
            }
            Message::SettingsDone(op, r) => {
                crate::script::log(&format!("settings {op:?}: {r:?}"));
                let ok = r.is_ok();
                let f = &mut self.settings;
                f.busy = false;
                match r {
                    Ok(()) => {
                        f.error = None;
                        match &op {
                            SettingsOp::ConfigSaved => f.cfg_edit = None,
                            SettingsOp::AccountRenamed => f.acct_renaming = None,
                            _ => {}
                        }
                    }
                    Err(e) => f.error = Some(i18n::proto_error(&e)),
                }
                if ok && let SettingsOp::ConfigDeleted(slug) = &op {
                    let f = &mut self.settings;
                    f.profile_delete_armed = false;
                    if f.profile_sel.as_deref() == Some(slug.as_str()) {
                        f.profile_sel = None;
                        f.cfg_edit = None;
                    }
                }
                if ok
                    && let SettingsOp::ConfigDeleted(slug) = &op
                    && self.ui.configuration.as_deref() == Some(slug.as_str())
                {
                    self.ui.configuration = None;
                    self.save_ui();
                }
                // The server also notifies; refresh now so the page updates without a race.
                self.refresh()
            }

            Message::ShutdownServer(id) => {
                let Some(c) = self.online() else {
                    let r = Err(ProtoError::new("disconnected"));
                    return Task::done(Message::ServerStopped(id, r));
                };
                Task::perform(
                    async move {
                        // The daemon exits right after its reply: a connection lost while
                        // waiting for it means the server went away, which was asked for.
                        c.shutdown_server()
                            .await
                            .or_else(|e| if e.id == "disconnected" { Ok(()) } else { Err(e) })
                    },
                    move |r| Message::ServerStopped(id.clone(), r),
                )
            }
            Message::ForceStopServer(id) => {
                crate::script::log(&format!("server {id}: force stop"));
                let force = self.target.force.clone();
                let data = pc.data_dir.clone();
                Task::perform(
                    async move {
                        use meninx_client::remote_install as ri;
                        match force {
                            ForceStop::None => Err(ProtoError::new("disconnected")),
                            ForceStop::Local => {
                                tokio::task::spawn_blocking(move || crate::old_server::stop_daemon(&data))
                                    .await
                                    .unwrap_or_else(|e| Err(e.to_string()))
                                    .map_err(|e| ProtoError::new("force-stop-failed").arg("detail", e))
                            }
                            ForceStop::Remote { remote, windows } => {
                                let platform = if windows { "windows-x86_64" } else { "linux-x86_64" };
                                ri::restart(&remote, platform)
                                    .await
                                    .map_err(|e| ProtoError::new("force-stop-failed").arg("detail", e.to_string()))
                            }
                        }
                    },
                    move |r| Message::ServerStopped(id.clone(), r),
                )
            }
            Message::ServerStopped(id, r) => {
                if id == self.server_id && r.is_ok() {
                    crate::script::log(&format!("server {id} stopped by the user"));
                    // Drop the client: reconnecting would start a new daemon. `Stopped` keeps
                    // it off until the user starts it.
                    self.stopped();
                    // The daemon's exit may have reported the lost connection first: the page
                    // says the server is off instead.
                    pc.notices.remove_key(Some(&self.server_id), &NoticeKey::Conn);
                    for l in &mut self.sessions {
                        if l.state.is_alive() {
                            l.state = RunState::Stopped;
                        }
                    }
                }
                Task::none()
            }
            Message::Retry => {
                // A cancelled ssh question may be asked again.
                meninx_client::askpass::unmute(&self.target.remote);
                match &self.link {
                    Some(l) => l.client.reconnect(),
                    None => self.connect(),
                }
                Task::none()
            }

            Message::UrlInput(v) => {
                if let Some(b) = self.shown_browser()
                    && let Some(b) = self.browser_mut(b)
                {
                    b.url_input = v;
                }
                Task::none()
            }
            Message::UrlSubmit => {
                self.sync_web(pc);
                if let Some(b) = self.shown_browser()
                    && let Some(b) = self.browser_mut(b)
                    && let Some(url) = crate::browser::address_to_url(&b.url_input)
                    && let Some(v) = &b.view
                {
                    v.navigate(&url);
                }
                Task::none()
            }
            Message::WebBack => self.with_web(|w| w.go_back()),
            Message::WebForward => self.with_web(|w| w.go_forward()),
            Message::WebReload => self.with_web(|w| w.reload()),

            Message::CloseWindowItems(n, idle) => {
                let set = if idle { crate::detail::CloseSet::Idle } else { crate::detail::CloseSet::All };
                let mut owners: Vec<String> = Vec::new();
                for (o, _) in self.win_entries(n) {
                    if !o.is_empty() && !owners.contains(&o) {
                        owners.push(o);
                    }
                }
                self.rail_menu = false;
                self.ui_host = crate::detail_hosts::Host::Win(n);
                let tasks: Vec<_> = owners
                    .into_iter()
                    .map(|o| self.on_detail(pc, o, crate::detail::DetailMsg::CloseSome(set.clone())))
                    .collect();
                Task::batch(tasks)
            }
            Message::DetailMenu(on) => {
                self.detail_menu = on;
                Task::none()
            }
            Message::SetMainDetail(on) => {
                pc.prefs.detail_collapsed = !on;
                self.detail_menu = false;
                self.open_items = false;
                self.save_ui();
                self.sync_web(pc);
                self.sync_detail(pc)
            }
            Message::SetSide(on) => {
                self.set_side(pc, on);
                Task::none()
            }
            Message::ToggleDetail => {
                self.toggle_all_detail(pc);
                self.detail_menu = false;
                self.open_items = false;
                self.save_ui();
                self.sync_web(pc);
                self.sync_detail(pc)
            }

            Message::Detail(sid, m) => {
                // The footer follows status / History answers (`footer.rs`).
                let hook = crate::footer::detail_hook(&m);
                let t = self.on_detail(pc, sid.clone(), m);
                Task::batch([t, self.footer_after_detail(&sid, hook)])
            }
            Message::Footer(sid, m) => self.on_footer(pc, sid, m),
            Message::ToggleOpenItems => {
                self.open_items = !self.open_items;
                if self.open_items {
                    self.new_menu = false;
                }
                Task::none()
            }
            Message::CloseOpenItems => {
                self.open_items = false;
                Task::none()
            }
            Message::BranchRefresh => match self.client() {
                Some(c) => Task::perform(async move { c.branch_refresh(Vec::new()).await }, Message::BranchAsked),
                None => Task::none(),
            },
            Message::BranchAsked(r) => {
                if let Err(e) = r {
                    tracing::debug!("branch badges: {e:?}");
                }
                Task::none()
            }
            Message::ToggleSortMenu => {
                self.sort_open = !self.sort_open;
                Task::none()
            }
            Message::CloseSortMenu => {
                self.sort_open = false;
                Task::none()
            }
            Message::Sort(change) => {
                let list = &mut pc.prefs.session_sort;
                match change {
                    SortChange::Add(key) => {
                        if !list.iter().any(|c| c.key == key) {
                            list.push(SortCriterion {
                                key,
                                dir: key.default_dir(),
                            });
                        }
                    }
                    SortChange::Remove(key) => list.retain(|c| c.key != key),
                    SortChange::Flip(key) => {
                        for c in list.iter_mut().filter(|c| c.key == key) {
                            c.dir = match c.dir {
                                SortDir::Asc => SortDir::Desc,
                                SortDir::Desc => SortDir::Asc,
                            };
                        }
                    }
                    SortChange::Move(key, delta) => {
                        crate::session_sort::move_criterion(list, key, delta)
                    }
                    SortChange::Reset => list.clear(),
                }
                crate::script::log(&format!("session sort: {:?}", pc.prefs.session_sort));
                self.save_ui();
                Task::none()
            }
            Message::ToggleArchiveOpen(key) => {
                if !self.ui.archive_open.remove(&key) {
                    self.ui.archive_open.insert(key);
                }
                self.save_ui();
                Task::none()
            }
            Message::ToggleGroupFold(key) => {
                if !self.ui.folded_groups.remove(&key) {
                    self.ui.folded_groups.insert(key);
                }
                self.save_ui();
                Task::none()
            }
            Message::QuickOpen => {
                if self.modal.is_some() || !self.on_work_page(pc) {
                    return Task::none();
                }
                self.open_quick()
            }
            Message::QuickInput(q) => self.quick_query(q),
            Message::QuickResults(seq, r) => {
                if let Some(Modal::QuickOpen(f)) = &mut self.modal
                    && f.seq == seq
                {
                    match r {
                        Ok(m) => {
                            f.results = m;
                            f.error = None;
                        }
                        Err(e) => f.error = Some(i18n::proto_error(&e)),
                    }
                    f.selected = 0;
                }
                Task::none()
            }
            Message::QuickMove(d) => {
                if let Some(Modal::QuickOpen(f)) = &mut self.modal
                    && !f.results.is_empty()
                {
                    let n = f.results.len() as i64;
                    f.selected = (f.selected as i64 + d as i64).rem_euclid(n) as usize;
                }
                Task::none()
            }
            Message::QuickSubmit => {
                let path = match &self.modal {
                    Some(Modal::QuickOpen(f)) => f
                        .results
                        .get(f.selected)
                        .map(|m| crate::detail::qualify(&m.repo, &m.path)),
                    _ => None,
                };
                match path {
                    Some(p) => self.update(pc, Message::QuickPick(p)),
                    None => Task::none(),
                }
            }
            Message::QuickPick(path) => {
                self.modal = None;
                let Some(sid) = self.selected.clone() else {
                    return Task::none();
                };
                crate::script::log(&format!("quick open {path}"));
                if pc.prefs.detail_collapsed {
                    pc.prefs.detail_collapsed = false;
                    self.save_ui();
                }
                let t = self.open_file_at(pc, &sid, &path, 0, 0);
                Task::batch([t, self.sync_detail(pc)])
            }
            Message::FindInFiles if self.on_work_page(pc) => self.open_search(pc),
            Message::FindInFiles => Task::none(),
            Message::DefPick(i) => {
                let Some(Modal::DefPicker(f)) = self.modal.take() else {
                    return Task::none();
                };
                match f.targets.get(i) {
                    Some(t) => self.open_file_at(pc, 
                        &f.session,
                        &crate::detail::qualify(&f.repo, &t.path),
                        t.line,
                        t.col,
                    ),
                    None => Task::none(),
                }
            }
            Message::DeleteEntryConfirm => self.delete_entry(),
            Message::CloseDirtySave | Message::CloseDirtyDiscard => {
                let Some(Modal::CloseDirty(f)) = self.modal.take() else {
                    return Task::none();
                };
                let sid = f.session.as_str();
                if matches!(message, Message::CloseDirtySave) {
                    // The unsaved files close once saved; the others now.
                    let mut tasks: Vec<Task<Message>> = f
                        .dirty
                        .iter()
                        .map(|p| self.save_file(sid, p, None, true))
                        .collect();
                    let rest: Vec<ItemKey> = f
                        .keys
                        .iter()
                        .filter(|k| !matches!(k, ItemKey::File(p) if f.dirty.contains(p)))
                        .cloned()
                        .collect();
                    tasks.push(self.close_items(pc, sid, &rest));
                    self.persist_detail(sid);
                    return Task::batch(tasks);
                }
                for p in &f.dirty {
                    if let Some(file) = self.detail_mut(sid).and_then(|d| d.file_mut(p))
                        && let Some(v) = &mut file.view
                    {
                        let _ = v.update(meninx_views::CodeMessage::Revert);
                    }
                }
                let t = self.close_items(pc, sid, &f.keys);
                self.persist_detail(sid);
                t
            }
            Message::DividerPressed => {
                pc.drag.split = true;
                Task::none()
            }
            Message::SideResizePressed => {
                pc.drag.side = true;
                Task::none()
            }
            Message::ListResizePressed => {
                pc.drag.list = true;
                Task::none()
            }
            Message::DragMoved(p) => {
                if pc.drag.split {
                    let avail = self.split_avail(pc);
                    pc.prefs.split_ratio =
                        ((p.x - self.left_w(pc)) / avail).clamp(SPLIT_RANGE.0, SPLIT_RANGE.1);
                } else if pc.drag.side {
                    // The panel reaches the window's right edge; the pointer is on its handle.
                    pc.prefs.side_width = pc.win.size.width - p.x - DIVIDER_W / 2.0;
                    pc.prefs.side_width = self.side_w(pc);
                } else if pc.drag.scripts.is_some() {
                    self.scripts_drag_to(pc, p.y);
                } else if pc.drag.list {
                    // The list starts at the rail's right edge; the pointer is on its handle.
                    pc.prefs.list_width = p.x - RAIL_W - DIVIDER_W / 2.0;
                    pc.prefs.list_width = self.list_w(pc);
                }
                Task::none()
            }
            Message::WindowDrag(id, p) => {
                if self.devtools_drag.is_some() {
                    self.devtools_drag_to(pc, id, p);
                    return Task::none();
                }
                if Some(id) == pc.win.id {
                    return self.update_inner(pc, Message::DragMoved(p));
                }
                Task::none()
            }
            Message::DragEnd => {
                if self.devtools_drag.take().is_some() {
                    self.save_ui();
                }
                if pc.drag.split
                    || pc.drag.side
                    || pc.drag.list
                    || pc.drag.scripts.is_some()
                {
                    pc.drag.split = false;
                    pc.drag.side = false;
                    pc.drag.list = false;
                    pc.drag.scripts = None;
                    self.save_ui();
                }
                Task::none()
            }

            Message::WindowOpened(id) => {
                pc.win.id = id;
                match id {
                    Some(id) => Task::batch([
                        window::size(id).map(move |s| Message::WindowResized(id, s)),
                        crate::frame::enable_snap_layout(id),
                        crate::frame::watch_activation(id),
                    ]),
                    None => Task::none(),
                }
            }
            Message::WindowResized(id, size) => {
                if pc.dwin_by_id(id).is_some() {
                    return self.on_detail_window_resized(pc, id, size);
                } else if Some(id) == pc.win.id {
                    pc.win.size = size;
                    return Task::batch([
                        crate::frame::query_maximized(id),
                        ServerApp::query_minimized(id),
                    ]);
                }
                Task::none()
            }
            Message::WindowFocus(id, on) => self.window_focus(pc, id, on),
            Message::WindowActivation(hwnd) => {
                // A watched window's activation changed (`meninx_web::watch_activation`): also
                // the changes iced does not see while a windowed page has the focus.
                let id = if pc.win.hwnd == Some(hwnd) {
                    pc.win.id
                } else if let Some(w) = pc.detail_wins.iter().find(|w| w.hwnd == Some(hwnd)) {
                    w.id
                } else {
                    None
                };
                // (Only reported where `window_active` answers: the fallback is never used.)
                match id {
                    Some(id) => self.window_focus(pc, id, false),
                    None => Task::none(),
                }
            }
            Message::WindowMoved(id, p) => {
                if pc.dwin_by_id(id).is_some() {
                    self.on_detail_window_moved(pc, id, p);
                }
                Task::none()
            }
            Message::WindowCloseRequest(id) => {
                if let Some(tab) = self.devtools_window_tab(id) {
                    self.close_devtools(tab);
                    Task::none()
                } else if pc.dwin_by_id(id).is_some() {
                    self.on_detail_window_close(pc, id)
                } else if Some(id) == pc.win.id {
                    Task::done(Message::CloseRequested)
                } else {
                    Task::none()
                }
            }
            Message::WindowClosed(id) if self.devtools_window_tab(id).is_some() || self.devtools_closing.contains(&id) => {
                self.on_devtools_window_closed(id)
            }
            Message::WindowClosed(id) => self.on_window_closed(pc, id),
            Message::DetailWindow(m) => self.on_detail_window(pc, m),
            Message::Rail(m) => self.on_rail(pc, m),
            Message::ItemMenu(m) => self.on_item_menu(m),
            Message::ItemAct(a) => self.on_item_act(pc, a),
            Message::SessionMenu(m) => {
                self.session_menu = m;
                Task::none()
            }
            Message::SessionAct(a) => self.on_session_act(pc, a),
            Message::Family(m) => self.on_family(pc, m),
            Message::Handoff(m) => self.on_handoff(pc, m),
            Message::SessionEdit(m) => self.on_session_edit(pc, m),
            Message::ListEdit(m) => self.on_list_edit(m),
            Message::Usage(m) => self.on_usage(m),
            Message::OldServer(m) => self.on_old_server(pc, m),
            // The shell takes these first; sent here directly (the test script), they go on to it.
            Message::Notice(m) => Task::done(Message::Notice(m)),
            Message::GoSession(sid) => self.go_session(pc, sid),
            Message::SessionMenuThen(m) => {
                self.session_menu = None;
                self.update_inner(pc, *m)
            }
            Message::ItemDrag(m) => self.on_item_drag(pc, m),
            Message::XDrag(m) => self.on_xdrag(pc, m),
            Message::In(host, m) => {
                // Something the person did in that window (not a hover, a resize or a page's
                // event): it becomes the window used last, where menus, dialogs and new tabs go.
                if acted_in_window(&m) {
                    self.ui_host = host;
                }
                self.update_inner(pc, *m)
            }
            Message::UTerm(m) => self.on_uterm(pc, m),
            Message::Browser(m) => self.on_browser(pc, m),
            Message::RemoteNet(r) => self.on_remote_net(pc, r),
            Message::SetBrowserRoutes(id, routes) => {
                if id == self.server_id {
                    self.set_browser_routes(routes);
                }
                Task::none()
            }
            Message::Widget(m) => self.on_widget(pc, m),
            Message::Canvas(m) => self.on_canvas(m),
            Message::Follow(m) => self.on_follow(m),
            Message::DevTools(m) => self.on_devtools(pc, m),
            Message::Approval(m) => self.on_approval(m),
            Message::AutoAnswer(m) => self.on_auto_answer(m),
            Message::Composer(m) => self.on_composer(pc, m),
            Message::FileDropped(p) => self.on_file_dropped(pc, p),
            Message::OsFileDropped(p) => self.on_os_file_dropped(pc, p),
            Message::DropHover(t, entered) => {
                // Leaving clears only that target (another one may have been entered first).
                if entered {
                    self.drop_target = Some(t);
                } else if self.drop_target == Some(t) {
                    self.drop_target = None;
                }
                Task::none()
            }
            Message::DragPointer(p) => {
                self.drag_pointer = Some(p);
                Task::none()
            }
            Message::Modifiers(m) => {
                pc.win.modifiers = m;
                Task::none()
            }
            Message::PickTermFolder => {
                if self.online().is_none() {
                    return Task::none();
                }
                self.modal = Some(Modal::PickRoot(PickRootForm {
                    purpose: PickPurpose::Terminal,
                    ..PickRootForm::default()
                }));
                self.pick_go(self.new_dir_global.clone())
            }
            Message::ExploreSettings(open) => {
                self.explore_settings = open;
                Task::none()
            }
            Message::ExploreHideIgnored(hide) => self.set_explore_hide_ignored(pc, hide),
            Message::SideMenuAt(p) => {
                self.side_menu_at = Some(p);
                Task::none()
            }
            Message::Frame(id, m) => self.on_frame(pc, id, m),
            Message::ExitApp => self.exit_app(pc),
            Message::SettingsTab(t) => {
                pc.prefs.settings_tab = t;
                self.save_ui();
                // From elsewhere (the title bar's 서버 관리, the footer's server): open the page.
                if pc.prefs.page != Page::Settings {
                    return self.update(pc, Message::Page(Page::Settings));
                }
                Task::none()
            }
            // The app's (`pc_dialogs.rs`): the shell takes these before they reach a `ServerApp`; sent
            // here directly (the test script), they go on to it.
            Message::Askpass(_) => Task::none(),
            Message::ServerMenu(_)
            | Message::PickServer(_)
            | Message::GoServer(_)
            | Message::Blink
            | Message::ServerRetry(_)
            | Message::ServerManage
            | Message::ServerEdit(_)
            | Message::SettingsSshName(_)
            | Message::SettingsSshHost(_)
            | Message::SettingsSshCommand(_)
            | Message::SettingsApplyServer
            | Message::ServerRemove(_)
            | Message::ServerFormVia(_)
            | Message::ServerFormAdvanced
            | Message::ServerFormAuto(_)
            | Message::ServerFormPassword(_)
            | Message::ServerFormSavePassword(_)
            | Message::ServerFormBrowser
            | Message::ServerFormRouteInput(_)
            | Message::ServerFormRouteAdd
            | Message::ServerFormRouteRemove(_)
            | Message::ServerFormRouteAll(_)
            | Message::ServerTest
            | Message::ServerInstall
            | Message::ServerTested(..)
            | Message::ServerAutoConnect(..)
            | Message::Update(_)
            | Message::AskStopServer(_)
            | Message::StopServerConfirm
            | Message::StopServerSlow(..)
            | Message::StopServerForce
            | Message::CloseRequested
            | Message::CloseRemember(_)
            | Message::CloseKeep
            | Message::CloseStop
            | Message::SetLanguage(_)
            | Message::SetOnClose(_)
            | Message::SetTabPlace(_)
            | Message::SetFont(..)
            | Message::SetBrowserMode(_) => Task::done(message),

            Message::Tick => crate::script::tick(pc, self),
            Message::Shot(name, shot) => {
                crate::script::save_shot(pc, self, &name, &shot);
                Task::none()
            }
        }
    }

    /// The profile shown on the profiles page: the picked one, else the first.
    pub(crate) fn profile_shown(&self) -> Option<&ConfigurationInfo> {
        let sel = self.settings.profile_sel.as_deref();
        sel.and_then(|s| self.profile_by_slug(s))
            .or_else(|| self.configs.first())
    }

    /// Profile `slug`: an ordinary one or the common profile.
    pub(crate) fn profile_by_slug(&self, slug: &str) -> Option<&ConfigurationInfo> {
        self.configs
            .iter()
            .chain(self.common_config.iter())
            .find(|c| c.slug == slug)
    }

    /// [`Self::profile_by_slug`], to change.
    pub(crate) fn profile_by_slug_mut(&mut self, slug: &str) -> Option<&mut ConfigurationInfo> {
        self.configs
            .iter_mut()
            .chain(self.common_config.iter_mut())
            .find(|c| c.slug == slug)
    }

    /// Keep the editor on the shown profile: (re)created from the saved profile when there is
    /// none or it edits another one; kept (with its unsaved edits) otherwise.
    pub(crate) fn sync_profile_edit(&mut self) {
        let Some(shown) = self.profile_shown().cloned() else {
            self.settings.cfg_edit = None;
            return;
        };
        let f = &mut self.settings;
        match &mut f.cfg_edit {
            Some(e) if e.base.slug == shown.slug => {
                let b = &e.base;
                let changed = b.name != shown.name
                    || b.instructions != shown.instructions
                    || b.mcp_servers != shown.mcp_servers
                    || b.default_repos != shown.default_repos
                    || b.default_mode != shown.default_mode
                    || b.default_path != shown.default_path
                    || b.default_ssh_host != shown.default_ssh_host
                    || b.default_ssh_path != shown.default_ssh_path
                    || !crate::bot_profile_ui::same_bot(b.bot.as_ref(), shown.bot.as_ref());
                // The bot session and how its hook does are the server's, never an edit.
                if let Some(now) = shown.bot.as_ref() {
                    for b in [e.base.bot.as_mut(), e.bot.as_mut()].into_iter().flatten() {
                        crate::bot_profile_ui::follow_server(b, now);
                    }
                }
                if changed && !e.dirty() {
                    // Changed elsewhere (a session, another window) and nothing edited here:
                    // show the new version.
                    let skills = std::mem::take(&mut e.skills);
                    **e = ConfigEdit::new(&shown);
                    e.skills = skills;
                } else {
                    // Skills change outside the editor (applied at once): follow the list.
                    e.base.skills = shown.skills;
                    e.outdated |= changed;
                }
            }
            _ => f.cfg_edit = Some(Box::new(ConfigEdit::new(&shown))),
        }
    }

    pub(crate) fn with_cfg(&mut self, f: impl FnOnce(&mut ConfigEdit)) -> Task<Message> {
        if let Some(e) = &mut self.settings.cfg_edit {
            f(e);
        }
        Task::none()
    }

    fn with_settings(&mut self, f: impl FnOnce(&mut SettingsForm)) -> Task<Message> {
        f(&mut self.settings);
        Task::none()
    }

    /// Load the registered repos (repos page, new-session dialog, configuration editor).
    pub(crate) fn load_repos(&mut self) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::perform(async move { c.repos().await }, Message::ReposLoaded)
    }

    /// Desk's `defaultReposFor` for a configuration: its saved default repos that are still
    /// registered, or every registered repo when none were saved.
    pub fn default_repos_for(&self, configuration: &str) -> Vec<String> {
        let registered: Vec<String> = self.repos.iter().map(|r| r.id.clone()).collect();
        let saved = self
            .configs
            .iter()
            .find(|c| c.slug == configuration)
            .and_then(|c| c.default_repos.as_ref());
        default_repos_for(saved, &registered)
    }

    fn exit_app(&mut self, pc: &mut Pc) -> Task<Message> {
        self.save_ui();
        crate::script::finish(self);
        self.link = None;
        self.exit_after_saving_detail(pc)
    }

    /// List `dir` in the repos page's folder picker (`None` = the start list).
    pub(crate) fn pick_go(&mut self, dir: Option<String>) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let Some(Modal::PickRoot(f)) = &mut self.modal else {
            return Task::none();
        };
        f.seq += 1;
        f.loading = true;
        f.dir = dir.clone();
        let seq = f.seq;
        let files = f.purpose.files();
        // 원격(SSH): the host's folders, listed by the server over SFTP.
        if let Some(host) = f.purpose.ssh_host().map(str::to_owned) {
            return Task::perform(
                async move { c.remote_browse(&host, dir.as_deref()).await },
                move |r| Message::PickListed(seq, r),
            );
        }
        Task::perform(
            async move { c.browse_pick(dir.as_deref(), &files).await },
            move |r| Message::PickListed(seq, r),
        )
    }

    fn with_base(&mut self, f: impl FnOnce(&mut BaseEdit)) -> Task<Message> {
        if let Some(b) = self.settings.base.as_mut() {
            f(b);
            b.saved = false;
        }
        Task::none()
    }

    /// The repos page's base editor for the selected repo, as saved (`force`: also when it
    /// already shows that repo). Loads the refs (fixed picker) and, for a rule, its preview.
    pub(crate) fn open_base_edit(&mut self, pc: &mut Pc, force: bool) -> Task<Message> {
        let Some(r) = self
            .settings
            .repo_selected
            .as_deref()
            .and_then(|id| self.repos.iter().find(|r| r.id == id))
            .cloned()
        else {
            self.settings.base = None;
            return Task::none();
        };
        if !force && self.settings.base.as_ref().is_some_and(|b| b.repo == r.id) {
            return Task::none();
        }
        self.settings.base = Some(BaseEdit::new(&r));
        let Some(c) = self.online() else {
            return Task::none();
        };
        let id = r.id.clone();
        let refs = Task::perform(
            {
                let (c, id) = (c.clone(), id.clone());
                async move { c.repo_branches(&id).await }
            },
            {
                let id = id.clone();
                move |res| Message::BaseRefs(id.clone(), res)
            },
        );
        if r.base_rule.is_some() {
            Task::batch([refs, self.update(pc, Message::BaseRuleCheck)])
        } else {
            refs
        }
    }

    /// origin's branches of every registered repo (base pickers of the new-session and session
    /// repos dialogs).
    pub(crate) fn load_origin_branches(&self) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        Task::batch(self.repos.iter().map(|r| {
            let (c, id) = (c.clone(), r.id.clone());
            Task::perform(
                {
                    let id = id.clone();
                    async move { c.repo_origin_branches(&id).await }
                },
                move |res| Message::OriginBranches(id.clone(), res),
            )
        }))
    }

    /// Open the new-session dialog for `provider` / `account` / `configuration`, with the
    /// profile's default 작업 방식, repositories and folders; `group`: as the 부모 세션으로 묶기
    /// dialog (`family_ui.rs`).
    pub(crate) fn open_new_form(
        &mut self,
        provider: String,
        account: Option<String>,
        configuration: String,
        group: Option<crate::family_ui::GroupPart>,
    ) -> Task<Message> {
        let repos = self.default_repos_for(&configuration);
        let (mode, work_path) = self.default_work_for(&configuration);
        let (ssh_host, ssh_path) = self.default_ssh_for(&configuration);
        self.modal = Some(Modal::NewSession(NewForm {
            ssh_host,
            ssh_path,
            ssh_password: String::new(),
            ssh_save_password: false,
            ssh_via: None,
            account,
            provider,
            configuration,
            title: String::new(),
            mode,
            work_path: work_path.clone(),
            pinned: repos.clone(),
            repos,
            refresh_base: true,
            bases: Default::default(),
            repo_filter: String::new(),
            error: None,
            busy: false,
            group,
        }));
        self.open_items = false;
        Task::batch([
            operation::focus(NEW_TITLE_ID),
            self.load_repos(),
            self.load_origin_branches(),
            self.load_pc_starts(),
            self.load_ssh_hosts(),
            self.check_new_work_path(work_path),
        ])
    }

    pub(crate) fn with_new(&mut self, f: impl FnOnce(&mut NewForm)) -> Task<Message> {
        if let Some(Modal::NewSession(form)) = &mut self.modal {
            f(form);
        }
        Task::none()
    }

    /// Run `f` on the browser tab shown in the selected session's pane.
    pub(crate) fn with_web(&mut self, f: impl FnOnce(&WebView)) -> Task<Message> {
        let view = self.shown_browser().and_then(|id| self.browser_by_id(id)).and_then(|b| b.view.as_ref());
        if let Some(w) = view {
            f(w);
        }
        Task::none()
    }

    fn submit_new(&mut self) -> Task<Message> {
        let Some(c) = self.online() else {
            return Task::none();
        };
        let (cols, rows) = self
            .selected_live()
            .and_then(|l| l.size)
            .unwrap_or(INITIAL_GRID);
        let Some(Modal::NewSession(f)) = &mut self.modal else {
            return Task::none();
        };
        if f.busy {
            return Task::none();
        }
        // 부모 세션으로 묶기: the sessions that go under the new session.
        let group = f.group.as_ref().map(|g| g.ids.clone());
        if group.as_ref().is_some_and(Vec::is_empty) {
            f.error = Some(tr::err_group_no_sessions());
            return Task::none();
        }
        let original = f.mode == WorkMode::Original;
        let ssh = f.mode == WorkMode::Ssh;
        // 없음: a 지정 경로 session with its session folder only.
        let folder_only = f.mode == WorkMode::SessionFolder;
        let path_mode = f.mode == WorkMode::Path || ssh || folder_only;
        if !path_mode && f.repos.is_empty() {
            f.error = Some(tr::err_choose_repo());
            return Task::none();
        }
        let (host, folder) = (f.ssh_host.trim(), f.ssh_path.trim());
        if ssh && (host.is_empty() || !folder.starts_with('/')) {
            f.error = Some(tr::err_ssh_choose_target());
            return Task::none();
        }
        let password = crate::work_path_ui::ssh_password_of(f).filter(|_| ssh);
        // 지정 경로: no repository; an empty folder is this PC. 원격(SSH): a folder on a host.
        // 없음: nothing but the session folder.
        let work_path = (path_mode && !folder_only).then(|| match f.work_path.as_deref().map(str::trim) {
            _ if ssh => meninx_client::WorkPath::Ssh {
                host: host.to_owned(),
                path: folder.to_owned(),
                via: f.ssh_via.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned),
            },
            Some(p) if !p.is_empty() => meninx_client::WorkPath::Dir(p.to_owned()),
            _ => meninx_client::WorkPath::Pc,
        });
        let repos = if path_mode { Vec::new() } else { f.repos.clone() };
        let original = original && !path_mode;
        f.busy = true;
        f.error = None;
        // Desk: only bases that differ from the repo default (the default keeps following the
        // repo's rule). Original repos have no base: they stay on their own branch.
        let bases = f
            .bases
            .iter()
            .filter(|(id, b)| {
                !original
                    && repos.contains(id)
                    && self
                        .repos
                        .iter()
                        .find(|r| &r.id == *id)
                        .is_none_or(|r| r.default_base.as_deref() != Some(b.as_str()))
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let req = NewSession {
            provider: f.provider.clone(),
            account: f.account.clone(),
            configuration: f.configuration.clone(),
            refresh_base: f.refresh_base && !original && !path_mode,
            bases,
            // The dialog closes once the session folder exists; the worktrees follow in the
            // background (the session list shows 워크트리 생성 중 meanwhile).
            background: !original && !repos.is_empty(),
            originals: if original { repos.clone() } else { Vec::new() },
            repos: if original { Vec::new() } else { repos },
            work_paths: work_path.into_iter().collect(),
            title: f.title.clone(),
            start: true,
            cols,
            rows,
        };
        if let Some(ids) = &group {
            crate::script::log(&format!("group sessions {ids:?} mode={:?}", f.mode));
        }
        // git runs on the server; the SSH password first, so the server has it when ssh asks.
        Task::perform(
            async move {
                if let Some(p) = password {
                    crate::work_path_ui::give_ssh_password(&c, p).await;
                }
                match group {
                    Some(ids) => c.group_sessions(ids, req).await,
                    None => c.create_session_full(req).await,
                }
            },
            Message::NewCreated,
        )
    }

    /// What creating a session's worktrees reported (at creation, or at `SessionPrepared` when
    /// they were made in the background).
    pub(crate) fn worktree_notices(
        &mut self,
        pc: &mut Pc,
        session: &str,
        failures: &[RepoFailureInfo],
        base_changes: &[String],
    ) {
        // Desk: "일부 레포의 워크트리를 만들지 못했습니다" (the session exists anyway).
        if !failures.is_empty() {
            let detail = failures
                .iter()
                .map(|f| format!("{}: {}", f.name, i18n::proto_error(&f.error)))
                .collect::<Vec<_>>()
                .join("\n");
            crate::script::log(&format!("worktree failures: {detail}"));
            self.notify(pc, 
                Notice::error(Text::tr(tr::err_some_worktrees_failed))
                    .body(detail)
                    .session(session.to_owned())
                    .toast(),
            );
        }
        // Desk: "기준 브랜치가 규칙에 따라 바뀌었습니다" (one line per repo).
        if !base_changes.is_empty() {
            let detail = base_changes.join("\n");
            crate::script::log(&format!("base changes: {detail}"));
            self.notify(pc, 
                Notice::info(Text::tr(tr::base_changed_by_rule))
                    .body(detail)
                    .session(session.to_owned())
                    .toast(),
            );
        }
    }

    pub(crate) fn on_created(
        &mut self,
        pc: &mut Pc,
        result: Result<(SessionInfo, Vec<RepoFailureInfo>, Vec<String>), ProtoError>,
    ) -> Task<Message> {
        let (info, failures, base_changes) = match result {
            Ok(v) => v,
            Err(e) => {
                crate::script::log(&format!("new session error: {e}"));
                if let Some(Modal::NewSession(f)) = &mut self.modal {
                    f.busy = false;
                    f.error = Some(i18n::proto_error(&e));
                }
                return Task::none();
            }
        };
        crate::script::log(&format!(
            "created session {} {:?} mode={:?} root={} repos={:?} state={:?}",
            info.id,
            info.title,
            info.mode,
            info.root,
            info.repos
                .iter()
                .map(|r| format!("{}@{}", r.name, r.branch))
                .collect::<Vec<_>>(),
            info.state
        ));
        self.worktree_notices(pc, &info.id, &failures, &base_changes);
        if matches!(&self.modal, Some(Modal::NewSession(f)) if f.group.is_some()) {
            // The grouped sessions are its children now: leave the list's edit mode.
            self.session_edit = Default::default();
        }
        let id = info.id.clone();
        // A session without a profile is listed under every profile: the picked one stays.
        let configuration = (info.kind == SessionKind::Agent
            && info.mode != meninx_client::SessionMode::Bot
            && !info.configuration.is_empty())
        .then(|| info.configuration.clone());
        match self.live_mut(&id) {
            Some(l) => {
                l.state = info.state.into();
                l.info = info;
            }
            None => {
                let live = Live::new(info, &pc.term_config, None);
                self.sessions.push(live);
            }
        }
        if let Some(c) = configuration {
            self.ui.configuration = Some(c);
        }
        self.selected = Some(id);
        self.modal = None;
        // A login terminal opened from the agents page is shown on the work page.
        pc.prefs.page = Page::Work;
        self.save_ui();
        self.after_select(pc)
    }

    fn on_web(&mut self, pc: &mut Pc, ev: WebViewEvent) {
        // Every page is a browser tab's (`browser.rs`) or its DevTools' (`devtools_ui.rs`).
        if !self.devtools_web_event(pc, &ev) {
            self.browser_web_event(pc, &ev);
        }
    }

    // ------------------------------------------------------------------ subscriptions

    /// This server's subscriptions: its connection, footer and update polls and the test
    /// script always; window, keyboard and pointer events only while it is shown
    /// (`foreground`). Web view events and widget / canvas requests come through the shell,
    /// which subscribes to them once (`shell.rs`).
    pub fn subscription(&self, pc: &Pc, foreground: bool) -> Subscription<Message> {
        let mut background = vec![self.footer_subscription()];
        if let Some(l) = &self.link {
            background.push(
                meninx_client::iced_support::subscription(&l.client)
                    .with(self.link_gen)
                    .map(|(generation, e)| Message::Client(generation, e)),
            );
        }
        if self.usage_polling() {
            background.push(
                iced::time::every(crate::usage_ui::POLL)
                    .map(|_| Message::Usage(crate::usage_ui::UsageMsg::Tick)),
            );
        }
        if self.script.as_ref().is_some_and(|s| !s.done()) {
            background.push(iced::time::every(Duration::from_millis(50)).map(|_| Message::Tick));
        }
        if !foreground {
            return Subscription::batch(background);
        }
        let mut subs = background;
        if pc.others_asking() {
            subs.push(iced::time::every(crate::server_menu::BLINK_STEP).map(|_| Message::Blink));
        }
        subs.extend([
            window::resize_events().map(|(id, s)| Message::WindowResized(id, s)),
            window::close_requests().map(Message::WindowCloseRequest),
            window::close_events().map(Message::WindowClosed),
        ]);
        subs.push(event::listen_with(|e, _, id| match e {
            Event::Window(window::Event::Focused) => Some(Message::WindowFocus(id, true)),
            Event::Window(window::Event::Unfocused) => Some(Message::WindowFocus(id, false)),
            _ => None,
        }));
        subs.push(meninx_web::activation_changes().map(Message::WindowActivation));
        // Not on Windows: there the placement is read from the OS (`detail_window.rs`), and a
        // message for each step of a drag rebuilt every window's view while it moved.
        if !pc.detail_wins.is_empty() && !cfg!(windows) {
            subs.push(event::listen_with(|e, _, id| match e {
                Event::Window(window::Event::Moved(p)) => Some(Message::WindowMoved(id, p)),
                _ => None,
            }));
        }
        if pc.drag.split
            || pc.drag.side
            || pc.drag.list
            || pc.drag.scripts.is_some()
            || self.devtools_drag.is_some()
        {
            // The dividers are in the app window: the detail window's pointer does not drive them
            // (but the split of a browser tab's DevTools is where the pane is).
            subs.push(event::listen_with(|e, _, id| match e {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::WindowDrag(id, position))
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::DragEnd)
                }
                _ => None,
            }));
        }
        // A tab being dragged between windows (`detail_drag.rs`): Esc cancels it.
        if self.xdrag.is_some() {
            subs.push(self.drag_subscription(pc));
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::XDrag(crate::detail_drag::XMsg::Cancel)),
                _ => None,
            }));
        } else if self.modal.is_some() {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::CloseModal),
                _ => None,
            }));
        } else if self.session_menu.is_some() {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::SessionMenu(None)),
                _ => None,
            }));
        } else if self.item_menu.is_some() {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::ItemMenu(None)),
                _ => None,
            }));
        }
        if matches!(self.modal, Some(Modal::PickRoot(_))) {
            // Keys the focused path input handles (Enter = open the typed path) are captured
            // and skip the list's keys.
            // `modified_key`: `key` ignores NumLock (numpad 8 / 2 would move the list).
            subs.push(event::listen_with(|e, status, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    modified_key: keyboard::Key::Named(named),
                    ..
                }) if status == event::Status::Ignored => match named {
                    keyboard::key::Named::ArrowDown => Some(Message::PickMove(1)),
                    keyboard::key::Named::ArrowUp => Some(Message::PickMove(-1)),
                    keyboard::key::Named::Enter => Some(Message::PickEnter),
                    _ => None,
                },
                _ => None,
            }));
        } else if matches!(self.modal, Some(Modal::QuickOpen(_))) {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    modified_key: keyboard::Key::Named(keyboard::key::Named::ArrowDown),
                    ..
                }) => Some(Message::QuickMove(1)),
                Event::Keyboard(keyboard::Event::KeyPressed {
                    modified_key: keyboard::Key::Named(keyboard::key::Named::ArrowUp),
                    ..
                }) => Some(Message::QuickMove(-1)),
                _ => None,
            }));
        } else if self.open_items {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::CloseOpenItems),
                _ => None,
            }));
        } else if self.sort_open {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::CloseSortMenu),
                _ => None,
            }));
        }
        // Window-wide shortcuts (Ctrl+P, Ctrl+Shift+F, F12): one table, also forwarded from a
        // windowed page with the keyboard focus (`shortcuts.rs`).
        subs.push(crate::shortcuts::subscription());
        if self.devtools_menu.is_some() {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::DevTools(crate::devtools_ui::DevToolsMsg::Menu(None))),
                _ => None,
            }));
        }
        subs.push(event::listen_with(|e, _, _| match e {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => Some(Message::Modifiers(m)),
            Event::Window(window::Event::FileDropped(p)) => Some(Message::OsFileDropped(p)),
            _ => None,
        }));
        if self.file_drag.is_some() {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::DragPointer(position))
                }
                _ => None,
            }));
        }
        if self.new_menu {
            subs.push(
                iced::time::every(Duration::from_secs(3))
                    .map(|_| Message::UTerm(crate::uterm::UTermMsg::PortsTick)),
            );
        }
        if pc.server_menu {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::ServerMenu(false)),
                _ => None,
            }));
        }
        Subscription::batch(subs)
    }

    /// Window `id` became active or not (`on`: iced's `Focused`, or a change the OS reported).
    /// Active means the window the person works in: the OS's active window, its windowed pages
    /// included ([`meninx_web::window_active`]): iced's `Unfocused` while a page has the keyboard
    /// focus is not leaving the app (`docs/windowed-browser.md`, Focus). Off Windows iced's flag.
    fn window_focus(&mut self, pc: &mut Pc, id: window::Id, on: bool) -> Task<Message> {
        let detail = pc.dwin_by_id(id).map(|w| w.no);
        let hwnd = if Some(id) == pc.win.id { pc.win.hwnd } else { pc.dwin_by_id(id).and_then(|w| w.hwnd) };
        let active = hwnd.and_then(meninx_web::window_active).unwrap_or(on);
        // New items opened by the keyboard (quick open) go to the window used last.
        if active && let Some(n) = detail {
            self.ui_host = crate::detail_hosts::Host::Win(n);
        } else if active && Some(id) == pc.win.id {
            self.ui_host = crate::detail_hosts::Host::Main;
        }
        // The keys are in a window inside this one: a windowed page took them (a click into it,
        // `WebView::set_focus`; reported by the window's `WM_KILLFOCUS`, also while another
        // program is active). The app's widgets give theirs up, as for a click on an off-screen
        // page; CEF's own report (`WebEvent::PageFocused`) does not come for every focus change.
        let unfocus = if !on && hwnd.is_some_and(meninx_web::focus_in_child) {
            crate::script::log("a windowed page took the keyboard focus (window)");
            iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
        } else {
            Task::none()
        };
        if detail.is_some() {
            // A moved / resized detail window is read when it is left on Windows (it sends the
            // app no `Moved` messages); not when one of its pages takes the focus.
            return if active { unfocus } else { crate::detail_window::save_placement(id) };
        }
        if Some(id) != pc.win.id || pc.win.active == active {
            return unfocus;
        }
        crate::script::log(&format!("app window active: {active}"));
        pc.win.active = active;
        // Back in this window: the session shown here takes this client's size (the active
        // client's, if another one resized it meanwhile).
        if active
            && self.connected()
            && let Some(sid) = self.selected.clone()
        {
            self.take_size(&sid);
        }
        // Looking at the selected session again: its notices are read.
        if active
            && self.on_work_page(pc)
            && let Some(sid) = self.selected.clone()
        {
            self.notices_seen(pc, &sid);
        }
        // PRs may have been merged or closed on GitHub meanwhile: the server reads the open
        // ones again (at most once a minute).
        if active
            && self.connected()
            && let Some(c) = self.client()
        {
            let ask = Task::perform(async move { c.branch_focus().await }, Message::BranchAsked);
            return Task::batch([unfocus, ask]);
        }
        unfocus
    }

    /// Simulates closing the app (test script): drop the client and every piece of state; the
    /// server keeps the sessions running. [`ServerApp::connect`] then acts like reopening it.
    pub fn close_for_reopen(&mut self, pc: &mut Pc) -> Task<Message> {
        self.save_ui();
        // Like a new start: the PC's prefs are read back too.
        pc.save_if_changed();
        pc.prefs = crate::ui_state::PcPrefs::load(&pc.data_dir);
        // The detail windows close with the app (they are kept in `ui.json`).
        let detail_window = crate::detail_window::close_all(pc);
        self.link = None;
        let script = self.script.take();
        let shown = self.shown;
        *self = ServerApp::load(pc, (self.server_id.clone(), self.server_name.clone()), self.target.clone());
        self.shown = shown;
        self.script = script;
        self.conn = Conn::Disconnected(tr::conn_closed());
        detail_window
    }
}

/// Compare two server paths for grouping (separators ignored; case too for Windows paths).
pub fn same_path(a: &str, b: &str) -> bool {
    fn norm(p: &str) -> String {
        let p = p.replace('\\', "/");
        let p = p.trim_end_matches('/');
        if cfg!(windows) || p.contains(':') {
            p.to_lowercase()
        } else {
            p.to_owned()
        }
    }
    norm(a) == norm(b)
}

use iced::advanced::graphics::text::cosmic_text;

/// Font families installed on this machine (first, usually English, name of each face), sorted
/// and deduplicated: the Settings font pickers' choices. The second list holds only the monospaced
/// ones ([`face_is_monospaced`]): the terminal draws on a fixed cell grid, so it offers only those.
pub(crate) fn installed_font_families() -> (Vec<String>, Vec<String>) {
    let mut fs = iced::advanced::graphics::text::font_system()
        .write()
        .unwrap_or_else(|e| e.into_inner());
    let db = fs.raw().db();
    let mut all = Vec::new();
    let mut mono = Vec::new();
    for f in db.faces() {
        let Some((name, _)) = f.families.first() else { continue };
        if name.is_empty() || name.starts_with('.') || name == "Iced-Icons" {
            continue;
        }
        all.push(name.clone());
        if face_is_monospaced(db, f) {
            mono.push(name.clone());
        }
    }
    for names in [&mut all, &mut mono] {
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
    }
    (all, mono)
}

/// A face whose `post` table says fixed pitch, or whose `i`, `M`, `W`, `.` and `0` have the same
/// advance: Korean coding fonts (double-width Hangul) often leave the flag off.
fn face_is_monospaced(db: &cosmic_text::fontdb::Database, face: &cosmic_text::fontdb::FaceInfo) -> bool {
    use skrifa::MetadataProvider;
    if face.monospaced {
        return true;
    }
    db.with_face_data(face.id, |data, index| {
        let font = skrifa::FontRef::from_index(data, index).ok()?;
        let charmap = font.charmap();
        let metrics = font.glyph_metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
        let mut advances = ['i', 'M', 'W', '.', '0'].into_iter().map(|c| charmap.map(c).and_then(|g| metrics.advance_width(g)));
        let first = advances.next()??;
        advances.try_fold(true, |same, a| Some(same && (a? - first).abs() < 0.5))
    })
    .flatten()
    .unwrap_or(false)
}

/// A message of a window's view that the person caused there on purpose (a click, a key in it):
/// [`Message::In`] makes that window the one used last. Hover, layout and page events are not.
fn acted_in_window(m: &Message) -> bool {
    use crate::detail_rail::RailMsg;
    match m {
        Message::Detail(..)
        | Message::ItemMenu(Some(_))
        | Message::ItemAct(_)
        | Message::ItemDrag(_)
        | Message::DetailWindow(_)
        | Message::ToggleOpenItems
        | Message::Rail(RailMsg::Menu(true))
        | Message::UTerm(crate::uterm::UTermMsg::NewMenu(true))
        | Message::XDrag(crate::detail_drag::XMsg::Start(_)) => true,
        Message::In(_, m) => acted_in_window(m),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{PickRootForm, crumbs, is_fs_root, same_path};

    /// The terminal font picker lists Windows' monospaced fonts and leaves out proportional ones.
    #[cfg(windows)]
    #[test]
    fn terminal_fonts_are_monospaced() {
        let (all, mono) = super::installed_font_families();
        for f in ["Consolas", "Courier New", "Cascadia Mono"] {
            assert!(!all.contains(&f.to_owned()) || mono.contains(&f.to_owned()), "{f} missing");
        }
        for f in ["Arial", "Segoe UI", "Malgun Gothic", "Times New Roman"] {
            assert!(!mono.contains(&f.to_owned()), "{f} listed");
        }
        assert!(mono.len() < all.len());
    }
    use meninx_client::{BrowseEntry, BrowseListing};

    fn c(path: &str) -> Vec<(&'static str, &'static str)> {
        crumbs(path)
            .into_iter()
            .map(|(a, b)| (&*a.leak(), &*b.leak()))
            .collect()
    }

    #[test]
    fn breadcrumbs() {
        assert!(crumbs("").is_empty());
        assert_eq!(c(r"C:\"), [("C:", r"C:\")]);
        assert_eq!(
            c(r"C:\Users\사용자"),
            [
                ("C:", r"C:\"),
                ("Users", r"C:\Users"),
                ("사용자", r"C:\Users\사용자")
            ]
        );
        assert_eq!(c("/"), [("/", "/")]);
        assert_eq!(
            c("/home/me"),
            [("/", "/"), ("home", "/home"), ("me", "/home/me")]
        );
        assert_eq!(
            c(r"\\srv\share\x"),
            [(r"\\srv\share", r"\\srv\share\"), ("x", r"\\srv\share\x")]
        );
    }

    #[test]
    fn filesystem_roots() {
        for p in [r"C:\", "C:", "d:/", "/", r"\\srv\share", r"\\srv\share\"] {
            assert!(is_fs_root(p), "{p}");
        }
        for p in [r"C:\src", "/home", r"\\srv\share\x"] {
            assert!(!is_fs_root(p), "{p}");
        }
    }

    #[test]
    fn pick_target() {
        let entry = |p: &str| BrowseEntry {
            name: p.into(),
            path: p.into(),
            is_git_repo: false,
            is_file: false,
        };
        let mut f = PickRootForm {
            listing: Some(BrowseListing {
                path: String::new(),
                parent: None,
                is_git_repo: false,
                entries: vec![entry(r"C:\Users\me"), entry(r"C:\")],
                truncated: false,
            }),
            ..PickRootForm::default()
        };
        // Start list: nothing without a highlight; a drive is refused; home is fine.
        assert_eq!(f.target(), None);
        f.selected = Some(1);
        assert_eq!(f.target(), None);
        f.selected = Some(0);
        assert_eq!(f.target(), Some(r"C:\Users\me"));
        // A folder: the listed folder itself unless an entry is highlighted.
        f.listing = Some(BrowseListing {
            path: r"D:\repository".into(),
            parent: Some(r"D:\".into()),
            is_git_repo: false,
            entries: vec![entry(r"D:\repository\a")],
            truncated: false,
        });
        f.selected = None;
        assert_eq!(f.target(), Some(r"D:\repository"));
        f.selected = Some(0);
        assert_eq!(f.target(), Some(r"D:\repository\a"));
    }

    #[test]
    fn paths() {
        assert!(same_path("C:\\src\\Repo\\", "c:/src/repo"));
        assert!(!same_path("C:/src/a", "C:/src/b"));
    }
}

