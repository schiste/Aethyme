//! Pushing rescue refs and verifying them on the remote.

use super::*;

impl Broker {
    /// Push `commit` to its rescue ref and read it back from the remote.
    pub(super) fn push_and_verify_rescue(
        &mut self,
        session: &Session,
        commit: &str,
        wait_secs: u64,
    ) -> Result<RescuedRef, Failure> {
        let (primary, suffixed) =
            rescue_ref_names(session.id, commit).ok_or(Failure::PushFailed)?;
        let remote = RESCUE_REMOTE;
        if !self
            .repo_handle()
            .remotes()
            .unwrap_or_default()
            .iter()
            .any(|name| name == remote)
        {
            return Err(Failure::NoOrigin);
        }
        let target = self
            .repo_handle()
            .resolve_remote_target(remote, None)
            .map_err(|_| Failure::TargetUnresolved)?;
        let (reference, present) = {
            let _span = crate::phase_telemetry::span("session_rescue_verify_before");
            let observed = self.remote_rescue_tips(remote, &[primary.clone(), suffixed.clone()])?;
            let at = |name: &str| observed.get(name).cloned().flatten();
            match at(&primary) {
                None => (primary, false),
                Some(tip) if tip.eq_ignore_ascii_case(commit) => (primary, true),
                Some(_) => match at(&suffixed) {
                    None => (suffixed, false),
                    Some(tip) if tip.eq_ignore_ascii_case(commit) => (suffixed, true),
                    Some(_) => return Err(Failure::RefConflict),
                },
            }
        };
        if !present {
            self.push_rescue_ref(session, &target, commit, &reference, wait_secs)?;
        }
        let _span = crate::phase_telemetry::span("session_rescue_verify");
        let observed = self.remote_rescue_tips(remote, std::slice::from_ref(&reference))?;
        match observed.get(&reference).cloned().flatten() {
            Some(tip) if tip.eq_ignore_ascii_case(commit) => Ok(RescuedRef {
                remote: remote.to_string(),
                reference,
                commit: commit.to_ascii_lowercase(),
            }),
            _ => Err(Failure::NotVerified),
        }
    }

    fn remote_rescue_tips(
        &self,
        remote: &str,
        references: &[String],
    ) -> Result<std::collections::BTreeMap<String, Option<String>>, Failure> {
        debug_assert!(
            references
                .iter()
                .all(|reference| reference.starts_with(RESCUE_REF_PREFIX))
        );
        self.repo_handle()
            .remote_ref_oids(remote, references)
            .map_err(|_| Failure::RemoteAsk)
    }

    /// The coordinated, non-force create of one rescue ref.
    fn push_rescue_ref(
        &mut self,
        session: &Session,
        target: &crate::ResolvedRemoteTarget,
        commit: &str,
        reference: &str,
        wait_secs: u64,
    ) -> Result<(), Failure> {
        // The one place a rescue writes: the destination must be a rescue ref.
        if !reference.starts_with(RESCUE_REF_PREFIX) || reference.contains("refs/heads/") {
            return Err(Failure::PushFailed);
        }
        let _span = crate::phase_telemetry::span("session_rescue_push");
        // From the session's own checkout, so a hook that looks at the working
        // tree judges the session's commit; its checkout missing, from the
        // primary checkout (the objects are shared).
        let session_checkout = std::path::PathBuf::from(&session.worktree_path);
        let cwd = if session_checkout.is_dir() {
            session_checkout
        } else {
            self.main_root().to_path_buf()
        };
        let report = self.run_coordinated_operation_at_with_wait(
            CoordinatedCommand {
                session_id: session.id,
                provider: OperationProvider::Git,
                repository: None,
                resolved_target: Some(target.clone()),
                // The broker derives the reserved `session-rescue:` scope
                // from this exact command line; it cannot be declared.
                scope: None,
                declared_effect: Some(OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(AUTHORIZATION.to_string()),
                args: vec![
                    "push".into(),
                    target.remote_name.clone(),
                    format!("{commit}:{reference}"),
                ],
            },
            &cwd,
            QueueWait::Seconds(wait_secs),
        );
        match report {
            Ok(report) if report.ok() => {
                crate::phase_telemetry::add("session_rescue_pushed", Duration::ZERO);
                Ok(())
            }
            Ok(report) if report.operation.status == crate::OperationStatus::OutcomeUnknown => {
                Err(Failure::PushUnknown)
            }
            Ok(report) => {
                // Read from the coordinator's own outcome, not from stderr: a
                // pre-push hook that ended the push (Git's trace shows the
                // hook failed) journals that no ref update was sent. Network,
                // authentication and timeout failures never carry it.
                let refused = report
                    .operation
                    .details_json
                    .as_deref()
                    .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
                    .is_some_and(|details| {
                        details.get("failure_class").is_none()
                            && details["push_reconciliation"]["evidence"]["remote_write_contact"]
                                .as_str()
                                == Some("not_contacted")
                    });
                if refused {
                    Err(Failure::HookRefused)
                } else {
                    Err(Failure::PushFailed)
                }
            }
            // A hook the broker ran ahead of the push (`hooks_outside_lock`)
            // refused it before it was journaled as a push.
            Err(error) if error.to_string().contains("pre-push hook refused") => {
                Err(Failure::HookRefused)
            }
            Err(_) => Err(Failure::PushFailed),
        }
    }
}
