//! `broker operations`.

use super::*;

/// Broker operations.
/// The refusals of `broker operations` that read only the parsed arguments,
/// with the messages each action gives. They run before the broker opens: a
/// writable open runs startup maintenance, which a refused command must not
/// trigger.
fn validate_operations_arguments(parsed: &Parsed) -> Result<(), UsageError> {
    match parsed.positional.first().map(String::as_str) {
        None | Some("list") => {
            if parsed.positional.len() > 1 {
                return Err(UsageError::Message(
                    "operations list does not accept positional arguments".into(),
                ));
            }
            operation_history_query(parsed)?;
        }
        Some("show") => {
            if parsed.positional.len() != 2 {
                return Err(UsageError::Message(OPERATIONS_SHOW_USAGE.into()));
            }
            parse_operation_identifier(&parsed.positional[1]).map_err(|error| {
                UsageError::Message(format!("{error}; {OPERATIONS_SHOW_USAGE}"))
            })?;
        }
        Some("stats") => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(OPERATIONS_STATS_USAGE.into()));
            }
            let limit = parsed.limit.unwrap_or(crate::DEFAULT_OPERATION_STATS_LIMIT);
            if limit == 0 || limit > crate::MAX_OPERATION_STATS_LIMIT {
                return Err(UsageError::Message(format!(
                    "--limit must be between 1 and {}\n{OPERATIONS_STATS_USAGE}",
                    crate::MAX_OPERATION_STATS_LIMIT
                )));
            }
        }
        Some("reconcile") => {
            let Some(operation) = parsed.operation.as_deref().filter(|_| {
                parsed.inspect_remote != parsed.outcome.is_some()
                    && parsed
                        .reason
                        .as_deref()
                        .is_some_and(|reason| !reason.is_empty())
            }) else {
                return Err(operations_reconcile_error(
                    "incomplete operation reconciliation request",
                ));
            };
            parse_operation_identifier(operation).map_err(operations_reconcile_error)?;
            if !parsed.inspect_remote
                && !matches!(parsed.outcome.as_deref(), Some("succeeded" | "failed"))
            {
                return Err(operations_reconcile_error(
                    "--outcome must be succeeded or failed",
                ));
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown operations action {other:?} — expected list, show, stats, or reconcile"
            )));
        }
    }
    Ok(())
}

pub(in super::super) fn run_operations(parsed: Parsed) -> Result<(), UsageError> {
    validate_operations_arguments(&parsed)?;
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match parsed.positional.first().map(String::as_str) {
        None | Some("list") => {
            if parsed.positional.len() > 1 {
                return Err(UsageError::Message(
                    "operations list does not accept positional arguments".into(),
                ));
            }
            let query = operation_history_query(&parsed)?;
            let page = broker.store().operation_history(&query)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&page)?);
            } else if page.operations.is_empty() {
                out!("No coordinated operations recorded.");
            } else {
                out!(
                    "{:<5} {:<8} {:<21} {:<22} SCOPE / WAIT",
                    "ID",
                    "TOOL",
                    "STATUS",
                    "REPOSITORY"
                );
                for operation in page.operations {
                    let waiting = coordination_wait_summary(&operation)
                        .map(|summary| format!("  {summary}"))
                        .unwrap_or_default();
                    let liveness = if operation.status == crate::OperationStatus::Running {
                        format!(
                            "  liveness: {}",
                            crate::operations::operation_liveness_summary(&operation)
                        )
                    } else {
                        String::new()
                    };
                    out!(
                        "{:<5} {:<8} {:<21} {:<22} {}{}",
                        operation.id,
                        operation.provider.as_str(),
                        operation.status.as_str(),
                        operation.repository,
                        operation.scope,
                        format!("{waiting}{liveness}"),
                    );
                }
                if let Some(before_id) = page.next_before_id {
                    out!("More operations: pass --before {before_id}.");
                }
            }
        }
        Some("show") => {
            if parsed.positional.len() != 2 {
                return Err(UsageError::Message(OPERATIONS_SHOW_USAGE.into()));
            }
            let identifier =
                parse_operation_identifier(&parsed.positional[1]).map_err(|error| {
                    UsageError::Message(format!("{error}; {OPERATIONS_SHOW_USAGE}"))
                })?;
            let coordinated_id = match &identifier {
                OperationIdentifier::Coordinated(id) => Some(*id),
                OperationIdentifier::Host(host_id) => broker
                    .store()
                    .coordinated_operation_id_for_host_operation(host_id)?,
            };
            if let Some(operation_id) = coordinated_id {
                let report = broker.show_coordinated_operation(operation_id)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    render_operation_show(&report);
                }
            } else if let OperationIdentifier::Host(host_id) = identifier {
                let database = broker
                    .host_operation_database_path()
                    .map_err(|error| UsageError::Message(error.to_string()))?;
                let operation = crate::host_operation(&database, &host_id)
                    .map_err(|error| UsageError::Message(error.to_string()))?
                    .ok_or_else(|| {
                        UsageError::Message(format!("host operation {host_id} was not found"))
                    })?;
                if parsed.json {
                    out!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "host_operation": operation
                        }))?
                    );
                } else {
                    render_host_operation_show(&operation);
                }
            }
        }
        Some("stats") => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(OPERATIONS_STATS_USAGE.into()));
            }
            let limit = parsed.limit.unwrap_or(crate::DEFAULT_OPERATION_STATS_LIMIT);
            if limit == 0 || limit > crate::MAX_OPERATION_STATS_LIMIT {
                return Err(UsageError::Message(format!(
                    "--limit must be between 1 and {}\n{OPERATIONS_STATS_USAGE}",
                    crate::MAX_OPERATION_STATS_LIMIT
                )));
            }
            let report = broker.coordinated_operation_stats(parsed.repository.as_deref(), limit)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                render_operation_stats(&report);
            }
        }
        Some("reconcile") => {
            if parsed.operation.is_none()
                || (parsed.inspect_remote == parsed.outcome.is_some())
                || parsed.reason.as_deref().is_none_or(str::is_empty)
            {
                return Err(operations_reconcile_error(
                    "incomplete operation reconciliation request",
                ));
            }
            let identifier = parse_operation_identifier(
                parsed.operation.as_deref().expect("validated operation id"),
            )
            .map_err(operations_reconcile_error)?;
            let reason = parsed.reason.as_deref().expect("validated reason");
            if parsed.inspect_remote {
                let operation_id = match identifier {
                    OperationIdentifier::Coordinated(id) => id,
                    OperationIdentifier::Host(host_id) => broker
                        .store()
                        .coordinated_operation_id_for_host_operation(&host_id)?
                        .ok_or_else(|| {
                            operations_reconcile_error(
                                "remote inspection requires a linked coordinated Git operation; use an operator outcome for an unlinked host operation",
                            )
                        })?,
                };
                let report = broker
                    .inspect_coordinated_push_operation(operation_id, reason)
                    .map_err(operations_reconcile_error)?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&report)?);
                } else if let Some(outcome) = report.outcome.as_deref() {
                    out!(
                        "operation {} remote inspection proposes {outcome}; state remains {}: {}",
                        report.operation.id,
                        report.operation.status.as_str(),
                        report.reason,
                    );
                } else {
                    out!(
                        "operation {} remote inspection has no safe proposal; state remains {}: {}",
                        report.operation.id,
                        report.operation.status.as_str(),
                        report.reason,
                    );
                }
                return Ok(());
            }
            let outcome = parsed.outcome.as_deref().expect("validated outcome");
            let succeeded = match outcome {
                "succeeded" => true,
                "failed" => false,
                _ => {
                    return Err(operations_reconcile_error(
                        "--outcome must be succeeded or failed",
                    ));
                }
            };
            let operation_id = match identifier {
                OperationIdentifier::Coordinated(id) => Some(id),
                OperationIdentifier::Host(host_id) => {
                    if let Some(id) = broker
                        .store()
                        .coordinated_operation_id_for_host_operation(&host_id)?
                    {
                        Some(id)
                    } else {
                        let outcome = broker.unblock(&crate::UnblockRequest {
                            id: format!("hostop:{host_id}"),
                            outcome: Some(succeeded),
                            reason: Some(reason.to_string()),
                            confirm: None,
                        })?;
                        match outcome {
                            crate::UnblockOutcome::Cleared(report) => {
                                if parsed.json {
                                    out!("{}", serde_json::to_string_pretty(&report)?);
                                } else {
                                    out!("host operation {host_id} reconciled: {}", report.action);
                                }
                                return Ok(());
                            }
                            crate::UnblockOutcome::Refused(refusal) => {
                                return Err(operations_reconcile_error(refusal.reason));
                            }
                        }
                    }
                }
            };
            let report = broker
                .reconcile_coordinated_operation(
                    operation_id.expect("coordinated operation id resolved"),
                    succeeded,
                    reason,
                )
                .map_err(operations_reconcile_error)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "operation {} reconciled as {}: {}",
                    report.operation.id,
                    report.operation.status.as_str(),
                    report.reason,
                );
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown operations action {other:?} — expected list, show, stats, or reconcile"
            )));
        }
    }
    Ok(())
}
