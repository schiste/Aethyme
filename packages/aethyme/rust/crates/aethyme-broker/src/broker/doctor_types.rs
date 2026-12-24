//! What `doctor` and the version repair report.

use super::*;

/// `broker doctor` findings, serializable for the --json contract.
#[derive(Debug, serde::Serialize)]
pub struct DoctorReport {
    /// SQLite PRAGMA integrity_check result ("ok" when healthy).
    pub integrity: String,
    /// Running CLI build compared with this checkout's integration head
    /// when the checkout is Aethyme itself.
    pub version: VersionDriftReport,
    /// Present only when `doctor --fix-version` was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_repair: Option<VersionRepairReport>,
    /// Live sessions whose worktree path no longer exists on disk.
    pub missing_worktrees: Vec<i64>,
    /// Stale gate pidfiles found (and removed) whose process is gone.
    pub orphaned_pidfiles: Vec<String>,
    /// Lease rows of already-cleaned sessions found (and removed) —
    /// retention for databases written before leases were purged on clean.
    pub purged_stale_leases: usize,
    /// Read-only retention candidates and any already-authorized recovery.
    pub retention: crate::GcHealth,
    /// Present when live sessions can still submit and move integration;
    /// never in a verify-only repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_movement: Option<IntegrationMovementNotice>,
    /// Committed work only this machine holds. Reported, never counted
    /// against [`Self::healthy`]: an unpushed commit is not a broken broker.
    #[serde(skip_serializing_if = "crate::UnpushedWorkReport::is_empty")]
    pub unpushed_work: crate::UnpushedWorkReport,
    /// Broker commands that failed in the last day, newest first, with the
    /// error each printed. Reported, never counted against [`Self::healthy`]:
    /// a refused command is the broker working, and the list exists so a
    /// failure can be explained after its terminal is gone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_command_failures: Vec<RecentCommandFailure>,
    /// A `core.hooksPath` that makes git skip every hook. Reported, never
    /// counted against [`Self::healthy`], and never repaired: hook routing
    /// is the operator's git config.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hooks_path: Option<crate::hooks::HooksPathFinding>,
    /// The `integration.leftover-work` row `status` shows: commits a
    /// verify-only repository's integration branch holds that the published
    /// branch lacks. Reported, never counted against [`Self::healthy`], and
    /// never reconciled: `doctor` only names the dry run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leftover_integration_work: Option<StatusAdvice>,
    /// Environment metrics whose p50 is over the repository's declared budget
    /// (#1239). Reported, never counted against [`Self::healthy`]: a slow
    /// environment is a trend to act on, not a broken broker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment_budgets_over: Vec<crate::environments::budgets::MetricReport>,
    /// Automation issue writes the repository policy refused, as the local
    /// journal keeps them (#1238): with `[automation] issues = "deny"` an
    /// outcome reaches GitHub nowhere, so this is where it is seen. Reported,
    /// never counted against [`Self::healthy`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automation_issue_refusals: Vec<crate::OutcomeIssueRefusal>,
    /// Shared preparation-cache rotation recoveries recorded on this host by
    /// `submit prepare` (#1236): generation, entries unlinked across
    /// attempts, remaining estimate, last progress, and state. Reported,
    /// never counted against [`Self::healthy`]; omitted when none is recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preparation_rotation_recovery: Vec<crate::RotationRecoveryRecord>,
    /// Milliseconds each doctor phase took (#460).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub phase_timings_ms: std::collections::BTreeMap<String, u64>,
    /// Checks the inspection time budget cut short; what they did not reach
    /// is unknown, not healthy. Omitted when every check completed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub budget_cut: Vec<String>,
    /// The named checks omitted by this interactive health report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_checks: Vec<String>,
}

/// One `broker.command.failed` event as `doctor` reports it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RecentCommandFailure {
    pub event_id: i64,
    pub ts: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    pub command_surface: String,
    pub exit_code: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_class: Option<String>,
    /// Absent for failures recorded before messages were kept, and for
    /// commands that exit without printing an error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// How far back `doctor` looks for failed commands, and how many it lists.
pub(super) const RECENT_COMMAND_FAILURE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

pub(super) const RECENT_COMMAND_FAILURE_LIMIT: i64 = 10;

pub(super) fn recent_command_failure(event: &crate::Event) -> Option<RecentCommandFailure> {
    let payload: serde_json::Value = serde_json::from_str(event.payload_json.as_deref()?).ok()?;
    let text = |key: &str| {
        payload
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    Some(RecentCommandFailure {
        event_id: event.id,
        ts: event.ts,
        session_id: event.session_id,
        command_surface: text("command_surface")?,
        exit_code: payload
            .get("exit_code")
            .and_then(serde_json::Value::as_u64)
            .and_then(|code| u8::try_from(code).ok()),
        failure_class: text("failure_class"),
        message: text("message"),
    })
}

impl DoctorReport {
    pub fn healthy(&self) -> bool {
        let version_ok = !self.version.status.is_drift()
            || self
                .version_repair
                .as_ref()
                .is_some_and(VersionRepairReport::repaired);
        self.deferred_checks.is_empty()
            && self.integrity == "ok"
            && self.missing_worktrees.is_empty()
            && version_ok
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctorRepairStatus {
    NotNeeded,
    Skipped,
    Pass,
    Fail,
}

impl DoctorRepairStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotNeeded => "not needed",
            Self::Skipped => "skipped",
            Self::Pass => "pass",
            Self::Fail => "fail",
        }
    }
}

/// Result of the explicit local product-binary repair path.
#[derive(Debug, serde::Serialize)]
pub struct VersionRepairReport {
    pub status: DoctorRepairStatus,
    pub attempted: bool,
    pub command: Vec<String>,
    pub install_source: Option<String>,
    pub integration_head: Option<String>,
    pub exit_code: Option<i32>,
    pub duration_ms: i64,
    pub message: String,
    pub stdout_tail: Vec<String>,
    pub stderr_tail: Vec<String>,
    /// Exact install and verification commands, in execution order.
    pub commands: Vec<Vec<String>>,
    /// Per-component outcomes. Overall pass requires every step to pass.
    pub steps: Vec<VersionRepairStep>,
}

impl VersionRepairReport {
    pub fn repaired(&self) -> bool {
        self.status == DoctorRepairStatus::Pass
    }
}

#[derive(Debug, serde::Serialize)]
pub struct VersionRepairStep {
    pub component: String,
    pub action: String,
    pub command: Vec<String>,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout_tail: Vec<String>,
    pub stderr_tail: Vec<String>,
}
