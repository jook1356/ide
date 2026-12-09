//! Account integrations (`docs/agent-bridge.md`, "Account integration"): what they are given,
//! and keeping those that follow Meninx's folders current.

use meninx_agents::{AccountDir, AgentProvider, HookTargets, IntegrationStatus};

use super::UserCtx;

impl UserCtx {
    /// The hook targets with the folders an integration may trust: the data folder first
    /// (session folders, handoff files), then the registered repositories (their git dirs are
    /// added to sessions).
    pub(crate) fn integration_targets(&self) -> HookTargets {
        let mut t = self.bridge.hook_targets();
        t.trust_dirs.push(self.paths.root().to_path_buf());
        t.trust_dirs
            .extend(self.repos.lock().unwrap().list().iter().map(|r| r.path.clone()));
        t
    }

    /// After the registered repositories changed: installed integrations that follow Meninx's
    /// folders (no approval in the CLI) are brought up to date. One the user never installed
    /// (missing) is left alone. The provider's default login (no account) counts as one more.
    pub(crate) fn refresh_integrations(&self) {
        let targets = self.integration_targets();
        let accounts = self.accounts.lock().unwrap().list().to_vec();
        for p in self.providers.list() {
            let mine = accounts.iter().filter(|a| a.provider == p.id()).map(Some);
            for a in std::iter::once(None).chain(mine) {
                self.refresh_integration(&**p, a, &targets, "refresh");
            }
        }
    }

    /// Right before a session's agent starts: its account's integration, as in
    /// [`Self::refresh_integrations`]. A CLI that keeps its config in memory writes all of it back
    /// (Claude Code's `.claude.json`, seen 2026-12-09: a running session dropped the trust of a
    /// repository registered while it ran), so an entry written once may be gone by the next
    /// start; the agent reads it when it starts, so writing it again here keeps its start
    /// dialogs away.
    pub(crate) fn refresh_integration_for(&self, p: &dyn AgentProvider, acct: Option<&AccountDir>) {
        self.refresh_integration(p, acct, &self.integration_targets(), "launch refresh");
    }

    fn refresh_integration(&self, p: &dyn AgentProvider, a: Option<&AccountDir>, targets: &HookTargets, why: &str) {
        if !p.capabilities().integration || !p.integration_follows_folders() {
            return;
        }
        if p.integration_status(a, targets) != IntegrationStatus::Outdated {
            return;
        }
        let what = format!("{}/{}", p.id(), a.map_or(super::DEFAULT_LOGIN, |a| a.slug.as_str()));
        match p.integration_install(a, targets) {
            Ok(_) => self.audit("account.integration_install", &format!("{what} {why}")),
            Err(e) => tracing::warn!("account {what}: integration {why}: {e}"),
        }
    }
}
