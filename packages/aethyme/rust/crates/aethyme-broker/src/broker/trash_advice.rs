//! Advice on the checkout trash.

use super::*;

/// Most entries named in `cleanup.trash-identity-changed`'s evidence.
const TRASH_IDENTITY_CHANGED_EVIDENCE_MAX: usize = 20;

/// The `status` row for checkout trash entries present with another
/// identity than the broker recorded (confirmed ones, and pending ones held
/// on another device). They are never deleted and are out of the deletable
/// backlog, so nothing else reports them.
pub(super) fn push_trash_identity_changed_advice(
    view: &mut StatusView,
    entries: &[(
        std::path::PathBuf,
        String,
        crate::checkout_trash::IdentityMismatch,
    )],
) {
    if entries.is_empty() {
        return;
    }
    let mut evidence = entries
        .iter()
        .take(TRASH_IDENTITY_CHANGED_EVIDENCE_MAX)
        .map(|(dir, name, cause)| format!("{}: {}", dir.join(name).display(), cause.as_str()))
        .collect::<Vec<_>>();
    if entries.len() > TRASH_IDENTITY_CHANGED_EVIDENCE_MAX {
        evidence.push(format!(
            "... and {} more",
            entries.len() - TRASH_IDENTITY_CHANGED_EVIDENCE_MAX
        ));
    }
    view.advice.push(StatusAdvice {
        id: "cleanup.trash-identity-changed",
        severity: StatusAdviceSeverity::Notice,
        reason: "these checkout trash entries exist but no longer have the device and inode the broker recorded when it moved them in, so the broker does not delete them and they do not count as a trash backlog. device_changed (the recorded inode on a new device number, as after the volume is mounted again): leave them; the next sweep or deleter run rebinds each one, on its own proof, to the new device number when its trash is the broker's private, marked directory and the entry is a real directory there with the recorded inode under a name made for its session; a rebound entry is then deleted with the usual checks (a pending one still waits for its own confirmation). One still listed after a sweep failed that proof (`aethyme broker gc sweep --json` counts these in `rebind_refused_this_pass`, and the command metrics counters `checkout_trash_rebind_refused_<cause>` name the check): trash_unverified means the trash lost its mode 0700, its owner or the broker's marker, so put the trash back as the broker made it and the next sweep rebinds the entries; name_not_for_session means the record and the name disagree, so treat the entry like inode_changed below. inode_changed or not_a_directory (something else now has the name): the broker will never delete these; look at each one, remove it yourself only if you know what it is, and the next sweep or deleter run drops its record once it is gone",
        summary: format!(
            "{} checkout trash entr(y/ies) kept: identity changed since they were moved in",
            entries.len()
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec!["aethyme broker gc sweep --json".into()],
    });
}

/// A trash whose deletion does not keep up: entries over a day old, or more
/// entries after each of several runs in a row. Space moved into the trash
/// is not free until the deleter removes it.
pub(super) fn push_trash_backlog_advice(
    view: &mut StatusView,
    progress: &retire::CheckoutRetirementProgress,
    now_ms: i64,
) {
    if progress.trash_pending == 0 {
        return;
    }
    let oldest_age_ms = progress
        .trash_oldest_entry_ms
        .map(|created| now_ms.saturating_sub(created).max(0));
    let old = oldest_age_ms.is_some_and(|age| age >= crate::checkout_trash::TRASH_BACKLOG_AGE_MS);
    let growing = progress.trash_growing_runs >= retire::TRASH_GROWING_RUNS_ADVICE_AT;
    if !old && !growing {
        return;
    }
    let mut evidence = vec![format!(
        "{} entr(y/ies) recorded in the checkout trash",
        progress.trash_pending
    )];
    if let Some(age) = oldest_age_ms {
        evidence.push(format!(
            "the oldest was moved in {} hour(s) ago",
            age / 3_600_000
        ));
    }
    if growing {
        evidence.push(format!(
            "the trash grew after each of the last {} retirement runs",
            progress.trash_growing_runs
        ));
    }
    if progress.trash_entries_in_use > 0 {
        evidence.push(format!(
            "{} trash entr(y/ies) left alone because a process still uses them",
            progress.trash_entries_in_use
        ));
    }
    evidence.push(
        "the deleter raises its rate while the trash is behind; the metric line's checkout_trash_drain field shows the pace it used and why".into(),
    );
    view.advice.push(StatusAdvice {
        id: "cleanup.trash-backlog",
        severity: StatusAdviceSeverity::Warning,
        reason: "stripped directories and retired checkouts are moved into the pool's checkout trash and only free their space once the background deleter removes them; it is not keeping up",
        summary: format!(
            "{} checkout trash entr(y/ies) waiting for deletion",
            progress.trash_pending
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: Vec::new(),
    });
}
