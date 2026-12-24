//! The vocabulary of compatibility decisions.

use super::*;

/// Compatibility of an enrolled repository's deployment artifacts with this
/// binary. This is deliberately separate from broker-storage compatibility:
/// repository upgrades rewrite tracked policy/configuration, while the broker
/// database has its own migration contract.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryCompatibility {
    Current,
    UpgradeRequired,
    NewerThanBinary,
    Invalid,
    UpgradeInProgress,
}

/// The repository authority a parsed command needs.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CommandCapability {
    DiagnosticRead,
    RecoveryWrite,
    SessionContinuation,
    ManagedPreCommit,
    NewSession,
    SharedMutation,
    Upgrade,
}

/// User-visible surface that invoked repository compatibility policy.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InvocationSurface {
    Hook,
    #[default]
    BrokerCommand,
    UpgradeCommand,
    CoordinatedOperation,
}

impl InvocationSurface {
    pub(super) fn refusal_prefix(self) -> &'static str {
        match self {
            Self::Hook => "Aethyme hook refused the operation",
            Self::BrokerCommand => "broker command refused",
            Self::UpgradeCommand => "upgrade command refused",
            Self::CoordinatedOperation => "coordinated operation refused",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompatibilitySeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompatibilityExecution {
    Normal,
    ReadOnlySnapshot,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CompatibilityContext<'a> {
    pub session_contract: Option<&'a aethyme_broker::RepositoryContract>,
    pub surface: InvocationSurface,
}

/// A pure, render-independent compatibility decision for one parsed command.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CompatibilityDecision {
    pub repository: RepositoryCompatibility,
    pub repository_schema: Option<u32>,
    pub capability: CommandCapability,
    pub surface: InvocationSurface,
    pub allowed: bool,
    pub severity: CompatibilitySeverity,
    pub execution: CompatibilityExecution,
    pub reason: String,
    pub remediation: Option<String>,
}
