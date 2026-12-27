//! Choosing reclaim advice.

use super::*;

/// What `broker status` should say when the service runs but its passes
/// have reclaimed nothing, read from the plan's files (tests only: the
/// status path loads the plan itself).
#[cfg(test)]
pub(crate) fn reclaim_advice(home: &Path, uuid: &str) -> Option<RepairAdvice> {
    let (plan, _) = load(home, uuid).ok()?;
    reclaim_advice_for_plan(&plan)
}

/// What `broker status` should say for a plan already loaded.
pub(super) fn reclaim_advice_for_plan(plan: &Plan) -> Option<RepairAdvice> {
    let receipt = read_last_pass(plan).ok().flatten()?;
    reclaim_advice_for(&receipt)
}

pub(super) fn reclaim_advice_for(receipt: &LastPassReceipt) -> Option<RepairAdvice> {
    if receipt.passes_without_reclaim < UNRECLAIMED_PASSES_ADVICE_THRESHOLD {
        return None;
    }
    let cause = receipt.reclaimed_nothing_because.as_deref()?;
    // Only causes a command can act on: a lane that yielded to the detached
    // worker or was disabled on purpose, and trash rows the proofs keep, are
    // explained in the receipt and need nobody.
    let (reason, command): (&'static str, &str) = match cause {
        "trash_not_draining" => (
            "confirmed checkout trash entries are waiting and the backlog has not shrunk between passes: the paced host deleter is not getting to them",
            "aethyme broker gc trash drain --json",
        ),
        "artifact_lane_budget_spent" => (
            "the artifact cache lane keeps stopping at its budget with work left and reclaims nothing",
            "aethyme broker gc sweep --json",
        ),
        _ => return None,
    };
    let mut evidence = vec![format!(
        "{} consecutive passes reclaimed nothing; recorded cause: {cause}",
        receipt.passes_without_reclaim
    )];
    if let Some(since) = receipt.unreclaimed_since_unix_ms {
        evidence.push(format!(
            "first empty pass started at (ms since epoch): {since}"
        ));
    }
    if let Some(trash) = receipt.trash {
        evidence.push(format!(
            "checkout trash: {} entries recorded, {} deletable, {} unconfirmed ({} stale); held back: {} identity changed, {} failing, {} in use; after a remount: {} rebound, {} refused, {} trash(es) whose rebound rows spanned more than one old device",
            trash.recorded,
            trash.deletable,
            trash.pending,
            trash.stale_pending,
            trash.identity_changed,
            trash.failing,
            trash.in_use,
            trash.rebound_this_pass,
            trash.rebind_refused_this_pass,
            trash.rebind_proven_old_devices_mixed_this_pass
        ));
    }
    if let Some(lane) = &receipt.artifact_lane {
        evidence.push(format!("artifact cache lane: {lane}"));
    }
    Some(RepairAdvice {
        id: "storage.gc-service-reclaiming-nothing",
        reason,
        summary: "this repository's scheduled GC sweep has reclaimed nothing for at least two hours while reclaimable storage remains",
        evidence,
        commands: vec![
            command.to_string(),
            "aethyme broker gc service status --json".into(),
        ],
    })
}
