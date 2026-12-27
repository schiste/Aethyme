//! `broker external-events`.

use super::*;

pub(in super::super) fn run_external_events(parsed: Parsed) -> Result<(), UsageError> {
    const MAX_INPUT_BYTES: u64 = 64 * 1024;
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .ok_or_else(|| {
            UsageError::Message("external-events requires ingest, list, show, or reconcile".into())
        })?;
    match action {
        "ingest" => {
            let path = parsed.positional.get(1).ok_or_else(|| {
                UsageError::Message("external-events ingest requires <normalized.json>".into())
            })?;
            if parsed.positional.len() != 2 {
                return Err(UsageError::Message(
                    "external-events ingest accepts exactly one normalized JSON path".into(),
                ));
            }
            let metadata = std::fs::symlink_metadata(path)?;
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(UsageError::Message(
                    "external event input must be a regular non-symlink file".into(),
                ));
            }
            if metadata.len() > MAX_INPUT_BYTES {
                return Err(UsageError::Message(format!(
                    "external event input exceeds {MAX_INPUT_BYTES} bytes"
                )));
            }
            let bytes = std::fs::read(path)?;
            let envelope: crate::ExternalEventEnvelope =
                serde_json::from_slice(&bytes).map_err(|error| {
                    UsageError::Message(format!("invalid external event JSON: {error}"))
                })?;
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.ingest_external_event(envelope, now_ms())?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "External event {}: {}{}",
                    report.event.id,
                    report.event.status.as_str(),
                    if report.deduplicated {
                        " (idempotent redelivery)"
                    } else {
                        ""
                    }
                );
                if let Some(session_id) = report.event.session_id {
                    out!("  owner session: {session_id}");
                }
                if let Some(remediation) = report.remediation {
                    out!("  reconcile: {remediation}");
                }
                out!("  policy effect: advisory only; no gate or submit state changed");
            }
        }
        "list" => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "external-events list accepts no positional arguments".into(),
                ));
            }
            let mut broker = open_broker(true)?;
            let events = broker.store().external_events(parsed.all)?;
            if parsed.json {
                out!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "schema_version": crate::EXTERNAL_EVENT_SCHEMA_VERSION,
                        "events": events,
                        "includes_terminal": parsed.all,
                        "limit": 500,
                    }))?
                );
            } else if events.is_empty() {
                out!("No matching external coordination events.");
            } else {
                out!("{:<5} {:<24} {:<22} OWNER", "ID", "TYPE", "STATUS");
                for event in events {
                    out!(
                        "{:<5} {:<24} {:<22} {}",
                        event.id,
                        event.event_type,
                        event.status.as_str(),
                        event
                            .session_id
                            .map(|session| format!("session {session}"))
                            .unwrap_or_else(|| "unresolved".into())
                    );
                }
            }
        }
        "show" => {
            let id = external_event_positional_id(&parsed, "show")?;
            let mut broker = open_broker(true)?;
            let event = broker
                .store()
                .external_event(id)?
                .ok_or(crate::BrokerError::ExternalEventNotFound(id))?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&event)?);
            } else {
                out!("External event {}:", event.id);
                out!(
                    "  type/status: {} / {}",
                    event.event_type,
                    event.status.as_str()
                );
                out!("  repository: {}", event.repository);
                out!("  PR/commit: #{} / {}", event.pr_number, event.commit_sha);
                out!(
                    "  owner: {}",
                    event
                        .session_id
                        .map(|session| format!("session {session}"))
                        .unwrap_or_else(|| "unresolved".into())
                );
                out!("  policy effect: advisory only");
            }
        }
        "reconcile" => {
            let id = external_event_positional_id(&parsed, "reconcile")?;
            let outcome = parsed.outcome.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "external-events reconcile requires --outcome <assign|ignore> --reason <text> and --session <id> when assigning"
                        .into(),
                )
            })?;
            let reason = parsed.reason.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "external-events reconcile requires --outcome <assign|ignore> --reason <text> and --session <id> when assigning"
                        .into(),
                )
            })?;
            let resolution = match outcome {
                "assign" => crate::ExternalEventReconciliation::Assign {
                    session_id: parsed.session.ok_or_else(|| {
                        UsageError::Message(
                            "external-events reconcile --outcome assign requires --session <id>"
                                .into(),
                        )
                    })?,
                },
                "ignore" if parsed.session.is_none() => crate::ExternalEventReconciliation::Ignore,
                "ignore" => {
                    return Err(UsageError::Message(
                        "external-events reconcile --outcome ignore does not accept --session"
                            .into(),
                    ));
                }
                _ => {
                    return Err(UsageError::Message(
                        "external-events reconcile --outcome must be assign or ignore".into(),
                    ));
                }
            };
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.reconcile_external_event(id, resolution, reason, now_ms())?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "External event {} reconciled as {} (reason stored as SHA-256 only).",
                    report.event.id,
                    report.event.status.as_str()
                );
                out!("Policy effect: advisory only; no gate or submit state changed.");
            }
        }
        other => {
            return Err(UsageError::Message(format!(
                "unknown external-events action {other:?}; expected ingest, list, show, or reconcile"
            )));
        }
    }
    Ok(())
}

pub(in super::super) fn external_event_positional_id(
    parsed: &Parsed,
    action: &str,
) -> Result<i64, UsageError> {
    if parsed.positional.len() != 2 {
        return Err(UsageError::Message(format!(
            "external-events {action} requires exactly one event id"
        )));
    }
    parsed.positional[1]
        .parse()
        .map_err(|_| UsageError::Message("external event id must be an integer".into()))
}
