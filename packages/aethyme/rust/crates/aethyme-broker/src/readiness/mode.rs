//! Classifying the operating mode.

use super::*;

pub(super) fn classify_operating_mode(
    repository_mode: RepositoryReadinessMode,
    dimensions: &[ReadinessDimension],
) -> RepositoryOperatingMode {
    let state = |id| {
        dimensions
            .iter()
            .find(|dimension| dimension.id == id)
            .map(|dimension| dimension.state)
            .unwrap_or(ReadinessState::Unknown)
    };
    if repository_mode == RepositoryReadinessMode::Absent {
        return if state(ReadinessDimensionId::Coordination) == ReadinessState::Ready {
            RepositoryOperatingMode::ConflictOnly
        } else {
            RepositoryOperatingMode::Undeployed
        };
    }
    if matches!(
        state(ReadinessDimensionId::RepositoryDeployment),
        ReadinessState::NotReady
    ) || matches!(
        state(ReadinessDimensionId::UpgradeCompatibility),
        ReadinessState::NotReady
    ) {
        return RepositoryOperatingMode::Invalid;
    }
    let agent_ready = state(ReadinessDimensionId::AgentContext) == ReadinessState::Ready
        && state(ReadinessDimensionId::Validation) == ReadinessState::Ready;
    let parallel_ready = agent_ready
        && state(ReadinessDimensionId::Coordination) == ReadinessState::Ready
        && state(ReadinessDimensionId::ParallelExecution) == ReadinessState::Ready;
    if parallel_ready {
        RepositoryOperatingMode::ParallelReady
    } else if agent_ready {
        RepositoryOperatingMode::AgentReady
    } else {
        RepositoryOperatingMode::ConflictOnly
    }
}

pub(super) fn operating_mode_rank(mode: RepositoryOperatingMode) -> u8 {
    match mode {
        RepositoryOperatingMode::Undeployed | RepositoryOperatingMode::Invalid => 0,
        RepositoryOperatingMode::ConflictOnly => 1,
        RepositoryOperatingMode::AgentReady => 2,
        RepositoryOperatingMode::ParallelReady => 3,
    }
}
