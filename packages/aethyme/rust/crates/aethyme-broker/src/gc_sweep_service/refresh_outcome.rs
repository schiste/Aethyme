//! The outcome of refreshing a record.

use super::*;

/// What one service refresh did. Written to `last-refresh.json` beside the
/// plan and reported by `update` and `gc service refresh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RefreshOutcome {
    pub(crate) schema: &'static str,
    pub(crate) repository_uuid: String,
    /// `not_installed`, `not_verifiable`, `already_current`,
    /// `label_state_unknown`, `refresh_failed`, `refresh_failed_restored`,
    /// `refresh_failed_unrestored`, `refreshed_not_loaded`,
    /// `refreshed_and_reloaded`, `refreshed_reload_unconfirmed` or
    /// `refreshed_bootstrap_unconfirmed`.
    pub(crate) outcome: &'static str,
    pub(crate) scheduler_state: &'static str,
    pub(crate) previous_plan_digest: Option<String>,
    pub(crate) previous_runtime_version: Option<String>,
    pub(crate) plan_digest: Option<String>,
    pub(crate) runtime_version: Option<String>,
    pub(crate) archived_to: Option<PathBuf>,
    /// Whether the previous runtime bundle must outlive this update: launchd
    /// may still run it (loaded and not provably reloaded, or unknown).
    pub(crate) keep_previous_runtime: bool,
    /// The version bundle a self-update kept for this service, when it did.
    pub(crate) kept_bundle: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) observed_at_unix_ms: u64,
}

impl RefreshOutcome {
    pub(super) fn new(uuid: &str) -> Self {
        Self {
            schema: REFRESH_SCHEMA,
            repository_uuid: uuid.to_string(),
            outcome: "refresh_failed",
            scheduler_state: "unknown",
            previous_plan_digest: None,
            previous_runtime_version: None,
            plan_digest: None,
            runtime_version: None,
            archived_to: None,
            // Kept until something proves launchd no longer runs it.
            keep_previous_runtime: true,
            kept_bundle: None,
            error: None,
            observed_at_unix_ms: now_unix_ms().unwrap_or(0),
        }
    }
}

/// Rebind one recorded service to `runtime`, under its installer claim.
///
/// The recorded plan must load and verify (namespace, label, generation,
/// digest, and the unit file's bytes equal to the plan's rendered unit), so
/// nothing a recorded field names is trusted beyond what that check proves.
/// Launchd decides what happens next: unknown changes nothing; not loaded
/// archives the record and publishes the new plan and unit; loaded does the
/// same, then boots the label out and bootstraps the new unit. Never fails:
/// every error lands in the returned outcome.
pub(super) fn refresh_record_with(
    home: &Path,
    uuid: &str,
    uid: u32,
    runtime: Result<&RuntimePair, &str>,
    mut label_state: impl FnMut(u32, &str) -> io::Result<crate::scheduled_service::launchd::LabelState>,
    mut run: impl FnMut(&[String]) -> io::Result<crate::scheduled_service::launchd::Observation>,
) -> RefreshOutcome {
    let _span = crate::phase_telemetry::span("gc_service_refresh");
    let mut outcome = RefreshOutcome::new(uuid);
    if let Err(error) = refresh_steps(
        home,
        uuid,
        uid,
        runtime,
        &mut label_state,
        &mut run,
        &mut outcome,
    ) {
        outcome.error = Some(bounded_error(&error.to_string()));
    }
    if outcome.outcome != "not_installed" {
        crate::warn_unrecorded(
            "record the GC service refresh",
            write_refresh_receipt(home, uuid, &outcome),
        );
    }
    let counter = match outcome.outcome {
        "refreshed_not_loaded" | "refreshed_and_reloaded" => Some("gc_service_refreshed"),
        "refreshed_reload_unconfirmed" | "refreshed_bootstrap_unconfirmed" => {
            Some("gc_service_refresh_reload_unconfirmed")
        }
        "label_state_unknown" => Some("gc_service_refresh_label_unknown"),
        "refresh_failed"
        | "refresh_failed_restored"
        | "refresh_failed_unrestored"
        | "not_verifiable" => Some("gc_service_refresh_failed"),
        _ => None,
    };
    if let Some(counter) = counter {
        crate::phase_telemetry::add(counter, Duration::ZERO);
    }
    outcome
}
