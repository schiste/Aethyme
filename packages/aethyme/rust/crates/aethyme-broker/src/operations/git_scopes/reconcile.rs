//! Reconciling a journalled fetch.

use super::*;

pub(super) struct VerifiedFetch {
    pub(in super::super) journal: FetchJournal,
    pub(in super::super) local: Option<String>,
    pub(in super::super) remote: Option<String>,
}

/// Recover only a fetch whose actual child completion was durably observed.
/// Endpoint/ref equality without that witness never authorizes reconciliation.
pub(in super::super) fn try_reconcile(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
    cwd: &Path,
    deadline: AdmissionDeadline,
) -> Result<bool, BrokerOpError> {
    if operation.provider != OperationProvider::Git
        || operation.status != OperationStatus::OutcomeUnknown
    {
        return Ok(false);
    }
    let evidence = (|| -> Result<Option<VerifiedFetch>, BrokerOpError> {
        let Some(command) = serde_json::from_str::<Vec<String>>(&operation.command_json).ok()
        else {
            return Ok(None);
        };
        let Some(args) = command.get(1..) else {
            return Ok(None);
        };
        let Some(footprint) = fetch_footprint(args) else {
            return Ok(None);
        };
        let Some(journal) = operation
            .details_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
            .and_then(|value| value.get("fetch_reconciliation").cloned())
            .and_then(|value| serde_json::from_value::<FetchJournal>(value).ok())
        else {
            return Ok(None);
        };
        if journal.schema_version != 1
            || journal.operation_id != operation.id
            || journal.repository != operation.repository
            || journal.footprint != footprint
            || !journal.proves_provider_completion()
            || !journal.matches_repository(cwd)
        {
            return Ok(None);
        }
        validate_repository(cwd, args, deadline, &operation.repository, false)?;
        let target = crate::GitRepo::discover(cwd)?.resolve_remote_command_target(args, None)?;
        if target.coordination_key != operation.repository {
            return Ok(None);
        }
        let local = observe_ref(
            cwd,
            &footprint.destination_ref,
            deadline,
            &operation.repository,
        )?;
        let remote_output = probe(
            cwd,
            &[
                "ls-remote",
                "--refs",
                "--",
                &footprint.remote,
                &footprint.source_ref,
            ],
            deadline,
            &operation.repository,
        )?;
        if !remote_output.status.success() {
            return Ok(None);
        }
        let remote_text = std::str::from_utf8(&remote_output.stdout)
            .map_err(|_| unavailable("non-UTF-8 remote ref evidence"))?;
        let mut remote = None;
        for line in remote_text.lines() {
            let Some((oid, name)) = line.split_once('\t') else {
                return Ok(None);
            };
            if name != footprint.source_ref
                || oid.len() != 40
                || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
                || remote.is_some()
            {
                return Ok(None);
            }
            remote = Some(oid.to_owned());
        }
        let completion = journal.completion.as_ref().expect("validated completion");
        if completion.observed_at < operation.created_at || completion.observed_at > unix_now_ms() {
            return Ok(None);
        }
        let settled = if completion.success {
            local.is_some() && local == remote
        } else {
            local == journal.pre_destination
        };
        Ok(settled.then_some(VerifiedFetch {
            journal,
            local,
            remote,
        }))
    })();
    // Failed/missing evidence leaves the original unknown outcome intact.
    let Ok(Some(verified)) = evidence else {
        return Ok(false);
    };
    let VerifiedFetch {
        journal,
        local,
        remote,
    } = verified;
    let completion = journal.completion.as_ref().expect("validated completion");
    let succeeded = completion.success;
    if let Some(host_id) = &operation.host_operation_id {
        crate::host_operations::reconcile_host_operation_with_deadline(
            &broker.host_operation_database_path()?,
            host_id,
            succeeded,
            deadline.at,
        )?;
    }
    let status = if succeeded {
        OperationStatus::ReconciledSucceeded
    } else {
        OperationStatus::ReconciledFailed
    };
    let mut details = serde_json::from_str::<serde_json::Value>(
        operation.details_json.as_deref().unwrap_or("{}"),
    )
    .unwrap_or_else(|_| json!({}));
    details["reconciliation"] = json!({
        "source": "observed_fetch_completion", "outcome": status.as_str(),
        "local_destination": local, "remote_source": remote, "observed_at": unix_now_ms(),
        "common_directory_identity_verified": true,
    });
    Ok(broker
        .store()
        .reconcile_observed_operation(
            operation,
            &details.to_string(),
            status,
            completion.exit_code.map(i64::from),
        )?
        .is_some())
}
