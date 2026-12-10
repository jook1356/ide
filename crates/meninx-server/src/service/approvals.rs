//! Approvals (`docs/approvals.md`): the daemon checks the user's grants before it carries out
//! what agents may only do with the user's consent, and asks the apps when none is kept.

use std::sync::Arc;
use std::time::Duration;

use meninx_core::approval::Answer;
use meninx_proto::{APPROVAL_REQUEST, ApprovalInfo, ProtoError, Response};

use super::UserCtx;

/// Capabilities asked for (`docs/approvals.md`).
pub(crate) const CAP_STEER: &str = "session.steer";
pub(crate) const CAP_INTERRUPT: &str = "session.interrupt";
pub(crate) const CAP_GROUP: &str = "session.group";
/// An agent adds original repositories or folders to its own session (`docs/work-targets.md`).
pub(crate) const CAP_TARGETS: &str = "session.targets";
/// A renderer's pages call the tools it lists (`docs/canvas-renderers.md`).
pub(crate) const CAP_RENDERER: &str = "renderer.tools";

impl UserCtx {
    /// A target's name: a session's title; a site (browser control) names itself.
    fn title_of(&self, session: &str) -> String {
        match self.resolve_session(session) {
            Ok(s) => s.title,
            // A terminal (`terminal.input`, id `<session>:t<n>`), else a site (browser control).
            Err(_) => self
                .uterm_label(session)
                .or_else(|| session.contains(':').then(|| session.to_owned()))
                .unwrap_or_default(),
        }
    }

    /// What a grant's target is called: a session's title, or the folder itself with the
    /// action a folder grant is for (`D:/repo · git push`).
    fn target_title(&self, capability: &str, target: &str, action: &str) -> String {
        if capability == super::write_guard::CAP_WRITE {
            if action.is_empty() { target.to_owned() } else { format!("{target} · {action}") }
        } else if capability == super::remote_tools::CAP_REMOTE_VIA {
            // `<host> · <prefix>` (`docs/via.md`).
            target.to_owned()
        } else if capability == super::via_roots::CAP_EXPLORER_VIA {
            // `<where> · <prefix> · <folder>` (`docs/via.md`).
            format!("{target} · {action}")
        } else if capability == CAP_RENDERER {
            // A renderer of the requester's profile, allowed for one version of its files.
            format!("{target} · {action}")
        } else {
            self.title_of(target)
        }
    }

    /// May `requester` do `capability` to `target`? A kept grant answers at once; otherwise
    /// the user is asked in the app (`detail`: what exactly, shown in the question). `Err`:
    /// why not, for the agent.
    pub(crate) async fn approve(
        self: &Arc<Self>,
        requester: &str,
        capability: &str,
        target: &str,
        detail: &str,
    ) -> Result<(), String> {
        self.approve_action(requester, capability, target, "", detail).await
    }

    /// [`UserCtx::approve`] for one kind of `action` on `target` (folder writes: `file`,
    /// `git push`, ...; `docs/write-guard.md`): the answer is kept for that action only.
    pub(crate) async fn approve_action(
        self: &Arc<Self>,
        requester: &str,
        capability: &str,
        target: &str,
        action: &str,
        detail: &str,
    ) -> Result<(), String> {
        if self.grants.lock().unwrap().allows_action(capability, requester, target, action) {
            return Ok(());
        }
        let args = serde_json::json!({
            "capability": capability,
            "requester": requester,
            "requester_title": self.title_of(requester),
            "target": target,
            "target_title": self.target_title(capability, target, action),
            "detail": detail,
        });
        self.signal_push(
            requester,
            meninx_core::signal::Event::ApprovalAsked,
            format!("{capability} on {}", self.target_title(capability, target, action)),
        );
        let answer = self
            .ask_approval(requester, args, &format!("{capability} {requester} -> {target} {action}"))
            .await?;
        self.grants
            .lock()
            .unwrap()
            .record_action(&self.paths, capability, requester, target, action, answer)
            .map_err(|e| format!("could not keep the approval: {e}"))?;
        Ok(())
    }

    /// Ask the apps (`args`: the question, `docs/approvals.md` "Asking"; `session`: whose
    /// question it is) and audit the answer (`what`: the line for the audit). `Err`: why not,
    /// for the caller.
    async fn ask_approval(self: &Arc<Self>, session: &str, args: serde_json::Value, what: &str) -> Result<Answer, String> {
        // A bot that watches the asking session hears that the user is needed.
        self.signal_asking(session, true);
        let r = crate::bridge::ask_app_within(
            &self.bridge,
            session,
            APPROVAL_REQUEST,
            args.to_string(),
            || self.subscriber_count() > 0,
            |n| self.notify(n),
            self.ask_wait(),
        )
        .await;
        self.signal_asking(session, false);
        let answer = if r.is_error { None } else { Answer::parse(&r.text) };
        // Why not: the user refused, nobody answered in time, no window (the audit tells them
        // apart).
        let why = match answer {
            Some(a) => a.as_str(),
            None => match r.text.as_str() {
                crate::bridge::TIMED_OUT => "timed out",
                crate::bridge::NO_WINDOW => "no window",
                crate::bridge::GONE => "window closed",
                _ => "refused",
            },
        };
        self.audit("approval", &format!("{what}: {why}"));
        answer.ok_or_else(|| {
            format!(
                "the user did not allow it ({}): do not retry or work around it; tell the user in your reply what was not allowed and ask them",
                if r.text.is_empty() { "refused" } else { r.text.as_str() }
            )
        })
    }

    /// May the pages of renderer `r` of profile `profile` (shown in `session`) call the tools
    /// it lists, as its files are now (`fp`)? One grant per renderer, for that version of its
    /// files: `(renderer.tools, profile:<profile>, <renderer>, <short fingerprint>)`, whichever
    /// session shows it (`docs/canvas-renderers.md`). `detail`: what the user is shown.
    pub(crate) async fn approve_renderer(
        self: &Arc<Self>,
        session: &str,
        profile: &str,
        r: &meninx_core::renderer::Renderer,
        fp: &meninx_core::renderer::Fingerprint,
        detail: &str,
    ) -> Result<(), String> {
        let requester = format!("profile:{profile}");
        if self.grants.lock().unwrap().allows_action(CAP_RENDERER, &requester, &r.id, fp.short()) {
            return Ok(());
        }
        let key = format!("{profile}/{}", r.id);
        let args = serde_json::json!({
            "capability": CAP_RENDERER,
            "requester": session,
            "requester_title": self.title_of(session),
            "target": key,
            "target_title": format!("{} ({key})", r.manifest.name),
            "detail": detail,
        });
        self.signal_push(
            session,
            meninx_core::signal::Event::ApprovalAsked,
            format!("{CAP_RENDERER} on {} ({key})", r.manifest.name),
        );
        let answer = self
            .ask_approval(session, args, &format!("{CAP_RENDERER} {session} -> {key} {}", fp.short()))
            .await?;
        let mut g = self.grants.lock().unwrap();
        g.record_action(&self.paths, CAP_RENDERER, &requester, &r.id, fp.short(), answer)
            .and_then(|()| g.forget_other_actions(&self.paths, CAP_RENDERER, &requester, &r.id, fp.short()))
            .and_then(|()| meninx_core::renderer::set_approved(&self.paths, &key, fp))
            .map_err(|e| format!("could not keep the approval: {e}"))
    }

    /// How long a question to the user waits (`None`: until answered), as the user chose
    /// (Settings -> 권한).
    pub(crate) fn ask_wait(&self) -> Option<Duration> {
        self.grants.lock().unwrap().wait().map(Duration::from_secs)
    }

    /// `approval.set_wait`.
    pub(crate) fn approval_set_wait(&self, secs: Option<u64>) -> Result<Response, ProtoError> {
        self.grants
            .lock()
            .unwrap()
            .set_wait(&self.paths, secs)
            .map_err(|e| super::core_error(&e))?;
        let shown = secs.map_or("none".to_owned(), |s| s.to_string());
        self.audit("approval.set_wait", &shown);
        Ok(Response::Unit)
    }

    /// `approval.list`.
    pub(crate) fn approval_list(&self) -> Response {
        let list = self.grants.lock().unwrap().list().to_vec();
        Response::Approvals(
            list.into_iter()
                .map(|g| ApprovalInfo {
                    requester_title: self.title_of(&g.requester),
                    target_title: self.target_title(&g.capability, &g.target, &g.action),
                    id: g.id,
                    capability: g.capability,
                    requester: g.requester,
                    target: g.target,
                    always: g.always,
                    created: g.created,
                })
                .collect(),
        )
    }

    /// `approval.revoke`.
    pub(crate) fn approval_revoke(&self, id: &str) -> Result<Response, ProtoError> {
        let gone = self
            .grants
            .lock()
            .unwrap()
            .revoke(&self.paths, id)
            .map_err(|e| super::core_error(&e))?;
        if !gone {
            return Err(ProtoError::new("approval-not-found").arg("id", id));
        }
        self.audit("approval.revoke", id);
        Ok(Response::Unit)
    }

    /// A session was deleted: grants it asked for or that act on it go.
    pub(crate) fn approvals_forget_session(&self, session: &str) {
        let _ = self.grants.lock().unwrap().forget_session(&self.paths, session);
    }

    /// A target went or is new (a user terminal): its grants go.
    pub(crate) fn approvals_forget_target(&self, target: &str) {
        let _ = self.grants.lock().unwrap().forget_target(&self.paths, target);
    }
}
