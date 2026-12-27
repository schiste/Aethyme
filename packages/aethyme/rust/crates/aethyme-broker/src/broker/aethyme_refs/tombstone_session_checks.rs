//! Which sessions still hold an archive or a tombstone.

use super::*;

impl crate::Broker {
    /// The session ids that have an archive directory (owned or not,
    /// finished or partial) in any archive root of this repository, from
    /// names alone. `None` when any root an archive may be in cannot be
    /// resolved or read: a pool whose volume is away, an unverifiable
    /// binding, an unreachable storage root. A missing root counts as empty
    /// only when it is plainly absent (`CheckedArchiveRoot::plainly_absent`).
    pub(crate) fn archive_directory_sessions(&self) -> Option<BTreeSet<i64>> {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_archive_names");
        let roots = self.checked_recovery_archive_roots()?;
        let mut found = BTreeSet::new();
        for root in roots {
            let Some(entries) = root.read().ok()? else {
                continue;
            };
            for entry in entries {
                let entry = entry.ok()?;
                if let Some(id) = entry.file_name().to_str().and_then(archive_name_session) {
                    found.insert(id);
                }
            }
        }
        Some(found)
    }

    /// The archives named by tombstones of sessions cleaned in the last 30
    /// days. `None` when the sessions cannot be read: no archive then goes.
    pub(super) fn young_tombstone_archives(&self, now: i64) -> Option<BTreeSet<PathBuf>> {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_young_tombstones");
        let recent = self
            .store_ref()
            .cleaned_spawned_sessions_since(now.saturating_sub(EXPIRY_MS), usize::MAX / 2)
            .ok()?;
        let mut named = BTreeSet::new();
        for session in recent {
            match tombstone::read_checkout_tombstone(Path::new(&session.worktree_path)) {
                Ok(Some(note)) => named.extend(tombstone::note_archive(&note)),
                Ok(None) => {}
                // A tombstone that cannot be read may name any archive.
                Err(_) => return None,
            }
        }
        Some(named)
    }
}
