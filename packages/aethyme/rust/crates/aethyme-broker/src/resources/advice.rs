//! Waiting advice and conflict codes.

use super::*;

pub(super) fn wait_advice(blockers: &[HostResourceBlocker]) -> HostResourceWaitAdvice {
    if blockers.is_empty() {
        return HostResourceWaitAdvice {
            waitable: true,
            reason: "no_conflict".into(),
            action: "no wait is required; acquire can proceed".into(),
        };
    }
    if blockers
        .iter()
        .any(|blocker| blocker.conflict.code == "capacity_policy_mismatch")
    {
        return HostResourceWaitAdvice {
            waitable: false,
            reason: "capacity_policy_mismatch".into(),
            action: "use one limit for this pool throughout the request and match any existing holder; waiting cannot change policy".into(),
        };
    }
    if let Some(blocker) = blockers.iter().find(|blocker| {
        blocker.conflict.kind == "capacity"
            && blocker.conflict.code == ORPHANED_HOLDER_CONFLICT_CODE
    }) {
        return HostResourceWaitAdvice {
            waitable: false,
            reason: ORPHANED_HOLDER_CONFLICT_CODE.into(),
            action: blocker.conflict.reason.clone(),
        };
    }
    // Only an exact exclusive-key collision is made impossible by this
    // holder alone. A dead capacity holder or one port in a range can leave
    // room for the request when another live holder releases its allocation.
    if let Some(holder) = blockers
        .iter()
        .filter(|blocker| blocker.conflict.kind == "exclusive_key")
        .flat_map(|blocker| &blocker.holders)
        .find(|holder| holder.process_alive == Some(false))
    {
        return HostResourceWaitAdvice {
            waitable: false,
            reason: ORPHANED_HOLDER_CONFLICT_CODE.into(),
            action: format!(
                "review cleanup for lease {} (holder PID {}), then run `aethyme broker advanced resources reconcile {} --confirm {}`",
                holder.lease_id,
                holder
                    .holder_pid
                    .map_or_else(|| "unknown".into(), |pid| pid.to_string()),
                holder.lease_id,
                holder.generation
            ),
        };
    }
    HostResourceWaitAdvice {
        waitable: true,
        reason: "resource_contention".into(),
        action: "wait for the identified lease(s) to release, then retry this request".into(),
    }
}

pub(super) fn aggregate_conflict_code(conflicts: &[HostResourceConflict]) -> &'static str {
    if conflicts
        .iter()
        .any(|conflict| conflict.code == "capacity_policy_mismatch")
    {
        "capacity_policy_mismatch"
    } else if conflicts
        .iter()
        .any(|conflict| conflict.code == ORPHANED_HOLDER_CONFLICT_CODE)
    {
        ORPHANED_HOLDER_CONFLICT_CODE
    } else {
        "resource_contention"
    }
}

pub(super) fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .into()
}
