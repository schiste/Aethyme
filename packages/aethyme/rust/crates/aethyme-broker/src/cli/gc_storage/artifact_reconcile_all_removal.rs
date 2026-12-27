//! Reconciling artifact use records of every repository.

use super::*;

/// A refusal says what it means for this session and that waiting is safe, so
/// an agent does not treat a correct refusal as something to work around.
pub(super) fn artifact_use_refusal_message(
    reason: crate::auto_cleanup::ClosedArtifactCheckoutCohortUnavailableReason,
    id: i64,
    session_open: bool,
    session_cleaned: bool,
) -> String {
    use crate::auto_cleanup::ClosedArtifactCheckoutCohortUnavailableReason as Reason;
    let guidance = match reason {
        Reason::SessionChanged if session_open => format!(
            "Session {id} is still open, so its markers may belong to live work. Finish it, then plan again."
        ),
        Reason::SessionChanged if session_cleaned => {
            format!("Session {id} has already been cleaned, so this command no longer covers it.")
        }
        Reason::NonClosedAlias => format!(
            "Another session using the checkout of session {id} is still open. Finish it, then plan again."
        ),
        Reason::IndexMissing | Reason::IndexIncomplete | Reason::IndexChanged | Reason::WitnessChanged => {
            "The cleanup index is catching up with recent session changes, and later broker commands advance it. Plan again later.".to_owned()
        }
        Reason::SpawnedWitnessMismatch => format!(
            "The checkout of session {id} cannot prove it is the one recorded at spawn: the record has no spawn generation, or the checkout was replaced. Planning again will not change that."
        ),
        Reason::SpawnedOwnerMissing => format!(
            "Only adopted sessions use the checkout of session {id}, and an adopted session cannot prove who created it. Planning again will not change that."
        ),
        Reason::CheckoutMissing => {
            format!("The checkout of session {id} no longer exists, so it holds no disk space.")
        }
        Reason::AliasOverlapOutsideCohort => format!(
            "Another session's recorded path overlaps the checkout of session {id}, with no proof that session's checkout is gone. Planning again will not change that."
        ),
        _ => "Inspect the selected session and `aethyme broker gc plan --json` for the missing checkout proof.".to_owned(),
    };
    format!(
        "artifact-use reconciliation refused: {}; no markers were changed. {guidance} Leaving the marker retained is safe: it only holds back automatic cleanup of this checkout. Do not remove markers manually",
        reason.code()
    )
}

/// `gc artifact-use reconcile-all [--apply]`: the whole-inventory pass.
pub(super) fn run_gc_artifact_use_reconcile_all(parsed: Parsed) -> Result<(), UsageError> {
    let broker = open_broker(true)?;
    let report = broker
        .artifact_use_reconcile_all(parsed.apply)
        .map_err(|error| {
            UsageError::Message(format!("artifact-use reconciliation failed: {error}"))
        })?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let verb = if report.applied {
        "removed"
    } else {
        "would remove"
    };
    out!(
        "Artifact-use reconciliation ({}):",
        if report.applied { "applied" } else { "plan" }
    );
    out!("  keys examined: {}", report.examined);
    out!("  keys skipped, lock held: {}", report.kept_live);
    out!("  markers {verb}: {}", report.markers_removed);
    out!(
        "  markers kept, producer present: {}",
        report.kept_producer_alive
    );
    out!("  markers or keys kept, unproven: {}", report.kept_unproven);
    if report.kept_volume_absent > 0 {
        out!(
            "  keys kept, checkout path missing and its volume not proven present: {}",
            report.kept_volume_absent
        );
    }
    out!(
        "  layouts {verb} (lock files and marker directory): {}",
        report.layout_removed
    );
    if report.kept_repair_unproven > 0 {
        out!(
            "  keys kept, lock file without a marker directory and the checkout not proven idle: {}",
            report.kept_repair_unproven
        );
    }
    if report.layout_repaired > 0 {
        out!(
            "  layouts {} (marker directory recreated): {}",
            if report.applied {
                "repaired"
            } else {
                "to repair"
            },
            report.layout_repaired
        );
    }
    out!("  files {verb}: {}", report.files_removed);
    if report.failed > 0 {
        out!("  failed: {}", report.failed);
    }
    if report.capped {
        out!("  stopped at its cap, deadline or pacer; run again to continue");
    }
    // Every marker, counted by what was decided about it.
    for entry in &report.breakdown {
        out!(
            "  {:>6} {} marker(s) on a {:?} checkout: {:?} ({})",
            entry.count,
            entry.phase,
            entry.checkout,
            entry.action,
            entry.reason
        );
    }
    if !report.applied {
        out!("  apply with: aethyme broker gc artifact-use reconcile-all --apply");
    }
    Ok(())
}
