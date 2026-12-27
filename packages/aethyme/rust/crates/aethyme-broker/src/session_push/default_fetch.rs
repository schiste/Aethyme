//! Fetching the default branch and recording that it was done.

use super::*;

impl Broker {
    /// Fetch exactly the default branch into its remote-tracking ref through
    /// the coordinated operation lane, on behalf of `session_id`.
    ///
    /// The fetch moves only that one remote-tracking ref, like every other
    /// remote read that moves a ref. `Err` carries a note saying why the
    /// caller is working from the last fetched copy; a failed fetch is never
    /// fatal to `push`, `start` or `sync`.
    ///
    /// Every outcome is recorded under [`default_branch_fetch_key`], so a
    /// `push` moments later can reuse a successful fetch and never a failed one.
    pub(crate) fn fetch_default_branch(
        &mut self,
        session_id: i64,
        default: &TrackedDefault,
        target: Option<&crate::ResolvedRemoteTarget>,
        main_root: &Path,
    ) -> Result<(), String> {
        let started_at_ms = crate::clock::epoch_ms();
        let fetched = self.run_default_branch_fetch(session_id, default, target, main_root);
        let record = match &fetched {
            Ok(()) => started_at_ms.to_string(),
            Err(_) => DEFAULT_BRANCH_FETCH_FAILED.to_string(),
        };
        crate::warn_unrecorded(
            "record the default-branch fetch time",
            self.store()
                .meta_set(&default_branch_fetch_key(&default.tracking_ref), &record),
        );
        fetched
    }

    /// Record that the tracking ref was proven current at `proven_at_ms`, as
    /// a fetch started then would have: see [`record_after_unmoved_proof`].
    pub(crate) fn record_default_branch_unmoved(
        &mut self,
        default: &TrackedDefault,
        proven_at_ms: i64,
    ) {
        let key = default_branch_fetch_key(&default.tracking_ref);
        let recorded = self.store_ref().meta_get(&key).ok().flatten();
        if let Some(record) = record_after_unmoved_proof(recorded.as_deref(), proven_at_ms) {
            crate::warn_unrecorded(
                "record the default-branch proof time",
                self.store().meta_set(&key, &record),
            );
        }
    }

    /// How old the last recorded default-branch fetch is, when `push` may
    /// compare against the tracking ref it left instead of fetching again.
    pub(crate) fn reusable_default_branch_fetch_age_ms(
        &self,
        default: &TrackedDefault,
    ) -> Option<i64> {
        if !push_fetch_reuse_enabled() {
            return None;
        }
        let recorded = self
            .store_ref()
            .meta_get(&default_branch_fetch_key(&default.tracking_ref))
            .ok()
            .flatten();
        let age_ms = reusable_fetch_age_ms(
            recorded.as_deref(),
            crate::clock::epoch_ms(),
            PUSH_FETCH_REUSE_WINDOW_MS,
        )?;
        self.repo_handle().resolve_ref(&default.tracking_ref)?;
        Some(age_ms)
    }

    fn run_default_branch_fetch(
        &mut self,
        session_id: i64,
        default: &TrackedDefault,
        target: Option<&crate::ResolvedRemoteTarget>,
        main_root: &Path,
    ) -> Result<(), String> {
        let _span = crate::phase_telemetry::span("default_branch_fetch");
        let target = match target {
            Some(target) => target.clone(),
            None => self
                .repo_handle()
                .resolve_remote_target(&default.remote, None)
                .map_err(|error| {
                    format!(
                        "remote {:?} cannot be resolved ({error}); used the last fetched copy",
                        default.remote
                    )
                })?,
        };
        let args = default_branch_fetch_args(default);
        let request = CoordinatedCommand {
            session_id,
            provider: OperationProvider::Git,
            repository: None,
            resolved_target: Some(target),
            scope: Some(format!("ref:{}", default.tracking_ref)),
            declared_effect: None,
            destructive_confirmed: false,
            cross_session: None,
            ref_write_acknowledged: false,
            authorization_reason: Some(
                "refresh the default branch to compare a session with it".into(),
            ),
            args,
        };
        let wait = fetch_operation_wait();
        // Git also fetches for a colocated JJ repository, which imports the
        // moved ref on its next command. `jj git fetch` exits 0 when the
        // remote no longer has the branch and deletes the tracking ref, the
        // "last fetched copy" every failure below falls back to.
        let fetch = self.run_coordinated_operation_at_with_wait(request, main_root, wait);
        match fetch {
            Ok(fetch) if fetch.ok() => {
                crate::environments::prebuild::nudge_after_fetch(main_root);
                Ok(())
            }
            Ok(fetch) => Err(format!(
                "fetching {} failed (operation {}); used the last fetched copy",
                default.tracking_ref, fetch.operation.id
            )),
            Err(error) => Err(format!(
                "fetching {} failed ({error}); used the last fetched copy",
                default.tracking_ref
            )),
        }
    }
}
