//! The status for a configuration.

use super::*;

impl Broker {
    /// `probed` carries runtime probes a preparation has just run and its
    /// nonce for unverified ones; without them (every status read) each
    /// runtime is keyed on the output cached for its exact executable.
    pub(super) fn preparation_status_for_config(
        &self,
        session_id: i64,
        root: &Path,
        config: &PreparationConfig,
        probed: Option<(&[package_store::RuntimeIdentity], &str)>,
    ) -> Result<PreparationStatus, BrokerOpError> {
        let hook_required = config.steps.iter().any(|step| step.required_for_hooks);
        let digest_span = crate::phase_telemetry::span("preparation_source_digest");
        let digest = match probed {
            Some((probes, nonce)) => preparation_source_digest_with(
                root,
                config,
                session_id,
                None,
                RuntimeKeys::Probed { probes, nonce },
            ),
            None => preparation_source_digest(root, config, session_id),
        };
        drop(digest_span);
        let source_digest = match digest {
            Ok(digest) => digest,
            Err(error) => return Ok(invalid_status_for(session_id, &error)),
        };
        let missing_outputs = {
            let _span = crate::phase_telemetry::span("preparation_missing_outputs");
            missing_outputs(root, config)?
        };
        let record = {
            let _span = crate::phase_telemetry::span("preparation_record_read");
            self.read_preparation_record(session_id)?
        };
        let package_store = record
            .as_ref()
            .and_then(|record| record.package_store.clone());
        let recorded_runtimes = record
            .as_ref()
            .map(|record| record.runtimes.clone())
            .unwrap_or_default();
        let running = record
            .as_ref()
            .and_then(|record| self.in_progress_record_state(record));
        let (state, reason, recorded_digest, recorded_source_digest) = match record {
            None => (
                PreparationState::Required,
                "declared dependencies have not been prepared for this session".into(),
                None,
                None,
            ),
            Some(record) if running == Some(PreparationState::Interrupted) => (
                PreparationState::Interrupted,
                format!(
                    "a prior preparation was interrupted: its host lease {} generation {} \
                     is released, so no preparer holds it; prepare again",
                    record.host_lease_id.as_deref().unwrap_or("none"),
                    record.host_lease_generation.unwrap_or(0)
                ),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if running == Some(PreparationState::InProgress) => (
                PreparationState::InProgress,
                format!(
                    "preparation may still be running under host lease {} generation {}. Wait and recheck status before retrying",
                    record.host_lease_id.as_deref().unwrap_or("none"),
                    record.host_lease_generation.unwrap_or(0)
                ),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if record.state == PreparationState::Failed => (
                PreparationState::Failed,
                format!(
                    "step {:?} failed with exit {:?}",
                    record.failed_step.as_deref().unwrap_or("unknown"),
                    record.exit_code
                ),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if record.source_digest != source_digest => (
                PreparationState::Stale,
                {
                    let observed;
                    let (current, from_probe) = match probed {
                        Some((probes, _)) => (probes, true),
                        None => {
                            let _span =
                                crate::phase_telemetry::span("preparation_runtime_identities");
                            observed = runtime_identities(root, config);
                            (observed.as_slice(), false)
                        }
                    };
                    runtime_stale_reason(&record.runtimes, current, from_probe).unwrap_or_else(
                        || "configuration, inputs, platform, or architecture changed".into(),
                    )
                },
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if !missing_outputs.is_empty() => (
                PreparationState::Stale,
                "one or more declared outputs are missing".into(),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) if {
                let _span = crate::phase_telemetry::span("preparation_stripped_since_prepared");
                stripped_since_prepared(self.main_root(), session_id)
            } => (
                PreparationState::Stale,
                "regenerable directories were stripped while the session was idle; prepare again"
                    .into(),
                Some(record.digest),
                Some(record.source_digest),
            ),
            Some(record) => {
                // Prepared again: the idle strip's notice has done its job.
                clear_idle_strip_notice(root);
                (
                    PreparationState::Current,
                    "declared dependencies match the prepared-state digest".into(),
                    Some(record.digest),
                    Some(record.source_digest),
                )
            }
        };
        let expected_digest = Some(hash_text(&source_digest));
        let current_operation = (state != PreparationState::Current)
            .then(|| self.preparation_cache_activity(session_id))
            .flatten();
        let waiting_on = current_operation
            .as_ref()
            .and_then(|activity| self.preparation_cache_waiting_on(activity));
        let retry_after_seconds =
            outcome_recovery::status_retry_after_seconds(state, waiting_on.is_some());
        Ok(PreparationStatus {
            schema_version: PREPARATION_SCHEMA_VERSION,
            session_id,
            state,
            expected_digest,
            recorded_digest,
            source_digest: Some(source_digest),
            recorded_source_digest,
            missing_outputs,
            hook_required,
            reason,
            next_action: match state {
                PreparationState::Current => None,
                PreparationState::InProgress => Some(format!(
                    "aethyme broker submit prepare status --session {session_id} --json"
                )),
                _ => Some(format!(
                    "aethyme broker submit prepare --session {session_id}"
                )),
            },
            authorized_by_policy: state != PreparationState::Current
                && crate::session_guidance::standing_authorizations(self.main_root())
                    .prepare_session_worktrees,
            current_operation,
            waiting_on,
            shared_cache_background_measurement: config
                .steps
                .iter()
                .any(|step| step.cache == PreparationCachePolicy::RepositoryShared)
                .then(|| self.shared_cache_measurement_status())
                .flatten(),
            package_store,
            runtimes: recorded_runtimes,
            retry_after_seconds,
        })
    }
}
