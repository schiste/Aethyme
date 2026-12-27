//! Reading and showing exec receipts.

use super::*;

/// Read one receipt or a bounded recent list. Receipt data is observational:
/// it never authorizes signaling, cleanup, or a session transition.
pub(in super::super) fn run_exec_status(
    json: bool,
    request: ExecStatusRequest,
) -> Result<(), UsageError> {
    let mut broker = open_broker(true)?;
    if let Some(receipt_id) = request.receipt {
        let receipt = broker
            .store()
            .guarded_exec_receipt(request.session, &receipt_id)?
            .ok_or_else(|| {
                UsageError::Message(format!(
                    "no guarded-exec receipt {receipt_id:?} for session {} in this repository",
                    request.session
                ))
            })?;
        if json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "schema": "aethyme.broker-exec-status/v1",
                    "session_id": request.session,
                    "receipt": receipt,
                }))?
            );
        } else {
            render_exec_receipt(&receipt);
        }
    } else {
        let receipts = broker
            .store()
            .guarded_exec_receipts(request.session, request.limit)?;
        if json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "schema": "aethyme.broker-exec-status/v1",
                    "session_id": request.session,
                    "receipts": receipts,
                    "limit": request.limit,
                }))?
            );
        } else if receipts.is_empty() {
            out!("no guarded-exec receipts for session {}", request.session);
        } else {
            for receipt in &receipts {
                render_exec_receipt(receipt);
            }
        }
    }
    Ok(())
}

fn render_exec_receipt(receipt: &crate::store::guarded_exec::GuardedExecReceipt) {
    out!(
        "exec receipt {} for session {}: phase={}, command_outcome={}, exit_code={}, audit={}, process_group_cleanup={}, process_revalidation={}, updated_at_ms={}",
        receipt.receipt_id,
        receipt.session_id,
        receipt.phase,
        receipt.command_outcome,
        receipt
            .exit_code
            .map_or_else(|| "unknown".to_string(), |code| code.to_string()),
        receipt.ownership_audit,
        receipt.process_group_cleanup,
        receipt.process_revalidation,
        receipt.updated_at_ms
    );
    if let Some(observed) = &receipt.helper_observation {
        out!(
            "  helper observed direct child: outcome={}, exit_code={}, at_ms={}; group cleanup={}, ownership audit={}",
            observed.direct_child_outcome,
            observed.exit_code.map_or_else(
                || "unavailable (for example, a signal)".into(),
                |code| code.to_string()
            ),
            observed.observed_at_ms,
            observed.process_group_cleanup,
            observed.ownership_audit,
        );
    }
}
