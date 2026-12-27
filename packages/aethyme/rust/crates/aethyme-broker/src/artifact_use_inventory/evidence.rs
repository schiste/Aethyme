//! Gathering process evidence, and counting verdicts.

use super::*;

impl InventoryReport {
    pub(super) fn verdict(&mut self, verdict: MarkerVerdict) {
        match self.breakdown.iter_mut().find(|entry| {
            entry.phase == verdict.phase
                && entry.checkout == verdict.checkout
                && entry.action == verdict.action
                && entry.reason == verdict.reason
        }) {
            Some(entry) => entry.count += 1,
            None => self.breakdown.push(BreakdownCount {
                phase: verdict.phase,
                checkout: verdict.checkout,
                action: verdict.action,
                reason: verdict.reason,
                count: 1,
            }),
        }
        if self.markers.len() < MAX_REPORTED_VERDICTS {
            self.markers.push(verdict);
        } else {
            self.markers_truncated = true;
        }
    }
}

/// The proofs for one marker's producer, read without any lock held.
#[cfg(unix)]
pub(super) fn gather_evidence(marker: &ArtifactUseMarker) -> Option<Evidence> {
    let process = marker.process.as_ref()?;
    let proven_gone = process_and_group_proven_gone(process);
    let same_alive = !proven_gone
        && validate_reconciliation_process_identity(process).is_ok()
        && observe_process_identity(process) == ProcessIdentityObservation::Same;
    Some(Evidence {
        proven_gone,
        same_alive,
    })
}

/// No process proof exists off Unix, so nothing is proven gone.
#[cfg(not(unix))]
pub(super) fn gather_evidence(_marker: &ArtifactUseMarker) -> Option<Evidence> {
    None
}

/// Whether anything needs the host open-file snapshot: a `pre_dispatch`
/// marker with no process that is older than the quiet window, or a lock
/// file with no marker directory whose checkout exists (a repair candidate;
/// one whose checkout is gone is a layout removal and needs no snapshot).
/// Read with no lock held; a marker that appears afterwards is kept this
/// run.
pub(super) fn needs_process_snapshot(
    runtime_dir: &Path,
    keys: &[(String, KeyParts)],
    quiet: Duration,
    world: &dyn InventoryWorld,
) -> bool {
    let _span = crate::phase_telemetry::span("artifact_use_reconcile_prescan");
    for (key, parts) in keys {
        if parts.lock
            && !parts.markers
            && world
                .session_path_for_key(key)
                .is_some_and(|path| fs::symlink_metadata(path).is_ok())
        {
            return true;
        }
        if !parts.markers {
            continue;
        }
        let Ok(entries) = fs::read_dir(runtime_dir.join(format!("{key}.markers"))) else {
            continue;
        };
        for entry in entries.take(MAX_MARKERS_PER_CHECKOUT).flatten() {
            let path = entry.path();
            if let Ok(marker) = read_marker_file(&path)
                && marker.phase == ArtifactUsePhase::PreDispatch
                && marker.process.is_none()
                && file_older_than(&path, quiet)
            {
                return true;
            }
        }
    }
    false
}
