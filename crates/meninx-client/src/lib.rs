//! Client side of the protocol: connects to an `meninx-server` through a [`Transport`], offers
//! typed async RPC methods, a merged event stream (connection state, notifications, terminal
//! output) and reconnects automatically, re-attaching terminals from the last offset the app
//! received so output is delivered exactly once.
//!
//! ```no_run
//! # async fn demo() -> Result<(), meninx_proto::ProtoError> {
//! use meninx_client::{Client, ClientEvent, ClientOptions, LocalChild};
//! let transport = LocalChild::find().expect("meninx-server binary");
//! let client = Client::connect(transport, ClientOptions::default()).await?;
//! let mut events = client.events().expect("first call");
//! let sessions = client.sessions().await?;
//! client.attach(&sessions[0].id, None).await?;
//! client.write(&sessions[0].id, b"echo hi\r".to_vec()).await?;
//! while let Some(ev) = events.next().await {
//!     if let ClientEvent::Term(chunk) = ev { /* feed chunk.bytes to the terminal model */ }
//! }
//! # Ok(()) }
//! ```

pub mod askpass;
pub mod browser_proxy;
mod client;
pub mod remote_install;
pub mod transport;

pub use client::{Client, ClientEvent, ClientEvents, ClientOptions, SearchEvent, SearchStream, UTermOpen};
pub use meninx_proto::{
    AccountInfo, AccountState, BaseRuleInfo, BotHookChange, BotHookChangeKind, BotHookInfo, BotHookState, BotInfo, BotSignalsInfo, BotWritePolicy, ChildAgent, HandoffMethod, HandoffPhase, HandoffResult, HandoffStatus, BaseRulePreview, ConfigurationChange, ConfigurationInfo, IntegrationAction,
    IntegrationInfo, IntegrationState, McpServerInfo, ModeCaps, ProviderCaps, RendererCandidate, RendererInfo, RendererInstallResult, RendererSource, SkillInfo,
    ProviderDetection, ProviderInfo, AutoAnswerInfo, RepoFailureInfo, RepoInfo, SessionKind, SessionMode,
    SessionRepo, Support, TokenUsageInfo, UsageInfo, UsageProblemInfo, UsageWindowInfo, WorkMode, WorkPath, RemoteTarget, TargetKind,
    ViaDetection, ViaEntry, ViaRootInfo, ViaRunner, ViaRuntime, ViaTarget,
    AGENT_TOOL_OPEN_FILE, UiEntry, UiState, UiTab, UiTabKind,
};
pub use meninx_proto::{
    AheadBehind, Attached, BrowseEntry, BrowseListing, ByteRange, ChangeKind, CommitInfo,
    DefResult, DefTarget, DiffAgainst, DiffFile, DiffHunk, DiffLine, EntryKind, FileContent,
    FileMatch, FsEntry, PathMatch, PathMatches, FsStat, FsTransfer, DownloadFailed, DownloadItem, DownloadList, GIT_LOG_PAGE, GIT_UNPUSHED_MAX, GitChange, GitLog, GitRev, GitStatus, LineKind, NewSession, Notify,
    ProtoError, SearchMatch, SearchSummary, SessionInfo, SessionState, TermChunk, TextEncoding, ScriptGroup, ScriptItem, UserTerm, PortInfo, ShellInfo, Elevation,
    TextSearch, UserInfo, Welcome, AGENT_TOOL_SESSION, AGENT_TOOL_SHOW_MESSAGE, AGENT_TOOL_WIDGET, AGENT_TOOL_CANVAS, APPROVAL_REQUEST, ApprovalInfo, WidgetDataOp, WidgetInfo, AgentActivity, MergeResult, RepoMerge, BranchBadge, BranchState, Landed, RepoBranch,
};
// --- local git actions (Changes / History footer)
pub use meninx_proto::git_actions::{
    BranchCheckout, BranchCommit, BranchRefreshCheck, BranchRefreshInfo, BranchRefreshOptions,
    BranchRefreshResult, CommitAction, GitBranches, LocalBranch, PullMode, PushExpected,
    RefreshConflict, RemoteBranch, RemoteFetchStatus, STASH_TAG, StashAction, StashActionResult,
    StashEntry, StatusEntry, SwitchMode, SyncStatus,
};
// --- pull requests and agent prompts
pub use meninx_proto::pr::{
    CommitPrPreview, CommitPrTextOptions, DriftCommit, LeftoverMatch, MERGE_MAX_WAIT_SECS,
    MERGE_POLL_SECS, MergeBlocker, MergeStep, MergeStop, PendingWork, PrCheck, PrCheckState,
    PrClosed, PrCommit, PrDrift, PrExclusions, PrGate, PrLeftover, PrLeftoverFile, PrMergeMethod,
    PrMerged, PrRecheckChange, PrResultKind, PrState, PrStatus, PrTargets, PrWorkFile,
    PullRequestResult, UNEXPLAINED_BLOCK_SECS, UnmergedWork, choose_pr_target, drift_change,
    effective_exclusions, merge_after_create_step, merge_blocker,
};
pub use transport::{
    AsyncIo, ConnectFuture, Connection, Exec, LocalChild, Memory, Remote, RemoteExec, SERVER_BIN_ENV,
    Ssh, Switchable, Transport,
};

/// iced adapter (feature `iced`).
#[cfg(feature = "iced")]
pub mod iced_support {
    use std::hash::{Hash, Hasher};

    use crate::{Client, ClientEvent};

    struct Key(Client);

    impl Hash for Key {
        fn hash<H: Hasher>(&self, state: &mut H) {
            "meninx-client".hash(state);
            self.0.id().hash(state);
        }
    }

    /// All events of `client` (connected/disconnected, notifications, terminal chunks) as an
    /// iced subscription. One per client; the event receiver is returned to the client when
    /// the subscription ends, so it can be re-created.
    pub fn subscription(client: &Client) -> iced::Subscription<ClientEvent> {
        iced::Subscription::run_with(Key(client.clone()), |key| {
            futures::stream::unfold(key.0.events(), |events| async move {
                let mut events = events?;
                let e = events.next().await?;
                Some((e, Some(events)))
            })
        })
    }
}
