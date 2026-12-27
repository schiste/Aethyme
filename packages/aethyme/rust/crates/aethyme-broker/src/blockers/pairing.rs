//! Blockers whose recovery needs another one.

use super::*;

/// The two halves a killed coordinated write leaves behind (#286).
pub(super) fn is_write_recovery_half(kind: BlockerKind) -> bool {
    matches!(
        kind,
        BlockerKind::Operation | BlockerKind::HostOperation | BlockerKind::ResourceLease
    )
}

fn is_write_blocker(kind: BlockerKind) -> bool {
    matches!(kind, BlockerKind::Operation | BlockerKind::HostOperation)
}

/// The recovery order when write blockers and quarantined resource leases are
/// present together: inspect the remote, record each write's outcome, then
/// reconcile each lease. Neither half is cleared automatically: the write
/// needs an outcome only the remote can decide, and the lease may still have
/// residue on the host.
pub(super) fn paired_recovery(blockers: &[Blocker]) -> Option<PairedRecovery> {
    let writes: Vec<&Blocker> = blockers
        .iter()
        .filter(|b| is_write_blocker(b.kind))
        .collect();
    let leases: Vec<&Blocker> = blockers
        .iter()
        .filter(|b| b.kind == BlockerKind::ResourceLease)
        .collect();
    if writes.is_empty() || leases.is_empty() {
        return None;
    }
    let mut steps: Vec<String> = writes
        .iter()
        .map(|blocker| match &blocker.inspect {
            Some(inspect) => format!("{inspect}   # decide {}'s real outcome first", blocker.id),
            None => format!(
                "inspect the remote {} wrote to and decide its real outcome first",
                blocker.id
            ),
        })
        .collect();
    let ordered: Vec<&Blocker> = writes.into_iter().chain(leases).collect();
    steps.extend(ordered.iter().map(|blocker| blocker.clear.clone()));
    Some(PairedRecovery {
        blockers: ordered.iter().map(|blocker| blocker.id.clone()).collect(),
        steps,
    })
}

/// Make each half's cause name the other, so clearing either one alone is
/// never mistaken for a full recovery.
pub(super) fn name_the_other_half(blockers: &mut [Blocker]) {
    let halves: Vec<(String, BlockerKind, Option<i64>)> = blockers
        .iter()
        .filter(|b| is_write_recovery_half(b.kind))
        .map(|b| (b.id.clone(), b.kind, b.session_id))
        .collect();
    let names = |want_write: bool, session: Option<i64>| {
        halves
            .iter()
            .filter(|(_, kind, _)| is_write_blocker(*kind) == want_write)
            .map(|(id, _, other)| match (session, other) {
                (Some(a), Some(b)) if a == *b => format!("{id} (same session {a})"),
                _ => id.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    for blocker in blockers.iter_mut() {
        if is_write_blocker(blocker.kind) {
            blocker.cause = format!(
                "{}. Also blocked by quarantined resource lease {}: clearing this alone leaves \
                 the next push waiting for a host slot",
                blocker.cause,
                names(false, blocker.session_id)
            );
        } else if blocker.kind == BlockerKind::ResourceLease {
            blocker.cause = format!(
                "{}. Also blocked by {}: releasing this lease alone leaves every remote write \
                 refused",
                blocker.cause,
                names(true, blocker.session_id)
            );
        }
    }
}
