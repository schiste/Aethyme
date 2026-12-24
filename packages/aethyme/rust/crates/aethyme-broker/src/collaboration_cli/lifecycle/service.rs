//! Status of the collaboration service.

use super::*;

/// Inspect one durable finite-service appointment after a lost process or
/// stdout response. A dispatching row is intentionally reported as unknown;
/// this command never resumes or replays it.
pub(in super::super) fn service_status(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(
        rest,
        &["--target", "--issuer", "--appointment", "--nonce"],
        &[],
    )?;
    let appointment_arg = flags
        .0
        .get("--appointment")
        .and_then(|values| values.first());
    let nonce_arg = flags.0.get("--nonce").and_then(|values| values.first());
    if appointment_arg.is_some() == nonce_arg.is_some() {
        return Err(Failure::usage(
            "exactly one of --appointment and --nonce is required",
        ));
    }
    let target_name = flags.one("--target")?;
    let issuer = flags.one("--issuer")?;
    let appointment_arg = appointment_arg.copied();
    let nonce_arg = nonce_arg.copied();
    if let Some(nonce) = nonce_arg
        && (nonce.is_empty()
            || nonce.len() > 128
            || !nonce
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)))
    {
        return Err(Failure::usage(
            "--nonce must be a 1..=128 character service nonce",
        ));
    }
    let appointment_id = appointment_arg.map(parse_record).transpose()?;
    let store = open(root)?;
    service_status_for_store(
        &store,
        target_name,
        issuer,
        appointment_id.as_ref(),
        nonce_arg,
    )
}

pub(super) fn service_status_for_store(
    store: &CollaborationStore,
    target_name: &str,
    issuer: &str,
    appointment_id: Option<&RecordId>,
    nonce_arg: Option<&str>,
) -> Result<Output, Failure> {
    let _response = response::response_use(store)
        .map_err(|e| Failure::domain("sensitive_response", e.to_string()))?;
    let actual_issuer: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT issuer FROM local_targets WHERE target=?1",
            [target_name],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite)?;
    if actual_issuer.as_deref() != Some(issuer) {
        return Err(Failure::refused(
            if actual_issuer.is_none() {
                "target_missing"
            } else {
                "issuer_mismatch"
            },
            "target and issuer must match before service status is read",
            "inspect the appointed target and use its issuer label",
        ));
    }
    #[derive(Debug)]
    struct ServiceStatusRow {
        id: String,
        target: String,
        revision: String,
        epoch: String,
        nonce: String,
        state: String,
        body: Vec<u8>,
        report: Option<Vec<u8>>,
    }
    let decode_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<ServiceStatusRow> {
        Ok(ServiceStatusRow {
            id: row.get(0)?,
            target: row.get(1)?,
            revision: row.get(2)?,
            epoch: row.get(3)?,
            nonce: row.get(4)?,
            state: row.get(5)?,
            body: row.get(6)?,
            report: row.get(7)?,
        })
    };
    let status_row = if let Some(appointment) = appointment_id {
        store
            .read_connection()
            .query_row(
                "SELECT id,target,revision,epoch,nonce,state,body,report FROM local_controller_services WHERE id=?1",
                [appointment.as_str()],
                decode_row,
            )
            .optional()
            .map_err(sqlite)?
    } else {
        let nonce = nonce_arg.expect("selector checked above");
        let mut statement = store
            .read_connection()
            .prepare(
                "SELECT id,target,revision,epoch,nonce,state,body,report FROM local_controller_services WHERE target=?1 AND nonce=?2 ORDER BY rowid LIMIT 2",
            )
            .map_err(sqlite)?;
        let matches = statement
            .query_map([target_name, nonce], decode_row)
            .map_err(sqlite)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite)?;
        match matches.len() {
            0 => None,
            1 => matches.into_iter().next(),
            _ => {
                return Err(Failure::refused(
                    "appointment_ambiguous",
                    "more than one appointment matches this target and nonce across its history",
                    "use a unique nonce or an observed appointment ID; no work was resumed",
                ));
            }
        }
    };
    let Some(status_row) = status_row else {
        return Err(Failure::refused(
            "appointment_missing",
            if nonce_arg.is_some() {
                "no service appointment matches this target and nonce"
            } else {
                "no service appointment has this ID"
            },
            "inspect the target and use its exact appointment ID or nonce",
        ));
    };
    if status_row.target != target_name {
        return Err(Failure::refused(
            "appointment_target_mismatch",
            "appointment belongs to a different target",
            "inspect only the target named by the original run command",
        ));
    }
    if nonce_arg.is_some_and(|nonce| nonce != status_row.nonce.as_str()) {
        return Err(Failure::domain(
            "appointment_corrupt",
            "stored service nonce does not match the requested nonce".into(),
        ));
    }
    crate::local_controller::service::validate_status_binding(
        &status_row.id,
        &status_row.target,
        &status_row.revision,
        &status_row.epoch,
        &status_row.nonce,
        &status_row.body,
    )
    .map_err(|error| Failure::domain("appointment_corrupt", error.to_string()))?;
    if !matches!(
        status_row.state.as_str(),
        "dispatching" | "held" | "completed"
    ) {
        return Err(Failure::domain(
            "appointment_corrupt",
            "service appointment has an unknown persisted state".into(),
        ));
    }
    let report = match status_row.report {
        Some(bytes) => {
            let report: crate::local_controller::ServiceReport = serde_json::from_slice(&bytes)
                .map_err(|e| Failure::domain("appointment_corrupt", e.to_string()))?;
            let expected_state = if report.outcome == crate::local_controller::ServiceOutcome::Held
            {
                "held"
            } else {
                "completed"
            };
            if report.appointment != status_row.id
                || report.target != status_row.target
                || report.revision != status_row.revision
                || report.epoch != status_row.epoch
                || status_row.state != expected_state
            {
                return Err(Failure::domain(
                    "appointment_corrupt",
                    "stored service report does not match its appointment identity".into(),
                ));
            }
            Some(
                serde_json::to_value(report)
                    .map_err(|e| Failure::domain("appointment_corrupt", e.to_string()))?,
            )
        }
        None if status_row.state == "dispatching" => None,
        None => {
            return Err(Failure::domain(
                "appointment_corrupt",
                "terminal service appointment has no stored report".into(),
            ));
        }
    };
    let unknown = status_row.state == "dispatching";
    let reconciliation_required = unknown || status_row.state == "held";
    Ok((
        json!({"schema":"aethyme.collab-service-status/experimental-v0","appointment":status_row.id.as_str(),"nonce":status_row.nonce.as_str(),"lookup":if nonce_arg.is_some() {"nonce"} else {"appointment"},"target":status_row.target.as_str(),"revision":status_row.revision.as_str(),"epoch":status_row.epoch.as_str(),"state":if unknown { "unknown" } else { status_row.state.as_str() },"report":report,"reconciliation_required":reconciliation_required,"automatic_replay":false}),
        format!(
            "appointment {}: {}; automatic replay is disabled\n",
            status_row.id,
            if unknown {
                "outcome unknown"
            } else {
                status_row.state.as_str()
            }
        ),
    ))
}
