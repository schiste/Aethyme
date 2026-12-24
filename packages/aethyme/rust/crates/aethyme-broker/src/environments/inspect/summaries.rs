//! One-line and JSON summaries of records.

use crate::environments::cli::{Failure, Options};
use crate::environments::store::EnvironmentRecord;
use crate::environments::supervisor::SupervisorStatus;
use crate::exit_status;
use serde_json::{Value, json};

pub(super) fn summary(record: &EnvironmentRecord) -> Value {
    json!({
        "env_id": record.env_id,
        "profile": record.profile,
        "phase": record.phase,
        "phase_generation": record.phase_generation,
        "owner": record.owner,
        "namespace": record.namespace,
        "session_id": record.session_id,
        "snapshot_digest": record.profile_digest,
        "updated_at": record.updated_at,
        "last_activity_at": record.last_activity_at,
        "parked_at": record.parked_at,
        "pinned_until": record.pinned_until,
        "last_error": record.last_error,
    })
}

pub(super) fn summary_line(record: &EnvironmentRecord) -> String {
    format!(
        "  {}  {:<15} profile {}{}\n",
        record.env_id,
        record.phase.as_str(),
        record.profile,
        record
            .namespace
            .as_ref()
            .map(|ns| format!(", namespace {ns}"))
            .unwrap_or_default()
    )
}

pub(super) fn supervisor_line(status: &SupervisorStatus) -> String {
    status.describe()
}

pub(super) fn required_id(options: &Options) -> Result<&str, Failure> {
    options
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| Failure {
            code: "usage",
            message: "an environment id is required".into(),
            next_action: "pass an id from `aethyme env list`".into(),
            exit: exit_status::USAGE,
        })
}
