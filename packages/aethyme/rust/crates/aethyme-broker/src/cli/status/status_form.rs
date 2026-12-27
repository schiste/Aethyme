//! Which status document is printed, and its flags.

use super::*;

/// Which document `broker status` prints. Telemetry records it so a caller
/// that keeps paying for the full form can be found.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusForm {
    Compact,
    Summary,
    Full,
}

impl StatusForm {
    pub(super) fn of(parsed: &Parsed) -> Self {
        if parsed.full || parsed.refresh {
            Self::Full
        } else if parsed.summary {
            Self::Summary
        } else {
            Self::Compact
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Summary => "summary",
            Self::Full => "full",
        }
    }
}

/// Attach the status form, `--session` presence, caller hint and section
/// timings to this command's metric row. Every status call writes that row,
/// the compact default included, so a poller can be identified: the row is an
/// append to `.aethyme/logs/command-metrics.jsonl`, never a broker-database
/// write, so the read-only snapshot stays read-only.
pub(super) fn record_status_metric(
    parsed: &Parsed,
    form: StatusForm,
    phase_timings_ms: &std::collections::BTreeMap<String, u64>,
    evidence_truncated: usize,
) {
    telemetry::set_command_metric_details(serde_json::json!({
        "status_form": form.as_str(),
        "status_json": parsed.json,
        "status_session_flag": parsed.session.is_some(),
        "status_evidence_truncated": evidence_truncated,
        "caller_hint": telemetry::caller_hint(),
        "phase_timings_ms": phase_timings_ms,
    }));
}

pub(super) fn status_flag_error(parsed: &Parsed, conflict: &str) -> UsageError {
    let mut message = format!("{conflict}.");
    if let Some(id) = parsed.session {
        message = format!(
            "{message} For this session run `aethyme broker status --session {id} --json`."
        );
    } else if !parsed.full {
        message.push_str(" For compact status run `aethyme broker status --json`.");
    }
    if parsed.full {
        message.push_str(" For the whole repository run `aethyme broker status --full --json`.");
    }
    UsageError::Message(message)
}
