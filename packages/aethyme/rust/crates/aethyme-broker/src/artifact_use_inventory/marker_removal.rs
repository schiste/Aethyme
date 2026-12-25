//! Judging one marker and removing it when proven stale.

use super::*;

impl Run<'_, '_> {
    /// Decide one marker from a fresh read and remove it when the verdict is
    /// to. Returns whether the marker is gone (or would be, planned).
    pub(super) fn marker(
        &mut self,
        key: &str,
        first_read: &MarkerRead,
        class: CheckoutClass,
        resolved: &Resolved,
        marker_dir: &Path,
        gathered: &HashMap<PathBuf, (ArtifactUseMarker, Evidence)>,
    ) -> bool {
        // Re-read under the locks: the decision uses what the file says now.
        let fresh = match read_marker_file(&first_read.path) {
            Ok(marker) if marker == first_read.marker => marker,
            _ => {
                self.report.failed += 1;
                return false;
            }
        };
        let checkout = match resolved {
            Resolved::Path(path) => Some(path.as_path()),
            Resolved::Orphan => None,
        };
        // The proofs were read before the locks; they apply only to the very
        // marker they were read from.
        let evidence = gathered
            .get(&first_read.path)
            .filter(|(marker, _)| *marker == fresh)
            .map(|(_, evidence)| *evidence);
        let decision = decide(
            &fresh,
            class,
            &first_read.path,
            checkout,
            self.world,
            self.limits,
            evidence,
        );
        let phase = match fresh.phase {
            ArtifactUsePhase::PreDispatch => "pre_dispatch",
            ArtifactUsePhase::Running => "running",
        };
        let (action, reason) = match decision {
            Decision::Remove(reason) => (VerdictAction::Remove, reason),
            Decision::KeepProducerAlive(reason) => (VerdictAction::KeptProducerAlive, reason),
            Decision::KeepUnproven(reason) => (VerdictAction::KeptUnproven, reason),
        };
        match decision {
            Decision::KeepProducerAlive(_) => self.report.kept_producer_alive += 1,
            Decision::KeepUnproven(_) => self.report.kept_unproven += 1,
            Decision::Remove(_) => {}
        }
        self.report.verdict(MarkerVerdict {
            key: key.chars().take(12).collect(),
            nonce: fresh.nonce.clone(),
            phase,
            checkout: class,
            action,
            reason,
        });
        if !matches!(decision, Decision::Remove(_)) {
            return false;
        }
        if !self.may_remove(1) {
            return false;
        }
        if self.limits.apply {
            // Immediately before the unlink: still the same bytes.
            match read_marker_file(&first_read.path) {
                Ok(again) if again == fresh => {}
                _ => {
                    self.report.failed += 1;
                    return false;
                }
            }
            if fs::remove_file(&first_read.path).is_err() {
                self.report.failed += 1;
                return false;
            }
            // The marker is gone; a failed directory sync only means the
            // removal may not be durable yet, which the next pass repeats.
            if sync_directory(marker_dir).is_err() {
                self.report.failed += 1;
            }
        }
        self.report.markers_removed += 1;
        self.removed_one_file();
        true
    }
}
