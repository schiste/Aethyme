//! Timing and finishing the service report.

use super::*;

pub(super) fn now() -> Result<i64, ControllerError> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| ControllerError::Canonical(e.to_string()))?
            .as_millis(),
    )
    .map_err(|_| ControllerError::Mismatch)
}

pub(super) fn finish(
    store: &mut CollaborationStore,
    report: &ServiceReport,
) -> Result<(), ControllerError> {
    let state = if report.outcome == ServiceOutcome::Held {
        "held"
    } else {
        "completed"
    };
    if store.connection().execute("UPDATE local_controller_services SET state=?2,report=?3 WHERE id=?1 AND state='dispatching'",params![report.appointment,state,serde_json::to_vec(report)?])?!=1 {return Err(ControllerError::Mismatch);}
    Ok(())
}
