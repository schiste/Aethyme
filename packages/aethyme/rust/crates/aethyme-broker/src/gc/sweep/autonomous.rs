//! The entry points of an autonomous sweep.

use super::*;

impl Broker {
    pub(in super::super) fn sweep_artifacts_autonomously(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> Result<ArtifactSweepOutcome, BrokerOpError> {
        self.sweep_artifacts_autonomously_with_progress(policy, scope)
            .map(|(outcome, _)| outcome)
    }

    pub(in super::super) fn sweep_artifacts_autonomously_with_progress(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadline(policy, scope, None)
    }

    pub(in super::super) fn sweep_artifacts_autonomously_with_deadline(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        deadline_override: Option<Instant>,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        let discovery_entry_budget = artifact_sweep_discovery_entry_budget(self.main_root());
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            deadline_override,
            deadline_override,
            deadline_override,
            discovery_entry_budget,
        )
    }
}
