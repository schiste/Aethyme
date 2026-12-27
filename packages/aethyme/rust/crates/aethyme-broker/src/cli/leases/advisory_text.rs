//! Advisories as text.

use super::*;

pub(in super::super) fn advisory_text(value: &str) -> String {
    serde_json::to_string(value).expect("serializing advisory text cannot fail")
}

pub(in super::super) fn render_advisory(advisory: &crate::Advisory) {
    out!(
        "Advisory {}: {} [{} / {}]",
        advisory.id,
        advisory_text(&advisory.identity),
        advisory.severity.as_str(),
        advisory.resolution_state.as_str(),
    );
    out!(
        "Session: {}",
        advisory
            .session_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "none".into())
    );
    out!(
        "Queue entry: {}",
        advisory
            .queue_entry_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "none".into())
    );
    out!(
        "Integration SHA: {}",
        advisory.integration_sha.as_deref().unwrap_or("none")
    );
    out!("Created: {}", advisory.created_at);
    out!(
        "Acknowledged: {}",
        advisory
            .acknowledged_at
            .map(|time| time.to_string())
            .unwrap_or_else(|| "no".into())
    );
    out!(
        "Suppressed: {}",
        advisory
            .suppressed_at
            .map(|time| time.to_string())
            .unwrap_or_else(|| "no".into())
    );
    out!(
        "Resolved: {}",
        advisory
            .resolved_at
            .map(|time| time.to_string())
            .unwrap_or_else(|| "no".into())
    );
    if let Some(evidence) = advisory.resolution_evidence.as_deref() {
        out!("Resolution evidence: {}", advisory_text(evidence));
    }
    if !advisory.paths.is_empty() {
        out!("Paths:");
        for path in &advisory.paths {
            out!("  - {}", advisory_text(path));
        }
    }
    if !advisory.evidence.is_empty() {
        out!("Evidence:");
        for evidence in &advisory.evidence {
            out!(
                "  - {}: {}",
                advisory_text(&evidence.kind),
                advisory_text(&evidence.summary)
            );
        }
    }
    if advisory.resolution_state == crate::AdvisoryResolutionState::Outstanding {
        out!(
            "Acknowledge: aethyme broker advanced advisories ack {}",
            advisory.id
        );
        if advisory.audience == crate::AdvisoryAudience::Maintainer {
            out!(
                "Suppress: aethyme broker advanced advisories suppress {}",
                advisory.id
            );
        }
    }
}

pub(in super::super) fn parse_advisory_id(
    value: Option<&String>,
    usage: &str,
) -> Result<i64, UsageError> {
    let id = value
        .ok_or_else(|| UsageError::Message(usage.into()))?
        .parse::<i64>()
        .map_err(|_| {
            UsageError::Message(format!("advisory id must be a positive integer; {usage}"))
        })?;
    if id <= 0 {
        return Err(UsageError::Message(format!(
            "advisory id must be a positive integer; {usage}"
        )));
    }
    Ok(id)
}
