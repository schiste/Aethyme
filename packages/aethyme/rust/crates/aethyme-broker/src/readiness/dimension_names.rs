//! Names of modes and dimensions.

use super::*;

impl RepositoryReadinessMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Canonical => "canonical",
            Self::LocalOnly => "local_only",
            Self::Absent => "absent",
        }
    }
}

impl ReadinessDimensionId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RepositoryDeployment => "repository-deployment",
            Self::Coordination => "coordination",
            Self::AgentContext => "agent-context",
            Self::Validation => "validation",
            Self::ParallelExecution => "parallel-execution",
            Self::GraphAvailability => "graph-availability",
            Self::UpgradeCompatibility => "upgrade-compatibility",
        }
    }

    pub(super) fn human_label(self) -> &'static str {
        match self {
            Self::RepositoryDeployment => "Repository deployment",
            Self::Coordination => "Coordination",
            Self::AgentContext => "Agent context",
            Self::Validation => "Validation",
            Self::ParallelExecution => "Parallel execution",
            Self::GraphAvailability => "Graph",
            Self::UpgradeCompatibility => "Upgrade compatibility",
        }
    }
}
