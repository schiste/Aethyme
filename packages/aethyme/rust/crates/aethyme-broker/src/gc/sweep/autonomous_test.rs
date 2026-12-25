//! Entry points tests use to set deadlines.

use super::*;

impl Broker {
    #[cfg(test)]
    pub(in super::super) fn sweep_artifacts_autonomously_with_test_deadlines(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        discovery_deadline: Instant,
        removal_deadline: Instant,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            Some(discovery_deadline),
            Some(removal_deadline),
            None,
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
    }

    #[cfg(test)]
    pub(in super::super) fn sweep_artifacts_autonomously_with_test_lane_deadlines(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        discovery_deadline: Instant,
        removal_deadline: Instant,
        checkout_cleanup_deadline: Instant,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            Some(discovery_deadline),
            Some(removal_deadline),
            Some(checkout_cleanup_deadline),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
    }

    #[cfg(test)]
    pub(in super::super) fn sweep_artifacts_autonomously_with_test_discovery_budget(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        entry_budget: usize,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            None,
            None,
            None,
            entry_budget,
        )
    }
}
