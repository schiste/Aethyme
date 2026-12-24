//! The preparation status of a session.

use super::*;

impl Broker {
    pub fn preparation_status(&self, session_id: i64) -> Result<PreparationStatus, BrokerOpError> {
        let _span = crate::phase_telemetry::span("preparation_status");
        let session = self.store_ref().session(session_id)?;
        let root = Path::new(&session.worktree_path);
        let config = match load_config(root) {
            Ok(None) => {
                // "Not configured" is only benign when nothing depends on the
                // worktree being prepared. When the repository declares gate
                // commands, a fresh worktree may not be able to run them, and
                // reporting a bare `next_action: null` reads as "nothing to do
                // here" right up until the gate fails at push time.
                let gate_count = crate::gates::load_gates(self.main_root())
                    .map(|gates| gates.len())
                    .unwrap_or(0);
                let absent = self.dependency_paths_absent_from_worktree(root);
                let (reason, next_action) = if gate_count == 0 {
                    (
                        "repository declares no dependency preparation".to_string(),
                        None,
                    )
                } else {
                    let mut reason = format!(
                        "repository declares no dependency preparation but declares {gate_count} \
                         gate command(s); this worktree is not guaranteed to satisfy them"
                    );
                    if !absent.is_empty() {
                        reason.push_str(&format!(
                            "; ignored path(s) present in the primary checkout and absent here: {}",
                            absent.join(", ")
                        ));
                    }
                    (
                        reason,
                        Some(
                            "declare preparation in .aethyme/prepare.toml, or run the \
                             repository's own setup in this worktree before gating"
                                .to_string(),
                        ),
                    )
                };
                return Ok(PreparationStatus {
                    schema_version: PREPARATION_SCHEMA_VERSION,
                    session_id,
                    state: PreparationState::NotConfigured,
                    expected_digest: None,
                    recorded_digest: None,
                    source_digest: None,
                    recorded_source_digest: None,
                    missing_outputs: absent,
                    hook_required: false,
                    reason,
                    next_action,
                    authorized_by_policy: false,
                    current_operation: None,
                    waiting_on: None,
                    shared_cache_background_measurement: None,
                    package_store: None,
                    runtimes: Vec::new(),
                    retry_after_seconds: None,
                });
            }
            Ok(Some(config)) => config,
            Err(error) => {
                return Ok(invalid_status_for(session_id, &error));
            }
        };
        self.preparation_status_for_config(session_id, root, &config, None)
    }
}
