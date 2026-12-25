//! Whether an expired checkout may be tombstoned.

use super::*;

impl Broker {
    /// Whether the tombstone at `path` has done its job: the archive it
    /// names is proven gone, or it names none and is older than
    /// `recovery_archive_days` (`0` keeps it). One that cannot be read, or
    /// whose archive cannot be looked at (its volume is not mounted, say),
    /// stays.
    pub(super) fn tombstone_expired(&self, path: &Path) -> bool {
        let Ok(Some(note)) = super::super::tombstone::read_checkout_tombstone(path) else {
            return false;
        };
        if let Some(archive) = super::super::tombstone::note_archive(&note) {
            let gone = archive_lookup::archive_proven_gone(&archive);
            if !gone && std::fs::symlink_metadata(&archive).is_err() {
                crate::phase_telemetry::add(
                    "checkout_retirement_tombstone_kept_archive_unknown",
                    std::time::Duration::ZERO,
                );
            }
            return gone;
        }
        let days = crate::load_retention_policy(self.main_root())
            .map(|policy| policy.recovery_archive_days)
            .unwrap_or(90);
        days > 0
            && std::fs::metadata(path.join(super::super::tombstone::TOMBSTONE_FILE))
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age.as_secs() >= u64::from(days) * 86_400)
    }

    /// Whether the tombstone at `path` is older than the host's artifact max
    /// age and nothing needs it any more (see
    /// [`Self::tombstone_older_than_without_need`]). `false` when the max age
    /// is off.
    pub(super) fn tombstone_past_max_age(&self, session_id: i64, path: &Path) -> bool {
        super::super::strip_idle::artifact_max_age_ms(
            self.storage_context().host_state_dir.as_deref(),
        )
        .is_some_and(|age| self.tombstone_older_than_without_need(session_id, path, age))
    }

    /// Whether the tombstone at `path` is at least `age_ms` old and
    /// `start --reuse` does not need it: it names no archive (the work is in
    /// Git; the restore recreates the checkout from the branch), or the
    /// archive it names is the one this repository's own record names, which
    /// the restore finds without the note. A tombstone naming an archive the
    /// record does not (or cannot be read) stays: it may be the only thing
    /// that does.
    pub(super) fn tombstone_older_than_without_need(
        &self,
        session_id: i64,
        path: &Path,
        age_ms: i64,
    ) -> bool {
        let Ok(Some(note)) = super::super::tombstone::read_checkout_tombstone(path) else {
            return false;
        };
        let old_enough = std::fs::metadata(path.join(super::super::tombstone::TOMBSTONE_FILE))
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| {
                i64::try_from(age.as_millis()).is_ok_and(|elapsed| elapsed >= age_ms)
            });
        if !old_enough {
            return false;
        }
        match super::super::tombstone::note_archive(&note) {
            None => true,
            Some(named) => {
                matches!(self.recorded_archive(session_id), Ok(Some(recorded)) if recorded == named)
            }
        }
    }

    /// Whether `session_id`'s checkout was retired through an archive that is
    /// still there, for a decision that deletes when there is none: `None`
    /// when the record cannot be read, or when the recorded archive cannot be
    /// looked at (an unreadable path, or the directory that held it is gone
    /// with its volume).
    pub(crate) fn session_archive_recorded(&self, session_id: i64) -> Option<bool> {
        let Some(archive) = self.recorded_archive(session_id).ok()? else {
            return Some(false);
        };
        match std::fs::metadata(archive.join(crate::cleanup_resolve::MANIFEST_FILE)) {
            Ok(metadata) => Some(metadata.is_file()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                archive.parent().is_some_and(Path::is_dir).then_some(false)
            }
            Err(_) => None,
        }
    }
}
