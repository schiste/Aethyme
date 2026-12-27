//! Names of readiness states and operating modes.

use super::*;

impl ReadinessState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Limited => "limited",
            Self::NotReady => "not_ready",
            Self::Unknown => "unknown",
            Self::NotApplicable => "not_applicable",
        }
    }

    pub(super) fn human_label(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Limited => "limited",
            Self::NotReady => "not ready",
            Self::Unknown => "unknown",
            Self::NotApplicable => "not applicable",
        }
    }
}

impl RepositoryOperatingMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Undeployed => "undeployed",
            Self::ConflictOnly => "conflict_only",
            Self::AgentReady => "agent_ready",
            Self::ParallelReady => "parallel_ready",
            Self::Invalid => "invalid",
        }
    }

    pub fn parse_requirement(value: &str) -> Option<Self> {
        match value {
            "conflict-only" | "conflict_only" => Some(Self::ConflictOnly),
            "agent-ready" | "agent_ready" => Some(Self::AgentReady),
            "parallel-ready" | "parallel_ready" => Some(Self::ParallelReady),
            _ => None,
        }
    }
}
